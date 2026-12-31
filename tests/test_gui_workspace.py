import json
import os
import shlex
import stat
import sys
import threading
from types import SimpleNamespace

import pytest
import yaml

from argus.adapters import browser_adapter
from argus.config import DEFAULT_CONFIG, load_config
from argus.engine.spec import SpecError
from argus.execution.base import ExecutionEnvironment
from argus.gui import app, project_settings, test_editor
from argus.gui.app import ArgusAPI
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
    browser_adapter.use_shared_browsers()
    assert os.environ["PLAYWRIGHT_BROWSERS_PATH"] == ""  # not packaged: Playwright decides
    monkeypatch.setattr(browser_adapter.sys, "frozen", True, raising=False)
    browser_adapter.use_shared_browsers()
    chosen = os.environ["PLAYWRIGHT_BROWSERS_PATH"]
    assert chosen.endswith(expected) and (not variable or chosen == str(tmp_path / expected))
    monkeypatch.setenv("PLAYWRIGHT_BROWSERS_PATH", "0")
    browser_adapter.use_shared_browsers()
    assert os.environ["PLAYWRIGHT_BROWSERS_PATH"] == "0"
