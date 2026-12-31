"""Test runner — executes one TestSpec against a live target."""

from __future__ import annotations

import copy
import time
from pathlib import Path
from typing import Callable, Optional, Sequence

import uuid as _uuid

from argus import __version__
from argus.adapters.base import Adapter, AdapterError
from argus.ates import ArtifactCapturePolicy, ArtifactContext, EvidencePrivacyPolicy
from argus.engine.agent import run_turn
from argus.engine.ates_artifacts import (
    RuntimeArtifactCapture,
    validate_runtime_artifact_policy,
)
from argus.engine.ates_runtime import (
    AtesAdapterProxy,
    AtesRuntimeRecorder,
    resolve_runtime_project_dir,
)
from argus.engine.checks import can_prove, unusable_checks, wait_for_check
from argus.engine.results import RunResult, StepResult
from argus.engine.spec import AssertStep, NLStep, TestSpec
from argus.engine.verdicts import check_policy, classify_steps, default_policy, unproven_note
from argus.providers.base import LLMProvider, ProviderError
from argus.tokens import Budget

_MAX_TURNS_PER_STEP = 10

SYSTEM_PROMPT = """\
You are Argus, a precise GUI test agent driving a desktop application.
You complete ONE test step at a time by emitting JSON actions.
Rules:
- Work strictly toward the GOAL; do not explore beyond it.
- Prefer element_id references from the UI TREE over raw coordinates.
- When the goal is achieved, reply {"action":"done","success":true,"note":"..."}.
- If the goal is impossible (element missing, app crashed), reply
  {"action":"done","success":false,"note":"<what is wrong>"}.
- Never invent element ids. Re-read the UI TREE each turn."""

ProgressFn = Callable[[StepResult], None]


def _runtime_artifacts(adapter: Adapter) -> Optional[RuntimeArtifactCapture]:
    recorder = getattr(adapter, "recorder", None)
    capture = getattr(recorder, "artifact_capture", None)
    return capture if isinstance(capture, RuntimeArtifactCapture) else None


def _capture_failure_bytes(adapter: Adapter, screenshot_png) -> None:
    capture = _runtime_artifacts(adapter)
    if capture is None:
        return
    if screenshot_png:
        capture.capture_screenshot(
            screenshot_png,
            context=ArtifactContext.FAILURE_SCREENSHOT,
        )
    else:
        capture.suppress_screenshot(
            context=ArtifactContext.FAILURE_SCREENSHOT,
            reason="artifact.screenshot_unavailable",
        )


def check_assertion(
    step: AssertStep,
    adapter: Adapter,
    knowledge_store=None,
    state_id: str = "",
    target: str = "",
    session_id: str = "",
    budget: Optional[Budget] = None,
    adapter_type: Optional[str] = None,
) -> StepResult:
    outcome = wait_for_check(step, adapter, budget, adapter_type)
    ok = outcome.ok
    result = StepResult(index=0, kind="assert", text=step.describe())
    result.expected = step.describe()
    result.actual = outcome.actual
    if ok:
        result.status = "pass"
    elif outcome.interrupted:
        # The check was cut off before its own limit, so it decided nothing.
        result.status = "error"
        result.note = f"check not finished: {outcome.interrupted}"
    else:
        result.status = "fail"
        if outcome.waited_s >= 0.1:
            result.actual += f" (waited {outcome.waited_s:.1f}s)"

    if not ok:
        _capture_failure_bytes(adapter, outcome.observation.screenshot_png)

    if knowledge_store is not None and not ok and state_id:
        try:
            knowledge_store.record_assertion(
                step.assertion, step.expected, state_id, passed=False,
                target=target, session_id=session_id,
            )
        except Exception:
            pass

    return result


def _execution_fields(adapter: Adapter) -> dict:
    try:
        info = adapter.info()
    except Exception:
        return {
            "environment_type": "direct",
            "isolated": False,
            "location": "unknown",
        }
    return {
        "environment_type": str(info.environment_type),
        "isolated": bool(info.isolated),
        "location": str(info.location),
    }


def _record_environment_failure_reason(adapter: Adapter, reason: str) -> None:
    hook = getattr(adapter, "record_failure", None)
    if not callable(hook):
        return
    try:
        hook(reason)
    except Exception:
        pass


def _record_environment_failure(adapter: Adapter, step: StepResult) -> None:
    reason = f"step {step.index + 1} {step.status}: {step.text}"
    if step.note:
        reason += f" — {step.note}"
    elif step.actual:
        reason += f" — {step.actual}"
    _record_environment_failure_reason(adapter, reason)


def _retained_failure(adapter: Adapter):
    hook = getattr(adapter, "failure_capsule", None)
    if not callable(hook):
        return None
    try:
        value = hook()
    except Exception:
        return None
    return value if isinstance(value, dict) and value else None


def _retention_failure(adapter: Adapter):
    hook = getattr(adapter, "failure_capsule_error", None)
    if not callable(hook):
        return None
    try:
        value = hook()
    except Exception:
        return None
    return value if isinstance(value, dict) and value else None


def _resolve_project_dir(spec: TestSpec, project_dir: Optional[Path]) -> Path:
    if project_dir is not None:
        return Path(project_dir).resolve(strict=True)
    if spec.path is not None and spec.path.parent.name == ".argus":
        return spec.path.parent.parent.resolve(strict=True)
    raise AdapterError(
        "Capsule staging/collection requires the project root; run through an Argus project"
    )


def _prepare_declared_transfers(
    spec: TestSpec,
    adapter: Adapter,
    result: RunResult,
    project_dir: Path,
) -> None:
    prepare = getattr(adapter, "prepare_transfers", None)
    if not callable(prepare):
        raise AdapterError("execution environment does not support file transfers")
    prepare()
    if spec.staging:
        stage = getattr(adapter, "stage_files", None)
        if not callable(stage):
            raise AdapterError("execution environment does not support file staging")
        result.staged_files = list(stage(spec.staging, project_dir))


def _collect_declared_artifacts(
    guest_paths: Sequence[str],
    adapter: Adapter,
    result: RunResult,
    project_dir: Path,
) -> None:
    if not guest_paths:
        return
    _ = project_dir  # retained for backwards-compatible helper signature
    capture = _runtime_artifacts(adapter)
    if capture is None:
        raise AdapterError("ATES artifact capture is unavailable")
    result.artifacts = capture.collect_declared(adapter, guest_paths)


def _set_transfer_error(result: RunResult, message: str) -> None:
    result.transfer_error = message
    if result.error:
        if message not in result.error:
            result.error = f"{result.error}; transfer failed: {message}"
    else:
        result.error = f"transfer failed: {message}"


def _append_result_error(result: RunResult, message: str) -> None:
    if result.error:
        if message not in result.error:
            result.error = f"{result.error}; {message}"
    else:
        result.error = message


def run_test(
    spec: TestSpec,
    provider: LLMProvider,
    adapter: Adapter,
    budget: Optional[Budget] = None,
    on_step: Optional[ProgressFn] = None,
    warn: Optional[Callable[[str], None]] = None,
    knowledge_store=None,
    shots_dir: Optional[Path] = None,
    project_dir: Optional[Path] = None,
    privacy_policy: Optional[EvidencePrivacyPolicy] = None,
    artifact_policy: Optional[ArtifactCapturePolicy] = None,
    verdict_policy: Optional[str] = None,
) -> RunResult:
    # ``shots_dir`` remains in the public API for compatibility, but normal
    # ATES runtime no longer writes raw screenshots into that legacy directory.
    _ = shots_dir
    # None means that the project has not chosen; this version's default applies.
    policy_chosen = verdict_policy is not None
    verdict_policy = check_policy(verdict_policy if policy_chosen else default_policy(__version__))
    result = RunResult(
        test_name=spec.name,
        test_file=spec.file_name,
        adapter=spec.adapter,
        provider=provider.describe(),
        verdict_policy=verdict_policy,
        verdict_policy_chosen=policy_chosen,
        **_execution_fields(adapter),
    )
    if project_dir is not None:
        try:
            result.claim_project_order(project_dir)
        except OSError as exc:
            # Without a project reservation, concurrent runs could misorder history, so
            # nothing executes: the run is reported as an error instead.
            result.status = "error"
            result.error = f"Could not reserve this run's place in run history ({exc}); the test was not run."
            return result
    # Read before the evidence wrapper goes on: that one replaces names it doesn't know.
    adapter_type = getattr(adapter, "type_name", "")
    unusable = unusable_checks(spec.steps, adapter_type)
    if unusable:
        # Nothing is launched: a check that cannot tell right from wrong would only
        # look like proof, or fail whatever the application does.
        result.status = "error"
        result.error = "this test has a check that can't work: " + "; ".join(unusable)
        result.tokens = provider.tracker.snapshot()
        return result
    started = time.monotonic()
    session_id = str(_uuid.uuid4())[:8]
    target = spec.launch or spec.name
    transfer_project_dir: Optional[Path] = None

    # TestSpec normalizes collection declarations at construction time. Freeze
    # that ordered declaration once and bind the same values into both ATES
    # source/config provenance and the later collection operation.
    collection_paths = tuple(spec.collect)
    committed_spec = copy.copy(spec)
    committed_spec.collect = list(collection_paths)

    ates: Optional[AtesRuntimeRecorder] = None
    ates_closed = False
    try:
        validated_artifact_policy = validate_runtime_artifact_policy(artifact_policy)
        ates_project_dir = resolve_runtime_project_dir(
            project_dir,
            spec_path=spec.path,
        )
        ates = AtesRuntimeRecorder.for_scripted(
            ates_project_dir,
            committed_spec,
            provider,
            adapter,
            privacy_policy=privacy_policy,
        )
        ates.artifact_capture = RuntimeArtifactCapture(ates, validated_artifact_policy)
        result.ates_run_id = str(ates.run_id)
        adapter = AtesAdapterProxy(adapter, ates)
    except Exception as exc:
        if ates is not None:
            try:
                ates.close()
            except Exception:
                pass
        result.status = "error"
        result.error = f"ATES initialization failed: {type(exc).__name__}: {exc}"
        result.duration_s = time.monotonic() - started
        result.tokens = provider.tracker.snapshot()
        return result

    def finish_ates(reason: str, execution_result: str) -> None:
        nonlocal ates_closed
        if ates is None or ates_closed:
            return
        try:
            if ates.failed:
                result.status = "error"
                failure = ates.failure
                _append_result_error(
                    result,
                    "ATES evidence failure"
                    + (f": {type(failure).__name__}: {failure}" if failure else ""),
                )
                return
            if ates.current_attempt_id is not None:
                ates.complete_current("error")
                result.status = "error"
                _append_result_error(result, "ATES closed with an active step attempt")
            if result.failure_capsule:
                ates.failure_capsule_retained()
            ates.environment_released()
            ates.mark_incomplete(reason, execution_result=execution_result)
        except Exception as exc:
            result.status = "error"
            _append_result_error(
                result,
                f"ATES finalization failed: {type(exc).__name__}: {exc}",
            )
        finally:
            try:
                ates.close()
            except Exception as exc:
                result.status = "error"
                _append_result_error(
                    result,
                    f"ATES close failed: {type(exc).__name__}: {exc}",
                )
            ates_closed = True

    # Assertion-only specs (and the built-in "close" teardown) never call the model, so
    # don't probe it: the probe can cost requests and fails when the provider is offline.
    needs_model = any(
        isinstance(step, NLStep) and not (step.kind == "teardown" and step.text == "close")
        for step in spec.steps
    )
    try:
        use_vision = provider.supports_vision() if needs_model else False
    except ProviderError as exc:
        result.status = "error"
        result.error = f"provider check failed: {exc}"
        result.duration_s = time.monotonic() - started
        result.tokens = provider.tracker.snapshot()
        finish_ates("runtime.provider_check_failed", "error")
        return result
    if needs_model and not use_vision and warn:
        warn(
            f"model '{provider.model}' is not multimodal — vision-related testing is "
            "disabled; Argus will rely on the accessibility tree only."
        )

    if spec.staging or collection_paths:
        try:
            transfer_project_dir = _resolve_project_dir(spec, project_dir)
            _prepare_declared_transfers(spec, adapter, result, transfer_project_dir)
        except Exception as exc:
            message = f"{type(exc).__name__}: {exc}"
            _set_transfer_error(result, message)
            result.status = "error"
            result.duration_s = time.monotonic() - started
            result.tokens = provider.tracker.snapshot()
            try:
                adapter.close()
            except Exception:
                pass
            result.failure_capsule = _retained_failure(adapter)
            result.failure_capsule_error = _retention_failure(adapter)
            finish_ates("runtime.transfer_prepare_failed", "error")
            return result

    try:
        adapter.launch(spec.launch)
    except AdapterError as exc:
        result.status = "error"
        result.error = f"launch failed: {exc}"
        result.failure_capsule = _retained_failure(adapter)
        result.failure_capsule_error = _retention_failure(adapter)
        result.duration_s = time.monotonic() - started
        result.tokens = provider.tracker.snapshot()
        finish_ates("runtime.target_launch_failed", "error")
        return result

    failed = False
    budget_failure_recorded = False
    teardown_budget_reason: Optional[str] = None
    execution_error: Optional[str] = None
    cleanup_error: Optional[str] = None
    transfer_error: Optional[str] = None
    artifacts_collected = not bool(collection_paths)

    def collect_once() -> None:
        nonlocal artifacts_collected, failed, transfer_error
        if artifacts_collected:
            return
        artifacts_collected = True
        assert transfer_project_dir is not None
        try:
            _collect_declared_artifacts(
                collection_paths,
                adapter,
                result,
                transfer_project_dir,
            )
        except Exception as exc:
            transfer_error = f"{type(exc).__name__}: {exc}"
            _set_transfer_error(result, transfer_error)
            failed = True
            _record_environment_failure_reason(
                adapter,
                f"artifact collection failed: {transfer_error}",
            )

    def unproven_error() -> str:
        """Why a run that did not fail still does not pass under ``strict``, or "".

        It is recorded before anything that can close the target: an environment
        that keeps failed runs decides at that moment whether to keep this one.
        """
        classify_steps(spec.steps, result.steps, lambda check: can_prove(check, adapter_type))
        if failed or verdict_policy != "strict" or not result.unproven:
            return ""
        reason = "unproven: " + unproven_note(result.verdicts)
        _record_environment_failure_reason(adapter, reason)
        return reason

    unproven = ""
    try:
        for index, step in enumerate(spec.steps):
            step_started = time.monotonic()

            if failed and not spec.continue_on_failure and step.kind != "teardown":
                sr = StepResult(
                    index=index,
                    kind=step.kind,
                    text=_step_text(step),
                    status="skipped",
                    note="skipped after failure (continue_on_failure: false)",
                )
                result.steps.append(sr)
                if on_step:
                    on_step(sr)
                continue

            budget_reason = budget.exhausted() if budget else None
            if budget_reason and step.kind == "teardown":
                if not budget_failure_recorded:
                    failed = True
                    budget_failure_recorded = True
                    teardown_budget_reason = budget_reason
                    _record_environment_failure_reason(
                        adapter,
                        f"run budget exhausted before teardown: {budget_reason}",
                    )
            elif budget_reason:
                sr = StepResult(
                    index=index,
                    kind=step.kind,
                    text=_step_text(step),
                    status="skipped",
                    note=f"skipped: {budget_reason}",
                )
                result.steps.append(sr)
                _record_environment_failure(adapter, sr)
                if on_step:
                    on_step(sr)
                failed = True
                budget_failure_recorded = True
                continue

            if isinstance(step, AssertStep):
                ates.begin_step(index, 1)
                sr = check_assertion(
                    step,
                    adapter,
                    knowledge_store=knowledge_store,
                    state_id="",
                    target=target,
                    session_id=session_id,
                    budget=budget,
                    adapter_type=adapter_type,
                )
                sr.index = index
                ates.record_assertion(
                    step,
                    sr.status,
                    sr.actual is not None,
                    actual_value=sr.actual,
                )
                ates.complete_current(sr.status)
            elif step.text == "close" and step.kind == "teardown":
                ates.begin_step(index, 1)
                collect_once()
                unproven = unproven_error()
                try:
                    adapter.close()
                except Exception as exc:
                    retention_error = _retention_failure(adapter)
                    if retention_error is None:
                        raise
                    teardown_failed = not failed and not unproven
                    sr = StepResult(
                        index=index,
                        kind="teardown",
                        text="close target",
                        status="error" if teardown_failed else "pass",
                        note=f"Failure Capsule retention warning: {exc}",
                    )
                    if teardown_failed:
                        result.error = f"teardown failed: {exc}"
                else:
                    sr = StepResult(
                        index=index,
                        kind="teardown",
                        text="close target",
                        status="pass",
                    )
                ates.complete_current(sr.status)
            else:
                sr = _run_nl_step_with_retries(
                    step,
                    index,
                    provider,
                    adapter,
                    use_vision,
                    spec.retries,
                    knowledge_store=knowledge_store,
                    target=target,
                    session_id=session_id,
                    ates=ates,
                )

            if step.kind == "teardown" and teardown_budget_reason:
                budget_note = f"run budget exhausted before teardown: {teardown_budget_reason}"
                sr.note = f"{sr.note}; {budget_note}" if sr.note else budget_note
                teardown_budget_reason = None

            sr.duration_s = time.monotonic() - step_started
            result.steps.append(sr)
            if sr.status in ("fail", "error"):
                failed = True
                _record_environment_failure(adapter, sr)
            if on_step:
                on_step(sr)
    except Exception as exc:
        if ates is not None and not ates.failed and ates.current_attempt_id is not None:
            try:
                ates.complete_current("error")
            except Exception:
                pass
        execution_error = f"{type(exc).__name__}: {exc}"
        _record_environment_failure_reason(
            adapter,
            f"run execution error: {execution_error}",
        )
        failed = True
        result.error = f"execution failed: {execution_error}"
    finally:
        collect_once()
        unproven = unproven_error()
        if _retention_failure(adapter) is None:
            try:
                adapter.close()
            except Exception as exc:
                if not failed and execution_error is None and transfer_error is None:
                    cleanup_error = f"{type(exc).__name__}: {exc}"
                    failed = True
                    result.error = f"cleanup failed: {cleanup_error}"

    result.failure_capsule = _retained_failure(adapter)
    result.failure_capsule_error = _retention_failure(adapter)
    result.duration_s = time.monotonic() - started
    if unproven:
        result.error = f"{unproven}; {result.error}" if result.error else unproven
    if (
        execution_error is not None
        or cleanup_error is not None
        or transfer_error is not None
        or any(s.status == "error" for s in result.steps)
    ):
        result.status = "error"
    elif failed:
        result.status = "fail"
    elif unproven:
        result.status = "error"
    else:
        result.status = "pass"
    result.tokens = provider.tracker.snapshot()

    if knowledge_store is not None:
        try:
            knowledge_store.finalize_session(session_id, target)
        except Exception:
            pass

    legacy_status = result.status
    finish_ates("runtime.finalization_pending", legacy_status)
    return result


def _step_text(step) -> str:
    return step.describe() if isinstance(step, AssertStep) else step.text


def _attach_screenshot(
    sr: StepResult,
    adapter: Adapter,
    index: int,
    shots_dir: Optional[Path] = None,
) -> None:
    """Capture failure evidence without ever writing the raw PNG to ``shots_dir``."""
    _ = (sr, index, shots_dir)
    capture = _runtime_artifacts(adapter)
    if capture is None:
        return
    try:
        obs = adapter.observe(include_screenshot=True)
    except Exception:
        capture.suppress_screenshot(
            context=ArtifactContext.FAILURE_SCREENSHOT,
            reason="artifact.screenshot_observation_failed",
        )
        return
    _capture_failure_bytes(adapter, obs.screenshot_png)


def _retry_cause(sr: StepResult) -> str:
    if sr.note:
        return str(sr.note)
    if sr.actual:
        return str(sr.actual)
    if sr.actions:
        return str(sr.actions[-1])
    return f"{sr.status}: {sr.text}"


def _run_nl_step_with_retries(
    step: NLStep,
    index: int,
    provider: LLMProvider,
    adapter: Adapter,
    use_vision: bool,
    retries: int,
    knowledge_store=None,
    target: str = "",
    session_id: str = "",
    shots_dir: Optional[Path] = None,
    ates: Optional[AtesRuntimeRecorder] = None,
) -> StepResult:
    _ = shots_dir

    def run_attempt(
        ordinal: int,
        *,
        attempt_id=None,
        retry: bool = False,
    ) -> tuple[StepResult, object]:
        current_id = None
        if ates is not None:
            current_id = ates.begin_step(
                index,
                ordinal,
                attempt_id=attempt_id,
                retry=retry,
            )
        try:
            current_result = _run_nl_step(
                step,
                index,
                provider,
                adapter,
                use_vision,
                knowledge_store=knowledge_store,
                target=target,
                session_id=session_id,
            )
        except Exception:
            if ates is not None and not ates.failed:
                ates.complete_current("error")
            raise
        if ates is not None:
            ates.complete_current(current_result.status)
        return current_result, current_id

    sr, previous_attempt_id = run_attempt(1)
    if sr.status == "pass" or retries == 0:
        return sr

    last_failed = sr
    for retry_index in range(retries):
        ordinal = retry_index + 2
        next_attempt_id = None
        if ates is not None:
            assert previous_attempt_id is not None
            ates.privacy.prepare_retry_reason(_retry_cause(last_failed))
            next_attempt_id = ates.schedule_retry(
                index,
                previous_attempt_id,
                ordinal,
            )
        retry_sr, previous_attempt_id = run_attempt(
            ordinal,
            attempt_id=next_attempt_id,
            retry=True,
        )
        if retry_sr.status == "pass":
            retry_sr.flaky = True
            return retry_sr
        last_failed = retry_sr

    last_failed.flaky = True
    return last_failed


def _run_nl_step(
    step: NLStep,
    index: int,
    provider: LLMProvider,
    adapter: Adapter,
    use_vision: bool,
    knowledge_store=None,
    target: str = "",
    session_id: str = "",
    shots_dir: Optional[Path] = None,
) -> StepResult:
    _ = shots_dir
    sr = StepResult(index=index, kind=step.kind, text=step.text)
    history: list = []
    prev_state_id = ""
    prev_action: dict = {}
    for _ in range(_MAX_TURNS_PER_STEP):
        turn = run_turn(
            provider,
            adapter,
            SYSTEM_PROMPT,
            step.text,
            history,
            use_vision,
            knowledge_store=knowledge_store,
            target=target,
            session_id=session_id,
            prev_state_id=prev_state_id,
        )
        if knowledge_store is not None and prev_state_id and turn.state_id and prev_action:
            try:
                knowledge_store.record_transition(
                    prev_state_id,
                    prev_action,
                    turn.state_id,
                    target,
                    session_id,
                    success=not bool(turn.error),
                )
            except Exception:
                pass
        prev_state_id = turn.state_id
        prev_action = turn.action

        if turn.error and turn.action.get("action") == "done":
            sr.status = "error"
            sr.note = turn.error
            sr.actions = history
            _attach_screenshot(sr, adapter, index)
            return sr
        if turn.action.get("action") == "done":
            # Some models quote the value, and any non-empty text would count as true.
            success = str(turn.action.get("success")).strip().lower() == "true"
            sr.status = "pass" if success else "fail"
            sr.note = str(turn.action.get("note", ""))
            sr.actions = history
            if sr.status != "pass":
                _attach_screenshot(sr, adapter, index)
            return sr
        if turn.error:
            history.append(f"{turn.action.get('action')} FAILED: {turn.error}")
        else:
            why = turn.action.get("why", "")
            history.append(turn.note + (f" — {why}" if why else ""))
        time.sleep(0.4)
    sr.status = "fail"
    sr.note = f"step not completed within {_MAX_TURNS_PER_STEP} actions"
    sr.actions = history
    _attach_screenshot(sr, adapter, index)
    return sr
