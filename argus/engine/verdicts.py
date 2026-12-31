"""How far each plain-language step was confirmed, and what a run does about it.

The model that carries out a step also says whether it worked. That report is
not proof, so a step that rests on it alone is *unproven*. A step is *proven*
only when Argus itself evaluated the checks written directly after it, all of
them held, and at least one of them says something about what the target did.

This module has no imports from the rest of Argus: configuration, the runner
and every result view share it.
"""

from __future__ import annotations

import re
from typing import Callable, Iterable, Mapping, Optional, Sequence

PROVEN = "proven"
UNPROVEN = "unproven"
FAILED = "failed"
ERROR = "error"
VERDICTS = (PROVEN, UNPROVEN, FAILED, ERROR)

# strict: a run with an unproven step does not pass.
# report: the outcome is unchanged and the unproven steps are counted beside it.
POLICIES = ("strict", "report")
# The first minor version in which a project that has not chosen a policy is
# strict. Until then it gets ``report`` and a warning that names this version.
# New projects choose ``strict`` when they are created (see DEFAULT_CONFIG).
STRICT_FROM = (0, 2)


def check_policy(value: object) -> str:
    """Return a supported policy name; an unknown one is never read as lenient."""
    policy = value.strip().lower() if isinstance(value, str) else value
    if policy not in POLICIES:
        raise ValueError(f"verdicts.policy must be one of {', '.join(POLICIES)}, got: {value!r}")
    return policy


def default_policy(argus_version: str) -> str:
    """The policy of a project that has not chosen one, in this version of Argus."""
    version = re.match(r"(\d+)\.(\d+)", argus_version)
    if version and (int(version[1]), int(version[2])) >= STRICT_FROM:
        return "strict"
    return "report"  # also for a source tree without a version


def is_model_step(step) -> bool:
    """True for a sentence the model carries out; the built-in ``close`` is not one."""
    return step.kind != "assert" and not (step.kind == "teardown" and step.text == "close")


def checks_after(steps: Sequence, index: int) -> range:
    """Positions of the checks written directly after ``steps[index]``."""
    end = index + 1
    while end < len(steps) and steps[end].kind == "assert":
        end += 1
    return range(index + 1, end)


def classify_steps(steps: Sequence, results: Sequence,
                   can_prove: Callable[[object], bool] = lambda check: True) -> None:
    """Set ``verdict`` on the result of every sentence that ran.

    ``results`` holds one result per step, in order, and may stop early.
    ``can_prove`` tells which checks count as proof when they hold.
    """
    for index, result in enumerate(results):
        if is_model_step(steps[index]):
            attached = checks_after(steps, index)
            result.verdict = _verdict(
                result.status,
                [results[i].status if i < len(results) else "skipped" for i in attached],
                any(can_prove(steps[i]) for i in attached),
            )


def _verdict(status: str, checks: Sequence[str], proof: bool) -> Optional[str]:
    if status == "fail":
        return FAILED
    if status == "error":
        return ERROR
    if status != "pass":
        return None  # it never ran, so there is nothing to confirm
    if "error" in checks:
        return ERROR
    if "fail" in checks:
        return FAILED
    if proof and all(check == "pass" for check in checks):
        return PROVEN
    return UNPROVEN


def count_verdicts(steps: Iterable[Mapping]) -> dict:
    """Count saved step verdicts; empty for runs without any, such as older ones."""
    seen = [step.get("verdict") for step in steps]
    if not any(verdict in VERDICTS for verdict in seen):
        return {}
    return {verdict: seen.count(verdict) for verdict in VERDICTS}


def describe_verdicts(counts: Mapping[str, int]) -> str:
    return " · ".join(f"{counts[verdict]} {verdict}" for verdict in VERDICTS) if counts else ""


def unproven_note(counts: Mapping[str, int]) -> str:
    """One sentence for a person, or an empty string when nothing is unproven."""
    count = counts.get(UNPROVEN, 0)
    if not count:
        return ""
    total = sum(counts.values())
    return (f"{count} of {total} plain-language steps unproven: only the model says "
            f"{'it' if count == 1 else 'they'} worked. Directly after each one, add an assert on what it should have changed.")


def pass_warning(counts: Mapping[str, int], policy_chosen: bool) -> str:
    """What to say beside a pass with unproven steps, or an empty string."""
    note = unproven_note(counts)
    if not note or policy_chosen:
        return note
    strict_from = ".".join(str(part) for part in STRICT_FROM) + ".0"
    return (f"{note} From Argus {strict_from}, a run like this will not pass. Set verdicts.policy "
            "in .argus/config.yaml to strict to start now, or to report to keep today's behavior.")
