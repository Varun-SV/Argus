"""Record what the Rust version has to sign for stored runs (SIG-02).

Only the Rust version signs. This is a second implementation of the format, so that a mistake in
the first one shows, and so that the signatures can be read by something else than their maker.
Ed25519 always gives the same signature for the same key and text, so every byte is compared::

    python scripts/golden/export_signatures.py --write   # make the signatures again
    python scripts/golden/export_signatures.py --check   # exit 1 and name what has changed
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import sys
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT))

from argus.ates.step_verdicts import step_verdicts  # noqa: E402
from argus.ates.store import StoredEvent  # noqa: E402

GOLDEN = REPO_ROOT / "tests" / "golden"
FOLDER = GOLDEN / "signatures"
KEY = Ed25519PrivateKey.from_private_bytes(bytes([9]) * 32)
TYPE = "application/vnd.in-toto+json"
PACKAGE = "manifests/package-manifest-0001.json"


def canonical(value: object) -> bytes:
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()


def stored_runs() -> dict[str, Path]:
    """Real runs of tests, and made-up ones with events of every kind."""
    found = {path.parents[4].name: path.parent for path in GOLDEN.glob("ates/stores/*/project/.argus/runs/*/run.json")}
    made_up = {name: GOLDEN / "reports" / name for name in ("roam", "script", "unsure")}
    return {**found, **made_up}


def number(commitment: dict) -> dict:
    return {"hmac-sha256": commitment["value"].removeprefix("hmac:")}


def statements(folder: Path) -> list[dict]:
    events = [json.loads(line) for line in (folder / "evidence.jsonl").read_text("utf-8").splitlines()]
    end = json.loads((folder / "run.json").read_text("utf-8"))
    start = events[0]["payload"]
    run, source = start["run"], start["run"]["source"]
    counts = step_verdicts(run, start["steps"], [StoredEvent.from_document(event) for event in events])["counts"]
    checks = [event["payload"]["assertion"]["result"] for event in events
              if event["event_type"] == "ASSERTION_EVALUATED"]
    is_roam = run["execution_kind"] == "roam"
    status = end["effective_status"]
    if status != "passed":
        result, where = "FAILED", "failedTests"
    elif is_roam or counts["unproven"]:
        result, where = "WARNED", "warnedTests"
    else:
        result, where = "PASSED", "passedTests"
    name = source.get("test_case_id", "roam")
    test_result = {
        "result": result,
        "configuration": [
            {"name": name, "digest": number(source["config_commitment" if is_roam else "commitment"])},
            {"name": "settings", "digest": number(run["configuration_commitment"])},
        ],
        "passedTests": [], "warnedTests": [], "failedTests": [], where: [name],
    }
    argus_run = {
        "runId": end["run_id"], "finalizationId": end["finalization_id"],
        "startedAt": run["started_at"], "finalizedAt": end["finalized_at"],
        "argusVersion": run["argus_version"], "kind": run["execution_kind"],
        "test": source.get("test_case_id"), "status": status,
        "stepRules": "argus-step-verdicts-v1",
        "steps": {name: counts[key] for name, key in (
            ("proven", "proven"), ("unproven", "unproven"), ("failed", "failed"), ("error", "error"),
            ("notRun", "not_run"), ("notClassified", "not_classified"))},
        "checks": {name: checks.count(name) for name in ("passed", "failed", "error", "skipped")},
        "findings": sum(event["event_type"] == "FINDING_RECORDED" for event in events),
        "adapter": run["adapter_type"], "environment": {"type": run["environment_type"]},
        "model": {"provider": run["model_provider"], "identity": run["model"]},
    }
    subject = [{"name": PACKAGE, "digest": {"sha256": hashlib.sha256((folder / PACKAGE).read_bytes()).hexdigest()}}]
    return [{"_type": "https://in-toto.io/Statement/v1", "subject": subject, "predicateType": kind, "predicate": what}
            for kind, what in (("https://in-toto.io/attestation/test-result/v0.1", test_result),
                               ("https://github.com/Varun-SV/Argus/attestation/run/v0.1", argus_run))]


def signed(statement: dict) -> bytes:
    """One line: a DSSE envelope."""
    body = canonical(statement)
    signature = KEY.sign(b"DSSEv1 %d %s %d %s" % (len(TYPE), TYPE.encode(), len(body), body))
    public = KEY.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
    name = "argus-ed25519:" + base64.urlsafe_b64encode(public).decode().rstrip("=")
    return canonical({
        "payloadType": TYPE, "payload": base64.b64encode(body).decode(),
        "signatures": [{"keyid": name, "sig": base64.b64encode(signature).decode()}],
    }) + b"\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="make the signatures again")
    mode.add_argument("--check", action="store_true", help="fail when something has changed")
    args = parser.parse_args(argv)

    made = {f"{name}.intoto.jsonl": b"".join(map(signed, statements(folder)))
            for name, folder in stored_runs().items()}
    stored = {path.name: path.read_bytes() for path in FOLDER.glob("*.jsonl")}
    if args.write:
        for name in stored.keys() - made.keys():
            (FOLDER / name).unlink()
        FOLDER.mkdir(exist_ok=True)
        for name, lines in made.items():
            (FOLDER / name).write_bytes(lines)
        print(f"Wrote the signatures of {len(made)} runs.")
        return 0
    changed = sorted(name for name in made.keys() | stored.keys() if made.get(name) != stored.get(name))
    for name in changed:
        print(f"changed: {name}")
    print("The signatures have changed." if changed else f"The signatures of {len(made)} runs are unchanged.")
    return 1 if changed else 0


if __name__ == "__main__":
    raise SystemExit(main())
