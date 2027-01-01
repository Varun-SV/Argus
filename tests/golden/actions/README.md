# Golden fixtures: actions of a model

A model says what to do next as JSON, such as `{"action": "click", "element_id": 3}`.
Argus checks it, writes it in one way and refuses what it never does, before anything
reaches the application. These files pin that the Python and the Rust version decide the
same.

| File | What it is |
|---|---|
| `inputs.json` | Actions, usable and not, one per line |
| `expected.json` | What `argus.actions` and `argus.policy` make of them. Line *n* belongs to line *n* of `inputs.json` |

An outcome is `{"action": {...}}` for an action as it reaches the application,
`{"invalid": message}` for one that can't be used, or `{"forbidden": message}` for one that
Argus never does.

Add an action at the end of `inputs.json`, then run:

```sh
python scripts/golden/export_actions.py --write   # decide on every action again
python scripts/golden/export_actions.py --check   # exit 1 and name what has changed
```

Three kinds of actions have no place here, because the Rust version refuses them on
purpose: whole numbers beyond 64 bits, numbers in the digits of another script, and a wait
of `nan` seconds.
