"""Watching real Argus runs on several PCs, over the real encrypted link."""
from __future__ import annotations

import json
import os
import subprocess
import sys
import time
from pathlib import Path

import pytest

from argus.fleet import control_center as control_center_module
from argus.fleet import node_agent
from argus.fleet.channel import FleetChannelError, FleetClient, FleetRefused, JoinCode, session_payload
from argus.fleet.control_center import ControlCenter, ControlCenterServer, _OPEN_CALLS, _SESSION_CALLS
from argus.fleet.heartbeat_impl import FleetHeartbeatError
from argus.fleet.host import FleetHost
from argus.fleet.identity import NodeKeyPair, canonical_signed_message
from argus.fleet.node_agent import AlreadyJoined, Membership, NodeAgent, _Link, join, leave
from argus.fleet.observer import FleetObserver
from argus.local_state import FileLease, LeaseHeld
from tests.fleet_lab import PC, STEP_TEXT, Watcher

REPO = Path(__file__).resolve().parents[1]


@pytest.fixture
def watcher(tmp_path, monkeypatch):
    watcher = Watcher(tmp_path, monkeypatch).start()
    yield watcher
    watcher.stop()


@pytest.fixture
def new_pc(tmp_path, monkeypatch):
    made = []

    def make(name: str) -> PC:
        made.append(PC(tmp_path, name, monkeypatch))
        return made[-1]

    yield make
    for pc in made:
        pc.disconnect()


@pytest.fixture
def pc(watcher, new_pc):
    pc = new_pc("lab-1")
    pc.join(watcher.code(), details=True)
    pc.connect()
    return pc


def _only(items: list) -> dict:
    assert len(items) == 1
    return items[0]


def _node_id(pc: PC) -> str:
    return Membership.load(pc.root).record["node_id"]


# ------------------------------------------------------------------- joining


def test_a_join_code_works_once(watcher, new_pc):
    code = watcher.code()
    new_pc("first").join(code)

    with pytest.raises(FleetChannelError, match="already used"):
        new_pc("second").join(code)
    assert Membership.load(new_pc("third").root) is None


def test_an_expired_join_code_is_refused_and_leaves_no_identity(watcher, new_pc):
    pc = new_pc("late")
    code = watcher.code(ttl_seconds=1)
    time.sleep(1.1)

    with pytest.raises(FleetChannelError, match="expired"):
        pc.join(code)
    assert Membership.load(pc.root) is None


def test_a_join_that_lost_its_last_answer_finishes_as_the_same_pc(watcher, new_pc, monkeypatch):
    pc, code = new_pc("flaky"), watcher.code()
    real = FleetClient.call

    def cut_off(self, method, path, *args, **kwargs):
        answer = real(self, method, path, *args, **kwargs)
        if path == "/fleet/v1/enroll":
            raise FleetChannelError("cut off")
        return answer

    with monkeypatch.context() as patch:
        patch.setattr(FleetClient, "call", cut_off)
        with pytest.raises(FleetChannelError):
            pc.join(code)
    assert not Membership.load(pc.root).active

    pc.join(code)
    assert Membership.load(pc.root).active
    pc.connect().step()
    assert [item["name"] for item in watcher.observer.overview()["pcs"]] == ["flaky"]


def test_a_pc_reports_to_one_argus_at_a_time(watcher, new_pc, tmp_path, monkeypatch):
    pc = new_pc("shared")
    pc.join(watcher.code())
    other = Watcher(tmp_path, monkeypatch, "other").start()
    try:
        with pytest.raises(AlreadyJoined, match="Leave that one first"):
            pc.join(other.code())
        assert leave(root=pc.root) is True
        pc.join(other.code())
        assert Membership.load(pc.root).active
    finally:
        other.stop()


def test_a_fresh_code_brings_a_pc_back_after_the_watching_pc_moved(watcher, pc):
    """New address or port: same identity, same history, no second entry."""
    before = _node_id(pc)
    run_id = pc.run().ates_run_id
    pc.agent.step()
    watcher.stop()
    watcher.start(port=0)
    pc.agent._next_beat = 0.0
    assert pc.agent.step() > 0 and pc.agent.state == "connecting"
    pc.disconnect()

    pc.join(watcher.code(), details=True)
    pc.connect().step()

    assert _node_id(pc) == before
    view = watcher.observer.overview()
    assert len(view["pcs"]) == 1 and _only(view["runs"])["id"] == run_id


# ------------------------------------------------------------------ watching


def test_progress_is_visible_while_the_test_is_still_running(watcher, pc):
    glimpses = []

    def look():
        pc.agent.step()
        overview = watcher.observer.overview()
        glimpses.append((_only(overview["pcs"]), _only(overview["runs"]),
                         watcher.observer.run(overview["runs"][0]["id"])))

    result = pc.run(passes=False, during=look)
    machine, run, detail = glimpses[0]

    assert machine["name"] == "lab-1" and machine["state"] == "online" and machine["running"] == [run["id"]]
    assert run["state"] == "running" and not run["ended"]
    assert (run["steps_done"], run["steps_total"]) == (0, 2)
    assert detail["steps"][0]["state"] == "running" and detail["steps"][0]["text"] == STEP_TEXT
    assert detail["picture"]["available"]
    assert result.ates_run_id == run["id"]

    pc.agent.step()
    done = watcher.observer.run(run["id"])
    assert done["state"] == "failed" and (done["steps_done"], done["steps_failed"]) == (2, 1)
    assert not done["picture"]["available"] and watcher.observer.picture(run["id"]) is None
    assert watcher.mirrored(pc, run["id"]) == pc.evidence(run["id"])
    assert list(pc.feed.iterdir()) == []


def test_progress_sharing_never_sends_readable_content(watcher, new_pc):
    pc = new_pc("private")
    pc.join(watcher.code())
    pc.connect()
    run_id = pc.run(passes=False, during=lambda: pc.agent.step()).ates_run_id
    pc.agent.step()

    run = watcher.observer.run(run_id)
    assert run["state"] == "failed" and run["steps_total"] == 2
    assert not run["details"] and all(step["text"] == "" for step in run["steps"])
    watcher.stop()  # Windows doesn't let anybody read a file whose lock is held.
    stored = b"".join(path.read_bytes() for path in (watcher.root / "control-center").rglob("*") if path.is_file())
    assert STEP_TEXT.encode() not in stored and b"intranet.example" not in stored


def test_turning_details_off_removes_them_from_the_watching_pc(watcher, pc):
    run_id = pc.run().ates_run_id
    pc.agent.step()
    assert watcher.observer.run(run_id)["steps"][0]["text"] == STEP_TEXT

    Membership.load(pc.root).share_details(False)
    pc.agent.step()

    assert not watcher.observer.run(run_id)["details"]


def test_a_killed_run_is_shown_as_interrupted(watcher, pc):
    script = (
        "import os, sys\n"
        "from pathlib import Path\n"
        "from tests.fleet_lab import PC\n"
        "class Patch:\n"
        "    def setenv(self, key, value): os.environ[key] = value\n"
        "pc = PC.__new__(PC)\n"
        "pc.root, pc.project, pc._monkeypatch = Path(sys.argv[1]), Path(sys.argv[2]), Patch()\n"
        "pc.run(during=lambda: os._exit(9))\n")
    child = subprocess.run([sys.executable, "-c", script, str(pc.root), str(pc.project)], cwd=REPO, timeout=60)
    assert child.returncode == 9

    pc.agent.step()

    run = _only(watcher.observer.overview()["runs"])
    assert run["state"] == "interrupted" and run["ended"]


def test_a_pc_that_goes_silent_is_offline_and_its_test_unknown(watcher, pc):
    pc.run(during=pc.agent.step)
    now = time.time()

    assert _only(watcher.observer.overview(now=now + 20)["pcs"])["state"] == "online"
    later = watcher.observer.overview(now=now + 60)
    assert _only(later["pcs"])["state"] == "offline"
    assert _only(later["runs"])["state"] == "unknown" and not _only(later["runs"])["ended"]


def test_runs_made_while_out_of_contact_arrive_later_in_full(watcher, pc):
    port = watcher.server.port
    first = pc.run(during=pc.agent.step).ates_run_id  # Half reported when contact is lost.
    watcher.stop()
    assert pc.agent.step() > 0 and pc.agent.state == "connecting"
    second = pc.run(passes=False).ates_run_id

    watcher.start(port=port)
    for _ in range(3):
        pc.agent.step()

    assert pc.agent.state == "connected"
    states = {run["id"]: run["state"] for run in watcher.observer.overview()["runs"]}
    assert states == {first: "passed", second: "failed"}
    for run_id in (first, second):
        assert watcher.mirrored(pc, run_id) == pc.evidence(run_id)


def test_a_restarted_agent_continues_where_the_last_one_stopped(watcher, pc):
    agents = [pc.agent]

    def restart():
        agents[-1].step()
        pc.disconnect()
        agents.append(pc.connect())

    run_id = pc.run(during=restart).ates_run_id
    pc.agent.step()

    assert pc.agent.state == "connected"
    assert _only(watcher.observer.overview()["runs"])["state"] == "passed"
    assert watcher.mirrored(pc, run_id) == pc.evidence(run_id)


def test_one_agent_reports_for_a_pc_at_a_time(pc, monkeypatch):
    monkeypatch.setattr(node_agent, "FileLease", lambda path, wait: FileLease(path, wait=0))

    with pytest.raises(LeaseHeld):
        NodeAgent(Membership.load(pc.root))


def test_one_unreadable_run_does_not_hold_up_the_others(watcher, pc):
    broken = pc.run().ates_run_id
    entry = json.loads((pc.feed / broken / "run.json").read_text(encoding="utf-8"))
    Path(entry["evidence_path"]).write_bytes(b"not evidence\n")
    good = pc.run(name="fine").ates_run_id

    for _ in range(6):
        pc.agent.step()

    states = {run["id"]: run["state"] for run in watcher.observer.overview()["runs"]}
    assert states[good] == "passed"
    assert states.get(broken) != "passed"
    assert list(pc.feed.iterdir()) == []


# ------------------------------------------------------------------- parting


def test_removing_a_pc_ends_its_access_and_deletes_its_copies(watcher, pc):
    run_id = pc.run().ates_run_id
    pc.agent.step()

    ControlCenter(watcher.root).remove_node(_node_id(pc))  # As another process on the watching PC would.
    assert watcher.observer.overview() | {"at": 0, "name": ""} == {"at": 0, "name": "", "pcs": [], "runs": []}
    pc.agent._next_beat = 0.0
    pc.agent.step()

    assert pc.agent.state == "removed"
    assert watcher.observer.run(run_id) is None
    assert not list((watcher.root / "control-center" / "observed").iterdir())
    assert pc.evidence(run_id)  # The PC keeps its own results.
    assert leave(root=pc.root) is True


def test_a_removed_pc_can_come_back_with_a_new_code(watcher, pc):
    old = _node_id(pc)
    watcher.center.remove_node(old)
    pc.disconnect()

    pc.join(watcher.code())
    pc.connect().step()

    assert _node_id(pc) != old
    assert [item["id"] for item in watcher.observer.overview()["pcs"]] == [_node_id(pc)]


def test_leaving_tells_the_watching_pc_and_erases_the_identity(watcher, pc):
    pc.run()
    pc.agent.step()

    assert leave(root=pc.root) is True

    assert Membership.load(pc.root) is None
    assert not (pc.root / "node" / "identity.key").exists() and not pc.feed.exists()
    assert watcher.observer.overview()["pcs"] == []
    assert pc.agent.step() == 0.0 and pc.agent.state == "gone"


def test_leaving_works_when_the_watching_pc_is_off(watcher, pc):
    watcher.stop()

    assert leave(root=pc.root) is False
    assert Membership.load(pc.root) is None


# ------------------------------------------------------------ trust boundary


def test_the_protocol_has_no_way_to_start_or_change_anything_on_a_pc():
    assert set(_OPEN_CALLS) | set(_SESSION_CALLS) == {
        "enroll", "enroll/acknowledge", "session/challenge", "session",
        "heartbeat", "clock/probe", "clock/answer", "profile", "leave"}


def test_an_answer_that_asks_for_something_else_is_ignored(watcher, pc, monkeypatch):
    real = control_center_module.NodeGateway.heartbeat
    monkeypatch.setattr(control_center_module.NodeGateway, "heartbeat", lambda self, *args: {
        **real(self, *args), "run": "calc.exe", "command": ["rm", "-rf", "/"], "share_details": True})
    Membership.load(pc.root).share_details(False)

    pc.agent.step()

    assert pc.agent.state == "connected" and not Membership.load(pc.root).shares_details


def _raw_client(watcher: Watcher) -> FleetClient:
    code = JoinCode.decode(watcher.code())
    return FleetClient(code.addresses, code.port, code.certificate_sha256)


@pytest.mark.parametrize("path", ["heartbeat", "profile", "leave", "runs/RUN-x", "runs/RUN-x/events",
                                  "runs/RUN-x/frame", "clock/probe", "anything"])
def test_reports_need_a_session(watcher, path):
    client = _raw_client(watcher)
    try:
        for token in ("", "guess"):
            client.session_token = token
            with pytest.raises(FleetRefused) as refused:
                client.call("POST", "/fleet/v1/" + path, {})
            assert refused.value.status == 401
    finally:
        client.close()


def test_a_session_needs_the_key_of_that_pc_and_a_fresh_challenge(watcher, pc):
    record = Membership.load(pc.root).record
    client = _raw_client(watcher)

    def sign_in(key: NodeKeyPair, challenge: str) -> dict:
        payload = session_payload(control_center_id=record["control_center_id"], node_id=record["node_id"],
                                  boot_id="BOOTID-" + "2" * 32, challenge=challenge,
                                  certificate_sha256=record["certificate_sha256"])
        return client.call("POST", "/fleet/v1/session", {
            "node_id": record["node_id"], "boot_id": "BOOTID-" + "2" * 32, "challenge": challenge,
            "proof_signature": key.sign(canonical_signed_message("node-session", payload))})

    def challenge() -> str:
        return client.call("POST", "/fleet/v1/session/challenge", {"node_id": record["node_id"]})["challenge"]

    try:
        with pytest.raises(FleetRefused, match="prove its identity"):
            sign_in(NodeKeyPair.generate(), challenge())
        used = challenge()
        assert sign_in(Membership.load(pc.root).key(), used)["session_token"]
        with pytest.raises(FleetRefused) as again:
            sign_in(Membership.load(pc.root).key(), used)
        assert again.value.code == "challenge"
    finally:
        client.close()


def test_one_pc_cannot_write_into_the_runs_of_another(watcher, pc, new_pc):
    run_id = pc.run(during=pc.agent.step).ates_run_id
    intruder = new_pc("intruder")
    intruder.join(watcher.code())
    link = _Link(Membership.load(intruder.root), "BOOTID-" + "3" * 32)
    link.open()
    try:
        with pytest.raises(FleetRefused) as refused:
            link.client.call("POST", f"/fleet/v1/runs/{run_id}", {"name": "hijacked", "ended": True})
        assert refused.value.code == "conflict"
    finally:
        link.client.close()


def test_malformed_reports_are_refused_and_the_server_keeps_going(watcher, pc):
    link = _Link(Membership.load(pc.root), "BOOTID-" + "4" * 32)
    link.open()
    try:
        for path, body in (("heartbeat", b"{}"), ("heartbeat", b"[" * 100_000), ("profile", b"\xff\xfe"),
                           ("runs/RUN-1/events", b'{"events": [{"a": NaN}]}'), ("runs/RUN-1/events", b'{"events": [1]}'),
                           ("runs/RUN-1/frame", b"\xff\xd8\xff"), ("runs/..%2f..%2fx", b"{}")):
            with pytest.raises(FleetRefused) as refused:
                link.client.call("POST", "/fleet/v1/" + path, body=body)
            assert 400 <= refused.value.status < 500, path
    finally:
        link.client.close()
    pc.agent.step()
    pc.agent.step()
    assert pc.agent.state == "connected"


def test_only_one_process_listens_for_pcs(watcher):
    assert ControlCenter.is_running(watcher.root)
    with pytest.raises(LeaseHeld):
        ControlCenterServer(ControlCenter(watcher.root), host="127.0.0.1", port=0)


# ------------------------------------------------------------------ upkeep


def test_heartbeat_history_stays_bounded_and_replays_stay_refused(watcher, pc):
    sent = []
    real = pc.agent._call

    def record(path, document):
        if path == "heartbeat":
            sent.append(document)
        return real(path, document)

    pc.agent._call = record
    for _ in range(8):
        pc.agent._next_beat = pc.agent._next_clock = 0.0
        pc.agent.step()
    beats = watcher.center.heartbeats
    beats.prune_history(_node_id(pc), keep=3)

    conn = beats._connect()
    try:
        assert conn.execute("SELECT count(*) FROM fleet_heartbeats").fetchone()[0] == 3
        assert conn.execute("SELECT count(*) FROM fleet_clock_probes").fetchone()[0] == 3
    finally:
        conn.close()
    assert beats.latest_clock_assessment(_node_id(pc)) is not None
    with pytest.raises(FleetRefused):
        real("heartbeat", sent[0])
    with pytest.raises(FleetHeartbeatError):
        beats.prune_history(_node_id(pc), keep=0)


# ---------------------------------------------------------- the whole picture


def _eventually(check, *, seconds: float = 40.0):
    deadline = time.monotonic() + seconds
    while True:
        value = check()
        if value or time.monotonic() > deadline:
            return value
        time.sleep(0.1)


_PC_PROCESS = """
import json, os, sys, time
from pathlib import Path
from argus.fleet.node_agent import Membership, NodeAgent, join
from tests.fleet_lab import PC
class Patch:
    def setenv(self, key, value): os.environ[key] = value
pc = PC(Path(sys.argv[1]), sys.argv[2], Patch())
join(sys.stdin.readline(), name=sys.argv[2], share_details=sys.argv[3] == "details", root=pc.root)
agent = NodeAgent(Membership.load(pc.root)).start()
result = pc.run(passes=sys.argv[4] == "pass", during=lambda: time.sleep(1.5), name="nightly " + sys.argv[2])
print(result.ates_run_id, flush=True)
sys.stdin.readline()
agent.stop()
"""


def test_several_pcs_are_watched_at_once_from_one(tmp_path, monkeypatch):
    """Four separate processes run tests side by side while a fifth, this one, watches."""
    monkeypatch.setenv("PYTHONPATH", os.pathsep.join(filter(None, [str(REPO), os.environ.get("PYTHONPATH")])))
    host = FleetHost(tmp_path / "watcher" / "fleet")
    center = host.watch(host="127.0.0.1", port=0, web_view=False)
    plan = {"alpha": ("details", "pass"), "bravo": ("progress", "fail"),
            "charlie": ("details", "fail"), "delta": ("progress", "pass")}
    children = {}
    try:
        for name, options in plan.items():
            children[name] = subprocess.Popen(
                [sys.executable, "-c", _PC_PROCESS, str(tmp_path), name, *options], cwd=REPO, text=True,
                stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            children[name].stdin.write(center.issue_join_code(addresses=("127.0.0.1",))[0] + "\n")
            children[name].stdin.flush()
        observer = FleetObserver(host._root)

        together = _eventually(lambda: sum(not run["ended"] for run in observer.overview()["runs"]) == len(plan))
        assert together, "the four tests were never seen running at the same time"

        runs = {name: child.stdout.readline().strip() for name, child in children.items()}
        assert _eventually(lambda: sum(run["ended"] for run in observer.overview()["runs"]) == len(plan))
        view = observer.overview()

        assert {item["name"] for item in view["pcs"] if not item["here"]} == set(plan)
        assert len([item for item in view["pcs"] if item["here"]]) == 1
        for name, (sharing, ending) in plan.items():
            run = observer.run(runs[name])
            assert (run["pc_name"], run["name"]) == (name, "nightly " + name)
            assert run["state"] == {"pass": "passed", "fail": "failed"}[ending]
            assert run["details"] == (sharing == "details")
    finally:
        for child in children.values():
            try:
                child.communicate("\n", timeout=20)
            except subprocess.TimeoutExpired:
                child.kill()
                child.communicate()
        host.stop()


def test_the_watching_pc_shows_its_own_tests_too(tmp_path, monkeypatch):
    own = PC(tmp_path, "desk", monkeypatch)
    host = FleetHost(own.root)
    host.watch(host="127.0.0.1", port=0, web_view=False)
    try:
        run_id = own.run().ates_run_id
        observer = FleetObserver(host._root)
        assert _eventually(lambda: any(run["id"] == run_id and run["ended"] for run in observer.overview()["runs"]))
        assert _only(observer.overview()["pcs"])["here"]
    finally:
        host.stop()

    assert not ControlCenter.is_running(own.root)
    again = FleetHost(own.root)
    again.watch(host="127.0.0.1", port=0, web_view=False)
    try:
        assert _eventually(lambda: FleetObserver(again._root).overview()["pcs"][0]["state"] == "online")
        assert len(FleetObserver(again._root).overview()["pcs"]) == 1
    finally:
        again.stop()


def test_the_watching_pc_can_put_itself_back_with_its_own_code(tmp_path, monkeypatch):
    own = PC(tmp_path, "desk", monkeypatch)
    host = FleetHost(own.root)
    center = host.watch(host="127.0.0.1", port=0, web_view=False)
    try:
        center.remove_node(Membership.load(own.root).record["node_id"])
        host.stop_reporting()
        member = join(center.issue_join_code(addresses=("127.0.0.1",))[0], root=own.root)
        assert member.is_self
    finally:
        host.stop()


def test_remembered_roles_come_back_and_forgotten_ones_do_not(tmp_path, monkeypatch):
    own = PC(tmp_path, "desk", monkeypatch)
    first = FleetHost(own.root)
    first.watch(host="127.0.0.1", port=0, web_view=False, remember=True)
    first.stop()

    second = FleetHost(own.root)
    assert second.resume() == [] and second.watching
    second.stop_watching(forget=True)

    third = FleetHost(own.root)
    assert third.resume() == [] and not third.watching
