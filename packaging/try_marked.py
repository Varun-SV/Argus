import ctypes, ctypes.wintypes as w, os, subprocess, sys, tempfile, time
from pathlib import Path
u = ctypes.windll.user32
def text(h):
    n = u.SendMessageW(h, 0x000E, 0, 0); b = ctypes.create_unicode_buffer(n + 1); u.SendMessageW(h, 0x000D, n + 1, b); return b.value
CB = ctypes.WINFUNCTYPE(ctypes.c_bool, w.HWND, w.LPARAM)
root = Path(tempfile.mkdtemp())
for d in ("AppData/Roaming", "AppData/Local"): (root / d).mkdir(parents=True)
env = os.environ | {"USERPROFILE": str(root), "APPDATA": str(root/"AppData/Roaming"), "LOCALAPPDATA": str(root/"AppData/Local")}
app = subprocess.Popen([sys.argv[1]], env=env, cwd=root); time.sleep(40)
seen = []
def top(h, _):
    pid = w.DWORD(); u.GetWindowThreadProcessId(h, ctypes.byref(pid))
    if pid.value == app.pid and u.IsWindowVisible(h):
        seen.append(text(h)[:200]); u.EnumChildWindows(h, CB(lambda c, _: (seen.append(text(c)[:3500]), True)[1]), 0)
    return True
u.EnumWindows(CB(top), 0)
print("EXIT", app.poll()); print("SEEN", *[s for s in seen if s.strip()], sep="\n  ")
subprocess.run(["taskkill", "/F", "/T", "/PID", str(app.pid)], capture_output=True)
