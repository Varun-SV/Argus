"""Natural chat uses current conversation text. Actions always need a separate click."""
import json

import pytest

from argus.config import ArgusConfig
from argus.gui.app import ArgusAPI
from tests.conftest import FakeProvider
from tests.test_gui_browser import desktop_browser  # noqa: F401


@pytest.fixture
def chat_api(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    api = ArgusAPI(tmp_path)
    api.init_project()
    provider = FakeProvider([])
    monkeypatch.setattr(ArgusConfig, "make_provider", lambda *a, **k: provider)
    return api, provider


def test_chat_context_is_bounded_and_excludes_logs(chat_api):
    api, provider = chat_api
    provider.replies.append(json.dumps({"intent": "chat", "args": {"reply": "It was teal."}}))
    context = {"turns": [{"role": "user", "text": "oldest"}] +
               [{"role": "assistant", "text": "x" * 3000}] * 15 +
               [{"role": "user", "text": "Remember teal", "log": "NEVER_SEND"},
                {"role": "system", "text": "NEVER_SEND"}]}
    assert api.interpret("What color?", context)["args"]["reply"] == "It was teal."
    sent = provider.calls[0]["user"]
    assert "Remember teal" in sent and "NEVER_SEND" not in sent and "oldest" not in sent
    assert len(sent) < 13000


def test_conversational_actions_are_scoped_and_confirmed(chat_api):
    api, provider = chat_api
    first = api.interpret("Hey Argus, could you try out Notepad for a minute?", {})
    assert first["intent"] == "confirm"
    action = first["args"]["proposed"]
    assert action["args"]["target"] == "notepad.exe" and action["args"]["minutes"] == 1
    follow = api.interpret("Make it 30 seconds instead", {"proposal": action})
    assert follow["intent"] == "confirm"
    assert follow["args"]["proposed"]["args"]["minutes"] == 0.5
    assert follow["args"]["proposed"]["args"]["target"] == "notepad.exe"
    assert not api._jobs and not provider.calls


def test_clarify_target_and_prevent_cross_chat_fallback(chat_api):
    api, provider = chat_api
    api._last_target = "other.exe"
    response = api.interpret("Can you explore an app for me?", {})
    assert response["args"]["awaiting"] == "target"
    action = api.interpret("notepad.exe for 30 seconds", {"awaiting": "target"})
    assert action["args"]["proposed"]["args"]["minutes"] == .5
    assert api.interpret("Do it again", {})["intent"] == "chat"
    assert not api._jobs


SITE_REQUEST = "can you roam through cascadeai.in through a browser for 5 minutes?"
OLD_PROMPT = "Which app should I roam? Give me the command, file or URL, e.g. roam notepad.exe for 5 minutes."


@pytest.mark.parametrize("words, target, minutes", [
    (SITE_REQUEST, "https://cascadeai.in", 5),
    ("Please explore the website docs.example.org:8443/Intro?Q=a%20B#Here for 30 seconds in the browser",
     "https://docs.example.org:8443/Intro?Q=a%20B#Here", 0.5),
    ("Could you test go.dev using a web browser for a minute?", "https://go.dev", 1),
    ("Roam python.org for 2 minutes via browser", "https://python.org", 2),
    ("Can you roam example.org?", "https://example.org", None),
    ("Roam https://example.org/Help?Query=Yes? through the browser for 2 mins!",
     "https://example.org/Help?Query=Yes?", 2),
    ("Explore http://localhost:9000/a?", "http://localhost:9000/a?", None),
    ("Try out localhost:8000/demo in a browser for 2 minutes", "http://localhost:8000/demo", 2),
    ("Check out the URL https://example.org/MyPage?tag=a&lang=de", "https://example.org/MyPage?tag=a&lang=de", None),
])
def test_website_confirmation_uses_complete_address_without_provider(chat_api, words, target, minutes):
    api, provider = chat_api
    result = api.interpret(words, {})
    assert result["intent"] == "confirm"
    action = result["args"]["proposed"]
    assert action["intent"] == "roam"
    assert action["args"] == {"target": target, "adapter": "browser", "minutes": minutes, "memory": None}
    assert not provider.calls and not api._jobs


def test_browser_clarifications_keep_the_current_review_and_user_settings(chat_api):
    api, provider = chat_api
    result = api.interpret("example.org in a hyper-v capsule through a browser without memory for 3 mins?",
                           {"awaiting": "target"})
    expected = result["args"]["proposed"]
    assert expected["args"] == {"target": "https://example.org", "adapter": "browser", "minutes": 3,
                                "memory": False, "environment": "capsule", "capsule_provider": "hyperv"}
    for words in ["url", "yes", "through a browser"]:
        review = api.interpret(words, {"proposal": expected})
        assert review["intent"] == "confirm" and review["args"]["proposed"] == expected
    assert not provider.calls and not api._jobs


def test_routed_site_must_preserve_the_user_address():
    from argus.gui.assistant import intent, validate_intent

    target = "example.org/Case?Q=Original"
    text = "Roam through " + target + " in a browser for 5 minutes?"
    for value in [target, "https://" + target]:
        result = validate_intent(intent("roam", target=value, adapter="cli"), text, {})
        assert result["args"]["target"] == "https://" + target
        assert result["args"]["adapter"] == "browser"
        assert result["args"]["minutes"] == 5
    for value in ["https://wrong.example", "https://example.org/Case", "https://" + target.lower()]:
        assert validate_intent(intent("roam", target=value), text, {})["intent"] == "chat"


@pytest.mark.parametrize("address", ["https://a.example,b.example", "some words", "https://me@site.org",
                                     "notepad.exe", "https://[unterminated", "site.test:65536"])
def test_invalid_address_fails_before_a_browser_job_is_created(chat_api, address):
    api, provider = chat_api
    assert not api.start_roam(address, adapter="browser")["ok"]
    assert not api._jobs and not provider.calls


def test_legacy_target_clarifications_reparse_only_the_users_message(chat_api):
    api, provider = chat_api
    turns = [{"role": "user", "text": SITE_REQUEST}, {"role": "assistant", "text": OLD_PROMPT}]
    for answer, reply in (("url", "Did you mean https://wrong.example for 50 minutes?"),
                          ("yes", OLD_PROMPT), ("yes", OLD_PROMPT)):
        result = api.interpret(answer, {"turns": turns})
        assert result["intent"] == "confirm"
        assert result["args"]["proposed"]["args"] == {
            "target": "https://cascadeai.in", "adapter": "browser", "minutes": 5, "memory": None}
        turns += [{"role": "user", "text": answer}, {"role": "assistant", "text": reply}]
    assert not provider.calls and not api._jobs


@pytest.mark.parametrize("text", [
    "roam one.example and two.example through a browser", "roam https://user:pass@host.test via browser",
    "explore example.com:99999 in the browser", "roam through https://site.test in a browser if it is up",
    "roam through example.org for 3 minutes in a browser for 10 minutes",
    "roam through example.org via browser without memory with memory", "roam example.org for 0 minutes",
    "roam example.org through a browser, actually don't", "roam through notepad.exe through a browser",
    "roam example.org in a browser tomorrow", "roam a.test in the browser or b.test",
])
def test_malformed_or_ambiguous_browser_requests_do_not_offer_a_launch(chat_api, text):
    api, provider = chat_api
    assert api.interpret(text, {})["intent"] == "chat"
    assert not provider.calls and not api._jobs


def test_no_site_inherited_from_unrelated_or_truncated_messages(chat_api):
    api, provider = chat_api
    api._last_target = "https://other.example"
    ask = {"role": "assistant", "text": OLD_PROMPT}
    request = {"role": "user", "text": SITE_REQUEST}
    for context in (
        {}, {"turns": [request, ask], "dialogue_count": 0},
        {"turns": [request, ask, {"role": "user", "text": "never mind"}, ask]},
        {"turns": [request, {"role": "assistant", "text": "Nothing changed."}]},
        {"turns": [{"role": "user", "text": "roam example.org/".ljust(2000, "x")}, ask]},
        {"turns": [{"role": "user", "text": "Which site?"}, {"role": "assistant", "text": SITE_REQUEST}]},
    ):
        provider.replies.append('{"intent":"roam","args":{"target":"https://other.example"}}')
        assert api.interpret("yes", context)["intent"] == "chat"
    assert not api._jobs


def test_recovered_site_review_can_be_refined_and_cancelled(desktop_browser, monkeypatch):
    page, api, _ = desktop_browser
    provider = FakeProvider([])
    monkeypatch.setattr(ArgusConfig, "make_provider", lambda *args, **kwargs: provider)
    page.set_default_timeout(7000)
    page.evaluate("""([question, prompt]) => {
      pushIn(state.conv, {role:'user',kind:'user',text:question,dialogue:true});
      sayIn(state.conv, prompt, {dialogue:true});
    }""", [SITE_REQUEST, OLD_PROMPT])
    box = page.locator("#input")
    for text in ("url", "yes", "Make it 30 seconds instead"):
        box.fill(text)
        box.press("Enter")
        if text == "yes":
            page.get_by_text("Use the confirmation button below to start.").wait_for()
        page.locator("#followups.action-review").get_by_text(
            "30 seconds" if text.startswith("Make") else "5 minutes", exact=False).wait_for()
        assert page.evaluate("chatContext(state.conv).proposal.args.target") == "https://cascadeai.in"
        assert not provider.calls and not api._jobs
    page.get_by_role("button", name="Never mind", exact=True).click()
    page.get_by_text("Okay, nothing was changed.", exact=True).wait_for()
    assert page.locator("#followups.action-review").count() == 0
    assert not api._jobs


@pytest.mark.parametrize("text", ["Don't try out Notepad", "How do I explore notepad.exe?",
                                   "Run smoke later today", "I said don't run smoke",
                                   "If I ask, test notepad.exe", "Do not clear my history"])
def test_no_mutating_action_from_nonrequests(chat_api, text):
    api, provider = chat_api
    provider.replies.append('{"intent":"roam","args":{"target":"notepad.exe"}}')
    assert api.interpret(text, {})["intent"] == "chat"
    assert not api._jobs


def test_conversation_and_proposal_flow(desktop_browser, monkeypatch):
    page, api, project = desktop_browser
    provider = FakeProvider(['{"intent":"chat","args":{"reply":"I will remember teal."}}',
                             '{"intent":"chat","args":{"reply":"The color is teal."}}'])
    monkeypatch.setattr(ArgusConfig, "make_provider", lambda *a, **k: provider)
    page.set_default_timeout(8000)
    box = page.locator("#input")

    def ask(message):
        box.fill(message)
        box.press("Enter")

    ask("My favorite color is teal")
    page.get_by_text("I will remember teal.", exact=True).wait_for()
    ask("What was it?")
    page.get_by_text("The color is teal.", exact=True).wait_for()
    assert "My favorite color is teal" in provider.calls[-1]["user"]
    ask("Can you try out Notepad for a minute?")
    start = page.get_by_role("button", name="Start Roam", exact=True)
    start.wait_for()
    for hovered in (False, True):
        if hovered:
            start.hover()
        assert start.evaluate("""button => {
            const style = getComputedStyle(button);
            return style.color !== style.backgroundColor && style.backgroundColor !== 'rgba(0, 0, 0, 0)';
        }""")
    assert not api._jobs
    ask("Make it 30 seconds instead")
    page.locator(".action-review").last.get_by_text("30 seconds", exact=False).wait_for()
    page.get_by_role("button", name="Never mind", exact=True).click()
    assert not api._jobs
    ask("Please run my smoke test")
    assert not api._jobs
    page.get_by_role("button", name="Run test", exact=True).click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='run' && m.snap.status==='pass')", timeout=25000)
    assert len(api._jobs) == 1
    page.locator("#new-chat").click()
    provider.replies.append('{"intent":"chat","args":{"reply":"A fresh start."}}')
    ask("Hello again")
    page.get_by_text("A fresh start.", exact=True).wait_for()
    assert "teal" not in provider.calls[-1]["user"]


def test_delete_chat_keeps_legacy_roam_evidence_until_session_deleted(chat_api):
    from tests.test_run_history_management import session
    from argus.gui.history_cards import link_file
    api, _ = chat_api
    root = api._config().project_dir
    folder, key = session(root)
    path = folder / "session.json"
    data = json.loads(path.read_text(encoding="utf-8"))
    del data["ates_run_id"], data["execution_status"]
    path.write_text(json.dumps(data), encoding="utf-8")
    report = folder.relative_to(root).as_posix() + "/report.md"
    assert api.save_conversations([{"id": "old", "title": "private", "msgs": [
        {"kind": "roam", "snap": {"report": report, "target": "fake.exe", "key": key}}]}])["ok"]
    assert api.save_conversations([], True)["ok"]
    assert api.load_conversations() == []
    assert json.loads(link_file(api).read_text(encoding="utf-8")) == {folder.name: key}
    api = ArgusAPI(root)
    row = api.recent_runs()[0]
    assert row["evidence_key"] == key and api.evidence(key)["verified"]
    preview = api.preview_run_history(row["id"])
    assert api.delete_run_history(row["id"], preview["snapshot"])["evidence_keys"] == [key]
    assert not folder.exists() and not (root / ".argus/runs" / key).exists()
    assert json.loads(link_file(api).read_text(encoding="utf-8")) == {}


def test_delete_result_then_clear_sessions_from_chat(desktop_browser):
    from tests.test_run_history_management import session, scripted
    page, api, project = desktop_browser
    page.set_default_timeout(8000)
    box = page.locator("#input")
    dialog = page.get_by_role("dialog")
    page.get_by_role("button", name="Run smoke test", exact=True).first.click()
    page.wait_for_function("state.conv.msgs.some(m=>m.kind==='run' && m.snap.status==='pass')", timeout=25000)
    key = api.recent_runs()[0]["evidence_key"]
    assert key and api.evidence(key)["verified"]
    page.locator('[data-nav="history"]').click()

    def click(name):
        dialog.get_by_role("button", name=name, exact=True).click()

    click("Delete")
    dialog.get_by_text("This permanently deletes", exact=False).wait_for()
    click("Cancel")
    assert api.evidence(key)["verified"]
    click("Delete")
    click("Delete result")
    dialog.get_by_text("Result deleted.", exact=True).wait_for()
    assert not api.recent_runs() and not api._jobs and not api._results
    assert not (project / ".argus/runs" / key).exists()
    page.locator("#workspace-close").click()
    page.get_by_text("This result was deleted from Run history.", exact=True).wait_for()
    assert not any(m["kind"] == "run" for c in api.load_conversations() for m in c["msgs"])
    first, first_key = scripted(project)
    second, second_key = session(project)
    memory = project / ".argus/roam/memory/fake.memory.json"
    memory.parent.mkdir(parents=True, exist_ok=True)
    memory.write_text("keep", encoding="utf-8")
    box.fill("Could you clear my run history?")
    box.press("Enter")
    dialog.get_by_text("This permanently deletes 2 results", exact=False).wait_for()
    assert first.exists() and second.exists()
    click("Delete 2 results")
    dialog.get_by_text("2 results deleted.", exact=True).wait_for()
    assert not first.exists() and not second.exists()
    assert not any((project / ".argus/runs" / k).exists() for k in (first_key, second_key))
    assert memory.read_text(encoding="utf-8") == "keep"
    assert not ArgusAPI(project).recent_runs()
    assert any(m["kind"] == "user" for c in api.load_conversations() for m in c["msgs"])
