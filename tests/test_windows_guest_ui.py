"""Desktop ISO walkthrough using local fixtures, with no elevated access or installation."""
from pathlib import Path

from argus.gui import windows_guest as guest
from tests import test_gui_browser
from tests.test_windows_guest_setup import setup_values

desktop_browser = test_gui_browser.desktop_browser


def open_form(page):
    page.set_default_timeout(12000)
    page.locator("#settings-btn").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Capsules", exact=True).click()
    dialog.get_by_role("button", name="Build from ISO", exact=True).click()
    dialog.get_by_label("Operating system").select_option("windows-11")
    dialog.get_by_role("button", name="Save setup", exact=True).wait_for()
    return dialog


def prepare(desktop_browser, monkeypatch, available=False):
    page, api, project = desktop_browser
    values = setup_values(project, monkeypatch)
    fixture = guest.inspect_media(values["iso"])
    fixture.update(name="operator.iso", description="Fixture")
    monkeypatch.setattr(api, "inspect_installation_iso", lambda p: fixture)
    monkeypatch.setattr(guest, "_host", lambda: ("", ["Private lab"]) if available else ("Sign out first", []))
    dialog = open_form(page)
    dialog.get_by_label("ISO file", exact=True).fill(values["iso"])
    dialog.get_by_role("button", name="Inspect ISO", exact=True).click()
    dialog.get_by_role("button", name="Prepare guest files").wait_for()
    page.wait_for_function("document.querySelector('.guest-media')?.parentElement.querySelector('select')?.value === 'core'")
    return dialog, values


def test_prepare_support_media_and_reopen(desktop_browser, monkeypatch):
    _, api, _ = desktop_browser
    dialog, values = prepare(desktop_browser, monkeypatch)
    assert dialog.get_by_label("Guest edition").input_value() == "core"
    assert "no built-in trial" in dialog.inner_text()
    dialog.get_by_text("Install Windows in Hyper-V", exact=True).click()
    assert dialog.get_by_role("button", name="Install Windows in a VM").is_disabled()
    assert "Sign out first" in dialog.inner_text()
    dialog.get_by_role("button", name="Prepare guest files").click()
    dialog.get_by_role("heading", name="Guest files prepared").wait_for()
    assert Path(dialog.get_by_label("Guest support ISO").input_value()).is_file()
    assert not api._jobs
    dialog.get_by_role("button", name="Back to setup").click()
    assert dialog.get_by_label("ISO file", exact=True).input_value() == values["iso"]
    assert dialog.get_by_label("Guest edition").input_value() == "core"


def test_manual_confirmation_and_reset(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    calls = []
    monkeypatch.setattr(api, "prepare_windows_guest", lambda *args: calls.append(args))
    dialog, values = prepare(desktop_browser, monkeypatch, available=True)
    dialog.get_by_text("Install Windows in Hyper-V", exact=True).click()
    install = dialog.get_by_role("button", name="Install Windows in a VM")
    check = dialog.get_by_role("checkbox", name="I have the rights")
    assert install.is_disabled()
    dialog.get_by_label("Internal switch", exact=True).select_option("Private lab")
    dialog.get_by_label("Approved ISO SHA-256").fill(values["inspected_sha256"])
    assert install.is_disabled()
    check.check()
    assert install.is_enabled()
    page.once("dialog", lambda prompt: prompt.dismiss())
    install.click()
    assert not calls and not check.is_checked() and install.is_disabled()
    check.check()
    dialog.get_by_role("button", name="Save setup").click()
    dialog.get_by_text("Setup saved for this project.", exact=False).wait_for()
    assert "license_confirmed" not in api.windows_guest_setup()["settings"]
    dialog.get_by_label("ISO file", exact=True).fill("different.iso")
    assert not check.is_checked() and install.is_disabled()
    assert dialog.get_by_role("button", name="Prepare guest files").is_disabled()
    assert not calls
