# Golden fixtures: reading YAML (C-01)

Argus reads `.argus/config.yaml` and `*.test.yaml` with PyYAML's safe loader, which
follows YAML 1.1: `off` is false, `012` is ten and `1:30` is ninety. The Rust version has
its own reader, a translation of that loader (`crates/argus-core/src/yaml`). These files
pin that both find the same values, and refuse the same texts with the same message.

| File | What it is |
|---|---|
| `inputs.json` | The texts, one per line |
| `expected.json` | What PyYAML makes of them. Line *n* belongs to line *n* of `inputs.json` |

An outcome is `{"value": repr(value)}`, `{"error": message}` for a `YAMLError`, or
`{"refused": type}` for an exception that PyYAML raises by accident, such as a `KeyError`
for `!!bool maybe`. In that last case the Rust version only has to refuse the text, with a
message of its own.

The first 389 texts are written by hand. The rest were put together at random from pieces
of YAML and chosen so that, together, they run through every part of the loader that a
text can reach. Add a text at the end of `inputs.json`, then run:

```sh
python scripts/golden/export_yaml.py --write   # read every text again
python scripts/golden/export_yaml.py --check   # exit 1 and name what has changed
```

Use PyYAML 6.0.5 or later. Up to 6.0.3, a second `<<` in one mapping added to the first;
since then it replaces it, and the Rust version follows.

Texts that the Rust version treats differently on purpose have no place here. They are
listed in `crates/argus-core/src/yaml/mod.rs` and tested in `crates/argus-core/tests/yaml.rs`.
Leave out sets with several members, whose order changes from run to run in Python, and
`!!binary` with text after the padding, which newer Pythons read differently.
