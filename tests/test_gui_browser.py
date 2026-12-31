"""Chat interaction regressions against the real API and a local CLI target.

CI installs Chromium in its quality job. Other platforms can run their unit
suite without the optional browser dependency or a browser installation.
"""

import json
import os
import re
import threading
from concurrent.futures import ThreadPoolExecutor
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer

import pytest
import yaml

from argus.adapters.browser_adapter import BrowserAdapter, chromium_launch_options
from argus.config import ArgusConfig
from argus.gui.app import ArgusAPI, WEB_DIR
from tests.conftest import FakeProvider
from tests.test_gui_api import CLI_SPEC


@pytest.mark.parametrize("text", ["/watch stpo", "/watch stop please", "don't watch tests", "never stop watch"])
def test_invalid_or_negated_watch_chat_never_calls_watch_api(desktop_browser, monkeypatch, text):
    page, api, project = desktop_browser
    calls = []
    monkeypatch.setattr(ArgusConfig, "make_provider", lambda self, tracker=None:
                        FakeProvider([json.dumps({"intent": "watch", "args": {"action": "start"}})]))
    def unexpected_watch():
        calls.append(True)
        return {"ok": False, "error": "Unexpected watch operation"}
    monkeypatch.setattr(api, "watch_start", unexpected_watch)
    monkeypatch.setattr(api, "watch_stop", unexpected_watch)
    page.evaluate("text => sendText(text)", text)
    assert not calls
    assert not api.watch_status()["running"] and api._jobs == {}
    assert not page.evaluate("state.conv.msgs.some(m=>m.kind==='watch')")
    assert page.evaluate("state.conv.msgs.some(m=>m.role==='argus' && m.kind==='text')")


@pytest.mark.parametrize("text", ["no need to run checkout", "you should not run checkout",
                                 "I would rather not run checkout", "run either safe or destructive"])
def test_negative_and_alternative_run_chat_never_calls_run_api(desktop_browser, monkeypatch, text):
    page, api, project = desktop_browser
    for name in ("checkout", "safe", "destructive"):
        spec = yaml.safe_load(CLI_SPEC)
        spec["name"] = name
        (project / ".argus" / f"{name}.test.yaml").write_text(yaml.safe_dump(spec))
    monkeypatch.setattr(ArgusConfig, "make_provider", lambda self, tracker=None:
                        FakeProvider([json.dumps({"intent": "run", "args": {"tests": "all"}})]))
    calls = []
    monkeypatch.setattr(api, "run_tests", lambda *a, **k: calls.append(a) or {"ok": False})
    page.evaluate("text => sendText(text)", text)
    assert not calls and api._jobs == {}
    assert not page.evaluate("state.conv.msgs.some(m=>m.kind==='run')")


def test_invalid_project_environment_shows_guidance_without_locking_picker(desktop_browser, monkeypatch):
    page, api, project = desktop_browser
    monkeypatch.delenv("ARGUS_EXECUTION_ENVIRONMENT", raising=False)
    cfg = api._config()
    cfg.execution.environment = "capusle"
    monkeypatch.setattr(api, "_config", lambda *a, **k: cfg)
    page.reload()
    page.wait_for_function("state.info && !state.info.ok")
    assert page.locator("#env-btn").inner_text() == "Check environment"
    assert not page.evaluate("state.info.env_locked")
    page.evaluate("runChip('Run smoke', I('run',{tests:['smoke.test.yaml']}))")
    page.wait_for_function("state.conv.msgs.some(m=>m.error && m.text.includes('execution.environment'))")
    assert api._jobs == {}
    assert api.set_environment("local")["ok"]


def test_late_stop_failure_card_and_followups_remain_failed(desktop_browser, monkeypatch):
    from argus.engine.results import RunResult
    page, api, project = desktop_browser
    spec = yaml.safe_load(CLI_SPEC)
    spec["steps"][1]["assert"]["stdout_contains"] = "not printed"
    (project / ".argus" / "late-stop.test.yaml").write_text(yaml.safe_dump(spec))
    original = RunResult.save
    def stop_during_save(result, project_dir):
        path = original(result, project_dir)
        api.stop()
        return path
    monkeypatch.setattr(RunResult, "save", stop_during_save)
    page.evaluate("runChip('Run failing test', I('run',{tests:['late-stop.test.yaml']}))")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='run' && m.snap.status==='fail')")
    page.wait_for_function("state.conv.followups.some(f=>f.intent && f.intent.intent==='explain')")
    assert page.evaluate("state.conv.msgs.find(m=>m.kind==='run').snap.result.status") == "fail"
    assert page.locator(".badge.fail").count() > 0
    page.evaluate("flushConversations()")
    saved = next(m for c in api.load_conversations() for m in c["msgs"] if m["kind"] == "run")
    assert saved["snap"]["status"] == saved["snap"]["result"]["status"] == "fail"


@pytest.mark.parametrize("status", ["pass", "fail"])
def test_reload_finishes_terminal_restored_job_in_its_owning_conversation(desktop_browser, monkeypatch, status):
    from tests.test_gui_api import _wait

    page, api, project = desktop_browser
    spec = yaml.safe_load(CLI_SPEC)
    if status == "fail":
        spec["steps"][1]["assert"]["stdout_contains"] = "not printed"
    (project / ".argus" / "reload.test.yaml").write_text(yaml.safe_dump(spec))
    job = _wait(api, api.run_tests(["reload.test.yaml"])["job"]["id"])
    stale = dict(job["runs"][0], status="running", result=None, key=None, steps=[])
    api.save_conversations([{"id": "owner", "title": "Reload owner", "seq": 2,
        "msgs": [{"id": "owner:1", "kind": "run", "role": "argus", "job": job["id"], "idx": 0,
                  "snap": stale, "meta": {"running": True, "env_label": job["env_label"], "provider": job["provider"]}}]}])
    list_tests = api.list_tests
    calls = []
    def first_snapshot_is_stale():
        rows = list_tests()
        calls.append(True)
        if len(calls) == 1:
            return [dict(row, last=None) for row in rows]
        return rows
    monkeypatch.setattr(api, "list_tests", first_snapshot_is_stale)
    page.reload()
    page.wait_for_function("status => state.tests.some(t=>t.file==='reload.test.yaml' && t.last===status)", arg=status)
    page.wait_for_function("state.conversations.some(c=>c.id==='owner' && c.followups.length > 0)")
    assert len(calls) >= 2
    assert page.evaluate("state.conv.id") != "owner"
    followups = page.evaluate("state.conversations.find(c=>c.id==='owner').followups")
    if status == "fail":
        assert any(f.get("intent", {}).get("intent") == "explain" for f in followups)
    else:
        assert any(f.get("intent", {}).get("intent") == "evidence" for f in followups)
    assert not page.evaluate("activeJobIds().size")


def test_failed_knowledge_inspection_cannot_confirm_or_call_reset(desktop_browser, monkeypatch):
    page, api, project = desktop_browser
    monkeypatch.setattr(api, "knowledge", lambda target="": {"ok": False, "error": "No knowledge for typo"})
    monkeypatch.setattr(api, "knowledge_reset", lambda target: pytest.fail("Failed inspection must not reset"))
    page.evaluate("() => { window.confirm = () => { throw new Error('Must not confirm failed inspection'); }; }")
    page.evaluate("execute(I('knowledge', {action:'reset', target:'typo'}))")
    page.get_by_text("No knowledge for typo", exact=False).wait_for()


def test_known_knowledge_reset_confirms_and_deletes_real_graph(desktop_browser, monkeypatch):
    from argus.config import KnowledgeConfig
    page, api, project = desktop_browser
    cfg = api._config()
    cfg.knowledge = KnowledgeConfig(type="json")
    monkeypatch.setattr(api, "_config", lambda provider=None: cfg)
    directory = project / ".argus" / "knowledge"
    directory.mkdir()
    graph = directory / "app.graph.json"
    graph.write_text(json.dumps({"nodes": {}, "edges": []}))
    page.evaluate("() => { window.confirm = message => { window.resetConfirmation = message; return true; }; }")
    page.evaluate("execute(I('knowledge', {action:'reset', target:'app'}))")
    page.get_by_text("Knowledge for app is reset:", exact=False).wait_for()
    assert "app" in page.evaluate("window.resetConfirmation")
    assert not graph.exists()


@pytest.fixture
def desktop_browser(tmp_path, monkeypatch):
    playwright = pytest.importorskip("playwright.sync_api")
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "user-state"))
    for name in ("ARGUS_PROVIDER", "ARGUS_MODEL", "ARGUS_EXECUTION_ENVIRONMENT"):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setattr(ArgusConfig, "make_provider",
                        lambda self, tracker=None: FakeProvider([CLI_SPEC]))
    api = ArgusAPI(tmp_path)
    api.init_project()

    config = tmp_path / ".argus" / "config.yaml"
    raw = yaml.safe_load(config.read_text())
    raw.setdefault("knowledge", {})["enabled"] = False
    config.write_text(yaml.safe_dump(raw))

    class Handler(SimpleHTTPRequestHandler):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, directory=str(WEB_DIR), **kwargs)

        def log_message(self, *args):
            pass

        def do_POST(self):
            data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            method = data["method"]
            try:
                if method.startswith("_") or not callable(getattr(api, method, None)):
                    raise ValueError("Unknown API method")
                result = {"result": getattr(api, method)(*data["args"])}
            except Exception as exc:
                result = {"error": str(exc)}
            body = json.dumps(result).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    bridge = """window.pywebview = {api: new Proxy({}, {get: (_, method) => async (...args) => {
      const r = await fetch('/api', {method:'POST',headers:{'Content-Type':'application/json'},
        body:JSON.stringify({method,args})});
      const d = await r.json(); if(d.error) throw new Error(d.error); return d.result;
    }})};"""
    errors = []
    try:
        with playwright.sync_playwright() as p:
            try:
                browser = p.chromium.launch(**chromium_launch_options(p.chromium))
            except playwright.Error as exc:
                if "Executable doesn't exist" in str(exc):
                    pytest.skip("Run playwright install chromium to enable desktop browser checks")
                raise
            try:
                page = browser.new_page(viewport={"width": 1024, "height": 680})
                page.on("pageerror", lambda exc: errors.append(str(exc)))
                page.add_init_script(bridge)
                page.goto(f"http://127.0.0.1:{server.server_port}")
                page.wait_for_function("state.info && state.tests.length > 0")
                # Boot still restores conversations/jobs after loading the sidebar.
                # Wait for its final focus step before replacing polling or API hooks.
                page.wait_for_function("document.activeElement === document.getElementById('input')")
                yield page, api, tmp_path
                assert errors == []
            finally:
                browser.close()
    finally:
        api.stop()
        api.watch_stop()
        server.shutdown()
        server.server_close()


def test_invalid_capsule_provider_shows_guidance_before_job_creation(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    cfg = api._config()
    cfg.execution.environment = "capsule"
    cfg.execution.capsule.provider = "typo"
    monkeypatch.setattr(api, "_config", lambda *args, **kwargs: cfg)
    page.reload()
    page.wait_for_function("state.info && !state.info.ok")
    assert page.locator("#env-btn").inner_text() == "Check environment"
    page.evaluate("runChip('Run smoke', I('run',{tests:['smoke.test.yaml']}))")
    page.wait_for_function("state.conv.msgs.some(m=>m.error && m.text.includes('Capsule provider'))")
    assert api._jobs == {}
    assert api.set_environment("local")["ok"]


def test_browser_roam_chat_confirms_bare_domain_before_launch(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    provider = FakeProvider([])
    launches = []

    def capture_roam(target, adapter, minutes, *args):
        launches.append((target, adapter, minutes))
        return {"ok": False, "error": "Roam intercepted by the test."}

    monkeypatch.setattr(ArgusConfig, "make_provider", lambda *args, **kwargs: provider)
    monkeypatch.setattr(api, "start_roam", capture_roam)
    box = page.locator("#input")
    box.fill("can you roam through cascadeai.in through a browser for 5 minutes?")
    box.press("Enter")

    page.get_by_text("Explore https://cascadeai.in", exact=True).wait_for()
    review = page.locator("#followups.action-review")
    review.get_by_text("Browser", exact=False).wait_for()
    review.get_by_text("5 minutes", exact=False).wait_for()
    start = review.get_by_role("button", name="Start Roam", exact=True)
    start.wait_for()
    assert not provider.calls and not launches and not api._jobs

    start.click()
    page.get_by_text("Roam intercepted by the test.", exact=True).wait_for()
    assert launches == [("https://cascadeai.in", "browser", 5)]


def test_roam_browser_form_accepts_a_domain_without_a_scheme(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    page.set_default_timeout(8000)
    launched = []

    def capture(job, cfg):
        launched.append((job["target"], job["adapter"], job["minutes"]))
        job.update(running=False, status="done", stopped_reason="Test completed")

    monkeypatch.setattr(api, "_roam_worker", capture)
    page.get_by_role("button", name="Start Roam", exact=True).first.click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_label("Target type").select_option("browser")
    dialog.get_by_label("Website URL").fill("cascadeai.in/Path?q=One")
    dialog.get_by_label("Duration (minutes)").fill("5")
    dialog.get_by_role("button", name="Start Roam", exact=True).click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='roam' && !m.snap.running)")
    assert launched == [("https://cascadeai.in/Path?q=One", "browser", 5)]


def test_browser_roam_chat_clicks_local_page_and_verifies_evidence(desktop_browser, monkeypatch):
    from functools import partial

    from argus.tokens import Budget

    page, api, project = desktop_browser
    site = project / "synthetic-site"
    site.mkdir()
    (site / "index.html").write_text(
        """<title>Roam fixture</title>
        <button onclick="this.textContent='Sample opened'">Open sample</button>"""
    )
    provider = FakeProvider(['{"action":"click","element_id":0}'])

    def scripted_provider(self, tracker=None):
        if tracker is not None:
            provider.tracker = tracker
        return provider

    # Each scripted turn costs 120 tokens. Permit one click and observe its result.
    monkeypatch.setattr(ArgusConfig, "make_provider", scripted_provider)
    monkeypatch.setattr(ArgusConfig, "make_budget", lambda self, tracker, **kwargs:
                        Budget(max_seconds=15, max_tokens=121, tracker=tracker))
    handler = partial(SimpleHTTPRequestHandler, directory=site)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            host = f"127.0.0.1:{server.server_port}"
            box = page.locator("#input")
            box.fill(f"roam through {host} through a browser for 5 minutes?")
            box.press("Enter")
            page.get_by_text(f"Explore http://{host}", exact=True).wait_for()
            assert not api._jobs and not provider.calls
            page.locator("#followups").get_by_role("button", name="Start Roam", exact=True).click()
            page.wait_for_function("state.conv.msgs.some(m=>m.kind==='roam' && !m.snap.running)",
                                   timeout=30000)
        finally:
            server.shutdown()

    snap = page.evaluate("state.conv.msgs.find(m=>m.kind==='roam').snap")
    assert (snap["target"], snap["adapter"], snap["env"], snap["minutes"]) == (
        f"http://{host}", "browser", "local", 5)
    assert snap["status"] == "done", snap["stopped_reason"]
    assert snap["actions_taken"] == 1
    assert "Open sample" in provider.calls[0]["user"]
    assert "Sample opened" in provider.calls[1]["user"]
    card = page.locator(".card").filter(has_text=f"Roamed http://{host}")
    card.get_by_text("Finished", exact=True).wait_for()
    card.get_by_role("button", name="Evidence", exact=True).click()
    page.get_by_text("Manifest verified", exact=False).wait_for()
    assert api.evidence(snap["evidence_key"])["state"] == "bound_verified"


def test_zero_duration_chat_shows_explanation_without_starting_roam(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    monkeypatch.setattr(ArgusConfig, "make_provider", lambda self, tracker=None:
                        FakeProvider([json.dumps({"intent": "roam", "args": {"target": "notepad.exe"}})]))
    calls = []
    monkeypatch.setattr(api, "start_roam", lambda *args, **kwargs: calls.append(args) or {"ok": False})
    page.evaluate("sendText('roam notepad.exe for 0 minutes')")
    assert not calls and api._jobs == {}
    page.get_by_text("Roam duration must be greater than zero", exact=False).wait_for()
    assert not page.evaluate("state.conv.msgs.some(m=>m.kind==='roam')")


def test_knowledge_card_displays_actual_json_fallback(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    cfg = api._config()
    cfg.knowledge.enabled = True
    cfg.knowledge.type = "docker"
    monkeypatch.setattr(api, "_config", lambda *args, **kwargs: cfg)
    monkeypatch.setattr("argus.knowledge._start_docker_qdrant", lambda *args, **kwargs: None)
    graph = cfg.argus_dir / "knowledge" / "notepad-exe.graph.json"
    graph.parent.mkdir()
    graph.write_text('{"nodes": {}, "edges": []}')
    page.evaluate("execute(I('knowledge',{action:'show',target:'notepad.exe'}))")
    page.get_by_text("JSON graph · keyword retrieval · no vector backend · fallback from docker", exact=True).wait_for()
    assert page.evaluate("state.conv.msgs.find(m=>m.kind==='knowledge').k.backend").startswith("JSON graph")


@pytest.mark.parametrize("action,text,method", [
    ("stop", "you should not stop the run", "stop"),
    ("init", "no need to initialize the Argus project", "init_project"),
    ("save_test", "I would rather not save this draft", "save_test"),
    ("write_test", "I shouldn’t create a test for login", "draft_test"),
    ("roam", "roam notepad.exe for 300 minutes", "start_roam"),
])
def test_negated_actions_and_over_limit_roam_never_call_mutating_api(desktop_browser, monkeypatch, action, text, method):
    page, api, _ = desktop_browser
    monkeypatch.setattr(ArgusConfig, "make_provider", lambda *args, **kwargs:
                        FakeProvider([json.dumps({"intent": action, "args": {"target": "notepad.exe"}})]))
    calls = []
    monkeypatch.setattr(api, method, lambda *args, **kwargs: calls.append(args) or {"ok": False})
    page.evaluate("text => sendText(text)", text)
    assert not calls and api._jobs == {}
    assert page.evaluate("state.conv.msgs.some(m=>m.role==='argus' && m.kind==='text')")


def test_repeated_run_cards_and_saved_history_remain_distinct(desktop_browser, monkeypatch):
    from argus.engine.results import RunResult
    page, api, project = desktop_browser
    (project / ".argus" / "repeat.test.yaml").write_text(CLI_SPEC)
    original = RunResult.save
    def save_same_second(result, project_dir):
        result.started_at = 1700000000.0
        return original(result, project_dir)
    monkeypatch.setattr(RunResult, "save", save_same_second)
    page.evaluate("runChip('Run twice', I('run',{tests:['repeat.test.yaml','repeat.test.yaml']}))")
    page.wait_for_function("state.conv.msgs.filter(m=>m.kind==='run' && m.snap.status==='pass').length===2")
    keys = page.evaluate("state.conv.msgs.filter(m=>m.kind==='run').map(m=>m.snap.key)")
    assert len(set(keys)) == 2 and len(api.recent_runs()) == 2
    page.evaluate("flushConversations()")
    saved = [m for c in api.load_conversations() for m in c["msgs"] if m["kind"] == "run"]
    assert len(saved) == 2 and {m["snap"]["key"] for m in saved} == set(keys)


def test_chat_run_draft_evidence_watch_and_keyboard(desktop_browser):
    page, api, project = desktop_browser
    page.locator("#tools-btn").click()
    assert page.locator("#tools-menu button").first.evaluate("e=>e===document.activeElement")
    page.keyboard.press("ArrowDown")
    page.keyboard.press("Escape")
    assert page.locator("#tools-btn").evaluate("e=>e===document.activeElement")
    page.locator("#input").fill("/help")
    page.locator("#input").press("Enter")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='help')")
    page.evaluate("runChip('Run smoke', I('run', {tests:['smoke.test.yaml']}))")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='run' && m.snap.status==='pass')")
    page.locator(".card").get_by_role("button", name="Evidence", exact=True).click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='evidence' && m.e.verified)")
    run = page.evaluate("state.conv.msgs.find(m=>m.kind==='run').snap")
    assert api.evidence(run["key"])["state"] == "bound_verified"
    assert run["result"]["tokens"]["calls"] == 0
    page.evaluate("runChip('Draft a test', I('write_test', {description:'Script says OK'}))")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='spec')")
    draft = page.evaluate("state.conv.msgs.find(m=>m.kind==='spec').draft")
    assert not (project / ".argus" / draft["file"]).exists()
    page.evaluate("execute(I('dry_run', {tests:'draft',draft:state.conv.msgs.find(m=>m.kind==='spec').draft.id}))")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='dry')")
    page.locator(".card").get_by_role("button", name="Review draft", exact=True).click()
    page.get_by_role("button", name="Save test", exact=True).click()
    page.wait_for_function("state.conv.msgs.find(m=>m.kind==='spec').draft.saved")
    assert (project / ".argus" / draft["file"]).is_file()
    page.locator("#workspace-close").click()
    page.evaluate("runChip('Watch', I('watch', {action:'start'}))")
    page.wait_for_function("state.watchOn")
    file = project / ".argus" / "smoke.test.yaml"
    file.write_text(file.read_text() + "\n# watch regression\n")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='watch' && m.watch.events.some(e=>e.status==='pass'))", timeout=30000)
    page.evaluate("execute(I('watch',{action:'stop'}))")
    page.wait_for_function("!state.watchOn")
    assert page.locator(".box-row").evaluate("e=>e.scrollWidth<=e.clientWidth")


def test_workspace_creates_edits_runs_and_verifies_command_test(desktop_browser):
    page, api, project = desktop_browser
    page.locator('[data-nav="tests"]').click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="New test").click()
    dialog.get_by_label("Test name").fill("Workspace execution")
    dialog.get_by_label("Command", exact=True).fill(
        "cmd.exe /d /c echo Workspace ready" if os.name == "nt" else "/bin/echo Workspace ready")
    dialog.get_by_role("button", name="Add check").click()
    dialog.get_by_label("Check 2", exact=True).select_option("stdout_contains")
    dialog.get_by_label("Expected value for step 2").fill("Workspace ready")
    dialog.get_by_role("button", name="Save & run", exact=True).click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='run' && m.snap.status==='pass')")
    assert (project / ".argus" / "workspace-execution.test.yaml").is_file()
    page.locator('[data-nav="history"]').click()
    dialog.get_by_role("button", name="Evidence").click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='evidence' && m.e.verified)")
    page.locator('[data-nav="tests"]').click()
    dialog.get_by_role("button", name="Edit Workspace execution").click()
    assert dialog.get_by_label("Expected value for step 2").input_value() == "Workspace ready"


def test_workspace_editor_shows_and_keeps_what_the_file_says(desktop_browser):
    page, api, project = desktop_browser
    path = project / ".argus" / "hand-written.test.yaml"
    path.write_text("""# Written by hand
name: Hand written
target: {adapter: terminal, launch: "echo ready"}
steps:
  - assert: {within: 60, exit_code_is: 0}
  - assert: {process_running: true}
  - assert: {stdout_contains: ready}
""")
    page.evaluate("refreshTests()")
    page.wait_for_function("state.tests.some(t => t.file === 'hand-written.test.yaml')")
    page.locator('[data-nav="tests"]').click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Edit Hand written").click()
    assert dialog.get_by_label("Test type").input_value() == "cli"
    assert dialog.get_by_label("Check 1", exact=True).input_value() == "exit_code_is"
    assert dialog.get_by_label("Seconds to wait for check 1").input_value() == "60"
    assert dialog.get_by_label("Check 2", exact=True).input_value() == "process_running"
    # An edit is not thrown away by closing the window by accident.
    dialog.get_by_label("Seconds to wait for check 3").fill("9")
    page.evaluate("() => { window.asked = 0; window.confirm = () => { window.asked++; return false; }; }")
    page.locator("#workspace-close").click()
    assert page.evaluate("window.asked") == 1
    assert page.evaluate("flushConversationsForClose()") == {"ok": False}
    page.evaluate("resumeAfterCloseFailure()")
    dialog.get_by_text("this form has unsaved changes", exact=False).wait_for()
    dialog.get_by_role("button", name="Save test", exact=True).click()
    dialog.get_by_text("The form can't keep comments", exact=False).wait_for()
    saved = yaml.safe_load(path.read_text())
    assert saved["target"]["adapter"] == "terminal"
    assert saved["steps"] == [
        {"assert": {"within": 60, "exit_code_is": 0}}, {"assert": {"process_running": True}},
        {"assert": {"stdout_contains": "ready", "within": 9}},
    ]
    page.locator("#workspace-close").click()
    assert page.evaluate("window.asked") == 1 and not page.locator("#workspace-dialog").is_visible()


def test_reviewing_the_latest_draft_opens_that_draft(desktop_browser):
    page, _, _ = desktop_browser
    page.evaluate("execute(I('write_test', {description: 'echo'}))")
    page.wait_for_function("state.conv.msgs.some(m => m.kind === 'spec')")
    page.evaluate("execute(I('dry_run', {tests: 'draft'}))")
    page.wait_for_function("state.conv.msgs.some(m => m.kind === 'dry')")
    assert page.evaluate("state.conv.followups[0].label") == "Review draft"
    page.evaluate("execute(state.conv.followups[0].intent)")
    dialog = page.get_by_role("dialog")
    dialog.get_by_text("Review test draft", exact=True).wait_for()
    name = page.evaluate("state.conv.msgs.find(m => m.kind === 'spec').draft.name")
    page.wait_for_function("document.querySelector('#workspace-content [name=name]')")
    assert name and dialog.get_by_label("Test name").input_value() == name


def test_workspace_history_counts_unproven_steps(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    monkeypatch.setattr(api, "recent_runs", lambda limit=20: [
        {"id": "history:x.json", "test": "x.test.yaml", "status": "pass", "steps": "2/2", "duration": 1,
         "tokens": 5, "provider": "p", "started_at": 1, "evidence_key": None, "retained": False, "unproven": 1}])
    page.locator('[data-nav="history"]').click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_text("Passed · 1 unproven", exact=True).wait_for()
    dialog.get_by_text("2/2 steps passed", exact=False).wait_for()


def test_workspace_configuration_and_capsule_preflight(desktop_browser):
    page, api, _ = desktop_browser
    page.locator("#settings-btn").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_label("Provider", exact=True).select_option("gemini")
    dialog.get_by_label("Model or deployment ID").fill("ui-test-model")
    dialog.get_by_label("Use as the default provider").check()
    dialog.get_by_role("button", name="Save model settings").click()
    dialog.get_by_text("Model settings saved.").wait_for()
    assert api.app_info()["model"] == "ui-test-model"
    dialog.get_by_role("button", name="Capsules", exact=True).click()
    dialog.get_by_role("button", name="Build from ISO", exact=True).click()
    dialog.get_by_label("Operating system").select_option("windows-11")
    dialog.get_by_text("Publishing Windows 11 ISO builds is blocked", exact=False).wait_for()
    assert dialog.get_by_role("button", name="Build verified image").is_disabled()


def test_desktop_controls_persist_and_show_effective_values(desktop_browser):
    page, api, project = desktop_browser
    page.set_default_timeout(4500)
    page.get_by_role("button", name="New test", exact=True).first.wait_for()
    page.locator("#settings-btn").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Memory", exact=True).click()
    dialog.get_by_label("Memory backend").select_option("json")
    dialog.get_by_label("Memory folder").fill("local-data")
    dialog.get_by_label("Store observations").check()
    dialog.get_by_role("button", name="Save memory").click()
    dialog.get_by_text("Memory settings saved.").wait_for()
    assert api.app_info()["memory"] is True
    dialog.get_by_role("button", name="Machine", exact=True).click()
    dialog.get_by_label("Virtual CPUs").fill("3")
    dialog.get_by_label("Memory (MB)").fill("4096")
    dialog.get_by_role("button", name="Save machine").click()
    dialog.get_by_text("Machine settings saved.").wait_for()
    assert api.desktop_settings()["capsule"]["cpu_count"] == 3
    dialog.get_by_role("button", name="Project", exact=True).click()
    dialog.get_by_label("Time budget").fill("12")
    dialog.get_by_role("button", name="Save project defaults").click()
    dialog.get_by_text("Project defaults saved.").wait_for()
    page.keyboard.press("Escape")
    page.keyboard.press("Control+,")
    dialog.get_by_role("button", name="Memory", exact=True).click()
    assert dialog.get_by_label("Memory folder").input_value() == "local-data"
    assert page.evaluate("document.querySelector('.workspace-content').scrollWidth <= document.querySelector('.workspace-content').clientWidth")
    assert api.app_info()["time_minutes"] == 12


def test_roam_history_shows_actions_and_verified_evidence(desktop_browser):
    from argus.engine.roam import roam
    from argus.tokens import Budget
    from tests.conftest import FakeAdapter, FakeProvider

    page, api, project = desktop_browser
    provider = FakeProvider(['{"action":"click","element_id":2}'])
    roam("sample.exe", provider, FakeAdapter(), Budget(max_tokens=121, tracker=provider.tracker),
         project / ".argus/roam/20261223-101010-11111111", project_dir=project)
    page.locator('[data-nav="history"]').click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_text("Roam · sample.exe", exact=True).wait_for(timeout=5000)
    dialog.get_by_role("button", name="Details").click()
    dialog.get_by_text("Action 1 · click", exact=True).wait_for(timeout=5000)
    assert "assertions evaluated" not in dialog.inner_text()
    dialog.get_by_role("button", name="Evidence", exact=True).click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='evidence' && m.e.verified)")


def test_home_smoke_to_history_and_review_without_chat(desktop_browser):
    page, api, project = desktop_browser
    page.set_default_timeout(5000)
    page.get_by_role("button", name="Run smoke test", exact=True).click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='run' && m.snap.status==='pass')", timeout=20000)
    page.get_by_text("No model needed", exact=False).first.wait_for()
    page.locator('[data-nav="history"]').click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Details").click()
    dialog.get_by_text("2 assertions", exact=False).wait_for()
    dialog.get_by_role("button", name="Evidence", exact=True).click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='evidence' && m.e.verified)")


@pytest.mark.parametrize("args", [[], ["--profile", "User one"]])
def test_roam_form_forwards_all_values_through_the_native_bridge(desktop_browser, monkeypatch, args):
    """Use pywebview's actual function generator, including its JavaScript parameter names."""
    import inspect
    from importlib.resources import files

    pytest.importorskip("webview")
    page, api, _ = desktop_browser
    page.set_default_timeout(6000)
    params = list(inspect.signature(api.start_roam).parameters)
    native_js = files("webview").joinpath("js", "api.js").read_text(encoding="utf-8")
    page.evaluate("() => { window.testBridge = window.pywebview.api; }")
    page.add_script_tag(content=native_js % {"token": "local-test", "platform": "edgechromium"})
    page.evaluate("""params => {
      const bridge = window.pywebview;
      const replies = new Map();
      bridge._checkValue = (_, resolve, reject, id) => replies.set(id, {resolve, reject});
      bridge._jsApiCallback = (name, values, id) => {
        window.forwarded = values;
        const {resolve, reject} = replies.get(id);
        replies.delete(id);
        window.testBridge[name](...values).then(resolve, reject);
      };
      bridge._createApi([{func: "start_roam", params}]);
      const roam = bridge.api.start_roam;
      bridge.api = new Proxy(window.testBridge, {get: (target, key) =>
        key === "start_roam" ? roam : target[key]});
    }""", params)
    launched = []

    def capture(job, cfg):
        launched.append(job["target"])
        job.update(running=False, status="done", stopped_reason="Test completed")

    monkeypatch.setattr(api, "_roam_worker", capture)
    page.get_by_role("button", name="Start Roam", exact=True).first.click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_label("Target type").select_option("desktop-gui")
    dialog.get_by_label("Application to launch").fill("notepad.exe")
    dialog.get_by_label("Duration (minutes)").fill("1")
    if args:
        dialog.get_by_text("Launch arguments", exact=True).click()
        dialog.get_by_label("Arguments", exact=True).fill("\n".join(args))
    dialog.get_by_role("button", name="Start Roam", exact=True).click()
    page.wait_for_function("Array.isArray(window.forwarded)")
    assert page.evaluate("window.forwarded") == ["notepad.exe", "desktop-gui", 1, False, {}, args]
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='roam')")
    assert len(launched) == 1 and launched[0].startswith("notepad.exe")
    assert not args or "User one" in launched[0]


def test_chatgpt_plan_is_separate_from_api_keys(desktop_browser, monkeypatch):
    page, api, project = desktop_browser
    page.set_default_timeout(6500)
    connected = []
    monkeypatch.setattr(api, "chatgpt_profiles", lambda: {"ok": True, "accounts": connected, "selected": ""})

    def login(account=""):
        connected.append({"id": "sample", "label": "Sample account", "connected": True})
        return {"ok": True, "account": "sample", "first": False}

    monkeypatch.setattr(api, "chatgpt_login", login)
    monkeypatch.setattr(api, "chatgpt_models", lambda account: {
        "ok": True, "models": [{"id": "model-slug", "label": "Plan model"}]})
    page.locator("#settings-btn").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_label("Provider", exact=True).select_option("chatgpt")
    assert not dialog.get_by_label("API key", exact=True).count()
    dialog.get_by_role("button", name="Continue with ChatGPT").click()
    dialog.get_by_label("ChatGPT model").select_option("model-slug")
    assert dialog.get_by_label("ChatGPT account").input_value() == "sample"
    assert dialog.get_by_role("button", name="Manage usage").is_visible()
    assert dialog.get_by_role("button", name="Save model settings").is_enabled()


def test_workspace_home_and_unsaved_changes(desktop_browser):
    page, api, project = desktop_browser
    page.set_default_timeout(5000)
    page.get_by_role("button", name="New test", exact=True).first.click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_label("Test name").fill("Still editing")
    page.once("dialog", lambda prompt: prompt.dismiss())
    page.keyboard.press("Escape")
    assert dialog.is_visible()
    assert dialog.get_by_label("Test name").input_value() == "Still editing"
    page.once("dialog", lambda prompt: prompt.accept())
    dialog.get_by_role("button", name="Back to tests").click()
    dialog.get_by_role("button", name="New test").wait_for()
    page.keyboard.press("Escape")
    page.locator("#settings-btn").click()
    dialog.get_by_label("Model or deployment ID").fill("keep-my-draft")
    page.once("dialog", lambda prompt: prompt.dismiss())
    dialog.get_by_role("button", name="Project", exact=True).click()
    assert dialog.get_by_label("Model or deployment ID").input_value() == "keep-my-draft"
    page.once("dialog", lambda prompt: prompt.accept())
    page.keyboard.press("Escape")
    page.locator("#help-btn").click()
    page.get_by_role("button", name="Workspace home").click()
    page.get_by_role("button", name="Run smoke test").wait_for()


@pytest.mark.skipif(os.name != "nt", reason="Windows UI Automation")
def test_visual_editor_runs_owned_desktop_application(desktop_browser):
    import sys
    from pathlib import Path

    pytest.importorskip("win32gui")
    pytest.importorskip("pywinauto")
    page, api, project = desktop_browser
    fixture = Path(__file__).parent / "fixtures" / "windows_uia_target.py"
    page.get_by_role("button", name="New test", exact=True).first.click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_label("Test type").select_option("desktop-gui")
    dialog.get_by_label("Test name").fill("Desktop window")
    dialog.get_by_label("Application to launch").fill(sys.executable)
    dialog.get_by_text("Launch arguments", exact=True).click()
    dialog.get_by_label("Arguments", exact=True).fill(str(fixture) + "\nArgus desktop fixture")
    dialog.get_by_label("Check 1", exact=True).select_option("window_title_contains")
    dialog.get_by_label("Expected value for step 1").fill("Argus desktop fixture")
    dialog.get_by_role("button", name="Save & run", exact=True).click()
    page.wait_for_function("""state.conv.msgs.some(m=>m.kind==='run'
        && ['pass','fail','error','cancelled'].includes(m.snap.status))""", timeout=35000)
    assert page.evaluate("state.conv.msgs.find(m=>m.kind==='run').snap.status") == "pass", (
        page.locator("#thread").inner_text())


def test_visual_editor_runs_a_local_website_without_a_model(desktop_browser, monkeypatch):
    page, api, project = desktop_browser
    fixture = project / "small page.html"
    fixture.write_text("<title>Argus local fixture</title><h1>Ready to test</h1>")

    def no_calls(*args, **kwargs):
        raise AssertionError("Checking page title should not need a model")

    monkeypatch.setattr(ArgusConfig, "make_provider", no_calls)
    page.get_by_role("button", name="New test", exact=True).first.click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_label("Test type").select_option("browser")
    dialog.get_by_label("Test name").fill("Local website")
    dialog.get_by_label("Website URL").fill(fixture.as_uri())
    dialog.get_by_label("Expected value for step 1").fill("Argus local fixture")
    dialog.get_by_role("button", name="Save & run", exact=True).click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='run' && m.snap.status==='pass')", timeout=20000)
    assert (project / ".argus" / "local-website.test.yaml").exists()
    page.locator('[data-nav="history"]').click()
    dialog.get_by_role("button", name="Evidence", exact=True).click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='evidence' && m.e.verified)")


def test_memory_service_check_never_saves_untested_values(desktop_browser, monkeypatch):
    page, api, project = desktop_browser
    before = api.desktop_settings()["revision"]
    monkeypatch.setattr(api, "check_embeddings", lambda values: {
        "ok": values.get("embedding_backend") == "ollama", "dimensions": 768})
    page.locator("#settings-btn").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Memory", exact=True).click()
    dialog.get_by_label("Memory backend").select_option("semantic")
    dialog.get_by_label("Embedding model", exact=True).fill("test-embed")
    dialog.get_by_role("button", name="Check embedding model").click()
    dialog.get_by_text("Received a vector with 768 dimensions.").wait_for()
    assert api.desktop_settings()["revision"] == before
    dialog.get_by_role("button", name="Save memory settings").click()
    dialog.get_by_text("Memory settings saved.").wait_for()
    assert api.desktop_settings()["knowledge"]["embedding_model"] == "test-embed"


def test_browser_adapter_can_launch_again_after_close(desktop_browser):
    page, _, _ = desktop_browser
    url = page.url

    def launch_twice():
        adapter = BrowserAdapter()
        for _ in range(2):
            adapter.launch(url)
            try:
                assert adapter.observe(include_screenshot=False).window_title == "Argus"
            finally:
                adapter.close()

    with ThreadPoolExecutor(max_workers=1) as worker:
        worker.submit(launch_twice).result(timeout=30)


def test_reload_restores_live_watch_and_handles_missing_jobs_and_corrupt_cards(desktop_browser):
    page, api, project = desktop_browser
    page.evaluate("runChip('Watch', I('watch', {action:'start'}))")
    api.save_conversations(page.evaluate("allConversations()"))
    page.reload()
    page.wait_for_function("state.watchOn && state.conversations.length > 0")
    page.locator("#stop-btn").wait_for(state="visible")
    api.watch_stop()
    api.save_conversations([{"id": "restored", "title": "Interrupted test", "seq": 3,
        "msgs": [{"id": "restored:1", "role": "argus", "kind": "run"},
                 {"id": "restored:2", "role": "argus", "kind": "run", "idx": 0,
                  "job": "missing", "meta": {"running": True},
                  "snap": {"status": "running", "steps": [], "planned": []}}]}])
    page.reload()
    page.wait_for_function("state.conversations.some(c=>c.id==='restored')")
    page.get_by_role("button", name="Interrupted test", exact=True).click()
    page.get_by_text("This saved result could not be restored.", exact=False).wait_for()
    page.get_by_text("Outcome unknown", exact=True).wait_for()
    page.wait_for_function("document.getElementById('stop-btn').hidden")


def test_reload_reattaches_same_active_job_without_starting_another(desktop_browser):
    page, api, project = desktop_browser
    slow = project / ".argus" / "slow.test.yaml"
    slow.write_text(CLI_SPEC.replace("print(123)", "import time; time.sleep(4); print(123)"))
    page.evaluate("runChip('Run slow', I('run',{tests:['slow.test.yaml']}))")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='run' && m.meta.running)")
    job_id = page.evaluate("state.conv.msgs.find(m=>m.kind==='run').job")
    api.save_conversations(page.evaluate("allConversations()"))
    page.reload()
    page.wait_for_function("state.conversations.some(c=>c.msgs.some(m=>m.kind==='run' && m.meta.running))")
    page.locator("#stop-btn").wait_for(state="visible")
    page.wait_for_function("state.conversations.some(c=>c.msgs.some(m=>m.kind==='run' && m.snap.status==='pass'))")
    assert api._active_job == job_id
    assert len(api._jobs) == 1


def test_provider_environment_and_unavailable_knowledge_are_visible(desktop_browser):
    page, api, project = desktop_browser
    config = project / ".argus" / "config.yaml"
    original = config.read_bytes()
    page.locator("#model-btn").click()
    page.locator("#model-menu").get_by_role("menuitemradio", name=re.compile("^openai")).click()
    page.wait_for_function("state.info.provider==='openai'")
    page.evaluate("execute(I('providers'))")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='providers' && m.status.ok)")
    page.locator("#env-btn").click()
    page.get_by_role("menuitemradio", name=re.compile("^Capsule · auto")).click()
    page.wait_for_function("state.info.environment==='capsule'")
    page.evaluate("execute(I('environment'))")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='env' && m.env.rows.some(r=>r.v==='not ready'))")
    page.get_by_text("No VM was created.", exact=False).wait_for()
    page.evaluate("execute(I('environment',{environment:'local'}))")
    page.evaluate("execute(I('tokens'))")
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='tokens')")
    page.evaluate("execute(I('knowledge',{action:'show'}))")
    page.get_by_text("The knowledge store is disabled", exact=False).wait_for()
    assert config.read_bytes() == original
    assert api._jobs == {}
    # An API error after opening the model menu must be rendered, not become
    # an unhandled promise rejection containing a credential-bearing YAML line.
    page.locator("#model-btn").click()
    config.write_text("providers: [\napi_key: sentinel-secret\n")
    page.locator("#model-menu").get_by_role("menuitemradio", name=re.compile("^anthropic")).click()
    page.get_by_text("Open Settings to recover this project.", exact=False).wait_for()
    assert "sentinel-secret" not in page.locator("body").inner_text()


def test_watch_updates_hidden_conversation_and_persists_final_stop_snapshot(desktop_browser):
    page, api, project = desktop_browser
    page.evaluate("runChip('Watch these tests', I('watch',{action:'start'}))")
    owner = page.evaluate("state.conv.id")
    page.evaluate("newChat()")
    # A settled rerun belongs to the watch ID in the older conversation.
    api._watch["events"].append({"at": "12:00:00", "file": "smoke.test.yaml",
                                 "status": "pass", "summary": "2/2 steps passed"})
    page.wait_for_function("allConversations().some(c=>c.msgs.some(m=>m.kind==='watch' && m.watch.events.length===1))")
    page.evaluate("execute(I('watch',{action:'stop'}))")
    page.wait_for_function("allConversations().some(c=>c.msgs.some(m=>m.kind==='watch' && !m.watch.running && m.watch.events.length===1))")
    assert page.evaluate("state.conv.msgs.some(m=>m.kind==='watch')") is False
    page.evaluate("flushConversations()")
    saved = next(c for c in api.load_conversations() if c["id"] == owner)
    watch = next(m["watch"] for m in saved["msgs"] if m["kind"] == "watch")
    assert not watch["running"] and watch["events"][0]["status"] == "pass"
    page.reload()
    page.wait_for_function("state.info && state.conversations.length > 0")
    page.evaluate("openConversation(" + json.dumps(owner) + ")")
    assert page.evaluate("state.conv.msgs.find(m=>m.kind==='watch').watch.running") is False


def test_close_flush_cancels_debounce_and_saves_latest_after_older_inflight_save(desktop_browser):
    page, api, project = desktop_browser
    page.evaluate("""() => {
      const real = window.pywebview.api;
      window.saveCalls = [];
      window.releaseFirstSave = null;
      window.pywebview.api = new Proxy(real, {get: (target, key) => key === 'save_conversations' ? async (chats) => {
        window.saveCalls.push(chats);
        if (window.saveCalls.length === 1) await new Promise(resolve => window.releaseFirstSave = resolve);
        return target.save_conversations(chats);
      } : target[key]});
      sayIn(state.conv, 'First snapshot');
      flushConversations();
    }""")
    page.wait_for_function("window.releaseFirstSave !== null")
    page.evaluate("""() => {
      sayIn(state.conv, 'Latest response just before close');
      scheduleSave();
      window.closeResult = null;
      flushConversationsForClose().then(r => window.closeResult = r);
    }""")
    assert page.evaluate("window.closeResult") is None
    page.evaluate("window.releaseFirstSave()")
    page.wait_for_function("window.closeResult && window.closeResult.ok")
    assert len(page.evaluate("window.saveCalls")) == 2
    saved = api.load_conversations()
    assert saved[0]["msgs"][-1]["text"] == "Latest response just before close"
    assert page.evaluate("document.getElementById('input').disabled")
    page.reload()
    page.wait_for_function("state.conversations.some(c=>c.msgs.some(m=>m.text==='Latest response just before close'))")


def test_failed_close_save_returns_failure_and_can_retry(desktop_browser):
    page, api, project = desktop_browser
    page.evaluate("""() => {
      window.realBridge = window.pywebview.api;
      window.pywebview.api = new Proxy(window.realBridge, {get: (target,key) =>
        key === 'save_conversations' ? async () => ({ok:false}) : target[key]});
      sayIn(state.conv, 'Keep this response');
      scheduleSave();
    }""")
    assert page.evaluate("flushConversationsForClose()") == {"ok": False}
    # Native close rejection tells the webview to resume; the failure is visible.
    page.evaluate("window.dispatchEvent(new Event('argusclosesavefailed'))")
    page.get_by_text("This window stayed open because", exact=False).wait_for()
    assert not page.evaluate("state.closing")
    assert not page.locator("#input").is_disabled()
    page.evaluate("() => { window.pywebview.api = window.realBridge; }")
    assert page.evaluate("flushConversationsForClose()") == {"ok": True}
    assert any(m.get("text") == "Keep this response" for c in api.load_conversations() for m in c["msgs"])


def test_invalid_forced_environment_is_visible_and_cannot_run_local(desktop_browser, monkeypatch):
    page, api, project = desktop_browser
    monkeypatch.setenv("ARGUS_EXECUTION_ENVIRONMENT", "capusle")
    page.reload()
    page.wait_for_function("state.info && !state.info.ok")
    assert page.locator("#env-btn").inner_text() == "Check environment"
    page.get_by_text("ARGUS_EXECUTION_ENVIRONMENT must be local or capsule", exact=False).wait_for()
    page.evaluate("runChip('Run smoke', I('run',{tests:['smoke.test.yaml']}))")
    page.wait_for_function("state.conv.msgs.some(m=>m.error && m.text.includes('ARGUS_EXECUTION_ENVIRONMENT'))")
    assert api._jobs == {}


@pytest.mark.parametrize("action,method", [("knowledge", "knowledge"), ("switch_provider", "set_provider")])
def test_close_waits_for_pending_provider_or_knowledge_response(desktop_browser, action, method):
    page, api, project = desktop_browser
    page.evaluate("""({action,method}) => {
      const real = window.pywebview.api;
      window.releaseResponse = null;
      window.pywebview.api = new Proxy(real, {get:(target,key) => key===method ? async (...args) => {
        await new Promise(resolve=>window.releaseResponse=resolve);
        return target[key](...args);
      } : target[key]});
      runChip('Pending response', I(action, action==='knowledge' ? {action:'show'} : {provider:'anthropic'}));
    }""", {"action": action, "method": method})
    page.wait_for_function("window.releaseResponse !== null")
    assert page.evaluate("state.pendingActions") == 1
    assert page.evaluate("flushConversationsForClose()") == {"ok": False}
    page.evaluate("window.releaseResponse()")
    page.wait_for_function("state.pendingActions === 0")
    assert page.evaluate("flushConversationsForClose()") == {"ok": True}
    saved = api.load_conversations()
    messages = saved[0]["msgs"]
    assert messages[-1]["role"] == "argus" and messages[-1]["kind"] != "thinking"
    assert any(m.get("text") == "Pending response" for m in messages)


@pytest.mark.parametrize("entry", ["card", "followup"])
@pytest.mark.parametrize("outcome", ["draft", "error"])
def test_regression_draft_pending_owner_autosave_and_reload(desktop_browser, entry, outcome):
    page, api, project = desktop_browser
    page.evaluate("""({entry,outcome}) => {
      const real=window.pywebview.api;
      window.stubRelease=null; window.savedDraft=false; window.stubArgs=null;
      window.pywebview.api=new Proxy(real,{get:(target,key)=>{
        if(key==='regression_stub') return async(...args)=>{
          window.stubArgs=args;
          await new Promise(resolve=>window.stubRelease=resolve);
          if(outcome==='error') throw new Error('Draft unavailable; try again');
          return {ok:true,id:'round-five-draft',name:'Regression',filename:'regression.test.yaml',
            yaml:'name: Regression\\ntarget:\\n  adapter: cli\\n  launch: echo ready\\nsteps:\\n  - assert:\\n      exit_code_is: 0\\n',notes:[]};
        };
        if(key==='save_conversations') return async(chats)=>{
          const r=await target[key](chats);
          window.savedDraft=chats.some(c=>c.msgs.some(m=>m.kind==='spec' || (m.error && m.text.includes('Draft unavailable'))));
          return r;
        };
        return target[key];
      }});
      const snap={id:'roam-round-five',target:'echo ready',adapter:'cli',env_label:'Local',
        running:false,status:'pass',started_at:1,ended_at:2,minutes:1,tokens:0,memory:true,
        log:[],findings:[],regressions:['regression.test.yaml']};
      push({role:'argus',kind:'roam',snap});
      if(entry==='followup') followupsAfter(state.conv,state.conv.msgs.at(-1));
    }""", {"entry": entry, "outcome": outcome})
    owner = page.evaluate("state.conv.id")
    if entry == "card":
        page.get_by_role("button", name="Write regression test", exact=True).click()
    else:
        page.locator("#followups").get_by_role("button", name="Turn finding 1 into a test", exact=True).click()
    page.wait_for_function("window.stubRelease !== null")
    assert page.evaluate("window.stubArgs") == ["roam-round-five", 0, "regression.test.yaml"]
    assert page.evaluate("state.pendingActions") == 1
    assert page.evaluate("state.conv.msgs.some(m=>m.kind==='thinking')")
    assert page.evaluate("flushConversationsForClose()") == {"ok": False}
    page.evaluate("newChat()")
    page.evaluate("window.stubRelease()")
    page.wait_for_function("state.pendingActions === 0 && window.savedDraft")
    assert not page.evaluate("state.conv.msgs.some(m=>m.kind==='spec' || m.error)")
    saved = next(c for c in api.load_conversations() if c["id"] == owner)
    assert not any(m["kind"] == "thinking" for m in saved["msgs"])
    if outcome == "draft":
        draft = next(m["draft"] for m in saved["msgs"] if m["kind"] == "spec")
        assert draft["id"] == "round-five-draft" and not draft.get("saved")
        assert any(f.get("intent", {}).get("intent") == "edit_draft" for f in saved["followups"])
        assert not (project / ".argus" / "regression.test.yaml").exists()
    else:
        assert any(m.get("error") and "Draft unavailable" in m["text"] for m in saved["msgs"])
    page.reload()
    page.wait_for_function("id=>state.conversations.some(c=>c.id===id)", arg=owner)
    restored = page.evaluate("id=>state.conversations.find(c=>c.id===id)", owner)
    assert restored["msgs"] == saved["msgs"]


@pytest.mark.parametrize("known", [False, True])
def test_knowledge_roam_chip_requires_original_launch_target(desktop_browser, monkeypatch, known):
    page, api, project = desktop_browser
    monkeypatch.setattr(api, "knowledge", lambda target="": {
        "ok": True, "target": "http-localhost-3000", "launch_target": "http://localhost:3000" if known else None,
        "targets": ["http-localhost-3000"], "backend": "json", "states": 3, "transitions": 2, "bugs": 0, "sessions": 1})
    monkeypatch.setattr(api, "knowledge_reset", lambda target: {"ok": True, "target": target})
    page.evaluate("execute(I('knowledge',{action:'show'}))")
    followups = page.evaluate("state.conv.followups")
    assert any(f["intent"]["args"].get("action") == "export" for f in followups)
    roams = [f for f in followups if f["intent"]["intent"] == "roam"]
    assert len(roams) == int(known)
    if known:
        assert roams[0]["intent"]["args"]["target"] == "http://localhost:3000"
    page.evaluate("() => { window.confirm=()=>true; }")
    page.evaluate("execute(I('knowledge',{action:'reset'}))")
    roams = page.evaluate("state.conv.followups")
    assert len(roams) == int(known)
    if known:
        assert roams[0]["intent"]["args"]["target"] == "http://localhost:3000"


def test_poll_requests_during_a_delayed_tick_cannot_start_parallel_ticks(desktop_browser):
    page, api, project = desktop_browser
    page.wait_for_function("!state.pollInFlight")
    page.evaluate("""() => {
      clearTimeout(state.pollTimer); state.pollTimer=null;
      const real=window.pywebview.api;
      window.pollCalls=0; window.pollActive=0; window.pollMax=0; window.pollRelease=null;
      window.pywebview.api=new Proxy(real,{get:(target,key)=>key==='watch_status'?async()=>{
        window.pollCalls++; window.pollActive++; window.pollMax=Math.max(window.pollMax,window.pollActive);
        await new Promise(resolve=>window.pollRelease=resolve);
        window.pollActive--;
        return {id:'delayed',running:window.pollCalls===1,events:[],settled_count:0};
      }:target[key]});
      state.watchOn=true; poll();
    }""")
    page.wait_for_function("window.pollCalls===1")
    page.evaluate("() => { for(let i=0;i<10;i++) poll(); }")
    page.wait_for_timeout(900)
    assert page.evaluate("window.pollCalls") == 1
    page.evaluate("window.pollRelease()")
    page.wait_for_function("window.pollCalls===2")
    page.evaluate("window.pollRelease()")
    page.wait_for_function("!state.pollInFlight && !state.pollTimer")
    assert page.evaluate("window.pollMax") == 1
    assert page.evaluate("window.pollCalls") == 2


def test_bounded_watch_history_still_refreshes_tests_after_new_completion(desktop_browser):
    page, api, project = desktop_browser
    page.wait_for_function("!state.pollInFlight")
    page.evaluate("""() => {
      clearTimeout(state.pollTimer); state.pollTimer=null;
      const real=window.pywebview.api;
      window.refreshCount=0; refreshTests=async()=>{window.refreshCount++};
      window.pywebview.api=new Proxy(real,{get:(target,key)=>key==='watch_status'?async()=>({
        id:'bounded',running:false,settled_count:201,
        events:Array.from({length:200},(_,i)=>({file:String(i),status:'pass'}))
      }):target[key]});
      state.watchSettled=200; state.watchOn=true; tick();
    }""")
    page.wait_for_function("!state.pollInFlight && state.watchSettled===201")
    assert page.evaluate("window.refreshCount") == 1


def test_close_waits_for_in_flight_poll_before_saving_final_snapshot(desktop_browser):
    page, api, project = desktop_browser
    page.wait_for_function("!state.pollInFlight")
    page.evaluate("""() => {
      clearTimeout(state.pollTimer); state.pollTimer=null;
      const real=window.pywebview.api; let first=true;
      window.pollRelease=null; window.closeResult=null;
      window.pywebview.api=new Proxy(real,{get:(target,key)=>key==='watch_status'?async()=>{
        if(first){ first=false; await new Promise(resolve=>window.pollRelease=resolve); }
        return {id:'close-poll',running:false,settled_count:1,events:[{file:'latest',status:'pass'}]};
      }:target[key]});
      push({role:'argus',kind:'watch',watch:{id:'close-poll',running:true,events:[]}});
      state.watchOn=true; poll();
    }""")
    page.wait_for_function("window.pollRelease !== null")
    page.evaluate("() => { flushConversationsForClose().then(r=>window.closeResult=r); }")
    assert page.evaluate("window.closeResult") is None
    page.evaluate("window.pollRelease()")
    page.wait_for_function("window.closeResult && window.closeResult.ok")
    saved = api.load_conversations()
    watch = next(m["watch"] for c in saved for m in c["msgs"] if m.get("kind") == "watch")
    assert watch["events"][-1] == {"file": "latest", "status": "pass"}
    assert not watch["running"] and page.evaluate("state.pollTimer") is None


def test_in_memory_conversations_are_bounded_but_keep_active_jobs(desktop_browser):
    page, api, project = desktop_browser
    result = page.evaluate("""() => {
      const active = {id: 'busy', title: 'busy', msgs: [{id: 'busy-run', kind: 'run', job: 'j-busy',
                      snap: {status: 'running'}, meta: {running: true}}]};
      state.conversations = [];
      for (let i = 0; i < 40; i++) {
        const c = {id: 'c' + i, title: 'c' + i, msgs: [{id: 'm' + i, kind: 'text', role: 'user', text: 'hi'}]};
        state.conversations.push(c);
        nodeCache.set('m' + i, {v: 1, node: document.createElement('div')});
      }
      state.conversations.push(active);
      newChat();
      state.conv.msgs.push({id: 'now', kind: 'text', role: 'user', text: 'current'});
      newChat();
      return {count: state.conversations.length, ids: state.conversations.map((c) => c.id),
              evicted: nodeCache.has('m39')};
    }""")
    assert result["count"] == 31  # the 30 newest, plus the one that still owns a running job
    assert "busy" in result["ids"] and "c39" not in result["ids"]
    assert not result["evicted"]


def test_saved_conversations_always_include_ones_with_active_jobs(desktop_browser):
    page, api, project = desktop_browser
    saved = page.evaluate("""() => {
      state.conversations = [];
      for (let i = 0; i < 35; i++) state.conversations.push(
        {id: 'c' + i, title: 'c' + i, msgs: [{id: 'm' + i, kind: 'text', role: 'user', text: 'hi'}]});
      state.conversations.push({id: 'busy', title: 'busy', msgs: [{id: 'busy-run', kind: 'run', job: 'j-busy',
        snap: {status: 'running'}, meta: {running: true}}]});
      return persistedConversations().map((c) => c.id);
    }""")
    assert len(saved) == 30 and "busy" in saved
    assert saved[:29] == [f"c{i}" for i in range(29)]


def test_eviction_keeps_conversations_with_in_flight_requests(desktop_browser):
    page, api, project = desktop_browser
    kept = page.evaluate("""() => {
      state.conversations = [];
      for (let i = 0; i < 35; i++) state.conversations.push(
        {id: 'c' + i, title: 'c' + i, msgs: [{id: 'm' + i, kind: 'text', role: 'user', text: 'hi'}]});
      const routing = {id: 'routing', title: 'routing', msgs: [{id: 'r1', kind: 'user', role: 'user', text: 'run it'},
                       {id: 'r2', kind: 'thinking', role: 'argus'}]};
      const acting = {id: 'acting', title: 'acting', msgs: [{id: 'a1', kind: 'user', role: 'user', text: 'draft'}]};
      state.conversations.push(routing, acting);
      convPending.set(acting, 1);
      boundConversations();
      const ids = state.conversations.map((c) => c.id);
      const saved = persistedConversations().map((c) => c.id);
      return {ids, saved};
    }""")
    assert "routing" in kept["ids"] and "acting" in kept["ids"]
    assert "routing" in kept["saved"] and "acting" in kept["saved"] and len(kept["saved"]) == 30


def test_every_busy_conversation_is_saved_and_restored_beyond_the_cap(desktop_browser):
    page, api, project = desktop_browser
    result = page.evaluate("""async () => {
      state.conversations = [];
      for (let i = 0; i < 31; i++) state.conversations.push({id: 'b' + i, title: 'b' + i, msgs: [
        {id: 'bm' + i, kind: 'run', job: 'j' + i, snap: {status: 'running'}, meta: {running: true}}]});
      for (let i = 0; i < 5; i++) state.conversations.push(
        {id: 'i' + i, title: 'i' + i, msgs: [{id: 'im' + i, kind: 'text', role: 'user', text: 'hi'}]});
      const persisted = persistedConversations().map((c) => c.id);
      const r = await flushConversations();
      return {persisted, ok: r.ok};
    }""")
    busy = [f"b{i}" for i in range(31)]
    assert result["ok"] and result["persisted"] == busy
    saved = api.load_conversations()
    assert [c["id"] for c in saved if c["id"] != page.evaluate("state.conv.id")] == busy
    restored = page.evaluate("saved => restoreConversations(saved).map((c) => c.id)", saved)
    assert set(busy) <= set(restored)


def test_close_save_reconciles_a_job_that_finished_after_the_last_poll(desktop_browser):
    page, api, project = desktop_browser
    page.evaluate("""() => {
      const real = window.pywebview.api;
      window.pywebview.api = new Proxy(real, {get: (target, key) => {
        if (key === 'job_status') return async (id) => ({ok: true, id, kind: 'run', running: false,
          env_label: 'Local', provider: 'fake', tokens: 0,
          runs: [{file: 'late.test.yaml', name: 'late', status: 'pass', key: null, result: null,
                  steps: [], planned: [], notes: []}]});
        return target[key];
      }});
      state.conv.msgs.push({id: 'late-user', role: 'user', kind: 'user', text: 'run late'});
      state.conv.msgs.push({id: 'late-run', role: 'argus', kind: 'run', job: 'j-late', idx: 0,
        snap: {file: 'late.test.yaml', status: 'running'}, meta: {running: true}});
    }""")
    owner = page.evaluate("state.conv.id")
    assert page.evaluate("flushConversationsForClose()") == {"ok": True}
    saved = next(c for c in api.load_conversations() if c["id"] == owner)
    card = next(m for m in saved["msgs"] if m["id"] == "late-run")
    assert card["snap"]["status"] == "pass" and not card["meta"]["running"]
    assert saved["followups"]


def test_a_proposal_runs_only_when_its_command_chip_is_clicked(desktop_browser):
    page, api, project = desktop_browser
    page.evaluate("""() => {
      const real = window.pywebview.api;
      window.ranReport = 0;
      window.pywebview.api = new Proxy(real, {get: (target, key) => {
        if (key === 'recent_runs') return async () => { window.ranReport++; return []; };
        return target[key];
      }});
      return execute({intent: 'confirm', args: {proposed: {intent: 'report', args: {}},
                                               command: '/report', summary: 'Show recent runs'}});
    }""")
    assert page.evaluate("window.ranReport") == 0
    assert page.evaluate("state.conv.followups.map(f => f.label)") == ["Show recent runs", "Never mind"]
    page.locator("#followups").get_by_role("button", name="Show recent runs", exact=True).click()
    page.wait_for_function("window.ranReport === 1")
    assert page.evaluate("state.conv.msgs.some(m => m.kind === 'user' && m.text === 'Show recent runs')")


def test_a_chat_whose_job_finishes_late_is_ranked_new_and_kept(desktop_browser):
    page, api, project = desktop_browser
    kept = page.evaluate("""() => {
      state.conversations = [];
      for (let i = 0; i < 35; i++) state.conversations.push(
        {id: 'c' + i, title: 'c' + i, updated: 1000 - i, msgs: [{id: 'm' + i, kind: 'text', role: 'user', text: 'hi'}]});
      const run = {id: 'old-run', kind: 'run', job: 'j-old', idx: 0, snap: {status: 'running'}, meta: {running: true}};
      const old = {id: 'old', title: 'old', updated: 1, msgs: [run]};
      state.conversations.push(old);
      boundConversations();
      const whileBusy = state.conversations.includes(old);
      run.snap = {status: 'pass', file: 'a.test.yaml'}; run.meta = {running: false};
      onFinished([[old, run]]);
      boundConversations();
      return {whileBusy, after: state.conversations.includes(old), saved: persistedConversations().includes(old)};
    }""")
    assert kept == {"whileBusy": True, "after": True, "saved": True}
