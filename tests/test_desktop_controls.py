"""Desktop settings are editing the real project, not just a preview."""
from dataclasses import fields
from pathlib import Path

import pytest
import yaml

from argus.config import CapsuleConfig, load_config
from argus.gui.app import ArgusAPI


@pytest.fixture
def workspace(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    for name in ("ARGUS_PROVIDER", "ARGUS_API_KEY", "ARGUS_MODEL", "ARGUS_BASE_URL",
                 "ARGUS_EXECUTION_ENVIRONMENT", "ARGUS_CAPSULE_PROVIDER"):
        monkeypatch.delenv(name, raising=False)
    root = tmp_path / "Sample project"
    root.mkdir()
    api = ArgusAPI(root)
    assert api.init_project()["ok"]
    return root, api


def test_roam_history_survives_restart_and_omits_private_action_data(workspace):
    import json

    from argus.engine.roam import roam
    from argus.tokens import Budget
    from tests.conftest import FakeAdapter, FakeProvider

    root, api = workspace
    folder = root / ".argus/roam/20261223-100001-12345678"
    provider = FakeProvider([json.dumps({"action": "type", "text": "private text", "element_id": 1})])
    session = roam("sample.exe", provider, FakeAdapter(), Budget(max_tokens=121, tracker=provider.tracker),
                   folder, project_dir=root)
    api = ArgusAPI(root)
    rows = api.recent_runs()
    assert len(rows) == 1
    row = rows[0]
    assert row["test"] == "Roam · sample.exe" and row["status"] == "done"
    assert row["actions"] == 1 and row["findings"] == 0
    assert row["evidence_key"] == session.ates_run_id
    assert api.evidence(row["evidence_key"])["verified"]
    details = api.run_details(row["id"])
    assert details["ok"] and details["actions"] == 1
    assert "type" in details["steps"][0]["text"]
    assert "private text" not in str(details) + str(row)
    assert not api.run_details("roam:../" + folder.name)["ok"]
    old = json.loads((folder / "session.json").read_text(encoding="utf-8"))
    del old["ates_run_id"], old["execution_status"]
    (folder / "session.json").write_text(json.dumps(old), encoding="utf-8")
    api.save_conversations([{"id": "chat", "msgs": [{"kind": "roam", "snap": {
        "target": "sample.exe", "report": ".argus/roam/" + folder.name + "/report.md",
        "key": session.ates_run_id, "status": "done"}}]}])
    assert api.recent_runs()[0]["evidence_key"] == session.ates_run_id
    (folder / "session.json").write_text('{"actions": [null]}', encoding="utf-8")
    assert not api.recent_runs() and not api.run_details(row["id"])["ok"]


def test_capsule_options_persist_without_leaking_or_rebinding_the_image(workspace):
    root, api = workspace
    path = root / ".argus/config.yaml"
    raw = yaml.safe_load(path.read_text())
    raw["execution"]["capsule"] = {
        "guest_token_ref": "secret://argus/never-echo", "image": "keep.vhdx",
        "switch_name": "Private", "other": "leave alone",
    }
    path.write_text(yaml.safe_dump(raw))
    settings = api.desktop_settings()
    assert "never-echo" not in str(settings)
    assert {f.name for f in fields(CapsuleConfig)} - {"guest_token_ref"} <= settings["capsule"].keys()
    changed = api.save_desktop_settings("machine", settings["revision"], {
        "cpu_count": "3", "memory_mb": "6144", "agent_timeout_seconds": "12.5",
        "boot_timeout_seconds": "200", "guest_port": "9999", "guest_os": "windows",
        "network_mode": "allowlist", "egress_allowlist": "10.2.0.0/16\n10.3.0.0/16",
        "allow_dhcp": False, "failure_allow_reconnect": False,
    })
    assert changed["ok"], changed
    assert changed["capsule"]["cpu_count"] == 3
    assert "never-echo" not in str(changed)
    cfg = load_config(root).execution.capsule
    assert (cfg.memory_mb, cfg.agent_timeout_seconds, cfg.boot_timeout_seconds) == (6144, 12.5, 200)
    assert cfg.guest_port == 9999 and cfg.guest_os == "windows"
    assert cfg.egress_allowlist == ("10.2.0.0/16", "10.3.0.0/16") and not cfg.allow_dhcp
    assert not cfg.failure_allow_reconnect
    assert cfg.image == "keep.vhdx" and cfg.switch_name == "Private"
    assert yaml.safe_load(path.read_text())["execution"]["capsule"]["other"] == "leave alone"
    assert not api.save_desktop_settings("machine", settings["revision"], {"cpu_count": 2})["ok"]
    cleared = api.save_desktop_settings("machine", changed["revision"], {"cpu_count": "", "memory_mb": ""})
    assert cleared["ok"] and load_config(root).execution.capsule.cpu_count is None


@pytest.mark.parametrize("changes", [
    {"guest_port": "70000"}, {"cpu_count": "0"}, {"memory_mb": "-1"},
    {"boot_timeout_seconds": "nan"}, {"agent_timeout_seconds": "0"},
    {"network_mode": "allowlist", "egress_allowlist": "bad prefix"},
    {"default_execution_mode": "shared_user", "allowed_execution_modes": ["isolated"]},
    {"guest_token_ref": "secret://someone-else"}, {"allow_external_switch": True},
    {"guest_transport": "http"}, {"rotate_session_token": False},
])
def test_invalid_machine_setting_never_changes_project(workspace, changes):
    root, api = workspace
    path = root / ".argus/config.yaml"
    before = path.read_bytes()
    result = api.save_desktop_settings("machine", api.desktop_settings()["revision"], changes)
    assert not result["ok"] and result["error"]
    assert path.read_bytes() == before


def test_memory_settings_and_storage_path_are_round_tripped(workspace):
    root, api = workspace
    result = api.save_desktop_settings("knowledge", api.desktop_settings()["revision"], {
        "enabled": True, "type": "json", "persist_dir": "data/saved memory",
    })
    assert result["ok"], result
    cfg = load_config(root)
    assert cfg.knowledge_persist_dir() == root / "data/saved memory"
    assert result["knowledge"]["persist_dir"] == "data/saved memory"
    assert not api.save_desktop_settings("knowledge", result["revision"], {
        "enabled": True, "type": "json", "persist_dir": "../outside",
    })["ok"]
    assert not api.save_desktop_settings("knowledge", result["revision"], {
        "enabled": True, "type": "external", "vector_url": "https://key@service.invalid",
    })["ok"]
    assert api.save_desktop_settings("knowledge", result["revision"], {
        "enabled": False, "type": "json", "persist_dir": "",
    })["ok"]
    assert not load_config(root).knowledge.enabled
    assert load_config(root).knowledge_persist_dir() is None
    assert api.app_info()["memory"] is False
    assert not api.set_memory(True)["memory"]


def test_local_semantic_search_uses_the_configured_embedding_model(workspace, monkeypatch):
    from argus.adapters.base import Observation
    from argus.knowledge.embeddings import EmbeddingGenerator

    root, api = workspace
    calls = []
    vectors = [[1.0, 0.0]]

    def respond(self, url, **kwargs):
        assert self.trust_env is False
        assert url == "http://localhost:11434/api/embed"
        assert kwargs["allow_redirects"] is False and kwargs["timeout"] <= 15
        calls.append(kwargs["json"])
        return type("Result", (), {"status_code": 200, "json": lambda _: {"embeddings": vectors}})()

    monkeypatch.setattr("requests.Session.post", respond)
    values = {"enabled": True, "type": "semantic", "embedding_backend": "ollama",
              "embedding_model": "nomic-embed-text:latest", "embedding_url": "http://localhost:11434/"}
    check = api.check_embeddings(values)
    assert check["ok"] and check["dimensions"] == 2
    assert calls == [{"model": "nomic-embed-text:latest", "input": ["Connection check"]}]
    saved = api.save_desktop_settings("knowledge", api.desktop_settings()["revision"], values)
    assert saved["ok"], saved
    assert saved["knowledge"]["embedding_backend"] == "ollama"
    assert saved["knowledge"]["embedding_url"] == "http://localhost:11434"
    store = load_config(root).make_knowledge_store()
    try:
        assert len(calls) == 1
        store.record_state(Observation(window_title="Feline"), "example", "session", 0)
        assert store.retrieve(Observation(window_title="Cat"), "example").similar_states[0].similarity == 1
        assert "ollama" in store.backend_info()["label"].lower()
        vectors[0] = [1.0, 0.0, 0.5]
        store.retrieve(Observation(window_title="Cat"), "example")
        assert "unavailable" in store.backend_info()["label"]
    finally:
        store.close()
    assert EmbeddingGenerator("test", backend="ollama").embed("check") == vectors[0]


@pytest.mark.parametrize("url", ["https://example.org", "http://a:b@localhost", "http://localhost:5001/?foo=1"])
def test_embedding_check_rejects_external_or_credential_urls(workspace, url):
    _, api = workspace
    values = {"enabled": True, "type": "semantic", "embedding_model": "expected",
              "embedding_backend": "ollama", "embedding_url": url}
    assert not api.check_embeddings(values)["ok"]
    assert not api.save_desktop_settings("knowledge", api.desktop_settings()["revision"], values)["ok"]


def test_vectors_are_partitioned_by_service_model_and_dimensions():
    from argus.knowledge.embeddings import EmbeddingGenerator, target_collections, vector_collection

    model = EmbeddingGenerator("first", "ollama")
    names = {vector_collection(e, "app", "states", d)
             for e in (model, EmbeddingGenerator("first"), EmbeddingGenerator("second", "ollama"))
             for d in (2, 3)}
    assert len(names) == 6
    assert target_collections("app", names | {"app_states", "app_bugs", "app_other", "myapp_states"}) == (
        names | {"app_states", "app_bugs"})


@pytest.mark.parametrize("routed", ["notepad.exe", "notepad.exe?"])
def test_direct_roam_question_preserves_executable_but_not_punctuation(routed):
    from argus.gui.assistant import validate_intent

    result = validate_intent({"intent": "roam", "args": {"target": routed}},
                             "Hi, can you roam notepad.exe?", {})
    assert result["intent"] == "roam"
    assert result["args"]["target"] == "notepad.exe"
    assert result["args"]["adapter"] == "desktop-gui"
    for full in ("https://example.org/notepad.exe?", "notepad.exe --file a?", "notepad.exe --secret"):
        assert validate_intent({"intent": "roam", "args": {"target": full.split()[0].rstrip("?")}},
                               "Can you roam " + full, {})["intent"] == "chat"


def test_exact_windows_target_and_separate_arguments(tmp_path):
    from argus.adapters.windows_gui import _windows_launch_args
    from argus.gui.test_editor import editor_view, serialize_test

    executable = tmp_path / "My application.exe"
    executable.touch()
    assert _windows_launch_args(str(executable)) == [str(executable)]
    text, spec = serialize_test({
        "target": str(executable), "adapter": "desktop-gui", "name": "Start",
        "arguments": ["--profile", "User one"],
        "rows": [{"kind": "assert", "phase": "steps", "assertion": "process_running", "value": True}],
    }, {})
    import os
    import shlex
    argv = _windows_launch_args(spec.launch) if os.name == "nt" else shlex.split(spec.launch)
    assert argv == [str(executable), "--profile", "User one"]
    reopened = editor_view(yaml.safe_load(text))
    assert reopened["target"] == str(executable)
    assert reopened["arguments"] == ["--profile", "User one"]
    assert serialize_test(reopened, {})[1].launch == spec.launch


@pytest.mark.parametrize("adapter,check", [("browser", "text_visible"), ("cli", "stdout_contains")])
def test_regression_keeps_target_and_blocks_unresolved_expectation(workspace, adapter, check):
    from argus.engine.roam_impl import Finding, RoamSession, _write_regressions
    from argus.engine.spec import parse_spec
    from argus.gui.test_editor import has_draft_placeholder

    root, api = workspace
    target = "https://example.invalid" if adapter == "browser" else '"my program.exe" --example'
    session = RoamSession(target, "fixture", adapter=adapter)
    session.findings.append(Finding('"Wrong" response', "high", "", "crash", "", 0))
    folder = root / ".argus/roam/fixture"
    folder.mkdir(parents=True)
    _write_regressions(session, folder)
    draft = api.regression_stub("old", path=str(next(folder.glob("*.test.yaml")).relative_to(root)))
    assert draft["ok"], draft
    spec = parse_spec(draft["yaml"])
    assert spec.launch == target and spec.adapter == adapter
    assert has_draft_placeholder(spec) and spec.steps[-1].assertion == check
    assert not api.save_test(draft["id"])["ok"]


def test_saved_model_probe_classifies_failures_without_response_content(workspace, monkeypatch):
    import requests
    root, api = workspace
    config = root / ".argus/config.yaml"
    raw = yaml.safe_load(config.read_text())
    raw["providers"]["openai"]["api_key"] = "dummy"
    config.write_text(yaml.safe_dump(raw))
    for code, category in [(401, "credential"), (404, "model"), (429, "rate"), (503, "service")]:
        reply = requests.Response()
        reply.status_code = code
        reply._content = b"PRIVATE_RESPONSE"
        monkeypatch.setattr(requests, "post", lambda *a, response=reply, **kw: response)
        result = api.test_model_connection("openai")
        assert not result["ok"] and category in result["error"].lower()
        assert "PRIVATE_RESPONSE" not in str(result)
    reply.status_code = 200
    reply._content = b'{"choices":[{"message":{"content":"OK"}}]}'
    limited = requests.Response()
    limited.status_code = 429
    limited._content = b"PRIVATE_RESPONSE"
    monkeypatch.setattr(requests, "post", lambda *a, **kw:
                        limited if isinstance(kw["json"]["messages"][-1]["content"], list) else reply)
    result = api.test_model_connection("openai")
    assert result["ok"] and result["vision"] == "Unverified"


def test_ollama_probe_distinguishes_missing_model_and_slow_start(workspace, monkeypatch):
    import requests
    _, api = workspace
    calls = []

    def missing(url, **args):
        calls.append(args)
        response = requests.Response()
        response.status_code = 404
        response._content = b'{"error":"do not echo this body"}'
        return response

    monkeypatch.setattr(requests, "post", missing)
    result = api.test_model_connection("ollama")
    assert not result["ok"] and "Find local models" in result["error"]
    assert "do not echo" not in result["error"]
    assert 20 < calls[0]["timeout"] <= 120

    def timeout(*args, **kwargs):
        raise requests.Timeout()

    monkeypatch.setattr(requests, "post", timeout)
    assert "timed out" in api.test_model_connection("ollama")["error"]


def test_list_installed_models_only_queries_local_ollama(workspace, monkeypatch):
    import requests
    _, api = workspace
    seen = []
    def tags(url, **kwargs):
        seen.append(url)
        reply = requests.Response()
        reply.status_code = 200
        reply._content = b'{"models":[{"name":"local:small"},{"name":"local:big"}]}'
        return reply
    monkeypatch.setattr(requests, "get", tags)
    assert not api.local_models("https://external.invalid")["ok"]
    assert api.local_models("http://localhost:11434")["models"] == ["local:big", "local:small"]
    assert seen == ["http://localhost:11434/api/tags"]


def test_start_without_a_project_and_reopen_working_folder(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    opened = []
    def opener(path):
        opened.append(path)
        return {"ok": True}

    window = ArgusAPI(project_required=True, project_opener=opener)
    assert window.open_workspace()["ok"]
    folder, = opened
    assert folder.is_relative_to(tmp_path)
    assert (folder / ".argus/smoke.test.yaml").exists()
    assert not (tmp_path / ".argus").exists()
    project = ArgusAPI(folder)
    settings = project.desktop_settings()
    assert settings["ok"] and settings["knowledge"]["type"] == "json"
    assert window.open_workspace()["ok"]
    assert opened == [folder, folder]
    assert project.desktop_settings()["revision"] == settings["revision"]
    assert Path(window.app_info()["workspace_path"]) == folder
