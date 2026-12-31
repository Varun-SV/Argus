"""Test runs that Nodes report to their Control Center for watching.

An *observed run* was started on the Node by whoever uses that PC. Fleet did
not place it, so it carries no placement generation, request digest or Capsule
image identity and none are invented for it: its provenance is the Node alone.
(Runs that Fleet places go through ``ates_transport`` instead.)

Canonical events are mirrored byte for byte into an :class:`AtesEventStore` per
Node. Receipt times and clock assessments are kept beside them, never inside.
What people look at is a projection folded from those events, so it can always
be rebuilt from the mirror.
"""
from __future__ import annotations

import hashlib
import json
import re
import shutil
import sqlite3
import threading
import time
from collections import OrderedDict
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping, Optional, Sequence

from argus.ates import AtesEventStore, RunId, StoredEvent
from argus.engine.run_feed import FRAME_MAX_BYTES, MAX_FINDINGS, MAX_STEPS
from argus.local_state import clean_text, private_dir, write_bytes

from .heartbeat import ClockAssessment

ORIGIN = "node-local"
MAX_BATCH = 256
FINAL_STATES = frozenset({"passed", "failed", "error", "cancelled", "interrupted"})
_KEEP_RUNS_PER_NODE = 200
_OPEN_MIRRORS = 32
_RUN_ID_RE = re.compile(r"^RUN-[A-Za-z0-9][A-Za-z0-9_-]{0,95}$")
_OUTCOMES = {"pass": "passed", "fail": "failed", "error": "error", "cancelled": "cancelled"}
_STEP_STATES = frozenset({"running", "passed", "failed", "error", "cancelled", "outcome_unknown"})

_SCHEMA = """
CREATE TABLE IF NOT EXISTS fleet_node_profiles (
    node_id TEXT PRIMARY KEY REFERENCES nodes(node_id),
    profile_json TEXT NOT NULL,
    updated_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS fleet_observed_runs (
    run_id TEXT PRIMARY KEY,
    node_id TEXT NOT NULL REFERENCES nodes(node_id),
    origin TEXT NOT NULL,
    name TEXT NOT NULL,
    state TEXT NOT NULL,
    first_seen_at REAL NOT NULL,
    last_event_at REAL NOT NULL,
    ended_at REAL,
    projection_json TEXT NOT NULL,
    details_json TEXT,
    frame_json TEXT
);
CREATE INDEX IF NOT EXISTS fleet_observed_runs_by_node
    ON fleet_observed_runs(node_id, first_seen_at);
CREATE TABLE IF NOT EXISTS fleet_observed_receipts (
    run_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    event_id TEXT NOT NULL,
    event_digest TEXT NOT NULL,
    received_at REAL NOT NULL,
    clock_offset_ms REAL,
    clock_uncertainty_ms REAL,
    clock_sample_age_ms REAL,
    PRIMARY KEY(run_id, sequence)
);
"""


class ObservedRunError(RuntimeError):
    """A report about a run cannot be accepted."""


class ObservedRunConflict(ObservedRunError):
    """The report contradicts evidence that is already mirrored."""


class ObservedRunGap(ObservedRunError):
    """Events arrived ahead of ones that are still missing."""

    def __init__(self, committed_sequence: int) -> None:
        super().__init__(f"expected the events after {committed_sequence}")
        self.committed_sequence = committed_sequence


# ----------------------------------------------------------------- projection


def new_projection() -> dict:
    return {
        "state": "running", "kind": "", "adapter": "", "environment": "", "isolated": False,
        "argus_version": "", "started_at": None, "last_occurred_at": None, "last_sequence": 0, "steps": [],
        "actions": 0, "observations": 0, "last_action": None, "findings": [], "finding_count": 0,
    }


def _part(payload: Mapping, key: str) -> Mapping:
    value = payload.get(key)
    return value if isinstance(value, Mapping) else {}


def fold_event(view: dict, event: StoredEvent) -> None:
    """Advance ``view`` by one event. Payload shapes come from a remote PC, so
    anything unexpected is skipped rather than trusted or raised."""
    kind, payload = event.envelope.event_type.value, event.payload
    view["last_sequence"] = event.sequence
    view["last_occurred_at"] = event.envelope.occurred_at.timestamp()
    if kind == "RUN_STARTED":
        run = _part(payload, "run")
        view.update(
            kind=clean_text(run.get("execution_kind"), 32),
            adapter=clean_text(run.get("adapter_type"), 64),
            environment=clean_text(run.get("environment_type"), 64),
            argus_version=clean_text(run.get("argus_version"), 64),
            started_at=event.envelope.occurred_at.timestamp())
        steps = payload.get("steps")
        if isinstance(steps, Sequence) and not isinstance(steps, (str, bytes)):
            view["steps"] = [
                {"id": clean_text(step.get("step_id"), 128), "kind": clean_text(step.get("kind"), 32),
                 "state": "pending", "attempt": 0}
                for step in steps[:MAX_STEPS] if isinstance(step, Mapping)]
    elif kind == "ENVIRONMENT_PREPARED":
        view["isolated"] = payload.get("isolated") is True
    elif kind in ("STEP_ATTEMPT_STARTED", "STEP_ATTEMPT_COMPLETED"):
        attempt = _part(payload, "attempt")
        state, step_id = attempt.get("status"), attempt.get("step_id")
        for step in view["steps"]:
            if step["id"] == step_id and state in _STEP_STATES:
                number = attempt.get("attempt")
                step.update(state=state, attempt=number if isinstance(number, int) else step["attempt"])
                edge = "started_at" if kind == "STEP_ATTEMPT_STARTED" else "ended_at"
                step[edge] = event.envelope.occurred_at.timestamp()
                if edge == "started_at":
                    step.pop("ended_at", None)
                break
    elif kind == "OBSERVATION_CAPTURED":
        view["observations"] += 1
    elif kind == "ACTION_PROPOSED":
        view["last_action"] = {"type": clean_text(_part(payload, "action").get("action_type"), 32),
                               "state": "proposed"}
    elif kind in ("ACTION_DISPATCH_COMMITTED", "ACTION_EXECUTED", "ACTION_OUTCOME_UNKNOWN"):
        if kind == "ACTION_EXECUTED":
            view["actions"] += 1
        if view["last_action"]:
            view["last_action"]["state"] = {"ACTION_DISPATCH_COMMITTED": "sent",
                                            "ACTION_EXECUTED": "done"}.get(kind, "unknown")
    elif kind == "FINDING_RECORDED":
        finding = _part(payload, "finding")
        view["finding_count"] += 1
        if len(view["findings"]) < MAX_FINDINGS:
            view["findings"].append({"id": clean_text(finding.get("finding_id"), 128),
                                     "severity": clean_text(finding.get("classification"), 32)})
    elif kind == "RUN_MARKED_INCOMPLETE":
        view["state"] = "finishing"
    elif kind == "RUN_COMPLETED":
        status = payload.get("effective_status")
        view["state"] = status if status in FINAL_STATES else "error"


# ----------------------------------------------------------------------- store


@dataclass
class _Mirror:
    store: AtesEventStore
    projection: dict


class ObservedRunStore:
    """The Control Center's writable side. Watching goes through ``observer``."""

    def __init__(self, database: Path, *, mirror_dir: Path, frame_dir: Path) -> None:
        self.database = Path(database)
        self.mirror_dir, self.frame_dir = private_dir(mirror_dir), private_dir(frame_dir)
        self._lock = threading.RLock()
        self._mirrors: "OrderedDict[str, _Mirror]" = OrderedDict()
        with self._transaction() as conn:
            for statement in _SCHEMA.split(";"):
                if statement.strip():
                    conn.execute(statement)

    def _transaction(self) -> "_Transaction":
        return _Transaction(self.database)

    def close(self) -> None:
        with self._lock:
            while self._mirrors:
                self._mirrors.popitem()[1].store.close()

    # -- what a Node reports --------------------------------------------------

    def put_profile(self, node_id: str, profile: Mapping, *, now: Optional[float] = None) -> None:
        document = {
            "name": clean_text(profile.get("name"), 64) or "Unnamed PC",
            "os": clean_text(profile.get("os"), 64),
            "argus_version": clean_text(profile.get("argus_version"), 64),
            "shares_details": profile.get("shares_details") is True,
        }
        with self._lock, self._transaction() as conn:
            conn.execute(
                "INSERT INTO fleet_node_profiles VALUES(?, ?, ?) ON CONFLICT(node_id) DO UPDATE SET "
                "profile_json=excluded.profile_json, updated_at=excluded.updated_at",
                (node_id, _dump(document), time.time() if now is None else now))
            if not document["shares_details"]:
                rows = conn.execute("SELECT run_id FROM fleet_observed_runs WHERE node_id=? AND "
                                    "(details_json IS NOT NULL OR frame_json IS NOT NULL)", (node_id,)).fetchall()
                conn.execute("UPDATE fleet_observed_runs SET details_json=NULL, frame_json=NULL "
                             "WHERE node_id=?", (node_id,))
                for row in rows:
                    self._drop_frame(row["run_id"])

    def announce(self, node_id: str, run_id: str, *, name: object, details: object = None,
                 ended: bool = False, outcome: object = None, now: Optional[float] = None) -> int:
        """Register or refresh a run; returns the last mirrored sequence."""
        self._check_run_id(run_id)
        current = time.time() if now is None else now
        label = clean_text(name, 200) or "Test run"
        extra = _clean_details(details)
        with self._lock:
            with self._transaction() as conn:
                row = self._owned(conn, node_id, run_id)
                if row is None:
                    conn.execute(
                        "INSERT INTO fleet_observed_runs(run_id, node_id, origin, name, state, first_seen_at, "
                        "last_event_at, projection_json) VALUES(?, ?, ?, ?, 'running', ?, ?, ?)",
                        (run_id, node_id, ORIGIN, label, current, current, _dump(new_projection())))
                    self._prune(conn, node_id)
                conn.execute("UPDATE fleet_observed_runs SET name=?, details_json=? WHERE run_id=?",
                             (label, _dump(extra) if extra is not None else None, run_id))
            mirror = self._mirror(node_id, run_id)
            if ended and mirror.projection["state"] not in FINAL_STATES:
                # The evidence stream has no trusted ending. Say how the Node saw
                # it end; never upgrade that to a pass.
                state = _OUTCOMES.get(str(outcome), "interrupted")
                mirror.projection["state"] = "error" if state == "passed" else state
            self._save(run_id, mirror.projection, current)
            if mirror.projection["state"] in FINAL_STATES:
                self._release(run_id)
            return mirror.projection["last_sequence"]

    def ingest(self, node_id: str, run_id: str, events: Sequence[StoredEvent], *,
               clock: Optional[ClockAssessment] = None, now: Optional[float] = None) -> int:
        """Mirror a contiguous batch; exact replays are accepted and change nothing."""
        self._check_run_id(run_id)
        if len(events) > MAX_BATCH or any(str(event.run_id) != run_id for event in events):
            raise ObservedRunError("the batch is too large or belongs to another run")
        current = time.time() if now is None else now
        with self._lock:
            with self._transaction() as conn:
                if self._owned(conn, node_id, run_id) is None:
                    raise ObservedRunError("announce the run before sending its events")
            mirror = self._mirror(node_id, run_id)
            store = mirror.store
            if events and events[0].sequence > store.next_sequence:
                raise ObservedRunGap(store.next_sequence - 1)
            for before, after in zip(events, events[1:]):
                if after.sequence != before.sequence + 1:
                    raise ObservedRunError("events in a batch must follow each other")
            known = store.events
            fresh = []
            for event in events:
                if event.sequence < store.next_sequence:
                    if known[event.sequence - 1].canonical_line() != event.canonical_line():
                        raise ObservedRunConflict("this event differs from the one already mirrored")
                else:
                    fresh.append(event)
            # Receipts go first: if this process dies between the two writes, the
            # Node replays the same events and the original receipt times stand.
            with self._transaction() as conn:
                for event in fresh:
                    digest = "sha256:" + hashlib.sha256(event.canonical_line()).hexdigest()
                    conn.execute(
                        "INSERT INTO fleet_observed_receipts VALUES(?, ?, ?, ?, ?, ?, ?, ?) "
                        "ON CONFLICT(run_id, sequence) DO NOTHING",
                        (run_id, event.sequence, str(event.event_id), digest, current,
                         clock.node_minus_control_offset_ms if clock else None,
                         clock.uncertainty_ms if clock else None,
                         clock.sample_age_ms if clock else None))
                    kept = conn.execute("SELECT event_digest FROM fleet_observed_receipts WHERE run_id=? "
                                        "AND sequence=?", (run_id, event.sequence)).fetchone()
                    if kept["event_digest"] != digest:
                        raise ObservedRunConflict("this event differs from the one first received")
            try:
                for event in fresh:
                    store.append_event(event)
                    fold_event(mirror.projection, event)
            except Exception:
                self._release(run_id)
                raise
            if fresh:
                self._save(run_id, mirror.projection, current)
            committed = store.next_sequence - 1
            if mirror.projection["state"] in FINAL_STATES:
                self._release(run_id)
            return committed

    def put_frame(self, node_id: str, run_id: str, jpeg: bytes, *, captured_at: float,
                  observation_id: str, now: Optional[float] = None) -> None:
        """Keep only the newest picture of a run that is still going."""
        self._check_run_id(run_id)
        if not jpeg.startswith(b"\xff\xd8\xff") or len(jpeg) > FRAME_MAX_BYTES:
            raise ObservedRunError("live pictures must be small JPEG files")
        with self._lock, self._transaction() as conn:
            row = self._owned(conn, node_id, run_id)
            profile = conn.execute("SELECT profile_json FROM fleet_node_profiles WHERE node_id=?",
                                   (node_id,)).fetchone()
            if row is None or profile is None or not json.loads(profile["profile_json"])["shares_details"]:
                raise ObservedRunError("this PC doesn't share live pictures")
            if row["state"] in FINAL_STATES:
                return
            write_bytes(self.frame_dir / f"{run_id}.jpg", jpeg)
            conn.execute("UPDATE fleet_observed_runs SET frame_json=? WHERE run_id=?", (_dump({
                "captured_at": captured_at, "received_at": time.time() if now is None else now,
                "observation_id": clean_text(observation_id, 128),
                "sha256": hashlib.sha256(jpeg).hexdigest(),
            }), run_id))

    def forget_node(self, node_id: str) -> None:
        """Drop everything mirrored from a PC that was removed; its own copy stays with it."""
        with self._lock, self._transaction() as conn:
            for row in conn.execute("SELECT run_id FROM fleet_observed_runs WHERE node_id=?",
                                    (node_id,)).fetchall():
                self._forget_run(conn, node_id, row["run_id"])
            conn.execute("DELETE FROM fleet_node_profiles WHERE node_id=?", (node_id,))
            shutil.rmtree(self.mirror_dir / node_id, ignore_errors=True)

    # -- internals --------------------------------------------------------------

    @staticmethod
    def _check_run_id(run_id: str) -> None:
        if not isinstance(run_id, str) or not _RUN_ID_RE.fullmatch(run_id):
            raise ObservedRunError("invalid run id")

    @staticmethod
    def _owned(conn: sqlite3.Connection, node_id: str, run_id: str) -> Optional[sqlite3.Row]:
        row = conn.execute("SELECT * FROM fleet_observed_runs WHERE run_id=?", (run_id,)).fetchone()
        if row is not None and row["node_id"] != node_id:
            raise ObservedRunConflict("this run belongs to another PC")
        return row

    def _mirror(self, node_id: str, run_id: str) -> _Mirror:
        mirror = self._mirrors.pop(run_id, None)
        if mirror is None:
            project = private_dir(self.mirror_dir / node_id)
            store = AtesEventStore(project, RunId(run_id), repair_trailing_partial=True)
            projection = new_projection()
            for event in store.events:
                fold_event(projection, event)
            with self._transaction() as conn:
                row = conn.execute("SELECT state FROM fleet_observed_runs WHERE run_id=?", (run_id,)).fetchone()
            if row is not None and row["state"] in FINAL_STATES:
                projection["state"] = row["state"]
            mirror = _Mirror(store, projection)
        self._mirrors[run_id] = mirror
        while len(self._mirrors) > _OPEN_MIRRORS:
            self._mirrors.popitem(last=False)[1].store.close()
        return mirror

    def _release(self, run_id: str) -> None:
        mirror = self._mirrors.pop(run_id, None)
        if mirror is not None:
            mirror.store.close()

    def _save(self, run_id: str, projection: dict, now: float) -> None:
        final = projection["state"] in FINAL_STATES
        with self._transaction() as conn:
            conn.execute(
                "UPDATE fleet_observed_runs SET state=?, projection_json=?, last_event_at=MAX(last_event_at, ?), "
                "ended_at=CASE WHEN ? THEN COALESCE(ended_at, ?) ELSE NULL END, "
                "frame_json=CASE WHEN ? THEN NULL ELSE frame_json END WHERE run_id=?",
                (projection["state"], _dump(projection), now, final, now, final, run_id))
        if final:
            self._drop_frame(run_id)

    def _drop_frame(self, run_id: str) -> None:
        _discard(self.frame_dir / f"{run_id}.jpg")

    def _prune(self, conn: sqlite3.Connection, node_id: str) -> None:
        for row in conn.execute(
                "SELECT run_id FROM fleet_observed_runs WHERE node_id=? AND ended_at IS NOT NULL "
                "ORDER BY first_seen_at DESC LIMIT -1 OFFSET ?", (node_id, _KEEP_RUNS_PER_NODE)).fetchall():
            self._forget_run(conn, node_id, row["run_id"])

    def _forget_run(self, conn: sqlite3.Connection, node_id: str, run_id: str) -> None:
        mirror = self._mirrors.pop(run_id, None)
        if mirror is None:
            try:
                store = AtesEventStore(self.mirror_dir / node_id, RunId(run_id), repair_trailing_partial=True)
            except Exception:  # noqa: BLE001 - a damaged mirror must not block forgetting it
                store = None
        else:
            store = mirror.store
        if store is not None:
            run_dir = store.run_dir
            store.close()
            shutil.rmtree(run_dir, ignore_errors=True)
            _discard(run_dir.parent / f".ates-authority-{run_dir.name}.lock")
        self._drop_frame(run_id)
        conn.execute("DELETE FROM fleet_observed_receipts WHERE run_id=?", (run_id,))
        conn.execute("DELETE FROM fleet_observed_runs WHERE run_id=?", (run_id,))


class _Transaction:
    def __init__(self, database: Path) -> None:
        self._conn = sqlite3.connect(database, timeout=10.0, isolation_level=None)
        self._conn.row_factory = sqlite3.Row

    def __enter__(self) -> sqlite3.Connection:
        try:
            for pragma in ("foreign_keys = ON", "journal_mode = WAL", "synchronous = FULL"):
                self._conn.execute(f"PRAGMA {pragma}")
            self._conn.execute("BEGIN IMMEDIATE")
        except BaseException:
            self._conn.close()
            raise
        return self._conn

    def __exit__(self, exc_type, *_exc) -> None:
        try:
            self._conn.execute("COMMIT" if exc_type is None else "ROLLBACK")
        finally:
            self._conn.close()


def _discard(path: Path) -> None:
    try:
        path.unlink(missing_ok=True)
    except OSError:
        pass  # Windows keeps a file that somebody has open; nothing refers to it any more.


def _dump(value: object) -> str:
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)


def _clean_details(value: object) -> Optional[dict]:
    """Rebuild a Node's readable extras from known fields only."""
    if not isinstance(value, Mapping):
        return None
    steps, findings, notes = value.get("steps"), value.get("findings"), value.get("notes")
    return {
        "target": clean_text(value.get("target"), 300),
        "error": clean_text(value.get("error"), 1000),
        "steps": [clean_text(text, 500) for text in steps[:MAX_STEPS]] if isinstance(steps, list) else [],
        "findings": {
            clean_text(key, 128): {"title": clean_text(item.get("title"), 300),
                                   "description": clean_text(item.get("description"), 1000)}
            for key, item in list(findings.items())[:MAX_FINDINGS] if isinstance(item, Mapping)
        } if isinstance(findings, Mapping) else {},
        "notes": {
            clean_text(key, 8): {field: clean_text(item.get(field), 500)
                                 for field in ("expected", "actual", "note") if item.get(field)}
            for key, item in list(notes.items())[:MAX_STEPS] if isinstance(item, Mapping)
        } if isinstance(notes, Mapping) else {},
    }
