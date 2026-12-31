"""Windows desktop-GUI adapter.

Observation:
  * **UIA accessibility tree** via pywinauto's ``uia`` backend — every
    visible control gets a stable ``element_id`` the LLM can act on.
  * **Screenshots** of the target window (PIL), sent to multimodal models.
  * **Dialog detection** — extra top-level windows of the same process
    (message boxes, error dialogs) are surfaced to the engine and the
    roam bug detector.

Action synthesis goes through pywinauto (mouse/keyboard + element methods).
This is the legacy/physical Windows mode; key actions still arrive through the
global Argus validator/policy and are translated from canonical Argus syntax.

This module imports pywinauto lazily so the rest of Argus works on any OS;
install the extra on Windows:  ``pip install argus-app-testing[windows]``.
"""

from __future__ import annotations

import shlex
from pathlib import Path
import subprocess
import sys
import time
from typing import List, Optional

from argus.adapters.base import Adapter, AdapterError, Observation, UIElement

_MAX_ELEMENTS = 250
_MAX_DEPTH = 12
_SYSTEM_OVERLAY_CLASSES = frozenset(
    {"UAC_InputIndicatorOverlayWnd", "UAC Input Indicator"}
)


def _extract_hwnd(window) -> Optional[int]:
    try:
        raw = getattr(window, "handle", None)
    except Exception:
        return None
    if raw is None or isinstance(raw, bool):
        return None
    try:
        hwnd = int(raw)
    except (TypeError, ValueError):
        return None
    return hwnd if hwnd > 0 else None


def _win32_window_info(hwnd: Optional[int]) -> tuple[bool, str, str]:
    """Read (win32_verified, class_name, title) via USER32 without UIA COM."""
    if sys.platform != "win32" or not hwnd:
        return False, "", ""
    try:
        import ctypes
        from ctypes import wintypes

        user32 = ctypes.windll.user32
        if getattr(user32.IsWindow, "argtypes", None) is None:
            user32.IsWindow.argtypes = [wintypes.HWND]
            user32.IsWindow.restype = wintypes.BOOL
        if getattr(user32.GetClassNameW, "argtypes", None) is None:
            user32.GetClassNameW.argtypes = [
                wintypes.HWND,
                wintypes.LPWSTR,
                ctypes.c_int,
            ]
            user32.GetClassNameW.restype = ctypes.c_int
        if getattr(user32.GetWindowTextW, "argtypes", None) is None:
            user32.GetWindowTextW.argtypes = [
                wintypes.HWND,
                wintypes.LPWSTR,
                ctypes.c_int,
            ]
            user32.GetWindowTextW.restype = ctypes.c_int

        if not user32.IsWindow(hwnd):
            return False, "", ""
        cls_buf = ctypes.create_unicode_buffer(256)
        cls_len = user32.GetClassNameW(hwnd, cls_buf, len(cls_buf))
        class_name = cls_buf.value[:cls_len] if cls_len > 0 else ""

        title_buf = ctypes.create_unicode_buffer(512)
        title_len = user32.GetWindowTextW(hwnd, title_buf, len(title_buf))
        title = title_buf.value[:title_len] if title_len > 0 else ""
        return bool(class_name), class_name, title
    except Exception:
        return False, "", ""


def _inspect_window(window) -> tuple[str, str, str, bool, bool, bool]:
    """Return (class_name, control_type, title, is_overlay, uia_error, win32_verified)."""
    win32_verified, win32_class, win32_title = _win32_window_info(_extract_hwnd(window))

    uia_error = False
    try:
        info = getattr(window, "element_info", None)
    except Exception:
        info = None
        uia_error = True
    try:
        uia_class = str(getattr(info, "class_name", "") or "")
    except Exception:
        uia_class = ""
        uia_error = True
    try:
        control_type = str(getattr(info, "control_type", "") or "")
    except Exception:
        control_type = ""
        uia_error = True
    try:
        uia_title = str(window.window_text() or "")
    except Exception:
        try:
            uia_title = str(getattr(info, "name", "") or "")
        except Exception:
            uia_title = ""

    class_name = uia_class or win32_class
    title = uia_title or win32_title
    is_overlay = _is_overlay_info(uia_class, control_type, uia_title) or (
        win32_verified
        and (
            _is_overlay_info(win32_class, control_type or "Pane", win32_title)
            if win32_class.startswith("UAC")
            else _is_overlay_info(win32_class, control_type, win32_title)
        )
    )
    return class_name, control_type, title, is_overlay, uia_error, win32_verified


def _window_info(window) -> tuple[str, str, str]:
    """Return (class_name, control_type, title) safely for a UIA wrapper/spec."""
    class_name, control_type, title, _ov, _err, _w32 = _inspect_window(window)
    return class_name, control_type, title


def _is_overlay_info(class_name: str, control_type: str, title: str) -> bool:
    if class_name in _SYSTEM_OVERLAY_CLASSES:
        return True
    if control_type == "Pane" and not title.strip() and class_name.startswith("UAC"):
        return True
    return False


def _is_system_overlay_window(window) -> bool:
    """Return whether *window* is a Windows-injected UAC overlay Pane."""
    return _inspect_window(window)[3]


def _classify_window(window) -> tuple[bool, tuple[int, int, int]]:
    """Return (blocked, priority) from a single inspection pass.

    Blocks confirmed overlays and unverified wrappers whose UIA properties
    raised errors without a real Win32 HWND proving a non-overlay class.
    """
    _cls, control_type, title, is_overlay, uia_error, win32_verified = _inspect_window(
        window
    )
    blocked = is_overlay or (uia_error and not win32_verified)
    not_overlay = 0 if blocked else 1
    is_window = 1 if control_type == "Window" else (0 if control_type == "Pane" else 1)
    has_title = 1 if title.strip() else 0
    return blocked, (not_overlay, is_window, has_title)


def _is_blocked_window(window) -> bool:
    return _classify_window(window)[0]


def _window_priority(window) -> tuple[int, int, int]:
    """Higher tuple is preferred when choosing a target top-level window."""
    class_name, control_type, title, is_overlay, _err, _w32 = _inspect_window(window)
    not_overlay = (
        0 if (is_overlay or _is_overlay_info(class_name, control_type, title)) else 1
    )
    is_window = 1 if control_type == "Window" else (0 if control_type == "Pane" else 1)
    has_title = 1 if title.strip() else 0
    return (not_overlay, is_window, has_title)


def _require_pywinauto():
    try:
        from pywinauto import Application, Desktop  # noqa: F401

        return Application, Desktop
    except ImportError as exc:
        raise AdapterError(
            "pywinauto is required for desktop-gui testing on Windows — "
            "install with: pip install argus-app-testing[windows]"
        ) from exc


def _windows_launch_args(target: str, *, literal: bool = False) -> List[str]:
    """Return Windows subprocess argv without reparsing a staged literal path."""
    if literal:
        return [str(target)]
    # File pickers and pasted Explorer paths may contain spaces without quotes.
    # Test the entire path before treating any whitespace as an argv separator.
    if str(target).strip() and Path(str(target)).is_file():
        return [str(target)]
    if not str(target).strip():
        raise AdapterError("Windows launch target cannot be empty")
    if sys.platform == "win32":
        # shlex in non-POSIX mode retains surrounding quotes. Passing those
        # tokens to Popen quotes them a second time, so a spaced executable
        # becomes an invalid pathname. Use the Windows command-line parser.
        import ctypes

        argc = ctypes.c_int()
        parser = ctypes.windll.shell32.CommandLineToArgvW
        parser.argtypes = [ctypes.c_wchar_p, ctypes.POINTER(ctypes.c_int)]
        parser.restype = ctypes.POINTER(ctypes.c_wchar_p)
        argv = parser(str(target), ctypes.byref(argc))
        if not argv:
            raise AdapterError("Windows launch target cannot be parsed")
        try:
            args = [argv[index] for index in range(argc.value)]
        finally:
            ctypes.windll.kernel32.LocalFree(ctypes.cast(argv, ctypes.c_void_p))
    else:
        args = shlex.split(str(target), posix=False)
    if not args:
        raise AdapterError("Windows launch target cannot be empty")
    return args


class WindowsGUIAdapter(Adapter):
    type_name = "desktop-gui"

    def __init__(self) -> None:
        self._app = None  # pywinauto Application
        self._proc: Optional[subprocess.Popen] = None
        self._elements: List = []  # wrapper objects, index == element_id
        self._attached_handle: Optional[int] = None

    def capabilities(self) -> dict:
        return {
            "actions": {
                "click": {"element_id": "optional", "coordinates": True},
                "double_click": {"element_id": "optional", "coordinates": True},
                "right_click": {"element_id": "optional", "coordinates": True},
                "type": {"element_id": "optional"},
                "key": {},
                "scroll": {},
                "menu": {},
                "wait": {},
                "done": {},
            },
            "notes": [
                "Physical Windows mode may move the host mouse, inject keyboard input, and change foreground focus.",
                "Key actions use Argus canonical syntax such as ctrl+s; backend-specific key syntax is forbidden.",
            ],
        }

    # ---- lifecycle -----------------------------------------------------

    # Windows system-process singletons that must be attached, not launched.
    _SINGLETONS = {"explorer.exe", "explorer"}

    def launch(self, target: str) -> None:
        self._launch_target(target, literal=False)

    def launch_literal(self, target: str) -> None:
        """Launch one exact staged executable path as a single argv element."""
        self._launch_target(target, literal=True)

    def _launch_target(self, target: str, *, literal: bool = False) -> None:
        Application, Desktop = _require_pywinauto()
        args = _windows_launch_args(target, literal=literal)
        exe_name = args[0].lower().split("\\")[-1]

        # Phase 0: system singleton — attach to existing process, don't spawn.
        if exe_name in self._SINGLETONS:
            try:
                self._app = Application(backend="uia").connect(path=exe_name)
                self._top_window()
                return
            except Exception as exc:
                raise AdapterError(
                    f"'{exe_name}' is a system singleton — could not attach: {exc}. "
                    "Ensure Explorer is running."
                ) from exc

        try:
            self._proc = subprocess.Popen(args)
        except OSError as exc:
            raise AdapterError(f"could not launch '{target}': {exc}") from exc

        # Phase 1: try direct PID-based connect (works for classic Win32 apps).
        deadline = time.monotonic() + 10
        last_err: Optional[Exception] = None
        while time.monotonic() < deadline:
            try:
                self._app = Application(backend="uia").connect(
                    process=self._proc.pid, timeout=1
                )
                self._top_window()
                return
            except Exception as exc:
                last_err = exc
                time.sleep(0.5)

        # Phase 2: WinUI3/UWP — child process has different PID; scan process tree.
        try:
            import psutil  # optional; only needed for WinUI3 targets
            child_pids: List[int] = []
            try:
                parent = psutil.Process(self._proc.pid)
                child_pids = [c.pid for c in parent.children(recursive=True)]
            except psutil.NoSuchProcess:
                pass
            for cpid in child_pids:
                for _ in range(10):
                    try:
                        self._app = Application(backend="uia").connect(
                            process=cpid, timeout=1
                        )
                        self._top_window()
                        return
                    except Exception:
                        time.sleep(0.5)
        except ImportError:
            pass

        # Phase 3: last resort — find a window whose title/class matches the exe.
        # This exists only in explicit legacy/physical mode. SafeWindowsGUIAdapter
        # overrides _launch_target and never reaches this title-only fallback.
        deadline2 = time.monotonic() + 5
        while time.monotonic() < deadline2:
            try:
                desktop = Desktop(backend="uia")
                stem = exe_name.replace(".exe", "")
                prioritized_windows = []
                for win in desktop.windows():
                    blocked, prio = _classify_window(win)
                    if blocked or prio[0] == 0:
                        continue
                    prioritized_windows.append((prio, win))
                prioritized_windows.sort(key=lambda item: item[0], reverse=True)
                for _prio, win in prioritized_windows:
                    try:
                        pid = win.process_id()
                        if pid in ([self._proc.pid] if self._proc else []):
                            self._app = Application(backend="uia").connect(process=pid)
                            self._top_window()
                            return
                        title = win.window_text() or ""
                        if stem.lower() in title.lower():
                            self._app = Application(backend="uia").connect(handle=win.handle)
                            self._top_window()
                            return
                    except Exception:
                        continue
            except Exception:
                pass
            time.sleep(0.5)

        raise AdapterError(
            f"launched '{target}' (pid {self._proc.pid if self._proc else '?'}) but no window "
            f"appeared within 15s. Last error: {last_err}"
        )

    def close(self) -> None:
        if self._proc and self._proc.poll() is None:
            try:
                if self._app is not None:
                    self._top_window().close()
                    time.sleep(1.0)
            except Exception:
                pass
            if self._proc.poll() is None:
                self._proc.kill()
        self._app = None
        self._proc = None
        self._elements = []
        self._attached_handle = None

    # ---- observation ------------------------------------------------------

    def _top_window(self):
        if self._app is None:
            raise AdapterError("no application attached — call launch() first")

        attached_handle = getattr(self, "_attached_handle", None)
        if attached_handle is not None and hasattr(self._app, "window"):
            win = self._app.window(handle=int(attached_handle))
            wrapped = win.wait("exists", timeout=5)
            selected = wrapped if wrapped is not None else win
            if _is_blocked_window(selected):
                raise AdapterError("refusing Windows system overlay window")
            return selected

        if hasattr(self._app, "windows"):
            raw_windows = list(self._app.windows())
            if raw_windows:
                ranked = []
                for w in raw_windows:
                    blocked, prio = _classify_window(w)
                    if blocked or prio[0] == 0:
                        continue
                    ranked.append((prio, w))
                ranked.sort(key=lambda item: item[0], reverse=True)
                for _prio, best in ranked:
                    best_handle = getattr(best, "handle", None)
                    if best_handle is not None and hasattr(self._app, "window"):
                        win = self._app.window(handle=int(best_handle))
                        wrapped = win.wait("exists", timeout=5)
                        selected = wrapped if wrapped is not None else win
                    elif hasattr(best, "wait"):
                        wrapped = best.wait("exists", timeout=5)
                        selected = wrapped if wrapped is not None else best
                    else:
                        selected = best
                    if _is_blocked_window(selected) or _is_blocked_window(best):
                        continue
                    return selected
                raise AdapterError(
                    "target process only exposes Windows system overlay windows"
                )

        win = self._app.top_window()
        wrapped = win.wait("exists", timeout=5)
        selected = wrapped if wrapped is not None else win
        if _is_blocked_window(selected):
            raise AdapterError("target process only exposes Windows system overlay windows")
        return selected

    def observe(self, include_screenshot: bool = True) -> Observation:
        if self._proc is not None and self._proc.poll() is not None:
            return Observation(
                window_title="(process exited)",
                process_alive=False,
                error=f"target process exited with code {self._proc.returncode}",
            )
        try:
            win = self._top_window()
            title = win.window_text()
        except Exception as exc:
            return Observation(
                window_title="(no window)",
                process_alive=self._proc is not None and self._proc.poll() is None,
                error=f"could not access target window: {exc}",
            )

        elements: List[UIElement] = []
        self._elements = []
        try:
            self._walk(win, elements, depth=0)
        except Exception as exc:
            return Observation(window_title=title, error=f"UIA tree walk failed: {exc}")

        screenshot: Optional[bytes] = None
        if include_screenshot:
            try:
                import io

                img = win.capture_as_image()
                buf = io.BytesIO()
                img.save(buf, format="PNG")
                screenshot = buf.getvalue()
            except Exception:
                screenshot = None

        return Observation(
            window_title=title,
            elements=elements,
            screenshot_png=screenshot,
            process_alive=True,
            dialogs=self._extra_windows(title),
        )

    def _walk(self, wrapper, out: List[UIElement], depth: int) -> None:
        if len(out) >= _MAX_ELEMENTS or depth > _MAX_DEPTH:
            return
        try:
            info = wrapper.element_info
            rect = info.rectangle
            element = UIElement(
                element_id=len(self._elements),
                control_type=info.control_type or "Unknown",
                name=(info.name or "")[:120],
                rect=(rect.left, rect.top, rect.right, rect.bottom),
                enabled=bool(getattr(info, "enabled", True)),
                depth=depth,
            )
            out.append(element)
            self._elements.append(wrapper)
        except Exception:
            return
        try:
            children = wrapper.children()
        except Exception:
            return
        for child in children:
            self._walk(child, out, depth + 1)

    def _extra_windows(self, main_title: str) -> List[str]:
        """Titles of other top-level windows of this process (dialogs)."""
        try:
            titles = []
            for w in self._app.windows():
                if _is_blocked_window(w):
                    continue
                text = w.window_text()
                if text and text != main_title:
                    titles.append(text)
            return titles
        except Exception:
            return []

    # ---- actions ----------------------------------------------------------

    def _element(self, element_id) -> object:
        try:
            return self._elements[int(element_id)]
        except (IndexError, ValueError, TypeError) as exc:
            raise AdapterError(
                f"unknown element_id {element_id!r} — re-observe and use a listed id"
            ) from exc

    def act(self, action: dict) -> str:
        kind = (action.get("action") or "").lower()
        try:
            return self._dispatch(kind, action)
        except AdapterError:
            raise
        except Exception as exc:
            raise AdapterError(f"action '{kind}' failed: {exc}") from exc

    def _dispatch(self, kind: str, action: dict) -> str:
        from pywinauto import mouse
        from pywinauto.keyboard import send_keys

        if kind in {"click", "double_click", "right_click"}:
            if "element_id" in action:
                el = self._element(action["element_id"])
                if kind == "click":
                    el.click_input()
                elif kind == "double_click":
                    el.double_click_input()
                else:
                    el.right_click_input()
                return f"{kind} on element {action['element_id']}"
            x, y = int(action["x"]), int(action["y"])
            button = "right" if kind == "right_click" else "left"
            if kind == "double_click":
                mouse.double_click(coords=(x, y))
            else:
                mouse.click(button=button, coords=(x, y))
            return f"{kind} at ({x},{y})"

        if kind == "type":
            text = str(action.get("text", ""))
            if "element_id" in action:
                el = self._element(action["element_id"])
                el.click_input()
            send_keys(
                text.replace("{", "{{}").replace("}", "{}}")
                .replace("+", "{+}").replace("^", "{^}")
                .replace("%", "{%}").replace("~", "{~}")
                .replace("(", "{(}").replace(")", "{)}"),
                with_spaces=True,
            )
            return f"typed {text!r}"

        if kind == "key":
            keys = str(action.get("keys", ""))
            send_keys(_to_send_keys(keys))
            return f"pressed {keys}"

        if kind == "scroll":
            direction = action.get("direction", "down")
            amount = int(action.get("amount", 3))
            win = self._top_window()
            rect = win.rectangle()
            cx, cy = (rect.left + rect.right) // 2, (rect.top + rect.bottom) // 2
            wheel = -amount if direction == "down" else amount
            mouse.scroll(coords=(cx, cy), wheel_dist=wheel)
            return f"scrolled {direction} x{amount}"

        if kind == "wait":
            seconds = min(float(action.get("seconds", 1.0)), 30.0)
            time.sleep(seconds)
            return f"waited {seconds}s"

        if kind == "menu":
            path = str(action.get("path", ""))
            win = self._top_window()
            win.menu_select(path)
            return f"selected menu {path}"

        if kind == "done":
            return "done"

        raise AdapterError(
            f"unknown action '{kind}' — valid: click, double_click, right_click, "
            "type, key, scroll, wait, menu, done"
        )


def _to_send_keys(combo: str) -> str:
    """Translate a validated canonical Argus key chord to pywinauto syntax."""
    mods = {"ctrl": "^", "alt": "%", "shift": "+"}
    named = {
        "enter": "{ENTER}",
        "tab": "{TAB}",
        "esc": "{ESC}",
        "space": " ",
        "backspace": "{BACKSPACE}",
        "delete": "{DELETE}",
        "up": "{UP}",
        "down": "{DOWN}",
        "left": "{LEFT}",
        "right": "{RIGHT}",
        "home": "{HOME}",
        "end": "{END}",
        "pageup": "{PGUP}",
        "pagedown": "{PGDN}",
        "insert": "{INSERT}",
        "minus": "{-}",
        "equals": "{=}",
        "comma": "{,}",
        "period": "{.}",
        "slash": "{/}",
        "semicolon": "{;}",
        "quote": "{'}",
        "backquote": "{`}",
        "bracketleft": "{[}",
        "bracketright": "{]}",
        "backslash": "{\\}",
        **{f"f{i}": f"{{F{i}}}" for i in range(1, 13)},
    }
    parts = combo.split("+")
    prefix = "".join(mods[part] for part in parts[:-1])
    key = parts[-1]
    return prefix + named.get(key, key)
