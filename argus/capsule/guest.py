"""Host-side client/proxy for the Argus guest agent."""

from __future__ import annotations

import base64
import hashlib
import json
import os
import shlex
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path
from typing import BinaryIO, Callable, Optional

from argus.adapters.base import Adapter, Observation, UIElement
from argus.capsule.base import CapsuleError
from argus.capsule.files import (
    TRANSFER_CHUNK_BYTES,
    TRANSFER_MAX_FILE_BYTES,
    normalize_guest_relative_path,
    normalize_relative_path,
    workspace_path,
)


class CapsuleGuestError(CapsuleError):
    """Raised when the guest agent cannot satisfy a host request."""


class _RefuseRedirects(urllib.request.HTTPRedirectHandler):
    """A guest never sends the host elsewhere, least of all with its bearer.

    Every redirect ends as an HTTPError, before its Location is even parsed.
    """

    def http_error_302(self, req, fp, code, msg, headers):
        return None

    http_error_301 = http_error_303 = http_error_302
    http_error_307 = http_error_308 = http_error_302


def direct_guest_opener(*handlers: urllib.request.BaseHandler) -> Callable:
    """Open guest URLs on the host-only network itself, never through a web proxy.

    urllib picks up HTTP(S)_PROXY and the Windows system proxy by default. A proxy cannot
    reach a host-only Capsule address, so control would time out on any machine that has one.
    """
    return urllib.request.build_opener(
        urllib.request.ProxyHandler({}), _RefuseRedirects(), *handlers
    ).open


def _observation_from_dict(data: dict) -> Observation:
    elements = [
        UIElement(
            element_id=int(item["element_id"]),
            control_type=str(item.get("control_type", "")),
            name=str(item.get("name", "")),
            rect=tuple(item.get("rect") or (0, 0, 0, 0)),
            enabled=bool(item.get("enabled", True)),
            depth=int(item.get("depth", 0)),
        )
        for item in (data.get("elements") or [])
    ]
    screenshot = data.get("screenshot_png_b64")
    return Observation(
        window_title=str(data.get("window_title", "")),
        elements=elements,
        screenshot_png=base64.b64decode(screenshot) if screenshot else None,
        process_alive=bool(data.get("process_alive", True)),
        dialogs=[str(x) for x in (data.get("dialogs") or [])],
        error=data.get("error"),
        stdout=data.get("stdout"),
        stderr=data.get("stderr"),
        exit_code=data.get("exit_code"),
        url=data.get("url"),
        action_capabilities=data.get("action_capabilities"),
        visible_text=data.get("visible_text"),  # an older guest doesn't send it
    )


def _hash_bound_file(handle: BinaryIO, size: int, label: str) -> str:
    """Hash exactly one pinned-size view and reject growth/shrinkage."""
    digest = hashlib.sha256()
    handle.seek(0)
    remaining = int(size)
    while remaining:
        chunk = handle.read(min(1024 * 1024, remaining))
        if not chunk:
            raise CapsuleGuestError(f"staging source changed while hashing: {label}")
        digest.update(chunk)
        remaining -= len(chunk)
    if handle.read(1):
        raise CapsuleGuestError(f"staging source grew while hashing: {label}")
    return digest.hexdigest()


class GuestAgentClient:
    """Small stdlib HTTP client used by the host-side Capsule environment."""

    def __init__(
        self,
        endpoint: str,
        token: str,
        *,
        timeout_seconds: float = 15.0,
        opener: Optional[Callable] = None,
        require_target_desktop: bool = False,
    ) -> None:
        parsed = urllib.parse.urlparse(endpoint)
        if parsed.scheme not in {"http", "https"} or not parsed.hostname:
            raise CapsuleGuestError(f"invalid guest agent endpoint: {endpoint!r}")
        self.endpoint = endpoint.rstrip("/")
        self.token = token
        self.timeout_seconds = float(timeout_seconds)
        self.require_target_desktop = require_target_desktop
        self._opener = opener or direct_guest_opener()
        # Staged-path provenance remains host-side. Only paths returned by a
        # successful guest commit are eligible for automatic literal launch.
        self._staged_guest_paths: set[str] = set()

    def _request(self, method: str, path: str, payload: Optional[dict] = None) -> dict:
        body = None if payload is None else json.dumps(payload).encode("utf-8")
        headers = {"Accept": "application/json"}
        if body is not None:
            headers["Content-Type"] = "application/json"
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        request = urllib.request.Request(
            self.endpoint + path,
            data=body,
            headers=headers,
            method=method,
        )
        try:
            with self._opener(request, timeout=self.timeout_seconds) as response:
                raw = response.read()
        except urllib.error.HTTPError as exc:
            try:
                detail = exc.read().decode("utf-8", errors="replace")
            except Exception:
                detail = ""
            raise CapsuleGuestError(
                f"guest agent HTTP {exc.code}: {detail[:300] or exc.reason}"
            ) from exc
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            raise CapsuleGuestError(f"guest agent request failed: {exc}") from exc

        if not raw:
            return {}
        try:
            data = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise CapsuleGuestError("guest agent returned invalid JSON") from exc
        if not isinstance(data, dict):
            raise CapsuleGuestError("guest agent response must be a JSON object")
        if data.get("ok") is False:
            raise CapsuleGuestError(str(data.get("error") or "guest agent operation failed"))
        return data

    def health(self) -> dict:
        return self._request("GET", "/v1/health")

    def wait_until_ready(self, timeout_seconds: float) -> None:
        deadline = time.monotonic() + max(0.1, float(timeout_seconds))
        last_error = "guest agent not ready"
        while time.monotonic() < deadline:
            try:
                data = self.health()
                if data.get("ok", True) and (
                    not self.require_target_desktop or data.get("target_desktop_ready") is True
                ):
                    return
                if self.require_target_desktop:
                    last_error = "target desktop not ready"
            except CapsuleGuestError as exc:
                last_error = str(exc)
            time.sleep(0.5)
        raise CapsuleGuestError(
            f"guest agent did not become ready within {timeout_seconds:.0f}s: {last_error}"
        )

    def begin_files(self, session_id: str) -> dict:
        return self._request("POST", "/v1/files/begin", {"session_id": session_id})

    def stage_open_file(
        self,
        source_handle: BinaryIO,
        source_name: str,
        destination: str,
        *,
        expected_sha256: str = "",
    ) -> dict:
        """Upload exactly the object already opened/authorized by the environment."""
        destination = normalize_guest_relative_path(destination)
        before = os.fstat(source_handle.fileno())
        size = int(before.st_size)
        if size < 0 or size > TRANSFER_MAX_FILE_BYTES:
            raise CapsuleGuestError(
                f"staged file exceeds {TRANSFER_MAX_FILE_BYTES} byte limit: {destination}"
            )

        digest = _hash_bound_file(source_handle, size, source_name)
        after_hash = os.fstat(source_handle.fileno())
        if (
            after_hash.st_size != before.st_size
            or after_hash.st_mtime_ns != before.st_mtime_ns
            or getattr(after_hash, "st_ctime_ns", 0) != getattr(before, "st_ctime_ns", 0)
        ):
            raise CapsuleGuestError(f"staging source changed while hashing: {source_name}")

        expected = str(expected_sha256 or "").strip().lower()
        if expected and expected != digest:
            raise CapsuleGuestError(
                f"staging checksum mismatch before upload for {destination}: "
                f"expected {expected}, got {digest}"
            )

        self._request(
            "POST",
            "/v1/files/stage/begin",
            {"path": destination, "size": size, "sha256": digest},
        )

        upload_digest = hashlib.sha256()
        offset = 0
        source_handle.seek(0)
        while offset < size:
            chunk = source_handle.read(min(TRANSFER_CHUNK_BYTES, size - offset))
            if not chunk:
                raise CapsuleGuestError(
                    f"staging source changed while uploading: {source_name}"
                )
            upload_digest.update(chunk)
            self._request(
                "POST",
                "/v1/files/stage/chunk",
                {
                    "path": destination,
                    "offset": offset,
                    "data_b64": base64.b64encode(chunk).decode("ascii"),
                },
            )
            offset += len(chunk)

        if source_handle.read(1):
            raise CapsuleGuestError(f"staging source grew while uploading: {source_name}")
        after_upload = os.fstat(source_handle.fileno())
        if (
            upload_digest.hexdigest() != digest
            or after_upload.st_size != before.st_size
            or after_upload.st_mtime_ns != before.st_mtime_ns
            or getattr(after_upload, "st_ctime_ns", 0) != getattr(before, "st_ctime_ns", 0)
        ):
            raise CapsuleGuestError(f"staging source changed while uploading: {source_name}")

        data = self._request(
            "POST",
            "/v1/files/stage/commit",
            {"path": destination, "size": size, "sha256": digest},
        )
        guest_path = str(data.get("guest_path") or "").strip()
        if not guest_path:
            raise CapsuleGuestError("guest did not return the committed staged path")
        self._staged_guest_paths.add(guest_path)
        return {
            "source": source_name,
            "destination": destination,
            "size": size,
            "sha256": digest,
            "guest_path": guest_path,
        }

    def staged_literal_target(self, target: str) -> str:
        """Return the exact committed staged path represented by *target*.

        CLI staging historically quotes the committed path before handing it to
        the adapter because ordinary CLI launches are command strings. Decode
        only a single-token command and require an exact match against a path
        returned by a successful stage commit; arbitrary command strings can
        never opt themselves into literal/executable authorization.
        """
        raw = str(target or "")
        if raw in self._staged_guest_paths:
            return raw
        try:
            argv = shlex.split(raw)
        except ValueError:
            return ""
        if len(argv) == 1 and argv[0] in self._staged_guest_paths:
            return argv[0]
        return ""

    def stage_file(
        self,
        source: Path,
        destination: str,
        *,
        expected_sha256: str = "",
    ) -> dict:
        """Compatibility wrapper; production Capsule staging passes a bound handle."""
        with Path(source).open("rb") as handle:
            return self.stage_open_file(
                handle,
                str(source),
                destination,
                expected_sha256=expected_sha256,
            )

    def collect_info(self, relative: str) -> dict:
        relative = normalize_guest_relative_path(relative)
        query = urllib.parse.urlencode({"path": relative})
        data = self._request("GET", f"/v1/files/collect/info?{query}")
        size = int(data.get("size", -1))
        digest = str(data.get("sha256") or "").strip().lower()
        if size < 0 or size > TRANSFER_MAX_FILE_BYTES:
            raise CapsuleGuestError(f"guest artifact size is invalid for {relative}: {size}")
        if len(digest) != 64 or any(c not in "0123456789abcdef" for c in digest):
            raise CapsuleGuestError(f"guest artifact checksum is invalid for {relative}")
        return {"path": relative, "size": size, "sha256": digest}

    def _stream_artifact(self, relative: str, size: int, handle) -> str:
        digest = hashlib.sha256()
        offset = 0
        while offset < size:
            limit = min(TRANSFER_CHUNK_BYTES, size - offset)
            query = urllib.parse.urlencode(
                {"path": relative, "offset": offset, "limit": limit}
            )
            data = self._request("GET", f"/v1/files/collect/chunk?{query}")
            try:
                chunk = base64.b64decode(str(data.get("data_b64") or ""), validate=True)
            except Exception as exc:
                raise CapsuleGuestError(
                    f"guest returned invalid artifact data for {relative}"
                ) from exc
            if len(chunk) != limit:
                raise CapsuleGuestError(
                    f"guest artifact chunk length mismatch for {relative}: "
                    f"expected {limit}, got {len(chunk)}"
                )
            handle.write(chunk)
            digest.update(chunk)
            offset += len(chunk)
        return digest.hexdigest()

    def _verify_collected_snapshot(self, relative: str, size: int, expected: str) -> None:
        final_metadata = self.collect_info(relative)
        if (
            int(final_metadata["size"]) != size
            or str(final_metadata["sha256"]).lower() != expected
        ):
            raise CapsuleGuestError(f"artifact changed while being collected: {relative}")

    def collect_file(self, relative: str, output_root, *, info: Optional[dict] = None) -> dict:
        relative = normalize_guest_relative_path(relative)
        metadata = dict(info or self.collect_info(relative))
        size = int(metadata["size"])
        expected = str(metadata["sha256"]).lower()

        # Production POSIX collection receives PinnedArtifactTree from the
        # execution environment. Its methods create/rename/unlink through the
        # already-open parent directory FD, so a pathname replacement cannot
        # redirect bytes outside the attested output tree. Keep the lexical Path
        # path below for Windows (whose handles deny rename) and compatibility
        # callers that do not use the Capsule transaction wrapper.
        open_pinned = getattr(output_root, "open_temp_file", None)
        commit_pinned = getattr(output_root, "commit_temp", None)
        remove_pinned = getattr(output_root, "remove_temp", None)
        if os.name != "nt" and callable(open_pinned) and callable(commit_pinned):
            handle, temp_name, destination = open_pinned(relative)
            try:
                with handle:
                    actual = self._stream_artifact(relative, size, handle)
                if actual != expected:
                    raise CapsuleGuestError(
                        f"artifact checksum mismatch for {relative}: expected {expected}, got {actual}"
                    )
                self._verify_collected_snapshot(relative, size, expected)
                commit_pinned(relative, temp_name)
            except Exception:
                if callable(remove_pinned):
                    try:
                        remove_pinned(relative, temp_name)
                    except OSError:
                        pass
                raise
            return {
                "path": relative,
                "size": size,
                "sha256": expected,
                "host_path": str(destination),
            }

        output_path = Path(os.fspath(output_root))
        parent_root = output_path.parent.resolve(strict=True)
        if output_path.is_symlink():
            raise CapsuleGuestError(f"artifact output root cannot be a symlink: {output_path}")
        output_path.mkdir(parents=True, exist_ok=True)
        if output_path.is_symlink():
            raise CapsuleGuestError(f"artifact output root became a symlink: {output_path}")
        resolved_output_root = output_path.resolve(strict=True)
        try:
            resolved_output_root.relative_to(parent_root)
        except ValueError as exc:
            raise CapsuleGuestError(
                f"artifact output root escapes its run directory: {output_path}"
            ) from exc
        if resolved_output_root == parent_root:
            raise CapsuleGuestError("artifact output root cannot equal its run directory")

        destination = workspace_path(resolved_output_root, relative, must_exist=False)
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination = workspace_path(resolved_output_root, relative, must_exist=False)
        temp = destination.with_name(f".{destination.name}.argus-{uuid.uuid4().hex}.part")
        try:
            with temp.open("xb") as handle:
                actual = self._stream_artifact(relative, size, handle)
            if actual != expected:
                raise CapsuleGuestError(
                    f"artifact checksum mismatch for {relative}: expected {expected}, got {actual}"
                )
            self._verify_collected_snapshot(relative, size, expected)
            os.replace(temp, destination)
        except Exception:
            try:
                temp.unlink()
            except OSError:
                pass
            raise
        return {
            "path": relative,
            "size": size,
            "sha256": expected,
            "host_path": str(destination),
        }

    def launch(
        self,
        adapter_type: str,
        target: str,
        input_mode: str,
        *,
        literal_target: bool = False,
    ) -> dict:
        return self._request(
            "POST",
            "/v1/session/start",
            {
                "adapter_type": adapter_type,
                "target": target,
                "input_mode": input_mode,
                "literal_target": bool(literal_target),
            },
        )

    def observe(self, include_screenshot: bool = True) -> Observation:
        query = "1" if include_screenshot else "0"
        data = self._request("GET", f"/v1/observe?include_screenshot={query}")
        return _observation_from_dict(data["observation"])

    def act(self, action: dict) -> str:
        data = self._request("POST", "/v1/act", {"action": action})
        return str(data.get("note", ""))

    def close_session(self) -> None:
        self._request("POST", "/v1/session/close", {})


class GuestAdapterProxy(Adapter):
    """Adapter-compatible proxy whose real implementation lives in the guest."""

    def __init__(self, client: GuestAgentClient, adapter_type: str, input_mode: str) -> None:
        self.client = client
        self.type_name = adapter_type
        self.input_mode = input_mode
        self._capabilities: Optional[dict] = None

    def _store_launch_capabilities(self, data: dict) -> None:
        capabilities = data.get("capabilities")
        if not isinstance(capabilities, dict):
            raise CapsuleGuestError("guest agent did not return adapter capabilities")
        self._capabilities = capabilities

    def launch(self, target: str) -> None:
        resolver = getattr(self.client, "staged_literal_target", None)
        literal_target = resolver(target) if callable(resolver) else ""
        if literal_target:
            data = self.client.launch(
                self.type_name,
                literal_target,
                self.input_mode,
                literal_target=True,
            )
        else:
            data = self.client.launch(self.type_name, target, self.input_mode)
        self._store_launch_capabilities(data)

    def launch_literal(self, target: str) -> None:
        data = self.client.launch(
            self.type_name,
            target,
            self.input_mode,
            literal_target=True,
        )
        self._store_launch_capabilities(data)

    def observe(self, include_screenshot: bool = True) -> Observation:
        obs = self.client.observe(include_screenshot=include_screenshot)
        # Newer guest observations carry the current capabilities, including
        # changes when an interactive process exits. Older guests omit them.
        if isinstance(obs.action_capabilities, dict) and isinstance(
            obs.action_capabilities.get("actions"), dict
        ):
            self._capabilities = obs.action_capabilities
        obs.action_capabilities = self.capabilities()
        return obs

    def capabilities(self) -> dict:
        if self._capabilities is None:
            return {
                "actions": {"wait": {}, "done": {}},
                "notes": ["Guest target has not been launched yet."],
            }
        return self._capabilities

    def validate_action(self, action: dict) -> None:
        return None

    def act(self, action: dict) -> str:
        return self.client.act(action)

    def close(self) -> None:
        self.client.close_session()
        self._capabilities = None
