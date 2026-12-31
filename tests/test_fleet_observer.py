"""The read-only side: what a watcher sees, and that it can never do more than look."""
from __future__ import annotations

import http.client
import json
import sqlite3
from urllib.parse import urlsplit

import pytest

from argus.fleet import node_agent
from argus.fleet.observer import WEB_DIR, FleetObserver, ObserverServer
from tests.fleet_lab import PC, STEP_TEXT, Watcher


@pytest.fixture
def scene(tmp_path, monkeypatch):
    """A watching PC with one joined PC; yields (watcher, pc)."""
    watcher = Watcher(tmp_path, monkeypatch).start()
    pc = PC(tmp_path, "lab-1", monkeypatch)
    pc.join(watcher.code(), details=True)
    pc.connect()
    yield watcher, pc
    pc.disconnect()
    watcher.stop()


class Browser:
    """A bare HTTP client that keeps the one cookie the page sets."""

    def __init__(self, url: str) -> None:
        parts = urlsplit(url)
        self.port, self.link, self.cookie = parts.port, f"/?{parts.query}", ""

    def ask(self, path: str, method: str = "GET", **headers):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            if self.cookie:
                headers.setdefault("Cookie", self.cookie)
            connection.request(method, path, headers=headers)
            answer = connection.getresponse()
            return answer.status, answer.read(), answer.headers
        finally:
            connection.close()

    def sign_in(self) -> "Browser":
        status, _, headers = self.ask(self.link)
        assert status == 303
        self.cookie = headers["Set-Cookie"].split(";")[0]
        return self


@pytest.fixture
def page(scene):
    watcher, _ = scene
    server = ObserverServer(watcher.observer)
    yield Browser(server.url)
    server.stop()


def test_a_pc_that_never_watched_shows_an_empty_fleet_and_creates_nothing(tmp_path):
    observer = FleetObserver(tmp_path / "fleet")

    assert observer.overview()["pcs"] == [] and observer.run("RUN-x") is None
    assert observer.events("RUN-x") is None and observer.picture("RUN-x") is None
    assert not (tmp_path / "fleet").exists()


def test_the_observer_cannot_write_to_the_fleet_database(scene):
    watcher, _ = scene
    conn = watcher.observer._connect()
    try:
        for statement in ("DELETE FROM nodes", "CREATE TABLE x(y)", "UPDATE nodes SET state='active'"):
            with pytest.raises(sqlite3.OperationalError):
                conn.execute(statement)
    finally:
        conn.close()


def test_results_stay_readable_while_watching_is_off(scene):
    watcher, pc = scene
    run_id = pc.run().ates_run_id
    pc.agent.step()
    watcher.stop()

    assert watcher.observer.run(run_id)["state"] == "passed"


def test_events_come_in_recorded_order_and_in_pages(scene):
    watcher, pc = scene
    run_id = pc.run().ates_run_id
    pc.agent.step()
    recorded = [event.envelope.event_type.value for event in pc.events(run_id)]

    first = watcher.observer.events(run_id, limit=5)
    rest = watcher.observer.events(run_id, after=5)

    assert [event["type"] for event in first + rest] == recorded
    assert [event["sequence"] for event in first + rest] == list(range(1, len(recorded) + 1))
    assert all(event["received_at"] for event in first + rest)


def test_a_wrong_clock_is_pointed_out_and_does_not_bend_durations(scene, monkeypatch):
    watcher, pc = scene
    real = node_agent.time.time
    ahead = type("Clock", (), {"time": staticmethod(lambda: real() + 3600.0), "monotonic": node_agent.time.monotonic})
    monkeypatch.setattr(node_agent, "time", ahead)
    pc.run(during=pc.agent.step)
    pc.agent.step()

    view = watcher.observer.overview()
    assert view["pcs"][0]["state"] == "attention"
    assert view["pcs"][0]["conditions"] == ["its clock is 3600 s ahead"]
    assert view["runs"][0]["elapsed"] < 60


def test_no_picture_comes_with_the_reason(scene):
    watcher, pc = scene
    reasons = {}
    for adapter in ("browser", "desktop-gui", "cli"):
        run_id = pc.run(adapter=adapter, during=pc.agent.step).ates_run_id
        pc.agent.step()
        reasons[adapter] = watcher.observer.run(run_id)["picture"]["reason"]

    assert reasons == {
        "browser": "Live pictures are removed when a test ends.",
        "desktop-gui": "This test uses that PC's own desktop, which Argus never shows. "
                       "Run it in a Capsule to watch its screen.",
        "cli": "This test runs commands, so there is no screen to show."}


# ------------------------------------------------------------------ web view


def test_the_page_opens_only_through_its_own_link(page):
    for path in ("/", "/api/fleet", "/fleet-view.js"):
        assert page.ask(path)[0] == 401
    assert page.ask("/?token=guess")[0] == 403

    status, body, headers = page.sign_in().ask("/")
    assert status == 200 and b"fleet-observer.js" in body
    assert "script-src 'self'" in headers["Content-Security-Policy"]
    assert page.ask("/api/fleet")[0] == 200


def test_the_sign_in_cookie_is_out_of_reach_for_pages(page):
    _, _, headers = page.ask(page.link)
    assert headers["Location"] == "/"
    assert "HttpOnly" in headers["Set-Cookie"] and "SameSite=Strict" in headers["Set-Cookie"]


@pytest.mark.parametrize("method", ["POST", "PUT", "PATCH", "DELETE", "OPTIONS"])
def test_the_page_accepts_no_changes(page, method):
    page.sign_in()
    for path in ("/", "/api/fleet", "/api/runs/RUN-x"):
        assert page.ask(path, method)[0] == 405


def test_another_site_name_for_this_address_is_refused(page):
    page.sign_in()
    assert page.ask("/api/fleet", Host="evil.example:80")[0] == 403
    assert page.ask("/api/fleet", Host=f"localhost:{page.port}")[0] == 200


def test_only_the_view_itself_is_served(page):
    page.sign_in()
    for path in ("/app.js", "/index.html", "/../app.py", "/fonts/../app.js", "/fonts/none.woff2",
                 "/api/runs/..%2f..", "/api/runs/RUN-unknown", "/api/runs/RUN-unknown/picture"):
        assert page.ask(path)[0] == 404, path
    fonts = [f"/fonts/{font.name}" for font in (WEB_DIR / "fonts").glob("*.woff2")]
    assert fonts
    for path in ("/fleet-view.js", "/fleet-observer.js", "/fleet.css", "/styles.css", *fonts):
        assert page.ask(path)[0] == 200, path


def test_the_page_shows_a_running_test_with_its_picture(scene, page):
    watcher, pc = scene
    page.sign_in()
    seen = {}

    def look():
        pc.agent.step()
        view = json.loads(page.ask("/api/fleet")[1])
        run = json.loads(page.ask("/api/runs/" + view["runs"][0]["id"])[1])
        seen.update(run=run, picture=page.ask(f"/api/runs/{run['id']}/picture"),
                    events=json.loads(page.ask(f"/api/runs/{run['id']}/events?after=1")[1]))

    pc.run(during=look)

    assert seen["run"]["steps"][0]["text"] == STEP_TEXT and seen["run"]["pc_name"] == "lab-1"
    status, body, headers = seen["picture"]
    assert status == 200 and body.startswith(b"\xff\xd8\xff") and headers["Content-Type"] == "image/jpeg"
    assert seen["events"][0]["sequence"] == 2


def test_text_from_other_pcs_is_never_inserted_as_markup():
    for name in ("fleet-view.js", "fleet-panel.js", "fleet-observer.js"):
        source = (WEB_DIR / name).read_text(encoding="utf-8")
        for sink in ("innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval("):
            assert sink not in source, (name, sink)
