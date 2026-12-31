"""The host talks to a guest directly, whatever web proxy the PC uses."""

from __future__ import annotations

from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import ssl
import threading
from types import SimpleNamespace

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID
import pytest

from argus.capsule.guest import CapsuleGuestError, GuestAgentClient
from argus.capsule.secure_client import SecureGuestAgentClient


class _Guest(BaseHTTPRequestHandler):
    def _answer(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        self.server.seen.append((self.path, self.headers.get("Authorization")))
        if self.server.redirect:
            code, location = self.server.redirect
            self.send_response(code)
            self.send_header("Location", location)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        body = json.dumps({"ok": True}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = _answer

    def log_message(self, *args):
        pass


@pytest.fixture(scope="module")
def tls(tmp_path_factory):
    """One certificate a client can trust by its pin or as a CA file."""
    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Argus test guest")])
    now = datetime.now(timezone.utc)
    usage = dict.fromkeys(
        ("content_commitment", "key_encipherment", "data_encipherment", "key_agreement",
         "encipher_only", "decipher_only"), False,
    )
    cert = (
        x509.CertificateBuilder()
        .subject_name(name)
        .issuer_name(name)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - timedelta(minutes=5))
        .not_valid_after(now + timedelta(days=1))
        .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
        .add_extension(
            x509.KeyUsage(digital_signature=True, key_cert_sign=True, crl_sign=True, **usage),
            critical=True,
        )
        .add_extension(
            x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False,
        )
        .add_extension(
            x509.AuthorityKeyIdentifier.from_issuer_public_key(key.public_key()),
            critical=False,
        )
        .sign(key, hashes.SHA256())
    )
    root = tmp_path_factory.mktemp("guest-tls")
    (root / "cert.pem").write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    (root / "key.pem").write_bytes(
        key.private_bytes(
            serialization.Encoding.PEM,
            serialization.PrivateFormat.PKCS8,
            serialization.NoEncryption(),
        )
    )
    return SimpleNamespace(
        cert=root / "cert.pem",
        key=root / "key.pem",
        pin=cert.fingerprint(hashes.SHA256()).hex(),
    )


@pytest.fixture
def guest_factory(tls):
    servers = []

    def make(scheme: str = "http", redirect=None):
        server = HTTPServer(("127.0.0.1", 0), _Guest)
        if scheme == "https":
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.minimum_version = ssl.TLSVersion.TLSv1_2
            context.load_cert_chain(tls.cert, tls.key)
            server.socket = context.wrap_socket(server.socket, server_side=True)
        server.seen, server.redirect = [], redirect
        threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True).start()
        servers.append(server)
        return server, f"{scheme}://127.0.0.1:{server.server_port}"

    yield make
    for server in servers:
        server.shutdown()
        server.server_close()


def _client(trust, url, tls):
    if trust == "plain":
        return GuestAgentClient(url, "session-bearer", timeout_seconds=5)
    options = {
        "insecure-http": {"allow_insecure_http": True},
        "pinned": {"pinned_cert_sha256": tls.pin},
        "ca-file": {"ca_cert_path": str(tls.cert)},
    }[trust]
    return SecureGuestAgentClient(url, "session-bearer", timeout_seconds=5, **options)


TRUSTS = [
    ("plain", "http"), ("insecure-http", "http"), ("pinned", "https"), ("ca-file", "https"),
]


@pytest.mark.parametrize("trust, scheme", TRUSTS)
def test_guest_control_ignores_web_proxy_settings(
    trust, scheme, guest_factory, tls, monkeypatch,
):
    _server, url = guest_factory(scheme)
    for name in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"):
        monkeypatch.setenv(name, "http://127.0.0.1:9")
        monkeypatch.setenv(name.lower(), "http://127.0.0.1:9")
    for name in ("NO_PROXY", "no_proxy"):
        monkeypatch.delenv(name, raising=False)
    assert _client(trust, url, tls).health()["ok"] is True


@pytest.mark.parametrize("code", [301, 302, 303, 307, 308])
@pytest.mark.parametrize("trust, scheme", TRUSTS)
def test_guest_cannot_redirect_the_host_bearer(trust, scheme, code, guest_factory, tls):
    elsewhere, elsewhere_url = guest_factory(scheme)
    guest, url = guest_factory(scheme, redirect=(code, elsewhere_url + "/collect"))
    client = _client(trust, url, tls)
    for request in (client.health, lambda: client.begin_files("session")):
        with pytest.raises(CapsuleGuestError, match=f"guest agent HTTP {code}"):
            request()
    assert len(guest.seen) == 2
    assert elsewhere.seen == []


def test_guest_redirect_to_a_malformed_address_is_a_guest_error(guest_factory, tls):
    _guest, url = guest_factory(redirect=(302, "http://[::1/x"))
    with pytest.raises(CapsuleGuestError, match="guest agent HTTP 302"):
        _client("plain", url, tls).health()
