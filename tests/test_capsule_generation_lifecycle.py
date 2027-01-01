from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from pathlib import Path
import threading
import time

import pytest

from argus.capsule.base import (
    CapsuleCleanupError,
    CapsuleError,
    CapsuleHandle,
    CapsuleProvider,
    CapsuleProviderCapabilities,
    CapsuleRequest,
    CapsuleSettings,
    FailureCapsule,
)
from argus.capsule.control import CapsuleControlRegistry, CapsuleLifecycleState
from argus.execution.base import ExecutionEnvironmentError
from argus.execution.secure_capsule import SecureCapsuleExecutionEnvironment


_CURRENT_PROVIDER = [None]


class LifecycleProvider(CapsuleProvider):
    provider_name = "hyperv"
    provider_capabilities = CapsuleProviderCapabilities(
        protected_bootstrap_media=True,
        provider="hyperv",
        host_platforms=("windows", "linux", "macos"),
        guest_os=("windows",),
        secure_transport=True,
        network_isolation=True,
        explicit_transfers=True,
        failure_retention=True,
        egress_allowlist=True,
    )

    def __init__(self, root: Path):
        self.root = root
        self.resource_id = "hyperv-uuid:12345678-1234-5678-1234-567812345678"
        self.disk_id = "file-v1:1:2:path-sha256-" + "d" * 64
        self.attached: list[Path] = []
        self.detached: list[Path] = []
        self.starts: list[CapsuleRequest] = []
        self.stops = 0
        self.destroyed = 0
        self.quarantined = 0
        self.block_reconnect_attach = False
        self.first_reconnect_attached = threading.Event()
        self.release_first_reconnect = threading.Event()
        self.reconnect_attach_entries: list[int] = []

    def create(self, request: CapsuleRequest) -> CapsuleHandle:
        raise AssertionError("provisioned Capsules must not use legacy create()")

    def create_stopped(self, request: CapsuleRequest) -> CapsuleHandle:
        self.root.mkdir(parents=True, exist_ok=True)
        (self.root / "session.vhdx").write_bytes(b"mutable")
        return CapsuleHandle(
            session_id=request.session_id,
            provider=self.provider_name,
            vm_name="Argus-stable",
            root_dir=str(self.root),
            address="",
            guest_port=request.settings.guest_port,
            transport="https",
            guest_os="windows",
            architecture="x86_64",
            capsule_id=request.capsule_id,
            execution_mode=request.execution_mode,
            provider_resource_identity=self.resource_id,
            mutable_disk_identity=self.disk_id,
        )

    def attach_bootstrap(self, handle: CapsuleHandle, media: Path) -> None:
        assert media.is_file()
        self.attached.append(Path(media))
        if handle.control_generation >= 2:
            self.reconnect_attach_entries.append(handle.control_generation)
            if (
                self.block_reconnect_attach
                and len(self.reconnect_attach_entries) == 1
            ):
                self.first_reconnect_attached.set()
                if not self.release_first_reconnect.wait(timeout=3):
                    raise RuntimeError("concurrent reconnect test release timed out")

    def detach_bootstrap(self, handle: CapsuleHandle, media: Path) -> None:
        self.detached.append(Path(media))

    def start_existing(
        self,
        handle: CapsuleHandle,
        request: CapsuleRequest,
    ) -> CapsuleHandle:
        self.starts.append(request)
        return replace(
            handle,
            session_id=request.session_id,
            control_generation=request.control_generation,
            execution_mode=request.execution_mode,
            address="10.0.0.8",
        )

    def stop_existing(self, handle: CapsuleHandle) -> None:
        self.stops += 1

    def quarantine(self, handle: CapsuleHandle) -> None:
        self.quarantined += 1
        self.stop_existing(handle)

    def inspect_ownership(self, handle: CapsuleHandle) -> tuple[str, str]:
        return self.resource_id, self.disk_id

    def retain_failure(self, handle: CapsuleHandle, reason: str) -> FailureCapsule:
        return FailureCapsule(
            failure_id=handle.capsule_id,
            session_id=handle.session_id,
            provider=handle.provider,
            vm_name=handle.vm_name,
            root_dir=handle.root_dir,
            reason=reason,
            retained_at="2026-10-01T00:00:00+00:00",
            vm_state="Off",
            capsule_id=handle.capsule_id,
            failed_generation=handle.control_generation,
            execution_mode=handle.execution_mode,
            provider_resource_identity=handle.provider_resource_identity,
            mutable_disk_identity=handle.mutable_disk_identity,
        )

    def destroy(self, handle: CapsuleHandle) -> None:
        self.destroyed += 1


class LifecycleClient:
    fail_first_generation = False
    lose_after_guest_commit = False
    guest_highwater = 0
    created = []

    def __init__(self, endpoint, token, **kwargs):
        self.endpoint = endpoint
        self.token = token
        self.kwargs = kwargs
        self.request = None
        LifecycleClient.created.append(self)

    def wait_until_ready(self, timeout_seconds):
        provider = _CURRENT_PROVIDER[0]
        self.request = provider.starts[-1]
        if self.request.control_generation <= LifecycleClient.guest_highwater:
            raise RuntimeError("stale generation reached guest")
        if (
            LifecycleClient.fail_first_generation
            and self.request.control_generation == 1
        ):
            raise RuntimeError("generation-1 acknowledgement lost")

    def health(self):
        return {
            "ok": True,
            "secure": True,
            "capsule_id": self.request.capsule_id,
            "control_generation": self.request.control_generation,
            "execution_mode": self.request.execution_mode,
            "runtime_identity": self.request.settings.guest_runtime_identity,
        }

    def rotate_session_token(self, session_id, token, **kwargs):
        assert kwargs["capsule_id"] == self.request.capsule_id
        assert kwargs["control_generation"] == self.request.control_generation
        assert kwargs["execution_mode"] == self.request.execution_mode
        generation = self.request.control_generation
        LifecycleClient.guest_highwater = generation
        if (
            LifecycleClient.lose_after_guest_commit
            and generation == 1
        ):
            raise RuntimeError(
                "guest committed generation 1 but host lost acknowledgement"
            )
        self.token = token

    def close_session(self):
        return None


def _settings(tmp_path: Path, **overrides) -> CapsuleSettings:
    image = tmp_path / "golden.vhdx"
    image.write_bytes(b"immutable")
    values = dict(
        image=str(image),
        vm_root=str(tmp_path / "vm"),
        control_root=str(tmp_path / "control"),
        switch_name="Argus Internal",
        guest_transport="https",
        environment_id="env-sha256-" + "a" * 64,
        base_image_sha256="b" * 64,
        guest_runtime_identity="runtime-sha256-" + "c" * 64,
        retain_on_failure=True,
    )
    values.update(overrides)
    return CapsuleSettings(**values)


def _environment(tmp_path: Path, **overrides):
    provider = LifecycleProvider(tmp_path / "vm" / "stable")
    _CURRENT_PROVIDER[0] = provider
    LifecycleClient.created.clear()
    LifecycleClient.fail_first_generation = False
    LifecycleClient.lose_after_guest_commit = False
    LifecycleClient.guest_highwater = 0
    env = SecureCapsuleExecutionEnvironment(
        "cli",
        _settings(tmp_path, **overrides),
        provider=provider,
        client_factory=LifecycleClient,
        session_id="initial-session",
    )
    return env, provider


def test_provisioned_prepare_uses_reserved_generation_and_pinned_tls(
    tmp_path: Path,
) -> None:
    env, provider = _environment(tmp_path)
    env.prepare()

    assert provider.starts[0].control_generation == 1
    assert provider.attached and provider.detached
    assert provider.attached[0] == provider.detached[0]
    client = LifecycleClient.created[-1]
    assert client.kwargs["pinned_cert_sha256"]
    assert "ca_cert_path" not in client.kwargs
    record = CapsuleControlRegistry(
        env.settings.resolved_control_root
    ).load(env._capsule_id)
    assert record.highest_reserved_generation == 1
    assert record.last_committed_generation_known_by_host == 1
    assert record.lifecycle_state == CapsuleLifecycleState.ACTIVE.value
    assert record.provider_resource_identity == provider.resource_id
    assert record.mutable_disk_identity == provider.disk_id
    assert record.created_at and record.updated_at
    env.close()
    assert provider.destroyed == 1


def test_unprotected_bootstrap_media_is_rejected_before_provider_allocation(tmp_path):
    env, provider = _environment(tmp_path)
    provider.provider_capabilities = replace(provider.provider_capabilities, protected_bootstrap_media=False)
    with pytest.raises(ExecutionEnvironmentError, match="protect secret-bearing bootstrap media"):
        env.prepare()
    assert not provider.root.exists()
    assert not provider.attached


def test_custom_provisioned_port_is_rejected_before_provider_allocation(tmp_path):
    env, provider = _environment(tmp_path, guest_port=9443)
    with pytest.raises(ExecutionEnvironmentError, match="guest_port=8765"):
        env.prepare()
    assert not provider.root.exists()
    assert not provider.attached


def test_generation_uses_provider_storage_and_cleans_it(tmp_path, monkeypatch):
    env, provider = _environment(tmp_path)
    media_dir = tmp_path / "provider-storage" / "bootstrap-media"

    def directory(handle, settings):
        assert handle.capsule_id
        assert settings.environment_id == env.settings.environment_id
        media_dir.mkdir(parents=True, exist_ok=True)
        return media_dir

    monkeypatch.setattr(provider, "bootstrap_media_directory", directory)
    env.prepare()
    assert provider.attached[0].parent == media_dir
    assert provider.detached[0] == provider.attached[0]
    assert not list(media_dir.iterdir())
    assert not list((env.settings.resolved_control_root / "bootstrap-attempts").iterdir())
    env.close()


def test_uncertain_first_generation_is_abandoned_not_reused(
    tmp_path: Path,
) -> None:
    env, provider = _environment(tmp_path)
    LifecycleClient.fail_first_generation = True
    env.prepare()
    assert [r.control_generation for r in provider.starts] == [1, 2]
    record = CapsuleControlRegistry(
        env.settings.resolved_control_root
    ).load(env._capsule_id)
    assert record.highest_reserved_generation == 2
    assert record.last_committed_generation_known_by_host == 2
    assert provider.stops >= 1
    env.close()


def test_uncertain_provider_cleanup_preserves_media_for_recovery(tmp_path, monkeypatch):
    env, provider = _environment(tmp_path)

    def uncertain(*args):
        raise RuntimeError("provider detachment is uncertain")

    monkeypatch.setattr(provider, "detach_bootstrap", uncertain)
    monkeypatch.setattr(provider, "destroy", uncertain)
    with pytest.raises(ExecutionEnvironmentError, match="destroy is uncertain") as error:
        env.prepare()
    assert isinstance(error.value, CapsuleCleanupError)
    assert provider.attached[0].exists()
    assert list((env.settings.resolved_control_root / "bootstrap-attempts").iterdir())
    record = CapsuleControlRegistry(env.settings.resolved_control_root).load(env._capsule_id)
    assert record.lifecycle_state == CapsuleLifecycleState.RECOVERY_REQUIRED.value


def test_failed_media_rendering_destroys_secrets_and_abandons_generation(tmp_path, monkeypatch):
    env, provider = _environment(tmp_path)
    original = provider.create_bootstrap_media
    calls = []

    def fail_once(root, media):
        calls.append(root)
        if len(calls) == 1:
            media.write_bytes(b"partial-secret-bearing-medium")
            raise OSError("simulated-rendering-failure")
        return original(root, media)

    monkeypatch.setattr(provider, "create_bootstrap_media", fail_once)
    env.prepare()
    assert [request.control_generation for request in provider.starts] == [2]
    assert not list((env.settings.resolved_control_root / "bootstrap-attempts").iterdir())
    assert not list((env.settings.resolved_control_root / "bootstrap-media").iterdir())
    assert not calls[0].exists()
    env.close()


def test_interrupted_startup_is_cleaned_up_and_not_retried(tmp_path, monkeypatch):
    env, provider = _environment(tmp_path)

    def interrupted(handle, request):
        provider.starts.append(request)
        raise KeyboardInterrupt

    monkeypatch.setattr(provider, "start_existing", interrupted)
    with pytest.raises(KeyboardInterrupt):
        env.prepare()
    assert [request.control_generation for request in provider.starts] == [1]
    assert provider.destroyed == 1
    assert not provider.attached[0].exists()
    assert not list((env.settings.resolved_control_root / "bootstrap-attempts").iterdir())
    record = CapsuleControlRegistry(env.settings.resolved_control_root).load(env._capsule_id)
    assert record.lifecycle_state == CapsuleLifecycleState.DESTROYED.value


@pytest.mark.parametrize("failing", ["stop_existing", "detach_bootstrap", "destroy"])
def test_an_interrupt_stays_one_when_the_clean_up_fails(tmp_path, monkeypatch, caplog, failing):
    env, provider = _environment(tmp_path)

    def interrupted(handle, request):
        provider.starts.append(request)
        raise KeyboardInterrupt

    def busy(*args):
        raise CapsuleError("virtual switch is busy")

    monkeypatch.setattr(provider, "start_existing", interrupted)
    monkeypatch.setattr(provider, failing, busy)
    with pytest.raises(KeyboardInterrupt):
        env.prepare()
    assert len(provider.starts) == 1
    assert "virtual switch is busy" in caplog.text


@pytest.mark.parametrize("error, reported", [
    (CapsuleError("guest got no address within 120 seconds"), "guest got no address within 120 seconds"),
    (OSError("/private/path and other host detail"), "(OSError)"),
])
def test_failed_startup_reports_a_safe_cause(tmp_path, monkeypatch, error, reported):
    env, provider = _environment(tmp_path)

    def fail(handle, request):
        raise error

    monkeypatch.setattr(provider, "start_existing", fail)
    with pytest.raises(ExecutionEnvironmentError) as raised:
        env.prepare()
    assert reported in str(raised.value)
    assert "/private/path" not in str(raised.value)


def test_uncertain_cleanup_names_the_cause_and_what_was_kept(tmp_path, monkeypatch):
    env, provider = _environment(tmp_path)

    def fail_start(handle, request):
        raise CapsuleError("guest got no address")

    def fail_destroy(handle):
        raise CapsuleError("virtual switch is busy")

    monkeypatch.setattr(provider, "start_existing", fail_start)
    monkeypatch.setattr(provider, "destroy", fail_destroy)
    with pytest.raises(ExecutionEnvironmentError) as raised:
        env.prepare()
    message = str(raised.value)
    for part in ("guest got no address", "virtual switch is busy", "Argus-stable", str(provider.root)):
        assert part in message


def test_start_reply_failure_stops_the_same_capsule_before_retry(tmp_path, monkeypatch):
    env, provider = _environment(tmp_path)
    original = provider.start_existing
    calls = []

    def start_then_lose_reply(handle, request):
        current = original(handle, request)
        calls.append(request.control_generation)
        if len(calls) == 1:
            raise OSError("lost-provider-start-reply")
        return current

    monkeypatch.setattr(provider, "start_existing", start_then_lose_reply)
    env.prepare()
    assert calls == [1, 2]
    assert provider.stops == 1
    env.close()


def test_guest_commit_with_lost_host_ack_advances_to_fresh_generation(
    tmp_path: Path,
) -> None:
    env, provider = _environment(tmp_path)
    LifecycleClient.lose_after_guest_commit = True

    env.prepare()

    assert [r.control_generation for r in provider.starts] == [1, 2]
    assert LifecycleClient.guest_highwater == 2
    record = CapsuleControlRegistry(
        env.settings.resolved_control_root
    ).load(env._capsule_id)
    assert record.highest_reserved_generation == 2
    assert record.last_committed_generation_known_by_host == 2
    assert provider.stops >= 1
    assert len(provider.attached) == 2
    assert len(provider.detached) == 2
    env.close()


def test_failure_reconnect_preserves_capsule_and_advances_generation(
    tmp_path: Path,
) -> None:
    env, provider = _environment(
        tmp_path,
        allowed_execution_modes=("isolated", "shared_user"),
    )
    env.prepare()
    capsule_id = env._capsule_id
    resource = env._handle.provider_resource_identity
    disk = env._handle.mutable_disk_identity
    first_session = env.session_id

    env.record_failure("application assertion")
    env.close()
    assert provider.quarantined == 1
    assert env.failure_capsule()["capsule_id"] == capsule_id

    env.reconnect_failure(execution_mode="shared_user")
    assert env._handle.capsule_id == capsule_id
    assert env._handle.provider_resource_identity == resource
    assert env._handle.mutable_disk_identity == disk
    assert env.session_id != first_session
    assert env._handle.control_generation == 2
    assert env._handle.execution_mode == "shared_user"
    env.close()


def test_concurrent_reconnects_serialize_provider_control_and_fence(
    tmp_path: Path,
) -> None:
    env, provider = _environment(tmp_path)
    env.prepare()
    capsule_id = env._capsule_id
    failure_generation = env._handle.control_generation
    env.record_failure("application assertion")
    env.close()
    retained = env._retained_failure
    assert retained is not None
    assert retained.failed_generation == failure_generation

    registry = CapsuleControlRegistry(env.settings.resolved_control_root)

    def reconnect_environment():
        candidate = SecureCapsuleExecutionEnvironment(
            "cli",
            env.settings,
            provider=provider,
            client_factory=LifecycleClient,
        )
        candidate._retained_failure = retained
        candidate._control_registry = registry
        candidate._capsule_id = capsule_id
        return candidate

    first = reconnect_environment()
    second = reconnect_environment()
    provider.block_reconnect_attach = True

    errors = []

    def run(candidate):
        try:
            candidate.reconnect_failure()
        except Exception as exc:
            errors.append(exc)

    with ThreadPoolExecutor(max_workers=2) as pool:
        future_a = pool.submit(run, first)
        assert provider.first_reconnect_attached.wait(timeout=2)
        future_b = pool.submit(run, second)

        # B has started, but the per-Capsule operation lock must keep it out of
        # provider bootstrap control while A is paused inside that transaction.
        time.sleep(0.1)
        assert provider.reconnect_attach_entries == [2]

        provider.release_first_reconnect.set()
        future_a.result(timeout=3)
        future_b.result(timeout=3)

    assert not errors
    assert provider.reconnect_attach_entries == [2, 3]
    assert [request.control_generation for request in provider.starts] == [1, 2, 3]
    assert provider.starts[1].session_id != provider.starts[2].session_id
    record = registry.load(capsule_id)
    assert record.highest_reserved_generation == 3
    assert record.last_committed_generation_known_by_host == 3
    assert record.lifecycle_state == CapsuleLifecycleState.ACTIVE.value

    # The later reconnect is authoritative. Whichever object owns generation 3
    # may clean up the fake provider state; generation 2 is deliberately stale.
    winner = first if first._handle.control_generation == 3 else second
    loser = second if winner is first else first
    stops = provider.stops
    with pytest.raises(Exception, match="stale Capsule controller"):
        loser.transition_execution_mode("isolated")
    assert provider.stops == stops
    with pytest.raises(Exception, match="stale Capsule controller"):
        loser.close()
    assert provider.destroyed == 0
    winner.close()


def test_host_restart_restores_quarantined_reference_without_adopting_lost_state(tmp_path):
    import json

    env, provider = _environment(tmp_path)
    env.prepare()
    env.record_failure("assertion")
    env.close()
    retained = env._retained_failure
    metadata = Path(retained.root_dir) / "failure-capsule.json"
    retained.persist(metadata)
    fresh = SecureCapsuleExecutionEnvironment("cli", env.settings, provider=provider,
                                              client_factory=LifecycleClient)
    fresh.restore_failure(metadata)
    fresh.reconnect_failure()
    assert fresh._handle.control_generation == 2
    assert fresh._handle.capsule_id == retained.capsule_id
    fresh.record_failure("second assertion")
    fresh.close()
    second = fresh._retained_failure
    second.persist(metadata)
    assert json.loads(metadata.read_text())["failed_generation"] == 2
    with pytest.raises(Exception, match="generation conflicts"):
        retained.persist(metadata)
    (env.settings.resolved_control_root / (retained.capsule_id + ".json")).unlink()
    with pytest.raises(ExecutionEnvironmentError, match="durable ownership is invalid"):
        fresh.restore_failure(metadata)


def test_kept_capsule_is_not_started_under_other_network_settings(tmp_path):
    env, provider = _environment(tmp_path)
    env.prepare()
    env.record_failure("assertion")
    env.close()
    metadata = Path(env._retained_failure.root_dir) / "failure-capsule.json"
    env._retained_failure.persist(metadata)
    wider = replace(env.settings, network_mode="allowlist", egress_allowlist=("10.0.0.0/8",))
    fresh = SecureCapsuleExecutionEnvironment("cli", wider, provider=provider, client_factory=LifecycleClient)
    fresh.restore_failure(metadata)
    starts = len(provider.starts)
    with pytest.raises(ExecutionEnvironmentError, match="other network settings"):
        fresh.reconnect_failure()
    assert len(provider.starts) == starts


def test_restored_mode_policy_uses_retained_mode_before_provider_mutation(tmp_path):
    env, provider = _environment(
        tmp_path, allowed_execution_modes=("isolated", "shared_user"),
        failure_allow_llm_reconnect=True, allow_llm_mode_change=False,
    )
    env.prepare()
    env.transition_execution_mode("shared_user")
    env.record_failure("assertion")
    env.close()
    failure = env._retained_failure
    metadata = Path(failure.root_dir) / "failure-capsule.json"
    failure.persist(metadata)
    fresh = SecureCapsuleExecutionEnvironment("cli", env.settings, provider=provider,
                                              client_factory=LifecycleClient)
    fresh.restore_failure(metadata)
    before = CapsuleControlRegistry(env.settings.resolved_control_root).load(failure.capsule_id)
    stops, starts = provider.stops, len(provider.starts)
    with pytest.raises(ExecutionEnvironmentError, match="LLM-requested Capsule mode change"):
        fresh.reconnect_failure(execution_mode="isolated", requested_by_llm=True)
    after = CapsuleControlRegistry(env.settings.resolved_control_root).load(failure.capsule_id)
    assert after == before
    assert provider.stops == stops and len(provider.starts) == starts
    fresh.reconnect_failure(execution_mode="shared_user", requested_by_llm=True)
    assert fresh._handle.execution_mode == "shared_user"
    assert fresh._handle.control_generation == 3
    fresh.close()


def test_llm_cannot_expand_execution_mode_policy(tmp_path: Path) -> None:
    env, _provider = _environment(
        tmp_path,
        allowed_execution_modes=("isolated", "shared_user"),
        allow_llm_mode_change=False,
    )
    env.prepare()
    with pytest.raises(
        ExecutionEnvironmentError,
        match="disabled by user policy",
    ):
        env.transition_execution_mode(
            "shared_user",
            requested_by_llm=True,
        )
    assert env._handle.control_generation == 1
    env.close()


def test_static_token_is_rejected_for_provisioned_capsule(tmp_path: Path) -> None:
    env, provider = _environment(tmp_path, guest_token="legacy-static")
    with pytest.raises(ExecutionEnvironmentError, match="static guest_token"):
        env.prepare()
    assert provider.destroyed == 0


def test_generation_secrets_never_enter_durable_capsule_state(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import argus.capsule.bootstrap as bootstrap_module
    import argus.execution.secure_capsule as secure_module

    bootstrap_sentinel = "ARGUS_BOOTSTRAP_SECRET_SENTINEL_" + "B" * 48
    active_sentinel = "ARGUS_ACTIVE_SECRET_SENTINEL_" + "A" * 48

    monkeypatch.setattr(
        bootstrap_module.secrets,
        "token_urlsafe",
        lambda _size: bootstrap_sentinel,
    )
    monkeypatch.setattr(
        secure_module.secrets,
        "token_urlsafe",
        lambda _size: active_sentinel,
    )

    env, _provider = _environment(tmp_path)
    env.prepare()
    env.record_failure("sentinel failure")
    env.close()

    failure_payload = repr(env.failure_capsule()).encode("utf-8")
    assert bootstrap_sentinel.encode() not in failure_payload
    assert active_sentinel.encode() not in failure_payload

    control_root = env.settings.resolved_control_root
    for artifact in control_root.rglob("*"):
        if not artifact.is_file() or artifact.is_symlink():
            continue
        data = artifact.read_bytes()
        assert bootstrap_sentinel.encode() not in data, artifact
        assert active_sentinel.encode() not in data, artifact

    # Successful establishment must also have deleted one-attempt media and
    # host-side plaintext token/key staging.
    assert not list(
        (control_root / "bootstrap-attempts").glob("*")
    )
    assert not list(
        (control_root / "bootstrap-media").glob("*.iso")
    )


def test_reconnect_refuses_lost_host_record(
    tmp_path: Path,
) -> None:
    env, provider = _environment(tmp_path)
    env.prepare()
    capsule_id = env._capsule_id
    env.record_failure("application assertion")
    env.close()
    record_path = (
        env.settings.resolved_control_root / f"{capsule_id}.json"
    )
    record_path.unlink()
    with pytest.raises(Exception, match="control record is missing"):
        env.reconnect_failure()
    assert provider.destroyed == 0


def test_reconnect_refuses_provider_identity_substitution(
    tmp_path: Path,
) -> None:
    env, provider = _environment(tmp_path)
    env.prepare()
    env.record_failure("application assertion")
    env.close()
    provider.resource_id = (
        "hyperv-uuid:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
    )
    with pytest.raises(
        ExecutionEnvironmentError,
        match="ownership no longer matches",
    ):
        env.reconnect_failure()
