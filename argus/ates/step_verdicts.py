"""Which plain-language steps of a run a check confirmed, worked out from its evidence.

The evidence never says it in so many words: it lists the steps in order, how each
attempt ended, and what each check found. That is enough to sort the steps, also for
runs that were recorded before reports showed it.

The rules are those of ``argus/engine/verdicts.py`` and ``argus/engine/checks.py``. They
are written out here instead of imported, because a stored report is verified by making
it again byte by byte. So the rules and the words below belong to one report format.
Changing any of them needs a new renderer identity in ``reports.py``, and the old code
has to stay for the reports that were made with it.
"""
from __future__ import annotations

import re
from typing import Mapping, Optional, Sequence

from .core import EventType

RULES_VERSION = "argus-step-verdicts-v1"

PROVEN = "proven"
UNPROVEN = "unproven"
FAILED = "failed"
ERROR = "error"
NOT_RUN = "not_run"
NOT_CLASSIFIED = "not_classified"
RESULTS = (PROVEN, UNPROVEN, FAILED, ERROR, NOT_RUN, NOT_CLASSIFIED)

_SENTENCES = frozenset({"setup", "step", "teardown"})
# A Capsule run of a command-line test can be recorded as "custom-adapter".
_COMMAND_LINE = frozenset({"cli", "custom-adapter"})
# On the command line the title is the command itself, and a command that ended
# normally still counts as running: these checks hold whatever the command did.
_NEVER_PROOF = frozenset({"process_running", "window_title_contains", "page_title_contains"})
# Until 0.1.8 these two could also match the command, or Argus's own message about a
# program that it could not run.
_NOT_PROOF_BEFORE_0_1_9 = frozenset({"text_visible", "stderr_contains"})


def _checks_are_reliable(argus_version: object) -> bool:
    """True for 0.1.9 and later; an unknown version counts as an older one."""
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(.*)", str(argus_version or "").strip())
    if match is None:
        return False
    version = (int(match[1]), int(match[2]), int(match[3]))
    if not match[4] or match[4].startswith(("+", ".post")):
        return version >= (0, 1, 9)
    return version > (0, 1, 9)  # a development or test version comes before its number


def _result(attempt: Optional[str], checks: Sequence[str], proof: bool, teardown: bool) -> str:
    if attempt == "failed":
        return FAILED
    if attempt in ("error", "outcome_unknown"):
        return ERROR
    if attempt != "passed":
        return NOT_RUN
    if ERROR in checks:
        return ERROR
    if FAILED in checks:
        return FAILED
    if proof and all(check == "passed" for check in checks):
        return PROVEN
    # The built-in "close" and a sentence look the same here, and closing the
    # application is nothing that a check could confirm.
    return NOT_CLASSIFIED if teardown and not checks else UNPROVEN


def step_verdicts(run: Mapping[str, object], steps: Sequence[Mapping[str, object]],
                  events: Sequence) -> dict[str, object]:
    """Sort the plain-language steps of a run. Assertions are not listed themselves."""
    attempts: dict[object, str] = {}  # step -> how its last attempt ended
    checks: dict[object, list[tuple[object, str, str]]] = {}  # step -> (id, kind, result)
    for event in events:
        kind = event.envelope.event_type
        if kind in (EventType.STEP_ATTEMPT_STARTED, EventType.STEP_ATTEMPT_COMPLETED):
            record = event.payload.get("attempt")
            if isinstance(record, Mapping):
                attempts[record.get("step_id")] = str(record.get("status"))
                if kind is EventType.STEP_ATTEMPT_STARTED:
                    checks.pop(record.get("step_id"), None)
        elif kind is EventType.ASSERTION_EVALUATED:
            record = event.payload.get("assertion")
            if isinstance(record, Mapping):
                checks.setdefault(record.get("step_id"), []).append(
                    (record.get("assertion_id"), str(record.get("kind")), str(record.get("result"))))

    reliable = _checks_are_reliable(run.get("argus_version"))
    never = frozenset()
    if run.get("adapter_type") in _COMMAND_LINE:
        never = _NEVER_PROOF if reliable else _NEVER_PROOF | _NOT_PROOF_BEFORE_0_1_9

    entries: list[dict[str, object]] = []
    for index, step in enumerate(steps):
        if step.get("kind") not in _SENTENCES:
            continue
        attached: list[tuple[object, str, str]] = []
        for check in steps[index + 1:]:
            if check.get("kind") != "assert":
                break
            # A check that never got to a result was not reached, whatever ended it.
            attached.extend(checks.get(check.get("step_id")) or [(None, "", "not_reached")])
        entries.append({
            "step_id": step.get("step_id"),
            "position": index + 1,
            "kind": step.get("kind"),
            "result": _result(
                attempts.get(step.get("step_id")),
                [result for _, _, result in attached],
                any(kind and kind not in never for _, kind, _ in attached),
                step.get("kind") == "teardown",
            ),
            "assertion_ids": [str(check_id) for check_id, _, _ in attached if check_id is not None],
        })

    results = [entry["result"] for entry in entries]
    return {
        "rules": RULES_VERSION,
        "counts": {result: results.count(result) for result in RESULTS},
        "steps": entries,
        "note": None if reliable or not entries else (
            "This run was recorded by Argus 0.1.8 or earlier, or by an unknown version. Its checks "
            "could hold without saying anything about the application, so \"proven\" means only that "
            "a check after the step passed."
        ),
    }


def summary(verdicts: Mapping[str, object]) -> str:
    """The counts in one line, or an empty string for a run without plain-language steps."""
    counts = verdicts["counts"]
    if not verdicts["steps"]:
        return ""
    return ", ".join(
        f"{counts[result]} {result.replace('_', ' ')}"
        for result in RESULTS if counts[result] or result in (PROVEN, UNPROVEN)
    )


def notes(verdicts: Mapping[str, object]) -> list[str]:
    """What a reader has to know about these counts, one sentence or two each."""
    counts = verdicts["counts"]
    found = []
    if counts[UNPROVEN]:
        found.append("Unproven: no check confirmed the step, only the AI model says that it worked.")
    if counts[NOT_RUN]:
        found.append("Not run: the step was skipped, or the run ended before it was done.")
    if counts[NOT_CLASSIFIED]:
        found.append("Not classified: a teardown step without a check, such as closing the application.")
    if verdicts["note"]:
        found.append(str(verdicts["note"]))
    return found
