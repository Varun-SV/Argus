# Recorded steps specification

Version: **v0.1 / DRAFT for operator review.** Date: 2026-12-31.

**Status: proposed. Nothing in this document is implemented.** It covers GAP-06 of the [gap analysis](gap-analysis.md) and depends on [trusted verdicts](trusted-verdicts.md). It is proposed for the Rust version, in phase P4 ([Amendment C](rearchitecture/specification.md#194-which-phase-each-gap-belongs-to)).

Keywords MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. Purpose

Today every plain-language step calls the model on every run. Runs cost tokens, take longer, can follow a different path each time, and stop when no model is available. Argus should use the model to learn a step once, and again only when the application changed.

## 2. Requirements

REC-01. After a **proven** step, Argus MAY record the actions that led to it: the action, a description of its target that survives small changes (role, name, nearby text, structure), and a fingerprint of the state it started from. Actions from unproven, judged or failed steps MUST NOT be recorded.

REC-02. On a later run, a recorded step is replayed without calling the model when its starting state matches and every target resolves to exactly one element. Coordinates alone MUST NOT be enough for a match, except for an adapter that reads no elements, and then the recording is marked "coordinates".

REC-03. Checks are always evaluated live. A check result MUST NOT be recorded or reused.

REC-04. When a recorded step no longer matches or its checks fail, Argus falls back to the model for that step only. If the step is then proven, it is marked **healed** and the changed recording is offered as a difference to review. Healing MUST NOT change a check, an expected value or the scope of allowed actions.

REC-05. Recordings are stored in `.argus/recordings/`, one readable file per test, so that they can be reviewed and committed. Typed secrets are stored only as `SECRET://` references. Other typed text follows the ATES privacy policy.

REC-06. A recording is bound to the step text, the target, the adapter and the format version. A change to any of them makes it stale.

REC-07. `argus run --replay auto|only|off` (names provisional):

| Mode | Behaviour |
|---|---|
| `auto` | Replay where possible, otherwise ask the model |
| `only` | Never call a model. A step that cannot be replayed ends as an error. For CI and offline PCs |
| `off` | Today's behaviour |

REC-08. Replayed actions pass through the same action schema, policy, dispatch commitment and evidence as model actions. Evidence states whether an action came from a recording or from the model. This is an additive field under R-1.

REC-09. `argus prove` ([FLT](trusted-verdicts.md#5-proof-that-a-test-can-fail)) SHOULD use `only`, so that a fault cannot be worked around by the model.

## 3. Acceptance gates

| Gate | Check |
|---|---|
| R01 | A test with checks passes in `only` mode with no provider configured, and takes the same actions in ten runs. |
| R02 | Moving a button and renaming its container replays. Renaming the button heals once and offers a difference. |
| R03 | Removing the feature fails the test in every mode. Healing never turns it green. |
| R04 | Two identical buttons never lead to a guess: the step is not replayed. |
| R05 | No recording contains a typed secret. |
| R06 | An unproven step leaves no recording. |

## 4. Out of scope

Exporting tests as Playwright or Appium code, and recording a person's clicks. Both can be added later on the same format.
