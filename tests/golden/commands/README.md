# Commands

How the Python version splits a command into a program and its arguments. The Rust version has to do the same (`crates/argus-adapters/tests/golden.rs`), because a test means what it meant before (specification C-01).

`cases.json` has one command per line, and after it the words that it becomes, or why it can't be split:

1. for a command that runs to its end, on Linux and macOS;
2. for a session there;
3. for a command on Windows;
4. for a session there.

```bash
python scripts/golden/export_commands.py --write   # split every command again
python scripts/golden/export_commands.py --check   # exit 1 and name what has changed
```
