"""Translate the desktop test form into the engine's existing test format."""

from __future__ import annotations

import math
import os
import re
import shlex
import subprocess
from urllib.parse import urlsplit

import yaml

from argus.engine.spec import SpecError, parse_spec

ASSERTIONS = {
    "cli": ("exit_code_is", "stdout_contains", "stderr_contains"),
    "browser": ("page_title_contains", "url_contains", "text_visible"),
    "desktop-gui": ("text_visible", "window_title_contains", "element_exists",
                    "process_running", "dialog_open"),
}
PHASES = ("setup", "steps", "teardown")
_PLACEHOLDER = re.compile(r"\[(?:EXPECTED|TODO|REPLACE|INSERT)(?:[^\]]*)\]", re.IGNORECASE)


def validate_target(adapter: str, target: str) -> None:
    if adapter not in ASSERTIONS or not target or "\x00" in target or len(target) > 4096:
        raise SpecError("Choose a test type and enter its launch target.")
    if _PLACEHOLDER.search(target):
        raise SpecError("Enter a concrete launch target without placeholders.")
    if adapter == "browser":
        url = urlsplit(target)
        if url.scheme not in {"http", "https", "file"} or (url.scheme != "file" and not url.hostname):
            raise SpecError("Enter a complete website URL starting with https:// or http://.")
        if url.username or url.password:
            raise SpecError("Use a website URL without embedded credentials.")


def _normalize_scalar(assertion: str, value):
    if assertion in ("process_running", "exit_code_is"):
        return value
    if isinstance(value, dict):
        if assertion == "element_exists":
            return {
                key: ("" if value.get(key) is None else str(value.get(key)))
                for key in value
            }
        return value
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, int):
        return str(value)
    if isinstance(value, float):
        return str(value) if math.isfinite(value) else value
    return value


def editor_view(data: dict) -> dict:
    target = data.get("target") or {}
    adapter = target.get("adapter") or "desktop-gui"
    launch = str(target.get("launch") or "")
    arguments = []
    if adapter in {"desktop-gui", "cli"}:
        # Split only canonical, losslessly reversible executable launches. Preserve
        # hand-written commands, quoting, empty arguments and relative targets.
        from argus.adapters.cli_adapter import _split_cli_command
        try:
            argv = _split_cli_command(launch)
            if (len(argv) > 1 and os.path.isabs(argv[0])
                    and all(arg and "\n" not in arg and "\r" not in arg for arg in argv)
                    and launch_target(adapter, argv[0], argv[1:]) == launch):
                launch, arguments = argv[0], argv[1:]
        except (ValueError, SpecError):
            pass
    rows = []
    for phase in PHASES:
        for step in data.get(phase) or ():
            if isinstance(step, dict):
                assertion, value = next(iter(step["assert"].items()))
                rows.append(dict(phase=phase, kind="assert", assertion=assertion,
                                 value=_normalize_scalar(assertion, value)))
            else:
                rows.append(dict(phase=phase, kind="instruction", value=step))
    return {
        "name": data.get("name") or "", "adapter": adapter,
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
        expected = {}
        for key in ("name", "control_type"):
            raw = value.get(key)
            if isinstance(raw, float) and not math.isfinite(raw):
                raise SpecError("Enter a concrete expected value for each check.")
            text = "" if raw is None else str(raw).strip()
            if text:
                expected[key] = text
        if expected and not any(_PLACEHOLDER.search(text) for text in expected.values()):
            return expected
    elif isinstance(value, bool):
        return "true" if value else "false"
    elif isinstance(value, int):
        return str(value)
    elif isinstance(value, float):
        if math.isfinite(value):
            return str(value)
    elif isinstance(value, str) and value.strip() and not _PLACEHOLDER.search(value):
        return value
    raise SpecError("Enter a concrete expected value for each check.")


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
    target = str(values.get("target") or "").strip()
    target = launch_target(adapter, target, values.get("arguments"))
    validate_target(adapter, target)
    rows = values.get("rows") or []
    if not 1 <= len(rows) <= 200:
        raise SpecError("Add between 1 and 200 checks or instructions.")
    for phase in PHASES:
        previous.pop(phase, None)
    for row in rows:
        phase, value = row.get("phase"), row.get("value")
        if phase not in PHASES:
            raise SpecError("Choose a step phase.")
        if row.get("kind") == "assert":
            assertion = row.get("assertion")
            if assertion not in ASSERTIONS[adapter]:
                raise SpecError("Choose a check supported by the selected test type.")
            step = {"assert": {assertion: _expected(assertion, value)}}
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
    previous.setdefault("target", {}).update(adapter=adapter, launch=target)
    for key in ("staging", "collect"):
        if key in values:
            previous[key] = values[key]
    encoded = yaml.safe_dump(previous, sort_keys=False, allow_unicode=True)
    try:
        spec = parse_spec(encoded)
    except (TypeError, ValueError) as exc:
        raise SpecError(str(exc)) from None
    if has_draft_placeholder(spec):
        raise SpecError("Fill in all placeholders before saving.")
    return encoded, spec


def has_draft_placeholder(spec) -> bool:
    from argus.engine.spec import AssertStep, NLStep

    if _PLACEHOLDER.search(str(getattr(spec, "launch", "") or "")):
        return True
    for step in getattr(spec, "steps", ()) or ():
        if isinstance(step, AssertStep):
            expected = step.expected
            if isinstance(expected, dict):
                if any(_PLACEHOLDER.search(str(val)) for val in expected.values()):
                    return True
            elif _PLACEHOLDER.search(str(expected)):
                return True
        elif isinstance(step, NLStep) and _PLACEHOLDER.search(str(step.text)):
            return True
    return False
