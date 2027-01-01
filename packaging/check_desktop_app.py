"""Open the portable desktop app on Windows and use it as a new user would.

The zip is unpacked the way Explorer unpacks a download: every file carries Windows'
mark for files from the internet. Everything else runs in a temporary user folder. The
first start opens "My workspace", runs the sample test, verifies its evidence and closes
the window. The second start reaches the same user folder through a junction, as on a
computer whose user folder was moved to another drive, and has to find the same
workspace and result again.

Made for a build machine: it needs administrator rights, because WebView2 takes the
address for tests from an elevated process only out of the machine's registry.
"""

from __future__ import annotations

import ctypes
import os
import socket
import subprocess
import sys
import time
import winreg
from contextlib import contextmanager
from ctypes import wintypes
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from playwright.sync_api import Error as PlaywrightError
from playwright.sync_api import Page, sync_playwright

START_S = 120  # the first start of a new build is scanned by the virus checker
STEP_MS = 60_000
CLOSE_S = 60
WM_CLOSE = 0x0010
WEBVIEW_ARGUMENTS = r"SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments"


def _free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def _unpack_download(archive: Path, folder: Path) -> Path:
    with ZipFile(archive) as packed:
        packed.extractall(folder)
    for path in folder.rglob("*"):
        if path.is_file():
            Path(f"{path}:Zone.Identifier").write_text("[ZoneTransfer]\nZoneId=3\n", encoding="ascii")
    return folder / "Argus" / "Argus.exe"


@contextmanager
def _reachable_window(executable: Path, port: int):
    """Let this check reach the window of ``executable``; take the setting back afterwards."""
    with winreg.CreateKeyEx(winreg.HKEY_LOCAL_MACHINE, WEBVIEW_ARGUMENTS, 0, winreg.KEY_ALL_ACCESS) as key:
        winreg.SetValueEx(key, executable.name, 0, winreg.REG_SZ, f"--remote-debugging-port={port}")
        try:
            yield
        finally:
            winreg.DeleteValue(key, executable.name)


def _windows(pid: int) -> list[int]:
    """The visible top-level windows of one process."""
    user32 = ctypes.WinDLL("user32")
    found: list[int] = []

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def visit(hwnd, _):
        owner = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    user32.EnumWindows(visit, 0)
    return found


def _until(what: str, ready, app: subprocess.Popen, seconds: float):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if app.poll() is not None:
            raise RuntimeError(f"Argus.exe ended with code {app.returncode} before {what}")
        value = ready()
        if value:
            return value
        time.sleep(0.25)
    raise RuntimeError(f"Argus.exe did not get to this point in {seconds:.0f}s: {what}")


def _connect(playwright, port: int, app: subprocess.Popen):
    def ready():
        try:
            return playwright.chromium.connect_over_cdp(f"http://127.0.0.1:{port}")
        except PlaywrightError:
            return None  # nothing answers there yet

    return _until("its window can be reached", ready, app, START_S)


def _page(browser, app: subprocess.Popen, text: str) -> Page:
    """The window that shows ``text``."""
    pages: list[Page] = []
    # Waiting in Python alone does not take in new windows; a request to the browser does.
    session = browser.new_browser_cdp_session()

    def ready():
        session.send("Browser.getVersion")
        pages[:] = [page for context in browser.contexts for page in context.pages]
        return next((page for page in pages if page.get_by_text(text, exact=True).count()), None)

    try:
        return _until(f'a window shows "{text}"', ready, app, START_S)
    except RuntimeError as exc:
        seen = [(page.url, page.locator("body").inner_text()[:500]) for page in pages]
        raise RuntimeError(f"{exc}; windows: {seen}") from exc


def _close(app: subprocess.Popen) -> None:
    """Close every window the way the user does, and expect the app to end by itself."""
    deadline = time.monotonic() + CLOSE_S
    while app.poll() is None and time.monotonic() < deadline:
        for hwnd in _windows(app.pid):
            ctypes.WinDLL("user32").PostMessageW(hwnd, WM_CLOSE, 0, 0)
        time.sleep(1)
    if app.poll() is None:
        raise RuntimeError("Argus.exe is still running after its windows were closed")
    if app.returncode:
        raise RuntimeError(f"Argus.exe ended with code {app.returncode} when it was closed")


def _session(executable: Path, folder: Path, home: Path, use) -> None:
    port = _free_port()
    env = {**os.environ,
           "USERPROFILE": str(home), "HOME": str(home),
           "APPDATA": str(home / "AppData" / "Roaming"),
           "LOCALAPPDATA": str(home / "AppData" / "Local")}
    for name in ("ARGUS_GUI_STATE_DIR", "PYTHONPATH", "PYTHONHOME"):
        env.pop(name, None)
    with _reachable_window(executable, port):
        app = subprocess.Popen([executable], cwd=folder, env=env)
        try:
            with sync_playwright() as playwright:
                browser = _connect(playwright, port, app)
                start = _page(browser, app, "Start testing")
                start.get_by_role("button", name="My workspace").click()
                workspace = _page(browser, app, "How can I help?")
                workspace.set_default_timeout(STEP_MS)
                errors: list[str] = []
                workspace.on("pageerror", lambda error: errors.append(str(error)))
                use(workspace)
                if errors:
                    raise RuntimeError(f"the window reported script errors: {errors}")
            _close(app)
        finally:
            if app.poll() is None:
                subprocess.run(["taskkill", "/F", "/T", "/PID", str(app.pid)],
                               capture_output=True, check=False)


def _first_use(page: Page) -> None:
    page.get_by_role("button", name="Run smoke test", exact=True).first.click()
    page.wait_for_function(
        "state.conv.msgs.some(m => m.kind === 'run'"
        " && ['pass', 'fail', 'error', 'cancelled'].includes(m.snap.status))")
    card = page.locator("#thread").inner_text()
    if page.evaluate("state.conv.msgs.find(m => m.kind === 'run').snap.status") != "pass":
        raise RuntimeError(f"the sample test did not pass: {card}")
    page.get_by_role("button", name="Evidence", exact=True).last.click()
    page.wait_for_function("state.conv.msgs.some(m => m.kind === 'evidence')")
    if not page.evaluate("state.conv.msgs.find(m => m.kind === 'evidence').e.verified"):
        raise RuntimeError(f"its evidence was not verified: {page.locator('#thread').inner_text()}")
    print("Packaged desktop app: workspace opened, sample test passed, evidence verified")


def _next_use(page: Page) -> None:
    page.locator('[data-nav="history"]').click()
    page.get_by_role("dialog").get_by_role("button", name="Details").first.click()
    print("Packaged desktop app: reopened through a junction, earlier result found")


def check(archive: Path, root: Path) -> None:
    executable = _unpack_download(archive, root / "Downloads")
    folder = root / "start here"
    folder.mkdir()
    home = root / "other drive" / "user"
    (home / "AppData" / "Roaming").mkdir(parents=True)
    (home / "AppData" / "Local").mkdir()
    _session(executable, folder, home, _first_use)
    link = root / "user"
    subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(home)], check=True, capture_output=True)
    try:
        _session(executable, folder, link, _next_use)
    finally:
        link.rmdir()


if __name__ == "__main__":
    with TemporaryDirectory(prefix="argus-desktop-", ignore_cleanup_errors=True) as scratch:
        check(Path(sys.argv[1]).resolve(strict=True), Path(scratch).resolve())
