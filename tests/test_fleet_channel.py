"""Join codes and the encrypted link between two PCs."""
from __future__ import annotations

import os
import socket
import ssl

import pytest

from argus.fleet.channel import (
    ControlCenterCertificate,
    FleetChannelError,
    FleetClient,
    FleetHTTPServer,
    FleetImpostor,
    FleetRefused,
    FleetUnreachable,
    JoinCode,
    JsonHandler,
)

SECRET = "A" * 43
CODE = JoinCode(addresses=("192.168.1.20", "10.0.0.4", "studio-pc"), port=47610,
                certificate_sha256="ab" * 32, credential_id="BOOT-" + "1f" * 16, secret=SECRET)


class _Echo(JsonHandler):
    seen: list

    def do_GET(self):
        self.seen.append(self.path)
        self.send_json(200, {"path": self.path})

    def do_POST(self):
        self.seen.append(self.path)
        try:
            self.send_json(200, {"size": len(self.read_body(10))})
        except FleetRefused as exc:
            self.send_json(exc.status, {"code": exc.code, "error": str(exc)})


@pytest.fixture
def endpoint(tmp_path):
    """A TLS endpoint like the Control Center's; yields (certificate, port, requests seen)."""
    certificate = ControlCenterCertificate.load_or_create(tmp_path / "center")
    seen: list = []
    server = FleetHTTPServer(("127.0.0.1", 0), type("Echo", (_Echo,), {"seen": seen}),
                             tls=certificate.server_context())
    server.start("test-endpoint")
    yield certificate, server.server_address[1], seen
    server.stop()


def test_a_join_code_survives_copying_with_line_breaks():
    text = CODE.encode()

    assert text.startswith("argus-") and len(text) < 200
    assert JoinCode.decode(f"  {text[:40]}\r\n{text[40:90]}\n {text[90:]} ") == CODE


@pytest.mark.parametrize("damage", [
    lambda text: text[:-3], lambda text: text[6:], lambda text: text[:30] + "x" + text[31:] if text[30] != "x"
    else text[:30] + "y" + text[31:], lambda text: "", lambda text: "argus-", lambda text: "argus-ééé",
    lambda text: text + text[6:]])
def test_a_damaged_join_code_is_refused_before_anything_is_dialled(damage):
    with pytest.raises(FleetChannelError, match="complete Argus join code"):
        JoinCode.decode(damage(CODE.encode()))


def test_the_certificate_is_made_once_and_its_key_stays_private(tmp_path):
    first = ControlCenterCertificate.load_or_create(tmp_path / "center")
    second = ControlCenterCertificate.load_or_create(tmp_path / "center")

    assert first.sha256 == second.sha256
    if os.name != "nt":
        assert first.key_path.stat().st_mode & 0o077 == 0


def test_a_client_finds_the_address_that_answers_and_tries_it_first_afterwards(endpoint):
    certificate, port, seen = endpoint
    client = FleetClient(["127.0.0.2", "127.0.0.1"], port, certificate.sha256)
    try:
        assert client.call("GET", "/hello") == {"path": "/hello"}
    finally:
        client.close()
    assert client.addresses[0] == "127.0.0.1"
    assert seen == ["/hello"]


def test_nothing_is_sent_to_an_endpoint_with_another_certificate(endpoint):
    _, port, seen = endpoint
    client = FleetClient(["127.0.0.1"], port, "00" * 32)
    client.session_token = "secret"

    with pytest.raises(FleetImpostor, match="Nothing was sent"):
        client.call("POST", "/enroll", {"secret": SECRET})
    assert seen == []


def test_an_absent_control_center_is_reported_as_unreachable():
    with socket.socket() as spare:
        spare.bind(("127.0.0.1", 0))
        port = spare.getsockname()[1]
    with pytest.raises(FleetUnreachable, match=str(port)):
        FleetClient(["127.0.0.1"], port, "00" * 32).call("GET", "/hello")


def test_the_link_is_never_plain_text(endpoint):
    _, port, seen = endpoint
    with socket.create_connection(("127.0.0.1", port), timeout=5) as raw:
        raw.sendall(b"GET /hello HTTP/1.1\r\nHost: x\r\n\r\n")
        raw.settimeout(5)
        try:
            answer = raw.recv(64)
        except OSError:
            answer = b""
    assert not answer.startswith(b"HTTP")
    assert seen == []


def test_old_tls_versions_are_not_offered(endpoint):
    certificate, _, _ = endpoint
    assert certificate.server_context().minimum_version >= ssl.TLSVersion.TLSv1_2


def test_a_silent_visitor_does_not_block_others(endpoint):
    certificate, port, _ = endpoint
    with socket.create_connection(("127.0.0.1", port)):
        client = FleetClient(["127.0.0.1"], port, certificate.sha256, timeout=5)
        try:
            assert client.call("GET", "/still-here") == {"path": "/still-here"}
        finally:
            client.close()


def test_oversized_requests_are_refused_and_the_link_recovers(endpoint):
    certificate, port, _ = endpoint
    client = FleetClient(["127.0.0.1"], port, certificate.sha256)
    try:
        with pytest.raises(FleetRefused) as refused:
            client.call("POST", "/", body=b"x" * 11)
        assert refused.value.code == "too_large"
        assert client.call("POST", "/", body=b"x" * 10) == {"size": 10}
    finally:
        client.close()


def test_an_idle_connection_that_was_dropped_is_reopened(endpoint):
    certificate, port, _ = endpoint
    client = FleetClient(["127.0.0.1"], port, certificate.sha256)
    try:
        client.call("GET", "/one")
        client._connection.sock.shutdown(socket.SHUT_RDWR)
        assert client.call("GET", "/two") == {"path": "/two"}
    finally:
        client.close()
