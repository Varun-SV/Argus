import json
import os
import shlex
import stat
import subprocess
import sys
import threading
from types import SimpleNamespace

import pytest
import yaml

from argus.adapters import browser_adapter
from argus.adapters.base import Observation
from argus.adapters.cli_adapter import CLIAdapter
from argus.config import DEFAULT_CONFIG, ArgusConfig, load_config
from argus.engine.results import _runs_root
from argus.engine.spec import SpecError, parse_spec
from argus.execution.base import ExecutionEnvironment
from argus.gui import app, project_settings, test_editor
from argus.gui.app import ArgusAPI, _argus_subdir, run_gui
from argus.gui.state import ProjectInUse, ProjectLease
from tests.conftest import FakeProvider
from tests.test_gui_api import _wait


@pytest.fixture(autouse=True)
def private_state(tmp_path_factory, monkeypatch):
    state = tmp_path_factory.mktemp("user")
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(state / "gui"))
    monkeypatch.setattr("argus.secrets.default_secret_dir", lambda: state / "secrets")
    for key in ("ARGUS_PROVIDER", "ARGUS_MODEL", "ARGUS_API_KEY", "ARGUS_BASE_URL",
                "OPENAI_API_KEY", "ARGUS_EXECUTION_ENVIRONMENT"):
        monkeypatch.delenv(key, raising=False)


def test_desktop_setup_runs_project_command_without_hosted_credentials(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    for key in ("ARGUS_PROVIDER", "ARGUS_API_KEY", "OPENAI_API_KEY", "ARGUS_EXECUTION_ENVIRONMENT"):
        monkeypatch.delenv(key, raising=False)
    project = tmp_path / "project"
    project.mkdir()
    api = ArgusAPI(project)
    assert api.init_project()["ok"]
    settings = api.desktop_settings()
    assert api.save_desktop_settings("model", settings["revision"], {
        "provider": "openai", "model": "test-model", "use_by_default": True,
    })["ok"]
    (project / "sample.py").write_text("print('working inside the project')\n")
    form = api.test_form()["form"]
    form.update(name="Relative command", target=f"{shlex.quote(sys.executable)} sample.py")
    form["rows"].append({"phase": "steps", "kind": "assert", "assertion": "stdout_contains",
                         "value": "working inside the project"})
    saved = api.save_test_form(form)
    assert saved["ok"] and not saved["requires_model"]
    started = api.run_tests([saved["file"]])
    run = _wait(api, started["job"]["id"])["runs"][0]
    assert run["status"] == "pass"
    assert run["result"]["tokens"]["calls"] == 0
    assert api.evidence(run["key"])["verified"]
    reopened = ArgusAPI(project)
    assert reopened.recent_runs()[0]["evidence_key"] == run["key"]
    assert reopened.evidence(run["key"])["verified"]


def test_model_secret_round_trip_and_stale_form_cannot_overwrite(tmp_path, monkeypatch):
    monkeypatch.setattr("argus.secrets.default_secret_dir", lambda: tmp_path / "data")
    for key in ("ARGUS_PROVIDER", "ARGUS_MODEL", "ARGUS_API_KEY", "ARGUS_BASE_URL"):
        monkeypatch.delenv(key, raising=False)
    api = ArgusAPI(tmp_path)
    assert api.desktop_settings()["revision"] == ""
    sentinel = "credential-marker-4f98"
    selected = api.save_desktop_settings("model", "", {
        "provider": "openai", "model": "project-model", "api_key": sentinel, "use_by_default": True,
    })
    assert selected["ok"] and selected["revision"]
    config = tmp_path / ".argus" / "config.yaml"
    assert sentinel not in config.read_text()
    assert sentinel not in json.dumps(selected)
    assert ArgusAPI(tmp_path).desktop_settings()["effective_model"] == "project-model"
    assert load_config(tmp_path).provider.api_key == sentinel
    other = tmp_path / "other-project"
    (other / ".argus").mkdir(parents=True)
    (other / ".argus" / "config.yaml").write_bytes(config.read_bytes())
    assert load_config(other).provider.api_key == ""
    assert not api.save_desktop_settings("model", "", {
        "provider": "openai", "model": "stale-model",
    })["ok"]


def test_test_editor_preserves_phases_and_rejects_concurrent_edits(tmp_path):
    api = ArgusAPI(tmp_path)
    api.init_project()
    path = tmp_path / ".argus" / "smoke.test.yaml"
    original = yaml.safe_load(path.read_text())
    original["setup"] = [{"assert": {"exit_code_is": 0}}]
    original["future_setting"] = {"mode": "preserved"}
    path.write_text(yaml.safe_dump(original))
    form = api.test_form(path.name)
    assert form["form"]["rows"][0]["phase"] == "setup"
    form["form"]["name"] = "Edited command"
    assert api.save_test_form(form["form"], path.name, form["revision"])["ok"]
    saved = yaml.safe_load(path.read_text())
    assert saved["setup"] == original["setup"]
    assert saved["future_setting"] == original["future_setting"]
    assert not api.save_test_form(form["form"], path.name, form["revision"])["ok"]


def test_broken_settings_recover_in_app_with_private_backup(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "user"))
    api = ArgusAPI(tmp_path)
    api.init_project()
    path = tmp_path / ".argus" / "config.yaml"
    invalid = b"provider: [\nsecret: SENTINEL"
    path.write_bytes(invalid)
    repair = api.desktop_settings()
    assert repair["recoverable"] and "SENTINEL" not in json.dumps(repair)
    assert api.restore_desktop_settings(repair["revision"])["ok"]
    assert next((tmp_path / "user" / "settings-recovery").glob("*.yaml")).read_bytes() == invalid
    assert api.app_info()["ok"]


def test_windows_iso_preflight_keeps_protected_bootstrap_gate(tmp_path):
    api = ArgusAPI(tmp_path)
    assert "protected Hyper-V bootstrap" in api.image_build_status()["hosts"]["windows-11"]
    assert not api.start_image_build({"os": "windows-11"})["ok"]
    assert api.image_build_status()["state"] == "idle"


def _project(tmp_path, config="", **tests):
    argus = tmp_path / ".argus"
    argus.mkdir()
    if config:
        (argus / "config.yaml").write_text(config, encoding="utf-8")
    for name, text in tests.items():
        (argus / f"{name}.test.yaml").write_text(text, encoding="utf-8")
    return ArgusAPI(tmp_path), argus


def _edit(api, file_name, change=lambda form: None):
    """Open a saved test in the form, change it as a person would, and save it."""
    opened = json.loads(json.dumps(api.test_form(file_name)))  # it reaches the page as JSON
    assert opened["ok"], opened
    change(opened["form"])
    return api.save_test_form(opened["form"], file_name, opened["revision"])


def test_editor_leaves_unchanged_steps_exactly_as_written(tmp_path):
    api, argus = _project(tmp_path, sample="""\
name: Everything the format allows
target: {adapter: terminal, launch: "tool --run", note: kept}
steps:
  - assert: {within: 60, exit_code_is: 0}
  - Do the thing
  - assert: {stdout_contains: 42, within: 0}
  - assert: {stdout_contains: 2026-12-31}
  - assert: {text_visible: "[TODO] buy milk"}
teardown: [close]
""")
    before = yaml.safe_load((argus / "sample.test.yaml").read_text())
    rows = api.test_form("sample.test.yaml")["form"]["rows"]
    assert [(row.get("assertion"), row["value"], row.get("within")) for row in rows][:3] == [
        ("exit_code_is", 0, 60), (None, "Do the thing", None), ("stdout_contains", "42", 0)]
    saved = _edit(api, "sample.test.yaml", lambda form: form.update(name="Renamed"))
    assert saved["ok"], saved
    after = yaml.safe_load((argus / "sample.test.yaml").read_text())
    assert after.pop("name") == "Renamed" and before.pop("name")
    for added in ("retries", "continue_on_failure"):
        after.pop(added)
    assert after == before


@pytest.mark.parametrize("adapter,shown", [("web", "browser"), ("Playwright", "browser"), ("shell", "cli"),
                                            ("x11", "desktop-gui"), ("gui", "desktop-gui")])
def test_editor_understands_every_name_of_a_test_type(tmp_path, adapter, shown):
    launch = "https://shop.example/login" if shown == "browser" else "thing"
    api, argus = _project(tmp_path, sample=f"""\
name: Other name
target: {{adapter: {adapter}, launch: "{launch}"}}
steps: [Sign in]
""")
    assert api.test_form("sample.test.yaml")["form"]["adapter"] == shown
    assert _edit(api, "sample.test.yaml", lambda form: form.update(name="Same type"))["ok"]
    assert yaml.safe_load((argus / "sample.test.yaml").read_text())["target"]["adapter"] == adapter
    assert _edit(api, "sample.test.yaml", lambda form: form.update(
        adapter="cli" if shown == "browser" else "browser",
        target="tool" if shown == "browser" else "https://a.example"))["ok"]
    assert yaml.safe_load((argus / "sample.test.yaml").read_text())["target"]["adapter"] == (
        "cli" if shown == "browser" else "browser")


def test_editor_writes_waiting_times_and_refuses_checks_that_cannot_work(tmp_path):
    form = {"name": "Wait", "adapter": "cli", "target": "tool",
            "rows": [{"phase": "steps", "kind": "assert", "assertion": "stdout_contains", "value": "ready", "within": 12.5}]}
    assert yaml.safe_load(test_editor.serialize_test(form, {})[0])["steps"] == [
        {"assert": {"stdout_contains": "ready", "within": 12.5}}]
    for row, message in [({"within": -1}, "within"), ({"within": "soon"}, "seconds"),
                         ({"assertion": "url_contains"}, "can't work"), ({"value": "[EXPECTED TEXT]"}, "concrete"),
                         ({"assertion": "within"}, "supported")]:
        with pytest.raises(SpecError, match=message):
            test_editor.serialize_test({**form, "rows": [{**form["rows"][0], **row}]}, {})
    # The form repairs a check that can't work as written, such as a quoted "false".
    previous = yaml.safe_load("{target: {adapter: gui, launch: a}, steps: [{assert: {process_running: 'false'}}]}")
    view = test_editor.editor_view(previous)
    assert yaml.safe_load(test_editor.serialize_test({**view, "name": "x"}, previous)[0])["steps"] == [
        {"assert": {"process_running": False}}]


def test_saved_test_with_bracketed_text_runs_in_the_app(tmp_path):
    echo = "cmd.exe /d /c echo" if os.name == "nt" else "/bin/echo"
    api, _ = _project(tmp_path, "knowledge: {enabled: false}\n", todo=f"""\
name: Brackets
target: {{adapter: cli, launch: '{echo} [TODO] buy milk'}}
steps: [{{assert: {{stdout_contains: "[TODO] buy milk"}}}}]
""")
    assert _wait(api, api.run_tests(["todo.test.yaml"])["job"]["id"])["runs"][0]["status"] == "pass"


def test_model_form_keeps_an_endpoint_it_cannot_show(tmp_path, monkeypatch):
    monkeypatch.setenv("LAN_KEY", "lan-secret")
    api, argus = _project(tmp_path, """\
provider: openai
providers:
  openai: {model: old, base_url: "http://10.0.0.5:8000/v1", api_key_env: LAN_KEY}
""")
    settings = api.desktop_settings()
    row = next(item for item in settings["providers"] if item["id"] == "openai")
    assert row["endpoint"] == "" and row["endpoint_kept"] and "10.0.0.5" not in json.dumps(settings)
    form = {"provider": "openai", "model": "new", "endpoint": "", "use_by_default": True}
    settings = api.save_desktop_settings("model", settings["revision"], form)
    assert settings["ok"]
    provider = load_config(tmp_path).provider
    assert (provider.model, provider.base_url, provider.api_key) == ("new", "http://10.0.0.5:8000/v1", "lan-secret")
    # The key of one endpoint never moves to another one.
    refused = api.save_desktop_settings("model", settings["revision"], {**form, "clear_endpoint": True})
    assert not refused["ok"] and "key" in refused["error"]
    settings = api.save_desktop_settings("model", settings["revision"],
                                         {**form, "clear_endpoint": True, "clear_key": True})
    assert settings["ok"]
    assert yaml.safe_load((argus / "config.yaml").read_text())["providers"]["openai"] == {
        "model": "new", "api_key_env": "OPENAI_API_KEY"}


@pytest.mark.parametrize("name,variable", [("azure", "AZURE_OPENAI_API_KEY"), ("litellm", "LITELLM_API_KEY"),
                                            ("openai", "OPENAI_API_KEY")])
def test_a_key_variable_does_not_follow_the_project_to_another_server(tmp_path, monkeypatch, name, variable):
    monkeypatch.setenv(variable, "for-the-first-server")
    api, argus = _project(tmp_path, f"""\
provider: {name}
providers:
  {name}: {{model: m, base_url: "https://first.example/v1", api_key_env: {variable}}}
""")
    form = {"provider": name, "model": "m", "endpoint": "https://second.example/v1", "use_by_default": True}
    settings = api.desktop_settings()
    assert next(item for item in settings["providers"] if item["id"] == name)["key_kept"]
    assert not api.save_desktop_settings("model", settings["revision"], form)["ok"]
    settings = api.save_desktop_settings("model", settings["revision"], {**form, "clear_key": True})
    assert settings["ok"]
    settings = api.save_desktop_settings("model", settings["revision"], form)  # and it doesn't come back
    assert settings["ok"]
    provider = load_config(tmp_path).provider
    assert (provider.base_url, provider.api_key) == ("https://second.example/v1", "")
    assert api.save_desktop_settings("model", settings["revision"], {**form, "api_key": "for-the-second"})["ok"]
    assert load_config(tmp_path).provider.api_key == "for-the-second"


def test_previewing_the_latest_draft_names_it(tmp_path):
    api, _ = _project(tmp_path)
    older, newer = (api._keep_draft({"ok": True, "file": f"{name}.test.yaml", "adapter": "cli", "steps": [],
                                     "yaml": f"name: {name}\ntarget: {{adapter: cli, launch: x}}\nsteps: [go]\n"})
                    for name in ("older", "newer"))
    assert api.dry_run("draft")["draft_id"] == newer["id"]
    assert api.dry_run("draft", older["id"])["draft_id"] == older["id"]


def test_project_defaults_keep_a_memory_server_they_cannot_show(tmp_path):
    api, argus = _project(tmp_path, "knowledge: {type: external, vector_url: 'http://10.0.0.7:6333'}\n")
    settings = api.desktop_settings()
    assert settings["knowledge"]["vector_url"] == "" and settings["knowledge"]["vector_url_kept"]
    form = {"time_minutes": "7", "environment": "local", "memory": True, "knowledge_type": "external", "vector_url": ""}
    settings = api.save_desktop_settings("defaults", settings["revision"], form)
    assert settings["ok"]
    saved = yaml.safe_load((argus / "config.yaml").read_text())
    assert saved["knowledge"]["vector_url"] == "http://10.0.0.7:6333" and saved["budgets"]["time_minutes"] == 7
    assert not api.save_desktop_settings("defaults", settings["revision"], {**form, "vector_url": "http://10.0.0.8"})["ok"]


def test_shared_settings_fall_back_to_the_key_variable(tmp_path, monkeypatch):
    (tmp_path / "one").mkdir()
    api, argus = _project(tmp_path / "one")
    form = {"provider": "openai", "model": "m", "api_key": "stored-here", "use_by_default": True}
    assert api.save_desktop_settings("model", "", form)["ok"]
    monkeypatch.setenv("OPENAI_API_KEY", "their-own")
    assert load_config(tmp_path / "one").provider.api_key == "stored-here"
    colleague = tmp_path / "two" / ".argus"
    colleague.mkdir(parents=True)
    (colleague / "config.yaml").write_bytes((argus / "config.yaml").read_bytes())
    assert load_config(tmp_path / "two").provider.api_key == "their-own"
    row = next(item for item in ArgusAPI(tmp_path / "two").desktop_settings()["providers"] if item["id"] == "openai")
    assert row["key_source"] == "OPENAI_API_KEY"


@pytest.mark.parametrize("broken,policy", [
    (b"provider: [", "strict"), (b"verdicts: {policy: stric}", "strict"),
    (b"verdicts: {policy: report}\nbudgets: 3", "report"), (b"budgets: 3", None),
])
def test_restored_settings_keep_the_verdict_policy(tmp_path, broken, policy):
    api, argus = _project(tmp_path)
    (argus / "config.yaml").write_bytes(broken)
    restored = api.restore_desktop_settings(api.desktop_settings()["revision"])
    assert restored["ok"] and load_config(tmp_path).verdict_policy == policy
    with open(restored["backup"], "rb") as handle:
        assert handle.read() == broken


def test_settings_saved_before_setup_are_those_of_a_new_project(tmp_path):
    form = {"provider": "openai", "model": "first", "use_by_default": True}
    assert ArgusAPI(tmp_path).save_desktop_settings("model", "", form)["ok"]
    cfg = load_config(tmp_path)
    assert (cfg.verdict_policy, cfg.provider.model, cfg.time_minutes) == ("strict", "first", 10)


def test_saving_keeps_a_copy_of_comments_and_the_file_permissions(tmp_path):
    api, argus = _project(tmp_path, DEFAULT_CONFIG, sample="""\
# Why this test exists
name: Commented
target: {adapter: cli, launch: tool}
steps: [{assert: {exit_code_is: 0}}]
""")
    config, test = argus / "config.yaml", argus / "sample.test.yaml"
    for path in (config, test):
        path.chmod(0o644)
    form = {"provider": "openai", "model": "m"}
    first = api.save_desktop_settings("model", api.desktop_settings()["revision"], form)
    with open(first["backup"], encoding="utf-8") as handle:
        assert handle.read() == DEFAULT_CONFIG
    assert "backup" not in api.save_desktop_settings("model", first["revision"], form)
    with open(_edit(api, test.name)["backup"], encoding="utf-8") as handle:
        assert "Why this test exists" in handle.read()
    if os.name != "nt":
        assert [stat.S_IMODE(path.stat().st_mode) for path in (config, test)] == [0o644, 0o644]
        assert stat.S_IMODE(os.stat(first["backup"]).st_mode) == 0o600


def test_new_files_never_replace_others_on_a_drive_without_hard_links(tmp_path, monkeypatch):
    def no_links(*args, **kwargs):
        raise OSError(95, "Operation not supported")

    monkeypatch.setattr(app.os, "link", no_links)
    target = tmp_path / "new.yaml"
    app._write_atomic(target, b"first", exclusive=True, shared=True)
    with pytest.raises(FileExistsError):
        app._write_atomic(target, b"second", exclusive=True, shared=True)
    assert target.read_bytes() == b"first" and list(tmp_path.iterdir()) == [target]


def test_published_image_replaces_every_setting_of_a_prepared_disk(tmp_path):
    raw = {"execution": {"capsule": {"image": "a.qcow2", "cpu_count": 2, "guest_ca_cert": "ca.pem",
                                     "guest_token_ref": "secret://argus/desktop/x/capsule/1", "vm_root": "/old"}}}
    old = project_settings.select_published_image(raw, {"environment_definition": "e.yaml", "vm_root": "/new"}, tmp_path)
    assert old.endswith("/capsule/1")
    assert raw["execution"]["capsule"] == {"environment_definition": "e.yaml", "vm_root": "/new",
                                           "control_root": str(tmp_path / ".argus" / "capsule-control")}


def test_retained_capsule_is_inspected_from_a_card_of_an_earlier_session(tmp_path, monkeypatch):
    api, argus = _project(tmp_path, "knowledge: {enabled: false}\n")
    root = tmp_path / "vms" / "vm-1"
    root.mkdir(parents=True)

    class Retained(ExecutionEnvironment):
        environment_type = "capsule"
        settings = SimpleNamespace(resolved_vm_root=root.parent.resolve())
        calls = []

        def __init__(self):
            pass

        def restore_failure(self, path):
            self.calls.append(path.name)

        def reconnect_failure(self):
            self.calls.append("reconnect")

        def observe(self, include_screenshot=True):
            return SimpleNamespace(screenshot_png=b"png", window_title="Checkout")

        def record_failure(self, reason):
            self.calls.append("record")

        def close(self):
            self.calls.append("close")

        def failure_capsule(self):
            return {"failed_generation": 4, "capsule_id": "capsule-1"}

    for name in getattr(Retained, "__abstractmethods__", ()):
        setattr(Retained, name, lambda self, *args, **kwargs: None)
    Retained.__abstractmethods__ = frozenset()
    cfg = api._config()
    cfg.execution.capsule.environment_definition = "definition.yaml"
    cfg.execution.capsule.control_root = str(argus / "capsule-control")
    monkeypatch.setattr(api, "_config", lambda provider=None: cfg)
    monkeypatch.setattr(type(cfg), "make_execution_environment", lambda *args, **kwargs: Retained())
    saved = {"ates_run_id": "run-7", "adapter": "cli", "failure_capsule": {"capsule_id": "capsule-1", "root_dir": str(root)}}
    monkeypatch.setattr(api, "_history", lambda limit: [("x.json", {"ates_run_id": None}), ("y.json", saved)])
    reply = api.inspect_failure_capsule("run-7")
    assert reply["ok"], reply
    assert (reply["generation"], reply["title"]) == (4, "Checkout")
    assert Retained.calls == ["failure-capsule.json", "reconnect", "record", "close"]
    assert not api.inspect_failure_capsule("")["ok"]


def test_watch_keeps_a_change_made_during_a_capsule_operation(tmp_path):
    api = ArgusAPI(tmp_path)
    api.init_project()
    api._inspecting_capsule = True
    path = tmp_path / ".argus" / "smoke.test.yaml"
    watch = {"running": True, "events": [], "settled_count": 0}
    before = app._test_versions(tmp_path)
    path.write_text(path.read_text() + "\n# changed\n")
    worker = threading.Thread(target=api._watch_worker, args=(watch, tmp_path),
                              kwargs={"poll": 0.05, "initial_versions": before}, daemon=True)
    worker.start()
    try:
        _until(lambda: watch["events"] and watch["events"][0]["status"] == "waiting")
        api._inspecting_capsule = False
        _until(lambda: watch["events"][0]["status"] == "pass")
    finally:
        watch["running"] = False
        worker.join(10)


def _until(condition, seconds=30):
    done = threading.Event()
    for _ in range(int(seconds / 0.05)):
        if condition():
            return
        done.wait(0.05)
    raise AssertionError("condition not reached")


@pytest.mark.parametrize("platform,variable,expected", [
    ("win32", "LOCALAPPDATA", "ms-playwright"), ("linux", "XDG_CACHE_HOME", "ms-playwright"),
    ("darwin", "", "ms-playwright"),
])
def test_packaged_app_uses_the_browsers_installed_for_the_user(tmp_path, monkeypatch, platform, variable, expected):
    monkeypatch.setenv("PLAYWRIGHT_BROWSERS_PATH", "")
    monkeypatch.setattr(browser_adapter.sys, "platform", platform)
    if variable:
        monkeypatch.setenv(variable, str(tmp_path))
    browser_adapter.ensure_playwright_browsers_path()
    assert os.environ["PLAYWRIGHT_BROWSERS_PATH"] == ""  # not packaged: Playwright decides
    monkeypatch.setattr(browser_adapter.sys, "frozen", True, raising=False)
    browser_adapter.ensure_playwright_browsers_path()
    chosen = os.environ["PLAYWRIGHT_BROWSERS_PATH"]
    assert chosen.endswith(expected) and (not variable or chosen == str(tmp_path / expected))
    # "0" means "inside the program", which holds only when the build ships browsers there.
    for bundled, kept in ((True, "0"), (False, chosen)):
        monkeypatch.setattr(browser_adapter, "_has_bundled_playwright_browsers", lambda: bundled)
        monkeypatch.setenv("PLAYWRIGHT_BROWSERS_PATH", "0")
        browser_adapter.ensure_playwright_browsers_path()
        assert os.environ["PLAYWRIGHT_BROWSERS_PATH"] == kept
def test_cold_startup_project_required_and_project_lease_conflict(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    cold = ArgusAPI(None, project_required=True)
    info = cold.app_info()
    assert info["ok"] is False
    assert info["project_required"] is True
    with pytest.raises(ValueError, match="Open a project folder"):
        cold.init_project()

    project = tmp_path / "proj"
    project.mkdir()
    lease = ProjectLease(project)
    try:
        with pytest.raises(ProjectInUse):
            ProjectLease(project)
    finally:
        lease.close()


def test_runtime_status_and_chromium_check(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    monkeypatch.setattr("argus.gui.runtime.browser_readiness", lambda: {"state": "installed", "detail": "ok"})
    monkeypatch.setattr("argus.gui.runtime.desktop_readiness", lambda: {"state": "available", "detail": "UIA"})
    monkeypatch.setattr("argus.gui.runtime.check_browser", lambda: {"ok": True, "detail": "Chromium started successfully."})

    api = ArgusAPI(tmp_path)
    status = api.runtime_status()
    assert status == {
        "browser": {"state": "installed", "detail": "ok"},
        "desktop": {"state": "available", "detail": "UIA"},
    }
    assert api.chromium(False) == {"ok": True, "detail": "Chromium started successfully."}


def test_visual_editor_browser_desktop_gui_placeholders_and_draft_recovery(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    project = tmp_path / "proj"
    project.mkdir()
    api = ArgusAPI(project)
    assert api.init_project()["ok"]

    # Browser form validation (rejects credentialed URL, accepts valid http URL)
    br = api.test_form()["form"]
    br.update(name="Browser Check", adapter="browser", target="http://user:pass@127.0.0.1:8000")
    br["rows"] = [{"phase": "steps", "kind": "assert", "assertion": "page_title_contains", "value": "Home"}]
    assert not api.save_test_form(br)["ok"]
    br["target"] = "http://127.0.0.1:8000/home"
    br["rows"].append({"phase": "steps", "kind": "assert", "assertion": "text_visible", "value": "Welcome"})
    saved_br = api.save_test_form(br)
    assert saved_br["ok"] and not saved_br["requires_model"]

    # Desktop GUI form with element_exists dict, process_running bool, retries, staging/collect
    dg = api.test_form()["form"]
    dg.update(
        name="Desktop UIA",
        adapter="desktop-gui",
        target="notepad.exe",
        retries=2,
        continue_on_failure=True,
        staging=[{"source": "app.exe", "destination": "bin/app.exe", "sha256": "a" * 64}],
        collect=["logs/out.txt"],
        rows=[
            {"phase": "steps", "kind": "assert", "assertion": "element_exists",
             "value": {"name": "Save", "control_type": "Button"}},
            {"phase": "steps", "kind": "assert", "assertion": "process_running", "value": True},
        ],
    )
    saved_dg = api.save_test_form(dg)
    assert saved_dg["ok"]
    opened_dg = api.test_form(saved_dg["file"])
    assert opened_dg["form"]["retries"] == 2
    assert opened_dg["form"]["rows"][0]["value"] == {"name": "Save", "control_type": "Button"}

    # Placeholder blocking in save_test_form, save_test, and _execute_run
    ph = api.test_form()["form"]
    ph.update(name="Draft Guard", adapter="cli", target="echo ok",
              rows=[{"phase": "steps", "kind": "assert", "assertion": "stdout_contains", "value": "[EXPECTED]"}])
    assert not api.save_test_form(ph)["ok"]

    draft_yaml = yaml.safe_dump({
        "name": "Draft Card",
        "target": {"adapter": "cli", "launch": "echo ok"},
        "steps": [{"assert": {"stdout_contains": "[TODO]"}}],
    }, sort_keys=False)
    draft = {"ok": True, "file": "draft-card.test.yaml", "yaml": draft_yaml, "saved": False}
    api._keep_draft(draft)
    draft_id = draft["id"]
    assert not api.save_test(draft_id)["ok"]

    # Direct .test.yaml on disk with [EXPECTED] is blocked at run time
    (project / ".argus" / "blocked.test.yaml").write_text(draft_yaml, encoding="utf-8")
    blocked_run = _wait(api, api.run_tests(["blocked.test.yaml"])["job"]["id"])["runs"][0]
    assert blocked_run["status"] == "error"

    # Draft recovery from persisted conversations across ArgusAPI restart
    assert api.save_conversations([{
        "id": "conv-1",
        "title": "Draft",
        "msgs": [{"id": "m-1", "kind": "draft", "draft": draft}],
    }])["ok"]
    reopened = ArgusAPI(project)
    recovered = reopened.test_form("", draft_id=draft_id)
    assert recovered["ok"] and recovered["form"]["name"] == "Draft Card"


def test_start_roam_local_cli_pins_project_cwd(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    project = tmp_path / "proj"
    project.mkdir()
    api = ArgusAPI(project)
    assert api.init_project()["ok"]

    seen_cwd = []
    orig_set_cwd = CLIAdapter.set_working_directory

    def spy_cwd(self, path):
        seen_cwd.append(path)
        return orig_set_cwd(self, path)

    monkeypatch.setattr(CLIAdapter, "set_working_directory", spy_cwd)
    monkeypatch.setattr(ArgusConfig, "make_provider", lambda self, tracker=None: FakeProvider([
        '{"action": "done", "reason": "verified"}',
    ]))
    started = api.start_roam("echo ok", adapter="cli", minutes=0.1, memory=False)
    assert started["ok"], started
    done = _wait(api, started["job"]["id"])
    assert not done["running"]
    assert seen_cwd == [str(project.resolve())]
    assert list((project / ".argus" / "roam").rglob("report.md"))


def test_capsule_disk_settings_and_inspect_failure_capsule_across_restart(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    monkeypatch.setattr("argus.secrets.default_secret_dir", lambda: tmp_path / "secrets")
    for key in ("ARGUS_EXECUTION_ENVIRONMENT", "ARGUS_CAPSULE_PROVIDER", "ARGUS_CAPSULE_GUEST_TOKEN"):
        monkeypatch.delenv(key, raising=False)

    project = tmp_path / "proj"
    project.mkdir()
    api = ArgusAPI(project)
    assert api.init_project()["ok"]

    iso_path = tmp_path / "guest.iso"
    vhdx_path = tmp_path / "guest.vhdx"
    ca_path = tmp_path / "ca.pem"
    iso_path.write_bytes(b"iso")
    vhdx_path.write_bytes(b"vhdx")
    ca_path.write_text("-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n", encoding="utf-8")

    rev = api.desktop_settings()["revision"]
    assert not api.save_desktop_settings("disk", rev, {
        "provider": "hyperv", "image": str(iso_path), "guest_ca_cert": str(ca_path), "guest_token": "tok",
    })["ok"]
    saved_disk = api.save_desktop_settings("disk", rev, {
        "provider": "hyperv", "image": str(vhdx_path), "guest_ca_cert": str(ca_path), "guest_token": "cap-tok-secret",
    })
    assert saved_disk["ok"], saved_disk
    cfg_raw = yaml.safe_load((project / ".argus" / "config.yaml").read_text(encoding="utf-8"))
    cap_ref = cfg_raw["execution"]["capsule"]["guest_token_ref"]
    assert cap_ref.startswith("secret://argus/desktop/") and "/capsule/" in cap_ref
    assert "cap-tok-secret" not in (project / ".argus" / "config.yaml").read_text(encoding="utf-8")

    # Model credential ref must be rejected as Capsule bootstrap token
    cfg_raw["execution"]["environment"] = "capsule"
    cfg_raw["execution"]["capsule"]["guest_token_ref"] = "secret://argus/desktop/abc/model/openai/123"
    (project / ".argus" / "config.yaml").write_text(yaml.safe_dump(cfg_raw, sort_keys=False), encoding="utf-8")
    with pytest.raises(ValueError, match="model credential"):
        load_config(project).make_execution_environment("cli", "capsule")

    # select_image fails cleanly when no build exists
    assert not api.select_image(api.desktop_settings()["revision"])["ok"]

    # inspect_failure_capsule works on both history:... and restored RUN-... with relative control_root
    vm_root = tmp_path / "vm-root"
    capsule_dir = vm_root / "cap-1"
    capsule_dir.mkdir(parents=True)
    (capsule_dir / "failure-capsule.json").write_text("{}", encoding="utf-8")
    env_def = project / ".argus" / "environments" / "env1.yaml"
    env_def.parent.mkdir(parents=True, exist_ok=True)
    env_def.write_text("environment_id: env1\n", encoding="utf-8")

    cfg_raw["execution"]["capsule"] = {
        "provider": "hyperv",
        "environment_definition": str(env_def),
        "control_root": ".argus/capsule-control",
        "vm_root": str(vm_root),
    }
    (project / ".argus" / "config.yaml").write_text(yaml.safe_dump(cfg_raw, sort_keys=False), encoding="utf-8")

    run_record = {
        "test_name": "Capsule Run",
        "test_file": "cap.test.yaml",
        "adapter": "cli",
        "provider": "fake",
        "status": "fail",
        "started_at": 1700000000.0,
        "duration_s": 1.0,
        "steps": [],
        "tokens": {"total_tokens": 0},
        "ates_run_id": "RUN-cap1234567890",
        "failure_capsule": {"capsule_id": "cap-1", "root_dir": str(capsule_dir)},
    }
    run_file = project / ".argus" / "runs" / "20261128-0001-cap-run.json"
    run_file.write_text(json.dumps(run_record), encoding="utf-8")

    class FakeCapsuleEnv:
        environment_type = "capsule"
        settings = SimpleNamespace(resolved_vm_root=vm_root.resolve())

        def failure_capsule(self):
            return {"failed_generation": 2, "capsule_id": "cap-1"}

        def restore_failure(self, _path):
            return None

        def reconnect_failure(self):
            return None

        def observe(self):
            return Observation(window_title="Quarantined Guest", screenshot_png=b"png")

        def record_failure(self, _reason):
            return None

        def close(self):
            return None

    monkeypatch.setattr(ArgusConfig, "make_execution_environment", lambda *_a, **_kw: FakeCapsuleEnv())
    reopened = ArgusAPI(project)
    res_by_id = reopened.inspect_failure_capsule("RUN-cap1234567890")
    assert res_by_id["ok"] is True and res_by_id["capsule_id"] == "cap-1", res_by_id
    res_by_hist = reopened.inspect_failure_capsule(f"history:{run_file.name}")
    assert res_by_hist["ok"] is True and res_by_hist["generation"] == 2, res_by_hist


@pytest.mark.skipif(os.name != "nt", reason="Windows NTFS junction test")
def test_ntfs_junction_blocked_in_runs_argus_subdir_lease_and_conversations(tmp_path, monkeypatch):
    outside = tmp_path / "outside"
    outside.mkdir()

    # 1. _runs_root rejects intra-project junction at .argus/runs
    proj_runs = tmp_path / "proj_runs"
    (proj_runs / ".argus").mkdir(parents=True)
    subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(proj_runs / ".argus" / "runs"), str(outside)],
        check=True,
        capture_output=True,
    )
    with pytest.raises(OSError, match="symlink or reparse point"):
        _runs_root(proj_runs)

    # 2. _argus_subdir rejects intra-project junction at .argus/roam
    proj_sub = tmp_path / "proj_sub"
    (proj_sub / ".argus").mkdir(parents=True)
    subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(proj_sub / ".argus" / "roam"), str(outside)],
        check=True,
        capture_output=True,
    )
    with pytest.raises(OSError, match="symlink or reparse point"):
        _argus_subdir(SimpleNamespace(project_dir=proj_sub), "roam")

    # 3. ProjectLease rejects junction at gui_state_root() (parent) and window-locks (leaf)
    proj_lease = tmp_path / "proj_lease"
    proj_lease.mkdir()
    j_state = tmp_path / "j_state"
    subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(j_state), str(outside)],
        check=True,
        capture_output=True,
    )
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(j_state))
    with pytest.raises(OSError, match="symlink or reparse point"):
        ProjectLease(proj_lease)
    assert not (outside / "window-locks").exists()

    state_leaf = tmp_path / "state_leaf"
    state_leaf.mkdir()
    subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(state_leaf / "window-locks"), str(outside)],
        check=True,
        capture_output=True,
    )
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(state_leaf))
    with pytest.raises(OSError, match="symlink or reparse point"):
        ProjectLease(proj_lease)

    # 4. load_conversations / save_conversations reject parent-component junctions
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(j_state))
    api = ArgusAPI(proj_lease)
    assert api.load_conversations() == []
    saved = api.save_conversations([{"id": "c1", "title": "x", "msgs": []}])
    assert saved["ok"] is False
    assert not (outside / "projects").exists()

    state_proj = tmp_path / "state_proj"
    state_proj.mkdir()
    subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(state_proj / "projects"), str(outside)],
        check=True,
        capture_output=True,
    )
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(state_proj))
    api2 = ArgusAPI(proj_lease)
    assert api2.load_conversations() == []
    assert api2.save_conversations([{"id": "c1", "title": "x", "msgs": []}])["ok"] is False


@pytest.mark.skipif(os.name != "nt", reason="Windows NTFS junction test")
def test_ntfs_junction_blocked_in_restore_evidence_and_knowledge_export(tmp_path, monkeypatch):
    from argus.capsule.base import CapsuleError
    from argus.capsule.permissions import ensure_private_directory

    outside = tmp_path / "outside"
    outside.mkdir()

    # 1. ensure_private_directory + restore_desktop_settings reject ancestor NTFS junction
    j_state = tmp_path / "j_state"
    subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(j_state), str(outside)],
        check=True,
        capture_output=True,
    )
    with pytest.raises(CapsuleError, match="directory"):
        ensure_private_directory(j_state / "nested_private")
    assert not (outside / "nested_private").exists()

    proj_restore = tmp_path / "proj_restore"
    proj_restore.mkdir()
    api_restore = ArgusAPI(proj_restore)
    assert api_restore.init_project()["ok"]
    cfg_path = proj_restore / ".argus" / "config.yaml"
    cfg_path.write_bytes(b"provider: [\nsecret: SENTINEL_DO_NOT_LEAK")
    repair = api_restore.desktop_settings()
    assert repair["recoverable"] is True
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(j_state))
    resumed = api_restore.restore_desktop_settings(repair["revision"])
    assert resumed["ok"] is False
    assert not (outside / "settings-recovery").exists()
    assert not list(outside.rglob("*.yaml"))

    # 2. ArgusAPI.evidence() fails closed when .argus/runs is an NTFS junction
    proj_ev = tmp_path / "proj_ev"
    proj_ev.mkdir()
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "clean_state"))
    api_ev = ArgusAPI(proj_ev)
    assert api_ev.init_project()["ok"]
    form = api_ev.test_form()["form"]
    form.update(name="EvRun", target=f"{shlex.quote(sys.executable)} -c \"print('ok')\"")
    form["rows"].append({"phase": "steps", "kind": "assert", "assertion": "stdout_contains", "value": "ok"})
    saved = api_ev.save_test_form(form)
    assert saved["ok"]
    run = _wait(api_ev, api_ev.run_tests([saved["file"]])["job"]["id"])["runs"][0]
    assert run["status"] == "pass"

    outside_runs = tmp_path / "outside_runs"
    (proj_ev / ".argus" / "runs").rename(outside_runs)
    subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(proj_ev / ".argus" / "runs"), str(outside_runs)],
        check=True,
        capture_output=True,
    )
    ev_res = api_ev.evidence(run["key"])
    assert ev_res["ok"] is False
    assert ev_res.get("verified") is not True

    # 3. ArgusAPI.knowledge_export() fails closed when knowledge.persist_dir is junc/sub
    proj_ke = tmp_path / "proj_ke"
    proj_ke.mkdir()
    api_ke = ArgusAPI(proj_ke)
    assert api_ke.init_project()["ok"]
    outside_ke = tmp_path / "outside_ke"
    (outside_ke / "sub").mkdir(parents=True)
    (outside_ke / "sub" / "app.graph.json").write_text("{}", encoding="utf-8")
    subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(proj_ke / "junc"), str(outside_ke)],
        check=True,
        capture_output=True,
    )
    ke_cfg = proj_ke / ".argus" / "config.yaml"
    ke_cfg.write_text(
        ke_cfg.read_text(encoding="utf-8") + "\nknowledge:\n  persist_dir: junc/sub\n",
        encoding="utf-8",
    )
    export_res = api_ke.knowledge_export("app")
    assert export_res["ok"] is False
    assert not (proj_ke / ".argus" / "exports" / "app.graph.json").exists()


def test_test_editor_scalar_yaml_assertions_roundtrip_and_strict_rejections():
    # Unquoted YAML scalars round-trip cleanly through editor_view -> serialize_test
    cli_yaml = (
        "name: Scalar CLI\n"
        "target:\n"
        "  adapter: cli\n"
        "  launch: echo 123\n"
        "steps:\n"
        "  - assert:\n"
        "      stdout_contains: 123\n"
        "  - assert:\n"
        "      stdout_contains: 0\n"
        "  - assert:\n"
        "      stderr_contains: false\n"
    )
    cli_form = test_editor.editor_view(yaml.safe_load(cli_yaml))
    assert [r["value"] for r in cli_form["rows"]] == ["123", "0", "false"]
    encoded_cli, spec_cli = test_editor.serialize_test(cli_form, {})
    assert spec_cli.steps[0].expected == "123"
    assert spec_cli.steps[1].expected == "0"
    assert spec_cli.steps[2].expected == "false"

    # Untouched raw int/bool/float in form rows also serialize cleanly
    raw_cli = dict(cli_form)
    raw_cli["rows"] = [
        {"phase": "steps", "kind": "assert", "assertion": "stdout_contains", "value": 123},
        {"phase": "steps", "kind": "assert", "assertion": "stdout_contains", "value": 0},
        {"phase": "steps", "kind": "assert", "assertion": "stderr_contains", "value": True},
    ]
    _, spec_raw = test_editor.serialize_test(raw_cli, {})
    assert [s.expected for s in spec_raw.steps] == ["123", "0", "true"]

    browser_yaml = (
        "name: Scalar Browser\n"
        "target:\n"
        "  adapter: browser\n"
        "  launch: https://example.com\n"
        "steps:\n"
        "  - assert:\n"
        "      text_visible: true\n"
    )
    br_form = test_editor.editor_view(yaml.safe_load(browser_yaml))
    _, spec_br = test_editor.serialize_test(br_form, {})
    assert spec_br.steps[0].expected == "true"

    desktop_yaml = (
        "name: Scalar Desktop\n"
        "target:\n"
        "  adapter: desktop-gui\n"
        "  launch: app.exe\n"
        "steps:\n"
        "  - assert:\n"
        "      window_title_contains: 3.14\n"
        "  - assert:\n"
        "      element_exists:\n"
        "        name: 0\n"
        "  - assert:\n"
        "      element_exists: 0\n"
        "  - assert:\n"
        "      process_running: true\n"
    )
    dg_form = test_editor.editor_view(yaml.safe_load(desktop_yaml))
    _, spec_dg = test_editor.serialize_test(dg_form, {})
    assert spec_dg.steps[0].expected == "3.14"
    assert spec_dg.steps[1].expected == {"name": "0"}
    assert spec_dg.steps[2].expected == "0"
    assert spec_dg.steps[3].expected is True

    # Strict rejections remain enforced
    bad_cases = [
        ("cli", "exit_code_is", "abc"),
        ("cli", "exit_code_is", True),
        ("cli", "stdout_contains", ""),
        ("cli", "stdout_contains", None),
        ("cli", "stdout_contains", "[TODO]"),
        ("desktop-gui", "window_title_contains", float("nan")),
        ("desktop-gui", "window_title_contains", float("inf")),
        ("desktop-gui", "process_running", "yes"),
    ]
    for adapter, assertion, bad_val in bad_cases:
        target = "https://example.com" if adapter == "browser" else "echo ok"
        with pytest.raises(SpecError):
            test_editor.serialize_test({
                "name": "Bad",
                "adapter": adapter,
                "target": target,
                "rows": [{"phase": "steps", "kind": "assert", "assertion": assertion, "value": bad_val}],
            }, {})


def test_draft_placeholder_blocking_covers_launch_and_all_nl_phases(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    project = tmp_path / "proj"
    project.mkdir()
    api = ArgusAPI(project)
    assert api.init_project()["ok"]

    cases = [
        ("launch", "name: T\ntarget:\n  adapter: browser\n  launch: \"https://example.com/[INSERT PATH]\"\nsteps:\n  - assert:\n      text_visible: ok\n",
         {"name": "T", "adapter": "browser", "target": "https://example.com/[INSERT PATH]",
          "rows": [{"phase": "steps", "kind": "assert", "assertion": "text_visible", "value": "ok"}]}),
        ("setup", "name: T\ntarget:\n  adapter: cli\n  launch: echo ok\nsetup:\n  - \"Prepare [REPLACE ME]\"\nsteps:\n  - assert:\n      exit_code_is: 0\n",
         {"name": "T", "adapter": "cli", "target": "echo ok",
          "rows": [{"phase": "setup", "kind": "instruction", "value": "Prepare [REPLACE ME]"},
                   {"phase": "steps", "kind": "assert", "assertion": "exit_code_is", "value": "0"}]}),
        ("steps", "name: T\ntarget:\n  adapter: browser\n  launch: https://example.com\nsteps:\n  - \"Click [TODO: button]\"\n",
         {"name": "T", "adapter": "browser", "target": "https://example.com",
          "rows": [{"phase": "steps", "kind": "instruction", "value": "Click [TODO: button]"}]}),
        ("teardown", "name: T\ntarget:\n  adapter: cli\n  launch: echo ok\nsteps:\n  - assert:\n      exit_code_is: 0\nteardown:\n  - \"Cleanup [EXPECTED]\"\n",
         {"name": "T", "adapter": "cli", "target": "echo ok",
          "rows": [{"phase": "steps", "kind": "assert", "assertion": "exit_code_is", "value": "0"},
                   {"phase": "teardown", "kind": "instruction", "value": "Cleanup [EXPECTED]"}]}),
    ]
    for label, yaml_text, form in cases:
        assert test_editor.has_draft_placeholder(parse_spec(yaml_text)) is True, label
        assert api.save_test_form(form)["ok"] is False, label

        draft = {"ok": True, "file": f"draft-{label}.test.yaml", "yaml": yaml_text, "saved": False}
        api._keep_draft(draft)
        assert api.save_test(draft["id"])["ok"] is False, label

        test_file = f"blocked-{label}.test.yaml"
        (project / ".argus" / test_file).write_text(yaml_text, encoding="utf-8")
        run_res = _wait(api, api.run_tests([test_file])["job"]["id"])["runs"][0]
        assert run_res["status"] == "error", (label, run_res)


def test_image_build_lifecycle_cancel_and_select_image(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    project = tmp_path / "proj"
    project.mkdir()
    api = ArgusAPI(project)
    assert api.init_project()["ok"]

    cache_root = tmp_path / "cache"
    vm_root = tmp_path / "vm"
    cache_root.mkdir()
    vm_root.mkdir()
    img_path = cache_root / "ubuntu.qcow2"
    img_path.write_bytes(b"qcow2")

    stages_lock = threading.Event()
    in_install = threading.Event()
    in_pub = threading.Event()
    mode = {"scenario": "ready"}

    class FakePlan:
        image_path = img_path
        output_format = "qcow2"

    class FakeDefinition:
        name = "Ubuntu 24.04"
        environment_id = "ubuntu-2404"
        definition_sha256 = "a" * 64

    class FakeResult:
        manifest = SimpleNamespace(image_sha256="b" * 64, evidence_run_id="RUN-img123")

    def fake_prepare_build(_values, *, on_stage, sleeper):
        class FakeWriter:
            def provision(self, _definition, _plan):
                on_stage("installation")
                if mode["scenario"] == "cancel_install":
                    in_install.set()
                    sleeper(5)
                on_stage("publication")
                if mode["scenario"] == "cancel_pub":
                    in_pub.set()
                    stages_lock.wait(timeout=3)
                return FakeResult()

        binding = {
            "provider": "libvirt",
            "image_cache_root": str(cache_root),
            "vm_root": str(vm_root),
            "image_format": "qcow2",
            "provisioning_evidence_root": str(cache_root / "evidence"),
            "switch_name": "default",
            "libvirt_qemu_group": "libvirt",
        }
        return FakeWriter(), FakeDefinition(), {"name": "Ubuntu 24.04"}, FakePlan(), binding

    monkeypatch.setattr("argus.gui.iso_images.host_blocker", lambda _os: "")
    monkeypatch.setattr("argus.gui.iso_images.prepare_build", fake_prepare_build)
    monkeypatch.setattr("argus.provisioning.load_environment_definition", lambda _p: FakeDefinition())

    # 1. Happy path build -> ready -> select_image binds config
    assert api.start_image_build({"os": "ubuntu"})["ok"]
    for _ in range(100):
        st = api.image_build_status()
        if st["state"] != "running":
            break
        threading.Event().wait(0.02)
    assert st["state"] == "ready"
    env_file = project / ".argus" / "environments" / "ubuntu-2404.yaml"
    assert env_file.is_file()

    class FakeEnv:
        environment_type = "capsule"
        provider = "libvirt"
        def _validate_provider_host_platform(self, _p):
            return None
        def _validate_provisioned_security(self):
            return None

    monkeypatch.setattr(ArgusConfig, "make_execution_environment", lambda *_a, **_kw: FakeEnv())
    rev = api.desktop_settings()["revision"]
    selected = api.select_image(rev)
    assert selected["ok"], selected
    cfg_raw = yaml.safe_load((project / ".argus" / "config.yaml").read_text(encoding="utf-8"))
    assert cfg_raw["execution"]["capsule"]["environment_definition"] == str(env_file)

    # 2. Cancel during installation succeeds
    mode["scenario"] = "cancel_install"
    assert api.start_image_build({"os": "ubuntu"})["ok"]
    assert in_install.wait(3)
    assert api.cancel_image_build()["ok"]
    for _ in range(100):
        st = api.image_build_status()
        if st["state"] != "running":
            break
        threading.Event().wait(0.02)
    assert st["state"] == "cancelled"

    # 3. Cancel during publication is rejected
    mode["scenario"] = "cancel_pub"
    assert api.start_image_build({"os": "ubuntu"})["ok"]
    assert in_pub.wait(3)
    rejected = api.cancel_image_build()
    assert rejected["ok"] is False
    stages_lock.set()
    for _ in range(100):
        if api.image_build_status()["state"] != "running":
            break
        threading.Event().wait(0.02)


def test_start_roam_invalid_inputs_and_regression_stub_validation(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    project = tmp_path / "proj"
    project.mkdir()
    api = ArgusAPI(project)
    assert api.init_project()["ok"]

    # start_roam invalid inputs
    assert api.start_roam("")["ok"] is False
    assert api.start_roam("   ")["ok"] is False
    assert api.start_roam("echo ok", adapter="bogus")["ok"] is False
    for bad_minutes in (0, -5, 241, float("nan"), float("inf"), "abc"):
        res = api.start_roam("echo ok", adapter="cli", minutes=bad_minutes)
        assert res["ok"] is False, bad_minutes
    assert api._active_job is None

    # regression_stub path traversal & validation rejections
    assert api.regression_stub("missing-job")["ok"] is False
    assert api.regression_stub("missing-job", path="../smoke.test.yaml")["ok"] is False
    outside_stub = tmp_path / "regression-01-outside.test.yaml"
    outside_stub.write_text("name: Out\ntarget:\n  adapter: cli\n  launch: echo ok\nsteps:\n  - assert:\n      exit_code_is: 0\n", encoding="utf-8")
    assert api.regression_stub("missing-job", path=str(outside_stub))["ok"] is False
    assert api.regression_stub("missing-job", path=".argus/smoke.test.yaml")["ok"] is False
    assert api.regression_stub("missing-job", path=".argus/roam/../smoke.test.yaml")["ok"] is False

    # Valid regression stub under .argus/roam/<session>/regression-01-foo.test.yaml
    roam_sess = project / ".argus" / "roam" / "sess-1"
    roam_sess.mkdir(parents=True)
    stub = roam_sess / "regression-01-foo.test.yaml"
    stub.write_text(
        "name: Regression Foo\ntarget:\n  adapter: cli\n  launch: echo ok\nsteps:\n  - assert:\n      exit_code_is: 0\n",
        encoding="utf-8",
    )
    loaded = api.regression_stub("missing-job", path=".argus/roam/sess-1/regression-01-foo.test.yaml")
    assert loaded["ok"] is True and loaded["from_finding"] is True


def test_run_gui_closing_blocks_when_capsule_busy(tmp_path, monkeypatch):
    windows = []

    class _Event(list):
        def __iadd__(self, handler):
            self.append(handler)
            return self

    def create_window(title, **kwargs):
        win = SimpleNamespace(
            title=title,
            api=kwargs["js_api"],
            events=SimpleNamespace(closing=_Event(), closed=_Event()),
            scripts=[],
            notified=threading.Event(),
        )
        def evaluate(script, callback=None):
            win.scripts.append(script)
            win.notified.set()
        win.evaluate_js = evaluate
        win.create_file_dialog = lambda *_a, **_kw: None
        windows.append(win)
        return win

    monkeypatch.setitem(sys.modules, "webview", SimpleNamespace(
        create_window=create_window, start=lambda: None, FileDialog=SimpleNamespace(FOLDER="folder"),
    ))
    monkeypatch.chdir(tmp_path)
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    run_gui()
    win = windows[0]

    # 1. Busy due to running image build
    win.api._image_build["state"] = "running"
    assert win.events.closing[0]() is False
    assert win.notified.wait(3)
    assert win.api._closing is False
    assert any("arguscapsulebusy" in s for s in win.scripts)

    # 2. Busy due to capsule inspection + WebView evaluate_js error does not raise
    win.api._image_build["state"] = "idle"
    win.api._inspecting_capsule = True
    win.evaluate_js = lambda *_a, **_kw: (_ for _ in ()).throw(RuntimeError("webview closed"))
    assert win.events.closing[0]() is False
    assert win.api._closing is False
