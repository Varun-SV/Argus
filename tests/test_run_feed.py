"""What a test run leaves for the Fleet Node Agent, and what it must never do."""
from __future__ import annotations

import json
import subprocess
import sys
import textwrap
from pathlib import Path

import pytest

from argus.engine import run_feed
from argus.fleet.node_agent import Membership
from argus.local_state import FileLease, clean_text, read_json, write_json
from tests.fleet_lab import PC, STEP_TEXT


@pytest.fixture
def pc(tmp_path, monkeypatch):
    return PC(tmp_path, "tester", monkeypatch).use()


def _joined(pc: PC, *, details: bool) -> PC:
    pc.feed.mkdir(parents=True)
    write_json(pc.root / "node" / "sharing.json", {"details": details})
    return pc


def _entry(pc: PC, run_id: str) -> Path:
    return pc.feed / run_id


def test_a_pc_outside_any_fleet_writes_nothing(pc):
    result = pc.run()

    assert result.status == "pass"
    assert not pc.root.exists()


def test_progress_sharing_leaves_no_readable_content_on_disk(pc):
    result = _joined(pc, details=False).run(passes=False)
    entry = _entry(pc, result.ates_run_id)

    assert sorted(item.name for item in entry.iterdir()) == ["alive.lock", "outcome.json", "run.json"]
    run = read_json(entry / "run.json")
    assert run["name"] == "payroll" and run["kind"] == "scripted"
    assert Path(run["evidence_path"]).read_bytes() == pc.evidence(result.ates_run_id)
    assert read_json(entry / "outcome.json")["status"] == "fail"
    assert not any(STEP_TEXT.encode() in item.read_bytes() for item in entry.iterdir())


def test_details_carry_steps_failures_and_a_small_picture(pc):
    result = _joined(pc, details=True).run(passes=False)
    entry = _entry(pc, result.ates_run_id)

    details = read_json(entry / "details.json")
    assert details["steps"][0] == STEP_TEXT
    assert details["target"] == "https://intranet.example/pay"
    assert details["notes"]["1"]
    picture = (entry / "frame.jpg").read_bytes()
    assert picture.startswith(b"\xff\xd8\xff") and len(picture) <= run_feed.FRAME_MAX_BYTES


@pytest.mark.parametrize("adapter, environment, shareable", [
    ("browser", "local", True), ("desktop-gui", "capsule", True), ("cli", "capsule", True),
    ("desktop-gui", "local", False), ("linux-gui", "local", False), ("cli", "local", False)])
def test_only_capsules_and_browser_pages_may_be_shown(adapter, environment, shareable):
    assert run_feed.screen_is_shareable(adapter, environment) is shareable


def test_a_desktop_run_never_stores_a_picture_of_this_pcs_own_desktop(pc):
    result = _joined(pc, details=True).run(adapter="desktop-gui")

    entry = _entry(pc, result.ates_run_id)
    assert read_json(entry / "details.json")["steps"]
    assert not list(entry.glob("frame*"))


def test_turning_details_off_during_a_run_stops_them_at_once(pc):
    member = Membership(pc.root / "node", {})
    _joined(pc, details=True)
    result = pc.run(passes=False, during=lambda: member.share_details(False))

    entry = _entry(pc, result.ates_run_id)
    assert sorted(item.name for item in entry.iterdir()) == ["alive.lock", "outcome.json", "run.json"]


def test_a_feed_that_cannot_be_written_never_changes_the_run(pc, monkeypatch):
    def broken(*_args, **_kwargs):
        raise OSError("disk full")

    _joined(pc, details=True)
    monkeypatch.setattr(run_feed, "write_json", broken)
    result = pc.run()

    assert result.status == "pass"
    assert pc.events(result.ates_run_id)[-1].envelope.event_type.value == "RUN_COMPLETED"


def test_a_killed_run_releases_its_lock_and_claims_no_outcome(pc):
    _joined(pc, details=False)
    script = textwrap.dedent("""
        import os, sys
        from pathlib import Path
        from argus.engine.run_feed import run_feed
        with run_feed() as feed:
            feed.start(run_id="RUN-killed", evidence_path=Path(sys.argv[1]), kind="run", name="killed",
                       adapter_type="cli", environment_type="local")
            print("going", flush=True)
            sys.stdin.readline()
            os._exit(9)
    """)
    child = subprocess.Popen([sys.executable, "-c", script, str(pc.project / "evidence.jsonl")],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    assert child.stdout.readline().strip() == "going"
    lock = _entry(pc, "RUN-killed") / "alive.lock"
    assert FileLease.held(lock)

    child.communicate("\n", timeout=30)

    assert not FileLease.held(lock)
    assert not (lock.parent / "outcome.json").exists()


def test_entries_nobody_collects_are_bounded(pc, monkeypatch):
    monkeypatch.setattr(run_feed, "_KEEP_ENTRIES", 2)
    _joined(pc, details=False)
    runs = [pc.run().ates_run_id for _ in range(5)]

    kept = {item.name for item in pc.feed.iterdir()}
    assert runs[-1] in kept and len(kept) == 3


def test_text_from_a_test_is_one_clean_line():
    assert clean_text("pay\x1b[31m\n\u202enow\t!", 50) == "pay[31m now !"
    assert clean_text("x" * 80, 10) == "x" * 9 + "…"
    assert clean_text(None) == ""


def test_a_lease_has_one_owner_at_a_time(tmp_path):
    path = tmp_path / "x.lock"
    with FileLease(path):
        assert FileLease.held(path)
        with pytest.raises(OSError):
            FileLease(path, wait=0)
    assert not FileLease.held(path)


def test_state_files_are_replaced_whole(tmp_path):
    path = tmp_path / "state.json"
    write_json(path, {"a": 1})
    write_json(path, {"a": 2})

    assert json.loads(path.read_text(encoding="utf-8")) == {"a": 2}
    assert [item.name for item in tmp_path.iterdir()] == ["state.json"]
    path.write_text("{half", encoding="utf-8")
    assert read_json(path) is None
