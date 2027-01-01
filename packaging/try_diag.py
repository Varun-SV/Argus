import ctypes, os, subprocess, sys, tempfile, time
from ctypes import wintypes
from pathlib import Path
exe = Path(sys.argv[1]).resolve(); root = Path(tempfile.mkdtemp())
app = subprocess.Popen([exe], cwd=root); time.sleep(40)
print("==", exe, "exit:", app.poll())
u = ctypes.WinDLL("user32"); PROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
def text(h):
    n = u.SendMessageW(h, 0x000E, 0, 0); b = ctypes.create_unicode_buffer(n + 1); u.SendMessageW(h, 0x000D, n + 1, b); return b.value
@PROC
def child(h, _):
    t = text(h)
    if t: print("   child:", t[:6000])
    return True
@PROC
def v(h, _):
    o = wintypes.DWORD(); u.GetWindowThreadProcessId(h, ctypes.byref(o))
    if u.IsWindowVisible(h) and o.value == app.pid: print("window:", repr(text(h))); u.EnumChildWindows(h, child, 0)
    return True
u.EnumWindows(v, 0)
print(subprocess.run(["powershell", "-c", "Get-CimInstance Win32_Process | ? {$_.CommandLine -match 'webview-exe-name=Argus' -and $_.CommandLine -notmatch '--type='} | % { $_.CommandLine }; netstat -ano | Select-String 9333"], capture_output=True, text=True).stdout[:1500])
subprocess.run(["taskkill", "/F", "/T", "/PID", str(app.pid)], capture_output=True)
