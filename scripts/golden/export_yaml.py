"""Record how PyYAML reads the texts in ``tests/golden/yaml/inputs.json`` (contract C-01).

Argus reads ``.argus/config.yaml`` and ``*.test.yaml`` with PyYAML's safe loader. The Rust
reader (``crates/argus-core/src/yaml``) is a translation of it, and has to find the same
values, and refuse the same texts with the same words::

    python scripts/golden/export_yaml.py --write   # read every input again
    python scripts/golden/export_yaml.py --check   # exit 1 and name what has changed

An outcome is one of

* ``{"value": "..."}``: ``repr()`` of the value;
* ``{"error": "..."}``: the message of a ``YAMLError``;
* ``{"refused": "..."}``: another exception, which PyYAML does not mean to raise. Its
  message says little (``'NoneType' object has no attribute 'groupdict'``), so only its
  type is recorded and the Rust reader words it itself.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import yaml

GOLDEN_DIR = Path(__file__).resolve().parents[2] / "tests" / "golden" / "yaml"
INPUTS = GOLDEN_DIR / "inputs.json"
EXPECTED = GOLDEN_DIR / "expected.json"


def outcome(text: str) -> dict[str, str]:
    try:
        # SafeLoader is the Python implementation, the one Argus uses.
        return {"value": repr(yaml.load(text, Loader=yaml.SafeLoader))}
    except yaml.YAMLError as exc:
        return {"error": str(exc)}
    except Exception as exc:  # noqa: BLE001 - the type is the result
        return {"refused": type(exc).__name__}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="record every outcome again")
    mode.add_argument("--check", action="store_true", help="fail when an outcome has changed")
    args = parser.parse_args(argv)

    inputs = json.loads(INPUTS.read_text(encoding="utf-8"))
    outcomes = [outcome(text) for text in inputs]
    if args.write:
        # One outcome per line, so that line n belongs to line n of the inputs.
        lines = ",\n".join(json.dumps(entry) for entry in outcomes)
        EXPECTED.write_text(f"[\n{lines}\n]\n", encoding="utf-8", newline="\n")
        print(f"Wrote {len(outcomes)} outcomes with PyYAML {yaml.__version__}.")
        return 0

    expected = json.loads(EXPECTED.read_text(encoding="utf-8"))
    if len(expected) != len(inputs):
        print(f"{len(inputs)} inputs but {len(expected)} outcomes: run --write.")
        return 1
    changed = [
        f"line {number}: {text!r}\n  recorded: {old}\n  now:      {new}"
        for number, (text, old, new) in enumerate(zip(inputs, expected, outcomes), start=2)
        if old != new
    ]
    print("\n".join(changed) or f"OK: {len(inputs)} YAML texts are read as recorded.")
    return 1 if changed else 0


if __name__ == "__main__":
    sys.exit(main())
