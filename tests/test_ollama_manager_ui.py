"""Exercise the model manager through the desktop bridge, without a live Ollama server."""

import pytest
import yaml

from tests import test_gui_browser

desktop_browser = test_gui_browser.desktop_browser

PRESET = "gemma3:4b"
UNUSED = "llama3.2:3b"


def model_info(name, digest):
    return {
        "name": name, "digest": digest, "size": 2_000_000_000,
        "parameters": "4B", "family": name.split(":")[0], "quantization": "Q4_K_M",
    }


class FakeOllama:
    """Only replace the daemon boundary. Keep the actual project and settings code."""

    def __init__(self):
        self.models = [model_info(UNUSED, "a" * 64)]
        self.job = None
        self.pulls = []
        self.cancelled = []
        self.removed = []
        self.error = ""

    def inventory(self, endpoint=""):
        if self.error:
            return {"ok": False, "error": self.error, "models": []}
        return {"ok": True, "models": self.models}

    def inspect(self, endpoint, model):
        return {"ok": True, "chat": True, "vision": model == PRESET,
                "embedding": False, "capabilities_known": True}

    def pull(self, endpoint, model):
        self.pulls.append(model)
        self.job = {
            "id": "d" * 32, "model": model, "endpoint": endpoint, "running": True,
            "status": "running", "detail": "Downloading model", "completed": 35, "total": 100,
        }
        return self.status()

    def status(self):
        return {"ok": True, "job": self.job}

    def finish_download(self):
        self.models = [*self.models, model_info(self.job["model"], "b" * 64)]
        self.job = dict(self.job, running=False, status="success", detail="Downloaded", completed=100)

    def cancel(self, job_id):
        self.cancelled.append(job_id)
        self.job = dict(self.job, running=False, status="cancelled", detail="Download cancelled")
        return {"ok": True}

    def remove(self, endpoint, model, digest):
        self.removed.append((model, digest))
        self.models = [m for m in self.models if m["name"] != model]
        return {"ok": True}


@pytest.fixture
def manager(desktop_browser, monkeypatch):
    page, api, project = desktop_browser
    monkeypatch.delenv("ARGUS_BASE_URL", raising=False)
    fake = FakeOllama()
    monkeypatch.setattr(api, "_ollama", fake)
    return page, fake, project / ".argus" / "config.yaml"


def open_manager(page):
    page.locator("#model-btn").click()
    page.get_by_role("menuitem", name="Manage Ollama models").click()
    dialog = page.locator("#workspace-dialog")
    dialog.get_by_role("heading", name="Ollama models", exact=True).wait_for()
    return dialog


def button(scope, name):
    return scope.get_by_role("button", name=name, exact=True)


def model_row(dialog, name):
    return dialog.locator(".ollama-model-row").filter(has_text=name)


def test_download_in_background_then_use_as_project_default(manager):
    page, fake, config = manager
    initial = yaml.safe_load(config.read_text())
    initial["provider"] = "openai"
    config.write_text(yaml.safe_dump(initial))
    page.reload()
    page.locator("#model-label").filter(has_text=initial["providers"]["openai"]["model"]).wait_for()
    dialog = open_manager(page)
    model_row(dialog, UNUSED).wait_for()
    choice = dialog.get_by_role("combobox", name="Choose a model")
    assert choice.input_value() == PRESET
    button(dialog, "Download").click()
    button(dialog, "Cancel download").wait_for()
    page.locator("#workspace-close").click()
    dialog.wait_for(state="hidden")

    dialog = open_manager(page)
    button(dialog, "Cancel download").wait_for()
    assert fake.pulls == [PRESET] and not fake.cancelled
    fake.finish_download()
    row = model_row(dialog, PRESET)
    button(row, "Use model").wait_for()
    # Installing a model should not opt the project into using it.
    assert yaml.safe_load(config.read_text())["provider"] == "openai"
    button(row, "Use model").click()
    row.get_by_text("In use").wait_for()
    assert button(row, "Remove").count() == 0
    page.locator("#model-btn").filter(has_text=PRESET).wait_for()
    saved = yaml.safe_load(config.read_text())
    assert saved["provider"] == "ollama" and saved["providers"]["ollama"]["model"] == PRESET
    assert saved["providers"]["openai"] == initial["providers"]["openai"]

    page.reload()
    page.locator("#model-btn").filter(has_text=PRESET).wait_for()
    row = model_row(open_manager(page), PRESET)
    row.get_by_text("In use").wait_for()
    assert button(row, "Remove").count() == 0 and fake.pulls == [PRESET]


def test_cancel_custom_download_leaves_project_unchanged(manager):
    page, fake, config = manager
    original = config.read_bytes()
    dialog = open_manager(page)
    model_row(dialog, UNUSED).wait_for()
    dialog.get_by_role("combobox", name="Choose a model").select_option("custom")
    dialog.get_by_role("textbox", name="Model name").fill("qwen2.5:3b")
    button(dialog, "Download").click()
    cancel = button(dialog, "Cancel download")
    cancel.click()
    cancel.wait_for(state="hidden")
    assert fake.pulls == ["qwen2.5:3b"] and fake.cancelled == [fake.job["id"]]
    assert model_row(dialog, "qwen2.5:3b").count() == 0
    assert config.read_bytes() == original


def test_remove_requires_confirmation_and_uses_reviewed_digest(manager):
    page, fake, config = manager
    original = config.read_bytes()
    dialog = open_manager(page)
    row = model_row(dialog, UNUSED)
    button(row, "Remove").click()
    button(dialog, "Remove model").wait_for()
    assert UNUSED in dialog.inner_text() and not fake.removed
    button(dialog, "Cancel").click()
    button(row, "Remove").wait_for()
    assert not fake.removed
    button(row, "Remove").click()
    button(dialog, "Remove model").click()
    dialog.get_by_role("heading", name="Ollama models", exact=True).wait_for()
    row.wait_for(state="hidden")
    assert fake.removed == [(UNUSED, "a" * 64)]
    assert config.read_bytes() == original


def test_offline_inventory_can_be_refreshed(manager):
    page, fake, _ = manager
    fake.error = "Could not connect to Ollama."
    dialog = open_manager(page)
    error = dialog.get_by_text(fake.error)
    error.wait_for()
    fake.error = ""
    button(dialog, "Refresh").click()
    model_row(dialog, UNUSED).wait_for()
    error.wait_for(state="hidden")
    assert not fake.pulls and not fake.removed


def test_start_offline_service_from_model_settings(manager, monkeypatch):
    from argus.gui import ollama_runtime

    page, fake, _ = manager
    starts = []
    fake.error = "Ollama is stopped"
    monkeypatch.setattr(ollama_runtime, "info", lambda: {"can_start": True, "can_install": False})

    def simulate_start():
        starts.append(True)
        fake.error = ""
        return {"ok": True}

    monkeypatch.setattr(ollama_runtime, "start", simulate_start)
    page.locator("#settings-btn").click()
    dialog = page.locator("#workspace-dialog")
    button(dialog, "Manage Ollama models").click()
    button(dialog, "Start Ollama").wait_for()
    assert not starts
    button(dialog, "Start Ollama").click()
    model_row(dialog, UNUSED).wait_for()
    assert starts == [True] and not fake.pulls


def test_retry_custom_tag_after_failure(manager):
    page, fake, config = manager
    original = config.read_bytes()
    dialog = open_manager(page)
    dialog.get_by_role("combobox", name="Choose a model").select_option("custom")
    custom = dialog.get_by_role("textbox", name="Model name")
    custom.fill("qwen2.5:3b")
    button(dialog, "Download").click()
    button(dialog, "Cancel download").wait_for()
    fake.job.update(status="error", running=False, detail="Model not found.")
    dialog.get_by_text("Model not found.", exact=False).wait_for()
    assert custom.input_value() == "qwen2.5:3b"
    assert config.read_bytes() == original and fake.pulls == ["qwen2.5:3b"]


def test_update_needs_a_specific_click_and_confirmation(manager):
    page, fake, _ = manager
    dialog = open_manager(page)
    update = button(model_row(dialog, UNUSED), "Update")
    page.once("dialog", lambda confirmation: confirmation.dismiss())
    update.click()
    assert not fake.pulls
    page.once("dialog", lambda confirmation: confirmation.accept())
    update.click()
    button(dialog, "Cancel download").wait_for()
    assert fake.pulls == [UNUSED]
    button(dialog, "Cancel download").click()
    button(dialog, "Cancel download").wait_for(state="hidden")
