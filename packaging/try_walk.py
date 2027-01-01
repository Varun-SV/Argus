import sys, tempfile, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).parent))
import check_desktop_app as c
exe = Path(sys.argv[1]).resolve(); root = Path(tempfile.mkdtemp()).resolve()
folder = root / "start"; folder.mkdir(); home = root / "user"
(home/"AppData/Roaming").mkdir(parents=True); (home/"AppData/Local").mkdir()
def run(page, file, body):
    (home/"AppData/Local/Argus/My workspace/.argus"/file).write_text(body, encoding="utf-8")
    before = page.evaluate("state.conv.msgs.filter(m => m.kind === 'run').length")
    page.evaluate("f => runChip('Run ' + f, I('run', {tests: [f]}))", file)
    try:
        page.wait_for_function("n => { const r = state.conv.msgs.filter(m => m.kind === 'run'); return r.length > n && ['pass','fail','error','cancelled'].includes(r.at(-1).snap.status); }", arg=before, timeout=120000)
    except Exception as e: print("RUN", file, "no end", str(e)[:200])
    print("RUN", file, page.evaluate("JSON.stringify(state.conv.msgs.filter(m => m.kind === 'run').at(-1).snap)")[:1800])
def use(page):
    c._first_use(page)
    page.locator("#settings-btn").click(); d = page.get_by_role("dialog")
    d.get_by_role("tab", name="Runtime", exact=True).or_(d.get_by_role("button", name="Runtime", exact=True)).first.click()
    t = time.time(); d.get_by_role("button", name="Install Chromium").click()
    for _ in range(100):
        page.wait_for_timeout(3000); text = d.inner_text()
        if "started successfully" in text or "could not" in text or "failed" in text: break
    print("CHROMIUM", round(time.time() - t), "s |", text[:500].replace("\n", " / ")); page.keyboard.press("Escape")
    web = root / "page.html"; web.write_text("<title>Shop</title><h1>Cart</h1><p>Two items in your cart</p><button onclick=\"this.nextSibling.textContent='Paid'\">Pay</button><p></p>", encoding="utf-8")
    run(page, "web.test.yaml", f"name: Web\ntarget: {{adapter: browser, launch: '{web.as_uri()}'}}\nsteps:\n  - assert: {{page_title_contains: Shop}}\n  - assert: {{text_visible: Two items in your cart}}\n")
    run(page, "web-fail.test.yaml", f"name: Web fail\ntarget: {{adapter: browser, launch: '{web.as_uri()}'}}\nsteps:\n  - assert: {{text_visible: Nothing like this, within: 1}}\n")
    run(page, "desk.test.yaml", "name: Desktop\ntarget: {adapter: desktop-gui, launch: charmap.exe}\nsteps:\n  - assert: {window_title_contains: Character Map}\n  - assert: {process_running: true}\n")
c._session(exe, folder, home, use)
print("closed normally")
