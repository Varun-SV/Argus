"""The encrypted link between a Node Agent and its Control Center.

The Control Center owns one self-signed certificate. A Node learns that
certificate's SHA-256 from the join code and refuses every other peer before it
sends a byte, so the address it dials never has to be trusted. The Node proves
who it is by signing a single-use challenge with its enrolled Ed25519 key; the
signature covers the pinned certificate, so it cannot be relayed through
another endpoint. What follows travels under a session token that exists only
in the Control Center's memory.
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import http.client
import ipaddress
import json
import os
import socket
import ssl
import threading
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Mapping, Optional, Sequence

from argus.local_state import private_dir, write_bytes

FLEET_MONITOR_VERSION = "argus-fleet-monitor-v1"
DEFAULT_PORT = 47610
MAX_JSON_BYTES = 4 * 1024 * 1024
_SOCKET_TIMEOUT_S = 20.0
_MAX_CONNECTIONS = 128


class FleetChannelError(RuntimeError):
    """The Fleet link could not be used."""


class FleetUnreachable(FleetChannelError):
    """No address of the Control Center answered; worth trying again."""


class FleetImpostor(FleetChannelError):
    """Something answered, but not with the pinned certificate."""


class FleetRefused(FleetChannelError):
    """The Control Center answered and said no."""

    def __init__(self, status: int, code: str, message: str, detail: Optional[dict] = None) -> None:
        super().__init__(message)
        self.status, self.code, self.detail = status, code, detail or {}


def session_payload(*, control_center_id: str, node_id: str, boot_id: str,
                    challenge: str, certificate_sha256: str) -> dict[str, object]:
    """What a Node signs (kind ``node-session``) to open a session."""
    return {
        "monitor_version": FLEET_MONITOR_VERSION, "control_center_id": control_center_id,
        "node_id": node_id, "boot_id": boot_id, "challenge": challenge,
        "tls_certificate_sha256": certificate_sha256,
    }


# ------------------------------------------------------------------ join code


@dataclass(frozen=True)
class JoinCode:
    """Everything a new PC needs to find, recognize and join a Control Center.

    The code contains a single-use secret: it is shown once, read through a
    hidden prompt, standard input or a file, and never accepted in argv.
    """

    addresses: tuple[str, ...]
    port: int
    certificate_sha256: str
    credential_id: str
    secret: str

    _PREFIX = "argus-"

    def encode(self) -> str:
        hosts = [ipaddress.IPv4Address(item).packed for item in self.addresses if _is_ipv4(item)][:6]
        name = next((item for item in self.addresses if not _is_ipv4(item)), "").encode("ascii", "ignore")
        name = name if len(name) <= 63 else b""
        raw = b"".join((
            b"\x01", bytes.fromhex(self.credential_id.removeprefix("BOOT-")), _unb64(self.secret),
            bytes.fromhex(self.certificate_sha256), self.port.to_bytes(2, "big"),
            bytes((len(hosts),)), *hosts, bytes((len(name),)), name,
        ))
        return self._PREFIX + _b64(raw + hashlib.sha256(raw).digest()[:4])

    @classmethod
    def decode(cls, text: str) -> "JoinCode":
        compact = "".join(str(text).split())
        problem = FleetChannelError(
            "That isn't a complete Argus join code. Copy the whole code, from argus- to the end.")
        if not compact.startswith(cls._PREFIX):
            raise problem
        try:
            data = _unb64(compact[len(cls._PREFIX):])
            raw, check = data[:-4], data[-4:]
            if not hmac.compare_digest(hashlib.sha256(raw).digest()[:4], check):
                raise problem
            if raw[0] != 1:
                raise FleetChannelError("This join code needs a newer version of Argus on this PC.")
            count = raw[83]
            end = 84 + 4 * count
            hosts = [str(ipaddress.IPv4Address(raw[at:at + 4])) for at in range(84, end, 4)]
            name = raw[end + 1:].decode("ascii")
            if len(name) != raw[end]:
                raise problem
            return cls(
                addresses=tuple(hosts + ([name] if name else [])),
                port=int.from_bytes(raw[81:83], "big"), certificate_sha256=raw[49:81].hex(),
                credential_id="BOOT-" + raw[1:17].hex(), secret=_b64(raw[17:49]),
            )
        except (ValueError, IndexError) as exc:
            raise problem from exc


def _b64(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).decode("ascii").rstrip("=")


def _unb64(text: str) -> bytes:
    return base64.b64decode(text + "=" * (-len(text) % 4), altchars=b"-_", validate=True)


def _is_ipv4(text: str) -> bool:
    try:
        ipaddress.IPv4Address(text)
        return True
    except ValueError:
        return False


def local_addresses() -> tuple[str, ...]:
    """This PC's IPv4 addresses, the one other PCs most likely reach first."""
    found: list[str] = []
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        try:
            probe.connect(("192.0.2.1", 9))  # UDP: picks a route, sends nothing.
            found.append(probe.getsockname()[0])
        except OSError:
            pass
    try:
        found += [item[4][0] for item in socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET)]
    except OSError:
        pass
    usable = [item for item in dict.fromkeys(found)
              if not (ip := ipaddress.ip_address(item)).is_loopback and not ip.is_link_local
              and not ip.is_unspecified]
    return tuple(usable[:6])


# ---------------------------------------------------------------- certificate


@dataclass(frozen=True)
class ControlCenterCertificate:
    cert_path: Path
    key_path: Path
    sha256: str

    @classmethod
    def load_or_create(cls, directory: Path) -> "ControlCenterCertificate":
        from cryptography import x509
        from cryptography.hazmat.primitives import hashes, serialization
        from cryptography.hazmat.primitives.asymmetric import ec
        from cryptography.x509.oid import NameOID

        directory = private_dir(directory)
        cert_path, key_path = directory / "tls-cert.pem", directory / "tls-key.pem"
        if not (cert_path.is_file() and key_path.is_file()):
            key = ec.generate_private_key(ec.SECP256R1())
            name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Argus Control Center")])
            now = datetime.now(timezone.utc)
            # Nodes pin these exact bytes, so expiry protects nothing and
            # would only cut every joined PC off on one day.
            cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name)
                    .public_key(key.public_key()).serial_number(x509.random_serial_number())
                    .not_valid_before(now - timedelta(days=1)).not_valid_after(now + timedelta(days=7300))
                    .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
                    .sign(key, hashes.SHA256()))
            write_bytes(key_path, key.private_bytes(
                serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                serialization.NoEncryption()))
            write_bytes(cert_path, cert.public_bytes(serialization.Encoding.PEM))
        try:
            loaded = x509.load_pem_x509_certificate(cert_path.read_bytes())
        except ValueError as exc:
            raise FleetChannelError(f"The Control Center certificate is damaged: {cert_path}") from exc
        der = loaded.public_bytes(serialization.Encoding.DER)
        return cls(cert_path, key_path, hashlib.sha256(der).hexdigest())

    def server_context(self) -> ssl.SSLContext:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.minimum_version = ssl.TLSVersion.TLSv1_2
        context.load_cert_chain(self.cert_path, self.key_path)
        return context


# --------------------------------------------------------------------- client


class _PinnedConnection(http.client.HTTPSConnection):
    def __init__(self, host: str, port: int, certificate_sha256: str, timeout: float) -> None:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.minimum_version = ssl.TLSVersion.TLSv1_2
        # Identity comes from the exact pinned certificate, checked in connect().
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        super().__init__(host, port, timeout=timeout, context=context)
        self._certificate_sha256 = certificate_sha256

    def connect(self) -> None:
        super().connect()
        actual = hashlib.sha256(self.sock.getpeercert(binary_form=True) or b"").hexdigest()
        if not hmac.compare_digest(actual, self._certificate_sha256):
            self.close()
            raise FleetImpostor(
                f"{self.host} answered, but it isn't the Argus this PC joined. Nothing was sent.")


class FleetClient:
    """One keep-alive connection to a Control Center, at whichever address answers."""

    def __init__(self, addresses: Sequence[str], port: int, certificate_sha256: str,
                 *, timeout: float = 10.0) -> None:
        self.addresses = list(addresses)
        self.port, self.certificate_sha256, self._timeout = port, certificate_sha256, timeout
        self.session_token = ""
        self._connection: Optional[_PinnedConnection] = None

    def call(self, method: str, path: str, document: Optional[object] = None, *,
             body: Optional[bytes] = None, headers: Optional[Mapping[str, str]] = None) -> dict:
        send = {"Connection": "keep-alive", **(headers or {})}
        if document is not None:
            body = json.dumps(document, ensure_ascii=False, separators=(",", ":"),
                              allow_nan=False).encode("utf-8")
            send["Content-Type"] = "application/json"
        if self.session_token:
            send["Authorization"] = "Bearer " + self.session_token
        reused = self._connection is not None
        try:
            return self._exchange(method, path, body, send)
        except (OSError, http.client.HTTPException):
            self.close()
            if not reused:
                raise FleetUnreachable("The Control Center stopped answering.") from None
        # A kept connection may simply have idled out; every request is safe to repeat.
        try:
            return self._exchange(method, path, body, send)
        except (OSError, http.client.HTTPException) as exc:
            self.close()
            raise FleetUnreachable("The Control Center stopped answering.") from exc

    def _exchange(self, method: str, path: str, body: Optional[bytes], headers: dict) -> dict:
        connection = self._connection or self._connect()
        connection.request(method, path, body=body, headers=headers)
        response = connection.getresponse()
        raw = response.read(MAX_JSON_BYTES + 1)
        if response.will_close or len(raw) > MAX_JSON_BYTES:
            self.close()
        try:
            document = json.loads(raw)
        except (ValueError, RecursionError):
            document = None
        if not isinstance(document, dict):
            raise FleetChannelError("The Control Center sent an unreadable answer.")
        if response.status != 200:
            raise FleetRefused(response.status, str(document.get("code") or "refused"),
                               str(document.get("error") or "The Control Center refused."), document)
        return document

    def _connect(self) -> _PinnedConnection:
        impostor: Optional[FleetImpostor] = None
        for address in list(self.addresses):
            connection = _PinnedConnection(address, self.port, self.certificate_sha256, 4.0)
            try:
                connection.connect()
            except FleetImpostor as exc:
                impostor = exc
                continue
            except (OSError, UnicodeError):
                connection.close()
                continue
            connection.sock.settimeout(self._timeout)
            self.addresses.remove(address)
            self.addresses.insert(0, address)
            self._connection = connection
            return connection
        if impostor is not None:
            raise impostor
        raise FleetUnreachable(
            f"No answer from {', '.join(self.addresses) or 'the other PC'} on port {self.port}.")

    def close(self) -> None:
        connection, self._connection = self._connection, None
        if connection is not None:
            connection.close()


# --------------------------------------------------------------------- server


class JsonHandler(BaseHTTPRequestHandler):
    """Request handling shared by the Node-facing and the Observer server."""

    protocol_version = "HTTP/1.1"
    server_version = "Argus"
    sys_version = ""
    timeout = _SOCKET_TIMEOUT_S

    def log_message(self, *_args) -> None:
        """Paths and tokens don't belong on the operator's terminal."""

    def read_body(self, limit: int) -> bytes:
        length = self.headers.get("Content-Length", "")
        if self.headers.get("Transfer-Encoding") or not length.isascii() or not length.isdigit():
            self.close_connection = True
            raise FleetRefused(411, "length_required", "Content-Length is required.")
        if int(length) > limit:
            self.close_connection = True
            raise FleetRefused(413, "too_large", "That request is too large.")
        body = self.rfile.read(int(length))
        if len(body) != int(length):
            self.close_connection = True
            raise FleetRefused(400, "truncated", "The request ended early.")
        return body

    def send_body(self, status: int, body: bytes, content_type: str,
                  headers: Optional[Mapping[str, str]] = None) -> None:
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        for name, value in (headers or {}).items():
            self.send_header(name, value)
        if self.close_connection:
            self.send_header("Connection", "close")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def send_json(self, status: int, document: object) -> None:
        self.send_body(status, json.dumps(document, ensure_ascii=False, allow_nan=False).encode("utf-8"),
                       "application/json; charset=utf-8")


class FleetHTTPServer(ThreadingHTTPServer):
    """A bounded threading server; TLS handshakes never block the accept loop."""

    daemon_threads = True
    block_on_close = False
    # On Windows SO_REUSEADDR would let a second program take over the port.
    allow_reuse_address = os.name != "nt"

    def __init__(self, address: tuple[str, int], handler: type,
                 tls: Optional[ssl.SSLContext] = None) -> None:
        self._tls = tls
        self._slots = threading.BoundedSemaphore(_MAX_CONNECTIONS)
        self._open: set = set()
        self._open_lock = threading.Lock()
        super().__init__(address, handler)

    def process_request(self, request, client_address) -> None:
        if not self._slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        try:
            super().process_request(request, client_address)
        except BaseException:
            self._slots.release()
            raise

    def process_request_thread(self, request, client_address) -> None:
        try:
            if self._tls is not None:
                request.settimeout(_SOCKET_TIMEOUT_S)
                try:
                    request = self._tls.wrap_socket(request, server_side=True)
                except (OSError, ValueError):
                    self.shutdown_request(request)
                    return
            with self._open_lock:
                self._open.add(request)
            try:
                super().process_request_thread(request, client_address)
            finally:
                with self._open_lock:
                    self._open.discard(request)
        finally:
            self._slots.release()

    def handle_error(self, request, client_address) -> None:
        """A peer that hangs up mid-request is not an error worth a traceback."""

    def start(self, name: str) -> None:
        threading.Thread(target=self.serve_forever, kwargs={"poll_interval": 0.2},
                         name=name, daemon=True).start()

    def stop(self) -> None:
        self.shutdown()
        self.server_close()
        with self._open_lock:
            remaining = list(self._open)
        for request in remaining:
            try:
                request.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
