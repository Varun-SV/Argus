"""Record how the Python version explores the applications in ``tests/golden/roams/cases.json``.

As in ``export_runs.py``, nothing real is started and the time is made up. The Rust version
(``crates/argus-engine``) has to ask the same questions, do the same, find the same and record
the same::

    python scripts/golden/export_roams.py --write   # explore again
    python scripts/golden/export_roams.py --check   # exit 1 and name what has changed

A case has the fields of ``export_runs.py``, but no test. Instead it has

* ``target``: what is explored;
* ``remembered``: what an earlier roam did there;
* ``regressions``: ``false`` if no drafts of tests are wanted.
"""

from __future__ import annotations

import argparse
import difflib
import json
import re
import sys
import tempfile
import time
import types
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import export_runs as runs  # noqa: E402
from argus import tokens  # noqa: E402
from argus.adapters.base import PolicyAdapter  # noqa: E402
from argus.engine import roam, roam_impl  # noqa: E402

GOLDEN_DIR = runs.REPO_ROOT / "tests" / "golden" / "roams"
CASES = GOLDEN_DIR / "cases.json"
EXPECTED = GOLDEN_DIR / "expected.json"


class Answers(runs.Answers):
    def chat(self, system, user, images=None, **_):
        assert system == roam_impl.ROAM_SYSTEM_PROMPT
        return super().chat(runs.runner_impl.SYSTEM_PROMPT, user, images)


def outcome(case: dict) -> dict:
    clock = runs.Time()
    with tempfile.TemporaryDirectory() as folder:
        project = Path(folder).resolve()
        evidence = project / ".argus" / "runs"
        evidence.mkdir(parents=True)
        (evidence / ".ates-runtime-identity.key").write_bytes(runs.KEY)
        session_dir, memory = project / ".argus" / "roam" / "one", project / ".argus" / "roam" / "memory"
        remembered = memory / f"{roam_impl._target_key(case['target'])}.memory.json"
        if "remembered" in case:
            memory.mkdir(parents=True)
            remembered.write_text(json.dumps({"explored": case["remembered"]}), encoding="utf-8")
        model = Answers(case, clock)
        budget = tokens.Budget(max_seconds=case.get("limit_s"), tracker=model.tracker)
        fake = types.SimpleNamespace(
            monotonic=clock.monotonic, sleep=clock.sleep, time=lambda: clock.now,
            localtime=time.gmtime, strftime=lambda form, *at: time.strftime(form, *(at or [time.gmtime(clock.now)])))
        told: list[str] = []
        with mock.patch.object(roam_impl, "time", fake), mock.patch.object(tokens, "time", fake):
            session = roam.roam(
                target=case["target"], provider=model, budget=budget, session_dir=session_dir,
                adapter=PolicyAdapter(runs.Application(case, clock)),
                on_event=told.append, memory_dir=memory, project_dir=project,
                generate_regressions=case.get("regressions", True),
            )
        names: dict[str, str] = {}
        kept = next(evidence.glob(f"*{session.ates_run_id[4:]}*/evidence.jsonl")).parent
        events = runs.evidence(kept, names)
        document = json.loads((session_dir / "session.json").read_text(encoding="utf-8"))
        document.update(started_at=0.0, duration_s=round(document["duration_s"], 6))
        # ``prompt_tokens`` and others come in an order of their own.
        files = {path.name: path.read_text(encoding="utf-8")
                 for path in sorted(session_dir.iterdir()) if path.is_file() and path.name != "session.json"}
        if "report.md" in files:
            files["report.md"] = re.sub(r"(?m)^\[\d\d:\d\d:\d\d\] |(?<=\*\*Started:\*\* ).*", "", files["report.md"])
        explored = json.loads(remembered.read_text(encoding="utf-8")) if remembered.exists() else None
        return {"session": runs.without_chance(document, names), "exit_code": roam.roam_exit_code(session),
                "told": [runs.without_chance(line, names) for line in told], "questions": model.questions,
                "files": runs.without_chance(files, names), "remembered": explored, "evidence": events}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="explore again")
    mode.add_argument("--check", action="store_true", help="fail when something has changed")
    args = parser.parse_args(argv)

    cases = json.loads(CASES.read_text(encoding="utf-8"))
    text = runs.as_text({case["name"]: outcome(case) for case in cases})
    if args.write:
        EXPECTED.write_text(text, encoding="utf-8", newline="\n")
        print(f"Explored {len(cases)} applications.")
        return 0
    recorded = EXPECTED.read_text(encoding="utf-8")
    if text != recorded:
        lines = difflib.unified_diff(recorded.splitlines(), text.splitlines(), "recorded", "now", lineterm="")
        print("\n".join(list(lines)[:80]))
        return 1
    print(f"All {len(cases)} roams go as recorded.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
