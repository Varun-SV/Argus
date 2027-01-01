# Argus ATES Test Execution Report

**Run:** `RUN-d19d87d0759442a0ae6cc5d73da439c3`
**Canonical status:** `failed`
**Evidence trust:** `bound_verified`
**Report trust:** `unverified_derived`
**Plain-language steps:** 2 proven, 2 unproven, 1 failed, 2 not classified

> Unproven: no check confirmed the step, only the AI model says that it worked.

> Not classified: a teardown step without a check, such as closing the application.

> Derived view only; canonical ATES evidence remains authoritative.

## Execution / source

    {
      "adapter_type": "cli",
      "argus_version": "0.1.13",
      "configuration_commitment": {
        "canonicalization_profile": "ates-runtime-config-v1",
        "method": "hmac-sha256",
        "value": "hmac:1749400af0782f1d214cfb4ee58b9bcedc296da59a62a333e6f44f832067a330",
        "verification_ref": "protected://ates-runtime-identity-key"
      },
      "environment_type": "local",
      "evidence_profile": "ates-privacy-v1",
      "execution_kind": "scripted",
      "model": "MODEL-9a8ceb413f2c909994bbf764",
      "model_provider": "fake",
      "provider": "fake",
      "run_id": "RUN-d19d87d0759442a0ae6cc5d73da439c3",
      "source": {
        "commitment": {
          "canonicalization_profile": "ates-runtime-scripted-source-v1",
          "method": "hmac-sha256",
          "value": "hmac:57be11ac7a45cc9027c314f0a2ed581f5bbdce0e62e120b66ad77c42e4aafa84",
          "verification_ref": "protected://ates-runtime-identity-key"
        },
        "kind": "test_spec",
        "test_case_id": "TEST-3ae7b301ebe23946390f3e73"
      },
      "started_at": "2026-01-01T00:00:00.138000+00:00"
    }

## Outcome

    {
      "authorization": null,
      "correction_ids": [],
      "effective_status": "failed",
      "evidence_revision": 1,
      "finalization_id": "FINAL-d9bdc109741744a18a84c8b22cc274f8",
      "finalized_at": "2026-01-01T00:00:00.254000+00:00",
      "revision": 1,
      "run_id": "RUN-d19d87d0759442a0ae6cc5d73da439c3",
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
        "step_id": "STEP-1a96210945204b4db65987851f9922c7"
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
        "step_id": "STEP-f301e2f784694f0593c55015d96ce147"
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
        "step_id": "STEP-28804e354de24cbcb02d439f7bf8d684"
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
        "step_id": "STEP-1a2a413b7576410db1cae115ec5ed236"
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
        "step_id": "STEP-b2c635128f0f42c8a23e8ee96f2a46ce"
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
        "step_id": "STEP-37e42aaab7574ab4801b14378091a2bd"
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
        "step_id": "STEP-aa6ac52f088e41f5bb4330eb1a4cb0b8"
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
        "step_id": "STEP-684e0dd44fa543cb8b27e136a493654a"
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
        "step_id": "STEP-592f02a3a70247608423790e66aeca28"
      },
      {
        "instruction": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.authored_text",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "teardown",
        "step_id": "STEP-b9a441206fe44e92a5f4fe57150dc6d5"
      },
      {
        "instruction": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.authored_text",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "teardown",
        "step_id": "STEP-1f1e547871cd4144b76fe6896a4efbc8"
      }
    ]

## Plain-language step results

    {
      "counts": {
        "error": 0,
        "failed": 1,
        "not_classified": 2,
        "not_run": 0,
        "proven": 2,
        "unproven": 2
      },
      "note": null,
      "rules": "argus-step-verdicts-v1",
      "steps": [
        {
          "assertion_ids": [],
          "kind": "step",
          "position": 1,
          "result": "unproven",
          "step_id": "STEP-1a96210945204b4db65987851f9922c7"
        },
        {
          "assertion_ids": [
            "ASSERT-04c4c08258374f0489d57f7ca9c6c9f4"
          ],
          "kind": "step",
          "position": 2,
          "result": "unproven",
          "step_id": "STEP-f301e2f784694f0593c55015d96ce147"
        },
        {
          "assertion_ids": [
            "ASSERT-f9826123429d4c8d9100761311fd7c15"
          ],
          "kind": "step",
          "position": 4,
          "result": "proven",
          "step_id": "STEP-1a2a413b7576410db1cae115ec5ed236"
        },
        {
          "assertion_ids": [
            "ASSERT-a21fe12bc26148eab7124815b504a1bd"
          ],
          "kind": "step",
          "position": 6,
          "result": "proven",
          "step_id": "STEP-37e42aaab7574ab4801b14378091a2bd"
        },
        {
          "assertion_ids": [
            "ASSERT-8b41075659ce40dcb7b3b3f2e773d79b"
          ],
          "kind": "step",
          "position": 8,
          "result": "failed",
          "step_id": "STEP-684e0dd44fa543cb8b27e136a493654a"
        },
        {
          "assertion_ids": [],
          "kind": "teardown",
          "position": 10,
          "result": "not_classified",
          "step_id": "STEP-b9a441206fe44e92a5f4fe57150dc6d5"
        },
        {
          "assertion_ids": [],
          "kind": "teardown",
          "position": 11,
          "result": "not_classified",
          "step_id": "STEP-1f1e547871cd4144b76fe6896a4efbc8"
        }
      ]
    }

## Attempt history

    [
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.149000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.144000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-a45ed81f91da44b9adb9a66788463ef7",
        "step_id": "STEP-1a96210945204b4db65987851f9922c7"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.159000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.154000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-43b3ed3f32e045b9b7541ab33eae2801",
        "step_id": "STEP-f301e2f784694f0593c55015d96ce147"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.169000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.164000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-a2b8e1a8494842b9a85079fc15c1dbfa",
        "step_id": "STEP-28804e354de24cbcb02d439f7bf8d684"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.179000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.174000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-000ddb9cf4cc42d1b609b6c9336b58a7",
        "step_id": "STEP-1a2a413b7576410db1cae115ec5ed236"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.189000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.184000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-d7e7976afe8c45cab72dd8e50307d75a",
        "step_id": "STEP-b2c635128f0f42c8a23e8ee96f2a46ce"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.199000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.194000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-3b77bbc7819a4131b430715af031499d",
        "step_id": "STEP-37e42aaab7574ab4801b14378091a2bd"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.209000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.204000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-6edae4314e1048438ad1da90a9f1d551",
        "step_id": "STEP-aa6ac52f088e41f5bb4330eb1a4cb0b8"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.219000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.214000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-a66a8b80fe3e4c7b9c5a9279c32b3fcc",
        "step_id": "STEP-684e0dd44fa543cb8b27e136a493654a"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.230000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.224000+00:00",
        "status": "failed",
        "step_attempt_id": "STEPATT-821791dab56b432a8aaaece66570b482",
        "step_id": "STEP-592f02a3a70247608423790e66aeca28"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.240000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.235000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-48f7e9e697274a1ba0723c9814e10394",
        "step_id": "STEP-b9a441206fe44e92a5f4fe57150dc6d5"
      },
      {
        "attempt": 1,
        "ended_at": "2026-01-01T00:00:00.247000+00:00",
        "retry_reason": null,
        "started_at": "2026-01-01T00:00:00.245000+00:00",
        "status": "passed",
        "step_attempt_id": "STEPATT-24a40d678b5e42669b7344f5fc2316a4",
        "step_id": "STEP-1f1e547871cd4144b76fe6896a4efbc8"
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
        "assertion_id": "ASSERT-04c4c08258374f0489d57f7ca9c6c9f4",
        "expected": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.assertion_value",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "process_running",
        "method": "deterministic.adapter_observation",
        "observation_id": "OBS-4c0a3da53a4c4e619661c1dd2e7f1446",
        "required": true,
        "requirement": null,
        "result": "passed",
        "step_attempt_id": "STEPATT-a2b8e1a8494842b9a85079fc15c1dbfa",
        "step_id": "STEP-28804e354de24cbcb02d439f7bf8d684"
      },
      {
        "actual": {
          "disposition": "suppressed",
          "protected_ref": null,
          "reason": "privacy.target_generated",
          "secret_refs": [],
          "value": null
        },
        "assertion_id": "ASSERT-f9826123429d4c8d9100761311fd7c15",
        "expected": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.assertion_value",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "text_visible",
        "method": "deterministic.adapter_observation",
        "observation_id": "OBS-df256b6b02fe4b2ea8a7821dce60732f",
        "required": true,
        "requirement": null,
        "result": "passed",
        "step_attempt_id": "STEPATT-d7e7976afe8c45cab72dd8e50307d75a",
        "step_id": "STEP-b2c635128f0f42c8a23e8ee96f2a46ce"
      },
      {
        "actual": {
          "disposition": "suppressed",
          "protected_ref": null,
          "reason": "privacy.target_generated",
          "secret_refs": [],
          "value": null
        },
        "assertion_id": "ASSERT-a21fe12bc26148eab7124815b504a1bd",
        "expected": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.assertion_value",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "exit_code_is",
        "method": "deterministic.adapter_observation",
        "observation_id": "OBS-ef49f991aa8542068777bfe0136ec832",
        "required": true,
        "requirement": null,
        "result": "passed",
        "step_attempt_id": "STEPATT-6edae4314e1048438ad1da90a9f1d551",
        "step_id": "STEP-aa6ac52f088e41f5bb4330eb1a4cb0b8"
      },
      {
        "actual": {
          "disposition": "suppressed",
          "protected_ref": null,
          "reason": "privacy.target_generated",
          "secret_refs": [],
          "value": null
        },
        "assertion_id": "ASSERT-8b41075659ce40dcb7b3b3f2e773d79b",
        "expected": {
          "disposition": "redacted",
          "protected_ref": null,
          "reason": "privacy.assertion_value",
          "secret_refs": [],
          "value": "<redacted>"
        },
        "kind": "stdout_contains",
        "method": "deterministic.adapter_observation",
        "observation_id": "OBS-fc0dd234529b487da094df8f80cd0955",
        "required": true,
        "requirement": null,
        "result": "failed",
        "step_attempt_id": "STEPATT-821791dab56b432a8aaaece66570b482",
        "step_id": "STEP-592f02a3a70247608423790e66aeca28"
      }
    ]

## Observations

    [
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.146000+00:00",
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
        "observation_id": "OBS-abee7a69257f40bc9384774d2d052f41",
        "source": "cli",
        "step_attempt_id": "STEPATT-a45ed81f91da44b9adb9a66788463ef7"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.156000+00:00",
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
        "observation_id": "OBS-8a8ba167539544d68a46ee37bc9bfa14",
        "source": "cli",
        "step_attempt_id": "STEPATT-43b3ed3f32e045b9b7541ab33eae2801"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.166000+00:00",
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
        "observation_id": "OBS-4c0a3da53a4c4e619661c1dd2e7f1446",
        "source": "cli",
        "step_attempt_id": "STEPATT-a2b8e1a8494842b9a85079fc15c1dbfa"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.176000+00:00",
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
        "observation_id": "OBS-91feda968ecb47babd1d4b0a3b687b9f",
        "source": "cli",
        "step_attempt_id": "STEPATT-000ddb9cf4cc42d1b609b6c9336b58a7"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.186000+00:00",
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
        "observation_id": "OBS-df256b6b02fe4b2ea8a7821dce60732f",
        "source": "cli",
        "step_attempt_id": "STEPATT-d7e7976afe8c45cab72dd8e50307d75a"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.196000+00:00",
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
        "observation_id": "OBS-ad9b39084331418184223bbbcfa31aac",
        "source": "cli",
        "step_attempt_id": "STEPATT-3b77bbc7819a4131b430715af031499d"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.206000+00:00",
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
        "observation_id": "OBS-ef49f991aa8542068777bfe0136ec832",
        "source": "cli",
        "step_attempt_id": "STEPATT-6edae4314e1048438ad1da90a9f1d551"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.216000+00:00",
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
        "observation_id": "OBS-53cde27c385d43129c606c2e02d14755",
        "source": "cli",
        "step_attempt_id": "STEPATT-a66a8b80fe3e4c7b9c5a9279c32b3fcc"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.226000+00:00",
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
        "observation_id": "OBS-fc0dd234529b487da094df8f80cd0955",
        "source": "cli",
        "step_attempt_id": "STEPATT-821791dab56b432a8aaaece66570b482"
      },
      {
        "capture_policy": "ates-privacy-v1",
        "captured_at": "2026-01-01T00:00:00.237000+00:00",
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
        "observation_id": "OBS-a81304fddafd4d2d85f2fb1fda0d50c1",
        "source": "cli",
        "step_attempt_id": "STEPATT-48f7e9e697274a1ba0723c9814e10394"
      }
    ]

## Artifacts (inert references only)

    [
      {
        "sequence": 33,
        "suppressed": {
          "artifact_id": "ART-164bb95621054a6a9d8682b68683b095",
          "capture_policy": "ates-artifact-v1",
          "context": "failure_screenshot",
          "kind": "screenshot",
          "reason": "artifact.screenshot_unavailable",
          "step_attempt_id": "STEPATT-821791dab56b432a8aaaece66570b482"
        }
      }
    ]

## Findings

    []

## Failures / ambiguous outcomes

    [
      {
        "record": {
          "actual": {
            "disposition": "suppressed",
            "protected_ref": null,
            "reason": "privacy.target_generated",
            "secret_refs": [],
            "value": null
          },
          "assertion_id": "ASSERT-8b41075659ce40dcb7b3b3f2e773d79b",
          "expected": {
            "disposition": "redacted",
            "protected_ref": null,
            "reason": "privacy.assertion_value",
            "secret_refs": [],
            "value": "<redacted>"
          },
          "kind": "stdout_contains",
          "method": "deterministic.adapter_observation",
          "observation_id": "OBS-fc0dd234529b487da094df8f80cd0955",
          "required": true,
          "requirement": null,
          "result": "failed",
          "step_attempt_id": "STEPATT-821791dab56b432a8aaaece66570b482",
          "step_id": "STEP-592f02a3a70247608423790e66aeca28"
        },
        "sequence": 34,
        "type": "assertion"
      },
      {
        "record": {
          "attempt": 1,
          "ended_at": "2026-01-01T00:00:00.230000+00:00",
          "retry_reason": null,
          "started_at": "2026-01-01T00:00:00.224000+00:00",
          "status": "failed",
          "step_attempt_id": "STEPATT-821791dab56b432a8aaaece66570b482",
          "step_id": "STEP-592f02a3a70247608423790e66aeca28"
        },
        "sequence": 35,
        "type": "step_attempt"
      },
      {
        "execution_result": "fail",
        "reason": "runtime.finalization_pending",
        "sequence": 43,
        "type": "run_incomplete"
      }
    ]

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
          "audit_id": "AUDIT-8eb3d5391a4e497780ad14eb76904a5b",
          "dedupe_key": "finalization:FINAL-d9bdc109741744a18a84c8b22cc274f8",
          "details": {
            "effective_status": "failed",
            "evidence_revision": 1,
            "finalization_id": "FINAL-d9bdc109741744a18a84c8b22cc274f8",
            "manifest_digest": "sha256:386cdb586ad5129063f8d9e0a391f51d00898e05dfb9ed0a838112540ea75deb",
            "revision": 1,
            "run_id": "RUN-d19d87d0759442a0ae6cc5d73da439c3"
          },
          "event_type": "finalization.bound",
          "ledger_version": "ates-audit-ledger-v1",
          "occurred_at": "2026-01-01T00:00:00.254000+00:00",
          "previous_record_digest": null
        }
      ],
      "trust_note": "The local chain is not an external tamper-evidence boundary."
    }

## Timeline

    [
      {
        "event_id": "EVT-6a813e51a0bc4f1e84610097881543b3",
        "event_type": "RUN_STARTED",
        "occurred_at": "2026-01-01T00:00:00.139000+00:00",
        "sequence": 1
      },
      {
        "event_id": "EVT-069fa7f8ec7b41ae8eec1729c9bc575f",
        "event_type": "ENVIRONMENT_PREPARED",
        "occurred_at": "2026-01-01T00:00:00.140000+00:00",
        "sequence": 2
      },
      {
        "event_id": "EVT-cdff11a3f0ce4603a98f7588f734d14e",
        "event_type": "TARGET_LAUNCHED",
        "occurred_at": "2026-01-01T00:00:00.141000+00:00",
        "sequence": 3
      },
      {
        "event_id": "EVT-3f82902df5f44996b4aa7a18fab95e2d",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.145000+00:00",
        "sequence": 4
      },
      {
        "event_id": "EVT-e648a401ca3044c1a517c91165db7cfc",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.147000+00:00",
        "sequence": 5
      },
      {
        "event_id": "EVT-c8baf7d326ab4251bada3af8ca46a800",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.150000+00:00",
        "sequence": 6
      },
      {
        "event_id": "EVT-4892a98255ba46c4ab902b6ef5e13265",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.155000+00:00",
        "sequence": 7
      },
      {
        "event_id": "EVT-059a903e2e0e424e807b0c006f4ea995",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.157000+00:00",
        "sequence": 8
      },
      {
        "event_id": "EVT-0b372b352f1d486b9345b4cbc9692e9e",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.160000+00:00",
        "sequence": 9
      },
      {
        "event_id": "EVT-c5d4aa79bc694083ac8593884dcc232f",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.165000+00:00",
        "sequence": 10
      },
      {
        "event_id": "EVT-f02c7c33b1d24504971a35de9fcbdb95",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.167000+00:00",
        "sequence": 11
      },
      {
        "event_id": "EVT-a06868ceaccc42d1bb069402d6c2bb56",
        "event_type": "ASSERTION_EVALUATED",
        "occurred_at": "2026-01-01T00:00:00.168000+00:00",
        "sequence": 12
      },
      {
        "event_id": "EVT-d739351097994fd1aeb682444fadbc8e",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.170000+00:00",
        "sequence": 13
      },
      {
        "event_id": "EVT-1292c350157f402280238ae26b7f9e46",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.175000+00:00",
        "sequence": 14
      },
      {
        "event_id": "EVT-7135992813f04be4b0b028cfef2722d7",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.177000+00:00",
        "sequence": 15
      },
      {
        "event_id": "EVT-58445a4b4d3c404eaca9d991a0464d62",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.180000+00:00",
        "sequence": 16
      },
      {
        "event_id": "EVT-2e3f6016d08c4ae2a7c09fb99be69d3e",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.185000+00:00",
        "sequence": 17
      },
      {
        "event_id": "EVT-355ceb9a419e4e41897815314aa44f29",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.187000+00:00",
        "sequence": 18
      },
      {
        "event_id": "EVT-d0a1e0e340304e46b5fc934b8369eddb",
        "event_type": "ASSERTION_EVALUATED",
        "occurred_at": "2026-01-01T00:00:00.188000+00:00",
        "sequence": 19
      },
      {
        "event_id": "EVT-d05c2fda9f23462d842e91b4eaae7e38",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.190000+00:00",
        "sequence": 20
      },
      {
        "event_id": "EVT-9843a9b6cd6e44208162f7aac8032f18",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.195000+00:00",
        "sequence": 21
      },
      {
        "event_id": "EVT-fef4960676f14aecbdb97a2aba6c1f79",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.197000+00:00",
        "sequence": 22
      },
      {
        "event_id": "EVT-d8a38b0ee0f74aa3a1a05a228072c687",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.200000+00:00",
        "sequence": 23
      },
      {
        "event_id": "EVT-79480848017d4be8a35dbf8c337d24c8",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.205000+00:00",
        "sequence": 24
      },
      {
        "event_id": "EVT-97fe66652d324c5eb802de1aff2eca2f",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.207000+00:00",
        "sequence": 25
      },
      {
        "event_id": "EVT-1f217fdff43f45a1a4f2698d1d755b66",
        "event_type": "ASSERTION_EVALUATED",
        "occurred_at": "2026-01-01T00:00:00.208000+00:00",
        "sequence": 26
      },
      {
        "event_id": "EVT-6fbef06f4d6644679bc79f049b578e00",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.210000+00:00",
        "sequence": 27
      },
      {
        "event_id": "EVT-86573b1b5b69454ebbeb63d920c2f3ae",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.215000+00:00",
        "sequence": 28
      },
      {
        "event_id": "EVT-7012b2aa85644459ae1891c64528e4ea",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.217000+00:00",
        "sequence": 29
      },
      {
        "event_id": "EVT-618cf37d290b4a00b834d0c92e290d9c",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.220000+00:00",
        "sequence": 30
      },
      {
        "event_id": "EVT-52a9bbe02a7d43c2b1581355d8516924",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.225000+00:00",
        "sequence": 31
      },
      {
        "event_id": "EVT-762bf2a352364faead02b2f530f65d15",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.227000+00:00",
        "sequence": 32
      },
      {
        "event_id": "EVT-7302740d9212476fa55431a335e425cd",
        "event_type": "ARTIFACT_SUPPRESSED",
        "occurred_at": "2026-01-01T00:00:00.228000+00:00",
        "sequence": 33
      },
      {
        "event_id": "EVT-3e13f2ae2bb540cbaa37542a1a7e0a06",
        "event_type": "ASSERTION_EVALUATED",
        "occurred_at": "2026-01-01T00:00:00.229000+00:00",
        "sequence": 34
      },
      {
        "event_id": "EVT-3298fcc709c445cf83b9259b65293823",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.231000+00:00",
        "sequence": 35
      },
      {
        "event_id": "EVT-365d936f82d144788b4bf6d46d779b09",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.236000+00:00",
        "sequence": 36
      },
      {
        "event_id": "EVT-d82a3ddb11b24647a45a2a7718de98cc",
        "event_type": "OBSERVATION_CAPTURED",
        "occurred_at": "2026-01-01T00:00:00.238000+00:00",
        "sequence": 37
      },
      {
        "event_id": "EVT-b246c4f0def34892a0b6b039e33dda65",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.241000+00:00",
        "sequence": 38
      },
      {
        "event_id": "EVT-711678edeaa94131b2458fde5b29383b",
        "event_type": "STEP_ATTEMPT_STARTED",
        "occurred_at": "2026-01-01T00:00:00.246000+00:00",
        "sequence": 39
      },
      {
        "event_id": "EVT-1eaf4a824c994e6c8454d403e088f67a",
        "event_type": "STEP_ATTEMPT_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.248000+00:00",
        "sequence": 40
      },
      {
        "event_id": "EVT-0911f706a6a94c0bb7a2c7becd07c00d",
        "event_type": "TARGET_CLOSED",
        "occurred_at": "2026-01-01T00:00:00.249000+00:00",
        "sequence": 41
      },
      {
        "event_id": "EVT-64406578b26a4b4a963eb1ad4fa91488",
        "event_type": "ENVIRONMENT_RELEASED",
        "occurred_at": "2026-01-01T00:00:00.252000+00:00",
        "sequence": 42
      },
      {
        "event_id": "EVT-6d4e4af0f84340069f3549bc9b4ec0ea",
        "event_type": "RUN_MARKED_INCOMPLETE",
        "occurred_at": "2026-01-01T00:00:00.253000+00:00",
        "sequence": 43
      },
      {
        "event_id": "EVT-b67bf3da6e654da8b7fab7e8f2039ea9",
        "event_type": "RUN_COMPLETED",
        "occurred_at": "2026-01-01T00:00:00.254000+00:00",
        "sequence": 44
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
            "sha256": "sha256:5c6a38635df3746b5c4e495b1dabb66a0fca4d60555337c9bfae90d6a845c576",
            "size_bytes": 574,
            "state": "present"
          }
        ],
        "snapshot_version": "ates-detached-ledger-snapshot-v1"
      },
      "evidence_manifest_path": "manifests/manifest-0001.json",
      "evidence_manifest_sha256": "sha256:386cdb586ad5129063f8d9e0a391f51d00898e05dfb9ed0a838112540ea75deb",
      "evidence_revision": 1,
      "finalization_id": "FINAL-d9bdc109741744a18a84c8b22cc274f8",
      "run_id": "RUN-d19d87d0759442a0ae6cc5d73da439c3"
    }
