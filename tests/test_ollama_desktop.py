"""Project protection and persisted model selection through the public desktop bridge."""
import pytest
import yaml

from argus.gui.app import ArgusAPI
from tests.test_ollama_manager_ui import PRESET, UNUSED, FakeOllama, model_info


@pytest.fixture
def project(tmp_path, monkeypatch):
    for key in ("ARGUS_MODEL", "ARGUS_PROVIDER", "ARGUS_BASE_URL", "ARGUS_API_KEY"):
        monkeypatch.delenv(key, raising=False)
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    api = ArgusAPI(tmp_path)
    assert api.init_project()["ok"]
    daemon = FakeOllama()
    daemon.models.append(model_info(PRESET, "b" * 64))
    monkeypatch.setattr(api, "_ollama", daemon)
    return api, tmp_path / ".argus/config.yaml", daemon


def test_new_projects_start_with_available_tag_and_protect_active_model(project):
    api, _, fake = project
    data = api.ollama_library()
    assert data["ok"]
    assert api.app_info()["model"] == PRESET
    assert data["models"][1]["protected"] == "In use"
    assert not api.ollama_review_removal(data["revision"], PRESET, "b" * 64)["ok"]
    assert not api.ollama_remove("guess")["ok"] and not fake.removed


def test_stale_removal_does_not_delete_new_selection(project):
    api, config, fake = project
    revision = api.ollama_library()["revision"]
    review = api.ollama_review_removal(revision, UNUSED, "a" * 64)
    assert review["ok"]
    assert api.ollama_use(revision, UNUSED, "a" * 64)["ok"]
    assert ArgusAPI(config.parent.parent).app_info()["model"] == UNUSED
    assert not api.ollama_remove(review["token"])["ok"]
    assert not fake.removed
    assert not api.ollama_pull(revision, PRESET)["ok"] and not fake.pulls


def test_only_a_single_review_can_authorize_shared_removal(project):
    api, _, fake = project
    revision = api.ollama_library()["revision"]
    assert not api.ollama_review_removal(revision, UNUSED, "c" * 64)["ok"]
    token = api.ollama_review_removal(revision, UNUSED, "a" * 64)["token"]
    assert api.ollama_remove(token)["ok"]
    assert not api.ollama_remove(token)["ok"]
    assert fake.removed == [(UNUSED, "a" * 64)]


def test_no_remote_actions_or_unintended_config_edits(project):
    api, config, fake = project
    raw = yaml.safe_load(config.read_text())
    raw["providers"]["ollama"]["base_url"] = "https://other.invalid"
    config.write_text(yaml.safe_dump(raw))
    data = api.ollama_library()
    assert not data["ok"] and "local" in data["error"]
    assert not api.ollama_pull(api.desktop_settings()["revision"], PRESET)["ok"]
    assert not fake.pulls


def test_repair_old_tag_and_respect_host_policy(project, monkeypatch):
    api, config, fake = project
    raw = yaml.safe_load(config.read_text())
    raw["providers"]["ollama"]["model"] = "old:cloud"
    config.write_text(yaml.safe_dump(raw))
    unchanged = config.read_bytes()
    monkeypatch.setenv("ARGUS_MODEL", "pinned")
    data = api.ollama_library()
    assert data["ok"] and data["activation_error"]
    assert not api.ollama_use(data["revision"], UNUSED, "a" * 64)["ok"]
    assert config.read_bytes() == unchanged
    monkeypatch.delenv("ARGUS_MODEL")
    assert api.ollama_use(data["revision"], UNUSED, "a" * 64)["ok"]
    assert api.app_info()["model"] == UNUSED and not fake.removed


def test_cannot_activate_embedding_or_remove_project_memory_model(project, monkeypatch):
    api, config, fake = project
    raw = yaml.safe_load(config.read_text())
    raw["knowledge"] = {"enabled": True, "type": "semantic", "embedding_backend": "ollama",
                        "embedding_model": UNUSED, "embedding_url": "http://localhost:11434"}
    config.write_text(yaml.safe_dump(raw))
    data = api.ollama_library()
    assert data["models"][0]["protected"] == "Project memory"
    assert not api.ollama_review_removal(data["revision"], UNUSED, "a" * 64)["ok"]
    monkeypatch.setattr(fake, "inspect", lambda *args: {"ok": True, "chat": False, "embedding": True})
    assert not api.ollama_use(data["revision"], UNUSED, "a" * 64)["ok"]
    assert api.app_info()["model"] == PRESET


def test_background_execution_guards(project):
    api, _, fake = project
    revision = api.ollama_library()["revision"]
    api._watch = {"running": True}
    assert not api.ollama_pull(revision, UNUSED)["ok"] and not fake.pulls
    assert not api.ollama_use(revision, UNUSED, "a" * 64)["ok"]
    assert not api.ollama_review_removal(revision, UNUSED, "a" * 64)["ok"]
