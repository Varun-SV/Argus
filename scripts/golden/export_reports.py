"""Record the reports that the Python version makes of finished runs.

A stored report is checked by making it again, and every byte has to be the same (RPT-04).
So the Rust version (``crates/argus-ates/src/report``) has to write the same ones. The runs are
those of ``tests/golden/histories``, because they have every kind of event::

    python scripts/golden/export_reports.py --write   # make the runs and their reports again
    python scripts/golden/export_reports.py --check   # exit 1 and name what has changed
"""

from __future__ import annotations

import argparse
import hashlib
import hmac
import json
import os
import shutil
import sys
import tempfile
import uuid
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT))
sys.path.insert(0, str(REPO_ROOT / "scripts" / "golden"))

from export_histories import RUN, runs  # noqa: E402

import argus.ates.audit as audit  # noqa: E402
import argus.ates.finalization as finalization  # noqa: E402
from argus.ates.core import EvidenceValue  # noqa: E402
from argus.ates.package import complete_run_package  # noqa: E402
from argus.ates.reports import REPORT_RENDERER_ID, REPORT_RENDERER_ID_V1, render_reports  # noqa: E402
from argus.ates.store import AtesEventStore  # noqa: E402

FOLDER = REPO_ROOT / "tests" / "golden" / "reports"
KEY = bytes([7]) * 32
REPORTS = ("junit.xml", "report.html", "report.json", "report.md", "report-manifest-0001.json")
SEALED = ("evidence.jsonl", "run.json", "manifests/manifest-0001.json",
          "manifests/package-manifest-0001.json", "approvals.jsonl", "audit.jsonl")


class Clock(datetime):
    """A clock that goes on by a millisecond whenever somebody looks."""

    ticks = 0

    @classmethod
    def now(cls, tz=None):
        Clock.ticks += 1
        return datetime(2026, 1, 1, tzinfo=timezone.utc) + timedelta(milliseconds=Clock.ticks)


def keep(folder: Path, artifact: dict) -> None:
    """Write a file that an event names, and give the event its digest."""
    path = artifact["path"]
    (folder / path).parent.mkdir(parents=True, exist_ok=True)
    (folder / path).write_bytes(path.encode())
    found = hashlib.sha256(path.encode())
    artifact["size_bytes"] = len(path)
    if artifact["protection_state"] == "protected_ref":
        digest = "hmac:" + hmac.new(KEY, found.digest(), hashlib.sha256).hexdigest()
    else:
        digest = "sha256:" + found.hexdigest()
    artifact["content_digest"]["value"] = digest


def sealed_run(project: Path, events: list[list]) -> Path:
    store = AtesEventStore(project, RUN)
    try:
        (store.run_dir / ".ates-artifact-hmac-key").write_bytes(KEY)
        for number, (kind, payload) in enumerate(events, 1):
            if "artifact" in payload:
                keep(store.run_dir, payload["artifact"])
            store.append(kind, payload, event_id=f"EVT-{number}", occurred_at=Clock.now())
        return finalization.finalize_revision_one(store).run_dir
    finally:
        store.close()


def add_approvals(folder: Path) -> None:
    """Some that are right, as far as anybody can tell, and one for each thing that can be wrong."""
    first = audit.append_approval(folder, actor="Ada", role="reviewer", action="approved")
    audit.append_approval(
        folder, actor="Ada", role="reviewer", action="rejected", key_id="ada-1",
        authentication_key=b"k" * 32, reason=EvidenceValue.redacted("privacy.reason"))
    audit.revoke_approval(
        folder, first["approval_id"], actor="Ada", role="reviewer")
    path = folder / "approvals.jsonl"
    unverified = {"status": "unverified", "method": None, "key_id": None, "signature": None}
    safe = {"disposition": "safe", "value": "fine"}
    changes = [
        {"more": 1}, {"authentication": None}, {"authentication": {**unverified, "more": 1}},
        {"authentication": {**unverified, "key_id": "a"}}, {"authentication": {**unverified, "status": "yes"}},
        {"authentication": {**unverified, "status": "verified", "method": "hmac-sha256"}},
        {"reason": "because"}, {"reason": {"disposition": "safe", "value": 1, "reason": "x"}},
        {"reason": {**safe, "more": 1}}, {"reason": {**safe, "secret_refs": "KEY"}},
        {"reason": {**safe, "secret_refs": None}}, {"reason": {**safe, "secret_refs": [1]}}, {"reason": {}},
        {"reason": safe}, {"reason": {**safe, "secret_refs": ["KEY"]}},
        {"request_id": "APRREQ-1"}, {"request_id": "APRREQ-" + "aB" * 32},
        {"request_generation_after_approval_id": "APPROVAL-1"},
        {"request_generation_after_approval_id": "APPROVAL-" + "0" * 32},
        {"action": "revoked"}, {"action": "liked"}, {"action": None}, {"ledger_version": "v2"},
        {"approval_id": "APPROVAL-X"}, {"approval_id": first["approval_id"]}, {"run_id": "RUN-2"},
        {"finalization_id": "FINAL-2"}, {"evidence_revision": True}, {"evidence_revision": 2},
        {"manifest_revision": 1.0}, {"manifest_digest": "sha256:0"}, {"actor": " "}, {"role": None},
        {"occurred_at": "yesterday"}, {"occurred_at": "2026-01-01T00:00:00"},
        {"occurred_at": "2026-01-01T05:30:00+05:30"}, {"supersedes_approval_id": "APPROVAL-" + "1" * 32},
        {"supersedes_approval_id": first["approval_id"]}, {},
    ]
    with path.open("ab") as file:
        for number, change in enumerate(changes):
            record = {**first, "approval_id": f"APPROVAL-{number:032x}", **change}
            file.write(audit._canonical(record))


def break_audit(folder: Path) -> None:
    path = folder / "audit.jsonl"
    path.write_bytes(path.read_bytes().replace(b"argus.finalizer", b"somebody.else") * 2)


def audits() -> list[list]:
    """Lists with one thing wrong, and what is said about them. A right one comes first."""
    digest_, approval = "sha256:" + "a" * 64, "APPROVAL-" + "1" * 32
    bound = {"run_id": "RUN-1", "finalization_id": "FINAL-" + "2" * 32, "revision": 1, "evidence_revision": 1,
             "effective_status": "passed", "manifest_digest": digest_}
    changed = {"approval_id": approval, "approval_record_digest": digest_, "action": "approved",
               "supersedes_approval_id": None, "verification_status": "unverified"}
    first = {"ledger_version": audit.AUDIT_LEDGER_VERSION, "audit_id": "AUDIT-" + "3" * 32,
             "event_type": "finalization.bound", "actor": "argus.finalizer",
             "occurred_at": "2026-01-01T00:00:00+00:00", "previous_record_digest": None,
             "dedupe_key": "finalization:" + bound["finalization_id"], "details": bound}
    other = {**first, "event_type": "approval.changed", "dedupe_key": "approval:" + approval, "details": changed}
    free = {**first, "event_type": "note.added", "dedupe_key": "note-1"}
    safe = {"disposition": "safe", "value": "a", "reason": None, "secret_refs": [], "protected_ref": None}
    second = {**other, "audit_id": "AUDIT-" + "4" * 32, "previous_record_digest": audit._audit_digest(first)}
    records: list[list] = [[first], [other], [first, second], [], [first, {**second, "audit_id": first["audit_id"]}],
                           [first, {**second, "dedupe_key": first["dedupe_key"]}],
                           [first, {**second, "previous_record_digest": None}], [second], [1], [2**70], [[]]]
    records += [[{key: value for key, value in first.items() if key != name}] for name in first]
    records += [[{**first, **change}] for change in (
        {"more": 1}, {"ledger_version": "v2"}, {"audit_id": "AUDIT-3"}, {"audit_id": None},
        {"event_type": " "}, {"event_type": "A"}, {"event_type": "a.b.c.d.e"}, {"event_type": "a..b"},
        {"event_type": "a" * 33}, {"actor": ""}, {"actor": "a b"}, {"actor": "-a"}, {"actor": "a" * 129},
        {"occurred_at": None}, {"occurred_at": "today"}, {"occurred_at": "2026-01-01T00:00:00"},
        {"details": None}, {"details": []}, {"dedupe_key": " "}, {"dedupe_key": 1}, {"dedupe_key": "A"},
        {"dedupe_key": "approval:1"}, {"dedupe_key": "finalization:1"}, {"dedupe_key": "a" * 129},
        {"dedupe_key": None}, {"previous_record_digest": "sha256:0"})]
    records += [[{**first, "details": {**bound, **change}}] for change in (
        {"more": 1}, {"run_id": "1"}, {"run_id": None}, {"finalization_id": "FINAL-1"}, {"revision": 0},
        {"revision": True}, {"evidence_revision": 1.0}, {"effective_status": "good"},
        {"manifest_digest": "sha256:" + "A" * 64}, {"manifest_digest": None})]
    records += [[{**other, "details": {**changed, **change}}] for change in (
        {"more": 1}, {"approval_id": "APR-" + "1" * 32}, {"approval_id": "1"}, {"approval_record_digest": "1"},
        {"supersedes_approval_id": approval}, {"supersedes_approval_id": ""}, {"action": "liked"},
        {"verification_status": None})]
    records += [[{**free, "details": details}] for details in (
        {}, {"a": [1, 1.5, True, None, {"b": {}}]}, {"a": "text"}, {"a": ["text"]}, {"a": {"b": "text"}},
        {"A": 1}, {"a": {"B": 1}}, {"a": [{"B": 1}]}, {"a": safe}, {"a": [safe]},
        {"a": {**safe, "more": 1}}, {"a": {**safe, "secret_refs": "a"}}, {"a": {**safe, "reason": "a"}},
        {"a": {"disposition": "safe", "value": 1}}, {"a": {"b": [{**safe, "disposition": "odd"}]}},
        {"a": 2**64 + 1}, {"a": [-2**80, {"b": 2**64}]}, {"a": {**safe, "value": 2**70}}, 2**70)]
    texts = ["".join(audit._canonical(record).decode() for record in lines) for lines in records]
    right = texts[0]
    texts += [right[:-1], right + "\n", "\n" + right, right.replace(":", ": ", 1), "{", "{\n", "{\"a\":1,\"a\":1}\n"]
    cases = []
    with tempfile.TemporaryDirectory() as project:
        folder = Path(project).resolve() / ".argus" / "runs" / "RUN-1"
        folder.mkdir(parents=True)
        for text in texts:
            (folder / "audit.jsonl").write_text(text, encoding="utf-8", newline="\n")
            try:
                audit.validate_audit_chain(folder)
                cases.append([text, None])
            except audit.ApprovalError as error:
                cases.append([text, str(error)])
    return cases


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def make(into: Path) -> dict:
    """Write each run without its reports, and answer with the digests of the reports."""
    expected = {}
    cases = [(name, events, None) for name, events in runs().items()]
    cases += [("approvals", runs()["roam"], add_approvals), ("broken-audit", runs()["roam"], break_audit)]
    for name, events, change in cases:
        Clock.ticks = 0
        numbers = iter(range(1, 1000))
        named = mock.patch.object(uuid, "uuid4", lambda: uuid.UUID(int=next(numbers)))
        clocks = [mock.patch.object(module, "datetime", Clock) for module in (audit, finalization)]
        with tempfile.TemporaryDirectory() as project, named, clocks[0], clocks[1]:
            folder = sealed_run(Path(project), events)
            complete_run_package(finalization.verify_finalized_run(folder))
            if change is not None:
                change(folder)
            found = {}
            for version, renderer in (("v1", REPORT_RENDERER_ID_V1), ("v2", REPORT_RENDERER_ID)):
                render_reports(folder, renderer_id=renderer)
                found[version] = {report: digest((folder / "reports" / report).read_bytes())
                                  for report in REPORTS}
            expected[name] = found
            for part in SEALED:
                (into / name / part).parent.mkdir(parents=True, exist_ok=True)
                (into / name / part).write_bytes((folder / part).read_bytes())
    (into / "expected.json").write_text(json.dumps(expected, indent=1) + "\n", encoding="utf-8")
    lines = ",\n".join(json.dumps(case) for case in audits())
    (into / "audits.json").write_text(f"[\n{lines}\n]\n", encoding="utf-8")
    return expected


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="make the runs and their reports again")
    mode.add_argument("--check", action="store_true", help="fail when something has changed")
    args = parser.parse_args(argv)

    with tempfile.TemporaryDirectory() as made:
        made = Path(made)
        count = len(make(made))
        if args.write:
            for old in FOLDER.glob("*/"):
                shutil.rmtree(old)
            shutil.copytree(made, FOLDER, dirs_exist_ok=True)
            print(f"Wrote {count} runs.")
            return 0
        files = {path.relative_to(made) for path in made.rglob("*") if path.is_file()}
        stored = {path.relative_to(FOLDER) for path in FOLDER.rglob("*") if path.is_file()}
        changed = files ^ (stored - {Path("README.md"), Path(".gitattributes")})
        changed |= {path for path in files & stored
                    if (made / path).read_bytes() != (FOLDER / path).read_bytes()}
    for path in sorted(changed):
        print(f"{path.as_posix()} has changed")
    print("Run --write." if changed else f"OK: {count} runs have the recorded reports.")
    return 1 if changed else 0


if __name__ == "__main__":
    os.umask(0o077)
    sys.exit(main())
