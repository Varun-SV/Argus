"""Translate the desktop test form into the engine's existing test format."""

from __future__ import annotations

import json
import math
import os
import re
import shlex
import subprocess
from urllib.parse import urlsplit

import yaml

from argus.engine.checks import unusable_checks
from argus.engine.spec import ASSERTION_KINDS, AssertStep, NLStep, SpecError, parse_spec

# The names a test file may use for each type in the form, the form's own name first.
ADAPTER_NAMES = {
    "cli": ("cli", "terminal", "shell"),
    "browser": ("browser", "web", "playwright"),
    "desktop-gui": ("desktop-gui", "desktop", "gui", "linux-gui", "linux_gui", "x11"),
}
PHASES = ("setup", "steps", "teardown")
# What a drafted test holds where the model did not know the value, such as
# "[EXPECTED TEXT]". An expected value has to be nothing else: an app may print
# "[TODO] milk". An instruction can hold one anywhere, and so can a launch target if it
# says what is missing, such as "[INSERT PATH]": a command may pass "[TODO]" on.
_PLACEHOLDER = re.compile(r"\[(?:EXPECTED|TODO|REPLACE|INSERT)(?:[ _:-][^\]]*)?\]", re.IGNORECASE)
_TARGET_PLACEHOLDER = re.compile(r"\[(?:EXPECTED|TODO|REPLACE|INSERT)[ _:-][^\]]*\]", re.IGNORECASE)


def form_adapter(name) -> str:
    """The test type the form shows for an adapter name; an unknown name stays as it is."""
    name = str(name or "desktop-gui").lower().strip()
    return next((form for form, names in ADAPTER_NAMES.items() if name in names), name)


def _is_placeholder(value) -> bool:
    if isinstance(value, dict):
        return any(_is_placeholder(item) for item in value.values())
    return isinstance(value, str) and _PLACEHOLDER.fullmatch(value.strip()) is not None


def validate_target(adapter: str, target: str) -> None:
    if adapter not in ADAPTER_NAMES or not target or "\x00" in target or len(target) > 4096:
        raise SpecError("Choose a test type and enter its launch target.")
    if _TARGET_PLACEHOLDER.search(target):
        raise SpecError("Enter a concrete launch target without placeholders.")
    if adapter == "browser":
        url = urlsplit(target)
        if url.scheme not in {"http", "https", "file"} or (url.scheme != "file" and not url.hostname):
            raise SpecError("Enter a complete website URL starting with https:// or http://.")
        if url.username or url.password:
            raise SpecError("Use a website URL without embedded credentials.")


def _form_value(assertion: str, value):
    """An expected value as the form holds it. The engine compares text, so a number
    or a date written without quotes means the same as its text."""
    if isinstance(value, dict):
        return {str(key): "" if item is None else str(item) for key, item in value.items()}
    if value is None or (assertion in ("process_running", "exit_code_is") and isinstance(value, (bool, int))):
        return value
    if isinstance(value, bool):
        return "true" if value else "false"  # as YAML writes it
    return str(value)


def _row(phase: str, step) -> dict:
    if not isinstance(step, dict):
        return dict(phase=phase, kind="instruction", value=str(step))
    body = step["assert"]
    assertion, value = next((key, item) for key, item in body.items() if key != "within")
    return dict(phase=phase, kind="assert", assertion=assertion, value=_form_value(assertion, value),
                within=body.get("within"))


def _rows(data: dict) -> list:
    """(form row, step as written) for every step of a parsed test file."""
    return [(_row(phase, step), step) for phase in PHASES for step in data.get(phase) or ()]


def _split_launch(adapter: str, launch: str) -> tuple[str, list]:
    """The launch target and its arguments as separate form fields.

    Only canonical, losslessly reversible executable launches are split. Hand-written
    commands, quoting, empty arguments and relative targets stay as one text."""
    if adapter in {"desktop-gui", "cli"}:
        from argus.adapters.cli_adapter import _split_cli_command
        try:
            argv = _split_cli_command(launch)
            if (len(argv) > 1 and os.path.isabs(argv[0])
                    and all(arg and "\n" not in arg and "\r" not in arg for arg in argv)
                    and launch_target(adapter, argv[0], argv[1:]) == launch):
                return argv[0], argv[1:]
        except (ValueError, SpecError):
            pass
    return launch, []


def editor_view(data: dict) -> dict:
    target = data.get("target") or {}
    rows = [row for row, _ in _rows(data)]
    adapter = form_adapter(target.get("adapter"))
    launch, arguments = _split_launch(adapter, str(target.get("launch") or ""))
    return {
        "name": str(data.get("name") or ""), "adapter": adapter,
        "target": launch, "arguments": arguments, "rows": rows,
        "retries": data.get("retries", 0), "continue_on_failure": bool(data.get("continue_on_failure")),
        "staging": data.get("staging") or [], "collect": data.get("collect") or [],
    }


def _expected(assertion: str, value):
    if assertion == "process_running":
        if not isinstance(value, bool) and value not in ("true", "false"):
            raise SpecError("Choose whether a process should be running.")
        return value is True or value == "true"
    if assertion == "exit_code_is":
        if isinstance(value, bool):
            raise SpecError("An exit code must be a whole number.")
        try:
            return int(str(value))
        except (TypeError, ValueError):
            raise SpecError("An exit code must be a whole number.") from None
    if assertion == "element_exists" and isinstance(value, dict):
        if any(isinstance(item, float) and not math.isfinite(item) for item in value.values()):
            raise SpecError("Enter a concrete expected value for each check.")
        expected = {key: "" if value.get(key) is None else str(value[key]).strip() for key in ("name", "control_type")}
        expected = {key: text for key, text in expected.items() if text}
        if expected and not _is_placeholder(expected):
            return expected
    elif isinstance(value, (bool, int)) or (isinstance(value, float) and math.isfinite(value)):
        return _form_value(assertion, value)
    elif isinstance(value, str) and value.strip() and not _is_placeholder(value):
        return value
    raise SpecError("Enter a concrete expected value for each check.")


def _within(value):
    """Seconds a check may wait, or None for the usual limit. The parser checks the range."""
    if value is None or value == "":
        return None
    try:
        seconds = float(value)
    except (TypeError, ValueError):
        raise SpecError("Enter the waiting time of a check in seconds.") from None
    return int(seconds) if seconds.is_integer() else seconds


def _same_row(row: dict, original: dict) -> bool:
    keys = ("phase", "kind", "value") + (("assertion", "within") if original["kind"] == "assert" else ())
    return all(json.dumps(row.get(key), sort_keys=True, default=str)
               == json.dumps(original.get(key), sort_keys=True, default=str) for key in keys)


def launch_target(adapter: str, target: str, arguments=None) -> str:
    """Quote explicit argv once, retaining support for legacy launch strings."""
    if not arguments:
        return target
    if adapter not in {"desktop-gui", "cli"} or not isinstance(arguments, list) or any(
        not isinstance(arg, str) or "\x00" in arg for arg in arguments
    ):
        raise SpecError("Use one argument per line for an application or command.")
    if target.startswith('"') and target.endswith('"') and '"' not in target[1:-1]:
        target = target[1:-1]
    elif os.name != "nt" and target.startswith("'") and target.endswith("'"):
        try:
            parts = shlex.split(target)
        except ValueError:
            raise SpecError("Choose a valid executable path.") from None
        if len(parts) == 1:
            target = parts[0]
    if not target or '"' in target:
        raise SpecError("Choose an executable and enter arguments separately.")
    argv = [target, *arguments]
    return subprocess.list2cmdline(argv) if os.name == "nt" else shlex.join(argv)


def serialize_test(values: dict, previous: dict) -> tuple[str, object]:
    name = str(values.get("name") or "").strip()
    if not name or len(name) > 200:
        raise SpecError("Enter a test name of up to 200 characters.")
    adapter = str(values.get("adapter") or "")
    target = launch_target(adapter, str(values.get("target") or "").strip(), values.get("arguments"))
    old_target = previous.get("target") or {}
    # Leave alone what the person did not change, such as "web" for a browser test.
    same_adapter = bool(previous) and adapter == form_adapter(old_target.get("adapter"))
    if not (same_adapter and adapter in ADAPTER_NAMES and target
            and target == str(old_target.get("launch") or "").strip()):
        validate_target(adapter, target)
    originals = _rows(previous)
    rows = values.get("rows") or []
    if not 1 <= len(rows) <= 200:
        raise SpecError("Add between 1 and 200 checks or instructions.")
    for phase in PHASES:
        previous.pop(phase, None)
    for row in rows:
        phase, value = row.get("phase"), row.get("value")
        if phase not in PHASES:
            raise SpecError("Choose a step phase.")
        match = next((i for i, (original, _) in enumerate(originals) if _same_row(row, original)), None)
        step = originals.pop(match)[1] if match is not None else None
        if isinstance(step, dict):
            check = AssertStep(row["assertion"], step["assert"][row["assertion"]])
            if unusable_checks([check], adapter):
                step = None  # such as a quoted 'false', which the form's own value repairs
        if step is not None:
            pass  # unchanged, so it stays exactly as it was written
        elif row.get("kind") == "assert":
            assertion = row.get("assertion")
            if assertion not in ASSERTION_KINDS:
                raise SpecError("Choose a check supported by the selected test type.")
            within = _within(row.get("within"))
            step = {"assert": {assertion: _expected(assertion, value),
                               **({} if within is None else {"within": within})}}
        elif isinstance(value, str) and value.strip() and len(value) <= 4096:
            if _PLACEHOLDER.search(value):
                raise SpecError("Enter concrete instructions without placeholders.")
            step = value.strip()
        else:
            raise SpecError("Enter the instruction for each action.")
        previous.setdefault(phase, []).append(step)

    try:
        retries = int(str(values.get("retries", 0)))
    except ValueError:
        raise SpecError("Enter a whole number for retries.") from None
    if not 0 <= retries <= 20:
        raise SpecError("Choose between 0 and 20 retries.")
    previous.update(name=name, retries=retries, continue_on_failure=values.get("continue_on_failure") is True)
    if not same_adapter:
        old_target = {**old_target, "adapter": adapter}
    previous["target"] = {**old_target, "launch": target}
    for key in ("staging", "collect"):
        if values.get(key) or (key in values and key in previous):
            previous[key] = values[key]
    encoded = yaml.safe_dump(previous, sort_keys=False, allow_unicode=True)
    try:
        spec = parse_spec(encoded)
    except (TypeError, ValueError) as exc:
        raise SpecError(str(exc)) from None
    unusable = unusable_checks(spec.steps, adapter)
    if unusable:
        raise SpecError("This test has a check that can't work: " + "; ".join(unusable))
    if has_draft_placeholder(spec):
        raise SpecError("Fill in all placeholders before saving.")
    return encoded, spec


def has_draft_placeholder(spec) -> bool:
    if _TARGET_PLACEHOLDER.search(str(getattr(spec, "launch", "") or "")):
        return True
    return any(_is_placeholder(step.expected) if isinstance(step, AssertStep)
               else isinstance(step, NLStep) and _PLACEHOLDER.search(str(step.text)) is not None
               for step in getattr(spec, "steps", ()) or ())
