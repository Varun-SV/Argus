from unittest import mock

import pytest
import requests

from argus.providers import ProviderError, create_provider
from argus.providers.ollama import OllamaModelError, OllamaProvider
from argus.tokens import TokenTracker


def test_registry_ollama():
    p = create_provider("ollama", model="gemma3:9b")
    assert isinstance(p, OllamaProvider)
    assert p.host == "http://localhost:11434"


def test_registry_anthropic_needs_key():
    with pytest.raises(ProviderError, match="API key"):
        create_provider("anthropic", model="claude-sonnet-4-6", api_key="")


def test_registry_azure_needs_base_url():
    with pytest.raises(ProviderError, match="base_url"):
        create_provider("azure", model="gpt-4o", api_key="k")


def test_registry_unknown():
    with pytest.raises(ProviderError, match="unknown provider"):
        create_provider("clippy", model="x")


def _resp(payload, status=200):
    r = mock.Mock()
    r.status_code = status
    r.json.return_value = payload
    r.raise_for_status = mock.Mock()
    return r


def test_ollama_vision_detection_capabilities():
    p = OllamaProvider("gemma3:9b")
    with mock.patch("requests.post", return_value=_resp({"capabilities": ["completion", "vision"]})):
        assert p.supports_vision() is True


def test_ollama_vision_detection_text_only():
    p = OllamaProvider("llama3:8b")
    with mock.patch("requests.post", return_value=_resp({"capabilities": ["completion"]})):
        assert p.supports_vision() is False


def test_ollama_vision_detection_old_families():
    p = OllamaProvider("llava:13b")
    with mock.patch(
        "requests.post",
        return_value=_resp({"details": {"families": ["llama", "clip"]}}),
    ):
        assert p.supports_vision() is True


def test_ollama_vision_cached_single_probe():
    p = OllamaProvider("gemma3:9b")
    with mock.patch("requests.post", return_value=_resp({"capabilities": ["vision"]})) as m:
        p.supports_vision()
        p.supports_vision()
        p.supports_vision()
        assert m.call_count == 1  # asked Ollama exactly once


def test_ollama_chat_counts_tokens():
    tracker = TokenTracker()
    p = OllamaProvider("gemma3:9b", tracker=tracker)
    payload = {
        "message": {"content": '{"action":"done","success":true}'},
        "prompt_eval_count": 123,
        "eval_count": 45,
    }
    with mock.patch("requests.post", return_value=_resp(payload)):
        out = p.chat(system="s", user="u")
    assert out.text.startswith('{"action"')
    assert tracker.total_tokens == 168


def test_ollama_image_to_text_only_model_raises():
    p = OllamaProvider("llama3:8b")
    p._vision = False  # already probed
    with pytest.raises(ProviderError, match="not multimodal"):
        p.chat(system="s", user="u", images=[b"png"])


@pytest.mark.parametrize("models", [[], [{"name": "llama3:8b"}]])
def test_ollama_check_connection_model_missing(models):
    p = OllamaProvider("gemma3:9b")
    tags = _resp({"models": models})
    with mock.patch("requests.get", return_value=tags), mock.patch("requests.post") as post:
        status = p.check_connection()
    post.assert_not_called()
    assert status["ok"] is False
    assert "Find local models" in status["detail"] and "ollama pull" not in status["detail"]
    if not models:
        assert "No models" in status["detail"]


@pytest.mark.parametrize("entries", [None, {}, ["bad"], [{}], [{"name": 123}]])
def test_ollama_malformed_inventory_fails_without_a_model_request(entries):
    with mock.patch("requests.get", return_value=_resp({"models": entries})), mock.patch("requests.post") as post:
        result = OllamaProvider("test").check_connection()
    assert not result["ok"] and "invalid" in result["detail"]
    post.assert_not_called()


@pytest.mark.parametrize("operation", ["chat", "vision"])
def test_ollama_missing_model_guidance_does_not_echo_server_errors(operation):
    provider = OllamaProvider("missing")
    response = _resp({"error": "private server data"}, status=404)
    with mock.patch("requests.post", return_value=response), pytest.raises(OllamaModelError) as error:
        if operation == "chat":
            provider.chat("s", "u")
        else:
            provider.supports_vision()
    assert "Find local models" in str(error.value)
    assert "private" not in str(error.value)


def test_ollama_embedding_only_models_cannot_pass_connection_check():
    provider = OllamaProvider("vector:latest")
    tags = _resp({"models": [{"name": "vector:latest"}]})
    with mock.patch("requests.get", return_value=tags), mock.patch(
        "requests.post", return_value=_resp({"capabilities": ["embedding"]})
    ):
        status = provider.check_connection()
        assert not status["ok"] and "chat model" in status["detail"]
        with pytest.raises(ProviderError, match="chat model"):
            provider.supports_vision()


def test_ollama_chat_unsupported_message_is_safe_and_actionable():
    response = _resp({"error": "private model does not support chat"}, status=400)
    with mock.patch("requests.post", return_value=response), pytest.raises(OllamaModelError) as error:
        OllamaProvider("vector").chat("s", "u")
    assert "chat model" in str(error.value) and "private" not in str(error.value)


def test_ollama_transport_error_preserves_category_without_disclosing_endpoint():
    with (
        mock.patch("requests.post", side_effect=requests.Timeout("private endpoint")),
        pytest.raises(ProviderError) as error,
    ):
        OllamaProvider("test").chat("s", "u")
    assert isinstance(error.value.__cause__, requests.Timeout)
    assert "private" not in str(error.value)


@pytest.mark.parametrize("data", [
    None, [], {}, {"error": "private detail"}, {"message": "private detail"},
    {"message": {"content": None}}, {"message": {"content": "  "}},
    {"message": {"content": ["private detail"]}},
    {"message": {"content": "OK"}, "prompt_eval_count": "private detail"},
])
def test_ollama_malformed_chat_is_a_provider_error(data):
    with mock.patch("requests.post", return_value=_resp(data)), pytest.raises(ProviderError) as error:
        OllamaProvider("test").chat("s", "u")
    assert "private" not in str(error.value)


@pytest.mark.parametrize("operation", ["chat", "vision", "inventory"])
def test_ollama_non_json_responses_are_handled(operation):
    response = _resp({})
    response.json.side_effect = ValueError("private invalid JSON")
    provider = OllamaProvider("test")
    with mock.patch("requests.get", return_value=response), mock.patch("requests.post", return_value=response):
        if operation == "inventory":
            result = provider.check_connection()
            assert not result["ok"] and "private" not in result["detail"]
        else:
            with pytest.raises(ProviderError) as error:
                if operation == "chat":
                    provider.chat("s", "u")
                else:
                    provider.supports_vision()
            assert "private" not in str(error.value)


@pytest.mark.parametrize("info", [None, [], {}, {"capabilities": "vision"}, {"details": {"families": [{}]}}])
def test_ollama_malformed_model_information_is_rejected(info):
    with mock.patch("requests.post", return_value=_resp(info)), pytest.raises(ProviderError):
        OllamaProvider("test").supports_vision()


def test_ollama_legacy_text_only_and_hybrid_models():
    with mock.patch("requests.post", return_value=_resp({"details": {"families": ["llama"]}})):
        assert not OllamaProvider("test").supports_vision()
    with mock.patch("requests.post", return_value=_resp({"capabilities": ["completion", "embedding", "vision"]})):
        assert OllamaProvider("test").supports_vision()
