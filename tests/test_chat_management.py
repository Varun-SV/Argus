"""Project chat controls exercised through the desktop webview and real conversation store."""

from tests import test_gui_browser

desktop_browser = test_gui_browser.desktop_browser


def message_button(page, label, index=0, selector=".msg-user"):
    return page.locator(selector).nth(index).get_by_role("button", name=label, exact=True)


def test_copy_or_reuse_only_the_selected_text(desktop_browser):
    page, api, _ = desktop_browser
    seed(page, ["Alpha"])
    text = "Second line\nಕನ್ನಡ <test> & 100%"
    page.evaluate("""text => {
      Object.defineProperty(navigator, "clipboard", {configurable:true,
        value:{writeText: async text => {window.clip = text}}});
      sayIn(state.conv, text, {dialogue:true});
    }""", text)
    page.locator("#input").fill("still drafting")
    tools = page.locator(".message-tool")
    assert tools.count() == 10
    assert tools.evaluate_all("""buttons => buttons.every(button =>
      !button.innerText.trim() && button.querySelector("svg")?.getBoundingClientRect().width === 16
    )""")
    message_button(page, "Copy message").click()
    page.locator(".msg-user .copy-status").get_by_text("Copied").wait_for()
    assert message_button(page, "Copy message").locator("svg").count() == 1
    assert page.evaluate("window.clip") == "Message Alpha"
    message_button(page, "Copy message", 1, ".msg-argus").click()
    assert page.evaluate("window.clip") == text
    assert page.locator(".msg-argus").get_by_role("button", name="Edit message").count() == 0
    message_button(page, "Use in new chat", 1, ".msg-argus").click()
    assert page.locator("#input").input_value() == text
    assert page.evaluate("!state.conv.msgs.length") and not api._jobs
    page.get_by_role("button", name="Alpha", exact=True).click()
    assert page.locator("#input").input_value() == "still drafting"
    page.evaluate("""() => {
      navigator.clipboard.writeText = async () => { throw Error("WebView denied"); };
      document.execCommand = cmd => {
        window.fallbackText = document.activeElement.value;
        return cmd === 'copy';
      };
    }""")
    message_button(page, "Copy message", 1, ".msg-argus").click()
    assert page.evaluate("window.fallbackText") == text
    page.evaluate("document.execCommand = () => false")
    message_button(page, "Copy message").click()
    page.get_by_text("Copy failed.", exact=False).wait_for()
    assert page.locator("#input").input_value() == "still drafting"


def test_branch_prefix_persists_and_does_not_replay_work(desktop_browser):
    page, api, _ = desktop_browser
    seed(page, ["Parent"])
    page.evaluate("""() => {
      pushIn(state.conv, {role:'user',kind:'user',text:'Later question',dialogue:true});
      followupsIn(state.conv, [{review:true,label:'Start Roam',intent:I('roam',{target:'notepad.exe'})}]);
    }""")
    parent = page.evaluate("state.conv.id")
    message_button(page, "Branch from here", selector=".msg-argus").click()
    page.wait_for_function("id => state.conv.id !== id", arg=parent)
    child, original = api.load_conversations()
    assert original["id"] == parent and child["id"] != parent
    assert len(original["msgs"]) == 3
    assert [m["text"] for m in child["msgs"]] == ["Message Parent", "Reply for Parent"]
    assert not child["followups"] and not api._jobs
    assert all(m["id"].startswith(child["id"] + ":") for m in child["msgs"])
    page.reload()
    page.get_by_role("button", name="Branch of Parent", exact=True).click()
    assert page.get_by_text("Later question", exact=True).count() == 0
    page.get_by_role("button", name="Parent", exact=True).click()
    page.get_by_text("Later question", exact=True).wait_for()


def test_edit_branches_only_prior_context_and_requires_confirmation(desktop_browser, monkeypatch):
    from argus.config import ArgusConfig
    from tests.conftest import FakeProvider
    page, api, _ = desktop_browser
    fake = FakeProvider(['{"intent":"chat","args":{"reply":"Revised response"}}'])
    monkeypatch.setattr(ArgusConfig, "make_provider", lambda *a, **k: fake)
    seed(page, ["Original"])
    page.evaluate("""() => {
      state.conv.msgs.forEach(m => m.dialogue = true);
      pushIn(state.conv,{role:'user',kind:'user',text:'Old wording',dialogue:true});
      sayIn(state.conv,'Old answer',{dialogue:true});
    }""")
    page.locator("#input").fill("keep draft")
    message_button(page, "Edit message", 1).click()
    dialog = page.get_by_role("dialog")
    editor = dialog.get_by_role("textbox", name="Message", exact=True)
    assert editor.input_value() == "Old wording"
    submit = dialog.get_by_role("button", name="Save & send")
    editor.fill("/run")
    submit.click()
    dialog.get_by_text("Slash commands", exact=False).wait_for()
    assert not api._jobs and not fake.calls
    editor.fill("Reworded question")
    submit.click()
    page.get_by_text("Revised response", exact=True).wait_for()
    context = fake.calls[0]["user"]
    assert "Message Original" in context and "Old answer" not in context and "Old wording" not in context
    assert len(fake.calls) == 1 and page.locator("#input").input_value() == ""
    message_button(page, "Edit message", 1).click()
    editor.fill("Can you explore Notepad for a minute?")
    submit.click()
    page.get_by_role("button", name="Start Roam", exact=True).wait_for()
    assert not api._jobs
    page.get_by_role("button", name="Original", exact=True).click()
    page.get_by_text("Old answer", exact=True).wait_for()
    assert page.locator("#input").input_value() == "keep draft"
    page.evaluate("flushConversations()")
    assert len(api.load_conversations()) == 3


def test_failed_branch_never_leaves_parent_or_sends_edit(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    seed(page, ["Parent"])
    calls = []
    monkeypatch.setattr(api, "save_conversations", lambda *args: {"ok":False})
    monkeypatch.setattr(api, "interpret", lambda *args: calls.append(args))
    message_button(page, "Edit message").click()
    dialog = page.get_by_role("dialog")
    dialog.locator("textarea").fill("Revised")
    dialog.get_by_role("button", name="Save & send").click()
    dialog.get_by_text("Could not save", exact=False).wait_for()
    assert dialog.locator("textarea").input_value() == "Revised"
    dialog.get_by_role("button", name="Cancel").click()
    message_button(page, "Branch from here").click()
    dialog.get_by_text("Could not save", exact=False).wait_for()
    assert not calls and page.evaluate("state.conv.title") == "Parent"
    assert len(api.load_conversations()) == 1


def test_branch_protects_parent_and_existing_chats_at_capacity(desktop_browser):
    page, api, _ = desktop_browser
    seed(page, [str(i) for i in range(30)])
    message_button(page, "Branch from here").click()
    page.get_by_role("dialog").get_by_text("limit of 30", exact=False).wait_for()
    assert len(api.load_conversations()) == 30 and page.evaluate("state.conv.title") == "29"


def test_copy_run_and_prune_linked_summary_in_branch(desktop_browser):
    page, api, _ = desktop_browser
    page.set_default_timeout(9000)
    page.evaluate("""Object.defineProperty(navigator, 'clipboard', {
      configurable:true, value:{writeText: async text => {window.clip = text}}
    })""")
    page.get_by_role("button", name="Run smoke test", exact=True).first.click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='run' && m.snap.status==='pass')", timeout=25000)
    message_button(page, "Copy message", selector=".msg-argus").click()
    content = page.evaluate("window.clip")
    assert "2 passed" in content and "smoke.test.yaml" in content and "Run again" not in content
    page.evaluate("sayIn(state.conv, 'Keep this reply', {dialogue:true})")
    message_button(page, "Branch from here", 1, ".msg-argus").click()
    page.get_by_text("Test smoke.test.yaml · Passed", exact=True).wait_for()
    assert page.locator("#thread .card").count() == 0
    assert len(api.recent_runs()) == 1
    page.locator('[data-nav="history"]').click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Delete", exact=True).click()
    dialog.get_by_role("button", name="Delete result", exact=True).click()
    dialog.get_by_text("Result deleted.", exact=True).wait_for()
    page.locator("#workspace-close").click()
    page.get_by_text("This result was deleted from Run history.", exact=True).wait_for()
    page.get_by_text("Keep this reply", exact=True).wait_for()
    saved = api.load_conversations()
    assert len(saved) == 2 and not any("resultKey" in m or "snap" in m for c in saved for m in c["msgs"])


def seed(page, titles):
    page.set_default_timeout(5000)
    page.evaluate("""async names => {
      for (const title of names) {
        newChat();
        state.conv.title = title;
        pushIn(state.conv, {role: "user", kind: "user", text: "Message " + title});
        sayIn(state.conv, "Reply for " + title);
      }
      renderAll();
      return flushConversations();
    }""", titles)


def test_rename_and_confirm_delete_current_chat_survives_relaunch(desktop_browser):
    page, api, _ = desktop_browser
    seed(page, ["Keep", "First attempt"])
    current_id = page.evaluate("state.conv.id")
    dialog = page.get_by_role("dialog")
    page.get_by_role("button", name="Chat options for First attempt").click()
    dialog.get_by_label("Chat name").fill("Printer <QA>")
    dialog.get_by_role("button", name="Save name").click()
    dialog.wait_for(state="hidden")
    assert page.locator("#chat-title").inner_text() == "Printer <QA>"
    assert api.load_conversations()[0]["title"] == "Printer <QA>"
    page.get_by_role("button", name="Chat options for Printer <QA>").click()
    dialog.get_by_role("button", name="Delete chat").click()
    dialog.get_by_role("button", name="Cancel").click()
    assert len(api.load_conversations()) == 2
    page.keyboard.press("Escape")
    page.get_by_role("button", name="Chat options for Printer <QA>").click()
    dialog.get_by_role("button", name="Delete chat").click()
    dialog.get_by_role("button", name="Delete chat").click()
    dialog.wait_for(state="hidden")
    assert page.evaluate("state.conv.msgs.length") == 0
    assert page.evaluate("state.conv.id") != current_id
    assert not page.evaluate("id => [...nodeCache.keys()].some(k => k.startsWith(id + ':'))", current_id)
    assert [c["title"] for c in api.load_conversations()] == ["Keep"]
    page.reload()
    page.get_by_role("button", name="Keep", exact=True).click()
    page.get_by_text("Reply for Keep").wait_for()
    assert page.locator("#recents").get_by_text("Printer <QA>").count() == 0


def test_search_saved_messages_and_delete_outside_recent_list(desktop_browser):
    page, api, _ = desktop_browser
    seed(page, [f"Example {i}" for i in range(16)])
    assert page.locator(".recent").count() == 12
    page.get_by_role("button", name="Manage chats").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("searchbox").fill("REPLY for Example 0")
    assert dialog.locator(".workspace-list-row").count() == 1
    assert dialog.get_by_role("button", name="Clear chats").is_disabled()
    dialog.get_by_role("button", name="Delete", exact=True).click()
    dialog.get_by_role("button", name="Delete chat").click()
    dialog.get_by_text("No matching chats").wait_for()
    assert len(api.load_conversations()) == 15
    assert page.evaluate("state.conv.title") == "Example 15"
    assert all(c["title"] != "Example 0" for c in api.load_conversations())


def test_clear_chats_protects_pending_work_and_uses_reviewed_selection(desktop_browser):
    page, api, _ = desktop_browser
    seed(page, ["Watch", "Run", "Roam", "Thinking", "Pending", "Idle", "Current"])
    page.evaluate("""async () => {
      await state.pollDone;
      clearTimeout(state.pollTimer);
      const get = title => state.conversations.find(c => c.title === title);
      const add = (title, msg) => get(title).msgs.push({id: title, ...msg});
      add('Watch', {kind: 'watch', watch: {running:true}});
      add('Run', {kind: 'run', snap: {status:'queued'}});
      add('Roam', {kind: 'roam', snap: {running:true}});
      add('Thinking', {kind: 'thinking'});
      convPending.set(get('Pending'), 1);
    }""")
    page.get_by_role("button", name="Manage chats").click()
    dialog = page.get_by_role("dialog")
    assert dialog.get_by_role("button", name="Delete", exact=True, disabled=True).count() == 5
    dialog.get_by_role("button", name="Clear chats").click()
    dialog.get_by_role("heading", name="Delete 2 chats?").wait_for()
    page.evaluate("""() => convPending.delete(state.conversations.find(c => c.title === 'Pending'))""")
    dialog.get_by_role("button", name="Delete 2 chats").click()
    dialog.get_by_role("heading", name="Manage chats").wait_for()
    assert {c["title"] for c in api.load_conversations()} == {"Watch", "Run", "Roam", "Thinking", "Pending"}
    assert page.evaluate("state.conv.msgs.length") == 0


def test_clear_every_chat_including_hidden_history_and_reload(desktop_browser):
    page, api, _ = desktop_browser
    seed(page, [f"Chat {i}" for i in range(15)])
    page.get_by_role("button", name="Manage chats").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Clear chats").click()
    assert len(api.load_conversations()) == 15
    dialog.get_by_role("button", name="Delete 15 chats").click()
    dialog.get_by_text("No saved chats yet.").wait_for()
    assert api.load_conversations() == []
    assert page.evaluate("flushConversationsForClose()") == {"ok": True}
    page.reload()
    page.wait_for_function("document.activeElement === document.getElementById('input')")
    assert page.locator("#recents .recent").count() == 0
    assert api.load_conversations() == []


def test_delete_needs_new_confirmation_if_a_message_arrives(desktop_browser):
    page, api, _ = desktop_browser
    seed(page, ["Starting point"])
    page.get_by_role("button", name="Chat options for Starting point").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Delete chat").click()
    page.evaluate("() => { sayIn(state.conv, 'New status'); return flushConversations(); }")
    dialog.get_by_role("button", name="Delete chat").click()
    dialog.get_by_text("The chat list changed", exact=False).wait_for()
    assert api.load_conversations()[0]["msgs"][-1]["text"] == "New status"


def test_failed_delete_preserves_open_chat_and_retry_serializes_autosaves(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    seed(page, ["Survivor", "Delete me"])
    save = api.save_conversations
    monkeypatch.setattr(api, "save_conversations", lambda _: {"ok": False})
    page.get_by_role("button", name="Chat options for Delete me").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_role("button", name="Delete chat").click()
    dialog.get_by_role("button", name="Delete chat").click()
    dialog.get_by_text("Could not save chat changes", exact=False).wait_for()
    assert page.evaluate("state.conv.title") == "Delete me"
    assert len(api.load_conversations()) == 2
    monkeypatch.setattr(api, "save_conversations", save)
    page.evaluate("""() => {
      const real = window.pywebview.api;
      window.pywebview.api = new Proxy(real, {get: (api, k) => k === 'save_conversations' ? async chats => {
        if (!window.releaseSave) await new Promise(resolve => window.releaseSave = resolve);
        return api.save_conversations(chats);
      } : api[k]});
    }""")
    dialog.get_by_role("button", name="Delete chat").click()
    page.wait_for_function("!!window.releaseSave")
    assert page.evaluate("flushConversationsForClose()") == {"ok": False}
    page.evaluate("""() => {
      const keep = state.conversations.find(c => c.title === "Survivor");
      sayIn(keep, 'A late reply');
      flushConversations();
      window.releaseSave();
    }""")
    dialog.wait_for(state="hidden")
    page.evaluate("state.saveChain")
    saved = api.load_conversations()
    assert len(saved) == 1 and saved[0]["msgs"][-1]["text"] == "A late reply"
