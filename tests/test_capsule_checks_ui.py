"""Exercise the desktop bridge without a real host, guest or API connection."""

import sys

from argus.gui import capsule_checks
from tests import test_gui_browser

desktop_browser = test_gui_browser.desktop_browser


def test_blocked_capsule_stops_before_model_or_vm_and_offers_setup(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    page.set_default_timeout(8000)
    monkeypatch.setattr(capsule_checks, "hyperv_host", lambda: {
        "hypervisor": True, "tools": True, "service": True, "access": "denied", "switches": []})
    monkeypatch.setattr(capsule_checks, "sys", type("Host", (), {"platform": "win32"}))
    calls = []
    monkeypatch.setattr(api, "start_roam", lambda *args: calls.append("roam"))
    monkeypatch.setattr(api, "run_tests", lambda *args: calls.append("run"))
    page.locator("#input").fill("Roam notepad.exe in a Hyper-V capsule for 5 minutes")
    page.locator("#input").press("Enter")
    page.locator("#followups").get_by_role("button", name="Start Roam").click()
    page.get_by_text("Windows denied access", exact=False).wait_for()
    page.get_by_role("button", name="Capsule setup", exact=True).click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_text("Account access", exact=True).wait_for()
    dialog.get_by_text("Prepared disk", exact=True).last.wait_for()
    assert dialog.get_by_role("button", name="Test guest boot").is_disabled()
    dialog.get_by_text("checks passed", exact=False).click()
    dialog.get_by_text("Windows reports an active hypervisor.").wait_for()
    page.locator("#workspace-close").click()
    page.evaluate("execute(I('run', {tests:'all',environment:'capsule',capsule_provider:'hyperv'}))")
    assert not api._jobs and not calls


def test_inspect_local_iso_while_windows_build_is_disabled(desktop_browser):
    page, _, root = desktop_browser
    image = root / "local.iso"
    image.write_bytes(bytes(16 * 2048) + b"\x01CD001\x01" + bytes(2048 - 7)
                      + b"\xffCD001\x01" + bytes(32 * 2048))
    page.set_default_timeout(15000)
    page.locator("#settings-btn").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Capsules").click()
    dialog.get_by_text("Inspect installation media", exact=True).click()
    dialog.get_by_label("ISO file").fill(str(image))
    dialog.get_by_role("button", name="Inspect ISO").click()
    digest = dialog.get_by_label("SHA-256", exact=True)
    digest.wait_for()
    assert len(digest.input_value()) == 64
    dialog.get_by_role("button", name="Build from ISO").click()
    expected_os = "windows-11" if sys.platform == "win32" else "ubuntu"
    assert dialog.get_by_label("Operating system").input_value() == expected_os
    dialog.get_by_label("Operating system").select_option("windows-11")
    assert dialog.get_by_role("button", name="Build verified image").is_disabled()
    assert dialog.get_by_label("Installation ISO", exact=True).is_hidden()
    assert dialog.get_by_role("button", name="Inspect ISO").is_enabled()
    assert dialog.get_by_role("button", name="Prepare guest files").is_disabled()
    assert "No supported Windows profiles" in dialog.inner_text()
