import base64, sys, tempfile
from pathlib import Path
sys.path.insert(0, str(Path(__file__).parent))
import check_desktop_app as c
exe = Path(sys.argv[1]).resolve(); root = Path(tempfile.mkdtemp()).resolve()
folder = root / "start"; folder.mkdir(); home = root / "user"
(home/"AppData/Roaming").mkdir(parents=True); (home/"AppData/Local").mkdir()
def shot(page, name):
    d = base64.b64encode(page.screenshot(type="jpeg", quality=40, scale="css")).decode(); print("IMG", name, len(d))
    for i in range(0, len(d), 3000): print("IMG>" + d[i:i+3000])
def use(page):
    c._first_use(page); shot(page, "smoke")
    page.on("console", lambda m: print("CONSOLE", m.type, m.text[:300]) if m.type in ("error", "warning") else None)
    for nav in ("tests", "roam", "history", "knowledge", "evidence"):
        try:
            page.locator(f'[data-nav="{nav}"]').click(); page.wait_for_timeout(2500)
            d = page.get_by_role("dialog")
            print("PAGE", nav, "|", (d.inner_text() if d.count() else page.locator("#thread").inner_text()[-400:])[:600].replace("\n", " / "))
            page.keyboard.press("Escape"); page.wait_for_timeout(400)
        except Exception as e: print("PAGE", nav, "FAILED", str(e)[:400])
    page.locator("#settings-btn").click(); page.wait_for_timeout(1500)
    for tab in ("Model", "Project", "Memory", "Runtime", "Capsules", "Machine"):
        try:
            page.get_by_role("dialog").get_by_role("tab", name=tab, exact=True).or_(page.get_by_role("dialog").get_by_role("button", name=tab, exact=True)).first.click()
            page.wait_for_timeout(6000 if tab in ("Runtime", "Capsules") else 2000)
            print("SETTINGS", tab, "|", page.get_by_role("dialog").inner_text()[:1100].replace("\n", " / "))
            if tab in ("Model", "Runtime", "Capsules"): shot(page, "settings-" + tab)
        except Exception as e: print("SETTINGS", tab, "FAILED", str(e)[:400])
    print("KEY", page.evaluate("""async () => {
      const a = window.pywebview.api; const s = await a.desktop_settings();
      const r = await a.save_desktop_settings('model', s.revision, {provider: 'openai', model: 'gpt-4o', api_key: 'not-a-real-key'});
      const t = await a.desktop_settings();
      return JSON.stringify([r.ok, r.error || '', JSON.stringify(t).includes('not-a-real-key')]); }"""))
    print("CHROMIUM", page.evaluate("async () => JSON.stringify(await window.pywebview.api.chromium())")[:400])
c._session(exe, folder, home, use)
print("closed normally")
for p in sorted(home.rglob("*")):
    if p.is_file() and "EBWebView" not in str(p): print("  file", p.relative_to(home), p.stat().st_size)
