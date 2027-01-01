"""Record how the Python version runs the tests in ``tests/golden/runs/cases.json``.

Each case has a test, the answers of a model, and an application that shows what the case says.
Nothing real is started, and the time is made up, so a case gives the same every time. The Rust
version (``crates/argus-engine``) has to ask the same questions, do the same, find the same and
record the same::

    python scripts/golden/export_runs.py --write   # run every case again
    python scripts/golden/export_runs.py --check   # exit 1 and name what has changed

A case has

* ``test``: the text of the test file;
* ``adapter``: ``cli`` or ``browser``, whose abilities the application has;
* ``answers``: what the model says, one after the other. ``{"problem": "..."}`` is none;
* ``sees``: whether the model sees pictures, or ``{"problem": "..."}``;
* ``sights``: what the application shows. The last one counts whose ``after`` actions were done
  and whose ``at`` seconds have passed;
* ``acts``: a note for each action, or ``{"problem": "..."}`` if it went wrong;
* ``limit_s``, ``policy``, ``launch_problem`` where it needs them;
* ``commands``: what the model may run. Only the Rust version has such a limit.
"""

from __future__ import annotations

import argparse
import difflib
import json
import re
import sys
import tempfile
import types
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT))

from argus import tokens  # noqa: E402
from argus.adapters.base import Adapter, AdapterError, Observation, PolicyAdapter, UIElement  # noqa: E402
from argus.adapters.browser_adapter import BrowserAdapter  # noqa: E402
from argus.adapters.cli_adapter import CLIAdapter  # noqa: E402
from argus.engine import checks, results, runner, runner_impl  # noqa: E402
from argus.engine.spec import parse_spec  # noqa: E402
from argus.providers.base import LLMProvider, LLMResponse, ProviderError  # noqa: E402

GOLDEN_DIR = REPO_ROOT / "tests" / "golden" / "runs"
CASES = GOLDEN_DIR / "cases.json"
EXPECTED = GOLDEN_DIR / "expected.json"
KEY = bytes(range(32))
THINKS_S = 2.0


class Time:
    """A clock that only moves when somebody waits."""

    def __init__(self) -> None:
        self.now = 0.0

    def monotonic(self) -> float:
        return self.now

    def sleep(self, seconds: float) -> None:
        self.now += max(0.0, seconds)


class Application(Adapter):
    def __init__(self, case: dict, clock: Time) -> None:
        self.case, self.clock = case, clock
        self.began, self.done = clock.now, 0
        self.type_name = case["adapter"]
        self.real = {"cli": CLIAdapter, "browser": BrowserAdapter}[case["adapter"]]()

    def info(self):
        return types.SimpleNamespace(environment_type="local", isolated=False, location="here")

    def capabilities(self) -> dict:
        return self.real.capabilities()

    def validate_action(self, action: dict) -> None:
        if self.case["adapter"] == "cli":
            self.real.validate_action(action)

    def launch(self, target: str) -> None:
        if self.case.get("launch_problem"):
            raise AdapterError(self.case["launch_problem"])
        self.began = self.clock.now

    def observe(self, include_screenshot: bool = True) -> Observation:
        passed = self.clock.now - self.began
        sight = [sight for sight in self.case["sights"]
                 if sight.get("after", 0) <= self.done and sight.get("at", 0) <= passed][-1]
        fields = {name: value for name, value in sight.items() if name not in ("after", "at")}
        elements = [UIElement(element_id=number, control_type=kind, name=name, rect=(1, 2, 3, 4))
                    for number, kind, name in fields.pop("elements", [])]
        picture = b"picture" if fields.pop("picture", False) and include_screenshot else None
        return Observation(elements=elements, screenshot_png=picture, **fields)

    def act(self, action: dict) -> str:
        note = self.case["acts"][self.done]
        self.done += 1
        if isinstance(note, dict):
            raise AdapterError(note["problem"])
        return note

    def close(self) -> None:
        pass


class Answers(LLMProvider):
    type_name = "ollama"

    def __init__(self, case: dict, clock: Time) -> None:
        super().__init__("gemma3:4b", tracker=tokens.TokenTracker())
        self.case, self.clock = case, clock
        self.questions: list[dict] = []

    def supports_vision(self) -> bool:
        if isinstance(self.case.get("sees"), dict):
            raise ProviderError(self.case["sees"]["problem"])
        return bool(self.case.get("sees"))

    def _detect_vision(self) -> bool:
        raise NotImplementedError

    def check_connection(self) -> str:
        raise NotImplementedError

    def chat(self, system, user, images=None, **_):
        assert system == runner_impl.SYSTEM_PROMPT
        answer = self.case["answers"][len(self.questions)]
        self.questions.append({"text": user, "pictures": len(images or [])})
        self.clock.sleep(THINKS_S)
        if isinstance(answer, dict):
            raise ProviderError(answer["problem"])
        self.tracker.add(tokens.Usage(100, 10))
        return LLMResponse(text=answer, usage=tokens.Usage(100, 10))


def without_chance(value: object, names: dict[str, str]) -> object:
    """Put numbers in place of names and times that are new in every run.

    A value that says what it is gets short, because there are so many of them.
    """
    if isinstance(value, dict):
        parts = {"disposition", "value", "reason", "secret_refs", "protected_ref"}
        if value.keys() == parts and not value["secret_refs"] and not value["protected_ref"]:
            usual = {"safe": value["value"], "redacted": "<redacted>", "suppressed": None}
            if value["value"] == usual[value["disposition"]]:
                said = value["value"] if value["disposition"] == "safe" else value["reason"]
                return [value["disposition"], said]
        if "content_digest" in value:
            # Each run has a key of its own for these.
            value = {**value, "content_digest": {**value["content_digest"], "value": "DIGEST"}}
        return {name: without_chance(item, names) for name, item in value.items()}
    if isinstance(value, list):
        return [without_chance(item, names) for item in value]
    if isinstance(value, str):
        if re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?\+00:00", value):
            return "TIME"
        value = re.sub(r"(protected://ates/)[0-9a-f]{32}", r"\1ID", value)

        def number(found: re.Match) -> str:
            kind = found[1]
            count = sum(1 for name in names.values() if name.startswith(f"{kind}-"))
            return names.setdefault(found[0], f"{kind}-{count + 1}")

        return re.sub(r"\b([A-Z]+)-[0-9a-f]{32}\b", number, value)
    return value


def evidence(folder: Path, names: dict[str, str]) -> list:
    """Every event, with one line for each, in the order of the file."""
    events = []
    for line in (folder / "evidence.jsonl").read_text(encoding="utf-8").splitlines():
        event = json.loads(line)
        payload = without_chance(event["payload"], names)
        if event["event_type"] == "RUN_STARTED":
            payload["run"]["argus_version"] = "VERSION"
        events.append([event["event_type"], payload])
    return events


def outcome(case: dict) -> dict:
    clock = Time()
    with tempfile.TemporaryDirectory() as folder:
        project = Path(folder).resolve()
        runs = project / ".argus" / "runs"
        runs.mkdir(parents=True)
        (runs / ".ates-runtime-identity.key").write_bytes(KEY)
        path = project / ".argus" / "case.test.yaml"
        spec = parse_spec(case["test"], path)
        model = Answers(case, clock)
        budget = tokens.Budget(max_seconds=case.get("limit_s"), tracker=model.tracker)
        fake = types.SimpleNamespace(monotonic=clock.monotonic, sleep=clock.sleep)
        budget._started_at = clock.now
        told, warned = [], []
        with mock.patch.object(runner_impl, "time", fake), \
                mock.patch.object(tokens, "time", fake), \
                mock.patch.object(checks, "_now", clock.monotonic), \
                mock.patch.object(checks, "_sleep", clock.sleep):
            result = runner.run_test(
                spec, model, PolicyAdapter(Application(case, clock)), budget,
                on_step=lambda step: told.append(f"{step.index}: {step.status}"),
                warn=warned.append,
                project_dir=project,
                verdict_policy=case.get("policy"),
            )
        document = result.to_dict()
        document["started_at"] = 0.0
        for timed in (document, *document["steps"]):
            timed["duration_s"] = round(timed["duration_s"], 6)
        names: dict[str, str] = {}
        run_id = getattr(result, "ates_run_id", None)
        if run_id:
            kept = next(runs.glob(f"*{run_id[4:]}*/evidence.jsonl")).parent
            events = evidence(kept, names)
        report = results.write_report(result, project).read_text(encoding="utf-8")
        found = {"result": without_chance(document, names), "told": told, "warned": warned,
                 "questions": model.questions, "report": without_chance(report, names)}
        return {**found, "evidence": events} if run_id else found


def as_text(found: dict) -> str:
    """One line for each part of a case, and for each event."""
    def line(value: object) -> str:
        return json.dumps(value, ensure_ascii=False, allow_nan=False)

    def part(name: str, value: object) -> str:
        if name in ("evidence", "questions", "steps"):
            return "[\n" + ",\n".join(line(item) for item in value) + "\n]"
        return line(value)

    cases = []
    for name, case in found.items():
        parts = ",\n".join(f"{line(key)}: {part(key, value)}" for key, value in case.items())
        cases.append(f"{line(name)}: {{\n{parts}\n}}")
    return "{\n" + ",\n".join(cases) + "\n}\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="run every case again")
    mode.add_argument("--check", action="store_true", help="fail when something has changed")
    args = parser.parse_args(argv)

    cases = json.loads(CASES.read_text(encoding="utf-8"))
    found = {case["name"]: outcome(case) for case in cases}
    text = as_text(found)
    if args.write:
        EXPECTED.write_text(text, encoding="utf-8", newline="\n")
        print(f"Ran {len(cases)} cases.")
        return 0
    recorded = EXPECTED.read_text(encoding="utf-8")
    if text != recorded:
        lines = difflib.unified_diff(recorded.splitlines(), text.splitlines(), "recorded", "now", lineterm="")
        print("\n".join(list(lines)[:80]))
        return 1
    print(f"All {len(cases)} cases run as recorded.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
