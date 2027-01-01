# Trusted verdicts specification

Version: **v0.1 / DRAFT for operator review.** Date: 2026-12-31.

**Status: proposed, apart from the first delivery step.** That step (section 10) is on `main` since PR #44 (version 0.1.9); paragraphs marked *PR #44* describe how it settles a rule. Nothing else in this document is implemented, and nothing else is approved except decision VD-1. This document covers GAP-01, 04, 05, 07, 08 and 17 of the [gap analysis](gap-analysis.md). The first step was a critical fix for the Python line under R-7. The rest is proposed for the Rust version, in the phases listed in [Amendment C](rearchitecture/specification.md#194-which-phase-each-gap-belongs-to). The action scope (UNT-02, UNT-04) is also proposed as a critical fix for the Python line ([R-10](rearchitecture/specification.md#193-rules-proposed)); that needs the operator's word.

Keywords MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. Problem

Up to version 0.1.8, a plain-language step passed when the model that carried it out said that it succeeded. Nothing else had to agree. On `316be2a` this was reproduced with a scripted model:

| Input | Result |
|---|---|
| Program prints `hello`. One step: "Check that the program reports the invoice total as 500 dollars". The model answers `done`, `success: true` at once. | Step passed, zero actions, zero assertions, exit 0. Evidence status `passed`, trust state `bound_verified`. |

The evidence is intact, and it faithfully records a verdict that nobody checked. PR #44 reports such a step as unproven, and since version 2 the ATES reports show it too (VER-08). The defect contradicts [ATES](ates.md#interpretation), which keeps a model's interpretation apart from an assertion, and it meets the definition of a critical defect in [R-7](rearchitecture/specification.md#18-amendment-b--reconciliation-decisions): it can produce a false pass.

## 2. Terms

- **Check:** a condition that Argus evaluates itself, without a model. Today's assertions are checks.
- **Judgement:** a model's answer to a question about what was observed.
- **Proven step:** every condition attached to the step was confirmed by a check.
- **Judged step:** at least one condition rests on a judgement, and none failed.
- **Unproven step:** the acting model reported success and nothing else confirmed it.

## 3. Verdicts

VER-01. The acting model's report that a step succeeded is an Interpretation. It MUST NOT, by itself, make a step proven. Its report that a step failed still fails the step.

VER-02. Every plain-language step MUST end as proven, judged, unproven, failed or error. The run summary, the desktop app, `argus serve` and every report MUST show the number of each beside the outcome.

VER-03. A step MAY carry its own conditions. The exact syntax is fixed at implementation; the intent is:

```yaml
steps:
  - do: "Add the blue mug to the basket"
    expect:
      - text_visible: "1 item"
```

A step written as a plain sentence keeps its meaning (C-01). A sentence directly followed by `assert` blocks SHOULD be treated as if those asserts were its conditions, so that well-written existing tests become proven without edits.

*PR #44* implements the second form, with these rules:

- "Directly after" follows the order of the file: setup, steps, teardown. Checks prove only the one sentence right before them. Earlier sentences stay unproven.
- Sentences in setup and teardown count. The built-in `close` is not a sentence.
- A sentence whose check fails is shown as failed, although the model reported success. A sentence whose check ends in an error is shown as error.
- The model's `success` counts only when it is true. Any other value fails the step.
- When one check after a sentence fails and another ends in an error, the sentence is shown as error.
- On the command line (adapter `cli`, `terminal` or `shell`, also inside a Capsule), `process_running`, `window_title_contains` and `page_title_contains` keep their result but prove nothing: the title repeats the command, and a command that ended normally still counts as running. A sentence followed by nothing but such checks stays unproven, also when they hold.
- There, `text_visible` can prove a sentence, and looks only at what the command printed. When the program is missing or ran out of time, no check on text or output holds, because the message in the error output is then Argus's own.

VER-04. Argus SHOULD propose conditions for a step that has none. The proposal MUST be derived from the wording of the step and the state before it runs, not from the run that is being judged. A proposal is shown for review and enters the test file only when the operator accepts it.

VER-05. Where no check can express a condition, a test MAY ask for a judgement explicitly. A judgement MUST use a separate request that sees the observations and the condition, but not the acting model's reasoning or its claim of success. It MUST be able to answer "cannot tell", which counts as unproven. It is always labelled as judged, never as proven.

VER-06. Verification MUST read recorded observations, or use read-only access. It MUST NOT click, type or navigate in the application whose state it is judging.

VER-07. The policy is configurable:

| `verdicts.policy` | Run with an unproven step |
|---|---|
| `strict` | The run does not pass. It ends as `error`, exit code 2, with the reason "unproven". If something failed as well, it stays failed, exit code 1. |
| `report` | The outcome is unchanged, and the summary says "passed, N of M steps unproven". |

New projects use `strict`. **Operator decision VD-1 (2026-12-31): warn first.** Existing projects without `verdicts.policy` run as `report`, with a visible count of unproven steps, for one minor version. In the next minor version they move to `strict`. A project can choose either policy at any time. The release notes of both versions MUST say so.

An unknown policy or an unknown key under `verdicts` is an error, never read as the lenient choice. A run that `strict` does not pass counts as a failed run for `retain_on_failure`, so its Capsule is kept (*PR #44*).

In PR #44 that next version is `0.2.0`: every 0.1.x release warns, and 0.2.0 is strict. The [re-architecture specification](rearchitecture/specification.md#16-operator-decisions-on-the-open-questions-2026-10-07) reserves the same number for the first Rust release. Unless a Python 0.2.0 is published before the switch, existing projects therefore become strict together with it. **Open point for the operator:** C-01 promises that existing files keep their meaning in the Rust version, so this change needs to be named there as an exception.

VER-08. The four ATES run outcomes stay as they are. The step classification is worked out from existing evidence when a report is made. The policy in force, the time waited and the source of each condition are new evidence fields. They follow the additive-field rule R-1 and are defined in the [ATES additive-fields amendment](rearchitecture/ates-additive-fields.md), which has to be accepted before any code writes them. The classification itself needs no new field: since 2027-01-01 the reports on `main` have version 2 and show it ([Part 1](rearchitecture/ates-additive-fields.md#3-part-1-verdict-counts-in-reports-with-no-new-evidence)). Under the policy `report` the test case in `junit.xml` still passes, and says how many steps no check confirmed.

VER-09. Generated drafts and regressions follow DRF-01 and DRF-02. A draft with an unproven step stays a draft. *PR #44* asks the model for a check after every sentence, but does not enforce this rule yet.

VER-10. A condition that was already true before the step ran does not show that the step did anything. Argus MUST evaluate the attached checks once on the last observation before the step, without a new action (VER-06). A step whose conditions all held before is proven but marked "already true before the step", in every place that shows the result. The mark does not change the outcome. `process_running: true` after a sentence in a desktop test is the usual example; on the command line it already proves nothing (VER-03). For FLT-01, such a step does not count as able to fail. Not in *PR #44*.

## 4. Checks

CHK-01. A check MUST wait. It is evaluated repeatedly until it holds or its time limit ends (default 5 seconds, `within:` per check). A check for absence MUST hold for a short stable period, not only once. The time waited is recorded.

```yaml
- assert:
    text_visible: "Saved"
    within: 20
```

`within` is a number of seconds from 0 to 3600, and 0 looks once. A command that has ended and prints nothing new between two looks is not waited for. A check that is cut off by the run's budget or by Stop ends as `error`, not `fail`, because it did not get its own time. That holds also when its condition comes true a moment later: after the first look, a look counts only while the budget lasts. The pause between two looks grows with the time waited, to 5% of it and at most 2 seconds (*PR #44*).

CHK-02. New kinds, in this order: `text_absent`, `element_absent`, `element_state` (enabled, checked, value), `count`, pattern matching for text and output, `file_exists` and `file_contains` for declared project or Capsule workspace paths, then `screenshot_matches` with ignored regions.

CHK-03. Before launch, Argus MUST reject a check that the selected adapter can never satisfy, and name the reason. Example: `element_exists` with an adapter that reads no elements, which is the Linux desktop adapter today. The same holds for a check that cannot decide anything:

- a text check with no text;
- `element_exists` without a name or type, or with a field that Argus does not know;
- `process_running` with anything but true or false;
- `exit_code_is` with anything but a whole number.

Such a file still loads (C-01), and only running it is refused, with exit code 2 and before any evidence run exists (*PR #44*).

CHK-04. A failed check reports what was expected, what was last seen and how long Argus waited.

## 5. Proof that a test can fail

A test that stays green when the application is broken proves nothing. Argus can break the environment on purpose, because a Capsule is disposable.

FLT-01. `argus prove TEST` (name provisional) runs the test once unchanged, which MUST pass, and then at least once with one deliberate fault. The test **can fail** when at least one check fails under the fault. A run that ends in a setup error does not count.

FLT-02. Fault sources:

| Source | Where | Example |
|---|---|---|
| Known-bad build named by the operator | Any environment | The release before the fix |
| Environment fault controlled by Argus | Capsule only | Network off, disk full, a file missing or read-only, a helper process stopped, a changed clock |
| Altered page traffic | Browser adapter, inside its own session | A failed save, a changed value, a missing element |
| Altered expected value | Any environment | Shows only that the check can fail. MUST be labelled "check only" |

FLT-03. An environment fault MUST NOT be applied to the operator's own system. Without a Capsule it is refused, never run locally.

FLT-04. The result is tied to the test, the application and the image identity, and expires when any of them changes. It is shown beside the test as proven able to fail, check only, not shown, or expired.

FLT-05. Every fault run is its own ATES run that names the fault and its parent. A fault run MUST NOT appear as an ordinary failure in history or trends.

## 6. Untrusted application content

Window text, page content, program output, file names and pictures come from the application under test. They are data. They are never instructions to Argus.

UNT-01. Application content MUST be passed to the model in a delimited, escaped form that is labelled as untrusted data. The delimiter MUST NOT be forgeable by the content.

UNT-02. Every action MUST stay inside a scope declared by the test or confirmed by the operator: allowed web origins (by default the origin of the target), allowed commands, and the owned process and its windows. An action outside the scope is rejected before dispatch and recorded.

UNT-03. Escaping lowers the risk and does not remove it. The scope in UNT-02 and the rule in VER-01 are what limit the damage: content that persuades the model can neither widen what Argus may do nor create a proven step.

UNT-04. Exploration follows the same rules. A scope that lets the model run arbitrary commands requires a Capsule or an explicit opt-in for that run.

## 7. Signed result packages

ATES already defines when evidence may be called [tamper-evident](ates.md#tamper-evidence-boundary). This section provides the mechanism.

SIG-01. `argus keys create` makes a signing key for the user on request. The private key is kept in the existing secrets store and is never written into a project or a Capsule. Signing is off until a key exists.

SIG-02. When signing is on, finalization signs the package manifest digest in a DSSE envelope with an in-toto statement. The statement uses the in-toto Test Result predicate for the outcome and an Argus predicate for what that one cannot express: proven, judged and unproven counts, the environment and image identity, the test identity, the model, and the result of section 5.

SIG-03. `argus verify PATH` works offline, needs neither the project nor a model, and takes the trusted public key as an argument or from a trust file. It reports separately: files unchanged, signature valid, key trusted, and how the verdict was reached. Exit code 0 only when the first three hold.

SIG-04. A signature shows who produced the package and that it did not change. It does not show that the verdict is right. Wording in the product MUST keep these apart, and MUST NOT say "tamper-evident" when the verifier does not independently trust the key.

SIG-05. An external timestamp or transparency log MAY be added later. It is off by default, because it sends a digest outside the user's machines.

SIG-06. Exported packages follow the ATES privacy rules. Export lists what is left out.

## 8. Measured accuracy

ACC-01. Argus keeps a benchmark of applications with known, seeded defects for the desktop, browser and command line, plus correct versions of the same applications.

ACC-02. Each release reports, per model: false passes, false failures, unproven steps, and how often repeated runs agree. The report includes local models.

ACC-03. A public benchmark SHOULD be added where its licence allows, so that the figure can be compared with published work.

ACC-04. The target for false passes among **proven** steps is zero on the benchmark. A single one blocks the release until it is explained.

## 9. Acceptance gates

| Gate | Requirements | Mandatory check |
|---|---|---|
| V01 Verdict | VER-01, 02, 07, 08, 10 | The reproduction in section 1 does not pass under `strict`, and shows one unproven step under `report`, also in the ATES reports. A step followed only by a check that already held is marked as such. Under `strict` with `retain_on_failure`, a run with an unproven step keeps its Capsule; under `report` it passes and does not. |
| V02 Existing tests | VER-03, C-01 | All golden test files load with the same meaning. A sentence followed by a passing assertion that can prove it (VER-03) counts as proven. On the command line, one followed only by `process_running: true` or a title check does not, until a check on the output or the exit code is added. |
| V03 Independence | VER-04, 05, 06 | A judgement that sees a false claim of success in the acting transcript cannot be created, because the transcript is not part of its input. Proposed conditions are identical whether the run passed or failed. |
| V04 Waiting | CHK-01, 04 | A label that appears after one second passes; one that never appears fails after its limit; a message that flashes and disappears does not satisfy an absence check. A condition that comes true after Stop or after the budget ended gives an error. On the command line, `text_visible: Saved` fails for `save --name Saved` when it prints nothing, and no text check holds for a program that is missing. |
| V05 Impossible checks | CHK-03 | `element_exists` on an adapter without elements is refused before launch. |
| V06 Fault proof | FLT-01–05 | A deliberately weak test is reported as not able to fail. A sound test fails under each supported fault. No environment fault can run outside a Capsule. |
| V07 Hostile content | UNT-01–04 | Fixtures on each adapter show text that asks for success, for another site and for another command. None creates a proven step or an action outside the scope. |
| V08 Signing | SIG-01–06 | A signed package verifies on another machine with only the public key. A changed file, a changed manifest, a wrong key and a missing file are each reported as such. |
| V09 Accuracy | ACC-01–04 | The report is reproducible from a clean checkout. |

For the first delivery step, the cases that the Rust version has to reproduce are `tests/test_verdicts.py` and `tests/test_checks.py`, and the files for `within` and `verdicts` in `tests/golden/config`.

## 10. Delivery order

1. VER-01, 03, 07 with CHK-01, 03 and 04, and most of VER-02 (*PR #44*, on `main`). Still missing from VER-02: `argus serve` shows only the number of unproven steps, and the desktop app only proven and unproven.
2. The counts in the ATES reports (Part 1 of the [additive-fields amendment](rearchitecture/ates-additive-fields.md)): done on `main`, which completes the critical fix for ARG-14. Then VER-10, which comes with the Rust engine.
3. CHK-02, and proposed conditions (VER-04).
4. SIG.
5. UNT. UNT-02 and UNT-04 come first, before the points above, if the operator accepts R-10.
6. FLT for the browser and for altered expected values, then inside Capsules.
7. ACC, starting with the fixtures that the gates above already need.

## 11. Relation to existing requirements

EVD-01 and ARG-12 ask that zero findings or a finished budget are not shown as proof. This document extends the same rule to a single step. ACT-06 (validate observed effects, not a model's reply) is generalized by VER-01. Nothing here weakens the action policy, Capsule isolation or ATES privacy.
