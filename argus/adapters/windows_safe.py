"""Safe Windows UIA adapter.

This adapter deliberately avoids host-wide mouse and keyboard injection. It
operates only on UI Automation elements discovered from a process Argus can
prove belongs to the requested target. Applications that do not expose usable
UIA patterns can opt into the legacy Windows adapter explicitly through
``ARGUS_INPUT_MODE=physical``.
"""
from __future__ import annotations

import ctypes
import subprocess
import sys
import time
from typing import Dict, List, Optional, Set

from argus.adapters.base import AdapterError, Observation, ProtectedDialogError, UIElement
from argus.adapters.windows_gui import (
    WindowsGUIAdapter,
    _classify_window,
    _is_blocked_window,
    _is_overlay_info,
    _require_pywinauto,
    _win32_window_info,
    _windows_launch_args,
)


_JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000
_JOB_OBJECT_BASIC_PROCESS_ID_LIST = 3
_JOB_OBJECT_EXTENDED_LIMIT_INFORMATION = 9
_ERROR_MORE_DATA = 234
_KERNEL32_JOB_API = None


def _win32_job_api():
    """Return kernel32 with Job Object argtypes/restype configured once."""
    global _KERNEL32_JOB_API
    if _KERNEL32_JOB_API is not None:
        return _KERNEL32_JOB_API
    from ctypes import wintypes

    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.CreateJobObjectW.argtypes = [wintypes.LPVOID, wintypes.LPCWSTR]
    k32.CreateJobObjectW.restype = wintypes.HANDLE
    k32.SetInformationJobObject.argtypes = [
        wintypes.HANDLE,
        ctypes.c_int,
        wintypes.LPVOID,
        wintypes.DWORD,
    ]
    k32.SetInformationJobObject.restype = wintypes.BOOL
    k32.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
    k32.AssignProcessToJobObject.restype = wintypes.BOOL
    k32.QueryInformationJobObject.argtypes = [
        wintypes.HANDLE,
        ctypes.c_int,
        wintypes.LPVOID,
        wintypes.DWORD,
        ctypes.POINTER(wintypes.DWORD),
    ]
    k32.QueryInformationJobObject.restype = wintypes.BOOL
    k32.TerminateJobObject.argtypes = [wintypes.HANDLE, wintypes.UINT]
    k32.TerminateJobObject.restype = wintypes.BOOL
    k32.CloseHandle.argtypes = [wintypes.HANDLE]
    k32.CloseHandle.restype = wintypes.BOOL
    _KERNEL32_JOB_API = k32
    return k32


def _make_job_extended_limit_info():
    from ctypes import wintypes

    class _IoCounters(ctypes.Structure):
        _fields_ = [
            ("ReadOperationCount", ctypes.c_uint64),
            ("WriteOperationCount", ctypes.c_uint64),
            ("OtherOperationCount", ctypes.c_uint64),
            ("ReadTransferCount", ctypes.c_uint64),
            ("WriteTransferCount", ctypes.c_uint64),
            ("OtherTransferCount", ctypes.c_uint64),
        ]

    class _BasicLimitInfo(ctypes.Structure):
        _fields_ = [
            ("PerProcessUserTimeLimit", ctypes.c_int64),
            ("PerJobUserTimeLimit", ctypes.c_int64),
            ("LimitFlags", wintypes.DWORD),
            ("MinimumWorkingSetSize", ctypes.c_size_t),
            ("MaximumWorkingSetSize", ctypes.c_size_t),
            ("ActiveProcessLimit", wintypes.DWORD),
            ("Affinity", ctypes.c_size_t),
            ("PriorityClass", wintypes.DWORD),
            ("SchedulingClass", wintypes.DWORD),
        ]

    class _ExtendedLimitInfo(ctypes.Structure):
        _fields_ = [
            ("BasicLimitInformation", _BasicLimitInfo),
            ("IoInfo", _IoCounters),
            ("ProcessMemoryLimit", ctypes.c_size_t),
            ("JobMemoryLimit", ctypes.c_size_t),
            ("PeakProcessMemoryUsed", ctypes.c_size_t),
            ("PeakJobMemoryUsed", ctypes.c_size_t),
        ]

    info = _ExtendedLimitInfo()
    info.BasicLimitInformation.LimitFlags = _JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    return info


def _require_psutil():
    try:
        import psutil

        return psutil
    except ImportError as exc:
        raise AdapterError(
            "safe Windows process ownership requires psutil — "
            "install with: pip install argus-app-testing[windows]"
        ) from exc


class SafeWindowsGUIAdapter(WindowsGUIAdapter):
    """Windows adapter restricted to semantic, target-owned UIA operations."""

    _IDENTITY_EPSILON_S = 0.01

    def __init__(self) -> None:
        super().__init__()
        self._owned_pids: Set[int] = set()
        self._owned_identities: Dict[int, float] = {}
        self._attached_pid: Optional[int] = None
        self._attached_create_time: Optional[float] = None
        # Explicit singleton attaches (for example Explorer) are observed but
        # are never lifecycle-owned/killed by Argus.
        self._owns_lifecycle = False
        self._job_handle: Optional[int] = None

    def capabilities(self) -> dict:
        return {
            "actions": {
                "click": {"element_id": "required", "coordinates": False},
                "type": {"element_id": "required"},
                "wait": {},
                "done": {},
            },
            "notes": [
                "Safe Windows mode only permits direct UIA patterns on target-owned elements.",
                "click and type require an element_id; coordinates and global input are unavailable.",
            ],
        }

    # ---- verified process identity / lifecycle ---------------------------

    @classmethod
    def _same_creation_time(cls, actual: float, expected: float) -> bool:
        return abs(float(actual) - float(expected)) <= cls._IDENTITY_EPSILON_S

    def _record_process(self, proc) -> bool:
        """Remember a proven process identity without allowing PID replacement."""
        try:
            pid = int(proc.pid)
            created = float(proc.create_time())
        except Exception:
            return False

        previous = self._owned_identities.get(pid)
        if previous is not None and not self._same_creation_time(previous, created):
            # The numeric PID was recycled; never replace an identity that was
            # already part of the proven target tree.
            return False
        self._owned_identities[pid] = created
        self._owned_pids.add(pid)
        return True

    def _process_for_identity(self, pid: int, created: float, psutil_module=None):
        psutil = psutil_module or _require_psutil()
        try:
            proc = psutil.Process(int(pid))
            if not self._same_creation_time(proc.create_time(), created):
                return None
            if not proc.is_running():
                return None
            return proc
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            return None

    def _pid_identity_is_live(self, pid: int, psutil_module=None) -> bool:
        created = self._owned_identities.get(int(pid))
        if created is None:
            return False
        return self._process_for_identity(int(pid), created, psutil_module) is not None

    def _is_verified_owned_pid(
        self,
        pid: int,
        *,
        refresh_if_unknown: bool = False,
        psutil_module=None,
    ) -> bool:
        """Return whether *pid* still matches a pinned target process identity.

        Foreground ownership must use the same PID+creation-time proof as UI
        attachment and lifecycle cleanup. For lifecycle-owned launches only,
        an unknown PID gets one process-tree refresh so a child spawned during
        a semantic action can be proven before it is classified as third-party.
        Singleton attaches deliberately never expand trust to descendants.
        """
        try:
            pid = int(pid)
        except (TypeError, ValueError):
            return False
        if pid <= 0:
            return False

        if self._pid_identity_is_live(pid, psutil_module):
            return True

        if (
            refresh_if_unknown
            and self._owns_lifecycle
            and pid not in self._owned_identities
        ):
            self._refresh_owned_processes(psutil_module)
            return self._pid_identity_is_live(pid, psutil_module)

        return False

    def _init_job_object(self, proc) -> None:
        """Best-effort Win32 Job Object containment for lifecycle-owned launches."""
        self._close_job_object()
        if sys.platform != "win32":
            return
        raw_handle = getattr(proc, "_handle", None)
        if raw_handle is None or isinstance(raw_handle, bool):
            return
        try:
            proc_handle = int(raw_handle)
        except (TypeError, ValueError):
            return
        if proc_handle <= 0:
            return

        job = None
        try:
            k32 = _win32_job_api()
            job = k32.CreateJobObjectW(None, None)
            if not job:
                return
            info = _make_job_extended_limit_info()
            if not k32.SetInformationJobObject(
                job,
                _JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                ctypes.byref(info),
                ctypes.sizeof(info),
            ):
                raise ctypes.WinError(ctypes.get_last_error())
            if not k32.AssignProcessToJobObject(job, proc_handle):
                raise ctypes.WinError(ctypes.get_last_error())
            self._job_handle = int(job)
            job = None
        except OSError:
            self._job_handle = None
        except Exception:
            self._job_handle = None
        finally:
            if job:
                try:
                    _win32_job_api().CloseHandle(job)
                except Exception:
                    pass

    def _job_process_ids(self) -> List[int]:
        """Return active PIDs currently assigned to ``self._job_handle``."""
        if sys.platform != "win32" or not self._job_handle:
            return []
        try:
            from ctypes import wintypes

            k32 = _win32_job_api()
            capacity = 64
            for _ in range(3):
                class _JobPidList(ctypes.Structure):
                    _fields_ = [
                        ("NumberOfAssignedProcesses", wintypes.DWORD),
                        ("NumberOfProcessIdsInList", wintypes.DWORD),
                        ("ProcessIdList", ctypes.c_size_t * capacity),
                    ]

                pid_list = _JobPidList()
                ret_len = wintypes.DWORD(0)
                ok = k32.QueryInformationJobObject(
                    self._job_handle,
                    _JOB_OBJECT_BASIC_PROCESS_ID_LIST,
                    ctypes.byref(pid_list),
                    ctypes.sizeof(pid_list),
                    ctypes.byref(ret_len),
                )
                err = ctypes.get_last_error() if not ok else 0
                assigned = int(pid_list.NumberOfAssignedProcesses)
                count = int(pid_list.NumberOfProcessIdsInList)
                if ok and assigned <= count:
                    return [
                        int(pid_list.ProcessIdList[i])
                        for i in range(count)
                        if int(pid_list.ProcessIdList[i]) > 0
                    ]
                if err == _ERROR_MORE_DATA or assigned > count:
                    capacity = max(capacity * 2, assigned + 16)
                    continue
                return []
        except Exception:
            return []
        return []

    def _close_job_object(self) -> None:
        if not self._job_handle:
            return
        handle = self._job_handle
        self._job_handle = None
        if sys.platform != "win32":
            return
        try:
            _win32_job_api().CloseHandle(handle)
        except Exception:
            pass

    def _terminate_job_object(self) -> None:
        if not self._job_handle:
            return
        if sys.platform == "win32":
            try:
                _win32_job_api().TerminateJobObject(self._job_handle, 1)
            except Exception:
                pass
        self._close_job_object()

    def _refresh_owned_processes(self, psutil_module=None) -> None:
        """Refresh live identities and, for owned launches, prove descendants.

        Lifecycle-owned launches may expand the verified tree because Argus
        created the root process and can prove ancestry. Explicit singleton
        attaches (notably Explorer) do *not* recursively adopt descendants:
        the Windows shell can parent unrelated user-launched applications.
        """
        psutil = psutil_module or _require_psutil()

        if self._owns_lifecycle:
            for job_pid in self._job_process_ids():
                try:
                    self._record_process(psutil.Process(job_pid))
                except (psutil.NoSuchProcess, psutil.AccessDenied):
                    pass

            known = list(self._owned_identities.items())
            for pid, created in known:
                proc = self._process_for_identity(pid, created, psutil)
                if proc is None:
                    continue
                try:
                    children = proc.children(recursive=True)
                except (psutil.NoSuchProcess, psutil.AccessDenied):
                    children = []
                for child in children:
                    self._record_process(child)

        live: Set[int] = set()
        for pid, created in self._owned_identities.items():
            if self._process_for_identity(pid, created, psutil) is not None:
                live.add(pid)
        self._owned_pids = live

    def _set_attached_identity(self, pid: int) -> None:
        created = self._owned_identities.get(int(pid))
        if created is None or not self._pid_identity_is_live(int(pid)):
            raise AdapterError(
                f"cannot attach to pid {pid}: verified process identity is no longer live"
            )
        self._attached_pid = int(pid)
        self._attached_create_time = float(created)

    def _attached_process(self, psutil_module=None):
        if self._attached_pid is None or self._attached_create_time is None:
            return None
        return self._process_for_identity(
            self._attached_pid,
            self._attached_create_time,
            psutil_module,
        )

    def _attach_verified_window(self, Application, window) -> None:
        """Attach by handle only after the window's process identity is proven."""
        pid = int(window.process_id())
        if not self._is_verified_owned_pid(pid):
            raise AdapterError(
                f"refusing window owned by pid {pid}; process identity is not verified/live"
            )
        if _is_blocked_window(window):
            raise AdapterError("refusing Windows system overlay window")

        # Connecting by an already-enumerated handle avoids pywinauto's
        # process-search wait loop. This matters for short-lived launchers:
        # descendant snapshots must continue frequently enough to prove the
        # child relationship before the launcher disappears.
        handle = int(window.handle)
        app = Application(backend="uia").connect(handle=handle)
        self._app = app
        self._attached_handle = handle
        try:
            attached = self._top_window()
            if _is_blocked_window(attached) or _is_blocked_window(window):
                raise AdapterError("refusing Windows system overlay window")
            attached_pid = int(attached.process_id())
            if attached_pid != pid or not self._is_verified_owned_pid(attached_pid):
                raise AdapterError(
                    f"attached window identity changed from verified pid {pid} to {attached_pid}"
                )
            attached_handle = getattr(attached, "handle", None)
            self._attached_handle = (
                int(attached_handle) if attached_handle is not None else handle
            )
            self._set_attached_identity(attached_pid)
        except Exception:
            self._app = None
            self._attached_handle = None
            raise

    def _terminate_owned_processes(self, psutil_module=None) -> None:
        """Terminate only still-matching identities Argus itself launched."""
        if not self._owns_lifecycle:
            return
        psutil = psutil_module or _require_psutil()
        handled: Set[tuple[int, float]] = set()
        for _ in range(6):
            self._refresh_owned_processes(psutil)
            processes = []
            round_keys: Set[tuple[int, float]] = set()
            for pid, created in list(self._owned_identities.items()):
                key = (int(pid), float(created))
                if key in handled:
                    continue
                round_keys.add(key)
                proc = self._process_for_identity(pid, created, psutil)
                if proc is not None:
                    processes.append(proc)
            if not round_keys:
                break
            handled.update(round_keys)
            if not processes:
                continue

            for proc in processes:
                try:
                    proc.terminate()
                except (psutil.NoSuchProcess, psutil.AccessDenied):
                    pass
            try:
                _gone, alive = psutil.wait_procs(processes, timeout=2.0)
            except Exception:
                alive = processes
            if alive:
                self._refresh_owned_processes(psutil)
                for proc in alive:
                    expected = self._owned_identities.get(int(proc.pid))
                    if expected is None:
                        continue
                    current = self._process_for_identity(int(proc.pid), expected, psutil)
                    if current is None:
                        continue
                    try:
                        current.kill()
                    except (psutil.NoSuchProcess, psutil.AccessDenied):
                        pass
                try:
                    psutil.wait_procs(alive, timeout=2.0)
                except Exception:
                    pass
        self._terminate_job_object()

    def _clear_tracking(self) -> None:
        self._close_job_object()
        self._app = None
        self._proc = None
        self._elements = []
        self._attached_handle = None
        self._owned_pids.clear()
        self._owned_identities.clear()
        self._attached_pid = None
        self._attached_create_time = None
        self._owns_lifecycle = False

    def _launch_target(self, target: str, *, literal: bool = False) -> None:
        """Launch and attach only when target ownership can be proven.

        Safe mode never matches unrelated desktop windows by title. A launched
        process and each accepted descendant are pinned by PID *and process
        creation time*, so launcher exit and later PID reuse cannot transfer
        authority to an unrelated process. Literal staged paths bypass command
        string parsing but keep the same ownership proof and cleanup lifecycle.
        """
        Application, Desktop = _require_pywinauto()
        psutil = _require_psutil()
        args = _windows_launch_args(target, literal=literal)
        exe_name = args[0].lower().split("\\")[-1]

        # A singleton is an explicit attach request by executable identity. It
        # is not lifecycle-owned: close() detaches rather than killing it.
        if exe_name in self._SINGLETONS:
            try:
                self._app = Application(backend="uia").connect(path=exe_name)
                win = self._top_window()
                if _is_blocked_window(win):
                    raise AdapterError("refusing Windows system overlay window")
                win_handle = getattr(win, "handle", None)
                if win_handle is not None:
                    self._attached_handle = int(win_handle)
                proc = psutil.Process(int(win.process_id()))
                if not self._record_process(proc):
                    raise AdapterError("could not pin singleton process identity")
                self._set_attached_identity(int(win.process_id()))
                self._owns_lifecycle = False
                return
            except Exception as exc:
                self._clear_tracking()
                raise AdapterError(
                    f"'{exe_name}' is a system singleton — could not attach safely: {exc}"
                ) from exc

        try:
            self._proc = subprocess.Popen(args)
        except OSError as exc:
            raise AdapterError(f"could not launch '{target}': {exc}") from exc

        self._owns_lifecycle = True
        root_pid = int(self._proc.pid)
        last_err: Optional[Exception] = None
        try:
            self._init_job_object(self._proc)
            try:
                root = psutil.Process(root_pid)
                if not self._record_process(root):
                    raise AdapterError("could not pin launched process identity")
            except (psutil.NoSuchProcess, psutil.AccessDenied, AdapterError) as exc:
                last_err = exc

            # Keep proving descendants without entering a blocking PID-based UIA
            # connect. We enumerate desktop windows, but authorization is solely by
            # pinned PID+creation-time identity — never title/class matching.
            deadline = time.monotonic() + 15.0
            while time.monotonic() < deadline and self._owned_identities:
                self._refresh_owned_processes(psutil)
                try:
                    windows = self._launch_windows(Desktop(backend="uia"))
                except Exception as exc:
                    windows = []
                    last_err = exc

                prioritized = []
                for window in windows:
                    try:
                        pid = int(window.process_id())
                    except Exception:
                        continue
                    if not self._is_verified_owned_pid(pid, psutil_module=psutil):
                        continue
                    blocked, prio = _classify_window(window)
                    if blocked or prio[0] == 0:
                        last_err = AdapterError(
                            "target process only exposes Windows system overlay windows"
                        )
                        continue
                    prioritized.append((prio, window))

                prioritized.sort(key=lambda item: item[0], reverse=True)
                for _prio, window in prioritized:
                    try:
                        self._attach_verified_window(Application, window)
                        return
                    except Exception as exc:
                        self._app = None
                        self._attached_handle = None
                        self._attached_pid = None
                        self._attached_create_time = None
                        last_err = exc
                time.sleep(0.1)
        except BaseException:
            try:
                self._terminate_owned_processes(psutil)
            finally:
                self._clear_tracking()
            raise

        # Fail closed. Clean up only the identities whose ancestry/creation
        # times were proven before refusing the attach.
        try:
            self._terminate_owned_processes(psutil)
        finally:
            self._clear_tracking()
        raise AdapterError(
            f"launched '{target}' (pid {root_pid}) but could not verify a target-owned "
            f"window within 15s; refusing title-based desktop fallback. Last error: {last_err}"
        )

    def close(self) -> None:
        """Clean up the verified attached target, not merely its launcher."""
        try:
            psutil = _require_psutil()
            self._refresh_owned_processes(psutil)
            if self._owns_lifecycle and self._attached_process(psutil) is not None:
                try:
                    win = self._top_window()
                    pid = int(win.process_id())
                    if pid == self._attached_pid and self._is_verified_owned_pid(
                        pid, psutil_module=psutil
                    ):
                        win.close()
                        time.sleep(0.3)
                except Exception:
                    # Termination below is the lifecycle backstop, restricted
                    # to the pinned target identities.
                    pass
            self._terminate_owned_processes(psutil)
        finally:
            self._clear_tracking()

    @staticmethod
    def _visible_handles(pids):
        """Enumerate native handles before consulting any cross-process UIA provider."""
        import win32gui
        import win32process

        handles = []

        def collect(hwnd, items):
            items.append(hwnd)
            return True

        win32gui.EnumWindows(collect, handles)
        for hwnd in handles:
            try:
                if win32gui.IsWindowVisible(hwnd) and win32process.GetWindowThreadProcessId(hwnd)[1] in pids:
                    yield hwnd
            except Exception:
                if win32gui.IsWindow(hwnd):
                    raise

    def _launch_windows(self, desktop):
        # Some window sources expose only a prefiltered collection.
        if not hasattr(desktop, "window"):
            return desktop.windows()
        result = []
        for handle in self._visible_handles(self._owned_pids):
            try:
                result.extend(desktop.windows(handle=handle))
            except Exception:
                continue
        return result

    def _extra_windows(self, main_title: str) -> List[str]:
        if self._attached_pid is None:
            return super()._extra_windows(main_title)
        titles = []
        for handle in self._visible_handles({self._attached_pid}):
            if handle == self._attached_handle or self._window_pid(handle) != self._attached_pid:
                continue
            verified, cls, title = _win32_window_info(handle)
            if verified and title and title != main_title and not _is_overlay_info(cls, "", title):
                titles.append(title)
        return titles

    def _check_file_dialog(self) -> None:
        """Recognize standard file pickers by native class, without querying UIA names."""
        if self._attached_pid is None:
            return
        try:
            import win32gui

            def collect(hwnd, handles):
                handles.append(hwnd)
                return True

            for hwnd in self._visible_handles({self._attached_pid}):
                try:
                    if win32gui.GetClassName(hwnd) != "#32770":
                        continue
                    controls = []
                    win32gui.EnumChildWindows(hwnd, collect, controls)
                    if any(win32gui.GetClassName(child) in {
                        "DirectUIHWND", "DUIViewWndClassName", "SHELLDLL_DefView", "ComboBoxEx32"
                    } for child in controls):
                        raise ProtectedDialogError("stopped for privacy at a Windows file dialog")
                except ProtectedDialogError:
                    raise
                except Exception:
                    # HWNDs can disappear between enumeration and querying their class.
                    if win32gui.IsWindow(hwnd):
                        raise
        except ProtectedDialogError:
            self._elements = []
            raise
        except Exception as exc:
            self._elements = []
            raise ProtectedDialogError("stopped for privacy: could not check Windows file dialogs") from exc

    def observe(self, include_screenshot: bool = True) -> Observation:
        """Observe the verified attached UI process even if its launcher exited."""
        psutil = _require_psutil()
        self._refresh_owned_processes(psutil)
        if self._attached_process(psutil) is None:
            return Observation(
                window_title="(process exited)",
                process_alive=False,
                error="verified target process exited or its process identity changed",
            )

        self._check_file_dialog()
        try:
            win = self._top_window()
            pid = int(win.process_id())
            if pid != self._attached_pid or not self._is_verified_owned_pid(
                pid, psutil_module=psutil
            ):
                raise AdapterError(
                    f"attached window identity changed from verified pid {self._attached_pid} to {pid}"
                )
            title = win.window_text()
        except Exception as exc:
            return Observation(
                window_title="(no window)",
                process_alive=self._attached_process(psutil) is not None,
                error=f"could not access verified target window: {exc}",
            )

        self._check_file_dialog()
        elements: List[UIElement] = []
        self._elements = []
        try:
            self._walk(win, elements, depth=0)
        except Exception as exc:
            return Observation(
                window_title=title,
                process_alive=True,
                error=f"UIA tree walk failed: {exc}",
            )

        self._check_file_dialog()
        for element, wrapper in zip(elements, self._elements):
            element.supported_actions = self._supported_actions(wrapper) if element.enabled else ()
        self._check_file_dialog()
        screenshot: Optional[bytes] = None
        if include_screenshot:
            try:
                import io

                from PIL import ImageGrab

                # Never crop the desktop rectangle, which may contain unrelated
                # overlapping windows. Older Pillow versions fall back to UIA only.
                handle = int(win.handle)
                if not handle or self._window_pid(handle) != pid:
                    raise AdapterError("cannot verify the capture window")
                img = ImageGrab.grab(window=handle)
                buf = io.BytesIO()
                img.save(buf, format="PNG")
                screenshot = buf.getvalue()
            except Exception:
                screenshot = None

        dialogs = self._extra_windows(title)
        self._check_file_dialog()
        return Observation(
            window_title=title,
            elements=elements,
            screenshot_png=screenshot,
            process_alive=True,
            dialogs=dialogs,
        )

    def _verify_owned_top_window(self, allowed_pids: Set[int]) -> None:
        win = self._top_window()
        pid = int(win.process_id())
        if pid not in allowed_pids:
            raise AdapterError(
                f"refusing window owned by pid {pid}; verified target pids are "
                f"{sorted(allowed_pids)}"
            )
        # During ordinary operation, set membership alone is insufficient: pin
        # the creation time too so a recycled PID cannot inherit authority.
        if self._owned_identities and not self._is_verified_owned_pid(pid):
            raise AdapterError(f"refusing pid {pid}; verified process identity is no longer live")

    # ---- action policy / semantic dispatch -------------------------------

    def validate_action(self, action: dict) -> None:
        self._check_file_dialog()
        kind = action.get("action", "")
        if kind in {"click", "double_click", "right_click"}:
            if "element_id" not in action:
                raise AdapterError(
                    "coordinate input is disabled in safe Windows mode; use an element_id"
                )
            element = self._element(action["element_id"])
            if kind == "click":
                self._click_pattern(element)
        if kind in {"double_click", "right_click", "key", "scroll", "menu"}:
            raise AdapterError(
                f"'{kind}' is not guaranteed semantic and is disabled in safe Windows mode"
            )
        if kind == "type" and "element_id" not in action:
            raise AdapterError(
                "unfocused typing is disabled in safe Windows mode; use an element_id"
            )
        if kind == "type":
            self._value_pattern(self._element(action["element_id"]))

    def _click_pattern(self, element):
        # Discover unsupported controls before ATES commits dispatch. Once a
        # method is called, an exception cannot prove it had no side effect.
        for interface_name, method_name in (
            ("iface_invoke", "Invoke"),
            ("iface_selection_item", "Select"),
            ("iface_toggle", "Toggle"),
        ):
            method = getattr(self._interface(element, interface_name), method_name, None)
            if callable(method):
                return method, method_name
        raise AdapterError("element has no usable direct UIA click pattern")

    def _value_pattern(self, element):
        value = self._interface(element, "iface_value")
        method = getattr(value, "SetValue", None)
        if not callable(method) or self._interface(value, "CurrentIsReadOnly"):
            raise AdapterError("element does not expose the UIA Value pattern")
        return method

    def _supported_actions(self, element) -> tuple:
        available = []
        for action, pattern in (("click", self._click_pattern), ("type", self._value_pattern)):
            try:
                pattern(element)
            except AdapterError:
                continue
            available.append(action)
        return tuple(available)

    @staticmethod
    def _interface(element, name: str):
        """Return a UIA pattern interface without invoking wrapper conveniences."""
        try:
            return getattr(element, name)
        except Exception:
            return None

    @staticmethod
    def _foreground_window() -> int:
        if sys.platform != "win32":
            return 0
        return int(ctypes.windll.user32.GetForegroundWindow())

    @staticmethod
    def _window_pid(hwnd: int) -> int:
        if sys.platform != "win32" or not hwnd:
            return 0
        pid = ctypes.c_ulong(0)
        ctypes.windll.user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        return int(pid.value)

    def _preserve_foreground(self, previous_hwnd: int) -> None:
        """Undo target-caused activation without fighting a user's new choice.

        Every target-owned decision is validated against the pinned
        PID+creation-time identity. If a lifecycle-owned target spawns a new
        child during the semantic action, an unknown foreground PID gets one
        ancestry refresh before Argus decides it belongs to the user/another
        application. Singleton attaches never gain descendant authority.
        """
        if sys.platform != "win32" or not previous_hwnd:
            return
        previous_pid = self._window_pid(previous_hwnd)
        if not previous_pid or self._is_verified_owned_pid(previous_pid, refresh_if_unknown=True):
            return

        user32 = ctypes.windll.user32
        # Invoke can return before a newly launched child creates its window.
        deadline = time.monotonic() + 1.0

        while time.monotonic() < deadline:
            current = self._foreground_window()
            if current and current != previous_hwnd:
                current_pid = self._window_pid(current)
                if not self._is_verified_owned_pid(
                    current_pid, refresh_if_unknown=True
                ):
                    # A PID that cannot be proven as the same target identity is
                    # a user/third-party choice. Never overwrite it.
                    return
                if self._foreground_window() != current:
                    continue
                if not user32.IsWindow(previous_hwnd) or self._window_pid(previous_hwnd) != previous_pid:
                    raise AdapterError(
                        "target stole foreground focus and the previous user window no longer exists"
                    )
                if not user32.SetForegroundWindow(previous_hwnd):
                    # Windows can deny a background caller's restoration. Join only
                    # the verified target's queue and only for the restore call.
                    thread = ctypes.windll.kernel32.GetCurrentThreadId()
                    owner = user32.GetWindowThreadProcessId(current, None)
                    if (owner and owner != thread and self._foreground_window() == current
                            and self._window_pid(current) == current_pid
                            and user32.AttachThreadInput(thread, owner, True)):
                        try:
                            if (self._foreground_window() == current
                                    and self._window_pid(previous_hwnd) == previous_pid):
                                user32.BringWindowToTop(previous_hwnd)
                                if self._foreground_window() == current:
                                    user32.SetForegroundWindow(previous_hwnd)
                        finally:
                            user32.AttachThreadInput(thread, owner, False)
            time.sleep(0.02)

        current = self._foreground_window()
        # GetForegroundWindow can be null briefly while activation is changing.
        settle_by = time.monotonic() + 0.3
        while not current and time.monotonic() < settle_by:
            time.sleep(0.02)
            current = self._foreground_window()
        if current != previous_hwnd and self._is_verified_owned_pid(
            self._window_pid(current), refresh_if_unknown=True
        ):
            raise AdapterError(
                "target stole foreground focus and Argus could not restore the user's window"
            )

    def act(self, action: dict) -> str:
        kind = (action.get("action") or "").lower()

        if kind == "click":
            element_id = action["element_id"]
            method, method_name = self._click_pattern(self._element(element_id))
            previous_hwnd = self._foreground_window()
            try:
                method()
            except Exception as exc:
                raise AdapterError(f"UIA {method_name} failed: {exc}") from exc
            self._preserve_foreground(previous_hwnd)
            return f"semantic click on element {element_id} via {method_name}"

        if kind == "type":
            element_id = action["element_id"]
            text = str(action.get("text", ""))
            set_value = self._value_pattern(self._element(element_id))
            previous_hwnd = self._foreground_window()
            try:
                set_value(text)
                self._preserve_foreground(previous_hwnd)
            except AdapterError:
                raise
            except Exception as exc:
                raise AdapterError(f"UIA Value.SetValue failed: {exc}") from exc
            return f"semantically set element {element_id} to {text!r} via Value.SetValue"

        if kind == "wait":
            seconds = min(float(action.get("seconds", 1.0)), 30.0)
            time.sleep(seconds)
            return f"waited {seconds}s"

        if kind == "done":
            return "done"

        raise AdapterError(
            f"safe Windows mode cannot execute '{kind}' without host-wide input"
        )
