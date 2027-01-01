"""Record how runs end, from what happened in them, for ``tests/golden/histories``.

A run's result counts only if the events before it lead to it. ``argus.ates`` decides that
when a run ends and again when somebody checks the run. The Rust version
(``crates/argus-ates/src/history.rs``) has to decide the same::

    python scripts/golden/export_histories.py --write   # make both files again
    python scripts/golden/export_histories.py --check   # exit 1 and name what has changed

``runs.json`` holds a few runs that are as they should be. ``cases.json`` changes one thing
in one of them at a time (a part is missing, a value is odd, an event comes too early or
twice) and says how the run ends then, or ``null`` if Argus refuses the evidence. ``--all``
takes more odd values and repeats what an earlier run already shows, about 10,000 cases.
"""

from __future__ import annotations

import argparse
import copy
import json
import sys
from datetime import datetime, timezone
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT))

from argus.ates.core import ATES_VERSION, EventEnvelope, EventType, freeze_json  # noqa: E402
from argus.ates.evidence_validation import _artifact_record, derive_evidence_state  # noqa: E402
from argus.ates.ids import EventId, RunId  # noqa: E402
from argus.ates.status import derive_run_status  # noqa: E402
from argus.ates.store import StoredEvent  # noqa: E402

GOLDEN_DIR = REPO_ROOT / "tests" / "golden" / "histories"
RUNS = GOLDEN_DIR / "runs.json"
CASES = GOLDEN_DIR / "cases.json"
RUN = "RUN-1"

Json = object
Events = list[list]


# ------------------------------------------------------------------ runs as they should be


def time(second: int) -> str:
    return f"2026-01-01T00:00:{second:02}+00:00"


def safe(value: Json) -> dict:
    return {"disposition": "safe", "value": value}


def hidden(reason: str) -> dict:
    return {"disposition": "redacted", "value": "<redacted>", "reason": reason, "secret_refs": ["KEY"]}


def commitment(method: str = "hmac-sha256") -> dict:
    return {
        "method": method,
        "value": "hmac:1",
        "canonicalization_profile": "ates-runtime-config-v1",
        "verification_ref": None,
    }


def started(kind: str, source: dict, steps: list, environment: str = "local", **more: Json) -> list:
    run = {
        "run_id": RUN,
        "execution_kind": kind,
        "source": source,
        "started_at": time(0),
        "argus_version": "0.1.13",
        "adapter_type": "browser",
        "environment_type": environment,
        "evidence_profile": "ates-privacy-v1",
        "configuration_commitment": commitment(),
        "provider": None,
        "model_provider": "ollama",
        "model": "MODEL-1",
        **more,
    }
    return ["RUN_STARTED", {"run": run, "steps": steps}]


def step(number: int, kind: str, instruction: dict | None = None) -> dict:
    return {"step_id": f"STEP-{number}", "kind": kind, "instruction": instruction or safe("Look")}


def attempt(name: str, number: int, start: int, end: int, status: str, ordinal: int = 1) -> list:
    """The start and the end of a step."""
    begun = {
        "step_attempt_id": f"STEPATT-{name}",
        "step_id": f"STEP-{number}",
        "attempt": ordinal,
        "status": "running",
        "started_at": time(start),
        "ended_at": None,
        "retry_reason": hidden("privacy.retry") if ordinal > 1 else None,
    }
    ended = {**begun, "status": status, "ended_at": time(end)}
    return [
        ["STEP_ATTEMPT_STARTED", {"attempt": begun}],
        ["STEP_ATTEMPT_COMPLETED", {"attempt": ended}],
    ]


def action(kind: str, text: str = "a") -> list:
    return [
        kind,
        {
            "action": {
                "action_id": "ACTION-1",
                "step_id": "STEP-1",
                "step_attempt_id": "STEPATT-a",
                "action_type": "type",
                "parameters": {"text": safe(text), "element_id": safe(3)},
                "operation_id": "ACTOP-1",
            }
        },
    ]


def observation(name: str, owner: str, facts: dict | None = None, **more: Json) -> list:
    seen = {
        "observation_id": f"OBS-{name}",
        "step_attempt_id": f"STEPATT-{owner}",
        "source": "browser",
        "captured_at": time(2),
        "capture_policy": "ates-privacy-v1",
        "facts": facts or {"window_title": {"disposition": "suppressed", "reason": "privacy.text"}},
        **more,
    }
    return ["OBSERVATION_CAPTURED", {"observation": seen}]


def check(name: str, number: int, owner: str, result: str, **more: Json) -> list:
    assertion = {
        "assertion_id": f"ASSERT-{name}",
        "step_id": f"STEP-{number}",
        "step_attempt_id": f"STEPATT-{owner}",
        "kind": "text",
        "expected": hidden("privacy.assertion_value"),
        "result": result,
        "method": "deterministic.adapter_observation",
        "observation_id": f"OBS-{owner}",
        "actual": None,
        "required": True,
        "requirement": None,
        **more,
    }
    return ["ASSERTION_EVALUATED", {"assertion": assertion}]


def kept(name: str, **more: Json) -> dict:
    return {
        "artifact_id": f"ART-{name}",
        "kind": "screenshot",
        "path": f"artifacts/{name}.png",
        "sensitivity": "internal",
        "capture_policy": "strict.0123456789ab",
        "content_digest": {
            "method": "sha256",
            "value": "sha256:" + "0" * 64,
            "canonicalization_profile": "ates-artifact-final-bytes-v1",
            "verification_ref": None,
        },
        "size_bytes": 10,
        "protection_state": "safe",
        **more,
    }


def protected(name: str) -> dict:
    return kept(
        name,
        protection_state="protected_ref",
        protected_ref="protected://ates/" + "0" * 32,
        access_policy="owner",
        retention_policy="run",
        authorization_ref="local",
        content_digest={
            "method": "hmac-sha256",
            "value": "hmac:" + "0" * 64,
            "canonicalization_profile": "ates-artifact-sha256-hmac-v1",
            "verification_ref": "secret://ates/run-artifact-hmac-key",
        },
    )


def not_kept(name: str, **more: Json) -> list:
    payload = {
        "artifact_id": f"ART-{name}",
        "context": "failure_screenshot",
        "kind": "screenshot",
        "capture_policy": "strict.0123456789ab",
        "reason": "artifact.policy_suppressed",
        "step_attempt_id": "STEPATT-b",
        **more,
    }
    return ["ARTIFACT_SUPPRESSED", payload]


def prepared(environment: str = "local", isolated: bool = False) -> list:
    return ["ENVIRONMENT_PREPARED", {"environment_type": environment, "isolated": isolated}]


def finding(**more: Json) -> list:
    found = {
        "finding_id": "FINDING-1",
        "title": safe("The button is gone"),
        "description": hidden("privacy.text"),
        "evidence_refs": ["OBS-a", "ART-found"],
        "classification_source": "model",
        "classification": "unclassified",
        **more,
    }
    return ["FINDING_RECORDED", {"finding": found}]


LAUNCHED = ["TARGET_LAUNCHED", {"target": hidden("privacy.target_value")}]
CLOSED = ["TARGET_CLOSED", {}]
RELEASED = ["ENVIRONMENT_RELEASED", {}]


def over(result: str | None, reason: str = "runtime.finalization_pending") -> list:
    return ["RUN_MARKED_INCOMPLETE", {"reason": reason, "execution_result": result}]


def script() -> Events:
    """A test with an action, a step that works the second time, pictures and a file."""
    source = {"kind": "test_spec", "test_case_id": "CASE-1", "commitment": commitment()}
    first, first_end = attempt("a", 1, 1, 3, "passed")
    second, second_end = attempt("b", 2, 4, 6, "failed")
    third, third_end = attempt("c", 2, 6, 8, "passed", ordinal=2)
    again = {
        "step_id": "STEP-2",
        "previous_step_attempt_id": "STEPATT-b",
        "next_step_attempt_id": "STEPATT-c",
        "next_attempt": 2,
        "reason": hidden("privacy.retry"),
    }
    picture = {"artifact": kept("seen"), "context": "checkpoint_screenshot", "step_attempt_id": "STEPATT-a"}
    shown = {
        "artifact": protected("found"),
        "context": "finding_screenshot",
        "step_attempt_id": None,
        "finding_id": "FINDING-1",
    }
    requirement = {
        "requirement_id": "REQ-1",
        "source_system": "jira",
        "version": None,
        "source_revision": None,
        "commitment": commitment("sha256"),
    }
    log = kept("log", kind="collected_file", path="artifacts/files/log.txt", protection_state="redacted")
    missing = not_kept("gone", context="collected_file", kind="collected_file", collection_ordinal=2)
    return [
        started("scripted", source, [step(1, "step"), step(2, "assert", hidden("privacy.text"))]),
        prepared(),
        LAUNCHED,
        first,
        observation("a", "a"),
        action("ACTION_PROPOSED", "secret"),
        action("ACTION_POLICY_VALIDATED"),
        action("ACTION_DISPATCH_COMMITTED"),
        ["ACTION_EXECUTED", {"action_id": "ACTION-1", "operation_id": "ACTOP-1", "result": "executed"}],
        ["CHECKPOINT_CAPTURED", picture],
        first_end,
        ["SEQUENCE_TOMBSTONE", {"reason": "not written"}],
        second,
        observation("b", "b"),
        check("1", 2, "b", "failed", actual=safe("Hello")),
        not_kept("none"),
        second_end,
        ["STEP_RETRY_SCHEDULED", again],
        third,
        observation("c", "c"),
        check("2", 2, "c", "passed", requirement=requirement),
        check("3", 2, "c", "failed", required=False, observation_id=None),
        third_end,
        finding(),
        ["CHECKPOINT_CAPTURED", shown],
        ["ARTIFACT_COLLECTED", {"artifact": log, "collection_ordinal": 1}],
        missing,
        CLOSED,
        RELEASED,
        over("pass"),
    ]


def unsure() -> Events:
    """Nobody knows whether an action was done. A check that needs nothing comes after it."""
    events = script()
    unknown = {"action_id": "ACTION-1", "operation_id": "ACTOP-1", "error": hidden("privacy.error")}
    events[8] = ["ACTION_OUTCOME_UNKNOWN", unknown]
    events[10][1]["attempt"]["status"] = "outcome_unknown"
    return [*events[:12], *events[-3:-1], over("outcome_unknown")]


def roam() -> Events:
    """A model looks around, and opens the application itself."""
    source = {
        "kind": "roam_session",
        "objective_present": True,
        "objective_commitment": commitment(),
        "config_commitment": commitment(),
        "policy_ref": "default",
    }
    start, end = attempt("a", 1, 1, 9, "passed")
    return [
        started("roam", source, [step(1, "roam")], provider="local", model=None, model_provider=None),
        prepared(),
        start,
        LAUNCHED,
        observation("a", "a"),
        finding(evidence_refs=["OBS-a"]),
        end,
        CLOSED,
        RELEASED,
        over("pass"),
    ]


def capsule() -> Events:
    """A test failed, and its Capsule stays for a closer look."""
    source = {"kind": "test_spec", "test_case_id": "CASE-1", "commitment": commitment()}
    start, end = attempt("b", 1, 1, 2, "failed")
    return [
        started("scripted", source, [step(1, "assert")], environment="capsule"),
        ["CAPSULE_CREATED", {}],
        prepared("capsule", isolated=True),
        LAUNCHED,
        start,
        observation("b", "b"),
        check("1", 1, "b", "failed"),
        not_kept("none", reason="artifact.too_large"),
        end,
        ["FAILURE_CAPSULE_RETAINED", {"retained": True}],
        RELEASED,
        over("fail"),
    ]


def image() -> Events:
    """Argus makes the image of a Capsule."""
    stages = [
        "media_verified",
        "provider_selected",
        "installation",
        "baseline_validated",
        "image_hashed",
        "publication",
    ]
    machine = {
        "architecture": "x86_64",
        "cpu_count": 2,
        "memory_mb": 4096,
        "firmware": "uefi",
        "secure_boot": True,
        "tpm_version": "2.0",
        "disk_size_gib": 64,
        "disk_bus": "scsi",
        "network_mode": "isolated",
    }
    source = {
        "kind": "os_environment",
        "environment_id": "env-sha256-" + "a" * 64,
        "definition_sha256": "a" * 64,
        "source_sha256": "b" * 64,
        "provider": "hyper-v_1",
        "image_format": "vhdx",
        "architecture": "x86_64",
        "machine": machine,
    }
    events = [
        started(
            "provisioning",
            source,
            [step(number, stage, safe(stage)) for number, stage in enumerate(stages, 1)],
            environment="provisioning",
            adapter_type="provisioning",
            provider="hyper-v_1",
            model=None,
            model_provider=None,
        ),
        prepared("provisioning"),
        LAUNCHED,
    ]
    for number, stage in enumerate(stages, 1):
        start, end = attempt(str(number), number, number, number, "passed")
        seen = {
            "facts": {"image_sha256": safe("c" * 64)},
            "source": "provisioning",
            "capture_policy": "ates-provisioning-v1",
        }
        digest = [observation("1", str(number), **seen)] if stage == "image_hashed" else []
        events += [start, *digest, end]
    return [*events, CLOSED, RELEASED, over("pass")]


def runs() -> dict[str, Events]:
    made = {"script": script(), "unsure": unsure(), "roam": roam(), "capsule": capsule(), "image": image()}
    return {name: copy.deepcopy(events) for name, events in made.items()}


# --------------------------------------------------------------------------------- changes


def parts(value: Json, place: str = "") -> list[tuple[str, Json]]:
    """Every part of a payload with its place."""
    found = []
    if isinstance(value, dict):
        inner = value.items()
    elif isinstance(value, list):
        inner = enumerate(value)
    else:
        return found
    for name, child in inner:
        found += [(f"{place}/{name}", child), *parts(child, f"{place}/{name}")]
    return found


FEW_ODD_VALUES: list[Json] = [None, " "]
ODD_VALUES: list[Json] = [*FEW_ODD_VALUES, "", "x", 0, 1.5, True, [], {}]


def other_values(name: str, value: Json, odd: list[Json]) -> list[Json]:
    """Values that a part doesn't have, and some that it could have."""
    words = {
        "status": ["passed", "failed", "error", "cancelled", "outcome_unknown", "running"],
        "result": ["passed", "failed", "error", "skipped", "unevaluated", "executed"],
        "execution_result": ["pass", "fail", "error", "outcome_unknown", "cancelled", "FAIL"],
        "disposition": ["safe", "redacted", "suppressed", "protected_ref"],
        "protection_state": ["safe", "suppressed", "protected_ref"],
        "execution_kind": ["scripted", "roam", "provisioning"],
        "context": ["failure_screenshot", "finding_screenshot", "collected_file"],
        "kind": ["step", "assert", "roam", "screenshot", "collected_file"],
        "reason": ["app.went_away", "app", "App.gone", "artifact.too_large", "a b"],
        "path": ["artifacts/../x", "artifacts/nul.txt", "/artifacts/a", "artifacts/é.png", "a"],
        "started_at": [time(5), "2026-01-01T00:00:61+00:00"],
        "ended_at": [time(0), time(7), "yesterday"],
        "capture_policy": ["strict", "Strict", "strict.0123456789aB", "a b"],
        "attempt": [1, 2, 3],
        "next_attempt": [1, 3],
        "collection_ordinal": [1, 2, 3],
        "size_bytes": [-1, 11],
        "environment_type": ["capsule", "local"],
        "firmware": ["bios"],
        "tpm_version": ["1.2", "3.0"],
        "secure_boot": [False],
        "isolated": [False],
        "required": [False],
        "objective_present": [False],
        "provider": ["Hyper-V", "-v"],
    }
    values = [*odd, *words.get(name, [])]
    if name.endswith("_id") or name.startswith("evidence_refs"):
        prefix = str(value).split("-")[0]
        values += [f"{prefix}-b", f"{prefix}-9", f"{prefix}-_"]
    return [other for other in values if json.dumps(other) != json.dumps(value)]


def changes(events: Events, odd: list[Json]) -> list[list]:
    """One thing at a time, as ``[what, event, ...]``."""
    found: list[list] = []
    for index, (_, payload) in enumerate(events):
        found += [["cut", index], ["move", index, index + 1], ["move", index, 1]]
        found += [["move", index, len(events) - 1], ["copy", index, index + 1]]
        found += [["copy", index, len(events)], ["set", index, "/more", 1]]
        for place, value in parts(payload):
            name = place.split("/")[-1]
            name = name if not name.isdigit() else place.split("/")[-2]
            found.append(["drop", index, place])
            if isinstance(value, dict):
                found.append(["set", index, f"{place}/more", 1])
            found += [["set", index, place, other] for other in other_values(name, value, odd)]
    return found


def change(events: Events, step: list) -> Events:
    what, index, *rest = step
    if what in ("cut", "move"):
        event = events.pop(index)
    if what == "copy":
        event = copy.deepcopy(events[index])
    if what in ("move", "copy"):
        events.insert(rest[0], event)
    if what in ("set", "drop"):
        *path, last = rest[0].split("/")[1:]
        owner = events[index][1]
        for name in path:
            owner = owner[int(name) if isinstance(owner, list) else name]
        last = int(last) if isinstance(owner, list) else last
        if what == "drop":
            del owner[last]
        else:
            owner[last] = rest[1]
    return events


# -------------------------------------------------------------------------------- decision


def outcome(events: Events) -> str | None:
    run = RunId(RUN)
    at = datetime(2026, 1, 1, tzinfo=timezone.utc)
    stored = tuple(
        StoredEvent(
            EventEnvelope(ATES_VERSION, run, EventId(f"EVT-{number}"), number, EventType(kind), at),
            freeze_json(payload),
        )
        for number, (kind, payload) in enumerate(events, 1)
    )
    try:
        state = derive_evidence_state(stored, run)
        for artifact in state.artifacts:
            _artifact_record(artifact)
    except (RuntimeError, TypeError, ValueError, KeyError, AttributeError):
        return None
    return derive_run_status(state.status_inputs).value


def render_runs() -> str:
    lines = []
    for name, events in runs().items():
        inner = ",\n".join("  " + json.dumps(event, ensure_ascii=False) for event in events)
        lines.append(f"{json.dumps(name)}: [\n{inner}\n]")
    return "{\n" + ",\n".join(lines) + "\n}\n"


def cases(everything: bool) -> list[list]:
    found = []
    refused = set()
    for name, events in runs().items():
        found.append([name, None, outcome(events)])
        seen = set()
        for step in changes(events, ODD_VALUES if everything else FEW_ODD_VALUES):
            # What is wrong in one run is wrong in the others too.
            what, index, *rest = step
            same = json.dumps([what, events[index][0], *rest])
            if what in ("set", "drop") and same in refused and not everything:
                continue
            changed = change(copy.deepcopy(events), step)
            # Moving the first event to the front changes nothing, for example.
            key = json.dumps(changed)
            if changed == events or key in seen:
                continue
            seen.add(key)
            result = outcome(changed)
            if result is None:
                refused.add(same)
            found.append([name, step, result])
    return found


def render_cases(everything: bool) -> str:
    lines = (json.dumps(case, ensure_ascii=False) for case in cases(everything))
    return "[\n" + ",\n".join(lines) + "\n]\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="make both files again")
    mode.add_argument("--check", action="store_true", help="fail when something has changed")
    parser.add_argument("--all", action="store_true", help="take every case, for a check by hand")
    args = parser.parse_args(argv)

    made = {RUNS: render_runs(), CASES: render_cases(args.all)}
    if args.write:
        for path, text in made.items():
            path.write_text(text, encoding="utf-8", newline="\n")
        print(f"Wrote {len(json.loads(made[CASES]))} cases.")
        return 0
    changed = 0
    for path, text in made.items():
        recorded = path.read_text(encoding="utf-8").splitlines()
        for old, new in zip(recorded + [""] * len(text.splitlines()), text.splitlines()):
            if old != new:
                changed += 1
                print(f"{path.name}:\n  recorded: {old}\n  now:      {new}")
                break
        else:
            changed += len(recorded) != len(text.splitlines())
    print("Run --write." if changed else f"OK: {len(json.loads(made[CASES]))} cases end as recorded.")
    return 1 if changed else 0


if __name__ == "__main__":
    sys.exit(main())
