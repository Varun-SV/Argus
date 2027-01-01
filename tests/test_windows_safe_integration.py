from __future__ import annotations

import ctypes
import subprocess
import sys
import time
from pathlib import Path

import pytest

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="Windows UIA regression test")


class _Point(ctypes.Structure):
    _fields_ = [("x", ctypes.c_long), ("y", ctypes.c_long)]


def _cursor_position() -> tuple[int, int]:
    point = _Point()
    assert ctypes.windll.user32.GetCursorPos(ctypes.byref(point))
    return point.x, point.y


def _foreground_window() -> int:
    return int(ctypes.windll.user32.GetForegroundWindow())


def _require_foreground(window, *, timeout: float = 2.0) -> int:
    """Establish the foreground precondition or skip on restricted CI desktops."""
    expected = int(window.handle)
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        window.set_focus()
        time.sleep(0.1)
        current = _foreground_window()
        if current == expected:
            return current
    pytest.skip(
        "Windows runner refused the foreground-focus precondition required by this UIA test"
    )


def _connect_unrelated_window(proc, title: str, *, timeout: float = 10.0):
    """Connect to a fixture window launched via *proc* (handling venv launcher children)."""
    import psutil
    from pywinauto import Application, Desktop

    from argus.adapters.windows_gui import _is_system_overlay_window
    from argus.adapters.windows_safe import SafeWindowsGUIAdapter

    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            parent = psutil.Process(proc.pid)
            pids = {proc.pid, *(c.pid for c in parent.children(recursive=True))}
        except psutil.NoSuchProcess:
            pids = {proc.pid}
        for hwnd in SafeWindowsGUIAdapter._visible_handles(pids):
            try:
                win = Desktop(backend="uia").windows(handle=hwnd)[0]
                if int(win.process_id()) not in pids:
                    continue
                if _is_system_overlay_window(win):
                    continue
                if title in (win.window_text() or ""):
                    app = Application(backend="uia").connect(handle=int(win.handle))
                    return app.window(handle=int(win.handle)).wait("visible", timeout=5)
            except Exception:
                continue
        time.sleep(0.1)
    raise TimeoutError(f"fixture window {title!r} did not appear within {timeout}s")


def _terminate_proc_tree(proc) -> None:
    if proc is None:
        return
    try:
        import psutil

        parent = psutil.Process(proc.pid)
        procs = [*parent.children(recursive=True), parent]
    except Exception:
        procs = []
    for child in procs:
        try:
            child.terminate()
        except Exception:
            pass
    if proc.poll() is None:
        proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=5)


def test_windows_file_dialog_stops_before_any_observation(tmp_path):
    """A real empty Save As fixture, with no model connection or UIA text read."""
    from argus.adapters.base import ProtectedDialogError
    from argus.adapters.windows_safe import SafeWindowsGUIAdapter

    pytest.importorskip("tkinter")
    fixture = tmp_path / "picker.py"
    fixture.write_text(
        "import os\n"
        "from tkinter import Tk, filedialog\n"
        "root = Tk()\n"
        "root.title('Argus isolated picker fixture')\n"
        "root.after(800, lambda: filedialog.asksaveasfilename(parent=root, initialdir=os.path.dirname(__file__)))\n"
        "root.mainloop()\n", encoding="utf-8")
    target = SafeWindowsGUIAdapter()
    try:
        target.launch(subprocess.list2cmdline([sys.executable, str(fixture)]))
        # The first dialog of a fresh machine can take a while to appear, above all on ARM64.
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            try:
                target._check_file_dialog()
            except ProtectedDialogError as exc:
                assert "at a Windows file dialog" in str(exc)
                break
            time.sleep(0.1)
        else:
            pytest.fail("standard Save As dialog not recognized")
        with pytest.raises(ProtectedDialogError, match="at a Windows file dialog"):
            target.observe()
    finally:
        target.close()


def test_semantic_actions_do_not_move_cursor_or_steal_foreground():
    from argus.adapters.windows_safe import SafeWindowsGUIAdapter

    fixture = Path(__file__).parent / "fixtures" / "windows_uia_target.py"
    target = SafeWindowsGUIAdapter()
    unrelated_proc = None

    try:
        target.launch(subprocess.list2cmdline([
            sys.executable, str(fixture), "Argus UIA Safety Target",
        ]))
        obs = target.observe(include_screenshot=False)
        edit_id = next(el.element_id for el in obs.elements if el.control_type == "Edit")
        button_id = next(
            el.element_id
            for el in obs.elements
            if el.control_type == "Button" and el.name == "Apply"
        )

        unrelated_proc = subprocess.Popen(
            [sys.executable, str(fixture), "Argus Unrelated Foreground"]
        )
        unrelated_window = _connect_unrelated_window(
            unrelated_proc, "Argus Unrelated Foreground"
        )
        foreground_before = _require_foreground(unrelated_window)
        cursor_before = _cursor_position()

        target.execute({"action": "type", "element_id": edit_id, "text": "hello"})
        time.sleep(0.2)
        assert _cursor_position() == cursor_before, "UIA Value.SetValue moved the physical cursor"
        assert _foreground_window() == foreground_before, "UIA Value.SetValue changed foreground focus"

        target.execute({"action": "click", "element_id": button_id})
        time.sleep(0.2)
        assert _cursor_position() == cursor_before, "UIA Invoke moved the physical cursor"
        assert _foreground_window() == foreground_before, "UIA Invoke changed foreground focus"

        assert target.observe(include_screenshot=False).find_text("hello")
    finally:
        try:
            target.close()
        except Exception:
            pass
        _terminate_proc_tree(unrelated_proc)


def test_spawned_target_child_focus_is_verified_and_user_foreground_restored(tmp_path):
    """A child spawned by a target action may steal focus, but only verified identity earns trust."""
    from argus.adapters.windows_safe import SafeWindowsGUIAdapter

    fixture = Path(__file__).parent / "fixtures" / "windows_uia_target.py"
    spawn_fixture = Path(__file__).parent / "fixtures" / "windows_uia_spawn_child_target.py"
    marker = tmp_path / "child-foreground.txt"
    target = SafeWindowsGUIAdapter()
    unrelated_proc = None

    try:
        target.launch(subprocess.list2cmdline([
            sys.executable, str(spawn_fixture), "Argus Spawn Child Parent", str(marker),
        ]))
        obs = target.observe(include_screenshot=False)
        spawn_id = next(
            el.element_id
            for el in obs.elements
            if el.control_type == "Button" and el.name == "Spawn Child"
        )

        unrelated_proc = subprocess.Popen(
            [sys.executable, str(fixture), "Argus Child-Focus User Window"]
        )
        unrelated_window = _connect_unrelated_window(
            unrelated_proc, "Argus Child-Focus User Window"
        )
        foreground_before = _require_foreground(unrelated_window)

        target.execute({"action": "click", "element_id": spawn_id})

        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and not marker.exists():
            time.sleep(0.02)
        assert marker.exists(), "spawned target child never became foreground during the action"

        child_pid = int(marker.read_text(encoding="utf-8"))
        assert child_pid != target._attached_pid
        assert target._is_verified_owned_pid(child_pid) is True
        assert _foreground_window() == foreground_before, (
            "verified spawned child stole foreground and Argus did not restore the user's window"
        )
    finally:
        try:
            target.close()
        except Exception:
            pass
        _terminate_proc_tree(unrelated_proc)


def test_descendant_ui_outlives_launcher_and_close_cleans_verified_child():
    """A short-lived launcher must not become the target liveness authority."""
    import psutil

    from argus.adapters.windows_safe import SafeWindowsGUIAdapter

    launcher = Path(__file__).parent / "fixtures" / "windows_uia_launcher.py"
    target = SafeWindowsGUIAdapter()
    attached_pid = None
    attached_created = None

    try:
        target.launch(subprocess.list2cmdline([
            sys.executable, str(launcher), "Argus Descendant Lifecycle Target",
        ]))
        assert target._proc is not None
        launcher_pid = target._proc.pid
        attached_pid = target._attached_pid
        attached_created = target._attached_create_time

        assert attached_pid is not None
        assert attached_created is not None
        assert attached_pid != launcher_pid, "safe mode attached to the launcher instead of its UI child"

        # The bootstrapper exits, but the verified child UI remains the target.
        target._proc.wait(timeout=5)
        assert target._proc.poll() is not None

        obs = target.observe(include_screenshot=False)
        assert obs.process_alive is True
        assert "Argus Descendant Lifecycle Target" in obs.window_title
        assert any(el.control_type == "Edit" for el in obs.elements)

        target.close()

        # close() must clean up the pinned child identity even though the
        # original launcher Popen has already exited.
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            try:
                proc = psutil.Process(attached_pid)
                same_identity = abs(proc.create_time() - attached_created) <= 0.01
                if not same_identity or not proc.is_running():
                    break
            except psutil.NoSuchProcess:
                break
            time.sleep(0.1)
        else:
            pytest.fail("verified descendant UI process was left running after target.close()")
    finally:
        try:
            target.close()
        except Exception:
            pass
        if attached_pid is not None and attached_created is not None:
            try:
                proc = psutil.Process(attached_pid)
                if abs(proc.create_time() - attached_created) <= 0.01 and proc.is_running():
                    proc.kill()
            except (psutil.NoSuchProcess, psutil.AccessDenied):
                pass
