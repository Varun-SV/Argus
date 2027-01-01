# Golden fixtures: reports

The reports of a run follow from its evidence, and whoever checks a stored report makes it again and compares every byte (RPT-04). So both versions have to write the same ones, in both formats.

Each folder has the sealed evidence of a run from `tests/golden/histories`, as the Python version wrote it. In `approvals` and `broken-audit` the lists beside the evidence have entries of every kind, right and wrong. `expected.json` has the SHA-256 digests of the reports for `ates-report-v1` and `ates-report-v2`.

The files that a run kept aren't here. Each holds its own path as text, and the key for protected ones is 32 times the byte 7.

```sh
python scripts/golden/export_reports.py --write   # make the runs and their reports again
python scripts/golden/export_reports.py --check   # exit 1 and name what has changed
```
