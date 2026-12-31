"""The PCs screen's methods in the desktop app."""
from __future__ import annotations

import base64
import re
from pathlib import Path

import pytest

from argus.fleet.control_center import ControlCenter
from argus.fleet.host import FleetHost
from argus.fleet.node_agent import Membership
from argus.gui import fleet_api
from argus.gui.fleet_api import FleetAPI
from tests.fleet_lab import PC, Watcher


@pytest.fixture
def app(tmp_path, monkeypatch):
    """The desktop app of one PC, listening on a free loopback port."""
    pc = PC(tmp_path, "desk", monkeypatch).use()
    host = FleetHost()
    real = host.watch
    monkeypatch.setattr(host, "watch", lambda **options: real(host="127.0.0.1", port=0, **options))
    monkeypatch.setattr(fleet_api, "_host", host)
    yield FleetAPI(), pc
    pc.use()
    host.stop()


@pytest.fixture
def other(tmp_path, monkeypatch):
    watcher = Watcher(tmp_path, monkeypatch, "other").start()
    yield watcher
    watcher.stop()


def test_a_pc_starts_with_no_role(app):
    api, pc = app
    assert api.fleet_status() == {"ok": True, "watching": "off", "reporting": None}
    assert api.fleet_join_code() == {"ok": False, "error": "Start watching first."}
    assert not pc.root.exists()


def test_watching_can_be_started_and_stopped(app):
    api, pc = app
    assert api.fleet_watch()["watching"] == "here"
    code = api.fleet_join_code()
    assert code["ok"] and code["code"].startswith("argus-")

    assert api.fleet_stop_watching()["watching"] == "off"
    assert not ControlCenter.is_running(pc.root)


def test_joining_sharing_and_leaving(app, other):
    api, pc = app
    assert api.fleet_join("nonsense")["ok"] is False

    status = api.fleet_join(other.code(), True)
    assert status["ok"] and status["reporting"]["shares_details"]
    assert api.fleet_share(False)["reporting"]["shares_details"] is False
    left = api.fleet_leave()
    assert left["told"] and left["reporting"] is None
    assert Membership.load(pc.root) is None


def test_a_running_test_is_readable_through_the_bridge(app, other, tmp_path, monkeypatch):
    api, _ = app
    lab = PC(tmp_path, "lab-1", monkeypatch)
    lab.join(other.code(), details=True)
    lab.connect()
    seen = {}

    def look():
        lab.agent.step()
        other.use()
        run = api.fleet_overview()["view"]["runs"][0]
        seen.update(run=api.fleet_run(run["id"])["run"], picture=api.fleet_picture(run["id"])["url"],
                    events=api.fleet_events(run["id"], 1)["events"])
        lab.use()

    lab.run(during=look)
    lab.disconnect()

    assert seen["run"]["state"] == "running" and seen["events"][0]["sequence"] == 2
    head, data = seen["picture"].split(",")
    assert head == "data:image/jpeg;base64" and base64.b64decode(data).startswith(b"\xff\xd8\xff")


def test_a_pc_can_be_removed_from_the_screen(app, other, tmp_path, monkeypatch):
    api, _ = app
    lab = PC(tmp_path, "lab-1", monkeypatch)
    lab.join(other.code())
    lab.connect().step()
    lab.disconnect()
    other.use()

    pc_id = api.fleet_overview()["view"]["pcs"][0]["id"]
    assert api.fleet_remove(pc_id) == {"ok": True}
    assert api.fleet_overview()["view"]["pcs"] == []
    assert api.fleet_remove("NODE-unknown")["ok"] is False


def test_every_bridge_method_is_offered_by_the_app():
    from argus.gui.app import ArgusAPI

    script = (Path(fleet_api.__file__).parent / "web" / "fleet-panel.js").read_text(encoding="utf-8")
    asked = set(re.findall(r'ask\("(fleet_\w+)"', script))
    assert asked and all(callable(getattr(ArgusAPI, name, None)) for name in asked)
