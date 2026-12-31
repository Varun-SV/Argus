"""Checks that Argus evaluates itself, without a model.

A check waits: it is evaluated again and again until it holds or its time limit
ends. Checks that could never tell a right result from a wrong one are found
before the target is launched.
"""

from __future__ import annotations

import time
from dataclasses import dataclass
from typing import Optional

from argus.adapters.base import Adapter, Observation
from argus.engine.spec import DEFAULT_WITHIN_S, AssertStep
from argus.tokens import Budget

# Short at first, because most applications are nearly ready. A long wait looks
# less often, since every look is written to the evidence.
_POLL_S = (0.1, 0.2, 0.3, 0.5)
_POLL_SHARE = 0.05  # of the time waited so far
_POLL_MAX_S = 2.0  # Stop and the budget are noticed between two looks
_now = time.monotonic
_sleep = time.sleep

_TEXT_KINDS = frozenset({
    "text_visible", "window_title_contains", "dialog_open", "stdout_contains",
    "stderr_contains", "url_contains", "page_title_contains",
})

_NO_OUTPUT = {
    "stdout_contains": "reads no program output",
    "stderr_contains": "reads no program output",
    "exit_code_is": "reads no exit code",
}
_NO_URL = {"url_contains": "reads no web address"}
_CLI_NAMES = ("cli", "terminal", "shell")
_PRINTED_TEXT = frozenset({"text_visible", "stdout_contains", "stderr_contains"})
# On the command line the window title is the command itself, and a command that
# ended normally still counts as running. Those checks keep their result, but they
# hold whatever the command did, so they prove nothing.
_NO_PROOF_ON_CLI = frozenset({"window_title_contains", "page_title_contains", "process_running"})
# What an adapter's observations never contain, by the adapter names tests use.
# An adapter that is not listed here is not restricted.
_NEVER_OBSERVED = {
    _CLI_NAMES: {
        "element_exists": "reads no interface elements",
        "dialog_open": "reads no dialogs",
        **_NO_URL,
    },
    ("browser", "web", "playwright"): {"dialog_open": "reads no dialogs", **_NO_OUTPUT},
    ("desktop-gui", "desktop", "gui"): {**_NO_OUTPUT, **_NO_URL},
    ("linux-gui", "linux_gui", "x11"): {
        "element_exists": "reads no interface elements",
        "dialog_open": "reads no dialogs",
        **_NO_OUTPUT,
        **_NO_URL,
    },
}


@dataclass(frozen=True)
class CheckOutcome:
    ok: bool
    actual: str
    observation: Observation
    waited_s: float
    interrupted: Optional[str] = None  # why waiting stopped before the check's own limit


def _is_cli(adapter_type: str) -> bool:
    return str(adapter_type or "").lower().strip() in _CLI_NAMES


def can_prove(step: AssertStep, adapter_type: str) -> bool:
    """Whether this check, when it holds, says anything about what the target did."""
    return not (_is_cli(adapter_type) and step.assertion in _NO_PROOF_ON_CLI)


def evaluate(step: AssertStep, obs: Observation, adapter_type: str = "") -> tuple[bool, str]:
    """Evaluate one check against one observation: (holds, what was seen)."""
    needle = str(step.expected).lower()
    if _is_cli(adapter_type):
        # Only what the command printed counts as text. The title repeats the command,
        # and so does the message Argus puts in stderr when it could not run it.
        if not obs.process_alive and step.assertion in _PRINTED_TEXT:
            return False, f"the command did not finish: {(obs.stderr or '').strip()[:120]}"
        if step.assertion == "text_visible":
            ok = needle in (obs.stdout or "").lower() or needle in (obs.stderr or "").lower()
            return ok, "text found" if ok else "text not found in the program output"
    if step.assertion == "text_visible":
        ok = obs.find_text(str(step.expected))
        return ok, "text found" if ok else f'text not found in window "{obs.window_title}"'
    if step.assertion == "window_title_contains":
        return needle in obs.window_title.lower(), f'window title is "{obs.window_title}"'
    if step.assertion == "element_exists":
        want = step.expected if isinstance(step.expected, dict) else {"name": step.expected}
        name = str(want.get("name") or "").lower()
        control_type = str(want.get("control_type") or "").lower()
        ok = any(
            (not name or name in el.name.lower())
            and (not control_type or control_type == el.control_type.lower())
            for el in obs.elements
        )
        return ok, "element found" if ok else "no matching element in UI tree"
    if step.assertion == "process_running":
        return (obs.process_alive == bool(step.expected),
                "process alive" if obs.process_alive else (obs.error or "process exited"))
    if step.assertion == "dialog_open":
        return (any(needle in dialog.lower() for dialog in obs.dialogs),
                f"open dialogs: {', '.join(obs.dialogs) or 'none'}")
    if step.assertion == "stdout_contains":
        return (needle in (obs.stdout or "").lower(),
                f"stdout: {(obs.stdout or '').strip()[:120]!r}")
    if step.assertion == "stderr_contains":
        return (needle in (obs.stderr or "").lower(),
                f"stderr: {(obs.stderr or '').strip()[:120]!r}")
    if step.assertion == "exit_code_is":
        return obs.exit_code == int(step.expected), f"exit code: {obs.exit_code}"
    if step.assertion == "url_contains":
        return needle in (obs.url or "").lower(), f"url: {obs.url!r}"
    if step.assertion == "page_title_contains":
        return needle in obs.window_title.lower(), f'page title: "{obs.window_title}"'
    raise ValueError(f"unknown assertion {step.assertion!r}")


def wait_for_check(
    step: AssertStep,
    adapter: Adapter,
    budget: Optional[Budget] = None,
    adapter_type: Optional[str] = None,
) -> CheckOutcome:
    """Look until the check holds, its limit ends, or nothing can change any more.

    The first and the last look take a screenshot; the ones between do not. When the
    budget ends during one of those, one more look takes the picture. The
    caller checks the budget before the first look. After it, a look counts only
    while the budget lasts, so a run that was stopped or ran out of time while a
    check waited can't pass because the condition came true a moment later.
    ``adapter_type`` is the name the test uses, when ``adapter`` reports another.
    """
    if adapter_type is None:
        adapter_type = getattr(adapter, "type_name", "")
    within = DEFAULT_WITHIN_S if step.within is None else step.within
    started = _now()
    previous: Optional[Observation] = None
    looks = 0
    while True:
        first = previous is None
        interrupted = budget.exhausted() if budget and not first else None
        last = bool(interrupted) or _now() - started >= within
        obs = adapter.observe(include_screenshot=first or last)
        ok, actual = evaluate(step, obs, adapter_type)
        waited = _now() - started
        if budget and not first and not interrupted:
            interrupted = budget.exhausted()  # it may have ended during the look
            if interrupted and not last:
                obs, actual = _last_picture(step, adapter, adapter_type, obs, actual)
        if interrupted:
            return CheckOutcome(False, actual, obs, waited, interrupted)
        if ok or last or _finished(previous, obs):
            return CheckOutcome(ok, actual, obs, waited)
        previous = obs
        looks += 1
        pause = max(_POLL_S[min(looks, len(_POLL_S)) - 1], waited * _POLL_SHARE)
        _sleep(max(0.0, min(pause, _POLL_MAX_S, within - waited)))


def _last_picture(
    step: AssertStep, adapter: Adapter, adapter_type: str, obs: Observation, actual: str
) -> tuple[Observation, str]:
    """Look once more, with a screenshot, when the budget ended during a look without one.

    The report keeps this picture as evidence of where the run stopped. If the target is
    already gone, what the look before it saw is all there is.
    """
    try:
        final = adapter.observe(include_screenshot=True)
        return final, evaluate(step, final, adapter_type)[1]
    except Exception:
        return obs, actual


def _finished(previous: Optional[Observation], obs: Observation) -> bool:
    """A command that ended and printed nothing new between two looks stays as it is."""
    return (
        previous is not None
        and obs.exit_code is not None
        and (previous.exit_code, previous.stdout, previous.stderr)
        == (obs.exit_code, obs.stdout, obs.stderr)
    )


def unusable_reason(step: AssertStep, adapter_type: str) -> Optional[str]:
    """Why this check could never be a real check with this adapter, or None."""
    reason = _cannot_decide(step)
    if reason:
        return reason
    name = str(adapter_type or "").lower().strip()
    for names, never in _NEVER_OBSERVED.items():
        if name in names and step.assertion in never:
            return f"the {name} adapter {never[step.assertion]}, so this can never hold"
    return None


def _cannot_decide(step: AssertStep) -> Optional[str]:
    expected = step.expected
    if step.assertion in _TEXT_KINDS:
        if isinstance(expected, (dict, list)):
            return "it needs one text to look for"
        if expected is None or not str(expected).strip():
            return "it has no text to look for, so it says nothing about the app"
    elif step.assertion == "element_exists":
        want = expected if isinstance(expected, dict) else {"name": expected}
        unknown = sorted(str(key) for key in set(want) - {"name", "control_type"})
        if unknown:
            return f"it can't check {', '.join(unknown)}; only name and control_type are supported"
        if not any(str(want.get(key) or "").strip() for key in ("name", "control_type")):
            return "it names no element, so any element would do"
    elif step.assertion == "process_running":
        if not isinstance(expected, bool):
            return "it needs true or false, without quotes"
    elif step.assertion == "exit_code_is":
        try:
            if isinstance(expected, (bool, float)):
                raise ValueError
            int(expected)
        except (TypeError, ValueError):
            return "it needs a whole number"
    return None


def unusable_checks(steps, adapter_type: str) -> list[str]:
    """One line for every check in ``steps`` that could never be a real check."""
    problems = []
    for index, step in enumerate(steps):
        if isinstance(step, AssertStep):
            reason = unusable_reason(step, adapter_type)
            if reason:
                problems.append(f"step {index + 1} ({step.describe()}): {reason}")
    return problems
