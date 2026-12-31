"""ChatGPT plan integration using isolated accounts and simulated OpenAI services."""
import json
import threading
import time
from urllib.parse import parse_qs, urlsplit

import jwt
import pytest
import requests
from cryptography.hazmat.primitives.asymmetric import rsa

from argus.providers import chatgpt as plan
from argus.secrets import ArgusSecretStore


class Reply:
    status_code = 200

    def __init__(self, data):
        self.data = data

    def json(self):
        return self.data

    def iter_lines(self):
        for event in self.data:
            yield b"data: " + json.dumps(event).encode()

    def close(self):
        pass


@pytest.fixture
def account(tmp_path, monkeypatch):
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    jwk = json.loads(jwt.algorithms.RSAAlgorithm.to_jwk(key.public_key()))
    store = ArgusSecretStore(tmp_path / "accounts")
    accounts = plan.Accounts(store)
    monkeypatch.setattr(plan, "Accounts", lambda: accounts)
    state = {"posts": [], "attempts": [], "events": [], "subject": "person"}

    def authorize(url):
        args = {k: v[0] for k, v in parse_qs(urlsplit(url).query).items()}
        state["attempts"].append(args)
        assert args["code_challenge_method"] == "S256"
        assert args["redirect_uri"].startswith("http://127.0.0.1:")
        assert args["resource"] == "https://api.openai.com/v1"
        assert "chatgpt.tokens.use.direct" in args["scope"]
        def complete():
            with requests.Session() as session:
                session.trust_env = False
                invalid = session.get(args["redirect_uri"], params={"code": "wrong", "state": "unused"}, timeout=5)
                assert invalid.status_code == 400
                response = session.get(args["redirect_uri"], params={
                    "code": "once", "state": args["state"], "client_id": "oaiapp_argus"}, timeout=5)
                assert response.status_code == 200
        threading.Thread(target=complete, daemon=True).start()
        return True

    monkeypatch.setattr(plan.webbrowser, "open", authorize)

    def request(method, url, **kw):
        assert kw["allow_redirects"] is False
        if url.endswith("jwks.json"):
            return Reply({"keys": [dict(jwk, kid="test", alg="RS256")]})
        if url.endswith("openid-configuration"):
            return Reply({"revocation_endpoint": "https://auth.openai.com/revoke"})
        if url.endswith("/models"):
            return Reply({"models": [{"slug": "hidden"}, {"slug": "allowed", "display_name": "Visible", "visibility": "list"}]})
        state["posts"].append((url, kw))
        if url.endswith("/revoke"):
            return Reply({})
        if url.endswith("/token"):
            args = state["attempts"][-1]
            assert kw["data"]["client_id"] == "oaiapp_argus"
            if kw["data"]["grant_type"] == "refresh_token":
                assert kw["data"]["refresh_token"] == "rotate-me"
                return Reply({"access_token": "fresh", "refresh_token": "rotated", "expires_in": 3600})
            claims = {"iss": "https://auth.openai.com", "aud": "oaiapp_argus",
                      "exp": int(time.time()) + 300, "sub": state["subject"], "email": "test@example.invalid",
                      "nonce": state.get("nonce", args["nonce"])}
            token = jwt.encode(claims, key, algorithm="RS256", headers={"kid": "test"})
            return Reply({"id_token": token, "access_token": "access-private", "refresh_token": "rotate-me",
                          "expires_in": state.get("expiry", 3600), "scope": state.get("scopes", args["scope"])})
        assert url == "https://api.openai.com/v1/responses"
        return Reply(state["events"])

    monkeypatch.setattr(plan, "_request", request)
    return accounts, state


def test_sign_in_scope_nonce_and_identity_must_match(account):
    accounts, state = account
    state["scopes"] = "openid profile email"
    with pytest.raises(plan.PlanError):
        accounts.login()
    state.pop("scopes")
    state["nonce"] = "unrelated"
    with pytest.raises(plan.PlanError):
        accounts.login()
    assert not accounts.profiles()
    state.pop("nonce")
    key = accounts.login()
    state["subject"] = "different"
    with pytest.raises(plan.PlanError):
        accounts.login(key)
    assert state["attempts"][-1]["client_id"] == "oaiapp_argus"
    assert "agent_name_hint" not in state["attempts"][-1]
    assert state["attempts"][0]["agent_name_hint"] == "Argus"
    assert state["attempts"][0]["client_id"] == "dynamic_agent_client"
    assert len({a["ext_agent_host_id"] for a in state["attempts"]}) == 1
    assert len({a["code_challenge"] for a in state["attempts"]}) == len(state["attempts"])
    assert accounts.access(key) == "access-private"


def test_roam_vision_check_sends_decodable_png_and_counts_completion(account):
    import base64
    import io

    from PIL import Image

    accounts, state = account
    provider = plan.ChatGPTProvider("allowed", account=accounts.login())
    state["events"] = [{"type": "response.output_text.delta", "delta": "OK"},
                       {"type": "response.completed", "response": {"usage": {"output_tokens": 1}}}]
    assert provider.supports_vision()
    image = state["posts"][-1][1]["json"]["input"][0]["content"][-1]["image_url"]
    payload = base64.b64decode(image.removeprefix("data:image/png;base64,"), validate=True)
    with Image.open(io.BytesIO(payload)) as png:
        png.verify()
    with Image.open(io.BytesIO(payload)) as png:
        png.load()
    assert provider.tracker.snapshot()["total_tokens"] == 1


def test_chatgpt_image_stream_error_keeps_the_reason_private(account):
    accounts, state = account
    provider = plan.ChatGPTProvider("allowed", account=accounts.login())
    state["events"] = [{"type": "response.failed", "response": {
        "error": {"code": "invalid_image", "message": "private server output"}}}]
    with pytest.raises(plan.PlanError, match="image") as exc:
        provider.supports_vision()
    assert "private server output" not in str(exc.value)


def test_plan_refresh_model_filter_stream_and_signout(account):
    accounts, state = account
    state["expiry"] = 1
    key = accounts.login()
    assert accounts.models(key) == [{"id": "allowed", "label": "Visible"}]
    assert accounts.access(key) == "fresh"
    assert "fresh" not in json.dumps(accounts.profiles())
    provider = plan.ChatGPTProvider("allowed", account=key)
    state["events"] = [{"type": "response.output_text.delta", "delta": "partial"}]
    with pytest.raises(plan.PlanError):
        provider.chat("system", "test")
    state["events"].append({"type": "response.completed", "response": {
        "usage": {"input_tokens": 4, "output_tokens": 7}}})
    result = provider.chat("system", "test", [b"picture"])
    assert result.text == "partial" and result.usage.total_tokens == 11
    call = state["posts"][-1][1]
    assert call["headers"]["Authorization"] == "Bearer fresh"
    assert call["json"]["store"] is False and call["json"]["stream"] is True
    assert "input_image" in json.dumps(call["json"])
    assert accounts.logout(key)
    assert state["posts"][-1][1]["data"]["token"] == "rotated"
    assert not accounts.profiles()[0]["connected"]
    with pytest.raises(plan.PlanError):
        provider.chat("system", "test")


def test_plan_selection_is_local_and_project_scoped(account, tmp_path, monkeypatch):
    from argus.config import load_config
    from argus.gui.app import ArgusAPI

    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    monkeypatch.delenv("ARGUS_PROVIDER", raising=False)
    monkeypatch.delenv("ARGUS_MODEL", raising=False)
    monkeypatch.setenv("ARGUS_API_KEY", "api-key-must-not-leak")
    monkeypatch.setenv("ARGUS_BASE_URL", "https://remote.invalid")
    root = tmp_path / "example"
    root.mkdir()
    api = ArgusAPI(root)
    api.init_project()
    response = api.chatgpt_login()
    assert response["ok"], response
    profile = response["account"]
    assert api.chatgpt_profiles()["accounts"][0]["id"] == profile
    assert api.chatgpt_models(profile)["models"] == [{"id": "allowed", "label": "Visible"}]
    original = api.desktop_settings()
    values = dict(provider="chatgpt", account=profile, model="hidden", use_by_default=True)
    assert not api.save_desktop_settings("model", original["revision"], values)["ok"]
    saved = api.save_desktop_settings("model", original["revision"], {**values, "model": "allowed"})
    assert saved["ok"], saved
    cfg = load_config(root)
    assert api.chatgpt_profiles()["selected"] == profile
    assert cfg.provider.type == "chatgpt" and not cfg.provider.api_key and not cfg.provider.base_url
    assert cfg.make_provider().type_name == "chatgpt"
    path = root / ".argus" / "config.yaml"
    for private in ("access-private", "rotate-me", "oaiapp_argus", "test@example.invalid", "api-key-must-not-leak"):
        assert private not in path.read_text()
        assert private not in json.dumps(saved)
    other = tmp_path / "other"
    (other / ".argus").mkdir(parents=True)
    (other / ".argus" / "config.yaml").write_bytes(path.read_bytes())
    with pytest.raises(plan.PlanError):
        load_config(other).make_provider()
    assert api.chatgpt_logout(profile)["ok"]
    assert not api.app_info()["model_credential_ready"]
