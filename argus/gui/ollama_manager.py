"""Local Ollama model management, independent of the settings dialog lifetime."""
from __future__ import annotations

import json
import re
import threading
import uuid
from contextlib import contextmanager, suppress

import requests

from argus.providers.ollama import _VISION_FAMILIES

_ENDPOINT = re.compile(r"(https?)://(localhost|127\.0\.0\.1|\[::1\])(?::([0-9]{1,5}))?/?", re.IGNORECASE | re.ASCII)
_MODEL = re.compile(
    r"(?:(?!localhost/)[a-z0-9][a-z0-9_-]{0,62}/)?"
    r"[a-z0-9][a-z0-9._-]{0,126}(?::[a-z0-9][a-z0-9._-]{0,126})?", re.IGNORECASE | re.ASCII)
_DIGEST = re.compile(r"(?:sha256:)?[0-9a-fA-F]{64}")
_BAD_ADDRESS = "Use a local Ollama address such as http://127.0.0.1:11434 without credentials or a path."
_BAD_NAME = "Enter a local Ollama model name and optional tag, such as gemma3:4b."
_INVALID = "Ollama returned an unexpected response. Check the address and update Ollama if needed."
_CONNECTION = "Could not reach Ollama. Start it on this computer and check the local address."
_BUSY = "Another model download or removal is in progress. Wait for it to finish."
_CANCELLED = "Download cancelled. Refresh the model list to check what Ollama kept."
_MAX_JSON = 8 * 1024 * 1024
_MAX_LINE = 64 * 1024
_MAX_BYTES = (1 << 53) - 1
# All project windows can use the same server under different addresses. A
# model mutation must never race a digest check, even through another alias.
_mutation = threading.Lock()


class _Problem(ValueError):
    """Safe, client-owned messages only."""


def normalize_endpoint(endpoint: str = "") -> str:
    """Use IP literals to avoid resolver, proxy or credentials-based redirection."""
    if not isinstance(endpoint, str) or len(endpoint) > 128:
        raise _Problem(_BAD_ADDRESS)
    value = endpoint.strip(" ") or "http://127.0.0.1:11434"
    match = _ENDPOINT.fullmatch(value)
    if not match:
        raise _Problem(_BAD_ADDRESS)
    scheme, host, port = match.groups()
    scheme = scheme.lower()
    if host.lower() == "localhost":
        host = "127.0.0.1"
    if port is None:
        return f"{scheme}://{host}"
    number = int(port)
    if not 0 < number <= 65535:
        raise _Problem(_BAD_ADDRESS)
    default = 443 if scheme == "https" else 80
    return f"{scheme}://{host}" + (f":{number}" if number != default else "")


def normalize_model(model: str) -> str:
    """Accept Ollama's default-registry namespace/model:tag syntax only."""
    if (not isinstance(model, str) or len(model) > 255 or not _MODEL.fullmatch(model)
            or ".." in model or model.endswith(".") or "./" in model or ".:" in model):
        raise _Problem(_BAD_NAME)
    if any(part.lower().endswith(("-cloud", ":cloud")) for part in (model, model.split(":")[0])):
        raise _Problem("Choose a locally downloadable model. Cloud-only tags are not supported.")
    return model


def model_key(model: str) -> str:
    name = normalize_model(model).lower().removeprefix("library/")
    return name if ":" in name else name + ":latest"


def _metadata(item):
    details = item.get("details") or {}
    if not isinstance(details, dict):
        raise _Problem(_INVALID)

    def field(key):
        raw = details.get(key)
        return raw if isinstance(raw, str) and re.fullmatch(r"[a-zA-Z0-9 ._+-]{1,64}", raw) else ""

    return {"family": field("family"), "parameters": field("parameter_size"),
            "quantization": field("quantization_level")}


def _decode(data):
    try:
        item = json.loads(data)
    except (ValueError, TypeError, RecursionError):
        raise _Problem(_INVALID) from None
    if not isinstance(item, dict):
        raise _Problem(_INVALID)
    if "error" in item:
        error = item.get("error")
        if isinstance(error, str):
            if "no space" in error.lower() or "disk full" in error.lower():
                raise _Problem("Ollama ran out of disk space. Free some space and retry.")
            if any(text in error.lower() for text in ("not found", "does not exist", "manifest unknown")):
                raise _Problem("Model not found. Check the model name and tag.")
        raise _Problem("Ollama reported an error. Check the model name, connection and available disk space.")
    return item


@contextmanager
def _request(endpoint, action, body=None):
    method = {"tags": "GET", "show": "POST", "pull": "POST", "delete": "DELETE"}[action]
    try:
        with requests.Session() as session:
            session.trust_env = False  # no HTTP(S)_PROXY or .netrc
            with session.request(method, endpoint + "/api/" + action, json=body, stream=True,
                                 headers={"Accept-Encoding": "identity"}, allow_redirects=False,
                                 timeout=(4, 45 if action == "pull" else 12)) as response:
                code = response.status_code
                if 300 <= code < 400:
                    raise _Problem("Ollama redirected the request. Use its direct local address.")
                if code == 404 and action != "tags":
                    raise _Problem("Model not found. Check the model name and tag, then refresh.")
                if code in (401, 403):
                    raise _Problem("Ollama denied access. Check the local server and model permissions.")
                if code == 507:
                    raise _Problem("Ollama ran out of disk space. Free some space and retry.")
                if not 200 <= code < 300:
                    raise _Problem("Ollama could not complete this request. Check its address and model name.")
                yield response
    except requests.Timeout:
        raise _Problem("Ollama timed out. Check its connection and retry.") from None
    except requests.RequestException:
        raise _Problem(_CONNECTION) from None


def _json(endpoint, action, body=None):
    with _request(endpoint, action, body) as response:
        data = bytearray()
        for chunk in response.iter_content(16384):
            if len(data) + len(chunk) > _MAX_JSON:
                raise _Problem(_INVALID)
            data.extend(chunk)
        if action == "delete" and not data.strip():
            return {}
        return _decode(data)


def _inventory(endpoint):
    rows = _json(endpoint, "tags").get("models")
    if not isinstance(rows, list) or len(rows) > 10000:
        raise _Problem(_INVALID)
    models = {}
    skipped = 0
    for item in rows:
        if not isinstance(item, dict):
            raise _Problem(_INVALID)
        raw_name = item.get("name") or item.get("model")
        if not isinstance(raw_name, str) or not raw_name:
            raise _Problem(_INVALID)
        try:
            name = normalize_model(raw_name)
        except _Problem:
            skipped += 1
            continue
        if item.get("remote_host") or item.get("remote_model"):
            skipped += 1
            continue
        size = item.get("size", 0)
        digest = item.get("digest")
        if type(size) is not int or not 0 <= size <= _MAX_BYTES or model_key(name) in models:
            raise _Problem(_INVALID)
        models[model_key(name)] = {"name": name, "size": size, **_metadata(item),
                                   "digest": digest if isinstance(digest, str) and _DIGEST.fullmatch(digest) else ""}
    return {"ok": True, "models": [models[k] for k in sorted(models)], "skipped": skipped}


def _stream(response, stop):
    # Bound the pending line before decoding, including on a malformed endpoint
    # that never writes a newline. Requests' iter_lines alone has no such limit.
    pending = bytearray()
    for chunk in response.iter_content(1024):
        if stop.is_set():
            return
        parts = chunk.split(b"\n")
        for line in parts[:-1]:
            pending.extend(line)
            if len(pending) > _MAX_LINE:
                raise _Problem(_INVALID)
            if pending.strip():
                yield _decode(pending)
            pending.clear()
        pending.extend(parts[-1])
        if len(pending) > _MAX_LINE:
            raise _Problem(_INVALID)
    if pending.strip() and not stop.is_set():
        yield _decode(pending)


def _progress(event, layers):
    state = event.get("status")
    if not isinstance(state, str) or not state or len(state) > 256:
        raise _Problem(_INVALID)
    if "total" in event or "completed" in event:
        key = event.get("digest", "")
        if not isinstance(key, str) or len(key) > 128 or (key not in layers and len(layers) >= 512):
            raise _Problem(_INVALID)
        previous, limit = layers.get(key, (0, 0))
        size = event.get("total", limit)
        count = event.get("completed", previous)
        if type(size) is not int or type(count) is not int or not 0 <= count <= size <= _MAX_BYTES:
            raise _Problem(_INVALID)
        layers[key] = count, size
    completed = sum(count for count, _ in layers.values())
    total = sum(size for _, size in layers.values())
    if total > _MAX_BYTES:
        raise _Problem(_INVALID)
    detail = {
        "pulling manifest": "Fetching model information…",
        "verifying sha256 digest": "Verifying model files…",
        "writing manifest": "Installing model…",
        "removing any unused layers": "Finishing installation…",
        "success": "Checking installation…",
    }.get(state, "Downloading model files…")
    return detail, completed, total


def _error(exc):
    return {"ok": False, "error": str(exc) if isinstance(exc, _Problem) else _INVALID}


class OllamaManager:
    """One project window's current or most recently finished model download."""

    def __init__(self):
        self._lock = threading.Lock()
        self._job = None
        self._stop = threading.Event()
        self._response = None

    def inventory(self, endpoint=""):
        try:
            return _inventory(normalize_endpoint(endpoint))
        except (ValueError, OSError, RuntimeError) as exc:
            return _error(exc)

    def inspect(self, endpoint, model):
        try:
            info = _json(normalize_endpoint(endpoint), "show", {"model": normalize_model(model)})
            if info.get("remote_host") or info.get("remote_model"):
                raise _Problem("Choose a local model instead of a cloud model.")
            caps = info.get("capabilities", [])
            if not isinstance(caps, list) or not all(isinstance(c, str) for c in caps):
                raise _Problem(_INVALID)
            meta = _metadata(info)
            vision = "vision" in caps
            if not caps:
                details = info.get("details") or {}
                fields = info.get("model_info") or {}
                families = details.get("families") or []
                if (not isinstance(fields, dict) or not isinstance(families, list)
                        or not all(isinstance(f, str) for f in families)
                        or not (details or fields or "projector_info" in info)):
                    raise _Problem(_INVALID)
                vision = ("projector_info" in info or any("vision" in key.lower() for key in fields)
                          or any(f.lower() in _VISION_FAMILIES for f in [*families, meta["family"]]))
            return {"ok": True, "chat": "completion" in caps, "embedding": "embedding" in caps,
                    "vision": vision, "capabilities_known": bool(caps), **meta}
        except (ValueError, OSError, RuntimeError) as exc:
            return _error(exc)

    def remove(self, endpoint, model, digest):
        if not _mutation.acquire(blocking=False):
            return _error(_Problem(_BUSY))
        try:
            endpoint = normalize_endpoint(endpoint)
            model = normalize_model(model)
            if not isinstance(digest, str) or not _DIGEST.fullmatch(digest):
                raise _Problem("Refresh the model list and select a model with a valid digest.")
            if not any(row["name"] == model and row["digest"] == digest
                       for row in _inventory(endpoint)["models"]):
                raise _Problem("The installed model changed. Refresh the list and confirm removal again.")
            _json(endpoint, "delete", {"model": model})
            if any(model_key(row["name"]) == model_key(model) for row in _inventory(endpoint)["models"]):
                raise _Problem("The model is still installed. Refresh the list and retry.")
            return {"ok": True}
        except (ValueError, OSError, RuntimeError) as exc:
            return _error(exc)
        finally:
            _mutation.release()

    def pull(self, endpoint, model):
        try:
            endpoint = normalize_endpoint(endpoint)
            model = normalize_model(model)
        except _Problem as exc:
            return _error(exc)
        if not _mutation.acquire(blocking=False):
            return _error(_Problem(_BUSY))
        with self._lock:
            self._job = {"id": uuid.uuid4().hex, "model": model, "endpoint": endpoint, "running": True,
                         "status": "running", "detail": "Connecting to Ollama…", "completed": 0, "total": 0}
            self._stop = threading.Event()
            try:
                threading.Thread(target=self._download, args=(endpoint, model, self._stop), daemon=True).start()
            except (RuntimeError, OSError):
                self._job = None
                _mutation.release()
                return _error(_Problem("Could not start the download. Close other tasks and retry."))
            return {"ok": True, "job": dict(self._job)}

    def _download(self, endpoint, model, stop):
        status, detail = "error", "The download stopped unexpectedly. Retry to resume."
        try:
            success = False
            layers = {}
            if stop.is_set():
                return
            with _request(endpoint, "pull", {"model": model, "stream": True}) as response:
                with self._lock:
                    self._response = response
                if stop.is_set():
                    return
                for event in _stream(response, stop):
                    if stop.is_set():
                        return
                    if success:
                        raise _Problem(_INVALID)
                    note, completed, total = _progress(event, layers)
                    success = event["status"] == "success"
                    with self._lock:
                        self._job.update(detail=note, completed=completed, total=total)
            if stop.is_set():
                return
            if not success:
                raise _Problem("The download ended before Ollama confirmed success. Retry to resume.")
            if not any(model_key(row["name"]) == model_key(model) for row in _inventory(endpoint)["models"]):
                raise _Problem("Ollama did not list the downloaded model. Refresh the list or retry.")
            status, detail = "success", "Model installed."
        except Exception as exc:  # noqa: BLE001 - closing a blocked stream can also raise transport internals
            detail = _error(exc)["error"]
        finally:
            with self._lock:
                self._response = None
                if stop.is_set():
                    status, detail = "cancelled", _CANCELLED
                elif status == "success":
                    # Ollama can coalesce the last per-layer progress updates.
                    self._job["completed"] = self._job["total"]
                self._job.update(running=False, status=status, detail=detail)
                _mutation.release()

    def status(self):
        with self._lock:
            return {"ok": True, "job": dict(self._job) if self._job else None}

    def cancel(self, job_id):
        with self._lock:
            if not self._job or not self._job["running"] or self._job["id"] != job_id:
                return _error(_Problem("That download is no longer running."))
            if not self._stop.is_set():
                self._stop.set()
                self._job["detail"] = "Cancelling download…"
                if self._response is not None:
                    # Closing a response during a blocked read may itself block.
                    # Leave the UI thread free while the worker unwinds.
                    with suppress(RuntimeError, OSError):
                        threading.Thread(target=self._disconnect, args=(self._response,), daemon=True).start()
            return {"ok": True, "job": dict(self._job)}

    @staticmethod
    def _disconnect(response):
        with suppress(OSError, ValueError, RuntimeError):
            response.close()

    def close(self):
        job = self.status()["job"]
        if job and job["running"]:
            return self.cancel(job["id"])
        return {"ok": True}
