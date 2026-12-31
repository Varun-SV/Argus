"""Desktop conversation helpers. No model-selected action runs here."""
from __future__ import annotations

import re

from argus.gui import assistant as router

_LEAD = re.compile(
    r"^(?:(?:hey|hi|hello)[, ]+)?(?:argus[, ]+)?"
    r"(?:(?:can|could|would|will) you |i(?:['’]d like| want) you to )?(?:please )?", re.I)
_TARGET = re.compile(r'(?:notepad|[\w.-]+\.exe|https?://[^\s"<>]+|"[^"\n]+\.exe")', re.I)
_EXPLORE = re.compile(
    r"(?:roam|explore|test|try out|check out|look around|take a look at|"
    r"do (?:a |some )?exploratory testing (?:of|on)|look for bugs in|find bugs in)\s+(.+)", re.I)
_NAVIGATION = {
    "knowledge_map": (r"(?:(?:open|show|view|display) (?:me )?(?:my |the |project )?"
                      r"(?:knowledge(?: map| graph| tree)?|memory (?:tree|graph|map))|"
                      r"(?:(?:show|tell) me )?what (?:have you|you have|you['’]ve) (?:learned|learnt)"
                      r"(?: so far| over time| about this project)?)"),
    "capsules": r"(?:check|open|show|diagnose|set up) (?:my |the )?(?:capsules?|hyper-?v)(?: settings| setup| readiness)?",
    "ollama": r"(?:open|show|manage|list|view) (?:me )?(?:my |the )?(?:local |ollama )models",
    "tests": r"(?:open|show|list|see|view) (?:me )?(?:all )?(?:my |our |the )?(?:saved |project )?tests",
    "settings": r"(?:show|open|change) (?:my |the )?(?:project )?settings",
    "models": r"(?:show|open|change) (?:my |the )?model(?: settings)?",
    "history": r"(?:open|show|view|list) (?:me )?(?:my |the |all )?(?:(?:run|session|test) history|past runs|recent runs)",
    "chats": r"(?:open|manage|show|view|search) (?:me )?(?:my |the |all )?(?:chats|conversations|chat history)",
    "clear_chats": r"(?:delete|clear|remove) (?:all )?(?:(?:of )?my |the )?(?:chats|conversations|chat history)",
    "delete_chat": r"(?:delete|remove|clear) (?:this |the current )(?:chat|conversation)",
    "clear_history": r"(?:clear|delete|remove) (?:all )?(?:my |the )?(?:(?:run|session|test) history|runs|sessions)",
}


def recent_text(chat: dict) -> list:
    """Allow only a bounded set of conversation text, never serialized UI cards."""
    turns = chat.get("turns")
    if not isinstance(turns, list):
        return []
    items, room = [], 8000
    for turn in reversed(turns[-12:]):
        if not isinstance(turn, dict) or turn.get("role") not in ("user", "assistant"):
            continue
        text = turn.get("text")
        if not isinstance(text, str) or not text.strip() or text.startswith("/"):
            continue
        text = text[:min(room, 2000)]
        items.append({"role": turn["role"], "text": text})
        room -= len(text)
        if not room:
            break
    return list(reversed(items))


def _reply(text, **options):
    return router.intent("chat", reply=text, **options)


def _target_question():
    return _reply("Which app or website should I explore? You can give me an executable or URL "
                  "and a duration, like “notepad.exe for 30 seconds”.", awaiting="target")


def _repetition(action, tests, *, minutes=None):
    """Rebuild a proposal from typed fields only. Never dispatch arbitrary cached data."""
    if not isinstance(action, dict) or not isinstance(action.get("args"), dict):
        return None
    args = action["args"]
    if action.get("intent") == "run" and minutes is None:
        files = args.get("tests")
        if not isinstance(files, list) or not files or any(f not in {t["file"] for t in tests} for f in files):
            return None
        result = router.intent("run", tests=files)
        if isinstance(args.get("retain"), bool):
            result["args"]["retain"] = args["retain"]
    elif action.get("intent") == "roam":
        target = args.get("target")
        if not isinstance(target, str) or not target.strip() or "\n" in target:
            return None
        adapter = args.get("adapter")
        if adapter not in router.ADAPTERS:
            return None
        duration = minutes if minutes is not None else args.get("minutes")
        if duration is not None and router._minutes(duration) is None:
            return None
        result = router.intent("roam", target=target, adapter=adapter, minutes=duration,
                               memory=args.get("memory") if isinstance(args.get("memory"), bool) else None)
    else:
        return None
    if args.get("environment") is not None:
        if args["environment"] not in router.ENVIRONMENTS:
            return None
        result["args"]["environment"] = args["environment"]
    if args.get("capsule_provider") in router.CAPSULE_PROVIDERS:
        result["args"]["capsule_provider"] = args["capsule_provider"]
    return result


_WEB_REPLY = re.compile(r"(?:(?:the |a )?(?:url|website|site|browser)|(?:in|through|via) (?:a |the )?browser)", re.I)
_YES = re.compile(r"yes|ok(?:ay)?|do it|go ahead|confirm", re.I)


def _website_followup(plain, chat, tests):
    """A short clarification can re-offer a review, never authorize a launch."""
    if not (_WEB_REPLY.fullmatch(plain) or _YES.fullmatch(plain)):
        return None
    if chat.get("proposal"):
        action = _repetition(chat["proposal"], tests)
        if action and action["intent"] == "roam" and action["args"]["adapter"] == "browser":
            return action
        return None
    # Older chats could include a target prompt followed by "url" and "yes"
    # without a real proposal. Only reconsider the contiguous question/answer
    # pairs in this chat. The address must come from the user's original words.
    turns = chat.get("turns")
    if not isinstance(turns, list):
        return None
    limit = chat.get("dialogue_count", len(turns))
    if not isinstance(limit, int):
        return None
    for n in range(2, min(limit, len(turns), 6) + 1, 2):
        user, reply = turns[-n], turns[1-n]
        if (not isinstance(user, dict) or user.get("role") != "user"
                or not isinstance(reply, dict) or reply.get("role") != "assistant"):
            return None
        source, response = user.get("text"), reply.get("text")
        if not isinstance(source, str) or len(source) >= 2000 or not isinstance(response, str):
            return None
        short = source.strip().rstrip(".!?")
        if _WEB_REPLY.fullmatch(short) or _YES.fullmatch(short):
            continue
        if not response.startswith("Which app should I roam?") and chat.get("awaiting") != "target":
            return None
        request = _EXPLORE.fullmatch(_LEAD.sub("", source.strip(), count=1))
        if request:
            parsed = router.split_roam_request("roam " + request[1])
            if parsed and not parsed.problem and re.match(r"https?://", parsed.target, re.I):
                return router.validate_intent(router.intent("roam", target=parsed.target),
                                              "roam " + request[1], {"tests": tests})
        return None
    return None


def local_request(text: str, chat: dict, tests: list):
    """Resolve common complete requests even when the model is offline."""
    words = _LEAD.sub("", text.strip(), count=1)
    plain = re.sub(r"(?:,? please)?[.?!]?$", "", words, flags=re.I).strip()
    website = _website_followup(plain, chat, tests)
    if website:
        return website
    for panel, pattern in _NAVIGATION.items():
        if re.fullmatch(pattern, plain, re.I):
            return router.intent("workspace", panel=panel)
    if re.fullmatch(r"(?:clear|delete|remove) (?:all |my |the )?history", plain, re.I):
        return _reply("Do you mean your chats or your test and Roam results?", choices="history")
    if re.fullmatch(r"(?:clear|delete|remove) (?:the |my )?(?:last|latest|this) (?:run|session|roam)", plain, re.I):
        return router.intent("workspace", panel="delete_latest")
    if re.fullmatch(r"(?:do|try|run|test|explore|roam) (?:it|that|the same(?: test| app)?) again|"
                    r"(?:run|roam|try) again|rerun (?:it|that|the last test)", plain, re.I):
        again = _repetition(chat.get("proposal") or chat.get("last_action"), tests)
        return again or _reply("Which test or app should I repeat? I don't have a previous action in this chat.")
    change = re.fullmatch(r"(?:(?:make (?:it|that)|(?:run|try|explore|roam) it for|for|just) )?"
                          r"(\d+(?:\.\d+)?\s*(?:seconds?|secs?|minutes?|mins?|hours?|hrs?))(?: instead)?", plain, re.I)
    if change and (chat.get("proposal") or chat.get("last_action")):
        mod = router.split_roam_request("roam it for " + change[1])
        duration = mod.modifiers.get("minutes")
        if not duration:
            return _reply("Choose a duration greater than zero and up to 240 minutes.")
        return (_repetition(chat.get("proposal") or chat.get("last_action"), tests, minutes=duration)
                or _target_question())
    if re.fullmatch(r"(?:roam|explore|test|try out|check out)(?: (?:an?|my|this|the) "
                    r"(?:app|application|website|site|program))?(?: for me)?", plain, re.I):
        return _target_question()
    named = re.fullmatch(r"(?:run|rerun|execute|try|start) (?:(?:the|my) )?(.+)", plain, re.I)
    if named:
        name = re.sub(r" tests?$", "", named[1], flags=re.I)
        exact = [t["file"] for t in tests if any(
            str(v).casefold() in {named[1].casefold(), name.casefold()}
            for v in (t["file"], router._test_stem(t["file"]), t["name"]))]
        if len(exact) == 1 and not re.search(r"\b(?:except|unless|without|but|not|later|instead|or)\b", name, re.I):
            return router.intent("run", tests=exact)
        if len(exact) > 1:
            return _reply("Several tests match. Which one should I run? " + ", ".join(exact))
    # Preserve URL punctuation. Only the complete, explicit target is ever offered.
    explore = _EXPLORE.fullmatch(words)
    if explore or chat.get("awaiting") == "target":
        candidate = explore[1] if explore else words
        if re.match(r'^(?:notepad|[\w.-]+\.exe|"[^"]+\.exe")(?=\s|,|[.?!]?$)', candidate, re.I):
            candidate = re.sub(r"(?:,? please)?[.?!]?$", "", candidate, flags=re.I)
        parsed = router.split_roam_request("roam " + candidate)
        if parsed and parsed.problem and not parsed.target:
            return _reply(parsed.problem, awaiting="target")
        if parsed and _TARGET.fullmatch(parsed.target):
            target = parsed.target
            if target.casefold() == "notepad":
                target = "notepad.exe"
                candidate = re.sub(r'^notepad\b', target, candidate, count=1, flags=re.I)
            return router.validate_intent(router.intent("roam", target=target), "roam " + candidate, {"tests": tests})
        if chat.get("awaiting") == "target" and (_WEB_REPLY.fullmatch(plain) or _YES.fullmatch(plain)):
            return _reply("Paste the website address you want me to explore.", awaiting="target")
    return None
