"""The Node Agent: reports this PC's test runs to the Argus it joined.

The agent only ever dials out. It follows the local run feed, sends canonical
evidence exactly as the runs wrote it, and adds readable details and live
pictures only while this PC shares them. Nothing that comes back from the
Control Center starts, stops or changes anything here.

Losing the connection never touches a run: evidence stays in its own store on
this PC and the agent catches up from the last sequence the other side has.
"""
from __future__ import annotations

import hashlib
import os
import platform
import random
import shutil
import subprocess
import sys
import threading
import time
import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Iterator, Optional

from argus import __version__
from argus.ates import StoredEvent
from argus.ates.store import AtesStoreError
from argus.engine.run_feed import RUN_FEED_VERSION
from argus.local_state import FileLease, clean_text, fleet_root, private_dir, read_json, write_json

from .channel import (
    ControlCenterCertificate,
    FleetChannelError,
    FleetClient,
    FleetImpostor,
    FleetRefused,
    JoinCode,
    session_payload,
)
from .control_center import HEARTBEAT_SECONDS, ControlCenter, control_center_dir
from .enrollment import EnrollmentAcknowledgement, EnrollmentRequest, EnrollmentResult
from .heartbeat import CapacityAdvertisement, ClockProbeChallenge, ClockProbeResponse, NodeHeartbeat
from .identity import FleetIdentityError, NodeKeyPair, canonical_signed_message
from .observed_runs import MAX_BATCH

TICK_SECONDS = 1.0
CLOCK_SECONDS = 60.0
_BATCH_BYTES = 1024 * 1024
_READ_BYTES = 4 * 1024 * 1024
_MAX_BACKOFF_S = 30.0
_LOW_DISK_MB = 2048


def node_dir(root: Optional[Path] = None) -> Path:
    return (Path(root) if root is not None else fleet_root()) / "node"


class AlreadyJoined(FleetChannelError):
    """This PC reports to another Argus already."""


# ----------------------------------------------------------------- membership


@dataclass
class Membership:
    """This PC's place in one Fleet, kept in its private Node directory."""

    directory: Path
    record: dict

    @classmethod
    def load(cls, root: Optional[Path] = None) -> Optional["Membership"]:
        directory = node_dir(root)
        record = read_json(directory / "membership.json")
        if record is None or not (directory / "identity.key").is_file():
            return None
        return cls(directory, record)

    @property
    def active(self) -> bool:
        return self.record.get("state") == "active"

    @property
    def is_self(self) -> bool:
        """Whether this PC only watches itself, through its own Control Center."""
        return self.record.get("only_self") is True

    @property
    def shares_details(self) -> bool:
        return (read_json(self.directory / "sharing.json") or {}).get("details") is True

    def key(self) -> NodeKeyPair:
        try:
            return NodeKeyPair.load(self.directory / "identity.key")
        except (FleetIdentityError, OSError) as exc:
            raise FleetChannelError("This PC's Fleet identity can't be read. Leave, then join again.") from exc

    def client(self) -> FleetClient:
        return FleetClient(self.record["addresses"], int(self.record["port"]), self.record["certificate_sha256"])

    def save(self, **changes: object) -> None:
        self.record = {**self.record, **changes}
        write_json(self.directory / "membership.json", self.record)

    def share_details(self, enabled: bool) -> None:
        write_json(self.directory / "sharing.json", {"details": bool(enabled)})
        if not enabled:
            for name in ("details.json", "frame.json", "frame.jpg"):
                for path in (self.directory / "feed").glob(f"*/{name}"):
                    path.unlink(missing_ok=True)

    def forget(self) -> None:
        for name in ("membership.json", "identity.key", "sharing.json", "status.json"):
            (self.directory / name).unlink(missing_ok=True)
        shutil.rmtree(self.directory / "feed", ignore_errors=True)


def join(code: str, *, name: str = "", share_details: bool = False,
         root: Optional[Path] = None) -> Membership:
    """Enroll this PC. Safe to repeat with the same or a fresh code if an answer is lost."""
    parsed = JoinCode.decode(code)
    is_self = _is_own_center(parsed, root)
    directory = private_dir(node_dir(root))
    member = Membership.load(root)
    if member is not None:
        same = member.record.get("certificate_sha256") == parsed.certificate_sha256
        if member.active and same and _reconnect(member, parsed):
            member.share_details(share_details)
            return member
        if member.active and not same and not member.is_self:
            raise AlreadyJoined(
                f"This PC already reports to {member.record.get('control_center_name') or 'another Argus'}. "
                "Leave that one first.")
        if member.active and not same:
            leave(root=root)
            member = None
        elif member.active or not same:
            member.forget()
            member = None

    client = FleetClient(parsed.addresses, parsed.port, parsed.certificate_sha256)
    try:
        hello = client.call("GET", "/fleet/v1/hello")
        center_id = str(hello.get("control_center_id") or "")
        if member is None:
            # The key and request id are on disk before the code is spent, so a
            # lost answer is recovered as the same PC instead of a second one.
            NodeKeyPair.generate().save(directory / "identity.key")
            member = Membership(directory, {})
            member.save(state="pending", enrollment_request_id="ENROLL-" + uuid.uuid4().hex,
                        control_center_id=center_id)
        member.save(addresses=client.addresses, port=parsed.port, only_self=is_self,
                    certificate_sha256=parsed.certificate_sha256,
                    control_center_name=clean_text(hello.get("name"), 64),
                    name=clean_text(name or platform.node(), 64) or "Unnamed PC")
        key = member.key()
        request = EnrollmentRequest.create(control_center_id=center_id, key_pair=key,
                                           enrollment_request_id=member.record["enrollment_request_id"])
        answer = client.call("POST", "/fleet/v1/enroll", {
            "request": dict(request.__dict__),
            "bootstrap": {"credential_id": parsed.credential_id, "secret": parsed.secret}})
        result = EnrollmentResult(
            node_id=str(answer["node_id"]), enrollment_request_id=request.enrollment_request_id,
            control_center_id=center_id, public_key_fingerprint=key.fingerprint,
            state=str(answer["state"]), created_at=float(answer["created_at"]))
        member.save(node_id=result.node_id)
        client.call("POST", "/fleet/v1/enroll/acknowledge",
                    dict(EnrollmentAcknowledgement.create(result=result, key_pair=key).__dict__))
        member.share_details(share_details)
        member.save(state="active", joined_at=time.time())
        private_dir(directory / "feed")
        return member
    except FleetRefused as exc:
        if exc.code == "rejected" and member is not None and not member.active:
            member.forget()
        raise FleetChannelError(_why_not_joined(exc)) from exc
    finally:
        client.close()


def _is_own_center(code: JoinCode, root: Optional[Path]) -> bool:
    """Whether ``code`` leads back to the Control Center on this same PC."""
    if not ControlCenter.exists(root):
        return False
    own = ControlCenterCertificate.load_or_create(control_center_dir(root))
    return own.sha256 == code.certificate_sha256


def _reconnect(member: Membership, code: JoinCode) -> bool:
    """Reach a known Argus at the addresses in ``code``; False when it removed this PC."""
    before = member.record
    member.save(addresses=list(code.addresses), port=code.port)
    link = _Link(member, "BOOTID-" + uuid.uuid4().hex)
    try:
        link.open()
        member.save(addresses=link.client.addresses)
        return True
    except FleetRefused as exc:
        if exc.code == "removed":
            return False
        member.save(**before)
        raise
    except FleetChannelError:
        member.save(**before)
        raise
    finally:
        link.client.close()


def _why_not_joined(exc: FleetRefused) -> str:
    text = str(exc)
    if "consumed" in text:
        return "That join code was already used. Make a new one on the other PC."
    if "expired" in text:
        return "That join code has expired. Make a new one on the other PC."
    return f"The other PC refused: {text}"


def leave(*, root: Optional[Path] = None) -> bool:
    """Stop reporting and erase this PC's Fleet identity. True when the other side was told."""
    member = Membership.load(root)
    if member is None:
        return True
    told = False
    if member.active:
        try:
            link = _Link(member, "BOOTID-" + uuid.uuid4().hex)
            try:
                link.open()
                link.client.call("POST", "/fleet/v1/leave", {})
                told = True
            finally:
                link.client.close()
        except FleetRefused as exc:
            told = exc.code == "removed"  # The other side let go of this PC first.
        except FleetChannelError:
            pass
    member.forget()
    return told


# ---------------------------------------------------------------------- link


class _Link:
    """An authenticated session, reopened whenever the other side forgets it."""

    def __init__(self, member: Membership, boot_id: str) -> None:
        self.member, self.boot_id = member, boot_id
        self.client, self.key = member.client(), member.key()
        self.previous_boot_id: Optional[str] = None

    def open(self) -> None:
        record, client = self.member.record, self.client
        client.session_token = ""
        challenge = str(client.call("POST", "/fleet/v1/session/challenge",
                                    {"node_id": record["node_id"]})["challenge"])
        payload = session_payload(control_center_id=record["control_center_id"], node_id=record["node_id"],
                                  boot_id=self.boot_id, challenge=challenge,
                                  certificate_sha256=record["certificate_sha256"])
        answer = client.call("POST", "/fleet/v1/session", {
            "node_id": record["node_id"], "boot_id": self.boot_id, "challenge": challenge,
            "proof_signature": self.key.sign(canonical_signed_message("node-session", payload))})
        client.session_token = str(answer["session_token"])
        current = answer.get("current_boot_id")
        # A restarted agent must name the boot it replaces; the registry knows which.
        self.previous_boot_id = current if current != self.boot_id else self.previous_boot_id


# ----------------------------------------------------------------- local feed


@dataclass
class _Followed:
    """How far one local run has been reported."""

    directory: Path
    run: dict
    offset: int = 0
    committed: Optional[int] = None
    sent_details: Optional[str] = None
    sent_frame: str = ""
    failures: int = 0
    pending: list = field(default_factory=list)

    @property
    def run_id(self) -> str:
        return self.run["run_id"]

    def alive(self) -> bool:
        return FileLease.held(self.directory / "alive.lock")

    def read(self) -> None:
        """Queue complete new evidence lines; a half-written one waits for the next look."""
        if len(self.pending) >= MAX_BATCH:
            return
        with open(self.run["evidence_path"], "rb") as handle:
            handle.seek(self.offset)
            data = handle.read(_READ_BYTES)
        end = data.rfind(b"\n") + 1
        for line in data[:end].splitlines():
            event = StoredEvent.from_document(_load(line))
            if str(event.run_id) != self.run_id:
                raise AtesStoreError("evidence belongs to another run")
            if event.sequence > (self.committed or 0):
                self.pending.append((event, len(line)))
        self.offset += end

    def batch(self) -> list:
        size, chosen = 0, []
        for event, length in self.pending[:MAX_BATCH]:
            size += length
            if chosen and size > _BATCH_BYTES:
                break
            chosen.append(event)
        return chosen

    def rewind(self, committed: int) -> None:
        self.committed, self.offset, self.pending = committed, 0, []


def _load(line: bytes) -> object:
    import json
    return json.loads(line)


# --------------------------------------------------------------------- agent


class NodeAgent:
    """Runs until stopped, removed by the other side, or replaced."""

    def __init__(self, member: Membership) -> None:
        self.member = member
        self._link = _Link(member, "BOOTID-" + uuid.uuid4().hex)
        # An agent that this one replaces notices within a second or two.
        self._lease = FileLease(member.directory / "agent.lock", wait=4.0)
        self._stop = threading.Event()
        self._thread: Optional[threading.Thread] = None
        self._online = False
        self._sequence = 0
        self._next_beat = self._next_clock = 0.0
        self._sent_profile: Optional[dict] = None
        self._followed: dict[str, _Followed] = {}
        self._backoff = 1.0
        self.state, self.detail = "connecting", ""

    # -- lifecycle --------------------------------------------------------------

    def start(self) -> "NodeAgent":
        self._thread = threading.Thread(target=self.run, name="argus-fleet-node", daemon=True)
        self._thread.start()
        return self

    @staticmethod
    def is_running(member: Membership) -> bool:
        return FileLease.held(member.directory / "agent.lock")

    @property
    def finished(self) -> bool:
        return self._thread is not None and not self._thread.is_alive()

    def stop(self) -> None:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=15)

    def run(self) -> None:
        try:
            while not self._stop.is_set():
                self._stop.wait(self.step())
                if self.state in ("removed", "gone"):
                    return
        finally:
            self._link.client.close()
            if self.state not in ("removed", "gone"):
                self._set_state("stopped", "")
            self._lease.close()

    def step(self) -> float:
        """One round of reporting; returns how long to wait before the next."""
        current = Membership.load(self.member.directory.parent)
        if current is None or current.record.get("node_id") != self.member.record["node_id"]:
            self.state = "gone"  # This PC left, or joined another Argus, in another process.
            return 0.0
        try:
            if not self._online:
                self._link.open()
                self._online = True
                self._next_beat = self._next_clock = 0.0
                self._sent_profile = None
                for followed in self._followed.values():
                    followed.committed = followed.sent_details = None
            self._report()
            self._backoff = 1.0
            self._set_state("connected", "")
            return TICK_SECONDS
        except FleetRefused as exc:
            if exc.code == "removed":
                self._set_state("removed", str(exc))
                return 0.0
            self._online = False
            self._set_state("connecting", (
                "The two PCs run different versions of Argus. Update both."
                if exc.code == "malformed" else str(exc)))
        except FleetImpostor as exc:
            self._online = False
            self._set_state("blocked", str(exc))
        except FleetChannelError as exc:
            self._online = False
            self._set_state("connecting", str(exc))
        wait = self._backoff * random.uniform(0.7, 1.0)
        self._backoff = min(self._backoff * 2, _MAX_BACKOFF_S)
        return wait

    def _set_state(self, state: str, detail: str) -> None:
        if (state, detail) != (self.state, self.detail) or state == "connected" and not self._status_written:
            self.state, self.detail = state, detail
            self._status_written = True
            try:
                write_json(self.member.directory / "status.json",
                           {"state": state, "detail": detail, "at": time.time()})
            except OSError:
                pass  # Only `argus fleet status` reads this.

    _status_written = False

    # -- reporting --------------------------------------------------------------

    def _call(self, path: str, document: object) -> dict:
        return self._link.client.call("POST", "/fleet/v1/" + path, document)

    def _report(self) -> None:
        profile = {"name": self.member.record["name"], "os": _os_name(), "argus_version": __version__,
                   "shares_details": self.member.shares_details}
        if profile != self._sent_profile:
            self._call("profile", profile)
            self._sent_profile = profile
        self._beat_if_due()
        if time.monotonic() >= self._next_clock:
            self._answer_clock_probe()
            self._next_clock = time.monotonic() + CLOCK_SECONDS
        for followed in list(self._scan()):
            if self._stop.is_set():
                return
            self._follow(followed)
            self._beat_if_due()

    def _beat_if_due(self) -> None:
        if time.monotonic() < self._next_beat:
            return
        self._sequence += 1
        capacity, conditions = _capacity()
        beat = NodeHeartbeat.create(
            node_id=self.member.record["node_id"], control_center_id=self.member.record["control_center_id"],
            key_pair=self._link.key, boot_id=self._link.boot_id, sequence=self._sequence,
            agent_version=__version__, host_os=platform.system().lower() or "unknown", provider="local",
            capacity=capacity, images=(), degraded_conditions=conditions,
            previous_boot_id=self._link.previous_boot_id)
        self._call("heartbeat", {**beat.payload(), "proof_signature": beat.proof_signature})
        self._next_beat = time.monotonic() + HEARTBEAT_SECONDS

    def _answer_clock_probe(self) -> None:
        record = self.member.record
        probe = self._call("clock/probe", {})
        received = time.time()
        answer = ClockProbeResponse.create(
            challenge=ClockProbeChallenge(str(probe["probe_id"]), record["node_id"],
                                          record["control_center_id"], float(probe["control_sent_at"])),
            key_pair=self._link.key, boot_id=self._link.boot_id, node_received_at=received,
            node_sent_at=max(received, time.time()), node_monotonic_seconds=time.monotonic())
        try:
            self._call("clock/answer", dict(answer.__dict__))
        except FleetRefused as exc:
            if exc.code != "rejected":
                raise
            # A clock step in the middle of the sample; the next one replaces it.

    def _scan(self) -> Iterator[_Followed]:
        try:
            entries = sorted(os.scandir(self.member.directory / "feed"), key=lambda entry: entry.name)
        except OSError:
            entries = []
        present = {entry.name for entry in entries}
        for run_id in [item for item in self._followed if item not in present]:
            del self._followed[run_id]
        for entry in entries:
            followed = self._followed.get(entry.name)
            if followed is None:
                run = read_json(Path(entry.path) / "run.json")
                if run is None or run.get("feed_version") != RUN_FEED_VERSION or run.get("run_id") != entry.name:
                    continue
                followed = self._followed[entry.name] = _Followed(Path(entry.path), run)
            yield followed

    def _follow(self, followed: _Followed) -> None:
        # Look at the lock before the files: whatever a finished run wrote is
        # then certain to be on disk.
        alive = followed.alive()
        try:
            details = self._details(followed)
            if followed.committed is None or details != followed.sent_details:
                committed = self._announce(followed, details)
                if followed.committed is None:
                    followed.rewind(committed)
            followed.read()
            while batch := followed.batch():
                committed = self._call(f"runs/{followed.run_id}/events",
                                       {"events": [event.to_document() for event in batch]})["committed_sequence"]
                followed.committed = int(committed)
                followed.pending = [item for item in followed.pending if item[0].sequence > followed.committed]
                followed.read()
                self._beat_if_due()
            if alive:
                self._send_frame(followed)
                return
            outcome = read_json(followed.directory / "outcome.json") or {}
            self._call(f"runs/{followed.run_id}", {
                "name": followed.run["name"], "details": self._details_document(followed),
                "ended": True, "outcome": outcome.get("status")})
            self._finish(followed)
        except FleetRefused as exc:
            if exc.code == "gap":
                followed.rewind(int(exc.detail.get("committed_sequence") or 0))
            elif exc.code in ("rejected", "conflict", "too_large", "internal"):
                self._give_up_eventually(followed, alive)
            else:
                raise
        except (OSError, ValueError, KeyError, AtesStoreError):
            # This run's local files can't be read right now. Others still can.
            self._give_up_eventually(followed, alive)

    def _give_up_eventually(self, followed: _Followed, alive: bool) -> None:
        followed.failures += 1
        followed.committed = None
        if not alive and followed.failures >= 5:
            self._finish(followed)

    def _finish(self, followed: _Followed) -> None:
        self._followed.pop(followed.run_id, None)
        shutil.rmtree(followed.directory, ignore_errors=True)

    def _details_document(self, followed: _Followed) -> Optional[dict]:
        return read_json(followed.directory / "details.json") if self.member.shares_details else None

    def _details(self, followed: _Followed) -> str:
        document = self._details_document(followed)
        return "" if document is None else hashlib.sha256(repr(sorted(document.items())).encode()).hexdigest()

    def _announce(self, followed: _Followed, digest: str) -> int:
        answer = self._call(f"runs/{followed.run_id}", {
            "name": followed.run["name"], "details": self._details_document(followed),
            "ended": False, "outcome": None})
        followed.sent_details = digest
        return int(answer["committed_sequence"])

    def _send_frame(self, followed: _Followed) -> None:
        meta = read_json(followed.directory / "frame.json")
        if meta is None or meta.get("sha256") == followed.sent_frame or not self.member.shares_details:
            return
        try:
            jpeg = (followed.directory / "frame.jpg").read_bytes()
        except OSError:
            return
        if hashlib.sha256(jpeg).hexdigest() != meta.get("sha256"):
            return  # Caught between the two writes; the next look has a matching pair.
        self._link.client.call("POST", f"/fleet/v1/runs/{followed.run_id}/frame", body=jpeg, headers={
            "Content-Type": "image/jpeg", "X-Argus-Captured-At": repr(float(meta["captured_at"])),
            "X-Argus-Observation": str(meta["observation_id"])})
        followed.sent_frame = meta["sha256"]


# --------------------------------------------------------------------- this PC


def _os_name() -> str:
    if sys.platform == "win32":
        release, version, *_ = platform.win32_ver()
        build = version.rsplit(".", 1)[-1]
        return f"Windows {'11' if build.isdigit() and int(build) >= 22000 else release}"
    if sys.platform == "darwin":
        return f"macOS {platform.mac_ver()[0]}".strip()
    try:
        return platform.freedesktop_os_release().get("PRETTY_NAME") or "Linux"
    except (OSError, AttributeError):
        return platform.system() or "Unknown system"


def _capacity() -> tuple[CapacityAdvertisement, tuple[str, ...]]:
    total, available = _memory_mb()
    disk = shutil.disk_usage(Path.home()).free // (1024 * 1024)
    conditions = ("disk space is low",) if disk < _LOW_DISK_MB else ()
    return CapacityAdvertisement(max_sessions=1, active_sessions=0, memory_mb=total,
                                 available_memory_mb=min(available, total), disk_free_mb=disk), conditions


def _memory_mb() -> tuple[int, int]:
    """Total and available memory, or zeros where the system won't say."""
    try:
        if sys.platform == "win32":
            import ctypes

            class Status(ctypes.Structure):
                _fields_ = [("length", ctypes.c_ulong), ("load", ctypes.c_ulong)] + [
                    (name, ctypes.c_ulonglong) for name in (
                        "total", "available", "page_total", "page_available",
                        "virtual_total", "virtual_available", "extended")]

            status = Status(length=ctypes.sizeof(Status))
            if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
                return 0, 0
            return status.total >> 20, status.available >> 20
        if sys.platform == "darwin":
            total = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES")
            report = subprocess.run(["/usr/bin/vm_stat"], capture_output=True, text=True, timeout=5).stdout
            pages = {key.strip(): int(value.strip(" .")) for key, _, value in
                     (line.partition(":") for line in report.splitlines()[1:]) if value.strip(" .").isdigit()}
            free = sum(pages.get(key, 0) for key in ("Pages free", "Pages inactive", "Pages speculative"))
            return total >> 20, free * os.sysconf("SC_PAGE_SIZE") >> 20
        fields = {line.split(":")[0]: int(line.split()[1])
                  for line in Path("/proc/meminfo").read_text().splitlines() if len(line.split()) > 1}
        return fields["MemTotal"] >> 10, fields["MemAvailable"] >> 10
    except (OSError, ValueError, KeyError, AttributeError, subprocess.SubprocessError):
        return 0, 0
