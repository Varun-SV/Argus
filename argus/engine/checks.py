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

# Short at first, because most applications are nearly ready.
_POLL_S = (0.1, 0.2, 0.3, 0.5)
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
# What an adapter's observations never contain, by the adapter names tests use.
# An adapter that is not listed here is not restricted.
_NEVER_OBSERVED = {
    ("cli", "terminal", "shell"): {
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


def evaluate(step: AssertStep, obs: Observation) -> tuple[bool, str]:
    """Evaluate one check against one observation: (holds, what was seen)."""
    needle = str(step.expected).lower()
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
) -> CheckOutcome:
    """Look until the check holds, its limit ends, or nothing can change any more.

    The first and the last look take a screenshot; the ones between do not.
    """
    within = DEFAULT_WITHIN_S if step.within is None else step.within
    started = _now()
    looks = 0
    previous: Optional[Observation] = None
    last_look = within <= 0
    interrupted: Optional[str] = None
    while True:
        obs = adapter.observe(include_screenshot=last_look or looks == 0)
        looks += 1
        ok, actual = evaluate(step, obs)
        waited = _now() - started
        if ok or last_look:
            return CheckOutcome(ok, actual, obs, waited, None if ok else interrupted)
        if _finished(previous, obs):
            return CheckOutcome(False, actual, obs, waited)
        previous = obs
        remaining = within - waited
        if remaining > 0 and budget:
            interrupted = budget.exhausted()
        if remaining <= 0 or interrupted:
            last_look = True
            continue
        _sleep(min(_POLL_S[min(looks, len(_POLL_S)) - 1], remaining))
        last_look = _now() - started >= within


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
