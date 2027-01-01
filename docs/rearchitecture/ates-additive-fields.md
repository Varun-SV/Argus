# ATES additive-fields amendment

Version: **v0.1 / DRAFT for operator review.** Date: 2026-12-31, last changed 2027-01-01.

**Status: Part 1 (section 3) is accepted by the operator on 2027-01-01 and built for the Python version. Part 2 (section 4) is PROPOSED:** no code may write its fields before the operator accepts it ([specification C-03](specification.md#5-compatibility-contracts), [R-1](specification.md#18-amendment-b--reconciliation-decisions)). The specification plans this document for phase P2. The part on verdicts was written earlier, because the critical fix for ARG-14 (PR #44) cannot reach the evidence reports without it.

Keywords MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. Problem

The fix for ARG-14 (PR #44, on `main`) marks each plain-language step as proven or unproven in the command line, the desktop app, `result.json` and `report.md`. The ATES reports of the same run did not show it. With the policy `report`, a build server that read `junit.xml` saw a plain pass, with nothing about steps that only the model confirmed. That is the state of every version up to 0.1.12. [VER-02](../trusted-verdicts.md#3-verdicts) asks for the counts in every report.

ATES validates strictly: an unknown key in an event or a record is rejected (`argus/ates/evidence_validation.py`). A new field therefore makes evidence unreadable for older releases, so it needs a decision.

## 2. Rules

AF-01. Evidence of a run that uses none of the new features stays byte-identical to ATES v0.1.

AF-02. What can be worked out from existing evidence MUST be worked out, not written a second time.

AF-03. New fields sit under one key with their own schema name, so that a reader either knows the whole block or rejects it.

AF-04. New fields hold identifiers, numbers and fixed words only. They never hold test text, window text or a model's words, so the privacy policy does not change.

AF-05. Each new field has golden fixtures: one run with it, one run without it, and one malformed run that is rejected.

## 3. Part 1: verdict counts in reports, with no new evidence

The evidence already contains what is needed. `RUN_STARTED` lists every step in order with its kind (`setup`, `step`, `teardown`, `assert`), and each evaluated check names its step. It also names the adapter, and each check records its kind. So a report can classify the steps by itself, also for runs that were recorded before this change.

RPT-01. Reports have version `ates-report-v2`, with its own renderer identity (`argus-ates-stdlib-renderer-v2`). It adds the key `step_verdicts` to `report.json`: one entry per plain-language step (step identifier, position in the test, result, and the identifiers of the checks behind it), the counts, and a note where one is needed. `report.md` and `report.html` show the same, with the counts at the top. A run without plain-language steps, such as an exploration or an image build, has an empty list, and its other reports say nothing about it.

| Result | Rule |
|---|---|
| failed | The last attempt failed |
| error | The last attempt ended in an error, or its outcome is unknown |
| error | The last attempt passed, and a check directly after the step ended in an error |
| failed | The last attempt passed, none of those checks ended in an error, and at least one failed |
| proven | The last attempt passed, all checks directly after the step passed, and at least one of them counts as proof |
| unproven | The last attempt passed, and nothing above applies: no check follows directly, one was not reached, or none of them counts as proof |
| not run | The last attempt did not finish, or there is none: the step was skipped, or the run ended before it was done |

The rows are applied from the top; the first that fits decides. This is the order of `argus/engine/verdicts.py`. The result of a check is the one in its `ASSERTION_EVALUATED` event. A check without that event counts as not reached, also when its own attempt ended in an error.

For the same run, reports and `result.json` MUST give the same result for every step that has a verdict in `result.json`, except the teardown steps of RPT-02. A step that stopped the run with an exception is not listed in `result.json`; the report shows it as error.

**What counts as proof** depends on the adapter in `RUN_STARTED` and the kind in `ASSERTION_EVALUATED`:

- On the command line, `process_running`, `window_title_contains` and `page_title_contains` never count. A Capsule run keeps the adapter name of the test file, and the evidence records `terminal` and `shell`, but also `web` or `desktop`, as `custom-adapter`. Such a run counts as a command line unless the observation behind the check says that there was no program output (`has_stdout` and `has_stderr` are both false). The title repeats the command, and that a command ran says nothing about what it did.
- In a run written by version 0.1.8 or earlier, a command-line `text_visible` or `stderr_contains` does not count either. The first also matched the title there, and both matched Argus's own message about a program that it could not run. `argus_version` in `RUN_STARTED` tells them apart. A development version counts like the release before it, so `0.1.9.dev3` is too old and `0.1.13.dev2` is not. When the version is missing or cannot be read, the check does not count.
- Version 0.1.8 and earlier also accepted checks that cannot decide anything, such as a text check with no text (CHK-03). The expected value is redacted, so a report cannot see that. For such runs it MUST say that "proven" means only that a check after the step passed.

RPT-02. A `teardown` step that passed and has no check is counted as "not classified", not as unproven. One that failed or was not run is counted as such. The built-in `close` and a sentence look the same in the evidence, because the wording of steps is redacted. Section 4 removes this limit for new runs.

RPT-03. `junit.xml` shows the counts as properties (`ates.steps.proven`, `ates.steps.unproven` and so on) and as one line of text in the test case (`system-out`). The outcome of the test case does not change, because the policy decides the outcome, not the report.

RPT-04. A stored report keeps its version. Verification reads the renderer identity from the report manifest and regenerates with that version. This matters because verification compares every byte. So the rules and the words of a report version never change: a change to either is a new version, and the code for the old one stays. Argus MUST NOT rewrite the reports of an existing run in another version by itself. Asking for reports (`render_reports`) makes them in the current one.

RPT-05. The evidence and its manifest do not change, so the last Python release still verifies them. It rejects an `ates-report-v2` bundle as an unsupported renderer. C-03 and R-1 cover report bundles too, so this is an exception to them, which the operator accepted on 2027-01-01. Reports can be made again from the evidence at any time, also by the older release in its own version.

RPT-06. A version 1 report that verifies says nothing about unproven steps. A reader that needs to know makes version 2 from the evidence.

Checked on 2027-01-01, on Linux: in 12 kinds of runs under both policies, and with six checks on the command line, the reports and `result.json` give the same result for every sentence outside teardown (`tests/test_report_verdicts.py`). The version 1 reports of the three older golden stores still verify and come out byte for byte when they are made again. Evidence of the changed version verifies under 0.1.12, which rejects the new reports as expected and can make its own. Two golden stores with plain-language steps were added (`cli-verdicts`, `cli-verdicts-0.1.8`).

## 4. Part 2: new evidence fields

These facts cannot be worked out later. They are written only when the project has a `verdicts` block in its configuration.

| Where | Key `verdicts`, schema `argus-verdicts-v1` | Why |
|---|---|---|
| `RUN_STARTED` | `policy` (`strict` or `report`), `default_within_ms`, `builtin_steps` (identifiers of built-in steps such as `close`) | A reader sees which rule decided the outcome. Removes the limit in RPT-02 |
| `ASSERTION_EVALUATED` | `within_ms`, `waited_ms`, `held_before` (`yes`, `no` or `unknown`) | Shows how long Argus waited, and whether the condition was already true before the step ([VER-10](../trusted-verdicts.md#3-verdicts)) |
| `ASSERTION_EVALUATED`, when these features exist | `source` (`author` or `accepted_proposal`) | Shows where a condition came from (VER-04) |
| `RUN_MARKED_INCOMPLETE` or the final result | reason `verdict.unproven_step` | Today a strict stop uses the general reason `runtime.finalization_pending` |

A **judged** step (VER-05) needs its own record: the condition's identifier, the observation it was based on, the answer (`holds`, `does_not_hold`, `cannot_tell`) and the model identity. It MUST NOT be written as an `ASSERTION_EVALUATED` event, because an older reader would take it for a check that Argus made itself. The record is designed together with VER-05.

## 5. Other fields that belong here

The specification already assigns these to this amendment. They are not designed yet:

- the runtime kind in the runtime bundle manifest (C-05);
- the opt-out record for `browser.sandbox: false` ([Linux platform §4](linux-platform.md#4-cli-and-browser-on-linux));
- the pairing of Hyper-V with Ubuntu images ([specification §17.5](specification.md#17-first-feature-after-the-switch-linux-capsules-on-windows-hosts));
- whether an action came from a recording or from the model ([REC-08](../recorded-steps.md));
- signing and fault runs ([trusted verdicts §5 and §7](../trusted-verdicts.md#5-proof-that-a-test-can-fail)).

## 6. Order and acceptance

1. **Part 1** follows PR #44 on the Python line. The operator accepted it on 2027-01-01. It changes no evidence and completes the critical fix for ARG-14. The Rust version gets it in P2.
2. **Part 2** follows in the Rust version, once the operator accepts it ([Amendment C](specification.md#19-amendment-c--rust-first)).

| Gate | Mandatory check |
|---|---|
| F01 | Every golden store that existed before Part 1 keeps its evidence, manifest and version 1 report bytes, and still verifies |
| F02 | The ARG-14 reproduction shows one unproven step in all four reports, and its evidence still verifies under the last release without Part 1. A command-line step followed only by a passing `process_running` shows as unproven. For every run written by a release with PR #44, the reports and `result.json` agree as section 3 says |
| F03 | A run without a `verdicts` block writes no new key. A run with one is rejected by a reader that does not know the schema, with a message that names it |
| F04 | A malformed or unknown value in the new block is rejected |
