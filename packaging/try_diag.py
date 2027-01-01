import base64, ctypes, io, json, os, subprocess, sys, tempfile, time
from ctypes import wintypes
from pathlib import Path
exe = Path(sys.argv[1]).resolve(); root = Path(tempfile.mkdtemp())
mode = sys.argv[2]
env = dict(os.environ, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9333")
if mode == "own-profile":
    home = root / "user"; (home/"AppData/Roaming").mkdir(parents=True); (home/"AppData/Local").mkdir()
    env.update(USERPROFILE=str(home), APPDATA=str(home/"AppData/Roaming"), LOCALAPPDATA=str(home/"AppData/Local"))
app = subprocess.Popen([exe], cwd=root, env=env); time.sleep(45)
print("==", mode, "exit:", app.poll())
u = ctypes.WinDLL("user32")
@ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
def v(h, _):
    o = wintypes.DWORD(); u.GetWindowThreadProcessId(h, ctypes.byref(o))
    b = ctypes.create_unicode_buffer(200); u.GetWindowTextW(h, b, 200)
    if u.IsWindowVisible(h) and b.value: print("window", o.value, "APP" if o.value == app.pid else "", repr(b.value))
    return True
u.EnumWindows(v, 0)
print(subprocess.run(["powershell", "-c", "Get-CimInstance Win32_Process | ? {$_.Name -match 'webview|argus'} | % { $_.Name + ' ' + $_.ProcessId + ' ' + $_.CommandLine.Substring(0, [Math]::Min(700, $_.CommandLine.Length)) }"], capture_output=True, text=True).stdout[:3500])
print(subprocess.run(["powershell", "-c", "netstat -ano | Select-String 9333; (Get-ItemProperty 'HKLM:\\SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' -ErrorAction SilentlyContinue).pv"], capture_output=True, text=True).stdout)
if mode == "own-profile":
    for p in sorted(home.rglob("*"))[:40]: print("  ", p.relative_to(home))
from PIL import ImageGrab
im = ImageGrab.grab().convert("RGB"); im.thumbnail((900, 700)); b = io.BytesIO(); im.save(b, "JPEG", quality=45)
d = base64.b64encode(b.getvalue()).decode(); print("IMG", mode, len(d))
for i in range(0, len(d), 3000): print("IMG>" + d[i:i+3000])
subprocess.run(["taskkill", "/F", "/T", "/PID", str(app.pid)], capture_output=True)
