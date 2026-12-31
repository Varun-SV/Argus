import sys

import pytest

from argus.actions import ActionValidationError, validate_action
from argus.adapters.base import AdapterError, Observation, PolicyAdapter
from argus.adapters.windows_safe import SafeWindowsGUIAdapter
from argus.engine.agent import build_action_schema, observation_prompt
from tests.conftest import FakeAdapter


def test_action_schema_normalizes_coordinates():
    action = validate_action({"action": "CLICK", "x": "10", "y": 20})
    assert action["action"] == "click"
    assert action["x"] == 10
    assert action["y"] == 20


def test_action_schema_rejects_unknown_action():
    with pytest.raises(ActionValidationError):
        validate_action({"action": "open_host_terminal"})


def test_policy_adapter_blocks_system_shortcut():
    adapter = PolicyAdapter(FakeAdapter())
    with pytest.raises(AdapterError, match="blocked"):
        adapter.act({"action": "key", "keys": "win+r"})


def test_policy_adapter_allows_target_shortcut():
    inner = FakeAdapter()
    adapter = PolicyAdapter(inner)
    note = adapter.act({"action": "key", "keys": "ctrl+s"})
    assert note == "pressed ctrl+s"
    assert inner.app.action_log == ["key"]


def test_policy_adapter_blocks_malformed_click_before_adapter():
    inner = FakeAdapter()
    adapter = PolicyAdapter(inner)
    with pytest.raises(AdapterError, match="requires element_id or x/y"):
        adapter.act({"action": "click"})
    assert inner.app.action_log == []


def test_policy_adapter_attaches_capabilities_to_observation():
    adapter = PolicyAdapter(FakeAdapter())
    obs = adapter.observe(include_screenshot=False)
    assert obs.action_capabilities == adapter.capabilities()


def test_safe_windows_rejects_coordinate_input():
    adapter = SafeWindowsGUIAdapter()
    with pytest.raises(AdapterError, match="coordinate input is disabled"):
        adapter.validate_action({"action": "click", "x": 20, "y": 30})


def test_safe_windows_rejects_global_keyboard_input():
    adapter = SafeWindowsGUIAdapter()
    with pytest.raises(AdapterError, match="disabled in safe Windows mode"):
        adapter.validate_action({"action": "key", "keys": "ctrl+s"})


def test_safe_windows_rejects_menu_until_semantic_menu_support_exists():
    adapter = SafeWindowsGUIAdapter()
    with pytest.raises(AdapterError, match="disabled in safe Windows mode"):
        adapter.validate_action({"action": "menu", "path": "File->Save"})


def test_safe_windows_capability_schema_only_advertises_semantic_actions():
    schema = build_action_schema(SafeWindowsGUIAdapter().capabilities())
    assert '{"action":"click","element_id":<id>' in schema
    assert '{"action":"type","text":"...","element_id":<id>' in schema
    assert '"x":<px>' not in schema
    assert '"action":"key"' not in schema
    assert '"action":"scroll"' not in schema
    assert '"action":"menu"' not in schema
    assert '"action":"double_click"' not in schema
    assert '"action":"right_click"' not in schema


def test_roam_prompt_uses_observation_capabilities_and_keeps_report_bug():
    obs = Observation(
        window_title="Safe target",
        action_capabilities=SafeWindowsGUIAdapter().capabilities(),
    )
    prompt = observation_prompt(
        obs,
        "Free-roam exploration. Explore the application, try edge cases, and report anything broken.",
        [],
    )
    assert '"action":"report_bug"' in prompt
    assert '"action":"key"' not in prompt
    assert '"action":"done"' not in prompt


def test_safe_windows_rejects_window_without_target_ownership():
    class WrongWindow:
        def wait(self, *_args, **_kwargs):
            return None

        def process_id(self):
            return 999

    class WrongApp:
        def top_window(self):
            return WrongWindow()

    adapter = SafeWindowsGUIAdapter()
    adapter._app = WrongApp()
    with pytest.raises(AdapterError, match="refusing window owned by pid 999"):
        adapter._verify_owned_top_window({123})


def _fake_psutil(processes):
    class NoSuchProcess(Exception):
        pass

    class AccessDenied(Exception):
        pass

    class Module:
        pass

    Module.NoSuchProcess = NoSuchProcess
    Module.AccessDenied = AccessDenied

    @staticmethod
    def process(pid):
        try:
            return processes[int(pid)]
        except KeyError as exc:
            raise NoSuchProcess(pid) from exc

    Module.Process = process
    return Module


class _FakeProcess:
    def __init__(self, pid, created, children=None):
        self.pid = pid
        self._created = created
        self._children = list(children or [])
        self.children_calls = 0

    def create_time(self):
        return self._created

    def is_running(self):
        return True

    def children(self, recursive=False):
        self.children_calls += 1
        assert recursive is True
        return list(self._children)


def test_safe_windows_foreground_ownership_rejects_recycled_pid_identity():
    recycled = _FakeProcess(42, 200.0)
    fake_psutil = _fake_psutil({42: recycled})
    adapter = SafeWindowsGUIAdapter()
    adapter._owns_lifecycle = True
    adapter._owned_identities = {42: 100.0}
    adapter._owned_pids = {42}

    assert adapter._is_verified_owned_pid(
        42, refresh_if_unknown=True, psutil_module=fake_psutil
    ) is False
    assert adapter._owned_identities[42] == 100.0


def test_safe_windows_foreground_ownership_can_prove_new_launched_child_once():
    child = _FakeProcess(11, 11.0)
    root = _FakeProcess(10, 10.0, children=[child])
    fake_psutil = _fake_psutil({10: root, 11: child})
    adapter = SafeWindowsGUIAdapter()
    adapter._owns_lifecycle = True
    adapter._owned_identities = {10: 10.0}
    adapter._owned_pids = {10}

    assert adapter._is_verified_owned_pid(
        11, refresh_if_unknown=True, psutil_module=fake_psutil
    ) is True
    assert adapter._owned_identities[11] == 11.0
    assert root.children_calls == 1


def test_safe_windows_singleton_foreground_trust_does_not_adopt_descendants():
    unrelated_child = _FakeProcess(21, 21.0)
    explorer = _FakeProcess(20, 20.0, children=[unrelated_child])
    fake_psutil = _fake_psutil({20: explorer, 21: unrelated_child})
    adapter = SafeWindowsGUIAdapter()
    adapter._owns_lifecycle = False
    adapter._owned_identities = {20: 20.0}
    adapter._owned_pids = {20}

    assert adapter._is_verified_owned_pid(
        21, refresh_if_unknown=True, psutil_module=fake_psutil
    ) is False
    assert 21 not in adapter._owned_identities
    assert 21 not in adapter._owned_pids
    assert explorer.children_calls == 0


def test_safe_windows_limits_uia_lookup_to_target_handles(monkeypatch):
    from types import SimpleNamespace

    adapter = SafeWindowsGUIAdapter()
    adapter._owned_pids = {41}
    monkeypatch.setitem(sys.modules, "win32process", SimpleNamespace(
        GetWindowThreadProcessId=lambda hwnd: (1, {1: 41, 2: 70, 3: 41}[hwnd])))
    monkeypatch.setitem(sys.modules, "win32gui", SimpleNamespace(
        IsWindowVisible=lambda hwnd: hwnd != 3,
        EnumWindows=lambda cb, data: [cb(i, data) for i in (1, 2, 3)]))
    desktop = SimpleNamespace(window=object(), windows=lambda *, handle: [handle])
    assert adapter._launch_windows(desktop) == [1]


def test_safe_windows_blocks_shell_dialog_before_reading_contents(monkeypatch):
    from types import SimpleNamespace
    from argus.adapters.base import ProtectedDialogError

    adapter = SafeWindowsGUIAdapter()
    adapter._attached_pid = 41
    monkeypatch.setattr(adapter, "_refresh_owned_processes", lambda *_: None)
    monkeypatch.setattr(adapter, "_attached_process", lambda *_: object())
    monkeypatch.setattr(adapter, "_top_window", lambda: pytest.fail("read the UI of a file picker"))
    monkeypatch.setattr("argus.adapters.windows_safe._require_psutil", lambda: object())
    classes = {1: "Notepad", 2: "#32770", 3: "DirectUIHWND", 4: "#32770"}
    owners = {1: 41, 2: 41, 4: 53}
    monkeypatch.setitem(sys.modules, "win32process", SimpleNamespace(
        GetWindowThreadProcessId=lambda hwnd: (1, owners[hwnd])))
    monkeypatch.setitem(sys.modules, "win32gui", SimpleNamespace(
        IsWindowVisible=lambda hwnd: True,
        GetClassName=classes.__getitem__,
        EnumWindows=lambda cb, data: [cb(i, data) for i in owners],
        EnumChildWindows=lambda hwnd, cb, data: cb(3, data)))
    for screenshot in (True, False):
        with pytest.raises(ProtectedDialogError, match="file dialog"):
            adapter.observe(include_screenshot=screenshot)
    with pytest.raises(ProtectedDialogError):
        adapter.prepare_action({"action": "click", "element_id": 0})
    # A picker in another application or a normal prompt must not interfere.
    owners[2] = 53
    adapter._check_file_dialog()
    owners[2] = 41
    classes[3] = "Button"
    adapter._check_file_dialog()


@pytest.mark.parametrize("action", [{"action": "click", "element_id": 0},
                                    {"action": "type", "element_id": 0, "text": "sample"}])
def test_windows_unsupported_control_is_rejected_before_dispatch(action):
    adapter = SafeWindowsGUIAdapter()
    adapter._elements = [object()]
    with pytest.raises(AdapterError, match="pattern"):
        adapter.prepare_action(action)


def test_safe_windows_semantic_click_uses_direct_invoke_pattern():
    class InvokePattern:
        def __init__(self):
            self.invoked = False

        def Invoke(self):
            self.invoked = True

    class Button:
        def __init__(self):
            self.iface_invoke = InvokePattern()

        def invoke(self):
            raise AssertionError("wrapper invoke() must not be used in safe mode")

    button = Button()
    adapter = SafeWindowsGUIAdapter()
    adapter._elements = [button]

    note = adapter.execute({"action": "click", "element_id": 0})

    assert button.iface_invoke.invoked is True
    assert "via Invoke" in note


def test_safe_windows_semantic_text_uses_direct_value_pattern():
    class ValuePattern:
        def __init__(self):
            self.value = None

        def SetValue(self, value):
            self.value = value

    class Edit:
        def __init__(self):
            self.iface_value = ValuePattern()

        def set_edit_text(self, _value):
            raise AssertionError("wrapper set_edit_text() must not be used in safe mode")

    edit = Edit()
    adapter = SafeWindowsGUIAdapter()
    adapter._elements = [edit]

    note = adapter.execute({"action": "type", "element_id": 0, "text": "hello"})

    assert edit.iface_value.value == "hello"
    assert "Value.SetValue" in note


def test_safe_windows_top_window_skips_system_overlay_panes_and_prefers_window():
    class FakeElementInfo:
        def __init__(self, class_name, control_type, name=""):
            self.class_name = class_name
            self.control_type = control_type
            self.name = name

    class FakeWindow:
        def __init__(self, handle, class_name, control_type, title):
            self.handle = handle
            self._title = title
            self.element_info = FakeElementInfo(class_name, control_type, title)

        def window_text(self):
            return self._title

        def process_id(self):
            return 4242

    class FakeSpec:
        def __init__(self, win):
            self._win = win

        def wait(self, *_args, **_kwargs):
            return self._win

    overlay1 = FakeWindow(101, "UAC_InputIndicatorOverlayWnd", "Pane", "")
    overlay2 = FakeWindow(102, "UAC Input Indicator", "Pane", "")
    untitled_pane = FakeWindow(103, "CustomPane", "Pane", "")
    real_window = FakeWindow(104, "TargetMainWnd", "Window", "Main App")

    class FakeApp:
        def __init__(self):
            self.window_calls = []

        def windows(self):
            return [overlay1, overlay2, untitled_pane, real_window]

        def window(self, handle):
            self.window_calls.append(handle)
            return FakeSpec({101: overlay1, 102: overlay2, 103: untitled_pane, 104: real_window}[handle])

        def top_window(self):
            raise AssertionError("top_window() should not be used when windows() finds real_window")

    adapter = SafeWindowsGUIAdapter()
    adapter._app = FakeApp()

    selected = adapter._top_window()
    assert selected is real_window
    assert adapter._app.window_calls == [104]
    assert adapter._extra_windows("Main App") == []


def test_safe_windows_top_window_respects_pinned_attached_handle():
    class FakeElementInfo:
        def __init__(self, class_name, control_type, name=""):
            self.class_name = class_name
            self.control_type = control_type
            self.name = name

    class FakeWindow:
        def __init__(self, handle, title):
            self.handle = handle
            self._title = title
            self.element_info = FakeElementInfo("MainWnd", "Window", title)

        def window_text(self):
            return self._title

    class FakeSpec:
        def __init__(self, win):
            self._win = win

        def wait(self, *_args, **_kwargs):
            return self._win

    pinned = FakeWindow(300, "Pinned Target")
    other = FakeWindow(301, "Other Window")

    class FakeApp:
        def windows(self):
            return [other, pinned]

        def window(self, handle):
            assert handle == 300
            return FakeSpec(pinned)

    adapter = SafeWindowsGUIAdapter()
    adapter._app = FakeApp()
    adapter._attached_handle = 300

    assert adapter._top_window() is pinned


def test_windows_adapter_top_window_rejects_overlay_only_and_supports_legacy_mock():
    from argus.adapters.windows_gui import WindowsGUIAdapter

    class LegacyWin:
        def __init__(self):
            self.waited = False

        def wait(self, *_args, **_kwargs):
            self.waited = True
            return None

    class LegacyApp:
        def __init__(self):
            self.win = LegacyWin()

        def top_window(self):
            return self.win

    legacy = WindowsGUIAdapter()
    legacy._app = LegacyApp()
    selected = legacy._top_window()
    assert selected is legacy._app.win
    assert selected.waited is True

    class OverlayInfo:
        class_name = "UAC_InputIndicatorOverlayWnd"
        control_type = "Pane"
        name = ""

    class OverlayWin:
        element_info = OverlayInfo()

        def window_text(self):
            return ""

    class OverlayOnlyApp:
        def windows(self):
            return [OverlayWin()]

    adapter = SafeWindowsGUIAdapter()
    adapter._app = OverlayOnlyApp()
    with pytest.raises(AdapterError, match="system overlay windows"):
        adapter._top_window()


def test_window_info_and_overlay_filter_handle_transient_uia_errors():
    from argus.adapters.windows_gui import _is_system_overlay_window, _window_info, _window_priority

    class BrokenElementInfoWindow:
        @property
        def element_info(self):
            raise OSError("COMError: element_info unavailable")

        def window_text(self):
            raise OSError("COMError: window closed")

    class BrokenInfoProps:
        @property
        def class_name(self):
            raise OSError("COMError: CurrentClassName failed")

        @property
        def control_type(self):
            raise OSError("COMError: CurrentControlType failed")

        @property
        def name(self):
            raise OSError("COMError: CurrentName failed")

    class BrokenPropsWindow:
        element_info = BrokenInfoProps()

        def window_text(self):
            raise OSError("COMError: window closed")

    for win in (BrokenElementInfoWindow(), BrokenPropsWindow()):
        assert _window_info(win) == ("", "", "")
        assert _is_system_overlay_window(win) is False
        assert _window_priority(win) == (1, 1, 0)


def test_windows_adapter_top_window_rejects_transient_error_overlay():
    from argus.adapters.windows_gui import WindowsGUIAdapter

    class TransientOverlayInfo:
        def __init__(self, fail_calls: int):
            self._fail_calls = fail_calls
            self.calls = 0
            self.control_type = "Pane"
            self.name = ""

        @property
        def class_name(self):
            self.calls += 1
            if self.calls <= self._fail_calls:
                raise OSError("transient class_name COMError")
            return "UAC_InputIndicatorOverlayWnd"

    class TransientOverlayWin:
        def __init__(self, handle: int, fail_calls: int):
            self.handle = handle
            self.element_info = TransientOverlayInfo(fail_calls)

        def window_text(self):
            return ""

        def process_id(self):
            return 4242

    class RealInfo:
        class_name = "TargetMainWnd"
        control_type = "Window"
        name = "Main App"

    class RealWin:
        def __init__(self, handle: int):
            self.handle = handle
            self.element_info = RealInfo()

        def window_text(self):
            return "Main App"

        def process_id(self):
            return 4242

    class FakeSpec:
        def __init__(self, win):
            self._win = win

        def wait(self, *_args, **_kwargs):
            return self._win

    class AppWithWindows:
        def __init__(self, windows):
            self._windows = windows
            self._by_handle = {w.handle: w for w in windows}
            self.window_calls = []

        def windows(self):
            return list(self._windows)

        def window(self, handle):
            self.window_calls.append(handle)
            return FakeSpec(self._by_handle[handle])

    for fail_calls in (1, 2):
        overlay_only = WindowsGUIAdapter()
        overlay_only._app = AppWithWindows([TransientOverlayWin(77777, fail_calls)])
        with pytest.raises(AdapterError, match="system overlay windows"):
            overlay_only._top_window()

        mixed_app = AppWithWindows(
            [TransientOverlayWin(77777, fail_calls), RealWin(104)]
        )
        mixed = WindowsGUIAdapter()
        mixed._app = mixed_app
        assert mixed._top_window().handle == 104
        if fail_calls == 1:
            assert mixed_app.window_calls == [104]


def test_safe_windows_attach_and_launch_refuse_transient_error_overlay(monkeypatch):
    import argus.adapters.windows_safe as windows_safe_mod

    class TransientOverlayInfo:
        def __init__(self, fail_calls: int):
            self._fail_calls = fail_calls
            self.calls = 0
            self.control_type = "Pane"
            self.name = ""

        @property
        def class_name(self):
            self.calls += 1
            if self.calls <= self._fail_calls:
                raise OSError("transient class_name COMError")
            return "UAC_InputIndicatorOverlayWnd"

    class TransientOverlayWin:
        def __init__(self, handle: int, pid: int, fail_calls: int):
            self.handle = handle
            self._pid = pid
            self.element_info = TransientOverlayInfo(fail_calls)

        def window_text(self):
            return ""

        def process_id(self):
            return self._pid

        def wait(self, *_args, **_kwargs):
            return self

    class RealInfo:
        class_name = "TargetMainWnd"
        control_type = "Window"
        name = "Real App"

    class RealWin:
        def __init__(self, handle: int, pid: int):
            self.handle = handle
            self._pid = pid
            self.element_info = RealInfo()

        def window_text(self):
            return "Real App"

        def process_id(self):
            return self._pid

    class FakeSpec:
        def __init__(self, win):
            self._win = win

        def wait(self, *_args, **_kwargs):
            return self._win

    class LifecycleProc(_FakeProcess):
        def __init__(self, pid: int, created: float):
            super().__init__(pid, created)
            self.terminated = False
            self.killed = False

        def terminate(self):
            self.terminated = True

        def kill(self):
            self.killed = True

    proc = LifecycleProc(4242, 100.0)
    fake_psutil = _fake_psutil({4242: proc})
    fake_psutil.wait_procs = staticmethod(lambda procs, timeout=2.0: (list(procs), []))
    monkeypatch.setattr(windows_safe_mod, "_require_psutil", lambda: fake_psutil)

    # Direct _attach_verified_window check across 1-, 2-, and 3-call transient errors
    for fail_calls in (1, 2, 3):
        overlay = TransientOverlayWin(77777, 4242, fail_calls)
        connect_handles = []

        class DirectFakeApp:
            def __init__(self, **_kwargs):
                pass

            def connect(self, handle=None, **_kwargs):
                connect_handles.append(handle)
                app = DirectFakeApp()
                app._handle = handle
                return app

            def window(self, handle):
                assert handle == 77777
                return FakeSpec(overlay)

        adapter = SafeWindowsGUIAdapter()
        adapter._owns_lifecycle = True
        adapter._owned_identities = {4242: 100.0}
        adapter._owned_pids = {4242}
        with pytest.raises(AdapterError, match="system overlay window"):
            adapter._attach_verified_window(DirectFakeApp, overlay)
        assert adapter._app is None
        assert adapter._attached_handle is None
        assert adapter._attached_pid is None

    # _launch_target with transient overlay + real window must skip overlay and attach real window
    transient = TransientOverlayWin(77777, 4242, fail_calls=1)
    real = RealWin(88888, 4242)
    windows_by_handle = {77777: transient, 88888: real}
    launched_connect_handles = []

    class LaunchFakeApp:
        def __init__(self, **_kwargs):
            self._handle = None

        def connect(self, handle=None, **_kwargs):
            launched_connect_handles.append(handle)
            app = LaunchFakeApp()
            app._handle = handle
            return app

        def window(self, handle):
            return FakeSpec(windows_by_handle[handle])

    class LaunchFakeDesktop:
        def __init__(self, **_kwargs):
            pass

        def windows(self):
            return [transient, real]

    class FakePopen:
        def __init__(self, _args):
            self.pid = 4242

    monkeypatch.setattr(
        windows_safe_mod,
        "_require_pywinauto",
        lambda: (LaunchFakeApp, LaunchFakeDesktop),
    )
    monkeypatch.setattr(windows_safe_mod.subprocess, "Popen", FakePopen)

    adapter = SafeWindowsGUIAdapter()
    adapter._launch_target("dummy_target.exe")
    assert adapter._attached_handle == 88888
    assert adapter._attached_pid == 4242
    assert launched_connect_handles == [88888]

    # _launch_target with ONLY transient overlay must fail closed and clean up owned process
    for fail_calls in (1, 2, 3):
        launched_connect_handles.clear()

        class OverlayOnlyDesktop:
            def __init__(self, **_kwargs):
                pass

            def windows(self):
                overlay_win = TransientOverlayWin(77777, 4242, fail_calls=fail_calls)
                windows_by_handle[77777] = overlay_win
                return [overlay_win]

        now = {"t": 0.0}

        def fake_monotonic():
            now["t"] += 5.0
            return now["t"]

        monkeypatch.setattr(
            windows_safe_mod,
            "_require_pywinauto",
            lambda: (LaunchFakeApp, OverlayOnlyDesktop),
        )
        monkeypatch.setattr(windows_safe_mod.time, "monotonic", fake_monotonic)
        monkeypatch.setattr(windows_safe_mod.time, "sleep", lambda _s: None)

        proc.terminated = False
        fail_adapter = SafeWindowsGUIAdapter()
        expected_match = (
            "system overlay windows" if fail_calls == 1 else "system overlay window"
        )
        with pytest.raises(AdapterError, match=expected_match):
            fail_adapter._launch_target("dummy_target.exe")
        if fail_calls == 1:
            assert launched_connect_handles == []
        assert proc.terminated is True
        assert fail_adapter._app is None
        assert fail_adapter._attached_handle is None
        assert fail_adapter._attached_pid is None
        assert fail_adapter._owned_identities == {}


def test_win32_window_info_handles_invalid_and_64bit_handles():
    import sys

    from argus.adapters.windows_gui import _extract_hwnd, _win32_window_info

    class BadHandleWin:
        @property
        def handle(self):
            raise OSError("no handle")

    assert _extract_hwnd(BadHandleWin()) is None
    for raw in (None, False, True, 0, -5, "bad"):
        class _W:
            handle = raw

        assert _extract_hwnd(_W()) is None
        assert _win32_window_info(None) == (False, "", "")

    if sys.platform == "win32":
        assert _win32_window_info(0x00007FF812345678) == (False, "", "")
        assert _win32_window_info(1 << 80) == (False, "", "")


def test_com_free_win32_class_detects_overlay_and_allows_real_window_under_uia_errors(
    monkeypatch,
):
    import sys

    import argus.adapters.windows_gui as windows_gui_mod

    if sys.platform != "win32":
        pytest.skip("Win32 user32 inspection test")

    import ctypes

    class BrokenPropsWithHandle:
        def __init__(self, handle: int):
            self.handle = handle

        @property
        def element_info(self):
            raise OSError("COMError: element_info unavailable")

        def window_text(self):
            raise OSError("COMError: window_text unavailable")

    fake_classes = {
        123456: ("UAC_InputIndicatorOverlayWnd", ""),
        123457: ("UAC_GenericOverlay", "   "),
        123458: ("UAC_NamedApp", "Real UAC App"),
        234567: ("TargetMainWnd", "Main App"),
    }

    monkeypatch.setattr(
        ctypes.windll.user32,
        "IsWindow",
        lambda hwnd: 1 if int(hwnd) in fake_classes else 0,
    )

    def fake_get_class_name(hwnd, buf, buf_len):
        cls_name = fake_classes[int(hwnd)][0]
        buf[: len(cls_name)] = cls_name
        return len(cls_name)

    def fake_get_window_text(hwnd, buf, buf_len):
        title = fake_classes[int(hwnd)][1]
        buf[: len(title)] = title
        return len(title)

    monkeypatch.setattr(ctypes.windll.user32, "GetClassNameW", fake_get_class_name)
    monkeypatch.setattr(ctypes.windll.user32, "GetWindowTextW", fake_get_window_text)

    ov = BrokenPropsWithHandle(123456)
    assert windows_gui_mod._is_system_overlay_window(ov) is True
    assert windows_gui_mod._classify_window(ov)[0] is True

    ws_ov = BrokenPropsWithHandle(123457)
    assert windows_gui_mod._is_system_overlay_window(ws_ov) is True
    assert windows_gui_mod._classify_window(ws_ov)[0] is True

    named_uac = BrokenPropsWithHandle(123458)
    assert windows_gui_mod._is_system_overlay_window(named_uac) is False
    assert windows_gui_mod._classify_window(named_uac)[0] is False

    real = BrokenPropsWithHandle(234567)
    assert windows_gui_mod._is_system_overlay_window(real) is False
    assert windows_gui_mod._classify_window(real) == (False, (1, 1, 1))


def test_windows_gui_and_safe_all_bug1_gates_fail_closed(monkeypatch):
    import argus.adapters.windows_safe as windows_safe_mod
    from argus.adapters.windows_gui import WindowsGUIAdapter

    class TransientOverlayInfo:
        def __init__(self, fail_calls: int):
            self._fail_calls = fail_calls
            self.calls = 0
            self.control_type = "Pane"
            self.name = ""

        @property
        def class_name(self):
            self.calls += 1
            if self.calls <= self._fail_calls:
                raise OSError("transient class_name COMError")
            return "UAC_InputIndicatorOverlayWnd"

    class TransientOverlayWin:
        def __init__(self, handle: int, pid: int, fail_calls: int):
            self.handle = handle
            self._pid = pid
            self.element_info = TransientOverlayInfo(fail_calls)

        def window_text(self):
            return ""

        def process_id(self):
            return self._pid

        def wait(self, *_args, **_kwargs):
            return self

    class FakeSpec:
        def __init__(self, win_factory):
            self._win_factory = win_factory

        def wait(self, *_args, **_kwargs):
            return self._win_factory()

    # 1. WindowsGUIAdapter._top_window pinned_handle and top_window() fallback (N=1, N=4)
    for fail_calls in (1, 4):
        pinned_adapter = WindowsGUIAdapter()

        class PinnedOverlayApp:
            def window(self, handle):
                assert handle == 77777
                return FakeSpec(lambda: TransientOverlayWin(77777, 4242, fail_calls))

        pinned_adapter._app = PinnedOverlayApp()
        pinned_adapter._attached_handle = 77777
        with pytest.raises(AdapterError, match="system overlay window"):
            pinned_adapter._top_window()

        fallback_adapter = WindowsGUIAdapter()

        class FallbackOverlayApp:
            def windows(self):
                return []

            def top_window(self):
                return TransientOverlayWin(77777, 4242, fail_calls)

            def wait(self, *_args, **_kwargs):
                return None

        fallback_adapter._app = FallbackOverlayApp()
        with pytest.raises(AdapterError, match="system overlay windows"):
            fallback_adapter._top_window()

    # 2. Fresh wrapper from app.window(handle) in WindowsGUIAdapter._top_window
    for orig_fails, new_fails in ((1, 1), (2, 2)):
        fresh_adapter = WindowsGUIAdapter()

        class FreshWrapperApp:
            def windows(self):
                return [TransientOverlayWin(77777, 4242, orig_fails)]

            def window(self, handle):
                assert handle == 77777
                return FakeSpec(lambda: TransientOverlayWin(77777, 4242, new_fails))

        fresh_adapter._app = FreshWrapperApp()
        with pytest.raises(AdapterError, match="system overlay windows"):
            fresh_adapter._top_window()

    # 3. _extra_windows skips TransientOverlayWin and BrokenPropsWindow
    class BrokenPropsWin:
        @property
        def element_info(self):
            raise OSError("COMError")

        def window_text(self):
            return "Should Not Appear"

    class DialogWin:
        def __init__(self, title: str):
            self._title = title

        class _Info:
            class_name = "DialogWnd"
            control_type = "Window"
            name = "Dialog"

        element_info = _Info()

        def window_text(self):
            return self._title

    extra_adapter = WindowsGUIAdapter()

    class ExtraWindowsApp:
        def windows(self):
            return [
                TransientOverlayWin(77777, 4242, 3),
                BrokenPropsWin(),
                DialogWin("Main App"),
                DialogWin("Save As"),
            ]

    extra_adapter._app = ExtraWindowsApp()
    assert extra_adapter._extra_windows("Main App") == ["Save As"]

    # 4. SafeWindowsGUIAdapter._attach_verified_window fresh-wrapper & process_id() failure
    class LifecycleProc(_FakeProcess):
        def __init__(self, pid: int, created: float):
            super().__init__(pid, created)
            self.terminated = False
            self.killed = False

        def terminate(self):
            self.terminated = True

        def kill(self):
            self.killed = True

    proc = LifecycleProc(4242, 100.0)
    fake_psutil = _fake_psutil({4242: proc})
    fake_psutil.wait_procs = staticmethod(lambda procs, timeout=2.0: (list(procs), []))
    monkeypatch.setattr(windows_safe_mod, "_require_psutil", lambda: fake_psutil)

    for orig_fails, new_fails in ((2, 2), (1, 5)):
        orig_win = TransientOverlayWin(77777, 4242, orig_fails)

        class FreshAttachApp:
            def __init__(self, **_kwargs):
                pass

            def connect(self, **_kwargs):
                return FreshAttachApp()

            def window(self, handle):
                assert handle == 77777
                return FakeSpec(lambda: TransientOverlayWin(77777, 4242, new_fails))

        adapter = SafeWindowsGUIAdapter()
        adapter._owns_lifecycle = True
        adapter._owned_identities = {4242: 100.0}
        adapter._owned_pids = {4242}
        with pytest.raises(AdapterError, match="system overlay window"):
            adapter._attach_verified_window(FreshAttachApp, orig_win)
        assert adapter._app is None
        assert adapter._attached_handle is None

    # process_id() raising inside _attach_verified_window must reset _app and _attached_handle
    class CleanRealInfo:
        class_name = "TargetMainWnd"
        control_type = "Window"
        name = "Main App"

    class GoodInitialWin:
        handle = 88888
        element_info = CleanRealInfo()

        def window_text(self):
            return "Main App"

        def process_id(self):
            return 4242

    class BrokenAttachedPidWin:
        handle = 88888
        element_info = CleanRealInfo()

        def window_text(self):
            return "Main App"

        def process_id(self):
            raise OSError("COMError during process_id")

    class BrokenPidApp:
        def __init__(self, **_kwargs):
            pass

        def connect(self, **_kwargs):
            return BrokenPidApp()

        def window(self, handle):
            assert handle == 88888
            return FakeSpec(BrokenAttachedPidWin)

    pid_err_adapter = SafeWindowsGUIAdapter()
    pid_err_adapter._owns_lifecycle = True
    pid_err_adapter._owned_identities = {4242: 100.0}
    pid_err_adapter._owned_pids = {4242}
    with pytest.raises(OSError, match="process_id"):
        pid_err_adapter._attach_verified_window(BrokenPidApp, GoodInitialWin())
    assert pid_err_adapter._app is None
    assert pid_err_adapter._attached_handle is None

    # 5. SafeWindowsGUIAdapter singleton top_window() fallback (N=1, 2, 5)
    for fail_calls in (1, 2, 5):
        class SingletonApp:
            def __init__(self, **_kwargs):
                pass

            def connect(self, **_kwargs):
                return SingletonApp()

            def windows(self):
                return []

            def top_window(self):
                return TransientOverlayWin(77777, 4242, fail_calls)

        monkeypatch.setattr(
            windows_safe_mod,
            "_require_pywinauto",
            lambda App=SingletonApp: (App, object),
        )
        singleton = SafeWindowsGUIAdapter()
        with pytest.raises(AdapterError, match="system overlay window"):
            singleton._launch_target("explorer.exe")
        assert singleton._app is None
        assert singleton._attached_handle is None
        assert singleton._attached_pid is None
        assert singleton._owned_identities == {}

    # 6. SafeWindowsGUIAdapter._launch_target OverlayOnlyDesktop for fail_calls=(4, 5, 6)
    for fail_calls in (4, 5, 6):
        launched_connect_handles = []

        class LaunchApp6:
            def __init__(self, **_kwargs):
                pass

            def connect(self, handle=None, **_kwargs):
                launched_connect_handles.append(handle)
                return LaunchApp6()

        class OverlayOnlyDesktop6:
            def __init__(self, **_kwargs):
                pass

            def windows(self):
                return [TransientOverlayWin(77777, 4242, fail_calls)]

        class FakePopen6:
            def __init__(self, _args):
                self.pid = 4242

        now = {"t": 0.0}

        def fake_mono():
            now["t"] += 5.0
            return now["t"]

        monkeypatch.setattr(
            windows_safe_mod,
            "_require_pywinauto",
            lambda: (LaunchApp6, OverlayOnlyDesktop6),
        )
        monkeypatch.setattr(windows_safe_mod.subprocess, "Popen", FakePopen6)
        monkeypatch.setattr(windows_safe_mod.time, "monotonic", fake_mono)
        monkeypatch.setattr(windows_safe_mod.time, "sleep", lambda _s: None)

        proc.terminated = False
        fail_adapter = SafeWindowsGUIAdapter()
        with pytest.raises(AdapterError, match="system overlay windows"):
            fail_adapter._launch_target("dummy_target.exe")
        assert launched_connect_handles == []
        assert proc.terminated is True
        assert fail_adapter._app is None
        assert fail_adapter._attached_handle is None
        assert fail_adapter._attached_pid is None
        assert fail_adapter._owned_identities == {}


def test_safe_windows_lifecycle_cleans_children_spawned_on_final_tick_terminate_close_and_error(
    monkeypatch,
):
    from types import SimpleNamespace

    import argus.adapters.windows_safe as windows_safe_mod

    class LifecycleProc(_FakeProcess):
        def __init__(self, pid: int, created: float, children=None, on_terminate=None):
            super().__init__(pid, created, children=children)
            self.terminated = False
            self.killed = False
            self._on_terminate = on_terminate

        def terminate(self):
            self.terminated = True
            if self._on_terminate is not None:
                self._on_terminate()

        def kill(self):
            self.killed = True

    # 1. Final-tick child spawn during Desktop.windows() before deadline expires
    processes = {}
    root = LifecycleProc(4242, 100.0)
    late_child = LifecycleProc(4243, 101.0)
    processes[4242] = root
    fake_psutil = _fake_psutil(processes)
    fake_psutil.wait_procs = staticmethod(lambda procs, timeout=2.0: (list(procs), []))
    monkeypatch.setattr(windows_safe_mod, "_require_psutil", lambda: fake_psutil)

    now = {"t": 0.0}

    def fake_monotonic():
        return now["t"]

    class FinalTickDesktop:
        def __init__(self, **_kwargs):
            pass

        def windows(self):
            # Spawn child on final polling tick right before deadline expires.
            processes[4243] = late_child
            root._children.append(late_child)
            now["t"] = 20.0
            return []

    class FakePopen:
        def __init__(self, _args):
            self.pid = 4242

    monkeypatch.setattr(
        windows_safe_mod, "_require_pywinauto", lambda: (object, FinalTickDesktop)
    )
    monkeypatch.setattr(windows_safe_mod.subprocess, "Popen", FakePopen)
    monkeypatch.setattr(
        windows_safe_mod,
        "time",
        SimpleNamespace(monotonic=fake_monotonic, sleep=lambda _s: None),
    )

    adapter = SafeWindowsGUIAdapter()
    with pytest.raises(AdapterError, match="could not verify a target-owned window"):
        adapter._launch_target("dummy.exe")
    assert root.terminated is True
    assert late_child.terminated is True
    assert adapter._owned_identities == {}

    # 2. Child spawned mid-terminate() is discovered and terminated by bounded rescan
    processes.clear()
    grandchild = LifecycleProc(4244, 102.0)

    def spawn_on_term():
        processes[4244] = grandchild
        parent_proc._children.append(grandchild)

    parent_proc = LifecycleProc(4242, 100.0, on_terminate=spawn_on_term)
    processes[4242] = parent_proc

    term_adapter = SafeWindowsGUIAdapter()
    term_adapter._owns_lifecycle = True
    term_adapter._owned_identities = {4242: 100.0}
    term_adapter._owned_pids = {4242}
    term_adapter._terminate_owned_processes(fake_psutil)
    assert parent_proc.terminated is True
    assert grandchild.terminated is True

    # 3. Child spawned during close()'s WM_CLOSE grace window is cleaned up
    processes.clear()
    close_root = LifecycleProc(5252, 200.0)
    close_child = LifecycleProc(5253, 201.0)
    processes[5252] = close_root

    class CloseWin:
        def process_id(self):
            return 5252

        def close(self):
            processes[5253] = close_child
            close_root._children.append(close_child)

    close_adapter = SafeWindowsGUIAdapter()
    close_adapter._owns_lifecycle = True
    close_adapter._owned_identities = {5252: 200.0}
    close_adapter._owned_pids = {5252}
    close_adapter._attached_pid = 5252
    close_adapter._attached_create_time = 200.0
    close_adapter._top_window = lambda: CloseWin()
    close_adapter.close()
    assert close_root.terminated is True
    assert close_child.terminated is True
    assert close_adapter._owned_identities == {}

    # 4. Unexpected exception during polling cleans up owned processes & tracking
    processes.clear()
    boom_root = LifecycleProc(6262, 300.0)
    processes[6262] = boom_root

    class BoomDesktop:
        def __init__(self, **_kwargs):
            pass

        def windows(self):
            return []

    class BoomPopen:
        def __init__(self, _args):
            self.pid = 6262

    def boom_sleep(_s):
        raise RuntimeError("boom")

    monkeypatch.setattr(
        windows_safe_mod, "_require_pywinauto", lambda: (object, BoomDesktop)
    )
    monkeypatch.setattr(windows_safe_mod.subprocess, "Popen", BoomPopen)
    monkeypatch.setattr(
        windows_safe_mod,
        "time",
        SimpleNamespace(monotonic=fake_monotonic, sleep=boom_sleep),
    )
    now["t"] = 0.0

    boom_adapter = SafeWindowsGUIAdapter()
    with pytest.raises(RuntimeError, match="boom"):
        boom_adapter._launch_target("dummy.exe")
    assert boom_root.terminated is True
    assert boom_adapter._proc is None
    assert boom_adapter._owns_lifecycle is False
    assert boom_adapter._owned_identities == {}


def test_safe_windows_job_object_assign_denied_graceful_fallback(monkeypatch):
    import sys

    import argus.adapters.windows_safe as windows_safe_mod

    if sys.platform != "win32":
        pytest.skip("Win32 Job Object fallback test")

    closed_handles = []

    class FakeKernel32:
        def CreateJobObjectW(self, _attr, _name):
            return 999

        def SetInformationJobObject(self, _job, _cls, _info, _size):
            return 1

        def AssignProcessToJobObject(self, _job, _proc):
            return 0

        def CloseHandle(self, handle):
            closed_handles.append(handle)
            return 1

    class FakeProcWithHandle:
        _handle = 1234

    monkeypatch.setattr(windows_safe_mod, "_win32_job_api", lambda: FakeKernel32())
    adapter = SafeWindowsGUIAdapter()
    adapter._init_job_object(FakeProcWithHandle())
    assert adapter._job_handle is None
    assert closed_handles == [999]


@pytest.mark.skipif(sys.platform != "win32", reason="Windows real-process orphan test")
def test_safe_windows_real_process_final_tick_spawn_leaves_no_orphans(monkeypatch):
    import subprocess
    import sys
    import time
    import uuid
    from types import SimpleNamespace

    import psutil

    import argus.adapters.windows_safe as windows_safe_mod

    marker = f"ARGUS_ORPHAN_TEST_{uuid.uuid4().hex}"
    child_code = f"import time; time.sleep(15) # {marker}"
    root_code = (
        "import subprocess, sys, time; "
        "time.sleep(0.2); "
        f"subprocess.Popen([sys.executable, '-c', {child_code!r}]); "
        "time.sleep(15)"
    )

    now = {"t": 0.0}
    real_sleep = time.sleep

    class FinalTickRealDesktop:
        def __init__(self, **_kwargs):
            pass

        def windows(self):
            real_sleep(0.7)
            now["t"] = 20.0
            return []

    monkeypatch.setattr(
        windows_safe_mod, "_require_pywinauto", lambda: (object, FinalTickRealDesktop)
    )
    monkeypatch.setattr(
        windows_safe_mod,
        "time",
        SimpleNamespace(monotonic=lambda: now["t"], sleep=lambda _s: None),
    )

    adapter = SafeWindowsGUIAdapter()
    try:
        with pytest.raises(AdapterError, match="could not verify a target-owned window"):
            adapter._launch_target(subprocess.list2cmdline([sys.executable, "-c", root_code]))

        real_sleep(0.2)
        survivors = []
        for proc in psutil.process_iter(["pid", "cmdline"]):
            try:
                cmd = " ".join(proc.info.get("cmdline") or [])
            except (psutil.NoSuchProcess, psutil.AccessDenied):
                continue
            if marker in cmd:
                survivors.append((proc.pid, cmd))
        assert survivors == [], f"Orphaned child processes survived: {survivors}"
    finally:
        for proc in psutil.process_iter(["pid", "cmdline"]):
            try:
                cmd = " ".join(proc.info.get("cmdline") or [])
                if marker in cmd:
                    proc.kill()
            except (psutil.NoSuchProcess, psutil.AccessDenied):
                pass
