"""Project policy for the desktop Ollama library. The library itself is machine-wide."""
from __future__ import annotations

import os
import secrets

from argus.gui import ollama_runtime
from argus.gui.ollama_manager import model_key, normalize_endpoint

_STALE = "Model settings changed. Refresh the library and try again."
_BUSY = "Finish the current run and stop Watch before changing installed models."
_PINNED = "Host settings control the provider, model or endpoint. Change them before switching models."


def _configured_key(name):
    # Out-of-library aliases in older projects must not prevent choosing a replacement.
    try:
        return model_key(name)
    except ValueError:
        return None


def _context(api, revision=None):
    settings = api.desktop_settings()
    if not settings.get("ok"):
        raise ValueError("Open a project with readable model settings first.")
    if revision is not None and settings["revision"] != revision:
        raise ValueError(_STALE)
    cfg = api._config()
    raw = (cfg.raw.get("providers") or {}).get("ollama") or {}
    # Validate the original value. The settings form hides unsafe older URLs as a blank field.
    endpoint = normalize_endpoint(raw.get("base_url") or "")
    selected = next(row["model"] for row in settings["providers"] if row["id"] == "ollama")
    active = cfg.provider.model if cfg.provider.type == "ollama" else ""
    pinned = bool(os.getenv("ARGUS_MODEL") or os.getenv("ARGUS_BASE_URL")
                  or os.getenv("ARGUS_PROVIDER", "").strip() not in ("", "ollama"))
    protected = {}
    if settings["provider"] == "ollama":
        protected[_configured_key(selected)] = "Project default"
    if active:
        protected[_configured_key(active)] = "In use"
    memory = cfg.knowledge
    if memory.enabled and memory.embedding_backend == "ollama" and memory.embedding_model:
        protected.setdefault(_configured_key(memory.embedding_model), "Project memory")
    return {
        "endpoint": endpoint, "revision": settings["revision"], "protected": protected,
        "activation_error": _PINNED if pinned else "",
    }


def _ready(api, revision):
    if not isinstance(revision, str) or api._closing:
        raise ValueError(_STALE)
    if api._active_work() or (api._watch or {}).get("running"):
        raise ValueError(_BUSY)
    return _context(api, revision)


def _failed():
    return {"ok": False, "error": "Check the Ollama endpoint in Model settings. Management needs a local Ollama server."}


def library(api):
    runtime = ollama_runtime.info()
    job = api._ollama.status()["job"]
    try:
        context = _context(api)
    except (ValueError, TypeError, AttributeError, StopIteration):
        return {**_failed(), "job": job}
    protected = context.pop("protected")
    result = api._ollama.inventory(context["endpoint"])
    rows = [{**row, "protected": protected.get(model_key(row["name"]), "")}
            for row in result.get("models", [])]
    return {**context, **result, **runtime, "models": rows, "job": job}


def describe(api, revision, model):
    try:
        return api._ollama.inspect(_context(api, revision)["endpoint"], model)
    except (ValueError, TypeError, AttributeError):
        return _failed()


def pull(api, revision, model):
    try:
        with api._lock:
            context = _ready(api, revision)
            return api._ollama.pull(context["endpoint"], model)
    except ValueError as exc:
        return {"ok": False, "error": str(exc)}
    except (TypeError, AttributeError):
        return _failed()


def _installed(api, context, model, digest):
    inventory = api._ollama.inventory(context["endpoint"])
    if not inventory.get("ok"):
        raise ValueError(inventory["error"])
    for row in inventory["models"]:
        if row["name"] == model and row.get("digest", "") == digest:
            return row
    raise ValueError("The installed model changed. Refresh the library and try again.")


def activate(api, revision, model, digest):
    try:
        context = _ready(api, revision)
        if context["activation_error"]:
            raise ValueError(_PINNED)
        _installed(api, context, model, digest)
        info = api._ollama.inspect(context["endpoint"], model)
        if not info.get("ok"):
            return info
        if not info.get("chat") and (info.get("capabilities_known") or info.get("embedding")):
            raise ValueError("This model cannot chat. Choose a chat model or configure embeddings in Memory.")
        with api._lock:
            latest = _ready(api, revision)
            if latest != context:
                raise ValueError(_STALE)
            # Preserve the spelling of the project's existing endpoint and all other providers.
            entry = (api._config().raw.get("providers") or {}).get("ollama") or {}
            result = api.save_desktop_settings("model", revision, {
                "provider": "ollama", "model": model, "endpoint": entry.get("base_url") or "",
                "use_by_default": True,
            })
            if not result.get("ok"):
                return result
            return {"ok": True, "model": model, "vision": info.get("vision", False)}
    except ValueError as exc:
        return {"ok": False, "error": str(exc)}
    except (TypeError, AttributeError):
        return _failed()


def review_removal(api, revision, model, digest):
    try:
        context = _ready(api, revision)
        row = _installed(api, context, model, digest)
        if not digest or model_key(model) in context["protected"]:
            raise ValueError("Choose another model for this project before removing this one.")
        token = secrets.token_hex(16)
        with api._lock:
            api._ollama_removal = (token, context, model, digest)
        return {"ok": True, "token": token, "model": model, "size": row.get("size", 0)}
    except ValueError as exc:
        return {"ok": False, "error": str(exc)}
    except (TypeError, AttributeError):
        return _failed()


def remove(api, token):
    try:
        with api._lock:
            reviewed = api._ollama_removal
            api._ollama_removal = None
            if not reviewed or token != reviewed[0]:
                raise ValueError("Review the model again before removing it.")
            _, context, model, digest = reviewed
            if context != _ready(api, context["revision"]):
                raise ValueError(_STALE)
            # The manager rechecks the local name and digest immediately before the request.
            return api._ollama.remove(context["endpoint"], model, digest)
    except ValueError as exc:
        return {"ok": False, "error": str(exc)}
    except (TypeError, AttributeError):
        return _failed()
