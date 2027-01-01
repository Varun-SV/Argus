# Golden fixtures: how runs end

The result of a run counts only if what happened in the run leads to it. Argus works that
out when a run ends, and again when somebody checks the run. These files pin that the
Python and the Rust version come to the same result, and refuse the same evidence.

| File | What it is |
|---|---|
| `runs.json` | A few runs that are as they should be, each with one event per line |
| `cases.json` | One change to one of these runs per line, and how the run ends with it |

A case is `[run, change, status]`. The status is `null` if Argus refuses the evidence. A
change is one of these, where events are counted from 0:

| Change | What it does |
|---|---|
| `null` | Nothing |
| `["set", event, place, value]` | Puts a value at a place of the event's payload |
| `["drop", event, place]` | Takes a part out of the payload |
| `["cut", event]` | Takes the event out |
| `["move", event, to]` | Moves the event |
| `["copy", event, to]` | Repeats the event |

```sh
python scripts/golden/export_histories.py --write   # make both files again
python scripts/golden/export_histories.py --check   # exit 1 and name what has changed
```

Both versions also agree on the cases of `--write --all`, which are too many to keep here.
Times are the one thing in which they differ on purpose: the Rust version takes only the
form that Argus writes, such as `2026-01-01T00:00:00+00:00`.
