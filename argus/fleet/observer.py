"""Watching a Fleet without being able to touch it.

:class:`FleetObserver` opens the Control Center's database read-only at the
SQLite level and never constructs the registries that can write. The web view
on top answers GET and nothing else, on this PC's loopback address, behind its
own per-launch token that no other Argus surface accepts.
"""
from __future__ import annotations

import hmac
import json
import re
import secrets
import sqlite3
import time
from http import HTTPStatus
from pathlib import Path
from typing import Optional
from urllib.parse import parse_qs, urlsplit

from argus.ates import RunId, StoredEvent
from argus.ates.store import AtesStoreError, _run_directory_key
from argus.local_state import read_json

from .channel import FleetHTTPServer, JsonHandler
from .control_center import OFFLINE_AFTER_SECONDS, control_center_dir
from .observed_runs import FINAL_STATES

WEB_DIR = Path(__file__).resolve().parent.parent / "gui" / "web"
_CLOCK_WARNING_MS = 5000.0
_RECENT_RUNS = 100
_MAX_EVENTS = 200


class FleetObserver:
    """Everything a watcher may know, as plain JSON-ready values."""

    def __init__(self, root: Optional[Path] = None) -> None:
        self.dir = control_center_dir(root)
        self._membership = self.dir.parent / "node" / "membership.json"

    def _connect(self) -> sqlite3.Connection:
        conn = sqlite3.connect(f"{(self.dir / 'fleet.db').as_uri()}?mode=ro", uri=True, timeout=5.0)
        conn.row_factory = sqlite3.Row
        conn.execute("PRAGMA query_only = ON")
        return conn

    def overview(self, *, now: Optional[float] = None) -> dict:
        """Every joined PC with its state, and the newest runs across all of them."""
        current = time.time() if now is None else now
        name = str((read_json(self.dir / "settings.json") or {}).get("name") or "")
        if not (self.dir / "fleet.db").is_file():
            return {"name": name, "at": current, "pcs": [], "runs": []}
        conn = self._connect()
        try:
            conn.execute("BEGIN")
            pcs = [self._pc(conn, row, current) for row in conn.execute(
                "SELECT n.node_id, n.acknowledged_at, p.profile_json FROM nodes n "
                "JOIN fleet_node_profiles p ON p.node_id=n.node_id WHERE n.state='active' "
                "ORDER BY n.created_at")]
            known = {pc["id"]: pc for pc in pcs}
            runs = [self._summary(row, known, current) for row in conn.execute(
                "SELECT * FROM fleet_observed_runs ORDER BY ended_at IS NOT NULL, first_seen_at DESC LIMIT ?",
                (_RECENT_RUNS,)) if row["node_id"] in known]
        finally:
            conn.close()
        for pc in pcs:
            pc["running"] = [run["id"] for run in runs if run["pc"] == pc["id"] and not run["ended"]]
        return {"name": name, "at": current, "pcs": pcs, "runs": runs}

    def _pc(self, conn: sqlite3.Connection, row: sqlite3.Row, now: float) -> dict:
        profile = json.loads(row["profile_json"])
        beat = conn.execute(
            "SELECT h.received_at, h.payload_json FROM fleet_node_latest_heartbeat l "
            "JOIN fleet_heartbeats h ON h.heartbeat_id=l.heartbeat_id WHERE l.node_id=?",
            (row["node_id"],)).fetchone()
        clock = conn.execute(
            "SELECT a.node_minus_control_offset_ms AS offset_ms, a.uncertainty_ms, a.measured_at "
            "FROM fleet_node_latest_clock l JOIN fleet_clock_assessments a ON a.probe_id=l.probe_id "
            "WHERE l.node_id=?", (row["node_id"],)).fetchone()
        payload = json.loads(beat["payload_json"]) if beat else {}
        conditions = list(payload.get("degraded_conditions") or [])
        if clock and abs(clock["offset_ms"]) - clock["uncertainty_ms"] > _CLOCK_WARNING_MS:
            conditions.append(f"its clock is {abs(clock['offset_ms']) / 1000:.0f} s "
                              f"{'ahead' if clock['offset_ms'] > 0 else 'behind'}")
        seen = beat["received_at"] if beat else None
        online = seen is not None and now - seen <= OFFLINE_AFTER_SECONDS
        return {
            "id": row["node_id"], "name": profile["name"], "os": profile["os"],
            "here": (read_json(self._membership) or {}).get("node_id") == row["node_id"],
            "argus_version": profile["argus_version"], "shares_details": profile["shares_details"],
            "state": ("attention" if conditions else "online") if online else "offline",
            "conditions": conditions if online else [], "last_seen": seen, "joined_at": row["acknowledged_at"],
            "capacity": payload.get("capacity"), "running": [],
            "clock": {"offset_ms": clock["offset_ms"], "uncertainty_ms": clock["uncertainty_ms"],
                      "measured_at": clock["measured_at"]} if clock else None,
        }

    @staticmethod
    def _summary(row: sqlite3.Row, pcs: dict, now: float) -> dict:
        view, pc = json.loads(row["projection_json"]), pcs[row["node_id"]]
        steps, ended = view["steps"], row["state"] in FINAL_STATES
        done = sum(1 for step in steps if step["state"] not in ("pending", "running"))
        # Both ends of a duration come from the same clock, or the PC's measured
        # offset bridges the two; receipt times alone would include the delay.
        started = view["started_at"]
        if started is None:
            elapsed = max(0.0, (row["ended_at"] or now) - row["first_seen_at"])
        elif ended:
            elapsed = max(0.0, (view["last_occurred_at"] or started) - started)
        elif pc["clock"]:
            elapsed = max(0.0, now + pc["clock"]["offset_ms"] / 1000 - started)
        else:
            elapsed = max(0.0, now - row["first_seen_at"])
        return {
            "id": row["run_id"], "pc": row["node_id"], "pc_name": pc["name"], "name": row["name"],
            "kind": view["kind"], "adapter": view["adapter"], "environment": view["environment"],
            # A run on a PC that stopped answering may still be going, or not.
            "state": row["state"] if ended or pc["state"] != "offline" else "unknown", "ended": ended,
            "steps_total": len(steps), "steps_done": done,
            "steps_failed": sum(1 for step in steps if step["state"] in ("failed", "error")),
            "findings": view["finding_count"], "actions": view["actions"],
            "first_seen": row["first_seen_at"], "last_report": row["last_event_at"],
            "elapsed": elapsed, "has_picture": row["frame_json"] is not None,
        }

    def run(self, run_id: str, *, now: Optional[float] = None) -> Optional[dict]:
        """One run in full, or None when it isn't known (any more)."""
        current = time.time() if now is None else now
        row, pcs = self._find(run_id, current)
        if row is None:
            return None
        view = json.loads(row["projection_json"])
        details = json.loads(row["details_json"]) if row["details_json"] else None
        ended = row["state"] in FINAL_STATES
        texts, notes = (details["steps"], details["notes"]) if details else ([], {})
        steps = []
        for index, step in enumerate(view["steps"]):
            state = "skipped" if ended and step["state"] == "pending" else step["state"]
            begun, finished = step.get("started_at"), step.get("ended_at")
            steps.append({
                "kind": step["kind"], "state": state, "attempt": step["attempt"],
                "seconds": max(0.0, finished - begun) if begun and finished else None,
                "text": texts[index] if index < len(texts) else "",
                "note": notes.get(str(index)) or None})
        named = details["findings"] if details else {}
        frame = json.loads(row["frame_json"]) if row["frame_json"] else None
        return {
            **self._summary(row, pcs, current), "steps": steps, "last_action": view["last_action"],
            "isolated": view["isolated"], "argus_version": view["argus_version"],
            "findings_list": [{"severity": item["severity"], **named.get(item["id"], {})}
                              for item in view["findings"]],
            "details": details is not None, "target": details["target"] if details else "",
            "error": details["error"] if details else "",
            "picture": self._picture_note(view, pcs[row["node_id"]], frame, ended),
        }

    def _find(self, run_id: str, now: float) -> tuple[Optional[sqlite3.Row], dict]:
        if not (self.dir / "fleet.db").is_file():
            return None, {}
        conn = self._connect()
        try:
            conn.execute("BEGIN")
            row = conn.execute("SELECT * FROM fleet_observed_runs WHERE run_id=?", (run_id,)).fetchone()
            node = row and conn.execute(
                "SELECT n.node_id, n.acknowledged_at, p.profile_json FROM nodes n JOIN fleet_node_profiles p "
                "ON p.node_id=n.node_id WHERE n.node_id=? AND n.state='active'", (row["node_id"],)).fetchone()
            if not node:
                return None, {}
            pc = self._pc(conn, node, now)
            return row, {pc["id"]: pc}
        finally:
            conn.close()

    @staticmethod
    def _picture_note(view: dict, pc: dict, frame: Optional[dict], ended: bool) -> dict:
        """The newest picture's stamp, or why there is none."""
        if frame is not None:
            return {"available": True, "stamp": frame["sha256"][:16], "captured_at": frame["captured_at"],
                    "observation_id": frame["observation_id"], "reason": ""}
        if view["adapter"] == "cli" and view["environment"] != "capsule":
            reason = "This test runs commands, so there is no screen to show."
        elif view["environment"] != "capsule" and view["adapter"] != "browser":
            reason = ("This test uses that PC's own desktop, which Argus never shows. "
                      "Run it in a Capsule to watch its screen.")
        elif ended:
            reason = "Live pictures are removed when a test ends."
        elif not pc["shares_details"]:
            reason = "That PC shares progress only."
        else:
            reason = "Waiting for the first picture."
        return {"available": False, "stamp": "", "captured_at": None, "observation_id": "", "reason": reason}

    def picture(self, run_id: str) -> Optional[bytes]:
        row, _ = self._find(run_id, time.time())
        if row is None or row["frame_json"] is None:
            return None
        try:
            return (self.dir / "frames" / f"{row['run_id']}.jpg").read_bytes()
        except OSError:
            return None

    def events(self, run_id: str, *, after: int = 0, limit: int = _MAX_EVENTS) -> Optional[list]:
        """Canonical events in their exact order, each with when it arrived here."""
        row, _ = self._find(run_id, time.time())
        if row is None:
            return None
        path = (self.dir / "observed" / row["node_id"] / ".argus" / "runs"
                / _run_directory_key(RunId(row["run_id"])) / "evidence.jsonl")
        conn = self._connect()
        try:
            received = dict(conn.execute(
                "SELECT sequence, received_at FROM fleet_observed_receipts WHERE run_id=? AND sequence>? "
                "ORDER BY sequence LIMIT ?", (run_id, after, limit)).fetchall())
        finally:
            conn.close()
        found = []
        try:
            with open(path, "rb") as handle:
                for number, line in enumerate(handle, start=1):
                    if number <= after:
                        continue
                    if len(found) >= limit or not line.endswith(b"\n"):
                        break
                    event = StoredEvent.from_document(json.loads(line))
                    found.append({"sequence": event.sequence, "type": event.envelope.event_type.value,
                                  "occurred_at": event.envelope.occurred_at.isoformat(),
                                  "received_at": received.get(event.sequence)})
        except FileNotFoundError:
            pass
        except (OSError, ValueError, AtesStoreError):
            return found
        return found


# ------------------------------------------------------------------ web view

_FILES = {"/": ("fleet-observer.html", "text/html; charset=utf-8"),
          "/fleet-view.js": ("fleet-view.js", "text/javascript; charset=utf-8"),
          "/fleet-observer.js": ("fleet-observer.js", "text/javascript; charset=utf-8"),
          "/fleet.css": ("fleet.css", "text/css; charset=utf-8"),
          "/styles.css": ("styles.css", "text/css; charset=utf-8")}
_FONT_RE = re.compile(r"^/fonts/([a-z0-9-]+\.woff2)$")
_RUN_RE = re.compile(r"^/api/runs/(RUN-[A-Za-z0-9][A-Za-z0-9_-]{0,95})(/events|/picture)?$")
_CSP = ("default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; "
        "font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")


class _ObserverHandler(JsonHandler):
    observer: FleetObserver
    token: str

    def do_GET(self) -> None:
        address = urlsplit(self.path)
        query = parse_qs(address.query)
        cookie_name = f"argus_fleet_view_{self.server.server_address[1]}"
        # A page on another site can point a name of its own at 127.0.0.1; only
        # requests that asked for this address by number or as localhost count.
        host = self.headers.get("Host", "").rsplit(":", 1)[0]
        if host not in ("127.0.0.1", "localhost"):
            return self._refuse(HTTPStatus.FORBIDDEN)
        if "token" in query:
            if not self._matches(query["token"][0]):
                return self._refuse(HTTPStatus.FORBIDDEN)
            return self.send_body(HTTPStatus.SEE_OTHER, b"", "text/plain", {
                "Location": "/", "Referrer-Policy": "no-referrer",
                "Set-Cookie": f"{cookie_name}={self.token}; HttpOnly; SameSite=Strict; Path=/"})
        cookies = dict(part.strip().partition("=")[::2] for part in self.headers.get("Cookie", "").split(";"))
        if not self._matches(cookies.get(cookie_name, "")):
            return self._refuse(HTTPStatus.UNAUTHORIZED)
        self._serve(address.path, query)

    do_HEAD = do_GET

    def _serve(self, path: str, query: dict) -> None:
        found = _RUN_RE.fullmatch(path)
        font = _FONT_RE.fullmatch(path)
        if path == "/favicon.ico":
            return self.send_body(HTTPStatus.OK, b"", "image/x-icon")
        if path == "/api/fleet":
            return self.send_json(200, self.observer.overview())
        if found and found[2] == "/picture":
            jpeg = self.observer.picture(found[1])
            return self.send_body(200, jpeg, "image/jpeg") if jpeg else self._missing()
        if found:
            after = query.get("after", ["0"])[0]
            answer = (self.observer.events(found[1], after=int(after) if after.isdecimal() else 0)
                      if found[2] else self.observer.run(found[1]))
            return self._missing() if answer is None else self.send_json(200, answer)
        if path in _FILES or font:
            name, kind = _FILES[path] if path in _FILES else (f"fonts/{font[1]}", "font/woff2")
            try:
                return self.send_body(200, (WEB_DIR / name).read_bytes(), kind, {
                    "Content-Security-Policy": _CSP, "Referrer-Policy": "no-referrer"})
            except OSError:
                pass
        self._missing()

    def _matches(self, candidate: str) -> bool:
        return hmac.compare_digest(candidate.encode("utf-8", "replace"), self.token.encode())

    def _refuse(self, status: HTTPStatus) -> None:
        self.send_body(status, b"Open the link that Argus printed or opened when watching started.",
                       "text/plain; charset=utf-8")

    def _missing(self) -> None:
        self.send_json(HTTPStatus.NOT_FOUND, {"error": "Not found."})

    def _read_only(self) -> None:
        self.close_connection = True
        self.send_body(HTTPStatus.METHOD_NOT_ALLOWED, b"This view can only be read.",
                       "text/plain; charset=utf-8", {"Allow": "GET, HEAD"})

    do_POST = do_PUT = do_PATCH = do_DELETE = do_OPTIONS = _read_only


class ObserverServer:
    """The read-only web view, reachable from this PC only."""

    def __init__(self, observer: FleetObserver, *, port: int = 0) -> None:
        token = secrets.token_urlsafe(32)
        handler = type("ObserverHandler", (_ObserverHandler,), {"observer": observer, "token": token})
        self._http = FleetHTTPServer(("127.0.0.1", port), handler)
        self.url = f"http://127.0.0.1:{self._http.server_address[1]}/?token={token}"
        self._http.start("argus-fleet-observer")

    def stop(self) -> None:
        self._http.stop()
