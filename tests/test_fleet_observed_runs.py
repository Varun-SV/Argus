"""How the watching PC stores and summarizes what the other PCs report."""
from __future__ import annotations

import hashlib
import io
import json
import sqlite3
from dataclasses import replace

import pytest
from PIL import Image

from argus.ates import AtesEventStore, RunId
from argus.fleet import observed_runs
from argus.fleet.control_center import ControlCenter
from argus.fleet.enrollment import EnrollmentAcknowledgement, EnrollmentRequest
from argus.fleet.identity import NodeKeyPair
from argus.fleet.observed_runs import (
    ObservedRunConflict,
    ObservedRunError,
    ObservedRunGap,
    fold_event,
    new_projection,
)
from tests.fleet_lab import PC, STEP_TEXT


@pytest.fixture
def center(tmp_path):
    center = ControlCenter(tmp_path / "watcher")
    yield center
    center.close()


@pytest.fixture(scope="module")
def recorded(tmp_path_factory):
    """The canonical events of one failed two-step run."""
    with pytest.MonkeyPatch.context() as patch:
        pc = PC(tmp_path_factory.mktemp("recorded"), "tester", patch)
        result = pc.run(passes=False)
        return result.ates_run_id, pc.events(result.ates_run_id)


def _node(center: ControlCenter, *, details: bool = True) -> str:
    credential, key = center.registry.issue_bootstrap_credential(), NodeKeyPair.generate()
    pending = center.registry.enroll(
        EnrollmentRequest.create(control_center_id=center.control_center_id, key_pair=key),
        bootstrap_credential_id=credential.credential_id, bootstrap_secret=credential.secret)
    center.registry.acknowledge(EnrollmentAcknowledgement.create(result=pending, key_pair=key))
    center.runs.put_profile(pending.node_id, {"name": "PC", "os": "Test OS", "shares_details": details})
    return pending.node_id


def _row(center, run_id):
    conn = sqlite3.connect(center.database)
    conn.row_factory = sqlite3.Row
    try:
        return conn.execute("SELECT * FROM fleet_observed_runs WHERE run_id=?", (run_id,)).fetchone()
    finally:
        conn.close()


def _jpeg(color="red"):
    out = io.BytesIO()
    Image.new("RGB", (40, 30), color).save(out, "JPEG")
    return out.getvalue()


def test_mirrored_evidence_is_the_same_bytes_and_replays_change_nothing(center, recorded):
    run_id, events = recorded
    node = _node(center)
    assert center.runs.announce(node, run_id, name="payroll") == 0

    assert center.runs.ingest(node, run_id, events[:5]) == 5
    assert center.runs.ingest(node, run_id, events[3:9]) == 9
    assert center.runs.ingest(node, run_id, events) == len(events)
    assert center.runs.ingest(node, run_id, events[:4]) == len(events)

    with AtesEventStore(center.dir / "observed" / node, RunId(run_id)) as mirror:
        assert [e.canonical_line() for e in mirror.events] == [e.canonical_line() for e in events]


def test_the_first_receipt_time_stands(center, recorded):
    run_id, events = recorded
    node = _node(center)
    center.runs.announce(node, run_id, name="payroll", now=100.0)
    center.runs.ingest(node, run_id, events[:3], now=101.0)
    center.runs.ingest(node, run_id, events[:4], now=202.0)

    conn = sqlite3.connect(center.database)
    try:
        rows = conn.execute("SELECT received_at, event_digest FROM fleet_observed_receipts "
                            "WHERE run_id=? ORDER BY sequence", (run_id,)).fetchall()
    finally:
        conn.close()
    assert [row[0] for row in rows] == [101.0, 101.0, 101.0, 202.0]
    assert rows[0][1] == "sha256:" + hashlib.sha256(events[0].canonical_line()).hexdigest()


def test_missing_events_are_asked_for_instead_of_skipped(center, recorded):
    run_id, events = recorded
    node = _node(center)
    center.runs.announce(node, run_id, name="payroll")
    center.runs.ingest(node, run_id, events[:2])

    with pytest.raises(ObservedRunGap) as gap:
        center.runs.ingest(node, run_id, events[4:6])
    assert gap.value.committed_sequence == 2
    with pytest.raises(ObservedRunError, match="follow each other"):
        center.runs.ingest(node, run_id, (events[2], events[4]))


def test_rewritten_evidence_is_refused(center, recorded):
    run_id, events = recorded
    node = _node(center)
    center.runs.announce(node, run_id, name="payroll")
    center.runs.ingest(node, run_id, events[:3])
    changed = replace(events[1], envelope=replace(events[1].envelope, event_id=events[2].envelope.event_id))

    with pytest.raises(ObservedRunConflict):
        center.runs.ingest(node, run_id, (changed,))


def test_a_pc_can_only_report_its_own_runs(center, recorded):
    run_id, events = recorded
    owner, other = _node(center), _node(center)
    center.runs.announce(owner, run_id, name="payroll")

    for attempt in (lambda: center.runs.announce(other, run_id, name="mine now"),
                    lambda: center.runs.ingest(other, run_id, events[:1]),
                    lambda: center.runs.put_frame(other, run_id, _jpeg(), captured_at=1.0, observation_id="")):
        with pytest.raises(ObservedRunConflict, match="another PC"):
            attempt()


@pytest.mark.parametrize("run_id", ["", "RUN-", "RUN-../../x", "RUN-a/b", "RUN-é", "run-1", None, "RUN-" + "a" * 97])
def test_a_run_id_never_becomes_a_path(center, run_id):
    with pytest.raises(ObservedRunError, match="invalid run id"):
        center.runs.announce(_node(center), run_id, name="x")


@pytest.mark.parametrize("outcome, state", [
    ("pass", "error"), ("fail", "failed"), ("error", "error"), ("cancelled", "cancelled"), (None, "interrupted"),
    ("anything", "interrupted")])
def test_a_run_without_trusted_ending_is_never_shown_as_passed(center, recorded, outcome, state):
    run_id, events = recorded
    node = _node(center)
    center.runs.announce(node, run_id, name="payroll")
    center.runs.ingest(node, run_id, events[:6])
    center.runs.announce(node, run_id, name="payroll", ended=True, outcome=outcome)

    assert _row(center, run_id)["state"] == state


def test_the_outcome_comes_from_the_evidence_when_it_has_one(center, recorded):
    run_id, events = recorded
    node = _node(center)
    center.runs.announce(node, run_id, name="payroll")
    center.runs.ingest(node, run_id, events)
    center.runs.announce(node, run_id, name="payroll", ended=True, outcome="pass")

    assert _row(center, run_id)["state"] == "failed"


def test_the_summary_can_be_rebuilt_from_the_mirror(center, recorded):
    run_id, events = recorded
    node = _node(center)
    center.runs.announce(node, run_id, name="payroll")
    center.runs.ingest(node, run_id, events[:7])
    before = json.loads(_row(center, run_id)["projection_json"])
    center.runs.close()  # As after a restart: nothing is left in memory.
    center.runs.announce(node, run_id, name="payroll")

    assert json.loads(_row(center, run_id)["projection_json"]) == before
    rebuilt = new_projection()
    for event in events[:7]:
        fold_event(rebuilt, event)
    assert rebuilt == before


def test_unexpected_payload_shapes_are_skipped(recorded):
    _, events = recorded
    view = new_projection()
    for event in events:
        for payload in ({}, {"run": 3, "steps": "abc"}, {"attempt": []}, {"finding": None}, {"action": "x"}):
            fold_event(view, replace(event, envelope=event.envelope, payload=payload))
    assert view["steps"] == []


def test_pictures_are_the_newest_only_and_go_when_the_run_ends(center, recorded):
    run_id, events = recorded
    node = _node(center)
    center.runs.announce(node, run_id, name="payroll")
    path = center.dir / "frames" / f"{run_id}.jpg"

    for color in ("red", "blue"):
        center.runs.put_frame(node, run_id, _jpeg(color), captured_at=5.0, observation_id="OBS-1")
    assert path.read_bytes() == _jpeg("blue")
    with pytest.raises(ObservedRunError, match="JPEG"):
        center.runs.put_frame(node, run_id, b"<svg onload=alert(1)>", captured_at=5.0, observation_id="")

    center.runs.ingest(node, run_id, events)
    assert not path.exists() and _row(center, run_id)["frame_json"] is None
    center.runs.put_frame(node, run_id, _jpeg(), captured_at=5.0, observation_id="")
    assert not path.exists()


def test_a_pc_that_shares_progress_only_cannot_send_pictures(center, recorded):
    run_id, _ = recorded
    node = _node(center, details=False)
    center.runs.announce(node, run_id, name="payroll")

    with pytest.raises(ObservedRunError, match="doesn't share"):
        center.runs.put_frame(node, run_id, _jpeg(), captured_at=1.0, observation_id="")


def test_turning_details_off_deletes_what_was_already_sent(center, recorded):
    run_id, events = recorded
    node = _node(center)
    center.runs.announce(node, run_id, name="payroll", details={"steps": [STEP_TEXT], "error": "no"})
    center.runs.ingest(node, run_id, events[:4])
    center.runs.put_frame(node, run_id, _jpeg(), captured_at=1.0, observation_id="")

    center.runs.put_profile(node, {"name": "PC", "shares_details": False})

    row = _row(center, run_id)
    assert row["details_json"] is None and row["frame_json"] is None
    assert not list((center.dir / "frames").iterdir())
    assert row["name"] == "payroll"


def test_forgetting_a_pc_removes_every_copy_and_nothing_else(center, recorded):
    run_id, events = recorded
    gone, stays = _node(center), _node(center)
    center.runs.announce(gone, run_id, name="payroll", details={"steps": [STEP_TEXT]})
    center.runs.ingest(gone, run_id, events)
    center.runs.announce(stays, "RUN-other", name="other")

    center.runs.forget_node(gone)

    assert _row(center, run_id) is None and _row(center, "RUN-other") is not None
    assert not (center.dir / "observed" / gone).exists()


def test_old_finished_runs_make_room_for_new_ones(center, recorded, monkeypatch):
    monkeypatch.setattr(observed_runs, "_KEEP_RUNS_PER_NODE", 3)
    node = _node(center)
    for index in range(8):
        center.runs.announce(node, f"RUN-{index}", name="x", ended=True, now=100.0 + index)
    center.runs.announce(node, "RUN-new", name="x", now=200.0)

    runs = center.dir / "observed" / node / ".argus" / "runs"
    assert len([item for item in runs.iterdir() if item.is_dir()]) <= 5
    assert _row(center, "RUN-0") is None and _row(center, "RUN-7") is not None
    assert len(list(runs.iterdir())) <= 10  # Locks of forgotten runs go too.


def test_details_keep_known_fields_only(center):
    node = _node(center)
    center.runs.announce(node, "RUN-x", name="\x1b[31mred", details={
        "steps": ["a\nb", 7], "target": "t" * 900, "error": None, "extra": "dropped",
        "findings": {"F": {"title": "T", "html": "<b>"}, "G": "no"}, "notes": {"0": {"actual": "A", "x": 1}}})

    row = _row(center, "RUN-x")
    details = json.loads(row["details_json"])
    assert row["name"] == "[31mred"
    assert details["steps"] == ["a b", "7"] and len(details["target"]) == 300
    assert set(details) == {"target", "error", "steps", "findings", "notes"}
    assert details["findings"] == {"F": {"title": "T", "description": ""}}
    assert details["notes"] == {"0": {"actual": "A"}}
