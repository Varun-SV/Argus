# Golden fixtures: signatures

What the Rust version writes into `run.intoto.jsonl` when it signs a run (SIG-02): an [in-toto bundle](https://github.com/in-toto/attestation/blob/main/spec/v1/bundle.md) with two [DSSE](https://github.com/secure-systems-lab/dsse) envelopes.

The runs are those of `tests/golden/ates/stores` and three of `tests/golden/reports`. The key is 32 times the byte 9. The Python version can't sign. The script is a second implementation of the format, made from its description, so that the two check each other.

```sh
python scripts/golden/export_signatures.py --write   # make the signatures again
python scripts/golden/export_signatures.py --check   # exit 1 and name what has changed
```
