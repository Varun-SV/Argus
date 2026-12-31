"""The host talks to a guest directly, whatever web proxy the PC uses."""

from __future__ import annotations

from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import threading

import pytest

from argus.capsule.guest import CapsuleGuestError, GuestAgentClient
from argus.capsule.secure_client import SecureGuestAgentClient


class _Guest(BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.seen.append((self.path, self.headers.get("Authorization")))
        if self.server.redirect_to:
            self.send_response(302)
            self.send_header("Location", self.server.redirect_to)
            self.end_headers()
            return
        body = json.dumps({"ok": True}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


@pytest.fixture
def guest_factory():
    servers = []

    def make(redirect_to: str = ""):
        server = HTTPServer(("127.0.0.1", 0), _Guest)
        server.seen, server.redirect_to = [], redirect_to
        threading.Thread(target=server.serve_forever, daemon=True).start()
        servers.append(server)
        return server, f"http://127.0.0.1:{server.server_port}"

    yield make
    for server in servers:
        server.shutdown()
        server.server_close()


def _clients(url):
    return [
        GuestAgentClient(url, "session-bearer", timeout_seconds=5),
        SecureGuestAgentClient(
            url, "session-bearer", timeout_seconds=5, allow_insecure_http=True,
        ),
    ]


def test_guest_control_ignores_web_proxy_settings(guest_factory, monkeypatch):
    _server, url = guest_factory()
    for name in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"):
        monkeypatch.setenv(name, "http://127.0.0.1:9")
        monkeypatch.setenv(name.lower(), "http://127.0.0.1:9")
    for name in ("NO_PROXY", "no_proxy"):
        monkeypatch.delenv(name, raising=False)
    for client in _clients(url):
        assert client.health()["ok"] is True


def test_guest_cannot_redirect_the_host_bearer(guest_factory):
    elsewhere, elsewhere_url = guest_factory()
    _guest, url = guest_factory(redirect_to=elsewhere_url + "/collect")
    for client in _clients(url):
        with pytest.raises(CapsuleGuestError):
            client.health()
    assert elsewhere.seen == []
