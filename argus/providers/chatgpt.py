"""OpenAI's public-client sign-in and ChatGPT plan API for local desktop projects.

https://developers.openai.com/siwc/token-sharing-open-source/sign-in
The browser handles consent. Only opaque account handles cross the GUI bridge.
"""
from __future__ import annotations

import base64
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import secrets
import threading
import time
from urllib.parse import parse_qs, urlencode, urlsplit
import uuid
import webbrowser

from filelock import FileLock
import jwt
import requests

from argus.providers.base import LLMProvider, LLMResponse, ProviderError, ProviderHTTPError
from argus.secrets import ArgusSecretStore, SecretStoreError, default_secret_dir
from argus.tokens import Usage

AUTH = "https://auth.openai.com"
RESOURCE = "https://api.openai.com/v1"
TOKEN = AUTH + "/api/accounts/oauth/token"
ENTRY = "dynamic_agent_client"
SCOPES = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct"
USAGE = "https://chatgpt.com/settings/usage"
_REF = "secret://argus/desktop/plan-sessions"


class PlanError(ProviderError):
    """An actionable failure containing no service response, token or callback URL."""


def _request(method, url, **options):
    try:
        # Avoid implicit .netrc credentials and proxy forwarding for bearer requests.
        with requests.Session() as session:
            session.trust_env = False
            return session.request(method, url, **options)
    except requests.RequestException:
        raise PlanError("Could not reach OpenAI. Check your connection and retry.") from None


def _check(status):
    if status == 429:
        raise PlanError("ChatGPT usage limit reached. Open Manage usage in Model settings.")
    if status in {401, 403}:
        raise PlanError("Open Model settings and reconnect your ChatGPT plan.")
    if status != 200:
        raise ProviderHTTPError(status)


def _json(method, url, **kw):
    response = _request(method, url, timeout=20, allow_redirects=False, **kw)
    try:
        if url == TOKEN and response.status_code == 400:
            raise PlanError("The sign-in grant expired or was declined. Please sign in again.")
        _check(response.status_code)
        data = response.json()
        if not isinstance(data, dict):
            raise ValueError
        return data
    except ValueError:
        raise PlanError("OpenAI returned an unreadable response.") from None
    finally:
        response.close()


def _identity(token, client, nonce):
    try:
        header = jwt.get_unverified_header(token)
        keys = _json("GET", AUTH + "/.well-known/jwks.json")["keys"]
        key = next(k for k in keys if k.get("kid") == header["kid"] and k.get("use", "sig") == "sig")
        alg = header["alg"]
        if alg not in ("RS256", "ES256") or key.get("alg", alg) != alg:
            raise ValueError
        claims = jwt.decode(token, jwt.PyJWK.from_dict(key, algorithm=alg).key, algorithms=[alg],
                            issuer=AUTH, audience=client, options={"require": ["exp", "iss", "aud", "nonce", "sub"]})
        if (not secrets.compare_digest(claims["nonce"], nonce) or not claims["sub"]
                or claims.get("azp", client) != client):
            raise ValueError
        return claims
    except (jwt.PyJWTError, StopIteration, AttributeError, KeyError, TypeError, ValueError):
        raise PlanError("Could not verify the ChatGPT identity. Sign in again.") from None


def await_authorization(url, cancel):
    """Bind before launching the system browser. Never log requests or reflect callback data."""
    expected = parse_qs(urlsplit(url).query)["state"][0]
    result = {}

    class Callback(BaseHTTPRequestHandler):
        # A browser may speculatively open a connection before sending a GET.
        # Bound idle reads so cancellation and the sign-in deadline still work.
        timeout = 2

        def log_message(self, *args):
            pass

        def do_GET(self):
            try:
                target = urlsplit(self.path)
                params = parse_qs(target.query, max_num_fields=16)
                valid = (self.headers.get("Host") == host and target.path == "/auth/callback"
                         and not target.netloc and all(len(v) == 1 for v in params.values())
                         and secrets.compare_digest(params["state"][0], expected))
            except (KeyError, ValueError, TypeError):
                valid = False
            if valid:
                result.update({k: v[0] for k, v in params.items() if k in {"state", "error", "code", "client_id"}})
                result["redirect_uri"] = callback
            self.send_response(200 if valid else 400)
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Referrer-Policy", "no-referrer")
            self.end_headers()
            self.wfile.write(b"Return to Argus to finish connecting." if valid else b"Invalid sign-in callback.")

    class LoopbackServer(HTTPServer):
        allow_reuse_address = False

        def handle_error(self, request, client_address):
            # A closed browser tab must not generate a callback traceback.
            pass

    with LoopbackServer(("127.0.0.1", 0), Callback) as listener:
        listener.timeout = 0.3
        host = f"127.0.0.1:{listener.server_port}"
        callback = f"http://{host}/auth/callback"
        if not webbrowser.open(url + "&" + urlencode({"redirect_uri": callback})):
            raise PlanError("Argus could not open the default browser.")
        end = time.monotonic() + 180
        while not result and not cancel.is_set() and time.monotonic() < end:
            listener.handle_request()
    if not result or cancel.is_set():
        raise PlanError("ChatGPT sign-in was cancelled or timed out.")
    return result


def _tokens(data, previous=None):
    previous = previous or {}
    scopes = str(data.get("scope", previous.get("scope", ""))).split()
    if not {"resource.invoke", "chatgpt.tokens.use.direct"}.issubset(scopes):
        raise PlanError("ChatGPT plan use was not authorized. Choose an eligible account and allow plan usage.")
    try:
        access = data["access_token"]
        refresh = data.get("refresh_token", previous.get("refresh_token"))
        lifetime = int(data["expires_in"])
        if not all(isinstance(v, str) and v for v in (access, refresh)) or not 0 < lifetime < 2**31:
            raise ValueError
    except (ValueError, TypeError, KeyError):
        raise PlanError("The session was incomplete. Sign in again.") from None
    return {"access_token": access, "refresh_token": refresh, "expires": time.time() + lifetime,
            "scope": " ".join(scopes), "id_token": data.get("id_token", previous.get("id_token"))}


def _project_key(project):
    return hashlib.sha256(os.path.normcase(str(Path(project).resolve())).encode()).hexdigest()


class Accounts:
    """One protected database per OS user, separate from project API-key references."""

    def __init__(self, store=None):
        self.store = store or ArgusSecretStore(default_secret_dir() / "ChatGPT")

    @contextmanager
    def _state(self):
        try:
            self.store._prepare_dir()
            # Serialize rotating refresh tokens across both windows and processes.
            with FileLock(str(self.store.root / "sessions.lock"), timeout=30):
                before = self.store.get(_REF) if _REF in self.store.list_refs() else ""
                db = json.loads(before) if before else {
                    "host": uuid.uuid4().urn, "accounts": {}, "projects": {}, "welcomed": False}
                yield db
                after = json.dumps(db)
                if before != after:
                    self.store.set(_REF, after)
        except (SecretStoreError, OSError, ValueError):
            raise PlanError("Could not access the protected ChatGPT account store.") from None

    def profiles(self):
        with self._state() as db:
            return [{"id": key, "label": f"{a['label']} · {key[:6]}", "connected": bool(a.get("tokens"))}
                    for key, a in db["accounts"].items()]

    def welcome(self):
        with self._state() as db:
            first = not db["welcomed"]
            db["welcomed"] = True
            return first

    def login(self, account="", cancel=None):
        cancel = cancel or threading.Event()
        with self._state() as db:
            old = db["accounts"].get(account)
            if account and not old:
                raise PlanError("Select a saved ChatGPT account.")
            host = db["host"]
        verifier, nonce, state = (secrets.token_urlsafe(48) for _ in range(3))
        challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
        params = dict(client_id=old["client"] if old else ENTRY, ext_agent_host_id=host, response_type="code",
                      scope=SCOPES, resource=RESOURCE, state=state, nonce=nonce, code_challenge=challenge,
                      code_challenge_method="S256")
        if not old:
            params["agent_name_hint"] = "Argus"
        elif old.get("tokens", {}).get("id_token"):
            params["id_token_hint"] = old["tokens"]["id_token"]
        reply = await_authorization(AUTH + "/api/accounts/authorize?" + urlencode(params), cancel)
        if cancel.is_set() or reply.get("state") != state or "error" in reply or not reply.get("code"):
            raise PlanError("ChatGPT sign-in was declined or cancelled. No account was changed.")
        client = reply.get("client_id", old["client"] if old else "")
        if not client or client == ENTRY or (old and old["client"] != client):
            raise PlanError("The ChatGPT registration did not match. Sign in again.")
        data = _json("POST", TOKEN, data=dict(grant_type="authorization_code", client_id=client, code=reply["code"],
                     code_verifier=verifier, redirect_uri=reply["redirect_uri"], resource=RESOURCE))
        claims = _identity(data.get("id_token", ""), client, nonce)
        tokens = _tokens(data)
        with self._state() as db:
            if cancel.is_set() or (old and (old["sub"] != claims["sub"] or db["accounts"].get(account) != old)):
                raise PlanError("Account changed during sign-in. Try again.")
            if not old and any(a["client"] == client for a in db["accounts"].values()):
                raise PlanError("This registration is already saved. Choose it and reconnect.")
            key = account or uuid.uuid4().hex
            db["accounts"][key] = dict(client=client, sub=claims["sub"],
                                       label=claims.get("email") or "ChatGPT", tokens=tokens)
            return key

    def access(self, key):
        with self._state() as db:
            account = db["accounts"].get(key, {})
            tokens = account.get("tokens")
            if not tokens:
                raise PlanError("Sign in with ChatGPT in Model settings.")
            if tokens["expires"] < time.time() + 90:
                data = _json("POST", TOKEN, data=dict(grant_type="refresh_token", client_id=account["client"],
                             refresh_token=tokens["refresh_token"], resource=RESOURCE))
                tokens = account["tokens"] = _tokens(data, tokens)
            return tokens["access_token"]

    def models(self, key):
        data = _json("GET", RESOURCE + "/models", headers={"Authorization": "Bearer " + self.access(key)})
        if not isinstance(data.get("models"), list):
            raise PlanError("Could not read the ChatGPT model list. Reconnect this account and try again.")
        return [{"id": r["slug"], "label": r.get("display_name") or r["slug"]}
                for r in data.get("models", []) if isinstance(r, dict) and r.get("visibility") == "list"
                and isinstance(r.get("slug"), str) and r["slug"]]

    def bind(self, project, key, model, binding):
        with self._state() as db:
            if not db["accounts"].get(key, {}).get("tokens"):
                raise PlanError("Sign in before selecting this account.")
            db["projects"][_project_key(project)] = {"id": binding, "account": key, "model": model}

    def selected(self, project, binding, model):
        with self._state() as db:
            selected = db["projects"].get(_project_key(project), {})
            if selected.get("id") == binding and selected.get("model") == model:
                return selected.get("account", "")
            return ""

    def logout(self, key):
        with self._state() as db:
            account = db["accounts"].get(key, {})
            tokens = account.pop("tokens", None)
            if not tokens:
                return True
            for wait in (0, 0.6):
                time.sleep(wait)
                try:
                    endpoint = _json("GET", AUTH + "/.well-known/openid-configuration")["revocation_endpoint"]
                    if not endpoint.startswith(AUTH + "/"):
                        break
                    result = _request("POST", endpoint, data=dict(token=tokens["refresh_token"],
                                      client_id=account["client"], token_type_hint="refresh_token"),
                                      allow_redirects=False, timeout=8)
                    result.close()
                    if result.status_code < 500:
                        return result.status_code == 200
                except (ProviderError, KeyError, TypeError, AttributeError):
                    continue
            return False


class ChatGPTProvider(LLMProvider):
    type_name = "chatgpt"

    def __init__(self, model, account, tracker=None):
        super().__init__(model, tracker=tracker)
        self.account = account
        self.timeout = 90
        if not account:
            raise PlanError("Choose your ChatGPT account and save a model for this project in Settings.")

    def chat(self, system, user, images=None):
        content = [{"type": "input_text", "text": user}]
        for image in images or ():
            content.append({"type": "input_image", "image_url": "data:image/png;base64," +
                            base64.b64encode(image).decode("ascii")})
        payload = {"model": self.model, "instructions": system, "store": False, "stream": True,
                   "input": [{"role": "user", "content": content}]}
        response = _request("POST", RESOURCE + "/responses", allow_redirects=False, timeout=self.timeout,
                            headers={"Authorization": "Bearer " + Accounts().access(self.account)},
                            json=payload, stream=True)
        fragments = []
        try:
            _check(response.status_code)
            for line in response.iter_lines():
                if not line.startswith(b"data:"):
                    continue
                part = line[5:].strip()
                if part == b"[DONE]":
                    break
                event = json.loads(part)
                kind = event.get("type")
                if kind == "response.output_text.delta":
                    fragments.append(event["delta"])
                elif kind == "response.completed":
                    stats = event["response"].get("usage") or {}
                    usage = Usage(int(stats.get("input_tokens", 0)), int(stats.get("output_tokens", 0)))
                    self._record(usage)
                    return LLMResponse("".join(fragments), usage)
                elif kind in ("error", "response.failed", "response.incomplete"):
                    failure = (event.get("response") or {}).get("error") or event.get("error") or {}
                    code = failure.get("code") or event.get("code")
                    if code in ("usage_limit_reached", "rate_limit_exceeded", "insufficient_quota"):
                        _check(429)
                    if code in ("invalid_image", "invalid_image_format", "invalid_base64_image",
                                "image_too_small", "image_too_large", "image_parse_error"):
                        raise PlanError("ChatGPT rejected the supplied image. Check image support in Model settings.")
                    if code in ("invalid_api_key", "unauthorized", "token_expired"):
                        _check(401)
                    if code == "model_not_found":
                        raise PlanError("ChatGPT could not find this model. Choose an available model in Settings.")
                    break
        except (requests.RequestException, KeyError, AttributeError, TypeError, ValueError):
            raise PlanError("ChatGPT returned an incomplete response. Retry the request.") from None
        finally:
            response.close()
        raise PlanError("ChatGPT stopped before the response completed.")

    def _detect_vision(self):
        from argus.providers.openai_provider import _PROBE_PNG
        try:
            self.chat("Check image support.", "Reply OK.", [_PROBE_PNG])
            return True
        except ProviderHTTPError as error:
            if error.status in (400, 415, 422):
                return False
            raise

    def check_connection(self):
        try:
            models = Accounts().models(self.account)
            return {"ok": any(m["id"] == self.model for m in models), "detail": "ChatGPT plan model catalog"}
        except ProviderError as exc:
            return {"ok": False, "detail": str(exc)}
