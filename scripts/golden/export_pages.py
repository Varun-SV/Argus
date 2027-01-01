"""Take over the page whose text the Python version reads in its tests.

A test that says ``text_visible`` has to mean the same in the Rust version
(``crates/argus-adapters/tests/browser.rs``), so both read one page in a real browser::

    python scripts/golden/export_pages.py --write   # take the page over again
    python scripts/golden/export_pages.py --check   # exit 1 when the Python test has changed
"""

from __future__ import annotations

import argparse
import ast
import json
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
TESTS = REPO_ROOT / "tests" / "test_browser_element_mapping.py"
TEST = "test_real_browser_sees_the_text_a_page_shows_and_no_other"
PARTS = {"page": "fixture", "shadow": "shadow", "shown": "shown", "hidden": "hidden"}
CASE = REPO_ROOT / "tests" / "golden" / "pages" / "text.json"


def case() -> dict[str, object]:
    """The values that the test starts with. They are only put together from literals."""
    tree = ast.parse(TESTS.read_text(encoding="utf-8"))
    test = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == TEST)
    values = {}
    for line in test.body:
        name = line.targets[0] if isinstance(line, ast.Assign) else None
        if isinstance(name, ast.Name) and name.id in PARTS.values() and name.id not in values:
            code = compile(ast.Expression(line.value), TESTS.name, "eval")
            values[name.id] = eval(code, {"__builtins__": {}})  # noqa: S307 - our own test
    return {part: values[name] for part, name in PARTS.items()}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="take the page over again")
    mode.add_argument("--check", action="store_true", help="fail when the Python test has changed")
    args = parser.parse_args(argv)

    made = json.dumps(case(), ensure_ascii=False, indent=1) + "\n"
    if args.write:
        CASE.parent.mkdir(parents=True, exist_ok=True)
        CASE.write_text(made, encoding="utf-8", newline="\n")
        print("Wrote the page.")
        return 0
    if CASE.read_text(encoding="utf-8") == made:
        print("OK: both versions read the same page.")
        return 0
    print("The page of the Python test has changed. Run --write.")
    return 1


if __name__ == "__main__":
    sys.exit(main())
