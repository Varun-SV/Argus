# Runs

How the Python version runs a test. The Rust version has to ask a model the same questions, do and find the same, and record the same (`crates/argus-engine/tests/golden.rs`), because a test means what it meant before (specification C-01).

`cases.json` has the tests. Each one comes with what a model answers and what the application shows, so nothing real is started, and time passes only when somebody waits. The script says what each part means.

`expected.json` has what came of it: the result, each question, the report, and the evidence, event by event. Two things are written shorter there:

- a value of the evidence that says how it was kept is a pair, such as `["redacted", "privacy.target_value"]`;
- names, times and other things that are new in every run are numbered, as in `STEP-1`.

Two texts differ. After an action that went wrong, the two versions say in other words that nobody knows what it changed. And only the Rust version says why a run with a refused action is an error, and tells the model the limits of the test.

```bash
python scripts/golden/export_runs.py --write   # run every case again
python scripts/golden/export_runs.py --check   # exit 1 and name what has changed
```
