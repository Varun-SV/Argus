# ATES additive-fields amendment

Version: **v0.1 / DRAFT for operator review.** Date: 2026-12-31.

**Status: PROPOSED. No code may write the fields in section 4 before the operator accepts this document** ([specification C-03](specification.md#5-compatibility-contracts), [R-1](specification.md#18-amendment-b--reconciliation-decisions)). The specification plans this document for phase P2. The part on verdicts is written now, because the critical fix for ARG-14 cannot reach the evidence reports without it.

Keywords MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. Problem

The fix for ARG-14 (draft PR #44) marks each plain-language step as proven or unproven in the command line, the desktop app, `result.json` and `report.md`. The ATES reports of the same run do not show it. With the policy `report`, a build server that reads `junit.xml` still sees a plain pass, with nothing about steps that only the model confirmed. [VER-02](../trusted-verdicts.md#3-verdicts) asks for the counts in every report.

ATES validates strictly: an unknown key in an event or a record is rejected (`argus/ates/evidence_validation.py`). A new field therefore makes evidence unreadable for older releases, so it needs a decision.

## 2. Rules

AF-01. Evidence of a run that uses none of the new features stays byte-identical to ATES v0.1.

AF-02. What can be worked out from existing evidence MUST be worked out, not written a second time.

AF-03. New fields sit under one key with their own schema name, so that a reader either knows the whole block or rejects it.

AF-04. New fields hold identifiers, numbers and fixed words only. They never hold test text, window text or a model's words, so the privacy policy does not change.

AF-05. Each new field has golden fixtures: one run with it, one run without it, and one malformed run that is rejected.

## 3. Part 1: verdict counts in reports, with no new evidence

The evidence already contains what is needed. `RUN_STARTED` lists every step in order with its kind (`setup`, `step`, `teardown`, `assert`), and each evaluated check names its step. So a report can classify the steps by itself, also for runs that were recorded before this change.

RPT-01. Reports gain version `ates-report-v2`, with its own renderer identity. It adds one entry per plain-language step (step identifier, result, and the identifiers of the checks behind it) and the counts.

| Result | Rule |
|---|---|
| failed | The last attempt failed, or a check directly after the step failed |
| error | The last attempt or a check directly after the step ended in an error |
| proven | The last attempt passed, at least one check follows directly, and all of them passed |
| unproven | The last attempt passed and no check follows directly, or a check that follows was not reached |
| not run | The step has no attempt |

RPT-02. A `teardown` step without a check is counted as "not classified". The built-in `close` and a sentence look the same in the evidence, because the wording of steps is redacted. Section 4 removes this limit for new runs.

RPT-03. `junit.xml` shows the counts as properties and as one line of text in the test case. The outcome of the test case does not change, because the policy decides the outcome, not the report.

RPT-04. A stored report keeps its version. Verification reads the renderer identity from the report manifest and regenerates with that version. This matters because verification compares every byte. Argus MUST NOT rewrite the reports of an existing run by itself.

RPT-05. The evidence and its manifest do not change, so the last Python release still verifies them. It rejects a `ates-report-v2` bundle as an unsupported renderer. That is accepted, because reports can be made again from the evidence at any time.

Feasibility check on 2026-12-31: the rule was applied to the reports of the three golden stores and of seven local runs, without the evidence being changed. The ARG-14 reproduction came out as one unproven step in a run that reads `passed`. The test set is small, and no golden store contains a plain-language step yet. One is needed (AF-05).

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

1. **Part 1** can follow PR #44 directly, on the Python line as well. It changes no evidence and completes the critical fix for ARG-14. The Rust version gets it in P2.
2. **Part 2** follows in the Rust version, once the operator accepts this document ([Amendment C](specification.md#19-amendment-c--rust-first)).

| Gate | Mandatory check |
|---|---|
| F01 | Every golden store keeps its evidence, manifest and version 1 report bytes, and still verifies |
| F02 | The ARG-14 reproduction shows one unproven step in all four reports, and its evidence still verifies under the last release without Part 1 |
| F03 | A run without a `verdicts` block writes no new key. A run with one is rejected by a reader that does not know the schema, with a message that names it |
| F04 | A malformed or unknown value in the new block is rejected |
