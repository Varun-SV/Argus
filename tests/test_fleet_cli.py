"""``argus fleet`` as somebody at a terminal uses it."""
from __future__ import annotations

import re

import pytest
from click.testing import CliRunner

from argus.cli import main
from argus.fleet.node_agent import Membership
from tests.fleet_lab import PC, Watcher


@pytest.fixture
def scene(tmp_path, monkeypatch):
    monkeypatch.setenv("COLUMNS", "200")
    watcher = Watcher(tmp_path, monkeypatch).start()
    yield watcher, PC(tmp_path, "lab-1", monkeypatch)
    watcher.stop()


def fleet(*args: str, stdin: str = ""):
    result = CliRunner().invoke(main, ["fleet", *args], input=stdin)
    return result.exit_code, " ".join(re.sub(r"[│┃─━┏┓┗┛└┘├┤┬┴┼╇╈┡┩╷╵]", " ", result.output).split())


def _code(watcher: Watcher) -> str:
    watcher.use()
    status, text = fleet("add", "--address", "127.0.0.1")
    assert status == 0
    return re.search(r"argus-[\w-]{60,}", text)[0]


def test_a_pc_joins_with_the_printed_code_and_shows_up_with_its_results(scene):
    watcher, pc = scene
    code = _code(watcher)

    pc.use()
    status, text = fleet("join", "--stdin", "--name", "lab-1", "--no-connect", stdin=code + "\n")
    assert status == 0 and "lab-1 now reports to" in text and "progress only" in text
    pc.connect().step()
    pc.run(passes=False, during=pc.agent.step)
    pc.agent.step()
    status, text = fleet("status")
    assert status == 0 and "This PC reports to" in text and "connected" in text

    watcher.use()
    status, text = fleet("status")
    assert status == 0
    assert re.search(r"lab-1 online .* 0 just now", text)
    assert re.search(r"payroll lab-1 failed 2/2", text)
    pc.disconnect()


def test_the_code_is_never_taken_from_the_command_line(scene):
    watcher, pc = scene
    code = _code(watcher)
    pc.use()

    status, text = fleet("join", code)

    assert status == 2 and "unexpected extra argument" in text
    assert Membership.load(pc.root) is None


def test_a_wrong_code_is_explained_without_a_traceback(scene):
    _, pc = scene
    pc.use()
    status, text = fleet("join", "--stdin", stdin="argus-nope")
    assert status == 2 and "isn't a complete Argus join code" in text


def test_adding_needs_a_running_watcher(tmp_path, monkeypatch):
    PC(tmp_path, "fresh", monkeypatch).use()
    status, text = fleet("add")
    assert status == 2 and "argus fleet start" in text


def test_a_pc_with_no_fleet_is_told_where_to_begin(tmp_path, monkeypatch):
    pc = PC(tmp_path, "fresh", monkeypatch).use()
    for command, hint in (("status", "argus fleet --help"), ("connect", "argus fleet join"),
                          ("leave", "hasn't joined"), ("remove", "")):
        _, text = fleet(command, *(["x"] if command == "remove" else []))
        assert hint in text
    assert not (pc.root / "control-center").exists()


def test_sharing_can_be_changed_and_left_from_the_pc_itself(scene):
    watcher, pc = scene
    pc.join(_code(watcher))
    pc.use()

    assert fleet("share", "details")[0] == 0 and Membership.load(pc.root).shares_details
    assert fleet("share", "progress")[0] == 0 and not Membership.load(pc.root).shares_details
    status, text = fleet("leave", "--yes")
    assert status == 0 and "deleted its copies" in text
    assert Membership.load(pc.root) is None


def test_removing_a_pc_asks_first(scene):
    watcher, pc = scene
    pc.join(_code(watcher))
    pc.connect().step()
    pc.disconnect()
    watcher.use()

    assert fleet("remove", "lab-1", stdin="n\n")[0] == 1
    assert len(watcher.observer.overview()["pcs"]) == 1
    assert fleet("remove", "nobody", "--yes")[0] == 2
    assert fleet("remove", "LAB-1", "--yes")[0] == 0
    assert watcher.observer.overview()["pcs"] == []


def test_names_from_other_pcs_cannot_restyle_the_terminal(scene):
    watcher, pc = scene
    pc.name = "[red]boo[/red]\x1b[2J"
    pc.join(_code(watcher))
    pc.connect().step()
    pc.disconnect()
    watcher.use()

    _, text = fleet("status")
    assert "[red]boo[/red]" in text and "\x1b" not in text
