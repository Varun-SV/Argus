"""Record how the Python version splits a command into a program and its arguments.

The Rust version (``crates/argus-adapters/src/cli/split.rs``) has to read every command the
same way, on Windows and elsewhere, for commands that run to their end and for sessions::

    python scripts/golden/export_commands.py --write   # split every command again
    python scripts/golden/export_commands.py --check   # exit 1 and name what has changed
"""

from __future__ import annotations

import argparse
import json
import random
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT))

from argus.adapters.cli_adapter import _split_cli_command, _split_session_command  # noqa: E402

CASES = REPO_ROOT / "tests" / "golden" / "commands" / "cases.json"

WRITTEN = [
    "",
    "   ",
    "python",
    "npm run test -- --watch=false",
    "python -c 'print(\"a b\")'",
    'python -c "print(\'a b\')"',
    'echo "a\\"b" a\\ b \'\' ""',
    "grep '#' notes.txt # no comment",
    "'C:\\Tools\\my tool.exe'",
    "'C:\\Tools\\my tool.exe' --name \"O'Brien\"",
    '"C:\\Program Files\\App\\app.exe" --out "C:\\Temp\\" last',
    "C:\\Tools\\python.exe -V",
    'tool "a""b" a"b c"d \\\\"x y\\\\" \\"',
    "don't",
    "tool it's",
    '"open',
    "'open",
    "ends with \\",
    "a\tb\nc\r\nd\u00a0e\u3000f",
    "caf\u00e9 \u65e5\u672c \U0001f600",
]
PIECES = ["a", "b.exe", "C:\\x", " ", "  ", "\t", "\n", '"', '"', "'", "\\", "\\\\", "#", "\u00e9", "="]


def commands() -> list[str]:
    source = random.Random(7)
    made = ["".join(source.choices(PIECES, k=source.randint(1, 12))) for _ in range(700)]
    return list(dict.fromkeys(WRITTEN + made))


def split(how, command: str, windows: bool) -> object:
    try:
        return how(command, windows=windows)
    except ValueError as exc:
        return {"error": str(exc)}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="split every command again")
    mode.add_argument("--check", action="store_true", help="fail when something has changed")
    args = parser.parse_args(argv)

    # command, then the command and the session elsewhere, then both on Windows
    cases = [
        [command, *(split(how, command, windows)
                    for windows in (False, True)
                    for how in (_split_cli_command, _split_session_command))]
        for command in commands()
    ]
    if args.write:
        CASES.parent.mkdir(parents=True, exist_ok=True)
        lines = ",\n".join(json.dumps(case) for case in cases)
        CASES.write_text(f"[\n{lines}\n]\n", encoding="utf-8", newline="\n")
        print(f"Wrote {len(cases)} commands.")
        return 0
    recorded = json.loads(CASES.read_text(encoding="utf-8"))
    changed = [new[0] for new, old in zip(cases, recorded) if new != old]
    if changed or len(cases) != len(recorded):
        print(f"{len(changed)} commands are split differently now, such as {changed[:3]!r}.")
        return 1
    print(f"All {len(cases)} commands are split as recorded.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
