"""Record what Argus makes of the actions in ``tests/golden/actions/inputs.json``.

A model answers with an action as JSON. ``argus.actions`` checks it and writes it in one
way, and ``argus.policy`` refuses a few keys. The Rust version
(``crates/argus-core/src/actions``) has to decide the same and say the same::

    python scripts/golden/export_actions.py --write   # decide on every action again
    python scripts/golden/export_actions.py --check   # exit 1 and name what has changed

An outcome is one of

* ``{"action": {...}}``: the action as it reaches the application;
* ``{"invalid": "..."}``: why it is no usable action;
* ``{"forbidden": "..."}``: why Argus never does it.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT))

from argus.actions import ActionValidationError, validate_action  # noqa: E402
from argus.policy import ActionPolicyError, enforce_action_policy  # noqa: E402

GOLDEN_DIR = REPO_ROOT / "tests" / "golden" / "actions"
INPUTS = GOLDEN_DIR / "inputs.json"
EXPECTED = GOLDEN_DIR / "expected.json"


def outcome(action: object) -> dict[str, object]:
    try:
        normalized = validate_action(action)
        enforce_action_policy(normalized)
    except ActionValidationError as exc:
        return {"invalid": str(exc)}
    except ActionPolicyError as exc:
        return {"forbidden": str(exc)}
    return {"action": normalized}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="record every outcome again")
    mode.add_argument("--check", action="store_true", help="fail when an outcome has changed")
    args = parser.parse_args(argv)

    inputs = json.loads(INPUTS.read_text(encoding="utf-8"))
    outcomes = [outcome(action) for action in inputs]
    if args.write:
        # One outcome per line, so that line n belongs to line n of the inputs.
        lines = ",\n".join(json.dumps(entry, allow_nan=False) for entry in outcomes)
        EXPECTED.write_text(f"[\n{lines}\n]\n", encoding="utf-8", newline="\n")
        print(f"Wrote {len(outcomes)} outcomes.")
        return 0

    expected = json.loads(EXPECTED.read_text(encoding="utf-8"))
    if len(expected) != len(inputs):
        print(f"{len(inputs)} actions but {len(expected)} outcomes: run --write.")
        return 1
    changed = [
        f"line {number}: {json.dumps(action)}\n  recorded: {old}\n  now:      {new}"
        for number, (action, old, new) in enumerate(zip(inputs, expected, outcomes), start=2)
        if old != new
    ]
    print("\n".join(changed) or f"OK: {len(inputs)} actions are decided as recorded.")
    return 1 if changed else 0


if __name__ == "__main__":
    sys.exit(main())
