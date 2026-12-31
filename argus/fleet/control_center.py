"""The Control Center: the PC that watches the others.

It accepts exactly three kinds of traffic from the network: a new PC joining
with a single-use code, an enrolled PC opening a session with its key, and that
session's own reports. Nothing in this protocol lets the Control Center start,
stop or change anything on another PC, and nothing a Node sends can reach
another Node's runs.
"""
from __future__ import annotations

import hashlib
import platform
import secrets
import sqlite3
import threading
import time
import uuid
from dataclasses import dataclass
from http import HTTPStatus
from pathlib import Path
from typing import Mapping, Optional

from argus import __version__
from argus.ates import StoredEvent
from argus.ates.store import AtesStoreError
from argus.engine.run_feed import FRAME_MAX_BYTES
from argus.local_state import FileLease, clean_text, fleet_root, private_dir, read_json, write_json

from .channel import (
    DEFAULT_PORT,
    FLEET_MONITOR_VERSION,
    MAX_JSON_BYTES,
    ControlCenterCertificate,
    FleetChannelError,
    FleetHTTPServer,
    FleetRefused,
    JoinCode,
    JsonHandler,
    local_addresses,
    session_payload,
)
from .enrollment import (
    EnrollmentAcknowledgement,
    EnrollmentRequest,
    FleetEnrollmentError,
    FleetEnrollmentRegistry,
)
from .heartbeat import (
    FLEET_HEARTBEAT_VERSION,
    CapacityAdvertisement,
    ClockProbeResponse,
    FleetHeartbeatError,
    FleetHeartbeatRegistry,
    ImageAdvertisement,
    NodeHeartbeat,
)
from .identity import FleetIdentityError, canonical_signed_message, verify_signature
from .observed_runs import (
    MAX_BATCH,
    ObservedRunConflict,
    ObservedRunError,
    ObservedRunGap,
    ObservedRunStore,
)

JOIN_CODE_SECONDS = 600.0
HEARTBEAT_SECONDS = 10.0
OFFLINE_AFTER_SECONDS = 35.0
_CHALLENGE_SECONDS = 60.0
_SESSION_SECONDS = 12 * 3600.0
_MAX_CHALLENGES = 1024
_PRUNE_EVERY = 200


@dataclass(frozen=True)
class NodeSession:
    node_id: str
    boot_id: str
    expires_at: float


def control_center_dir(root: Optional[Path] = None) -> Path:
    return (Path(root) if root is not None else fleet_root()) / "control-center"


class ControlCenter:
    """Durable Control Center state plus the operations its owner may perform.

    Several processes may open the same state (``argus fleet add`` next to a
    running ``argus fleet start``); only :class:`ControlCenterServer` is
    exclusive.
    """

    def __init__(self, root: Optional[Path] = None) -> None:
        self.dir = private_dir(control_center_dir(root))
        self.settings = read_json(self.dir / "settings.json") or {}
        if not str(self.settings.get("control_center_id") or "").startswith("CC-"):
            self.settings = {"control_center_id": "CC-" + uuid.uuid4().hex,
                             "name": clean_text(platform.node(), 64) or "Argus", "port": DEFAULT_PORT}
            write_json(self.dir / "settings.json", self.settings)
        self.control_center_id: str = self.settings["control_center_id"]
        self.name = clean_text(self.settings.get("name"), 64)
        self.certificate = ControlCenterCertificate.load_or_create(self.dir)
        self.database = self.dir / "fleet.db"
        try:
            self.registry = FleetEnrollmentRegistry(self.database, control_center_id=self.control_center_id)
            self.heartbeats = FleetHeartbeatRegistry(self.database, control_center_id=self.control_center_id)
            self.runs = ObservedRunStore(self.database, mirror_dir=self.dir / "observed",
                                         frame_dir=self.dir / "frames")
        except (FleetEnrollmentError, FleetHeartbeatError, sqlite3.Error) as exc:
            raise FleetChannelError(f"The list of PCs can't be opened: {exc} ({self.database})") from exc

    @staticmethod
    def exists(root: Optional[Path] = None) -> bool:
        return (control_center_dir(root) / "settings.json").is_file()

    @staticmethod
    def is_running(root: Optional[Path] = None) -> bool:
        return FileLease.held(control_center_dir(root) / "running.lock")

    @property
    def port(self) -> int:
        return int(self.settings.get("port") or DEFAULT_PORT)

    def update_settings(self, **changes: object) -> None:
        self.settings = {**self.settings, **changes}
        write_json(self.dir / "settings.json", self.settings)

    def issue_join_code(self, *, addresses: Optional[tuple[str, ...]] = None,
                        ttl_seconds: float = JOIN_CODE_SECONDS) -> tuple[str, float]:
        """A single-use code for one more PC, and when it stops working."""
        credential = self.registry.issue_bootstrap_credential(ttl_seconds=ttl_seconds)
        reach = addresses if addresses is not None else (*local_addresses(), platform.node())
        code = JoinCode(addresses=tuple(item for item in reach if item), port=self.port,
                        certificate_sha256=self.certificate.sha256,
                        credential_id=credential.credential_id, secret=credential.secret)
        return code.encode(), credential.expires_at

    def remove_node(self, node_id: str, *, reason: str = "removed by the Control Center owner") -> None:
        """Revoke a PC's identity and drop the copies of its runs kept here."""
        self.registry.revoke_node(node_id, reason=reason)
        self.runs.forget_node(node_id)

    def close(self) -> None:
        self.runs.close()


class NodeGateway:
    """What an authenticated Node may say. One instance per running server."""

    def __init__(self, center: ControlCenter) -> None:
        self.center = center
        self._lock = threading.Lock()
        self._challenges: dict[str, tuple[str, float]] = {}
        self._sessions: dict[str, NodeSession] = {}
        self._beats: dict[str, int] = {}

    def hello(self) -> dict:
        return {"monitor_version": FLEET_MONITOR_VERSION, "control_center_id": self.center.control_center_id,
                "name": self.center.name, "argus_version": __version__}

    def enroll(self, document: Mapping) -> dict:
        request = EnrollmentRequest(**_exact(_mapping(document, "request"), {
            "enrollment_request_id", "control_center_id", "public_key_b64",
            "public_key_fingerprint", "proof_signature"}))
        bootstrap = _exact(_mapping(document, "bootstrap"), {"credential_id", "secret"})
        result = self.center.registry.enroll(
            request, bootstrap_credential_id=bootstrap["credential_id"], bootstrap_secret=bootstrap["secret"])
        return {"node_id": result.node_id, "enrollment_request_id": result.enrollment_request_id,
                "control_center_id": result.control_center_id, "state": result.state,
                "public_key_fingerprint": result.public_key_fingerprint, "created_at": result.created_at}

    def acknowledge(self, document: Mapping) -> dict:
        result = self.center.registry.acknowledge(EnrollmentAcknowledgement(**_exact(document, {
            "enrollment_request_id", "node_id", "control_center_id", "public_key_b64", "proof_signature"})))
        return {"node_id": result.node_id, "state": result.state}

    # -- sessions ---------------------------------------------------------------

    def challenge(self, document: Mapping) -> dict:
        node_id = _exact(document, {"node_id"})["node_id"]
        now = time.monotonic()
        with self._lock:
            self._challenges = {key: item for key, item in self._challenges.items() if item[1] > now}
            if len(self._challenges) >= _MAX_CHALLENGES:
                raise FleetRefused(503, "busy", "Too many PCs are connecting at once. Try again shortly.")
            challenge = secrets.token_urlsafe(32)
            self._challenges[challenge] = (node_id, now + _CHALLENGE_SECONDS)
        return {"challenge": challenge}

    def open_session(self, document: Mapping) -> dict:
        fields = _exact(document, {"node_id", "boot_id", "challenge", "proof_signature"})
        node_id = fields["node_id"]
        with self._lock:
            expected = self._challenges.pop(fields["challenge"], None)
        if expected is None or expected[0] != node_id or expected[1] < time.monotonic():
            raise FleetRefused(401, "challenge", "That sign-in took too long. Connect again.")
        public_key, current_boot = self._active_node(node_id)
        try:
            verify_signature(public_key, canonical_signed_message("node-session", session_payload(
                control_center_id=self.center.control_center_id, node_id=node_id,
                boot_id=fields["boot_id"], challenge=fields["challenge"],
                certificate_sha256=self.center.certificate.sha256)), fields["proof_signature"])
        except FleetIdentityError as exc:
            raise FleetRefused(403, "identity", "This PC could not prove its identity.") from exc
        token = secrets.token_urlsafe(32)
        with self._lock:
            now = time.monotonic()
            # One session per PC: a newer one replaces whatever came before it.
            self._sessions = {key: item for key, item in self._sessions.items()
                              if item.node_id != node_id and item.expires_at > now}
            self._sessions[_token_key(token)] = NodeSession(node_id, fields["boot_id"], now + _SESSION_SECONDS)
        return {"session_token": token, "current_boot_id": current_boot}

    def authenticate(self, authorization: str) -> NodeSession:
        scheme, _, token = authorization.partition(" ")
        with self._lock:
            session = self._sessions.get(_token_key(token)) if scheme == "Bearer" and token else None
        if session is None or session.expires_at < time.monotonic():
            raise FleetRefused(401, "session", "Connect again.")
        self._active_node(session.node_id)
        return session

    def _active_node(self, node_id: str) -> tuple[str, Optional[str]]:
        conn = self.center.heartbeats._connect()
        try:
            row = conn.execute("SELECT state, public_key_b64 FROM nodes WHERE node_id=?", (node_id,)).fetchone()
            boot = conn.execute("SELECT boot_id FROM fleet_node_current_boot WHERE node_id=?",
                                (node_id,)).fetchone()
        finally:
            conn.close()
        if row is not None and row["state"] == "revoked":
            # Removal may have happened in another process while this one still
            # had the PC's runs open; finish dropping them here.
            self.center.runs.forget_node(node_id)
        if row is None or row["state"] != "active":
            raise FleetRefused(403, "removed", "This PC was removed from that Argus.")
        return row["public_key_b64"], boot["boot_id"] if boot else None

    # -- reports ----------------------------------------------------------------

    def heartbeat(self, session: NodeSession, document: Mapping) -> dict:
        fields = dict(_exact(document, {
            "heartbeat_version", "heartbeat_id", "node_id", "boot_id", "sequence", "control_center_id", "agent_version",
            "host_os", "provider", "capacity", "images", "active_session_ids", "degraded_conditions",
            "sync_status", "node_time", "monotonic_seconds", "public_key_b64", "proof_signature",
            "previous_boot_id"}))
        if fields.pop("heartbeat_version") != FLEET_HEARTBEAT_VERSION:
            raise FleetRefused(400, "malformed", "Unsupported heartbeat version.")
        fields["capacity"] = CapacityAdvertisement(**_mapping(fields, "capacity"))
        fields["images"] = tuple(ImageAdvertisement(**item) for item in fields["images"])
        fields["active_session_ids"] = tuple(fields["active_session_ids"])
        fields["degraded_conditions"] = tuple(fields["degraded_conditions"])
        beat = NodeHeartbeat(**fields)
        if (beat.node_id, beat.boot_id) != (session.node_id, session.boot_id):
            raise FleetRefused(403, "identity", "That heartbeat belongs to another session.")
        receipt = self.center.heartbeats.accept_heartbeat(beat)
        count = self._beats[session.node_id] = self._beats.get(session.node_id, 0) + 1
        if count % _PRUNE_EVERY == 0:
            self.center.heartbeats.prune_history(session.node_id)
        return {"received_at": receipt.received_at, "health_state": receipt.health_state}

    def clock_probe(self, session: NodeSession, _document: Mapping) -> dict:
        probe = self.center.heartbeats.begin_clock_probe(session.node_id)
        return {"probe_id": probe.probe_id, "control_sent_at": probe.control_sent_at}

    def clock_answer(self, session: NodeSession, document: Mapping) -> dict:
        received_at = time.time()
        response = ClockProbeResponse(**_exact(document, {
            "probe_id", "node_id", "control_center_id", "boot_id", "node_received_at", "node_sent_at",
            "node_monotonic_seconds", "public_key_b64", "proof_signature"}))
        if (response.node_id, response.boot_id) != (session.node_id, session.boot_id):
            raise FleetRefused(403, "identity", "That clock sample belongs to another session.")
        result = self.center.heartbeats.complete_clock_probe(response, control_received_at=received_at)
        return {"offset_ms": result.node_minus_control_offset_ms, "uncertainty_ms": result.uncertainty_ms}

    def profile(self, session: NodeSession, document: Mapping) -> dict:
        self.center.runs.put_profile(session.node_id, document)
        return {}

    def leave(self, session: NodeSession, _document: Mapping) -> dict:
        self.center.remove_node(session.node_id, reason="the PC left")
        with self._lock:
            self._sessions = {key: item for key, item in self._sessions.items()
                              if item.node_id != session.node_id}
        return {}

    def run(self, session: NodeSession, run_id: str, document: Mapping) -> dict:
        return {"committed_sequence": self.center.runs.announce(
            session.node_id, run_id, name=document.get("name"), details=document.get("details"),
            ended=document.get("ended") is True, outcome=document.get("outcome"))}

    def events(self, session: NodeSession, run_id: str, document: Mapping) -> dict:
        items = document.get("events")
        if not isinstance(items, list) or len(items) > MAX_BATCH:
            raise ObservedRunError(f"events must be a list of at most {MAX_BATCH}")
        clock = self.center.heartbeats.latest_clock_assessment(session.node_id)
        return {"committed_sequence": self.center.runs.ingest(
            session.node_id, run_id, [StoredEvent.from_document(item) for item in items], clock=clock)}

    def frame(self, session: NodeSession, run_id: str, jpeg: bytes, headers: Mapping) -> dict:
        try:
            captured_at = float(headers.get("X-Argus-Captured-At", ""))
        except ValueError:
            captured_at = -1.0
        if not 0 <= captured_at < 1e11:
            raise ObservedRunError("a live picture needs its capture time")
        self.center.runs.put_frame(session.node_id, run_id, jpeg, captured_at=captured_at,
                                   observation_id=headers.get("X-Argus-Observation", ""))
        return {}


def _token_key(token: str) -> str:
    return hashlib.sha256(token.encode("utf-8", "surrogatepass")).hexdigest()


def _mapping(document: Mapping, key: str) -> Mapping:
    value = document.get(key)
    if not isinstance(value, Mapping):
        raise FleetRefused(400, "malformed", f"The request has no usable {key}.")
    return value


def _exact(document: Mapping, fields: set) -> Mapping:
    if set(document) != fields:
        raise FleetRefused(400, "malformed", "The request has unexpected or missing fields.")
    return document


def _strict_json(raw: bytes) -> dict:
    import json

    def reject(value: str):
        raise ValueError(value)

    try:
        document = json.loads(raw, parse_constant=reject)
    except (ValueError, RecursionError) as exc:
        raise FleetRefused(400, "malformed", "The request is not valid JSON.") from exc
    if not isinstance(document, dict):
        raise FleetRefused(400, "malformed", "The request must be a JSON object.")
    return document


_PREFIX = "/fleet/v1/"
_OPEN_CALLS = {"enroll": "enroll", "enroll/acknowledge": "acknowledge",
               "session/challenge": "challenge", "session": "open_session"}
_SESSION_CALLS = {"heartbeat": "heartbeat", "clock/probe": "clock_probe", "clock/answer": "clock_answer",
                  "profile": "profile", "leave": "leave"}


class _NodeHandler(JsonHandler):
    gateway: NodeGateway

    def do_GET(self) -> None:
        if self.path == _PREFIX + "hello":
            self.send_json(200, self.gateway.hello())
        else:
            self.send_json(404, {"code": "unknown", "error": "Unknown address."})

    def do_POST(self) -> None:
        try:
            self.send_json(200, self._answer())
        except FleetRefused as exc:
            # The body may not have been read, so this connection can't be reused.
            self.close_connection = True
            self.send_json(exc.status, {"code": exc.code, "error": str(exc), **exc.detail})
        except ObservedRunGap as exc:
            self.send_json(HTTPStatus.CONFLICT, {"code": "gap", "error": str(exc),
                                                 "committed_sequence": exc.committed_sequence})
        except ObservedRunConflict as exc:
            self.send_json(HTTPStatus.CONFLICT, {"code": "conflict", "error": str(exc)})
        except (FleetEnrollmentError, FleetHeartbeatError, FleetIdentityError, ObservedRunError,
                AtesStoreError, TypeError, ValueError) as exc:
            # Node-supplied content was refused; the reason is ours, not a traceback.
            self.send_json(HTTPStatus.BAD_REQUEST, {"code": "rejected", "error": clean_text(exc, 300)})
        except OSError:
            self.close_connection = True
            raise
        except Exception:  # noqa: BLE001 - one bad report must not take the listener down
            self.send_json(500, {"code": "internal", "error": "The Control Center could not store that."})

    def _answer(self) -> dict:
        call = self.path.removeprefix(_PREFIX)
        if not self.path.startswith(_PREFIX):
            raise FleetRefused(404, "unknown", "Unknown address.")
        if call in _OPEN_CALLS:
            return getattr(self.gateway, _OPEN_CALLS[call])(_strict_json(self.read_body(64 * 1024)))
        session = self.gateway.authenticate(self.headers.get("Authorization", ""))
        if call in _SESSION_CALLS:
            document = _strict_json(self.read_body(256 * 1024))
            return getattr(self.gateway, _SESSION_CALLS[call])(session, document)
        parts = call.split("/")
        if parts[0] == "runs" and len(parts) == 2:
            return self.gateway.run(session, parts[1], _strict_json(self.read_body(MAX_JSON_BYTES)))
        if parts[0] == "runs" and parts[2:] == ["events"]:
            return self.gateway.events(session, parts[1], _strict_json(self.read_body(MAX_JSON_BYTES)))
        if parts[0] == "runs" and parts[2:] == ["frame"]:
            return self.gateway.frame(session, parts[1], self.read_body(FRAME_MAX_BYTES), self.headers)
        raise FleetRefused(404, "unknown", "Unknown address.")


class ControlCenterServer:
    """The one process that listens for Nodes."""

    def __init__(self, center: ControlCenter, *, host: str = "0.0.0.0", port: Optional[int] = None) -> None:
        self.center = center
        self._lease = FileLease(center.dir / "running.lock")
        try:
            handler = type("NodeHandler", (_NodeHandler,), {"gateway": NodeGateway(center)})
            wanted = center.port if port is None else port
            try:
                self._http = FleetHTTPServer((host, wanted), handler, tls=center.certificate.server_context())
            except OSError as exc:
                raise FleetChannelError(
                    f"Port {wanted} on this PC is already in use. Close the other program, or pick "
                    "another port with --port.") from exc
            self.port = self._http.server_address[1]
            if self.port != center.settings.get("port"):
                center.update_settings(port=self.port)
            self._http.start("argus-fleet-control-center")
        except BaseException:
            self._lease.close()
            raise

    def stop(self) -> None:
        self._http.stop()
        self.center.close()
        self._lease.close()
