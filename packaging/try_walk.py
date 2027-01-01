"""Temporary: use the portable zip of this build the way its first user would, and say what happened."""
import base64, json, sys, tempfile, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).parent))
import check_desktop_app as c
root = Path(tempfile.mkdtemp()).resolve(); wrong = []
exe = c._unpack_download(Path(sys.argv[1]).resolve(strict=True), root / "Downloads")
longest = max((str(p.relative_to(root / "Downloads")) for p in (root / "Downloads").rglob("*")), key=len)
print("LONGEST PATH", len(longest), longest)
folder = root / "start"; folder.mkdir(); home = root / "user"
(home/"AppData/Roaming").mkdir(parents=True); (home/"AppData/Local").mkdir()
tests = home/"AppData/Local/Argus/My workspace/.argus"
def expect(ok, what):
    print("OK  " if ok else "WRONG", what)
    if not ok: wrong.append(what)
def shot(page, name):
    d = base64.b64encode(page.screenshot(type="jpeg", quality=40, scale="css")).decode(); print("IMG", name, len(d))
    for i in range(0, len(d), 3000): print("IMG>" + d[i:i+3000])
def run(page, file, body, want, where=""):
    (tests/file).write_text(body, encoding="utf-8")
    runs = "state.conv.msgs.filter(m => m.kind === 'run')"
    before = page.evaluate(runs + ".length")
    page.evaluate("f => runChip('Run ' + f, I('run', {tests: [f]}))", file)
    page.wait_for_function("n => { const r = " + runs + "; return r.length > n && ['pass','fail','error','cancelled'].includes(r.at(-1).snap.status); }", arg=before, timeout=120000)
    snap = page.evaluate(runs + ".at(-1).snap")
    print("RUN", file, json.dumps([[s["text"], s["status"], s["actual"]] for s in snap["steps"]])[:900])
    expect(snap["status"] == want, f"{file} should end with {want}: {snap['status']}")
def use(page):
    c._first_use(page); shot(page, "smoke")
    page.on("console", lambda m: print("CONSOLE", m.type, m.text[:300]) if m.type in ("error", "warning") else None)
    for nav in ("tests", "roam", "history", "knowledge", "evidence"):
        page.locator(f'[data-nav="{nav}"]').click(); page.wait_for_timeout(2500)
        d = page.get_by_role("dialog"); text = d.inner_text() if d.count() else page.locator("#thread").inner_text()[-400:]
        print("PAGE", nav, "|", text[:300].replace("\n", " / ")); expect(len(text) > 60, f"page {nav} shows something")
        page.keyboard.press("Escape"); page.wait_for_timeout(400)
    page.locator("#settings-btn").click(); page.wait_for_timeout(1500); d = page.get_by_role("dialog")
    def tab(name): d.get_by_role("tab", name=name, exact=True).or_(d.get_by_role("button", name=name, exact=True)).first.click()
    for name in ("Model", "Project", "Memory", "Capsules", "Machine", "Runtime"):
        tab(name); page.wait_for_timeout(8000 if name == "Capsules" else 2000)
        print("SETTINGS", name, "|", d.inner_text()[:900].replace("\n", " / "))
        if name == "Capsules": shot(page, "capsules")
    key = json.loads(page.evaluate("""async () => {
      const a = window.pywebview.api; const s = await a.desktop_settings();
      const r = await a.save_desktop_settings('model', s.revision, {provider: 'openai', model: 'gpt-4o', api_key: 'not-a-real-key'});
      return JSON.stringify([r.ok, JSON.stringify(await a.desktop_settings()).includes('not-a-real-key')]); }"""))
    expect(key == [True, False], f"a model key saves and is not shown again: {key}")
    d.get_by_role("button", name="Install Chromium").click()
    for _ in range(100):
        page.wait_for_timeout(3000); text = d.inner_text()
        if "started successfully" in text or "could not" in text or "failed" in text: break
    expect("started successfully" in text, "Chromium installs from inside the app"); page.keyboard.press("Escape")
    web = root / "page.html"; web.write_text("<title>Shop</title><h1>Cart</h1><p>Two items in your cart</p>", encoding="utf-8")
    site = f"target: {{adapter: browser, launch: '{web.as_uri()}'}}"
    run(page, "web.test.yaml", f"name: Web\n{site}\nsteps:\n  - assert: {{page_title_contains: Shop}}\n  - assert: {{text_visible: Two items in your cart}}\n", "pass")
    run(page, "web-fail.test.yaml", f"name: Web fail\n{site}\nsteps:\n  - assert: {{text_visible: Nothing like this, within: 1}}\n", "fail")
    run(page, "desk.test.yaml", "name: Desktop\ntarget: {adapter: desktop-gui, launch: charmap.exe}\nsteps:\n  - assert: {window_title_contains: Character Map}\n  - assert: {process_running: true}\n", "pass")
    shot(page, "runs")
t = time.time(); c._session(exe, folder, home, use); print("closed normally after", round(time.time() - t), "s")
sys.exit("WRONG: " + "; ".join(wrong) if wrong else 0)
