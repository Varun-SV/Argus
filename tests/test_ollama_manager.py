"""Ollama desktop management via a static transport. No install or network required."""
import json
import threading
import time
from collections import deque

import pytest
import requests

from argus.gui.ollama_manager import OllamaManager, model_key, normalize_endpoint, normalize_model

HOST = "http://127.0.0.1:11434"
DIGEST = "b" * 64
MODEL = "gemma3:4b"
ITEM = {"name": MODEL, "digest": DIGEST, "size": 12345, "details": {
    "family": "gemma3", "parameter_size": "4B", "quantization_level": "Q4_K_M"}}
TAGS = {"models": [ITEM]}
EMPTY = {"models": []}
SUCCESS = {"status": "success"}
SECRET = "PRIVATE_DIAGNOSTICS"


def lines(*items):
    return b"".join(json.dumps(item).encode() + b"\n" for item in items)


class Response:
    def __init__(self, body, code=200):
        self.body = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.status_code = code
        self.closed = threading.Event()

    def iter_content(self, chunk_size):
        # Split records and UTF-8 across arbitrary HTTP chunk boundaries.
        for offset in range(0, len(self.body), 13):
            yield self.body[offset:offset + 13]

    def close(self):
        self.closed.set()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


class Paused(Response):
    def __init__(self, *events):
        super().__init__(lines(*events))
        self.waiting = threading.Event()
        self.finish = threading.Event()

    def iter_content(self, chunk_size):
        yield self.body
        self.waiting.set()
        assert self.finish.wait(timeout=3)
        if not self.closed.is_set():
            yield lines(SUCCESS)

    def close(self):
        super().close()
        self.finish.set()


@pytest.fixture(autouse=True)
def transport(monkeypatch):
    responses = deque()
    seen = []

    def send(session, request, **options):
        assert not session.trust_env
        assert options["allow_redirects"] is False and options["stream"] is True
        assert not options.get("proxies") and options.get("timeout")
        assert not any(header in request.headers for header in ("Authorization", "Cookie", "Proxy-Authorization"))
        payload = json.loads(request.body) if request.body else None
        seen.append((request.method, request.url, payload))
        reply = responses.popleft()
        if isinstance(reply, Exception):
            raise reply
        return reply if isinstance(reply, Response) else Response(reply)

    monkeypatch.setattr(requests.Session, "send", send)
    monkeypatch.setenv("HTTP_PROXY", "http://proxy.invalid")
    monkeypatch.setenv("HTTPS_PROXY", "http://proxy.invalid")
    yield responses, seen
    assert not responses


def finished(manager):
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        job = manager.status()["job"]
        if not job["running"]:
            return job
        time.sleep(.005)
    pytest.fail("The model download never finished")


@pytest.mark.parametrize("bad", [
    "http://127.0.0.1:0", "http://localhost:65536", "http://127.1", "http://127.0.0.1:",
    "https://user:secret@127.0.0.1", "http://localhost/extra", "http://localhost?query",
    "http://localhost#", "http://localhost%00", "http://localhost\\@remote.example", "https://remote.invalid",
    "http://localhost.invalid", "http://[::1%en0]", "http://127.0.0.1\n", "http://[::1]evil",
    "http://127.0.0.1/" + "x" * 150, False, [], None,
])
def test_rejects_nonlocal_or_ambiguous_addresses_without_contact(transport, bad):
    manager = OllamaManager()
    with pytest.raises(ValueError):
        normalize_endpoint(bad)
    assert not manager.inventory(bad)["ok"]
    assert not manager.inspect(bad, MODEL)["ok"]
    assert not manager.pull(bad, MODEL)["ok"]
    assert not manager.remove(bad, MODEL, DIGEST)["ok"]
    assert not transport[1]


@pytest.mark.parametrize("bad", [
    "", "name with space", "name\n", "localhost/foo:1", "host:443/model", "registry.ollama.ai/name",
    "hf.co/vendor/model:Q4", "https://example.test/name", "127.0.0.1/model", "../path", "/root",
    "org/name/more", "repo//name", "repo\\name", "name:", "name::tag", "name:tag?x", "model@sha256:hash",
    "remote:cloud", "remote:123B-CLOUD", "remote-cloud:latest", "name#tag", "n" * 300, None, 3, {},
])
def test_rejects_invalid_or_cloud_models_without_contact(transport, bad):
    with pytest.raises(ValueError):
        normalize_model(bad)
    manager = OllamaManager()
    assert not manager.inspect("", bad)["ok"]
    assert not manager.pull("", bad)["ok"]
    assert not manager.remove("", bad, DIGEST)["ok"]
    assert not transport[1]


def test_inventory_uses_local_address_and_limits_output(transport):
    replies, seen = transport
    replies.extend([{"models": [
        ITEM, {"name": "me/llama3.1:Q4_K_M", "secret": SECRET}, {"name": "remote:cloud"},
        {"name": "hf.co/another/model"}, {"name": "remote", "remote_host": SECRET}]}, EMPTY])
    manager = OllamaManager()
    assert manager.status() == {"ok": True, "job": None}
    result = manager.inventory("http://localhost:11434/")
    assert result["ok"] and result["skipped"] == 3
    assert result["models"][0] == {"name": MODEL, "digest": DIGEST, "size": 12345, "family": "gemma3",
                                   "parameters": "4B", "quantization": "Q4_K_M"}
    assert result["models"][1]["digest"] == ""
    assert SECRET not in str(result)
    assert manager.inventory("https://[::1]:443")["models"] == []
    assert seen == [("GET", HOST + "/api/tags", None), ("GET", "https://[::1]/api/tags", None)]
    assert model_key("library/Name") == model_key("name:latest")
    assert model_key("name:large") != model_key("name")


@pytest.mark.parametrize("caps,expected", [
    (["completion", "vision"], (True, True, False)),
    (["completion", "tools"], (True, False, False)),
    (["embedding"], (False, False, True)),
])
def test_inspect_distinguishes_chat_vision_and_embedding(transport, caps, expected):
    transport[0].append({"capabilities": caps, "template": SECRET})
    result = OllamaManager().inspect("", MODEL)
    assert result["ok"] and result["capabilities_known"] and SECRET not in str(result)
    assert (result["chat"], result["vision"], result["embedding"]) == expected
    assert transport[1] == [("POST", HOST + "/api/show", {"model": MODEL})]


def test_legacy_metadata_is_a_hint_and_errors_are_sanitized(transport):
    transport[0].extend([{"details": {"families": ["clip"]}}, {"capabilities": SECRET}, Response(SECRET, 302),
                         requests.ConnectionError(SECRET), requests.Timeout(SECRET), Response(SECRET, 404)])
    manager = OllamaManager()
    result = manager.inspect("", MODEL)
    assert result["ok"] and result["vision"] and not result["capabilities_known"]
    for _ in range(5):
        result = manager.inspect("", MODEL)
        assert not result["ok"] and SECRET not in result["error"]


def test_download_is_async_counts_layers_once_and_verifies_inventory(transport):
    transfer = Paused({"status": "pulling manifest"}, {"status": "pulling aa", "digest": "aa", "total": 80},
                      {"status": "pulling aa", "digest": "aa", "completed": 80, "total": 80},
                      {"status": "pulling bb", "digest": "bb", "completed": 30, "total": 40})
    transport[0].extend([transfer, TAGS])
    manager = OllamaManager()
    result = manager.pull("", MODEL)
    assert result["ok"] and result["job"]["running"] and result["job"]["status"] == "running"
    assert transfer.waiting.wait(timeout=2)
    job = manager.status()["job"]
    assert job["completed"] == 110 and job["total"] == 120 and job["endpoint"] == HOST
    assert job["id"] == result["job"]["id"] and job["model"] == MODEL
    job["status"] = "success"
    assert manager.status()["job"]["status"] == "running"
    assert not manager.cancel("stale")["ok"]
    other = OllamaManager()
    assert not other.pull("http://localhost:11434", MODEL)["ok"]
    assert not other.remove("http://[::1]:11434", MODEL, DIGEST)["ok"]
    transfer.finish.set()
    installed = finished(manager)
    assert installed["status"] == "success" and transfer.closed.is_set()
    assert installed["completed"] == installed["total"] == 120
    assert transport[1] == [("POST", HOST + "/api/pull", {"model": MODEL, "stream": True}),
                            ("GET", HOST + "/api/tags", None)]


@pytest.mark.parametrize("close", [True, False])
def test_cancel_disconnects_the_active_stream_and_releases_lock(transport, close):
    manager = OllamaManager()
    transfer = Paused({"status": "pulling manifest"})
    transport[0].extend([transfer, EMPTY])
    job = manager.pull(HOST, MODEL)["job"]
    assert transfer.waiting.wait(timeout=2)
    result = manager.close() if close else manager.cancel(job["id"])
    assert result["ok"]
    assert finished(manager)["status"] == "cancelled"
    assert transfer.closed.is_set() and not manager.cancel(job["id"])["ok"]
    assert not OllamaManager().remove("", MODEL, DIGEST)["ok"]
    assert [method for method, *_ in transport[1]] == ["POST", "GET"]


@pytest.mark.parametrize("replies", [
    [lines({"status": "pulling aa", "completed": 15, "total": 15})],
    [lines(SUCCESS), EMPTY],
    [lines(SUCCESS), {"models": [{"name": "gemma3:other"}]}],
    [lines({"status": "pulling aa", "completed": 90, "total": 12}, SUCCESS)],
    [lines(SUCCESS, {"error": SECRET})],
    [lines({"error": SECRET})],
    [lines({"status": SECRET}) + b"malformed"],
    [b"z" * 65537],
    [Response(SECRET, 307)],
    [requests.ConnectionError(SECRET)],
])
def test_pull_never_claims_an_unconfirmed_installation(transport, replies):
    transport[0].extend(replies)
    manager = OllamaManager()
    assert manager.pull("", MODEL)["ok"]
    result = finished(manager)
    assert result["status"] == "error" and SECRET not in str(result)


def test_bare_model_requires_the_latest_tag(transport):
    transport[0].extend([lines(SUCCESS).rstrip(), TAGS, SUCCESS, {"models": [{"name": "gemma3:latest"}]}])
    manager = OllamaManager()
    assert manager.pull("", "gemma3")["ok"]
    assert finished(manager)["status"] == "error"
    assert manager.pull("", "gemma3")["ok"]
    assert finished(manager)["status"] == "success"


def test_removal_requires_exact_current_name_digest_and_verified_absence(transport):
    replies, seen = transport
    replies.extend([TAGS, TAGS, TAGS, b"", TAGS, TAGS, b"", EMPTY])
    manager = OllamaManager()
    assert not manager.remove("", MODEL, "")["ok"]
    assert not manager.remove("", "gemma3", DIGEST)["ok"]
    assert not manager.remove("", MODEL, "a" * 64)["ok"]
    assert not manager.remove("", MODEL, DIGEST)["ok"]
    assert manager.remove("", MODEL, DIGEST)["ok"]
    assert [entry[0] for entry in seen] == ["GET", "GET", "GET", "DELETE", "GET", "GET", "DELETE", "GET"]
    assert seen[3] == ("DELETE", HOST + "/api/delete", {"model": MODEL})


def test_malformed_inventory_is_not_verified_absence(transport):
    transport[0].extend([TAGS, b"", {"models": [{}]}])
    result = OllamaManager().remove("", MODEL, DIGEST)
    assert not result["ok"] and "unexpected response" in result["error"]
