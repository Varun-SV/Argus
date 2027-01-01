# Argus ATES Test Execution Report

**Run:** `RUN-5fc81f1d59c8477fb766f39284cd7435`
**Canonical status:** `passed`
**Evidence trust:** `bound_verified`
**Report trust:** `unverified_derived`
**Plain-language steps:** 1 proven, 2 unproven

> Unproven: no check confirmed the step, only the AI model says that it worked.

> This run was recorded by Argus 0.1.8 or earlier, or by an unknown version. Its checks could hold without saying anything about the application, so "proven" means only that a check after the step passed.

> Derived view only; canonical ATES evidence remains authoritative.

## Execution / source

    {
      "adapter_type": "cli",
      "argus_version": "0.1.8",
      "configuration_commitment": {
        "canonicalization_profile": "ates-runtime-config-v1",
        "method": "hmac-sha256",
        "value": "hmac:da0358a706c96ebdd29089b047de3aa390f8c4609ea82db55ebeda8b6112fcb9",
        "verification_ref": "protected://ates-runtime-identity-key"
      },
      "environment_type": "local",
      "evidence_profile": "ates-privacy-v1",
      "execution_kind": "scripted",
      "model": "MODEL-7739a7f309cba5b10e848a97",
      "model_provider": "fake",
      "provider": "fake",
      "run_id": "RUN-5fc81f1d59c8477fb766f39284cd7435",
      "source": {
        "commitment": {
          "canonicalization_profile": "ates-runtime-scripted-source-v1",
          "method": "hmac-sha256",
          "value": "hmac:50b0cd88d6be318ab58ad34256684566d1a06f68fa68df4ace316e93131cd33a",
          "verification_ref": "protected://ates-runtime-identity-key"
        },
        "kind": "test_spec",
        "test_case_id": "TEST-84d9514a13b80850e7529ad3"
      },
      "started_at": "2026-01-01T00:00:00.270000+00:00"
    }

## Outcome

    {
      "authorization": null,
      "correction_ids": [],
      "effective_status": "passed",
      "evidence_revision": 1,
      "finalization_id": "FINAL-cc4875b290ab4729b1a538fe642de1bb",
      "finalized_at": "2026-01-01T00:00:00.328000+00:00",
      "revision": 1,
      "run_id": "RUN-5fc81f1d59c8477fb766f39284cd7435",
      "status_policy_version": "ates-status-v1",
      "supersedes_finalization_id": null,
      "verification": null
    }

## Logical steps

    [
      {
        "instruction": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.authored_text",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "step",
        "step_id": "STEP-31ddfb973d1d437b9e7aeac2ede8f501"
      },
      {
        "instruction": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.authored_text",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "step",
        "step_id": "STEP-802d6148cb8f447fbc67952c965aa632"
      },
      {
        "instruction": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.authored_text",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "assert",
        "step_id": "STEP-bdba485f3f694a6fb336f9d33526a4dc"
      },
      {
        "instruction": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.authored_text",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "step",
        "step_id": "STEP-3b29af089b6d40b89e72ab19c06e7890"
      },
      {
        "instruction": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.authored_text",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "assert",
        "step_id": "STEP-3bbf35e59f3447c2861ba842a1387ee0"
      }
    ]

## Plain-language step results

    {
      "counts": {
        "error": 0,
        "failed": 0,
        "not_classified": 0,
        "not_run": 0,
        "proven": 1,
        "unproven": 2
      },
      "note": "This run was recorded by Argus 0.1.8 or earlier, or by an unknown version. Its checks could hold without saying anything about the application, so \"proven\" means only that a check after the step passed.",
      "rules": "argus-step-verdicts-v1",
      "steps": [
        {
          "assertion_ids": [],
          "kind": "step",
          "position": 1,
          "result": "unproven",
          "step_id": "STEP-31ddfb973d1d437b9e7aeac2ede8f501"
        },
        {
          "assertion_ids": [
            "ASSERT-a4c5d63b0a4a45128adcc8bb315f1498"
          ],
          "kind": "step",
          "position": 2,
          "result": "unproven",
          "step_id": "STEP-802d6148cb8f447fbc67952c965aa632"
        },
        {
          "assertion_ids": [
            "ASSERT-2b78035e57ff4925bb767661a97cfcc7"
          ],
          "kind": "step",
          "position": 4,
          "result": "proven",
          "step_id": "STEP-3b29af089b6d40b89e72ab19c06e7890"
        }
      ]
    }

## Attempt history

    [
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.281000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.276000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-6e032c40393448d8bb610bf1da49d17f",
        "step_id": "STEP-31ddfb973d1d437b9e7aeac2ede8f501"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.291000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.286000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-96019a9a513e4a52a4d03db4ea2b92fd",
        "step_id": "STEP-802d6148cb8f447fbc67952c965aa632"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.301000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.296000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-e4e36cab09804b56b9680967197aea0a",
        "step_id": "STEP-bdba485f3f694a6fb336f9d33526a4dc"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.311000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.306000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-0c434b350fee452895c7ef47035a7165",
        "step_id": "STEP-3b29af089b6d40b89e72ab19c06e7890"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.321000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.316000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-8f7a566582ae4b78a8b51bcdac0897aa",
        "step_id": "STEP-3bbf35e59f3447c2861ba842a1387ee0"
      }
    ]

## Assertions

    [
      {
        "actual": {
          "disposition": "suppressed",
          "protected_ref": null,
          "reason": "privacy.target_generated",
          "secret_refs": [],
          "value": null
        },
        "assertion_id": "ASSERT-a4c5d63b0a4a45128adcc8bb315f1498",
        "expected": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.assertion_value",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "text_visible",
        "method": "deterministic.adapter_observation",
        "observation_id": "OBS-a84c425a6aca439d9d8de19b401fc6a4",
        "required": true,
        "requirement": null,
        "result": "passed",
        "step_attempt_id": "STEPATT-e4e36cab09804b56b9680967197aea0a",
        "step_id": "STEP-bdba485f3f694a6fb336f9d33526a4dc"
      },
      {
        "actual": {
          "disposition": "suppressed",
          "protected_ref": null,
          "reason": "privacy.target_generated",
          "secret_refs": [],
          "value": null
        },
        "assertion_id": "ASSERT-2b78035e57ff4925bb767661a97cfcc7",
        "expected": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.assertion_value",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "exit_code_is",
        "method": "deterministic.adapter_observation",
        "observation_id": "OBS-1fbb6364ce7b4e808f28bd282cb852a0",
        "required": true,
        "requirement": null,
        "result": "passed",
        "step_attempt_id": "STEPATT-8f7a566582ae4b78a8b51bcdac0897aa",
        "step_id": "STEP-3bbf35e59f3447c2861ba842a1387ee0"
      }
    ]

## Observations

    [
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.278000+00:00",
        "facts": {
          "dialog_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "dialogs": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "element_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "has_error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "has_stderr": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_stdout": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "process_alive": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "screenshot_present": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "stderr": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "stdout": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "ui_tree": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "window_title": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          }
        },
        "observation_id": "OBS-3388d616f9854448a6cfc28aa109c3be",
        "source": "cli",
        "step_attempt_id": "STEPATT-6e032c40393448d8bb610bf1da49d17f"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.288000+00:00",
        "facts": {
          "dialog_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "dialogs": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "element_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "has_error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "has_stderr": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_stdout": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "process_alive": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "screenshot_present": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "stderr": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "stdout": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "ui_tree": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "window_title": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          }
        },
        "observation_id": "OBS-d453fd7f972b4db4a4b1a390ee553b6a",
        "source": "cli",
        "step_attempt_id": "STEPATT-96019a9a513e4a52a4d03db4ea2b92fd"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.298000+00:00",
        "facts": {
          "dialog_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "dialogs": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "element_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "has_error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "has_stderr": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_stdout": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "process_alive": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "screenshot_present": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "stderr": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "stdout": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "ui_tree": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "window_title": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          }
        },
        "observation_id": "OBS-a84c425a6aca439d9d8de19b401fc6a4",
        "source": "cli",
        "step_attempt_id": "STEPATT-e4e36cab09804b56b9680967197aea0a"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.308000+00:00",
        "facts": {
          "dialog_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "dialogs": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "element_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "has_error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "has_stderr": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_stdout": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "process_alive": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "screenshot_present": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "stderr": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "stdout": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "ui_tree": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "window_title": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          }
        },
        "observation_id": "OBS-55b9e6ede83b4a5687dc6ba70a7b9a5e",
        "source": "cli",
        "step_attempt_id": "STEPATT-0c434b350fee452895c7ef47035a7165"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.318000+00:00",
        "facts": {
          "dialog_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "dialogs": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "element_count": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": 0
          },
          "error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "has_error": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "has_stderr": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_stdout": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "has_url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "process_alive": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": true
          },
          "screenshot_present": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": false
          },
          "stderr": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "stdout": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "ui_tree": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "url": {
            "disposition": "safe",
            "protected_ref": null,
            "reason": null,
            "secret_refs": [],
            "value": null
          },
          "window_title": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          }
        },
        "observation_id": "OBS-1fbb6364ce7b4e808f28bd282cb852a0",
        "source": "cli",
        "step_attempt_id": "STEPATT-8f7a566582ae4b78a8b51bcdac0897aa"
      }
    ]

## Artifacts (inert references only)

    []

## Findings

    []

## Failures / ambiguous outcomes

    []

## Requirement traceability

    []

## Approvals

    {
      "records": [],
      "verified_effective_approval_count": 0
    }

## Audit

    {
      "local_chain_state": "locally_chain_verified",
      "records": [
        {
          "actor": "argus.finalizer",
          "audit_id": "AUDIT-5ca62ab82ece422794365eda0c133e0d",
          "dedupe_key": "finalization:FINAL-cc4875b290ab4729b1a538fe642de1bb",
          "details": {
            "effective_status": "passed",
            "evidence_revision": 1,
            "finalization_id": "FINAL-cc4875b290ab4729b1a538fe642de1bb",
            "manifest_digest": "sha256:a174c7cb04bddf810a322b91703528a974b73df755a2bd6f750c66a38ca6f814",
            "revision": 1,
            "run_id": "RUN-5fc81f1d59c8477fb766f39284cd7435"
          },
          "event_type": "finalization.bound",
          "ledger_version": "ates-audit-ledger-v1",
          "occurred_at": "2026-01-01T00:00:00.328000+00:00",
          "previous_record_digest": null
        }
      ],
      "trust_note": "The local chain is not an external tamper-evidence boundary."
    }

## Timeline

    [
      {
        "event_id": "EVT-bece83731e6a4855a0df37914855747e",
        "event_type": "RUN_STARTED",
        "occurred_at": "2026-01-01T00:00:00.271000+00:00",
        "sequence": 1
      },
      {
        "event_id": "EVT-268cf45609c54591a1b8dbb6c6c6ab4f",
        "event_type": "ENVIRONMENT_PREPARED",
        "occurred_at": "2026-01-01T00:00:00.272000+00:00",
        "sequence": 2
      },
      {
        "event_id": "EVT-ce5d2acf5a4a44f4b4fb58e5da7547a8",
        "event_type": "TARGET_LAUNCHED",
        "occurred_at": "2026-01-01T00:00:00.273000+00:00",
        "sequence": 3
      },
      {
        "event_id": "EVT-9e86e1993c0841ceaaa5317b82497266",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.277000+00:00",
        "sequence": 4
      },
      {
        "event_id": "EVT-efb458c1083b4783a5d2ca7538d074a2",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.279000+00:00",
        "sequence": 5
      },
      {
        "event_id": "EVT-1d9d614fd4ed4254a2f36c272a38c4c1",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.282000+00:00",
        "sequence": 6
      },
      {
        "event_id": "EVT-9ecc13222709450dba6254da5222f059",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.287000+00:00",
        "sequence": 7
      },
      {
        "event_id": "EVT-adcacfba9c41458f9f9d75673ab6f606",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.289000+00:00",
        "sequence": 8
      },
      {
        "event_id": "EVT-65cf7af271fe428686335d1acae344e6",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.292000+00:00",
        "sequence": 9
      },
      {
        "event_id": "EVT-8afa4d559aa44bb19dae256df6d18d4b",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.297000+00:00",
        "sequence": 10
      },
      {
        "event_id": "EVT-a4602ee7e29a44678072e177f49ec041",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.299000+00:00",
        "sequence": 11
      },
      {
        "event_id": "EVT-64cc89abe17146d1b3fcbd408c84bc65",
        "event_type": "ASSERTION_EVALUATED",
        "occurred_at": "2026-01-01T00:00:00.300000+00:00",
        "sequence": 12
      },
      {
        "event_id": "EVT-f5b07dfec71d4bf4bc846509bf9e6ce1",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.302000+00:00",
        "sequence": 13
      },
      {
        "event_id": "EVT-b7626c1d60b647f0b9fccd5522c23023",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.307000+00:00",
        "sequence": 14
      },
      {
        "event_id": "EVT-87e88d1ed09a49ceb21d8a984c1ac377",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.309000+00:00",
        "sequence": 15
      },
      {
        "event_id": "EVT-35e78f18e9ca4deba984c730566f5303",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.312000+00:00",
        "sequence": 16
      },
      {
        "event_id": "EVT-6eeaec1027924788bc5ba7c8eb3b0e41",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.317000+00:00",
        "sequence": 17
      },
      {
        "event_id": "EVT-5750c85a71ae456193cdee2cd5b7c7fe",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.319000+00:00",
        "sequence": 18
      },
      {
        "event_id": "EVT-54a70f5d1ac6473b94394111c4a8afc9",
        "event_type": "ASSERTION_EVALUATED",
        "occurred_at": "2026-01-01T00:00:00.320000+00:00",
        "sequence": 19
      },
      {
        "event_id": "EVT-a6bbc8c8473f44079e7a2db2c7caf13b",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.322000+00:00",
        "sequence": 20
      },
      {
        "event_id": "EVT-2d405fa153eb45ee910cb34df3bed643",
        "event_type": "TARGET_CLOSED",
        "occurred_at": "2026-01-01T00:00:00.324000+00:00",
        "sequence": 21
      },
      {
        "event_id": "EVT-035dc3e3b6284b6db6ff293252ebeda9",
        "event_type": "ENVIRONMENT_RELEASED",
        "occurred_at": "2026-01-01T00:00:00.326000+00:00",
        "sequence": 22
      },
      {
        "event_id": "EVT-4825ded1fcad4395a97b65cf53fc5ed7",
        "event_type": "RUN_MARKED_INCOMPLETE",
        "occurred_at": "2026-01-01T00:00:00.327000+00:00",
        "sequence": 23
      },
      {
        "event_id": "EVT-81c753c6a3c64c7599304a500b6d4761",
        "event_type": "RUN_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.328000+00:00",
        "sequence": 24
      }
    ]

## Integrity / source binding

    {
      "detached_ledger_snapshot": {
        "freshness_note": "These entries identify the detached-ledger state used to render this report. A member may be explicitly absent; present-member digests do not prove the files are still current. Call verify_report_bundle().",
        "members": [
          {
            "path": "approvals.jsonl",
            "sha256": "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "size_bytes": 0,
            "state": "present"
          },
          {
            "path": "audit.jsonl",
            "sha256": "sha256:f22bc953c73cb64a62dc3964609134c6741ed632e13832856d04a08846b58bf9",
            "size_bytes": 574,
            "state": "present"
          }
        ],
        "snapshot_version": "ates-detached-ledger-snapshot-v1"
      },
      "evidence_manifest_path": "manifests/manifest-0001.json",
      "evidence_manifest_sha256": "sha256:a174c7cb04bddf810a322b91703528a974b73df755a2bd6f750c66a38ca6f814",
      "evidence_revision": 1,
      "finalization_id": "FINAL-cc4875b290ab4729b1a538fe642de1bb",
      "run_id": "RUN-5fc81f1d59c8477fb766f39284cd7435"
    }
