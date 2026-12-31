"""Ollama provider (local models, default ``localhost:11434``).

Vision detection: Argus asks Ollama **once** per session whether the model
is multimodal, via ``POST /api/show``. Newer Ollama versions return a
``capabilities`` list (containing ``"vision"``); older versions are covered
by checking the model family metadata for known vision projectors. If the
model cannot see, Argus tells the user that no vision-related testing is
possible and falls back to accessibility-tree-only observation.

Ollama is local and free, so it carries no token budget — sessions are
bounded by time instead. Token usage is still counted (Ollama reports
``prompt_eval_count`` / ``eval_count``) so totals stay queryable.
"""

from __future__ import annotations

import base64

import requests

from argus.providers.base import LLMProvider, LLMResponse, ProviderError, ProviderHTTPError
from argus.tokens import TokenTracker, Usage

# Model families that imply a vision projector in older Ollama metadata.
_VISION_FAMILIES = {"clip", "mllama", "llava", "qwen2vl", "gemma3", "minicpmv", "moondream"}
_PICK_MODEL = "In Settings, choose Find local models, select a chat model and save."
_MISSING_MODEL = "Ollama could not find the selected model. Install it in Ollama or choose another. " + _PICK_MODEL
_NO_CHAT = "The selected Ollama model does not support chat. " + _PICK_MODEL
_UNREACHABLE = "Could not reach Ollama. Check that it is running."


class OllamaModelError(ProviderError):
    """Actionable model selection error safe to show in the desktop app."""


def _read_response(response: requests.Response, *, model_request: bool = False) -> dict:
    """Keep endpoint credentials and server error bodies out of chat and reports."""
    if model_request and response.status_code == 404:
        raise OllamaModelError(_MISSING_MODEL)
    try:
        data = response.json()
    except ValueError:
        data = None
    error = data.get("error") if isinstance(data, dict) else None
    if model_request and isinstance(error, str) and (
        "does not support chat" in error.lower() or "does not support generate" in error.lower()
    ):
        raise OllamaModelError(_NO_CHAT)
    if response.status_code >= 400:
        raise ProviderHTTPError(response.status_code)
    if not isinstance(data, dict) or not data or error:
        raise ProviderError("Ollama returned an invalid response. Check the Ollama address in Settings.")
    return data


class OllamaProvider(LLMProvider):
    type_name = "ollama"

    def __init__(
        self,
        model: str,
        host: str = "http://localhost:11434",
        tracker: TokenTracker | None = None,
        timeout: float = 300.0,
    ) -> None:
        super().__init__(model, tracker)
        self.host = host.rstrip("/")
        self.timeout = timeout

    def _model_request(self, action: str, payload: dict, timeout: float) -> dict:
        try:
            response = requests.post(f"{self.host}/api/{action}", json=payload, timeout=timeout)
        except requests.RequestException as exc:
            raise ProviderError(_UNREACHABLE) from exc
        return _read_response(response, model_request=True)

    # ---- chat -------------------------------------------------------------

    def chat(
        self,
        system: str,
        user: str,
        images: list[bytes] | None = None,
    ) -> LLMResponse:
        message: dict = {"role": "user", "content": user}
        if images:
            if not self.supports_vision():
                raise ProviderError(
                    f"model '{self.model}' is not multimodal — cannot send images"
                )
            message["images"] = [base64.b64encode(img).decode("ascii") for img in images]

        payload = {
            "model": self.model,
            "messages": [{"role": "system", "content": system}, message],
            "stream": False,
        }
        data = self._model_request("chat", payload, self.timeout)
        reply = data.get("message")
        text = reply.get("content") if isinstance(reply, dict) else None
        if not isinstance(text, str) or not text.strip():
            raise ProviderError("Ollama returned no usable text. Try again or select a different chat model.")
        try:
            usage = Usage(
                prompt_tokens=max(0, int(data.get("prompt_eval_count", 0) or 0)),
                completion_tokens=max(0, int(data.get("eval_count", 0) or 0)),
            )
        except (TypeError, ValueError, OverflowError) as exc:
            raise ProviderError("Ollama returned invalid token counts.") from exc
        self._record(usage)
        return LLMResponse(text=text, usage=usage)

    # ---- capability detection ----------------------------------------------

    def _detect_vision(self) -> bool:
        """Ask Ollama once whether the model is multimodal."""
        info = self._model_request("show", {"model": self.model}, timeout=30)

        # Modern Ollama: explicit capabilities list.
        capabilities = info.get("capabilities") or []
        if not isinstance(capabilities, list) or not all(isinstance(c, str) for c in capabilities):
            raise ProviderError("Ollama returned invalid model capabilities.")
        if capabilities:
            if "embedding" in capabilities and "completion" not in capabilities:
                raise OllamaModelError(_NO_CHAT)
            return "vision" in capabilities

        # Older Ollama: infer from family metadata / projector details.
        details = info.get("details") or {}
        model_info = info.get("model_info") or {}
        if not isinstance(details, dict) or not isinstance(model_info, dict):
            raise ProviderError("Ollama returned invalid model metadata.")
        families = details.get("families") or []
        if not isinstance(families, list) or not all(isinstance(f, str) for f in families):
            raise ProviderError("Ollama returned invalid model families.")
        if any(f.lower() in _VISION_FAMILIES for f in families):
            return True
        if any("vision" in key.lower() for key in model_info):
            return True
        return "projector_info" in info

    # ---- health -------------------------------------------------------------

    def check_connection(self) -> dict:
        try:
            resp = requests.get(f"{self.host}/api/tags", timeout=10)
            entries = _read_response(resp).get("models")
        except requests.RequestException:
            return {"ok": False, "detail": _UNREACHABLE}
        except ProviderError as exc:
            return {"ok": False, "detail": str(exc)}
        if not isinstance(entries, list) or not all(
            isinstance(m, dict) and isinstance(m.get("name"), str) and m["name"].strip()
            for m in entries
        ):
            return {"ok": False, "detail": "Ollama returned an invalid list of models."}
        if not entries:
            return {
                "ok": False,
                "detail": "No models are installed. Install a chat model in Ollama. " + _PICK_MODEL,
            }
        models = [m["name"] for m in entries]

        # Tag-insensitive match: "gemma3:9b" should match installed "gemma3:9b",
        # and bare "gemma3" should match any "gemma3:*".
        wanted = self.model
        found = any(m == wanted or m.split(":")[0] == wanted for m in models)
        if not found:
            return {"ok": False, "detail": _MISSING_MODEL}
        try:
            vision = self.supports_vision()
        except ProviderError as exc:
            return {"ok": False, "detail": str(exc)}
        return {
            "ok": True,
            "detail": f"connected · model '{wanted}' "
            + ("supports vision" if vision else "is TEXT-ONLY (no vision testing)"),
            "vision": vision,
        }
