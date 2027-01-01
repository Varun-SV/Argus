# Roams

How the Python version explores an application without a test. The Rust version has to ask a model the same questions, do, find and remember the same, and record the same (`crates/argus-engine/tests/roams.rs`).

`cases.json` and `expected.json` are made as in [runs](../runs/README.md). On top of that, `expected.json` has the files that a roam writes, and what the next roam with this target is told.

The Rust version differs on purpose here:

- A bug that the model reports twice under the same title is one finding, and something done twice is remembered once. A severity is `low`, `medium` or `high`, and nothing else.
- A roam that could not start has a report too, and its last line says so.
- Times are counted from the start, and the time of the start is in UTC.
- The draft of a test lists what Argus did before it found the bug.
- It ends after five answers in a row that can't be used. The Python version asks until its time is up.
- A command that crashes is a finding. The Python version only notices a desktop application that is gone.
- If a picture is taken for a finding, the model hears of that look, because the numbers of the elements are those of the newest one.
- Two targets with names that look alike, such as `/a/b` and `/a-b`, don't share what is remembered.
- Something planned that can't be reached, such as a button that is gone, is not in the evidence as a failed action, because nothing was done.

```bash
python scripts/golden/export_roams.py --write   # explore every case again
python scripts/golden/export_roams.py --check   # exit 1 and name what has changed
```
