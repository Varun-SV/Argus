"""Argus desktop app — a pywebview window over the engine.

The UI (``web/index.html``) is a conversation. It talks to this Python API via
``window.pywebview.api``: typed messages go through :meth:`ArgusAPI.interpret`
(slash commands, or LLM routing for free text) and every card the UI draws is
backed by one of the methods below. Long work (runs, roam, watch) happens on
background threads; the UI polls :meth:`ArgusAPI.job_status` and
:meth:`ArgusAPI.live` while it runs.
"""

from __future__ import annotations

import base64
import hashlib
import heapq
import json
import math
import os
import stat
import re
import shlex
import subprocess
import sys
import threading
import time
import uuid
from pathlib import Path
from types import SimpleNamespace
from typing import Dict, List, Optional

import yaml
import requests
from urllib.parse import urlsplit

from argus import __version__
from argus._path_safety import has_redirected_ancestor, is_redirected_path, is_redirected_stat
from argus.config import (
    ArgusConfig, _env_bool, config_from_mapping, desktop_secret_scope, init_project, load_config,
)
from argus.engine.results import load_runs, run_history_paths, valid_run_history
from argus.engine.verdicts import count_verdicts, pass_warning
from argus.engine.spec import AssertStep, SpecError, discover_tests, load_spec, parse_spec
from argus.gui import assistant, iso_images, project_settings, runtime, test_editor
from argus.gui import ollama_desktop, ollama_runtime
from argus.gui.ollama_manager import OllamaManager
from argus.gui.state import ProjectLease, ProjectInUse, gui_state_root, project_identity
from argus.providers.base import LLMProvider, ProviderError, ProviderHTTPError
from argus.providers import chatgpt
from argus.providers.registry import PROVIDER_TYPES
from argus.secrets import ArgusSecretStore, SecretStoreError
from argus.tokens import Budget, TokenTracker

WEB_DIR = Path(__file__).parent / "web"

_MAX_LOG_LINES = 400
_WATCH_JOBS_KEPT = 20
_FINISHED_JOBS_KEPT = 50
_CAPSULE_LABELS = {"auto": "auto", "hyperv": "Hyper-V", "libvirt": "libvirt/KVM"}
# Roam engine execution_status -> card status.
_ROAM_STATUS = {"pass": "done", "fail": "fail", "error": "error", "cancelled": "stopped",
                "outcome_unknown": "unknown"}


class EnvironmentConfigurationError(ValueError):
    pass


class ProviderConfigurationError(ValueError):
    pass


class _AssertionProvider(LLMProvider):
    """Run explicit checks through the normal runner and evidence path."""

    type_name = "deterministic"

    def chat(self, system, user, images=None):
        raise ProviderError("This test has no model configured for action steps.")

    def _detect_vision(self) -> bool:
        return False

    def check_connection(self) -> dict:
        return {"ok": True}


def _forced_environment() -> Optional[str]:
    """ARGUS_EXECUTION_ENVIRONMENT wins over any per-session choice (see make_execution_environment)."""
    value = (os.environ.get("ARGUS_EXECUTION_ENVIRONMENT") or "").strip().lower()
    if value and value not in ("local", "capsule"):
        raise EnvironmentConfigurationError("ARGUS_EXECUTION_ENVIRONMENT must be local or capsule. Correct it and restart Argus.")
    return value or None


class _StoppableBudget(Budget):
    """A run budget that also reports exhaustion when the user presses Stop.

    The runner and roam loop already check ``exhausted()`` between steps, so a
    stop request ends the session at the next step boundary without touching
    the engine.
    """

    def __init__(self, inner: Budget, stop: threading.Event) -> None:
        super().__init__(inner.max_seconds, inner.max_tokens, inner.tracker)
        self._stop_event = stop

    def exhausted(self) -> Optional[str]:
        if self._stop_event.is_set():
            return "stopped by you"
        return super().exhausted()


class ArgusAPI:
    """Methods exposed to the web UI. Every public method returns JSON-safe data."""

    def __init__(self, project_dir: Optional[Path] = None, *, project_required=False,
                 project_opener=None) -> None:
        self._project_dir = project_dir
        self._conversation_project = Path(project_dir or Path.cwd()).resolve()
        # The chat-history key is fixed when the window opens, so renaming or deleting the
        # project folder later can't stop this window from saving (and closing).
        try:
            self._conversation_identity: Optional[str] = project_identity(self._conversation_project)
        except OSError:
            self._conversation_identity = None
        self._project_required = project_required
        self._project_opener = project_opener
        self._file_picker = None
        self._runtime_lock = threading.Lock()
        self._ollama = OllamaManager()
        self._ollama_removal = None
        self._plan_login_lock = threading.Lock()
        self._plan_cancel = threading.Event()
        self._plan_models = {}
        self._image_build = {"state": "idle"}
        self._image_cancel = threading.Event()
        self._inspecting_capsule = False
        self._startup_error = None
        self._lock = threading.RLock()
        self._persist_lock = threading.Lock()
        self._stop = threading.Event()
        self._watch_scope = threading.local()  # set while the watch worker starts a run
        self._usage = {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0, "calls": 0}
        self._job_tracker: Optional[TokenTracker] = None
        self._jobs: Dict[str, dict] = {}
        self._job_specs: Dict[str, dict] = {}       # job id -> {run index: TestSpec} parsed at start
        self._job_trackers: Dict[str, list] = {}    # job id -> TokenTrackers used by that job
        self._watch_jobs: List[str] = []            # finished watch-created jobs, oldest first
        self._finished_jobs: List[str] = []         # every finished run/roam job, oldest first
        self._job_vision: Dict[str, bool] = {}      # job id -> model vision capability, probed once
        self._active_job: Optional[str] = None
        self._closing = False
        self._results: Dict[str, dict] = {}
        self._removed_evidence: set[str] = set()
        self._last_finished: Optional[str] = None
        self._last_failed: Optional[str] = None
        self._draft: Optional[dict] = None          # the most recent draft
        self._drafts: Dict[str, dict] = {}          # draft id -> draft, so cards act on their own
        self._last_target = ""
        self._latest_screenshot: Optional[bytes] = None
        self._latest_screenshot_ts = 0.0
        self._active_ks = None
        self._watch: Optional[dict] = None
        self._session = {
            "provider": None,           # None = config default
            "environment": None,        # None = config default
            "capsule_provider": None,
            "retain": None,
            "memory": True,
        }

    # ---- config / session ---------------------------------------------------

    def _config(self, provider: Optional[str] = None) -> ArgusConfig:
        if self._project_required:
            raise ValueError("Open a project folder before setting up or running tests.")
        try:
            return load_config(self._project_dir, provider=provider or self._session["provider"])
        except (OSError, ValueError, TypeError, AttributeError, yaml.YAMLError):
            # Parser diagnostics can contain credential-bearing YAML lines.
            raise ValueError("Could not load project settings (config.yaml). Open Settings to recover this project.") from None

    def open_project(self) -> dict:
        """Open a separate project window; never rebind an active job's project."""
        if self._project_opener is None:
            return {"ok": False, "error": "Project selection requires the Argus desktop window."}
        try:
            return self._project_opener()
        except ProjectInUse as exc:
            return {"ok": False, "error": str(exc)}
        except (OSError, ValueError):
            return {"ok": False, "error": "Could not open that folder. Choose an existing project folder."}

    def open_workspace(self) -> dict:
        """Create a reusable local project only on explicit request from the launcher."""
        if not self._project_opener:
            return {"ok": False, "error": "Open the Argus desktop app to use the workspace."}
        folder = gui_state_root() / "My workspace"
        try:
            with self._lock:
                if has_redirected_ancestor(folder):
                    raise OSError("Unsafe workspace path")
                folder.mkdir(parents=True, exist_ok=True)
                if not (folder / ".argus").exists():
                    ArgusAPI(folder).init_project()
            return self._project_opener(folder)
        except ProjectInUse as exc:
            return {"ok": False, "error": str(exc)}
        except (ValueError, OSError):
            return {"ok": False, "error": "Cannot open My workspace. Check the folder permissions or choose another project."}

    def pick_input(self, kind: str) -> dict:
        allowed = {"desktop-command", "cli-command", "iso", "runtime", "disk", "ca", "folder", "definition"}
        if kind not in allowed or self._file_picker is None:
            return {"ok": False, "error": "File selection is available in the installed desktop app."}
        try:
            path = self._file_picker(kind)
        except (ValueError, OSError, RuntimeError):
            return {"ok": False, "error": "Could not open the file chooser."}
        if not path:
            return {"ok": True, "cancelled": True}
        if kind in {"desktop-command", "cli-command"} and sys.platform == "win32":
            path = subprocess.list2cmdline([path])
        elif kind in {"desktop-command", "cli-command"}:
            path = shlex.quote(path)
        return {"ok": True, "path": path}

    def _settings_project(self):
        if self._project_required:
            raise ValueError("Open a project folder to manage its settings.")
        project = (self._project_dir or Path.cwd()).resolve(strict=True)
        return SimpleNamespace(project_dir=project, argus_dir=project / ".argus")

    def _settings_snapshot(self, project):
        path = project.argus_dir / "config.yaml"
        try:
            path = _argus_root(project, create=False) / "config.yaml"
            stamp, data = _spec_snapshot(path)
        except FileNotFoundError:
            return path, "", b""
        return path, stamp[2], data

    def desktop_settings(self) -> dict:
        try:
            project = self._settings_project()
            _, revision, data = self._settings_snapshot(project)
        except (OSError, ValueError):
            return {"ok": False, "error": "Could not safely read this project's settings."}
        try:
            raw = yaml.safe_load(data)
            view = project_settings.settings_view(project.project_dir, {} if raw is None else raw)
        except (OSError, ValueError, TypeError, AttributeError, yaml.YAMLError):
            if revision:
                return {"ok": False, "recoverable": True, "revision": revision,
                        "error": "Argus could not read the saved settings. Restore defaults to repair this project."}
            return {"ok": False, "error": "Argus could not resolve the project settings."}
        return {"ok": True, "revision": revision, **view}

    def save_desktop_settings(self, section: str, revision: str, values: dict) -> dict:
        if section not in {"model", "defaults", "disk", "machine", "knowledge"} or not isinstance(values, dict):
            return {"ok": False, "error": "Choose a settings section."}
        try:
            project = self._settings_project()
            with self._lock:
                path, current, data = self._settings_snapshot(project)
                if revision != current:
                    return {"ok": False, "error": "Settings changed. Reopen Settings and try again."}
                raw = yaml.safe_load(data) if current else project_settings.new_project_settings()
                raw = {} if raw is None else raw
                value = (values.get("api_key") if section == "model" else
                         values.get("guest_token") if section == "disk" else None)
                value = str(value).strip() if value else ""
                if len(value) > 4096 or "\n" in value or "\r" in value:
                    return {"ok": False, "error": "Enter a single credential without line breaks."}
                prefix = desktop_secret_scope(project.project_dir)
                if section == "model":
                    prefix += f"model/{values.get('provider')}/"
                else:
                    prefix += "capsule/"
                ref = prefix + uuid.uuid4().hex if value else ""
                old_ref = ""
                if section == "model":
                    entry = (raw.get("providers") or {}).get(values.get("provider")) or {}
                    old_ref = str(entry.get("api_key_ref") or "")
                    if values.get("provider") == "chatgpt":
                        account, model = values.get("account"), values.get("model")
                        if (value or values.get("endpoint") or not isinstance(account, str)
                                or not isinstance(model, str) or model not in self._plan_models.get(account, set())):
                            raise ValueError("Sign in and choose a model from your ChatGPT plan.")
                        binding = uuid.uuid4().hex
                        values = {**values, "binding": binding}
                    project_settings.update_model(raw, values, ref)
                elif section == "defaults":
                    project_settings.update_defaults(raw, values)
                elif section == "knowledge":
                    project_settings.update_knowledge(raw, values, project.project_dir)
                elif section == "machine":
                    project_settings.update_machine(raw, values, project.project_dir)
                else:
                    old_ref = str(((raw.get("execution") or {}).get("capsule") or {}).get("guest_token_ref") or "")
                    project_settings.update_capsule(raw, values, project.project_dir, ref)
                try:
                    config_from_mapping(project.project_dir, raw)
                except (ValueError, TypeError, AttributeError):
                    return {"ok": False, "error": "Project settings are invalid. Reopen Settings to recover them."}
                _argus_root(project, create=True)
                encoded = yaml.safe_dump(raw, sort_keys=False, allow_unicode=True).encode()
                backup = _keep_commented_copy(data, "config.yaml")
                store = ArgusSecretStore() if ref or values.get("clear_key") else None
                if ref and store is not None:
                    store.set(ref, value)
                try:
                    _write_atomic(path, encoded, exclusive=not current, shared=True)
                except OSError:
                    if ref and store is not None:
                        # A directory sync can fail after replace. Keep the credential when
                        # the new file is already visible or the outcome cannot be proven.
                        try:
                            if self._settings_snapshot(project)[1] == current:
                                store.delete(ref)
                        except (OSError, SecretStoreError):
                            pass
                    raise
                if section == "model" and values.get("provider") == "chatgpt":
                    # The previous local account must remain usable if writing
                    # the new project settings fails. New bindings fail closed.
                    chatgpt.Accounts().bind(project.project_dir, account, model, binding)
                if store is not None and old_ref.startswith(prefix):
                    try:
                        store.delete(old_ref)
                    except (OSError, SecretStoreError):
                        pass
                if section == "model" and values.get("use_by_default"):
                    self._session["provider"] = None
                elif section == "defaults":
                    self._session.update(environment=None, capsule_provider=None, retain=None)
                elif section == "disk":
                    self._session["capsule_provider"] = None
                elif section == "knowledge":
                    self._session["memory"] = True
        except chatgpt.PlanError as exc:
            return {"ok": False, "error": str(exc)}
        except SecretStoreError:
            return {"ok": False, "error": "Could not save the credential in the Argus secret store."}
        except ValueError as exc:
            return {"ok": False, "error": str(exc)}
        except (OSError, TypeError, AttributeError, yaml.YAMLError):
            return {"ok": False, "error": "Could not save project settings. Check folder permissions and try again."}
        return {**self.desktop_settings(), **({"backup": str(backup)} if backup else {})}

    def restore_desktop_settings(self, revision: str) -> dict:
        from argus.capsule.base import CapsuleError

        try:
            project = self._settings_project()
            with self._lock:
                path, current, data = self._settings_snapshot(project)
                if not current or current != revision:
                    return {"ok": False, "error": "Settings changed. Reopen Settings and try again."}
                backup = _keep_copy(data, "config.yaml")
                raw = project_settings.restored_settings(data)
                _write_atomic(path, yaml.safe_dump(raw, sort_keys=False).encode(), shared=True)
                self._session.update(provider=None, environment=None, capsule_provider=None, retain=None, memory=True)
        except (OSError, CapsuleError, ValueError):
            return {"ok": False, "error": "Could not back up and restore project settings. Check folder permissions."}
        return {**self.desktop_settings(), "backup": str(backup)}

    def chatgpt_profiles(self) -> dict:
        try:
            cfg = self._config(provider="chatgpt")
            entry = (cfg.raw.get("providers") or {}).get("chatgpt") or {}
            accounts = chatgpt.Accounts()
            selected = accounts.selected(cfg.project_dir, entry.get("binding"), entry.get("model"))
            return {"ok": True, "accounts": accounts.profiles(), "selected": selected}
        except (ProviderError, SecretStoreError, OSError, ValueError):
            return {"ok": False, "error": "Could not read the local ChatGPT accounts."}

    def chatgpt_login(self, account: str = "") -> dict:
        if not self._plan_login_lock.acquire(blocking=False):
            return {"ok": False, "error": "A sign-in is already in progress."}
        try:
            self._plan_cancel.clear()
            accounts = chatgpt.Accounts()
            key = accounts.login(account, self._plan_cancel)
            self._plan_models.pop(key, None)
            return {"ok": True, "account": key, "first": accounts.welcome()}
        except ProviderError as exc:
            return {"ok": False, "error": str(exc)}
        except Exception:
            return {"ok": False, "error": "Could not complete browser sign-in. Check your connection and retry."}
        finally:
            self._plan_login_lock.release()

    def chatgpt_cancel(self) -> None:
        self._plan_cancel.set()

    def chatgpt_models(self, account: str) -> dict:
        try:
            self._plan_models.pop(account, None)
            models = chatgpt.Accounts().models(account)
            self._plan_models[account] = {model["id"] for model in models}
            return {"ok": True, "models": models}
        except ProviderError as exc:
            return {"ok": False, "error": str(exc)}

    def chatgpt_logout(self, account: str) -> dict:
        try:
            self._plan_models.pop(account, None)
            return {"ok": True, "revoked": chatgpt.Accounts().logout(account)}
        except ProviderError as exc:
            return {"ok": False, "error": str(exc)}

    def chatgpt_usage(self) -> bool:
        import webbrowser
        return webbrowser.open(chatgpt.USAGE)

    def ollama_library(self) -> dict:
        return ollama_desktop.library(self)

    def ollama_describe(self, revision: str, model: str) -> dict:
        return ollama_desktop.describe(self, revision, model)

    def ollama_pull(self, revision: str, model: str) -> dict:
        return ollama_desktop.pull(self, revision, model)

    def ollama_progress(self) -> dict:
        return self._ollama.status()

    def ollama_cancel(self, job_id: str) -> dict:
        return self._ollama.cancel(job_id)

    def ollama_use(self, revision: str, model: str, digest: str) -> dict:
        return ollama_desktop.activate(self, revision, model, digest)

    def ollama_review_removal(self, revision: str, model: str, digest: str) -> dict:
        return ollama_desktop.review_removal(self, revision, model, digest)

    def ollama_remove(self, token: str) -> dict:
        return ollama_desktop.remove(self, token)

    def ollama_start(self) -> dict:
        return ollama_runtime.start()

    def ollama_download_page(self) -> dict:
        return ollama_runtime.open_download()

    def local_models(self, endpoint: str = "") -> dict:
        """An explicit, time-limited Ollama inventory. Never send a project credential."""
        try:
            url = project_settings.endpoint_url(endpoint.strip() or "http://localhost:11434")
            if urlsplit(url).hostname not in {"127.0.0.1", "localhost", "::1"}:
                return {"ok": False, "error": "For remote servers, enter the model ID manually."}
            response = requests.get(url + "/api/tags", timeout=5, allow_redirects=False)
            response.raise_for_status()
            names = sorted({row["name"] for row in response.json()["models"]
                            if isinstance(row, dict) and isinstance(row.get("name"), str) and row["name"]})
            return {"ok": True, "models": names}
        except (requests.RequestException, ValueError, KeyError, AttributeError, TypeError):
            return {"ok": False, "error": "Cannot list local models. Start Ollama and check its endpoint."}

    def check_embeddings(self, values: dict) -> dict:
        """Test only the loopback service with an inert sample, without saving settings."""
        from argus.knowledge.embeddings import EmbeddingGenerator
        try:
            if values.get("embedding_backend") != "ollama":
                raise ValueError
            generator = EmbeddingGenerator(str(values.get("embedding_model") or ""), "ollama",
                                           str(values.get("embedding_url") or ""))
        except (AttributeError, ValueError):
            return {"ok": False, "error": "Enter an embedding model and a local Ollama address."}
        if generator.embed("Connection check") is None:
            return {"ok": False, "error": "No valid embedding returned. Check Ollama and the installed embedding model."}
        return {"ok": True, "dimensions": generator.dimensions}

    def test_model_connection(self, name: str) -> dict:
        """Probe a saved model with a fixed prompt and no project material."""
        from argus.providers.ollama import OllamaModelError
        if name not in PROVIDER_TYPES:
            return {"ok": False, "error": "Select a model provider."}
        tracker = TokenTracker()
        try:
            cfg = self._config(provider=name)
        except ValueError:
            return {"ok": False, "error": "Open Settings and repair the project configuration."}
        if cfg.provider.type != name:
            return {"ok": False, "error": "Administrator policy selects a different provider for this app."}
        if name == "chatgpt" and not cfg.provider.account:
            return {"ok": False, "error": "Sign in and save a ChatGPT plan model for this project."}
        if name not in {"ollama", "chatgpt"} and not cfg.provider.api_key:
            return {"ok": False, "error": "Enter and save an API key before checking this provider."}
        if name in {"azure", "litellm"} and not cfg.provider.base_url:
            return {"ok": False, "error": "Save the provider's endpoint first."}
        try:
            provider = cfg.make_provider(tracker)
            if hasattr(provider, "timeout"):
                # Local model weights may need to be loaded from disk for this first request.
                provider.timeout = min(provider.timeout, 120 if name == "ollama" else 20)
            # The text completion verifies the selected deployment, beyond endpoint reachability.
            reply = provider.chat("Reply with OK.", "Connection check")
            if not reply.text.strip():
                raise ProviderError("empty completion")
            try:
                vision = "Available" if provider.supports_vision() else "Text only"
            except Exception:
                vision = "Unverified"
        except (ProviderHTTPError, chatgpt.PlanError, OllamaModelError) as exc:
            return {"ok": False, "error": str(exc)}
        except Exception as exc:
            cause = exc.__cause__ or exc
            if isinstance(cause, requests.Timeout):
                message = "The model timed out. Check whether it is still loading and try again."
            elif isinstance(cause, requests.HTTPError) and cause.response is not None:
                message = str(ProviderHTTPError(cause.response.status_code))
            elif isinstance(cause, requests.ConnectionError):
                message = "Could not connect. Check the endpoint and make sure the model service is running."
            else:
                message = "The model did not return a response. Check its name, endpoint, and credentials."
            return {"ok": False, "error": message}
        finally:
            self._charge(tracker, cfg)
        return {"ok": True, "model": cfg.provider.model, "vision": vision}

    def runtime_status(self) -> dict:
        return {"browser": runtime.browser_readiness(), "desktop": runtime.desktop_readiness()}

    def chromium(self, install: bool = False) -> dict:
        if not self._runtime_lock.acquire(blocking=False):
            return {"ok": False, "error": "Chromium setup is already in progress."}
        try:
            return runtime.install_browser() if install is True else runtime.check_browser()
        finally:
            self._runtime_lock.release()

    # ---- Capsule images and retained sessions ---------------------------------

    def capsule_readiness(self, provider: Optional[str] = None) -> dict:
        from argus.gui.capsule_checks import inspect

        return inspect(self, provider)

    def inspect_installation_iso(self, path: str) -> dict:
        from argus.gui.capsule_media import inspect_media

        return inspect_media(path)

    def _windows_setup_path(self) -> Path:
        return _conversation_path(self._settings_project(), identity=self._conversation_key()).with_name(
            "windows-guest.json"
        )

    def windows_guest_setup(self) -> dict:
        from argus.gui.windows_guest import setup

        try:
            return setup(self._windows_setup_path())
        except (OSError, ValueError, RuntimeError):
            return {"ok": False, "error": "Could not read guest settings. Check project and desktop storage."}

    def windows_evaluation_info(self) -> bool:
        import webbrowser

        return webbrowser.open("https://www.microsoft.com/en-us/evalcenter/download-windows-11-enterprise")

    def save_windows_guest_setup(self, values: dict) -> dict:
        from argus.gui.windows_guest import draft

        try:
            if not isinstance(values, dict):
                raise ValueError
            with self._lock:
                if self._closing or self._image_build["state"] == "running":
                    return {"ok": False, "error": "Wait for the current operation to finish."}
                _write_atomic(self._windows_setup_path(), json.dumps(draft(values), ensure_ascii=False).encode())
            return {"ok": True}
        except (OSError, ValueError, RuntimeError):
            return {"ok": False, "error": "Could not save guest settings. Check the desktop storage folder."}

    def test_capsule_boot(self, revision: str, provider: str) -> dict:
        """An explicit check of the saved guest, without any test, target or model."""
        from argus.gui.capsule_checks import inspect

        with self._lock:
            if (self._closing or self._active_work() or self._inspecting_capsule
                    or self._image_build["state"] == "running" or (self._watch or {}).get("running")):
                return {"ok": False, "error": "Finish the running operation and stop Watch before testing a guest."}
            project = self._settings_project()
            if provider not in ("hyperv", "libvirt") or revision != self._settings_snapshot(project)[1]:
                return {"ok": False, "error": "Settings changed. Reopen Capsules and run the checks again."}
            self._inspecting_capsule = True
        try:
            return inspect(self, provider, boot=True)
        finally:
            with self._lock:
                self._inspecting_capsule = False

    def image_build_status(self) -> dict:
        with self._lock:
            return {
                **{k: v for k, v in self._image_build.items() if k != "binding"},
                "preferred_os": "windows-11" if sys.platform == "win32" else "ubuntu",
                "hosts": {name: iso_images.host_blocker(name) for name in ("ubuntu", "windows-11")},
            }

    def start_image_build(self, values: dict) -> dict:
        return self._start_desktop_build(values, windows_setup=False)

    def prepare_windows_guest(self, values: dict) -> dict:
        from argus.gui.windows_guest import check_request
        from argus.provisioning import ProvisioningError

        try:
            check_request(values)
        except ProvisioningError as exc:
            return {"ok": False, "error": str(exc)}
        return self._start_desktop_build(values, windows_setup=True)

    def _start_desktop_build(self, values: dict, *, windows_setup: bool) -> dict:
        try:
            project = self._settings_project()
        except (OSError, ValueError):
            return {"ok": False, "error": "Open a project folder first."}
        with self._lock:
            if self._closing or self._active_work() or self._capsule_busy():
                return {"ok": False, "error": "Wait for the current operation before building an image."}
            if self._watch and self._watch["running"]:
                return {"ok": False, "error": "Stop watching tests before building an image."}
            if not windows_setup:
                blocker = iso_images.host_blocker(values.get("os"))
                if blocker:
                    return {"ok": False, "error": blocker}
            self._image_cancel.clear()
            self._image_build = {"state": "running", "stage": "preflight"}
            threading.Thread(target=self._build_image, args=(project, dict(values), windows_setup), daemon=True).start()
        return {"ok": True}

    def _capsule_busy(self) -> bool:
        return self._image_build["state"] == "running" or self._inspecting_capsule

    def _active_work(self) -> bool:
        return bool(self._active_job and self._jobs.get(self._active_job, {}).get("running"))

    def cancel_image_build(self) -> dict:
        with self._lock:
            if (self._image_build["state"] != "running"
                    or self._image_build.get("stage") in ("publication", "saving_setup", "quarantine")):
                return {"ok": False, "error": "The build can no longer be cancelled."}
            self._image_cancel.set()
            self._image_build["cancelling"] = True
        return {"ok": True}

    def _build_image(self, project, values: dict, windows_setup: bool = False) -> None:
        from argus.provisioning import ProvisioningCleanupError, ProvisioningError, load_environment_definition

        class BuildCancelled(Exception):
            pass

        def stage(name):
            with self._lock:
                if self._image_cancel.is_set():
                    raise BuildCancelled
                self._image_build["stage"] = name

        def sleep(seconds):
            if self._image_cancel.wait(seconds):
                raise BuildCancelled

        try:
            if windows_setup:
                from argus.gui import windows_guest

                # Installer output has no binding, credentials or publication
                # evidence. select_image cannot promote it to a runnable guest.
                result = windows_guest.run(values, stage=stage, sleeper=sleep)
                with self._lock:
                    self._image_build = result
                return
            writer, definition, definition_data, plan, binding = iso_images.prepare_build(
                values, on_stage=stage, sleeper=sleep,
            )
            # Validate the project's storage boundary before any VM work.
            _argus_root(project, create=True)
            directory = _argus_subdir(project, "environments")
            result = writer.provision(definition, plan)
            path = directory / f"{definition.environment_id}.yaml"
            content = yaml.safe_dump(definition_data, sort_keys=False, allow_unicode=True).encode("utf-8")
            try:
                _write_atomic(path, content, exclusive=True, shared=True)
            except FileExistsError:
                _spec_snapshot(path)
                if load_environment_definition(path).definition_sha256 != definition.definition_sha256:
                    raise ProvisioningError("The saved environment definition conflicts with the built image.")
            binding["environment_definition"] = str(path)
            output = {"state": "ready", "name": definition.name, "environment_id": definition.environment_id,
                      "image_sha256": result.manifest.image_sha256, "image_path": str(plan.image_path),
                      "evidence_run_id": result.manifest.evidence_run_id, "binding": binding}
        except BuildCancelled:
            output = {"state": "cancelled"}
        except ProvisioningCleanupError as exc:
            output = {"state": "recovery_required", "error": str(exc)}
        except ProvisioningError as exc:
            output = {"state": "error", "error": str(exc)}
        except ValueError as exc:
            output = {"state": "error", "error": str(exc)}
        except Exception:
            output = {"state": "error", "error": "Image build could not finish. Check the selected files, folders, and hypervisor."}
        with self._lock:
            self._image_build = output

    def select_image(self, revision: str, inputs: Optional[dict] = None) -> dict:
        """Verify a published image and bind it to the project without starting a VM."""
        from argus.capsule.base import CapsuleError
        from argus.provisioning import ProvisioningError

        try:
            project = self._settings_project()
            with self._lock:
                path, current, data = self._settings_snapshot(project)
                if revision != current:
                    return {"ok": False, "error": "Settings changed. Reopen Settings and try again."}
                if inputs is None:
                    binding = self._image_build.get("binding")
                    if not binding:
                        return {"ok": False, "error": "Build or select a published image first."}
                else:
                    fields = ("environment_definition", "image_cache_root", "provisioning_evidence_root", "vm_root",
                              "provider", "image_format", "switch_name", "libvirt_qemu_group")
                    binding = {key: str(inputs.get(key) or "").strip() for key in fields}
                raw = (yaml.safe_load(data) or {}) if current else project_settings.new_project_settings()
            token_ref = project_settings.select_published_image(raw, binding, project.project_dir)
            cfg = config_from_mapping(project.project_dir, raw)
            env = cfg.make_execution_environment("cli", "capsule")
            if env.environment_type != "capsule":
                return {"ok": False, "error": "The administrator has locked this app to Local execution."}
            env._validate_provider_host_platform(env.provider)
            env._validate_provisioned_security()
            with self._lock:
                if self._settings_snapshot(project)[1] != current:
                    return {"ok": False, "error": "Settings changed during verification. Reopen Settings and try again."}
                _argus_root(project, create=True)
                backup = _keep_commented_copy(data, "config.yaml")
                _write_atomic(path, yaml.safe_dump(raw, sort_keys=False, allow_unicode=True).encode(),
                              exclusive=not current, shared=True)
                self._session["capsule_provider"] = None
                if token_ref.startswith(desktop_secret_scope(project.project_dir) + "capsule/"):
                    try:
                        ArgusSecretStore().delete(token_ref)
                    except (OSError, SecretStoreError):
                        pass  # nothing refers to it any more
        except (ProvisioningError, CapsuleError) as exc:
            return {"ok": False, "error": str(exc)}
        except (OSError, ValueError, RuntimeError, TypeError, AttributeError, yaml.YAMLError):
            return {"ok": False, "error": "Argus could not verify the published image and its evidence. Check the selected files and provider policy."}
        return {**self.desktop_settings(), **({"backup": str(backup)} if backup else {})}

    def inspect_failure_capsule(self, result_key: str) -> dict:
        """Reconnect for one observation and return the same VM to quarantine."""
        with self._lock:
            if self._closing or self._active_work() or self._capsule_busy():
                return {"ok": False, "error": "Wait for the active operation to finish."}
            self._inspecting_capsule = True
        try:
            cfg = self._config()
            data = (self._history_result(result_key[8:]) if result_key.startswith("history:")
                    else self._results.get(result_key) or self._saved_result(result_key))
            failure = (data or {}).get("failure_capsule")
            if not isinstance(failure, dict) or not failure.get("capsule_id"):
                return {"ok": False, "error": "This run has no retained Capsule with secure reconnect support."}
            # Older manual images do not own a project-scoped control registry.
            control_raw = cfg.execution.capsule.control_root
            control = Path(control_raw).expanduser()
            if not control.is_absolute():
                control = cfg.project_dir / control
            if (
                not control_raw
                or not cfg.execution.capsule.environment_definition
                or not control.resolve().is_relative_to(cfg.argus_dir.resolve())
            ):
                return {"ok": False, "error": "Select the matching verified image and project Capsule registry."}
            env = cfg.make_execution_environment(data["adapter"], "capsule", {"retain_on_failure": True})
            if env.environment_type != "capsule":
                return {"ok": False, "error": "This app is locked to Local execution."}
            path = Path(failure["root_dir"]) / "failure-capsule.json"
            if _redirected_entry(path.parent) or path.parent.resolve().parent != env.settings.resolved_vm_root:
                return {"ok": False, "error": "The retained Capsule is outside the verified VM storage folder."}
            env.restore_failure(path)
            env.reconnect_failure()
            screenshot = None
            title = ""
            try:
                obs = env.observe()
                if obs.screenshot_png and len(obs.screenshot_png) <= 10 * 1024 * 1024:
                    screenshot = base64.b64encode(obs.screenshot_png).decode("ascii")
                title = str(obs.window_title or "")[:200]
            except Exception:
                title = "The guest did not return an observation."
            finally:
                try:
                    env.record_failure("Desktop inspection completed")
                    env.close()
                except Exception:
                    return {"ok": False, "error": "Capsule quarantine could not be confirmed. Recovery is required."}
            retained = env.failure_capsule()
            return {"ok": True, "screenshot": screenshot, "title": title,
                    "generation": retained["failed_generation"], "capsule_id": retained["capsule_id"]}
        except Exception:
            return {"ok": False, "error": "Secure reconnect did not complete. Verify the matching image, host and Capsule ownership before retrying."}
        finally:
            with self._lock:
                self._inspecting_capsule = False

    def _session_view(self, cfg: ArgusConfig, environment: Optional[str] = None,
                      capsule_provider: Optional[str] = None) -> dict:
        """The effective environment, resolved the same way make_execution_environment does."""
        forced = _forced_environment()
        env = forced or environment or self._session["environment"] or cfg.execution.environment or "local"
        env = str(env).strip().lower()
        if env not in assistant.ENVIRONMENTS:
            raise EnvironmentConfigurationError(
                "execution.environment must be local or capsule. Correct .argus/config.yaml or choose a session environment.")
        cap = (capsule_provider or self._session["capsule_provider"] or os.environ.get("ARGUS_CAPSULE_PROVIDER")
               or cfg.execution.capsule.provider or "auto")
        cap = str(cap).strip().lower()
        if env == "capsule" and cap not in assistant.CAPSULE_PROVIDERS:
            raise EnvironmentConfigurationError(
                "Capsule provider must be auto, hyperv or libvirt. Correct execution.capsule.provider "
                "or ARGUS_CAPSULE_PROVIDER, or choose a session provider.")
        try:
            configured_retain = _env_bool("ARGUS_CAPSULE_RETAIN_ON_FAILURE",
                                          cfg.execution.capsule.retain_on_failure)
        except ValueError as exc:
            # Capsule setup parses this value even when the session overrides retention,
            # so an invalid value means no Capsule job can start: say so up front.
            if env == "capsule":
                raise EnvironmentConfigurationError(
                    f"{exc} Correct or unset ARGUS_CAPSULE_RETAIN_ON_FAILURE "
                    "(or execution.capsule.retain_on_failure).") from exc
            configured_retain = cfg.execution.capsule.retain_on_failure
        retain = self._session["retain"]
        if retain is None:
            retain = configured_retain
        return {"environment": env, "capsule_provider": cap, "retain": bool(retain),
                "memory": cfg.knowledge.enabled and bool(self._session["memory"]), "env_locked": forced is not None}

    def _job_environment(self, cfg: ArgusConfig, overrides: dict):
        """Return (env, capsule_provider, retain, error) for a new job."""
        requested = overrides.get("environment")
        if requested is not None:
            requested = str(requested).strip().lower()
            if requested not in assistant.ENVIRONMENTS:
                return None, None, None, "Execution environment must be local or capsule."
        try:
            s = self._session_view(cfg, requested, overrides.get("capsule_provider"))
        except EnvironmentConfigurationError as exc:
            return None, None, None, str(exc)
        env = requested or s["environment"]
        forced = _forced_environment()
        if forced and env != forced:
            return None, None, None, (
                f"ARGUS_EXECUTION_ENVIRONMENT={forced} is set for this app, so Argus can't run "
                f"this {env}. Unset it to choose the environment here.")
        cap = s["capsule_provider"]
        retain = overrides.get("retain", s["retain"])
        return env, cap, bool(retain), None

    @staticmethod
    def _env_label(env: str, cap: str) -> str:
        if env == "capsule":
            return f"Capsule · {_CAPSULE_LABELS.get(cap, cap)}"
        return "Local"

    def app_info(self) -> dict:
        try:
            cfg = self._config()
            if cfg.provider.type not in PROVIDER_TYPES:
                # Every route, run and roam constructs a provider first, so an unknown one
                # means nothing can work: report it instead of a ready session.
                raise ProviderConfigurationError(
                    f"Unknown model provider {cfg.provider.type!r}. Set provider (or ARGUS_PROVIDER) to one of: "
                    f"{', '.join(PROVIDER_TYPES)}.")
            s = self._session_view(cfg)
        except (OSError, ValueError, TypeError, AttributeError, yaml.YAMLError) as exc:
            required = self._project_required
            invalid_environment = isinstance(exc, EnvironmentConfigurationError)
            explained = invalid_environment or isinstance(exc, ProviderConfigurationError)
            return {
                "ok": False, "version": __version__, "project_required": required,
                "workspace_path": str(gui_state_root() / "My workspace") if required else "",
                "can_open_project": self._project_opener is not None,
                "project": str(self._project_dir or Path.cwd()) if not required else "",
                "project_name": "Open a project" if required else Path(self._project_dir or Path.cwd()).name,
                "initialized": False, "provider": "", "model": "Choose a project" if required else "Check configuration",
                "providers": [], "environment": None, "capsule_provider": "auto",
                "env_label": "Check environment" if invalid_environment else "Not ready",
                "env_locked": bool(os.environ.get("ARGUS_EXECUTION_ENVIRONMENT", "").strip()),
                "retain": False, "memory": True, "last_target": "",
                "tokens": self._usage_now(),
                "error": (str(exc) if explained else self._startup_error or "Open a folder to start testing. Each project keeps its own tests and conversations."
                          if required else "Could not load project settings (config.yaml). Open Settings to recover this project."),
            }
        return {
            "ok": True, "project_required": False, "can_open_project": self._project_opener is not None,
            "version": __version__,
            "project": str(cfg.project_dir),
            "project_name": cfg.project_dir.name,
            "initialized": cfg.argus_dir.is_dir(),
            "provider": cfg.provider.type,
            "model": cfg.provider.model,
            "providers": self._configured_providers(cfg),
            "model_credential_ready": cfg.provider.type == "ollama" or bool(cfg.provider.api_key or cfg.provider.account),
            "time_minutes": cfg.time_minutes,
            "max_tokens": cfg.max_tokens,
            "environment": s["environment"],
            "capsule_provider": s["capsule_provider"],
            "env_label": self._env_label(s["environment"], s["capsule_provider"]),
            "retain": s["retain"],
            "memory": s["memory"],
            "memory_enabled": cfg.knowledge.enabled,
            "last_target": self._last_target,
            "last_adapter": getattr(self, "_last_adapter", None),
            "tokens": self._usage_now(),
        }

    @staticmethod
    def _configured_providers(cfg: ArgusConfig) -> List[dict]:
        entries = cfg.raw.get("providers") or {}
        # The project's default provider may rely on implicit settings (no providers: entry);
        # it must stay selectable after the session switches away from it.
        default = str(cfg.raw.get("provider") or "ollama")
        out = []
        for name in PROVIDER_TYPES:
            entry = entries.get(name)
            if name not in (cfg.provider.type, default) and not isinstance(entry, dict):
                continue
            entry = entry if isinstance(entry, dict) else {}
            model = cfg.provider.model if name == cfg.provider.type else str(entry.get("model") or "")
            if name == "ollama":
                note = "Ollama endpoint"
            elif name == "chatgpt":
                note = "Uses your ChatGPT plan"
            elif entry.get("base_url"):
                note = "OpenAI-compatible · base_url"
            elif entry.get("api_key_env"):
                note = str(entry["api_key_env"])
            else:
                note = "configured"
            out.append({"type": name, "model": model, "note": note,
                        "current": name == cfg.provider.type})
        return out

    def set_provider(self, name: str) -> dict:
        cfg = self._config()
        names = [p["type"] for p in self._configured_providers(cfg)]
        if name not in names:
            return {"ok": False, "error": f"'{name}' is not configured in .argus/config.yaml"}
        pinned = (os.environ.get("ARGUS_PROVIDER") or "").strip()
        if pinned and name != pinned:
            return {"ok": False, "error": (
                f"ARGUS_PROVIDER={pinned} pins this app to {pinned}. "
                "Unset it before switching providers in the GUI.")}
        # Load and check the candidate before making it current: a malformed entry must
        # not become the session provider, or every later _config() would fail with it.
        previous = self._session["provider"]
        try:
            self._config(provider=name)
        except (OSError, ValueError, TypeError, AttributeError):
            return {"ok": False, "error": (
                f"The '{name}' entry in .argus/config.yaml isn't valid, so the session stays on "
                f"{cfg.provider.type}. Fix that provider's settings and try again.")}
        self._session["provider"] = name
        info = self.app_info()
        if not info.get("ok"):
            self._session["provider"] = previous
            return {"ok": False, "error": info.get("error") or f"'{name}' isn't ready; the session provider is unchanged."}
        return {"ok": True, **info}

    def set_environment(self, environment: str, capsule_provider: Optional[str] = None) -> dict:
        if environment not in assistant.ENVIRONMENTS:
            return {"ok": False, "error": f"unknown environment {environment!r}"}
        if capsule_provider is not None and capsule_provider not in assistant.CAPSULE_PROVIDERS:
            return {"ok": False, "error": f"unknown Capsule provider {capsule_provider!r}"}
        try:
            forced = _forced_environment()
        except EnvironmentConfigurationError as exc:
            return {"ok": False, "error": str(exc)}
        if forced and environment != forced:
            return {"ok": False, "error": (
                f"ARGUS_EXECUTION_ENVIRONMENT={forced} is set for this app, so runs stay {forced}. "
                "Unset it to choose the environment here.")}
        previous = (self._session["environment"], self._session["capsule_provider"])
        self._session["environment"] = environment
        if capsule_provider:
            self._session["capsule_provider"] = capsule_provider
        info = self.app_info()
        if not info.get("ok"):
            # A rejected change must not linger as hidden session state the picker doesn't show.
            self._session["environment"], self._session["capsule_provider"] = previous
            return {"ok": False, "error": info.get("error") or "That environment isn't ready; the session is unchanged."}
        return {"ok": True, **info}

    def set_retain(self, on: bool) -> dict:
        self._session["retain"] = bool(on)
        return {"ok": True, **self.app_info()}

    def set_memory(self, on: bool) -> dict:
        self._session["memory"] = bool(on)
        return {"ok": True, **self.app_info()}

    def environment(self, preview_capsule: bool = False) -> dict:
        cfg = self._config()
        try:
            s = self._session_view(cfg, "capsule" if preview_capsule is True else None)
        except EnvironmentConfigurationError as exc:
            return {"ok": False, "label": "Check environment", "environment": None,
                    "env_locked": bool(os.environ.get("ARGUS_EXECUTION_ENVIRONMENT", "").strip()),
                    "rows": [{"k": "configuration", "v": "not ready"}],
                    "note": str(exc), "error": str(exc)}
        cc = cfg.execution.capsule
        if s["environment"] == "capsule":
            rows = [
                {"k": "environment", "v": "capsule · disposable VM"},
                {"k": "provider", "v": {
                    "auto": "auto · Hyper-V on Windows, libvirt/KVM on Linux",
                    "hyperv": "Hyper-V · Windows guest",
                    "libvirt": "libvirt/QEMU/KVM · Linux guest",
                }.get(s["capsule_provider"], s["capsule_provider"])},
                {"k": "image source", "v": "verified ISO-derived cache" if cc.environment_definition else "manually prepared image"},
                {"k": "image", "v": cc.image_cache_root if cc.environment_definition else (cc.image or "not configured")},
                {"k": "guest control", "v": ("fresh generation · exact TLS pin · rotated bearer" if cc.environment_definition
                                              else f"{cc.guest_transport} · session bearer rotation {'on' if cc.rotate_session_token else 'off'}")},
                {"k": "network", "v": cc.network_mode},
                {"k": "retain_on_failure", "v": "on · keeps a Failure Capsule" if s["retain"] else "off"},
            ]
            note = ("No silent fallback: if Capsule requirements aren't met, the run stops "
                    "instead of running locally.")
            if cc.environment_definition:
                rows.append({"k": "definition", "v": cc.environment_definition})
            try:
                # Factory inspection verifies configuration/cache without prepare,
                # provider commands, VM allocation or guest contact.
                env = cfg.make_execution_environment("cli", "capsule", {
                    "provider": s["capsule_provider"], "retain_on_failure": s["retain"],
                })
                env._validate_provider_host_platform(env.provider)
                if cc.environment_definition:
                    env._validate_provisioned_security()
                    rows.append({"k": "environment ID", "v": env.settings.environment_id})
                elif not env.settings.image or not Path(env.settings.image).is_file():
                    raise ValueError("Select an existing prepared virtual disk or a verified published image.")
                elif Path(env.settings.image).suffix.lower() == ".iso":
                    raise ValueError("Use Build from ISO for installation media.")
                elif not env.settings.guest_token:
                    raise ValueError("Save the prepared guest's control credential in Settings → Capsules.")
                elif env.settings.guest_transport == "https" and (
                    env.settings.resolved_guest_ca_cert is None or not env.settings.resolved_guest_ca_cert.is_file()
                ):
                    raise ValueError("Select the prepared guest's HTTPS CA certificate.")
                rows.append({"k": "configuration", "v": "verified · VM and guest readiness checked when a run starts"})
            except Exception as exc:
                rows.append({"k": "configuration", "v": "not ready"})
                note = f"{exc} No VM was created. " + note
        else:
            rows = [
                {"k": "environment", "v": "local · shared, non-isolated"},
                {"k": "Windows desktop input", "v": "semantic UI Automation (safe mode)"},
                {"k": "legacy physical input", "v": "off · explicit opt-in only"},
            ]
            note = "Fine for development. Use a Capsule when a test is destructive or production-bound."
        return {"label": self._env_label(s["environment"], s["capsule_provider"]),
                "rows": rows, "note": note, **s}

    # ---- chat ------------------------------------------------------------------

    def interpret(self, text: str, conversation: Optional[dict] = None) -> dict:
        """Turn a typed message into an intent for the UI to execute."""
        from argus.gui.conversation import local_request, recent_text

        text = (text or "").strip()
        if not text:
            return {"intent": "none", "args": {}}
        early = assistant.parse_project_free_slash(text)
        if early is not None:
            return early
        tests = self.list_tests()
        try:
            parsed = assistant.parse_slash(text, tests, self._last_target)
        except assistant.IntentError as exc:
            return {"intent": "error", "args": {"text": str(exc)}}
        if parsed is not None:
            return parsed

        chat = conversation if isinstance(conversation, dict) else {}
        local = local_request(text, chat, tests)
        if local:
            return assistant.confirmation(local)
        cfg = self._config()
        last_target = self._last_target
        if conversation is not None:
            previous = chat.get("last_action")
            last_target = ""
            if isinstance(previous, dict) and previous.get("intent") == "roam":
                args = previous.get("args")
                if isinstance(args, dict) and isinstance(args.get("target"), str):
                    last_target = args["target"]
        context = {
            "tests": [{"file": t["file"], "name": t["name"], "adapter": t["adapter"]} for t in tests],
            "last_target": last_target,
            "recent_messages": recent_text(chat),
            "providers": [p["type"] for p in self._configured_providers(cfg)],
            "has_draft": self._draft is not None,
            "has_failed_run": self._last_failed is not None,
            "environment": self._session_view(cfg)["environment"],
        }
        tracker = TokenTracker()
        try:
            provider = cfg.make_provider(tracker)
            # Free text proposes; it never runs, stops or changes anything by itself.
            return assistant.confirmation(assistant.route_with_llm(provider, text, context))
        except ProviderError as exc:
            return {"intent": "error", "args": {"text": (
                f"I couldn't reach {cfg.provider.type} ({exc}). "
                "Check your model in Settings. You can still open saved tests and Run history.")}}
        finally:
            self._charge(tracker, cfg)

    def help(self) -> dict:
        return {"groups": assistant.HELP_GROUPS}

    # ---- tests -----------------------------------------------------------------

    def list_tests(self) -> list:
        cfg = self._config()
        last: Dict[str, str] = {}
        for run in load_runs(cfg.project_dir, 100):
            last.setdefault(run.get("test_file", ""), run.get("status", ""))
        out = []
        for path in discover_tests(cfg.project_dir):
            entry = {"file": path.name, "name": path.stem, "steps": 0, "adapter": "?",
                     "error": None, "last": last.get(path.name)}
            try:
                spec = load_spec(path)
                entry.update(name=spec.name, steps=len(spec.steps), adapter=spec.adapter)
            except assistant.SPEC_ERRORS as exc:
                entry["error"] = str(exc)
            except OSError as exc:
                # A directory, dangling symlink or vanished file is one bad entry, not a failed list.
                entry["error"] = f"could not read {path.name}: {exc.strerror or exc}"
            out.append(entry)
        return out

    def _test_path(self, cfg: ArgusConfig, file_name: str) -> Optional[Path]:
        for path in discover_tests(cfg.project_dir):
            if path.name == file_name:
                return path
        return None

    def read_test(self, file_name: str) -> dict:
        cfg = self._config()
        path = self._test_path(cfg, file_name)
        if path is None:
            return {"ok": False, "error": "not found"}
        return {"ok": True, "content": path.read_text(encoding="utf-8")}

    def test_form(self, file_name: str = "", draft_id: str = "") -> dict:
        try:
            project = self._settings_project()
            revision = ""
            if draft_id:
                draft, error = self._get_draft(draft_id)
                if error:
                    for conversation in self.load_conversations():
                        if not isinstance(conversation, dict):
                            continue
                        draft = next((message.get("draft") for message in conversation.get("msgs", [])
                                      if isinstance(message, dict) and isinstance(message.get("draft"), dict)
                                      and message["draft"].get("id") == draft_id), None)
                        if draft:
                            break
                    if not draft or not isinstance(draft.get("yaml"), str) or len(draft["yaml"]) > 200000:
                        return {"ok": False, "error": "This draft could not be recovered. Draft the test again."}
                data = draft["yaml"]
            elif file_name:
                path = self._test_path(project, file_name)
                if path is None:
                    raise FileNotFoundError
                root = _argus_root(project, create=False)
                stamp, data = _spec_snapshot(root / path.name)
                revision = stamp[2]
                try:
                    data = data.decode("utf-8")
                except UnicodeDecodeError:
                    data = data.decode("cp1252")
            else:
                return {"ok": True, "form": test_editor.editor_view({
                    "target": {"adapter": "cli"}, "steps": [{"assert": {"exit_code_is": 0}}],
                })}
            parse_spec(data)
            return {"ok": True, "form": test_editor.editor_view(yaml.safe_load(data)),
                    "revision": revision, "file": file_name, "draft_id": draft_id}
        except (OSError, ValueError, TypeError, AttributeError, KeyError, yaml.YAMLError):
            return {"ok": False, "error": "Argus could not open this test in the editor. Create a replacement test or select another one."}

    def save_test_form(self, values: dict, file_name: str = "", revision: str = "",
                       draft_id: str = "") -> dict:
        try:
            project = self._settings_project()
            with self._lock:
                root = _argus_root(project, create=True)
                if file_name:
                    path = self._test_path(project, file_name)
                    if not path:
                        return {"ok": False, "error": "This test was removed. Reopen Tests to refresh the list."}
                    path = root / path.name
                    stamp, data = _spec_snapshot(path)
                    if not revision or revision != stamp[2]:
                        return {"ok": False, "error": "This test changed. Reopen it in the editor before saving."}
                    try:
                        previous = yaml.safe_load(data.decode("utf-8"))
                    except UnicodeDecodeError:
                        previous = yaml.safe_load(data.decode("cp1252"))
                else:
                    file_name = assistant.unique_file_name(
                        assistant.slug(values.get("name")) + ".test.yaml",
                        (path.name for path in root.iterdir()),
                    )
                    path = root / file_name
                    previous = {}
                content, spec = test_editor.serialize_test(values, previous)
                backup = _keep_commented_copy(data, file_name) if revision else None
                _write_atomic(path, content.encode("utf-8"), exclusive=not revision, shared=True)
                if draft_id and draft_id in self._drafts:
                    self._drafts[draft_id].update(saved=True, file=file_name)
        except (SpecError, ValueError) as exc:
            return {"ok": False, "error": str(exc)}
        except (OSError, TypeError, AttributeError, yaml.YAMLError):
            return {"ok": False, "error": "Could not save this test. Check the project folder and reopen the editor."}
        return {"ok": True, "file": file_name, "path": f".argus/{file_name}",
                "requires_model": spec.requires_model, "draft_id": draft_id,
                **({"backup": str(backup)} if backup else {})}

    def _get_draft(self, draft_id: Optional[str]):
        """Return (draft, error). With an id, only that draft; without one, the latest."""
        if draft_id:
            draft = self._drafts.get(draft_id)
            if draft is None:
                return None, ("That draft is from an earlier session, so I no longer have it. "
                              "Ask me to write it again, then save that one.")
            return draft, None
        if self._draft is None:
            return None, "There's no drafted test yet. Ask me to write one first."
        return self._draft, None

    def _keep_draft(self, draft: dict) -> dict:
        draft["id"] = uuid.uuid4().hex[:12]
        self._drafts[draft["id"]] = draft
        self._draft = draft
        return draft

    def dry_run(self, tests="all", draft_id: Optional[str] = None) -> dict:
        cfg = self._config()
        items = []
        if tests == "draft":
            d, err = self._get_draft(draft_id)
            if err:
                return {"ok": False, "error": err}
            items.append({"file": d["file"], "adapter": d["adapter"], "launch": d.get("launch", ""),
                          "steps": d["steps"], "error": None})
            return {"ok": True, "items": items, "draft_id": d.get("id")}
        paths = discover_tests(cfg.project_dir)
        if tests != "all":
            wanted = set(tests or [])
            paths = [p for p in paths if p.name in wanted]
        if not paths:
            return {"ok": False, "error": "No tests found in .argus/ — try /init to create an example."}
        for path in paths:
            try:
                spec = load_spec(path)
            except assistant.SPEC_ERRORS as exc:
                items.append({"file": path.name, "adapter": "?", "launch": "", "steps": [], "error": str(exc)})
                continue
            except OSError as exc:
                # A directory, dangling link or vanished file is one bad item, not a failed dry run.
                items.append({"file": path.name, "adapter": "?", "launch": "", "steps": [],
                              "error": f"could not read {path.name}: {exc.strerror or exc}"})
                continue
            items.append({"file": path.name, "adapter": spec.adapter, "launch": spec.launch,
                          "steps": assistant.describe_steps(spec.steps), "error": None})
        return {"ok": True, "items": items}

    def draft_test(self, description: str) -> dict:
        cfg = self._config()
        tracker = TokenTracker()
        try:
            provider = cfg.make_provider(tracker)
            existing = [p.name for p in discover_tests(cfg.project_dir)]
            draft = assistant.draft_spec(provider, description, existing)
        except ProviderError as exc:
            return {"ok": False, "error": f"The model couldn't draft a test: {exc}"}
        finally:
            self._charge(tracker, cfg)
        draft["saved"] = False
        if draft["ok"]:
            self._keep_draft(draft)
        return draft

    def save_test(self, draft_id: Optional[str] = None) -> dict:
        """Save a draft (the one shown on the card, else the latest) as ``.argus/<file>``.

        Never overwrites an existing file.
        """
        cfg = self._config()
        draft, err = self._get_draft(draft_id)
        if err:
            return {"ok": False, "error": err}
        if draft.get("saved"):
            return {"ok": True, "path": f".argus/{draft['file']}", "file": draft["file"],
                    "draft_id": draft.get("id")}
        content, file_name = draft["yaml"], draft["file"]
        name = Path(str(file_name or "")).name
        if not name.endswith(".test.yaml") or name != file_name or name.startswith("."):
            return {"ok": False, "error": "Test files must be named <name>.test.yaml."}
        try:
            if test_editor.has_draft_placeholder(parse_spec(content)):
                return {"ok": False, "error": "Open this draft in the editor and fill in the expected values."}
        except assistant.SPEC_ERRORS as exc:
            return {"ok": False, "error": f"The spec doesn't parse: {exc}"}
        try:
            argus_dir = _argus_root(cfg, create=True)
            dest = argus_dir / name
            with open(dest, "x", encoding="utf-8") as fh:  # exclusive create: never overwrite
                fh.write(content)
        except FileExistsError:
            return {"ok": False, "error": f".argus/{name} already exists; I won't overwrite it."}
        except OSError as exc:
            return {"ok": False, "error": f"Could not save the test: {exc}"}
        draft["saved"] = True
        return {"ok": True, "path": f".argus/{name}", "file": name, "draft_id": draft.get("id")}

    def init_project(self) -> dict:
        cfg = self._config()
        _argus_root(cfg, create=True)
        notes = {"config.yaml": "provider, budgets, execution, knowledge",
                 "smoke.test.yaml": "CLI smoke test · no model calls required",
                 "runs": "run results + ATES evidence", "roam": "roam reports + regression stubs"}
        existed = {name for name in notes if (cfg.argus_dir / name).exists()}
        defaults = yaml.safe_dump(project_settings.new_project_settings(), sort_keys=False)
        path = init_project(cfg.project_dir, create_example=False, config_text=defaults)
        sample = {
            "name": "CLI smoke test", "target": {"adapter": "cli", "launch": (
                "cmd.exe /d /c echo Argus is ready" if os.name == "nt" else "/bin/echo Argus is ready")},
            "steps": [{"assert": {"exit_code_is": 0}}, {"assert": {"stdout_contains": "Argus is ready"}}],
        }
        try:
            with (path / "smoke.test.yaml").open("x", encoding="utf-8") as handle:
                yaml.safe_dump(sample, handle, sort_keys=False)
        except FileExistsError:
            pass
        files = [
            {"path": f".argus/{name}" + ("/" if (path / name).is_dir() else ""), "note": note,
             "created": name not in existed}
            for name, note in notes.items() if (path / name).exists()
        ]
        return {"ok": True, "path": str(path), "files": files}

    # ---- jobs: run / roam ------------------------------------------------------

    def _begin_job(self, job: dict) -> Optional[str]:
        with self._lock:
            if self._capsule_busy():
                return "Wait for the Capsule operation to finish."
            if self._closing:
                return "This window is closing. Reopen the project to start another job."
            if self._active_job and self._jobs[self._active_job]["running"]:
                return "Argus is already running something. Stop it first, or wait for it to finish."
            self._stop.clear()
            self._jobs[job["id"]] = job
            self._active_job = job["id"]
            self._latest_screenshot = None
            self._latest_screenshot_ts = 0.0
        return None

    def run_tests(self, tests="all", overrides: Optional[dict] = None, own_files_only: bool = False) -> dict:
        """Start running ``tests`` ("all" or a list of file names) in one background job.

        ``own_files_only`` (always on for watch-started runs) parses each spec from one
        attested read of the project's own file, so a link swapped in after the watch
        scan is refused, never followed.
        """
        own_files_only = own_files_only or getattr(self._watch_scope, "active", False)
        cfg = self._config()
        overrides = overrides or {}
        paths = discover_tests(cfg.project_dir)
        if tests != "all":
            order = list(tests or [])
            by_name = {p.name: p for p in paths}
            missing = [n for n in order if n not in by_name]
            if missing:
                return {"ok": False, "error": (
                    f"Tests no longer available: {', '.join(missing)}. Nothing was run; refresh the Tests list and retry.")}
            paths = [by_name[n] for n in order]
        if not paths:
            return {"ok": False, "error": "No tests to run. Try /init to create an example."}
        env, cap, retain, err = self._job_environment(cfg, overrides)
        if err:
            return {"ok": False, "error": err}
        runs = []
        specs = {}
        for path in paths:
            try:
                spec = _load_own_spec(path) if own_files_only else load_spec(path)
                specs[len(runs)] = spec
                steps = [{"text": st.describe() if isinstance(st, AssertStep) else st.text,
                          "kind": st.kind} for st in spec.steps]
                runs.append({"file": path.name, "name": spec.name, "adapter": spec.adapter,
                             "requires_model": spec.requires_model,
                             "launch": spec.launch, "planned": steps, "steps": [],
                             "status": "queued", "result": None, "key": None, "notes": []})
            except assistant.SPEC_ERRORS as exc:
                runs.append({"file": path.name, "name": path.stem, "adapter": "?", "launch": "",
                             "planned": [], "steps": [], "status": "error", "result": None,
                             "key": None, "notes": [f"spec error: {exc}"]})
            except OSError as exc:
                # A directory, dangling link or vanished file fails only its own run.
                runs.append({"file": path.name, "name": path.stem, "adapter": "?", "launch": "",
                             "planned": [], "steps": [], "status": "error", "result": None,
                             "key": None, "notes": [f"could not read {path.name}: {exc.strerror or exc}"]})
        job = {"id": uuid.uuid4().hex[:12], "kind": "run", "running": True, "runs": runs,
               "memory": cfg.knowledge.enabled and bool(self._session["memory"]),
               "env": env, "capsule_provider": cap, "retain": retain,
               "env_label": self._env_label(env, cap),
               "provider_type": cfg.provider.type,
               "provider": f"{cfg.provider.type}:{cfg.provider.model}",
               "action": "Starting…", "started_at": time.time(), "current": 0}
        err = self._begin_job(job)
        if err:
            return {"ok": False, "error": err}
        self._job_specs[job["id"]] = specs
        threading.Thread(target=self._run_worker, args=(job, cfg), daemon=True).start()
        return {"ok": True, "job": self.job_status(job["id"])}

    def _run_worker(self, job: dict, cfg: ArgusConfig) -> None:
        try:
            for index, run in enumerate(job["runs"]):
                job["current"] = index
                if run["status"] == "error":
                    self._record_run_error(job, run, run["notes"][-1] if run["notes"] else "run setup failed")
                    continue
                if self._stop.is_set():
                    run["status"] = "stopped"
                    continue
                self._execute_run(job, run, self._job_specs.get(job["id"], {}).get(index), cfg)
        finally:
            self._job_specs.pop(job["id"], None)
            self._job_vision.pop(job["id"], None)
            job["ended_at"] = time.time()
            job["running"] = False
            job["action"] = "Finished"
            self._retire_finished_job(job["id"])

    def _execute_run(self, job: dict, run: dict, spec, cfg: ArgusConfig) -> None:
        """Run ``spec`` — parsed when the job was created, so edits made meanwhile don't apply."""
        from argus.adapters import AdapterError
        from argus.engine.runner import run_test

        run["status"] = "running"
        job["action"] = f"Launching {run['launch']}"
        tracker = TokenTracker()
        self._job_tracker = tracker
        self._job_trackers.setdefault(job["id"], []).append(tracker)
        ks = None
        adapter = None
        try:
            ks = cfg.make_knowledge_store() if job["memory"] else None
            self._active_ks = ks
            if spec is None:
                raise SpecError(f"{run['file']} could not be parsed when the run started")
            if test_editor.has_draft_placeholder(spec):
                raise SpecError("Edit this test and fill in its expected values before running it.")
            # Assertions do not need credentials, a provider SDK, or a model probe.
            provider = (cfg.make_provider(tracker) if spec.requires_model
                        else _AssertionProvider("structured-checks", tracker))
            # Each test gets a fresh provider (for its own token tracker), but the model's
            # capabilities don't change within a job: probe vision once, not per test.
            if job["id"] in self._job_vision and hasattr(provider, "_vision"):
                provider._vision = self._job_vision[job["id"]]
            capsule = ({"provider": job["capsule_provider"], "retain_on_failure": job["retain"]}
                       if job["env"] == "capsule" else None)
            environment = cfg.make_execution_environment(spec.adapter, job["env"], capsule)
            if test_editor.form_adapter(spec.adapter) == "cli" and job["env"] == "local":
                setter = getattr(environment, "set_working_directory", None)
                if setter is not None:
                    setter(str(cfg.project_dir))
            adapter = _ScreenshotCapturingAdapter(environment, self)
            budget = _StoppableBudget(cfg.make_budget(tracker), self._stop)

            def on_step(sr) -> None:
                step = dict(vars(sr))
                run["steps"].append(step)
                job["action"] = (sr.actions[-1] if sr.actions else sr.text)

            result = run_test(
                spec, provider, adapter, budget,
                on_step=on_step,
                warn=lambda msg: run["notes"].append(msg),
                knowledge_store=ks,
                project_dir=cfg.project_dir,
                verdict_policy=cfg.verdict_policy,
            )
            if spec.requires_model and isinstance(getattr(provider, "_vision", None), bool):
                self._job_vision[job["id"]] = provider._vision
            try:
                result.save(cfg.project_dir)
            except OSError as exc:
                run["notes"].append(f"could not save result: {exc}")
            data = result.to_dict()
            data["ates_run_id"] = getattr(result, "ates_run_id", None)
            data["kind"] = "run"
            key = data["ates_run_id"] or uuid.uuid4().hex
            run["key"] = key
            run["result"] = data
            run["status"] = _run_card_status(data)
            run["notes"].extend(_run_notes(data))
            with self._lock:
                self._results[key] = data
                self._last_finished = key
                if data["status"] != "pass":
                    self._last_failed = key
        except (SpecError, AdapterError, ProviderError, OSError, ValueError) as exc:
            run["status"] = "error"
            message = str(exc)
            run["notes"].append(message)
            self._record_run_error(job, run, message)
        except Exception as exc:  # e.g. a browser driver failing to start
            run["status"] = "error"
            message = f"{type(exc).__name__}: {exc}"
            run["notes"].append(message)
            self._record_run_error(job, run, message)
        finally:
            if ks is not None:
                job["stats"] = self.live_stats(run["launch"])
                try:
                    ks.close()
                except Exception:
                    run["notes"].append("Knowledge state could not be saved. Check the knowledge store before continuing.")
            self._active_ks = None
            self._job_tracker = None
            self._charge(tracker, cfg)

    def _record_run_error(self, job: dict, run: dict, message: str) -> None:
        """Make wrapper/setup failures the current explainable terminal result."""
        data = {
            "kind": "run",
            "test_file": run.get("file"),
            "status": "error",
            "error": message,
            "environment_type": job.get("env"),
            "steps": list(run.get("steps") or []),
            "ates_run_id": None,
        }
        key = "error-" + uuid.uuid4().hex
        run["key"] = key
        run["result"] = data
        with self._lock:
            self._results[key] = data
            self._last_finished = key
            self._last_failed = key

    def _record_roam_error(self, job: dict, message: str) -> None:
        """Make a failed roam the latest terminal result, so /evidence can't show an older job."""
        data = {"kind": "roam", "target": job.get("target"), "status": "error", "error": message,
                "ates_run_id": None, "findings": [], "report": None, "stopped_reason": message}
        key = "error-" + uuid.uuid4().hex
        job["key"] = key
        with self._lock:
            self._results[key] = data
            self._last_finished = key

    def start_roam(self, target: str, adapter: Optional[str] = None,
                   minutes: Optional[float] = None, memory: Optional[bool] = None,
                   overrides: Optional[dict] = None, launch_args: Optional[list] = None) -> dict:
        # pywebview uses parameter names verbatim in JavaScript. A parameter
        # called "arguments" would replace the entire native call's argument list.
        target = (target or "").strip()
        if not target:
            return {"ok": False, "error": "Tell Argus what to roam, e.g. notepad.exe or http://localhost:3000"}
        adapter = adapter or assistant.adapter_for(target)
        if adapter not in assistant.ADAPTERS:
            return {"ok": False, "error": f"unknown adapter {adapter!r}"}
        if adapter == "browser" and not target.lower().startswith("file://"):
            try:
                address = assistant.website_url(target)
            except assistant.IntentError as exc:
                return {"ok": False, "error": str(exc)}
            if not address:
                return {"ok": False, "error": "Enter a website address, such as https://example.org."}
            target = address
        try:
            target = test_editor.launch_target(adapter, target, launch_args)
        except SpecError as exc:
            return {"ok": False, "error": str(exc)}
        cfg = self._config()
        env, cap, retain, err = self._job_environment(cfg, overrides or {})
        if err:
            return {"ok": False, "error": err}
        s = self._session_view(cfg, env, cap)
        memory = s["memory"] if memory is None else cfg.knowledge.enabled and bool(memory)
        minutes = (cfg.time_minutes or 10) if minutes is None else minutes
        try:
            minutes = float(minutes)
        except (TypeError, ValueError, OverflowError):
            return {"ok": False, "error": "Roam duration must be positive, finite and at most 240 minutes."}
        if not math.isfinite(minutes) or not 0 < minutes <= 240:
            return {"ok": False, "error": "Roam duration must be positive, finite and at most 240 minutes."}
        job = {"id": uuid.uuid4().hex[:12], "kind": "roam", "running": True, "target": target,
               "adapter": adapter, "minutes": float(minutes), "memory": memory,
               "env": env, "capsule_provider": cap, "retain": retain,
               "env_label": self._env_label(env, cap),
               "provider_type": cfg.provider.type,
               "provider": f"{cfg.provider.type}:{cfg.provider.model}",
               "log": [], "findings": [], "report": None, "regressions": [], "status": "running",
               "action": f"Launching {target}", "started_at": time.time(), "key": None,
               "stopped_reason": ""}
        err = self._begin_job(job)
        if err:
            return {"ok": False, "error": err}
        self._last_target = target
        self._last_adapter = adapter
        threading.Thread(target=self._roam_worker, args=(job, cfg), daemon=True).start()
        return {"ok": True, "job": self.job_status(job["id"])}

    def _roam_worker(self, job: dict, cfg: ArgusConfig) -> None:
        from argus.adapters import AdapterError
        from argus.engine.roam import roam

        tracker = TokenTracker()
        self._job_tracker = tracker
        self._job_trackers.setdefault(job["id"], []).append(tracker)
        ks = None
        try:
            # Memory off means no cross-session memory at all: no graph retrieval and
            # nothing recorded under .argus/knowledge, not just no legacy memory_dir.
            ks = cfg.make_knowledge_store() if job["memory"] else None
            self._active_ks = ks
            provider = cfg.make_provider(tracker)
            capsule = ({"provider": job["capsule_provider"], "retain_on_failure": job["retain"]}
                       if job["env"] == "capsule" else None)
            environment = cfg.make_execution_environment(job["adapter"], job["env"], capsule)
            if test_editor.form_adapter(job["adapter"]) == "cli" and job["env"] == "local":
                setter = getattr(environment, "set_working_directory", None)
                if setter is not None:
                    setter(str(cfg.project_dir))
            adapter = _ScreenshotCapturingAdapter(environment, self)
            budget = _StoppableBudget(
                cfg.make_budget(tracker, time_minutes=job["minutes"]), self._stop
            )
            session_dir = _reserve_roam_dir(cfg)
            memory_dir = cfg.argus_dir / "roam" / "memory" if job["memory"] else None

            def on_event(line: str) -> None:
                log = job["log"]
                log.append(line)
                if len(log) > _MAX_LOG_LINES:
                    del log[: len(log) - _MAX_LOG_LINES]
                job["action"] = line

            session = roam(
                target=job["target"], provider=provider, adapter=adapter, budget=budget,
                session_dir=session_dir, on_event=on_event, stop_flag=self._stop.is_set,
                memory_dir=memory_dir, knowledge_store=ks, project_dir=cfg.project_dir,
            )
            job["findings"] = [
                {"title": f.title, "severity": f.severity, "expected": f.expected,
                 "actual": f.actual, "detail": f.detail}
                for f in session.findings
            ]
            report_path = session_dir / "report.md"
            job["report"] = _rel(cfg, report_path) if report_path.is_file() else None
            job["regressions"] = [_rel(cfg, p) for p in sorted(session_dir.glob("regression-*.test.yaml"))]
            job["stopped_reason"] = session.stopped_reason or ""
            job["actions_taken"] = sum("error" not in event for event in getattr(session, "actions", []))
            job["skipped_actions"] = getattr(session, "skipped_actions", 0)
            status = str(getattr(session, "execution_status", "") or "")
            job["status"] = _ROAM_STATUS.get(status, "unknown") if status else "done"
            data = {"kind": "roam", "target": job["target"], "status": job["status"],
                    "ates_run_id": getattr(session, "ates_run_id", None),
                    "findings": job["findings"], "report": job["report"],
                    "tokens": session.tokens, "stopped_reason": job["stopped_reason"]}
            key = data["ates_run_id"] or uuid.uuid4().hex
            job["key"] = key
            job["evidence_key"] = data["ates_run_id"]
            with self._lock:
                self._results[key] = data
                self._last_finished = key
        except (AdapterError, ProviderError, OSError, ValueError) as exc:
            job["log"].append(f"error: {exc}")
            job["status"] = "error"
            job["stopped_reason"] = str(exc)
            self._record_roam_error(job, str(exc))
        except Exception as exc:  # keep the UI honest instead of a silently dead thread
            job["log"].append(f"error: {type(exc).__name__}: {exc}")
            job["status"] = "error"
            job["stopped_reason"] = f"{type(exc).__name__}: {exc}"
            self._record_roam_error(job, job["stopped_reason"])
        finally:
            if ks is not None:
                job["stats"] = self.live_stats(job["target"])
                try:
                    ks.close()
                except Exception:
                    job["log"].append("Knowledge state could not be saved. Check the knowledge store before continuing.")
            self._active_ks = None
            self._job_tracker = None
            self._charge(tracker, cfg)
            job["ended_at"] = time.time()
            job["running"] = False
            job["action"] = "Session finished" if job["status"] == "done" else job["status"].capitalize()
            self._retire_finished_job(job["id"])

    def regression_stub(self, job_id: str, index: int = 0, path: Optional[str] = None) -> dict:
        """Load a roam finding's regression stub as a draft the user can save.

        A restored chat card outlives its in-memory job (app restart, bounded job list), so
        the card may pass the stub's path; it is accepted only as a roam regression file.
        """
        cfg = self._config()
        job = self._jobs.get(job_id)
        if job and job.get("kind") == "roam" and job.get("regressions"):
            index = max(0, min(int(index), len(job["regressions"]) - 1))
            relative = job["regressions"][index]
        elif isinstance(path, str) and path.strip():
            relative = path
        else:
            return {"ok": False, "error": "That roam didn't produce regression stubs."}
        candidate = Path(relative)
        if candidate.is_absolute() or not re.fullmatch(r"regression-.*\.test\.yaml", candidate.name):
            return {"ok": False, "error": "That isn't a roam regression stub."}
        try:
            path = (cfg.project_dir / candidate).resolve()
        except (OSError, RuntimeError):
            path = None
        if path is None or not path.is_relative_to((cfg.argus_dir / "roam").resolve()) or not path.is_file():
            return {"ok": False, "error": "The regression stub is no longer on disk."}
        existing = [p.name for p in discover_tests(cfg.project_dir)]
        draft = assistant.check_draft(path.read_text(encoding="utf-8"), existing)
        draft["file"] = assistant.unique_file_name(path.name, existing)
        draft["saved"] = False
        draft["from_finding"] = True
        if draft.get("ok"):
            self._keep_draft(draft)
        return draft

    def stop(self) -> dict:
        """Stop the active run or roam at the next step boundary, and any watch."""
        self._stop.set()
        if self._watch:
            self._watch["running"] = False
        return {"ok": True}

    def job_status(self, job_id: str) -> dict:
        job = self._jobs.get(job_id)
        if job is None:
            return {"ok": False, "error": "unknown job"}
        snap = _copy(job)
        snap["ok"] = True
        snap["tokens"] = self._job_tokens(job_id)
        return snap

    def _job_tokens(self, job_id: str) -> int:
        """Tokens used by this job's own model calls (not the whole session)."""
        return sum(t.snapshot()["total_tokens"] for t in self._job_trackers.get(job_id, []))

    def live(self) -> dict:
        """What the live-view panel shows: the active (or last) job."""
        job = self._jobs.get(self._active_job) if self._active_job else None
        if job is None:
            return {"has": False}
        out = {"has": True, "id": job["id"], "kind": job["kind"], "running": job["running"],
               "action": job.get("action", ""), "env_label": job["env_label"],
               "adapter": job.get("adapter") or "", "tokens": self._job_tokens(job["id"]),
               "screenshot_ts": self._latest_screenshot_ts}
        if job["kind"] == "run":
            run = job["runs"][min(job["current"], len(job["runs"]) - 1)]
            total = max(1, len(run["planned"]))
            out.update(title=run["file"], status=run["status"], adapter=run["adapter"],
                       progress=round(100 * min(len(run["steps"]), total) / total))
            target = run["launch"]
        else:
            target = job["target"]
            elapsed = time.time() - job["started_at"]
            out.update(title=job["target"], status=job["status"],
                       progress=round(min(100, 100 * elapsed / (job["minutes"] * 60)))
                       if job["running"] else 100)
        stats = self.live_stats(target) if job["running"] else (job.get("stats") or {})
        out.update(states=stats.get("states"), transitions=stats.get("transitions"),
                   bugs=stats.get("bugs"))
        return out

    # ---- live preview -------------------------------------------------------

    def capture_live(self, since: float = 0.0) -> dict:
        """Return the latest screenshot as base64 PNG, only if newer than ``since``."""
        png = self._latest_screenshot
        ts = self._latest_screenshot_ts
        if png is None or ts <= float(since or 0):
            return {"b64": None, "ts": ts}
        return {"b64": base64.b64encode(png).decode("ascii"), "ts": ts}

    def _set_screenshot(self, png: bytes) -> None:
        # A per-job version, not wall-clock time: a clock moving backwards must not make a
        # new screenshot look older than the one already shown. (The UI resets per job.)
        self._latest_screenshot = png
        self._latest_screenshot_ts += 1

    def live_stats(self, target: str = "") -> dict:
        """Return live knowledge counts for ``target`` from the active session's store."""
        ks = self._active_ks
        if ks is None or not target:
            return {"active": ks is not None}
        try:
            s = ks.get_stats(target).get(target, {})
        except Exception:
            return {"active": True}
        return {"active": True, "states": s.get("states", 0), "transitions": s.get("transitions", 0),
                "bugs": s.get("bugs", s.get("bug_nodes", 0))}

    # ---- watch ------------------------------------------------------------------

    def watch_start(self) -> dict:
        cfg = self._config()
        with self._lock:
            if self._closing:
                return {"ok": False, "error": "This window is closing. Reopen the project to start watching."}
            if self._watch and self._watch["running"]:
                return {"ok": True, "watch": _copy(self._watch)}
            seen = _test_versions(cfg.project_dir)
            # Don't clear self._stop here: a Stop must still reach an active job.
            self._watch = {"id": uuid.uuid4().hex[:12], "running": True,
                           "pattern": ".argus/*.test.yaml", "events": [], "settled_count": 0,
                           "started_at": time.time()}
            threading.Thread(target=self._watch_worker, args=(self._watch, cfg.project_dir),
                             kwargs={"initial_versions": seen},
                             daemon=True).start()
            return {"ok": True, "watch": _copy(self._watch)}

    def watch_stop(self) -> dict:
        if self._watch:
            self._watch["running"] = False
        return {"ok": True}

    def watch_status(self) -> dict:
        return _copy(self._watch) if self._watch else {"running": False, "events": []}

    def _watch_worker(self, watch: dict, project_dir: Path, poll: float = 1.0,
                      initial_versions: Optional[dict] = None) -> None:
        seen = dict(initial_versions) if initial_versions is not None else _test_versions(project_dir)
        pending: Dict[str, dict] = {}  # changed file -> its event, until it has been re-run
        while watch["running"]:
            time.sleep(poll)
            if not watch["running"]:
                break
            current = _test_versions(project_dir, seen)
            for name, m in current.items():
                if m is not None and seen.get(name) != m and name not in pending:
                    event = {"at": time.strftime("%H:%M:%S"), "file": name,
                             "status": "running", "summary": "re-running…"}
                    watch["events"].append(event)
                    pending[name] = event
            for name in sorted(set(seen) - set(current)):
                # A deleted spec has nothing to re-run; record it so the sidebar refreshes.
                event = pending.pop(name, None)
                if event is None:
                    event = {"at": time.strftime("%H:%M:%S"), "file": name, "status": "waiting"}
                    watch["events"].append(event)
                event["change"] = "removed"
                _settle_watch_event(watch, event, "removed", "spec removed")
            seen = current
            for name in list(pending):
                if not watch["running"]:
                    break
                event = pending[name]
                self._watch_scope.active = True
                try:
                    started = self.run_tests([name])
                finally:
                    self._watch_scope.active = False
                if not started.get("ok"):
                    active = self._jobs.get(self._active_job) if self._active_job else None
                    if self._capsule_busy() or (active and active["running"]):
                        # Another run, a roam or a Capsule operation holds the slot: keep the
                        # change, retry next poll.
                        event.update(status="waiting", summary="waiting for the current job to finish")
                        break
                    del pending[name]  # e.g. the spec was deleted: nothing to retry
                    _settle_watch_event(watch, event, "skipped", started.get("error", "not run"))
                    continue
                del pending[name]
                event.update(status="running", summary="re-running…")
                job = self._jobs[started["job"]["id"]]
                while job["running"]:
                    time.sleep(0.3)
                run = job["runs"][0]
                result = run.get("result") or {}
                steps = result.get("steps", [])
                passed = sum(1 for s in steps if s.get("status") == "pass")
                summary = (f"{passed}/{len(steps)} steps passed" if steps
                           else (run["notes"][-1] if run["notes"] else run["status"]))
                _settle_watch_event(watch, event, run["status"], summary)
                self._retire_watch_job(started["job"]["id"])
        for event in pending.values():
            _settle_watch_event(watch, event, "stopped", "watch stopped before re-run")

    def _retire_watch_job(self, job_id: str) -> None:
        """Bound the memory held by finished watch re-runs.

        Watch creates no run card, so only the newest few jobs (the live panel and the
        latest result) need to stay; older snapshots, trackers and results are dropped,
        except a result that explain/evidence still points at.
        """
        with self._lock:
            self._bound_jobs(self._watch_jobs, job_id, _WATCH_JOBS_KEPT)

    def _retire_finished_job(self, job_id: str) -> None:
        """Bound memory held by finished run and roam jobs in a long-running session.

        Saved cards keep their own snapshots, and a reload treats a job the backend no
        longer knows as finished, so only the newest jobs need to stay in memory.
        """
        with self._lock:
            self._bound_jobs(self._finished_jobs, job_id, _FINISHED_JOBS_KEPT)

    def _bound_jobs(self, order: List[str], job_id: str, limit: int) -> None:
        if job_id not in order:
            order.append(job_id)
        keep = []
        while len(order) > limit:
            old = order.pop(0)
            job = self._jobs.get(old)
            if old == self._active_job or (job is not None and job.get("running")):
                keep.append(old)
                continue
            self._jobs.pop(old, None)
            self._job_specs.pop(old, None)
            self._job_trackers.pop(old, None)
            runs = (job or {}).get("runs", []) or ([job] if job else [])
            for run in runs:
                key = run.get("key")
                if key and key not in (self._last_finished, self._last_failed):
                    self._results.pop(key, None)
        order[:0] = keep

    # ---- knowledge --------------------------------------------------------------

    def knowledge_tree(self, target: str = "") -> dict:
        from argus.gui.knowledge_tree import snapshot

        with self._lock:
            return snapshot(self, target)

    def knowledge(self, target: str = "") -> dict:
        with self._lock:
            return self._knowledge(target)

    def _knowledge(self, target: str = "") -> dict:
        from argus.knowledge.fingerprint import target_key

        cfg = self._config()
        kc = cfg.knowledge
        if kc.enabled and not kc.persist_dir and not cfg.argus_dir.is_dir():
            return {"ok": False, "error": "Set up this project with /init before inspecting its knowledge store."}
        try:
            ks = cfg.make_knowledge_store()
        except Exception as exc:  # optional extras may be missing
            return {"ok": False, "error": f"Knowledge store unavailable: {exc}"}
        if ks is None:
            return {"ok": False, "error": "The knowledge store is disabled or its extras aren't installed "
                                          "(pip install \"argus-app-testing[knowledge]\")."}
        try:
            describe = getattr(ks, "backend_info", None)
            info = describe() if callable(describe) else {}
            backend = info.get("label", "Knowledge store · capabilities not reported")
            if info.get("type") == "json" and kc.type in {"local", "docker", "qdrant", "external"}:
                backend += f" · fallback from {kc.type}"
            # List stored graphs from disk: get_stats(None) keys are Path.stem values
            # ("notepad-exe.graph"), which don't round-trip through the store.
            persist = cfg.knowledge_persist_dir() or cfg.argus_dir / "knowledge"
            targets = sorted(path.name[: -len(".graph.json")]
                             for path in persist.glob("*.graph.json"))
            target = (target or "").strip()
            requested = target
            if target and target_key(target) not in targets:
                target = _pick_target(target, targets) or target
            chosen = target or self._last_target or (targets[0] if targets else "")
            if not chosen:
                return {"ok": False, "error": "Argus hasn't learned anything yet. Roam an app to build its state graph."}
            if target_key(chosen) not in targets:
                # An inspection typo must not be presented as a learned target.
                known = f" Known targets: {', '.join(targets)}." if targets else ""
                return {"ok": False, "error": f"Argus has no knowledge for {chosen!r} yet.{known}"}
            s = ks.get_stats(chosen).get(chosen, {})
            launch_target = None
            if (requested and requested.casefold() != target_key(requested) and
                  target_key(requested) == target_key(chosen)):
                # A complete command/URL supplied by the user is usable; a graph
                # filename or a fuzzy match cannot reconstruct its launch target.
                launch_target = requested
            elif self._last_target and target_key(self._last_target) == target_key(chosen):
                launch_target = self._last_target
        finally:
            ks.close()
        return {"ok": True, "target": chosen, "launch_target": launch_target, "targets": targets, "backend": backend,
                "states": s.get("states", 0), "transitions": s.get("transitions", 0),
                "bugs": s.get("bugs", s.get("bug_nodes", 0)), "sessions": s.get("sessions", 0)}

    def knowledge_reset(self, target: str) -> dict:
        with self._lock:
            return self._knowledge_reset(target)

    def _knowledge_reset(self, target: str) -> dict:
        from argus.knowledge.fingerprint import target_key

        try:
            job = self._jobs.get(self._active_job) if self._active_job else None
            if self._closing or (job and job["running"]) or self._active_ks is not None:
                return {"ok": False, "error": "Wait for the current job to finish and its knowledge store to close before resetting knowledge."}
            cfg = self._config()
            kc = cfg.knowledge
            if not kc.enabled:
                return {"ok": False, "error": "The knowledge store is disabled. Enable it before resetting a target."}
            if not kc.persist_dir and not cfg.argus_dir.is_dir():
                return {"ok": False, "error": "Set up this project with /init before resetting its knowledge store."}
            persist = (cfg.knowledge_persist_dir() if kc.persist_dir else
                       _argus_subdir(cfg, "knowledge", create=False))
            key = target_key(target) if target and target.strip() else ""
            if not key:
                return {"ok": False, "error": f"Argus has no knowledge for {target!r} yet."}
            local = any((persist / f"{key}.{suffix}").exists()
                        for suffix in ("graph.json", "states.ndjson", "bugs.ndjson"))
            # Only a project that can hold vectors remotely is worth opening a store for
            # when nothing is on disk; otherwise an unknown target is refused untouched.
            remote_capable = kc.type in ("docker", "qdrant", "external") or (
                kc.type == "auto" and (cfg.argus_dir / "qdrant-data").is_dir())
            if not local and not remote_capable:
                return {"ok": False, "error": f"Argus has no knowledge for {target!r} yet."}
            ks = cfg.make_knowledge_store()
            if ks is None:
                return {"ok": False, "error": "The knowledge store is disabled. Enable it before resetting a target."}
            try:
                # An interrupted remote session can leave vectors with no local graph yet;
                # those must still be clearable, or later roams keep retrieving them.
                remote = getattr(ks, "has_remote_target", None)
                if not local and not (callable(remote) and remote(target)):
                    return {"ok": False, "error": f"Argus has no knowledge for {target!r} yet."}
                ks.clear_target(target)
            finally:
                ks.close()
            return {"ok": True, "target": target}
        except Exception as exc:
            return {"ok": False, "error": str(exc)}

    def knowledge_export(self, target: str) -> dict:
        with self._lock:
            # Stores rewrite graph files while they close; reading one mid-write could
            # export an empty or partial document, so wait like reset does.
            job = self._jobs.get(self._active_job) if self._active_job else None
            if self._closing or (job and job["running"]) or self._active_ks is not None:
                return {"ok": False, "error": "Wait for the current job to finish and its knowledge store to close before exporting knowledge."}
            return self._knowledge_export(target)

    def _knowledge_export(self, target: str) -> dict:
        from argus.knowledge.fingerprint import target_key
        from argus.knowledge.storage import read_project_knowledge_file
        from argus.ates.store import AtesStoreError

        cfg = self._config()
        key = target_key(target)
        kc = cfg.knowledge
        try:
            # The default store lives in the project, which may be untrusted: attest it.
            persist = (cfg.knowledge_persist_dir() if kc.persist_dir
                       else _argus_subdir(cfg, "knowledge", create=False))
            if kc.persist_dir:
                if has_redirected_ancestor(persist):
                    return {"ok": False, "error": f"{_rel(cfg, persist)} is a symlink or reparse point; Argus won't export it."}
                if (
                    not Path(kc.persist_dir).expanduser().is_absolute()
                    and not persist.resolve().is_relative_to(cfg.project_dir.resolve())
                ):
                    return {"ok": False, "error": f"{_rel(cfg, persist)} escapes the project directory."}
            graph = persist / f"{key}.graph.json"
            if is_redirected_path(graph):
                return {"ok": False, "error": f"{_rel(cfg, graph)} is a symlink or reparse point; Argus won't export it."}
            if not graph.is_file():
                return {"ok": False, "error": f"No graph for '{target}' yet."}
            if not graph.resolve().is_relative_to(persist.resolve()):
                return {"ok": False, "error": f"{_rel(cfg, graph)} escapes the knowledge directory."}
            data = (_read_nofollow(graph) if kc.persist_dir else
                    read_project_knowledge_file(cfg.project_dir, graph.name))
            dest = _argus_subdir(cfg, "exports") / f"{key}.graph.json"
            _write_atomic(dest, data)
        except (OSError, ValueError, AtesStoreError) as exc:
            return {"ok": False, "error": f"Could not export the graph: {exc}"}
        return {"ok": True, "path": _rel(cfg, dest), "target": target}

    # ---- evidence / explain -----------------------------------------------------

    def evidence(self, key: Optional[str] = None) -> dict:
        from argus.ates import FinalizationError, RunId, verify_finalized_run
        from argus.ates.store import _run_directory_key

        key = key or self._last_finished
        data = self._results.get(key) if key else None
        if not data and key:
            # A card restored from an earlier session carries its ATES run id; the evidence
            # is still on disk even though this process has no in-memory result for it.
            try:
                data = {"ates_run_id": str(RunId(key)), "test_file": key}
            except (TypeError, ValueError):
                data = None
        if not data:
            return {"ok": False, "error": "No finished run in this conversation yet. Every run writes "
                                          "canonical ATES evidence; run a test and I can show it."}
        run_id = data.get("ates_run_id")
        title = data.get("test_file") or data.get("target") or "run"
        if not run_id:
            return {"ok": False, "error": f"{title} finished without an ATES run id, so there's no evidence to verify."}
        cfg = self._config()
        try:
            runs_dir = _argus_subdir(cfg, "runs", create=False)
        except OSError as exc:
            return {"ok": False, "error": f"Could not verify ATES evidence safely: {exc}"}
        run_dir = runs_dir / _run_directory_key(RunId(run_id))
        if is_redirected_path(run_dir):
            return {"ok": False, "error": f"ATES evidence directory cannot be a symlink or reparse point: {_rel(cfg, run_dir)}/."}
        if not run_dir.is_dir():
            return {"ok": False, "error": f"No ATES evidence found for {run_id} under {_rel(cfg, run_dir.parent)}/."}
        out = {"ok": True, "title": title, "run_id": run_id, "path": _rel(cfg, run_dir) + "/",
               "verified": False, "rows": []}
        try:
            fin = verify_finalized_run(run_dir)
        except (FinalizationError, OSError, ValueError) as exc:
            out.update(state="invalid", headline="Evidence did not verify", detail=str(exc))
            return out
        try:
            manifest = json.loads(fin.evidence_manifest_bytes)
        except (AttributeError, TypeError, ValueError):
            out.update(state="invalid", headline="Verified manifest snapshot unavailable",
                       detail="Retry verification before viewing evidence metadata.")
            return out
        ev = manifest.get("evidence", {})
        artifacts = manifest.get("artifacts", [])
        out.update(
            verified=True, state=fin.trust_state.value,
            headline="Manifest verified · regenerated from canonical evidence",
            rows=[
                {"k": "effective status", "v": fin.outcome.effective_status.value},
                {"k": "ordered events", "v": str(ev.get("event_count", "?"))},
                {"k": "artifacts", "v": str(len(artifacts))},
                {"k": "evidence digest", "v": _short_digest(ev.get("sha256", ""))},
                {"k": "trust state", "v": fin.trust_state.value.replace("_", " ")},
                {"k": "report", "v": "derived from evidence, not the source of truth"},
            ],
            note=("Hashes detect corruption. Tamper-evidence needs an independent trust binding "
                  "such as a signature or immutable storage."),
        )
        return out

    def explain(self, key: Optional[str] = None, restored: Optional[dict] = None) -> dict:
        """Explain a failed run: ``key`` is an in-session result key or a history id from recent_runs.

        ``restored`` is the result saved on a conversation card. After a restart the new
        process has no in-memory result for that card's key (setup errors never reach disk),
        so the card's own result is used, reduced to the fields an explanation reads.
        """
        if key in self._removed_evidence:
            return {"ok": False, "error": "This result was deleted from Run history."}
        data = None
        if key and key.startswith("history:"):
            data = self._history_result(key[len("history:"):])
        else:
            key = key or self._last_failed
            data = self._results.get(key) if key else None
            if data is None and key and isinstance(restored, dict) and restored.get("kind") == "run":
                data = _restored_result(restored)
            if data is None and not key:
                for hid, run in self._history(20):
                    if run.get("status") != "pass":
                        data = dict(run, kind="run")
                        key = "history:" + hid
                        break
        if not data or data.get("kind") != "run":
            return {"ok": False, "error": "Nothing has failed in this conversation yet. Run a test and I "
                                          "can explain any failure step by step."}
        cfg = self._config()
        tracker = TokenTracker()
        try:
            provider = cfg.make_provider(tracker)
            text = assistant.explain_failure(provider, data)
        except ProviderError as exc:
            return {"ok": False, "error": f"The model couldn't explain it: {exc}"}
        finally:
            self._charge(tracker, cfg)
        # Evidence is verifiable for runs with an ATES run id: this session's, or a restored
        # card's (its key is that id). Persisted history rows don't carry one.
        evidence_key = key if data.get("ates_run_id") and (
            key in self._results or data.get("ates_run_id") == key) else None
        return {"ok": True, "text": text, "test": data.get("test_file"), "key": key,
                "evidence_key": evidence_key}

    # ---- providers / tokens / history -------------------------------------------

    def check_provider(self) -> dict:
        cfg = self._config()
        tracker = TokenTracker()
        try:
            provider = cfg.make_provider(tracker)
            status = provider.check_connection()
        except ProviderError as exc:
            status = {"ok": False, "detail": str(exc)}
        finally:
            self._charge(tracker, cfg)
        status["providers"] = self._configured_providers(cfg)
        status["provider"] = cfg.provider.type
        status["model"] = cfg.provider.model
        return status

    def _charge(self, tracker: TokenTracker, cfg: ArgusConfig) -> None:
        """Add one tracker's usage to this session and persist it exactly once."""
        snap = tracker.snapshot()
        if not snap["calls"]:
            return
        with self._lock:
            for k in self._usage:
                self._usage[k] += snap.get(k, 0)
        if cfg.argus_dir.is_dir():
            # persist() is a read-modify-write of usage.json; serialize it across threads.
            with self._persist_lock:
                try:
                    tracker.persist(cfg.project_dir)
                except OSError:
                    pass

    def _usage_now(self) -> dict:
        with self._lock:
            out = dict(self._usage)
        live = self._job_tracker
        if live is not None:
            snap = live.snapshot()
            for k in out:
                out[k] += snap.get(k, 0)
        return out

    def token_usage(self) -> dict:
        cfg = self._config()
        persisted = TokenTracker.load_persisted(cfg.project_dir)
        return {"session": self._usage_now(), "project": persisted,
                "provider": cfg.provider.type, "max_tokens": cfg.max_tokens}

    def _history(self, limit: int):
        """(id, result) pairs for persisted runs, newest first — the same files load_runs reads."""
        try:
            runs_dir = _argus_subdir(self._config(), "runs", create=False)
        except OSError:
            return []
        out = []
        for path in run_history_paths(runs_dir):
            if len(out) >= limit:
                break
            try:
                if is_redirected_path(path):
                    continue
                resolved = path.resolve(strict=True)
                resolved.relative_to(runs_dir)
                data = json.loads(resolved.read_text(encoding="utf-8"))
                if valid_run_history(data):
                    out.append((path.name, data))
            except (json.JSONDecodeError, OSError, ValueError):
                continue
        return out

    def _history_result(self, history_id: str) -> Optional[dict]:
        name = Path(history_id).name
        if name != history_id or not name.endswith(".json") or name.startswith("."):
            return None
        try:
            runs_dir = _argus_subdir(self._config(), "runs", create=False)
            path = runs_dir / name
            if is_redirected_path(path):
                return None
            resolved = path.resolve(strict=True)
            resolved.relative_to(runs_dir)
            data = json.loads(resolved.read_text(encoding="utf-8"))
        except (OSError, ValueError, json.JSONDecodeError):
            return None
        return dict(data, kind="run") if valid_run_history(data) else None

    def _saved_result(self, run_id: str) -> Optional[dict]:
        """The saved result behind a card from an earlier session, found by its ATES run id."""
        return next((data for _, data in self._history(200) if run_id and data.get("ates_run_id") == run_id), None)
    def _roam_result(self, name: str) -> Optional[dict]:
        """Read one completed session without following redirected project paths."""
        if not re.fullmatch(r"[0-9]{8}-[0-9]{6}(?:-[a-f0-9]{8})?", name):
            return None
        try:
            root = _argus_subdir(self._config(), "roam", create=False)
            folder = root / name
            path = folder / "session.json"
            if is_redirected_path(folder) or is_redirected_path(path) or not path.is_file():
                return None
            path.resolve(strict=True).relative_to(root)
            if path.stat().st_size > 32 * 1024 * 1024:
                return None
            data = json.loads(_read_nofollow(path))
            if (not isinstance(data, dict) or not isinstance(data.get("target"), str)
                    or not isinstance(data.get("actions"), list)
                    or not isinstance(data.get("findings"), list)
                    or not isinstance(data.get("tokens"), dict)
                    or not isinstance(data.get("stopped_reason"), str)
                    or not all(isinstance(a, dict) and isinstance(a.get("action"), dict)
                               and isinstance(a["action"].get("action"), str) for a in data["actions"])):
                return None
            for k in ("started_at", "duration_s"):
                if not isinstance(data.get(k), (int, float)) or not math.isfinite(data[k]) or data[k] < 0:
                    return None
            if not isinstance(data["tokens"].get("total_tokens", 0), int):
                return None
            status = data.get("execution_status")
            if not status:
                from argus.engine.roam_ates_impl import _attempt_status
                status = _attempt_status(data["stopped_reason"])
            data["status"] = _ROAM_STATUS.get(status, "unknown")
            data["completed"] = sum("error" not in a for a in data["actions"])
            data["skipped"] = sum("error" in a and a.get("skipped") is True for a in data["actions"])
            return data
        except (TypeError, ValueError, OSError, OverflowError, RecursionError):
            return None

    def _legacy_roam_keys(self) -> dict:
        # Before session.json carried an evidence ID, only the saved card had it.
        from argus.gui import history_cards

        keys = {}
        try:
            for name, key in history_cards.read_links(history_cards.link_file(self)).items():
                session = self._roam_result(name)
                if session and isinstance(key, str):
                    keys[(f".argus/roam/{name}/report.md", session["target"])] = key
        except (OSError, ValueError):
            pass
        for chat in self.load_conversations():
            if not isinstance(chat, dict) or not isinstance(chat.get("msgs"), list):
                continue
            for card in chat["msgs"]:
                if not isinstance(card, dict) or card.get("kind") != "roam":
                    continue
                snap = card.get("snap")
                if isinstance(snap, dict) and all(isinstance(snap.get(k), str) for k in ("report", "target", "key")):
                    keys[(snap["report"], snap["target"])] = snap["key"]
        return keys

    def _recent_roams(self, limit: int) -> list:
        from argus.ates import RunId

        try:
            names = sorted((p.name for p in _argus_subdir(self._config(), "roam", create=False).iterdir()),
                           reverse=True)
        except OSError:
            return []
        rows = []
        legacy = None
        for name in names:
            if len(rows) >= limit:
                break
            item = self._roam_result(name)
            if not item:
                continue
            key = item.get("ates_run_id")
            if not key:
                if legacy is None:
                    legacy = self._legacy_roam_keys()
                key = legacy.get((f".argus/roam/{name}/report.md", item["target"]))
            try:
                key = str(RunId(key)) if isinstance(key, str) else None
            except ValueError:
                key = None
            rows.append({
                "id": "roam:" + name, "kind": "roam", "test": "Roam · " + item["target"],
                "status": item["status"], "actions": item["completed"], "findings": len(item["findings"]),
                "skipped": item["skipped"],
                "steps": str(item["completed"]) + " actions", "duration": round(item["duration_s"], 1),
                "tokens": item["tokens"].get("total_tokens", 0), "provider": str(item.get("provider", "")),
                "started_at": item["started_at"], "evidence_key": key,
            })
        return rows

    def run_details(self, history_id: str) -> dict:
        """Read the recorded steps, never a newer version of the test file."""
        if isinstance(history_id, str) and history_id.startswith("roam:"):
            item = self._roam_result(history_id.removeprefix("roam:"))
            if not item:
                return {"ok": False, "error": "This session is no longer available. Refresh Run history."}
            notes = [item["stopped_reason"]] if item["stopped_reason"] else []
            if not item["completed"]:
                notes.append("No actions completed. Coverage is unverified.")
            if item["skipped"]:
                notes.append(f"{item['skipped']} requests skipped because the control was unavailable.")
            if item["status"] == "error" and item["stopped_reason"].startswith(("time budget", "token budget")):
                notes.append("The session reached its budget with an execution error. Review the actions and evidence.")
            return {
                "ok": True, "kind": "roam", "adapter": item.get("adapter"), "status": item["status"],
                "actions": item["completed"], "findings": len(item["findings"]), "notes": notes,
                "steps": [{"text": f"Action {i} · {event['action']['action']}",
                           "status": ("skipped" if event.get("skipped") is True else "error")
                           if "error" in event else "done"}
                          for i, event in enumerate(item["actions"], 1)],
            }
        if not isinstance(history_id, str) or not history_id.startswith("history:"):
            return {"ok": False, "error": "Select a saved run."}
        data = self._history_result(history_id.removeprefix("history:"))
        if not data:
            return {"ok": False, "error": "This run is no longer available. Refresh Run history."}
        steps = data.get("steps", [])
        return {
            "ok": True, "adapter": data.get("adapter"), "environment": data.get("environment_type"),
            "status": _run_card_status(data), "notes": _run_notes(data),
            "assertions": sum(s.get("kind") == "assert" and s.get("status") in {"pass", "fail"}
                              for s in steps),
            "actions": sum(len(s["actions"]) for s in steps if isinstance(s.get("actions"), list)),
            "steps": [{key: step.get(key) for key in ("text", "status", "note", "duration_s", "verdict")}
                      for step in steps],
        }

    def preview_run_history(self, history_id: str = "all") -> dict:
        from argus.gui.run_history import preview_run_history
        return preview_run_history(self, history_id)

    def delete_run_history(self, history_id: str = "", snapshot: str = "") -> dict:
        from argus.gui import history_cards, run_history
        with self._lock:
            result = run_history.delete_run_history(self, history_id, snapshot)
            if result.get("deleted"):
                history_cards.prune(self, result)
            return result

    def recent_runs(self, limit: int = 20) -> list:
        limit = max(0, min(int(limit), 500))
        rows = []
        for hid, r in self._history(limit):
            steps = r.get("steps", [])
            rows.append({
                "id": "history:" + hid,
                "test": r.get("test_file", "?"), "status": r.get("status", "?"),
                "steps": f"{sum(1 for s in steps if s.get('status') == 'pass')}/{len(steps)}",
                "duration": round(float(r.get("duration_s") or 0), 1),
                "tokens": (r.get("tokens") or {}).get("total_tokens", 0),
                "provider": r.get("provider", ""),
                "started_at": r.get("started_at") if isinstance(r.get("started_at"), (int, float)) else None,
                "evidence_key": r.get("ates_run_id"),
                "retained": isinstance(r.get("failure_capsule"), dict) and bool(r["failure_capsule"].get("capsule_id")),
            })
            unproven = count_verdicts(steps).get("unproven", 0)
            if unproven:
                rows[-1]["unproven"] = unproven
        # Preserve the scripted runner's canonical ordering even if wall time moved backwards.
        def timestamp(row):
            return row.get("started_at") or 0

        roams = sorted(self._recent_roams(limit), key=timestamp, reverse=True)
        return list(heapq.merge(rows, roams, key=timestamp, reverse=True))[:limit]

    # ---- conversations -----------------------------------------------------------

    def _conversation_key(self) -> str:
        if self._conversation_identity is None:
            self._conversation_identity = project_identity(self._conversation_project)
        return self._conversation_identity

    def load_conversations(self) -> list:
        if self._project_required:
            return []
        cfg = SimpleNamespace(project_dir=self._conversation_project)
        try:
            path = _conversation_path(cfg, identity=self._conversation_key())
            if is_redirected_path(path.parent) or is_redirected_path(path):
                return []
            if path.is_file():
                data = json.loads(path.read_text(encoding="utf-8"))
                return data if isinstance(data, list) else []

            # Preserve the known old per-user key without overwriting canonical
            # history or deleting any saved copy from another path spelling.
            legacy_key = _conversation_path(cfg, legacy=True)
            if (
                legacy_key != path
                and not is_redirected_path(legacy_key.parent)
                and not is_redirected_path(legacy_key)
                and legacy_key.is_file()
            ):
                data = json.loads(legacy_key.read_text(encoding="utf-8"))
                if isinstance(data, list):
                    data = data[:30]
                    with self._persist_lock:
                        if not path.exists():
                            _write_atomic(path, json.dumps(data).encode("utf-8"))
                    return data

            # One-time migration from the PR's earlier project-local location.
            # The legacy path is attested before reading and removed only after
            # the user-data copy succeeds.
            try:
                legacy = _argus_subdir(cfg, "gui", create=False) / "conversations.json"
            except OSError:
                return []
            if is_redirected_path(legacy) or not legacy.is_file():
                return []
            data = json.loads(legacy.read_text(encoding="utf-8"))
            if not isinstance(data, list):
                return []
            data = data[:30]
            _write_atomic(path, json.dumps(data).encode("utf-8"))
            try:
                legacy.unlink()
            except OSError:
                pass
            return data
        except (OSError, json.JSONDecodeError):
            return []

    def save_conversations(self, conversations: list, removing_chats: bool = False) -> dict:
        if self._project_required:
            return {"ok": False, "error": "Open a project folder before saving conversations."}
        try:
            path = _conversation_path(SimpleNamespace(project_dir=self._conversation_project),
                                      identity=self._conversation_key())
            if is_redirected_path(path.parent) or is_redirected_path(path):
                raise OSError("conversation store path cannot be a symlink or reparse point")
            with self._persist_lock:
                if removing_chats and path.is_file():
                    from argus.gui.history_cards import retain_links
                    retain_links(self, json.loads(_read_nofollow(path)))
                _write_atomic(path, json.dumps(_bounded_conversations(conversations)).encode("utf-8"))
        except (OSError, TypeError, ValueError):
            return {"ok": False, "error": "Could not save conversations. Check your user-data folder permissions and retry."}
        return {"ok": True}


def _bounded_conversations(conversations) -> list:
    """The newest 30 chats, plus any the UI flagged busy (a pending reply, job or watch).

    Busy chats are bounded by the work actually in flight; dropping one would lose the
    card a reload needs to reconnect its job or late response.
    """
    return [c for i, c in enumerate(list(conversations or []))
            if i < 30 or (isinstance(c, dict) and c.get("busy") is True)]


class _ScreenshotCapturingAdapter:
    """Thin wrapper that caches the latest screenshot for the live preview."""

    def __init__(self, inner, api: ArgusAPI) -> None:
        self._inner = inner
        self._api = api

    def __getattr__(self, name):
        return getattr(self._inner, name)

    def observe(self, include_screenshot: bool = True):
        obs = self._inner.observe(include_screenshot=include_screenshot)
        if obs.screenshot_png:
            self._api._set_screenshot(obs.screenshot_png)
        return obs

    def launch(self, target: str):
        return self._inner.launch(target)

    def act(self, action: dict) -> str:
        return self._inner.act(action)

    def close(self) -> None:
        return self._inner.close()


def _settle_watch_event(watch: dict, event: dict, status: str, summary: str) -> None:
    """Keep pending changes and a bounded completed history for saved cards."""
    if event.get("status") in {"running", "waiting"}:
        watch["settled_count"] = watch.get("settled_count", 0) + 1
    event.update(status=status, summary=summary)
    events = watch["events"]
    completed = [i for i, item in enumerate(events) if item.get("status") not in {"running", "waiting"}]
    discard = set(completed[:-200])
    if discard:
        events[:] = [item for i, item in enumerate(events) if i not in discard]


def _copy(value):
    return json.loads(json.dumps(value, default=str))


def _rel(cfg: ArgusConfig, path: Path) -> str:
    try:
        return Path(path).resolve().relative_to(cfg.project_dir.resolve()).as_posix()
    except ValueError:
        return str(path)


def _short_digest(digest: str) -> str:
    d = digest.split(":", 1)[-1]
    return f"sha256 · {d[:4]}…{d[-4:]}" if len(d) > 8 else (digest or "?")


def _pick_target(query: str, targets: List[str]) -> Optional[str]:
    if not query:
        return None
    q = query.lower().replace("https://", "").replace("http://", "")
    for t in targets:
        if t.lower() == query.lower():
            return t
    for t in targets:
        tl = t.lower()
        if q in tl or tl in q:
            return t
    return None


def _run_notes(data: dict) -> List[str]:
    notes = []
    env = data.get("environment_type") or "local"
    notes.append(f"Environment {env}" + (" · isolated" if data.get("isolated") else " · shared host"))
    if data.get("artifacts"):
        notes.append(f"Collected {len(data['artifacts'])} artifact(s) · SHA-256 hashed, bounded")
    fc = data.get("failure_capsule")
    if fc:
        notes.append(f"Failure Capsule kept: {fc.get('failure_id', fc.get('vm_name', 'retained'))} "
                     "(disk + config only, no live credentials)")
    if data.get("failure_capsule_error"):
        notes.append("Failure Capsule retention failed; the Capsule was preserved for recovery")
    if data.get("transfer_error"):
        notes.append(f"Transfer error: {data['transfer_error']}")
    if data.get("error"):
        notes.append(data["error"])
    warning = pass_warning(count_verdicts(data.get("steps") or []),
                           bool(data.get("verdict_policy_chosen")))
    if data.get("status") == "pass" and warning:
        notes.append(warning)
    return notes


def _conversation_path(cfg: ArgusConfig, *, legacy: bool = False, identity: Optional[str] = None) -> Path:
    """Per-user GUI state path, keyed by project without storing chats in its repo."""
    root = gui_state_root()

    project = (str(Path(cfg.project_dir).resolve()) if legacy else
               identity or project_identity(cfg.project_dir))
    project_key = hashlib.sha256(project.encode("utf-8")).hexdigest()[:24]
    directory = root / "projects" / project_key
    if has_redirected_ancestor(directory):
        raise OSError("conversation store path cannot be a symlink or reparse point")
    directory.mkdir(parents=True, exist_ok=True)
    dir_info = directory.lstat()
    if not stat.S_ISDIR(dir_info.st_mode) or is_redirected_stat(dir_info) or has_redirected_ancestor(directory):
        raise OSError("conversation store path cannot be a symlink or reparse point")
    return directory / "conversations.json"


def _argus_root(cfg: ArgusConfig, create: bool = False) -> Path:
    """Return an attested project-local ``.argus`` root."""
    project_root = Path(cfg.project_dir).resolve(strict=True)
    argus_dir = project_root / ".argus"
    try:
        if _redirected_entry(argus_dir):
            raise OSError(f".argus cannot be a symlink or reparse point: {argus_dir}")
    except FileNotFoundError:
        if not create:
            raise
    if create:
        argus_dir.mkdir(exist_ok=True)
    elif not argus_dir.is_dir():
        raise OSError("no .argus directory")
    if _redirected_entry(argus_dir):
        raise OSError(f".argus cannot be a symlink or reparse point: {argus_dir}")
    resolved = argus_dir.resolve(strict=True)
    try:
        resolved.relative_to(project_root)
    except ValueError as exc:
        raise OSError(f".argus escapes the project: {argus_dir}") from exc
    return resolved


def _argus_subdir(cfg: ArgusConfig, name: str, create: bool = True) -> Path:
    """``.argus/<name>`` inside the project, refusing symlinks that would redirect writes.

    Mirrors the runs-root attestation in argus.engine.results: a project may be untrusted,
    so neither ``.argus`` nor the subdirectory may point outside it.
    """
    project_root = Path(cfg.project_dir).resolve(strict=True)
    argus_dir = _argus_root(cfg, create=False)
    sub = argus_dir / name
    if is_redirected_path(sub):
        raise OSError(f".argus/{name} cannot be a symlink or reparse point: {sub}")
    if create:
        sub.mkdir(exist_ok=True)
    if sub.exists() and is_redirected_stat(sub.lstat()):
        raise OSError(f".argus/{name} cannot be a symlink or reparse point: {sub}")
    resolved = sub.resolve(strict=create)
    try:
        resolved.relative_to(project_root)
    except ValueError as exc:
        raise OSError(f".argus/{name} escapes the project: {sub}") from exc
    return resolved


def _reserve_roam_dir(cfg: ArgusConfig) -> Path:
    """A fresh ``.argus/roam/<stamp>-<id>`` directory owned by this roam alone.

    The engine writes fixed names (report.md, session.json, screenshots), so two roams
    started in the same second must never share a directory.
    """
    root = _argus_subdir(cfg, "roam")
    stamp = time.strftime("%Y%m%d-%H%M%S")
    for _ in range(10):
        candidate = root / f"{stamp}-{uuid.uuid4().hex[:8]}"
        try:
            candidate.mkdir()
        except FileExistsError:
            continue
        return candidate
    raise OSError("Could not reserve a unique roam directory")


def _restored_result(card_result: dict) -> dict:
    """The fields of a card's saved run result that an explanation uses, nothing else."""
    steps = [dict((k, st.get(k)) for k in ("index", "kind", "text", "status", "expected",
                                           "actual", "note", "actions"))
             for st in (card_result.get("steps") or [])[:200] if isinstance(st, dict)]
    out = {k: card_result.get(k) for k in ("test_file", "status", "error", "environment_type")}
    rid = card_result.get("ates_run_id")
    out.update(kind="run", steps=steps, ates_run_id=rid if isinstance(rid, str) else None)
    return out


def _read_nofollow(path: Path) -> bytes:
    """Read ``path`` without following a symlink planted in its place (O_NOFOLLOW)."""
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
    fd = os.open(path, flags)
    with os.fdopen(fd, "rb") as fh:
        return fh.read()


def _keep_copy(data: bytes, name: str) -> Path:
    """Keep a private copy of a project file in the user's own Argus folder."""
    from argus.capsule.permissions import ensure_private_directory

    folder = gui_state_root() / "settings-recovery"
    ensure_private_directory(folder)
    copy = folder / f"{time.strftime('%Y%m%d-%H%M%S')}-{uuid.uuid4().hex[:8]}-{name}"
    _write_atomic(copy, data, exclusive=True)
    return copy


def _keep_commented_copy(data: bytes, name: str) -> Optional[Path]:
    """Saving from a form rewrites the file and drops its comments, so keep them first."""
    from argus.capsule.base import CapsuleError

    if not re.search(rb"(?:^|\s)#", data):
        return None
    try:
        return _keep_copy(data, name)
    except CapsuleError as exc:
        raise OSError("the copy of the file could not be kept") from exc


def _create_exclusive(tmp: Path, path: Path, data: bytes, mode: int) -> None:
    """Move ``tmp`` to ``path`` without ever replacing a file that is already there."""
    try:
        os.link(tmp, path)
    except FileExistsError:
        raise
    except OSError:
        # Some drives, such as exFAT, have no hard links. An exclusive create still
        # never replaces a file; only a crash in the middle could leave a short one.
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0), mode)
        try:
            with os.fdopen(fd, "wb") as fh:
                fh.write(data)
                fh.flush()
                os.fsync(fh.fileno())
        except BaseException:
            os.unlink(path)
            raise
    os.unlink(tmp)


def _write_atomic(path: Path, data: bytes, *, exclusive: bool = False, shared: bool = False) -> None:
    """Replace ``path`` with ``data`` via a fresh, exclusively created temp file.

    The temp name is random and opened with O_EXCL (and O_NOFOLLOW where available), so a
    planted symlink is never followed; os.replace then swaps the directory entry itself.
    The file is private to the user unless ``shared``: project files keep the permissions
    they have, and a new one gets the user's usual permissions.
    """
    mode = 0o666 if shared else 0o600
    kept = None
    if shared and not exclusive:
        try:
            kept = stat.S_IMODE(path.lstat().st_mode) & 0o777
        except OSError:
            pass
    tmp = path.parent / f".{path.name}.{uuid.uuid4().hex}.tmp"
    flags = (os.O_WRONLY | os.O_CREAT | os.O_EXCL
             | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0))
    fd = os.open(tmp, flags, mode)
    try:
        with os.fdopen(fd, "wb") as fh:
            if kept is not None and hasattr(os, "fchmod"):
                os.fchmod(fh.fileno(), kept)
            fh.write(data)
            fh.flush()
            os.fsync(fh.fileno())
        if exclusive:
            _create_exclusive(tmp, path, data, mode)
        else:
            os.replace(tmp, path)
        if os.name != "nt":
            directory_fd = os.open(path.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
            try:
                os.fsync(directory_fd)
            finally:
                os.close(directory_fd)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def _run_card_status(data: dict) -> str:
    """Only a recorded user interruption can turn a run result into Stopped."""
    status = data["status"]
    steps = data.get("steps") or []
    stopped_check = "check not finished: stopped by you"
    waiting = [step for step in steps
               if step.get("status") == "error" and step.get("note") == stopped_check]
    if waiting:  # Stop came while an assert was waiting, so the run ended as an error.
        steps = [step for step in steps if step not in waiting]
    if ((status != "fail" and not (status == "error" and waiting)) or
            data.get("error") or data.get("transfer_error") or data.get("failure_capsule_error") or
            any(step.get("status") in ("fail", "error") for step in steps)):
        return status
    if waiting:
        return "stopped"
    for step in steps:
        note = step.get("note") or ""
        if (step.get("status") == "skipped" and note == "skipped: stopped by you"):
            return "stopped"
        marker = "run budget exhausted before teardown: stopped by you"
        if step.get("kind") == "teardown" and (note == marker or note.endswith("; " + marker)):
            return "stopped"
    return status


def _test_version(path: Path) -> tuple:
    """Hash a stable regular-file snapshot, including equal-size/mtime edits."""
    return _spec_snapshot(path)[0]


def _load_own_spec(path: Path):
    """Parse a spec from one attested read of the project's own file (never a link)."""
    if _redirected_entry(path.parent):
        raise OSError(".argus cannot be a symlink or reparse point")
    data = _spec_snapshot(path)[1]
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        text = data.decode("cp1252", errors="replace")
    return parse_spec(text, path=path)


def _spec_snapshot(path: Path) -> tuple:
    """(version, bytes) of a stable read of a regular, unlinked spec file."""
    if _redirected_entry(path):
        raise OSError("Test file cannot be a symlink or reparse point")
    flags = (os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NONBLOCK", 0) |
             getattr(os, "O_NOFOLLOW", 0))
    with os.fdopen(os.open(path, flags), "rb") as handle:
        before = os.fstat(handle.fileno())
        if not stat.S_ISREG(before.st_mode):
            raise OSError("Test file is not a regular file")
        digest = hashlib.sha256()
        chunks = []
        for chunk in iter(lambda: handle.read(65536), b""):
            digest.update(chunk)
            chunks.append(chunk)
        after = os.fstat(handle.fileno())
        named = os.lstat(path)  # the entry itself: a swapped-in link fails the identity check
        def metadata(value):
            return value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns
        # Windows fstat and path.stat can disagree on ctime's meaning. Compare
        # ctime only between handle snapshots; the named entry still binds the
        # identity, size and modification time of the bytes that were read.
        if (metadata(before) != metadata(after) or before.st_ctime_ns != after.st_ctime_ns or
                metadata(after) != metadata(named)):
            raise OSError("Test file changed while being read")
        return (after.st_mtime_ns, after.st_size, digest.hexdigest()), b"".join(chunks)


def _redirected_entry(path: Path) -> bool:
    """A symlink or Windows reparse point (junction, link) rather than the entry itself."""
    return is_redirected_stat(os.lstat(path))


def _test_versions(project_dir: Path, previous: Optional[dict] = None) -> Dict[str, Optional[tuple]]:
    """Versions of the project's own specs, for watch.

    A spec that is a link (or a linked .argus) points outside the project: edits to its
    target must never trigger a run, so it is listed without a version and never re-run.
    """
    out = {}
    try:
        if _redirected_entry(project_dir / ".argus"):
            return out
    except OSError:
        return out
    for path in discover_tests(project_dir):
        try:
            if _redirected_entry(path):
                out[path.name] = None
                continue
        except OSError:
            out[path.name] = (previous or {}).get(path.name)
            continue
        try:
            out[path.name] = _test_version(path)
        except OSError:
            # It was discovered, so an unreadable or changing file is not proven
            # deleted. Retain its last version and retry the read on the next poll.
            out[path.name] = (previous or {}).get(path.name)
    return out


def run_gui() -> None:
    import webview
    persist_lock = threading.Lock()
    windows = {}
    windows_lock = threading.RLock()

    def create_project_window(project=None):
        key = project_identity(project) if project is not None else None
        with windows_lock:
            if key in windows:
                existing = windows[key]
                existing.restore()
                existing.show()
                return existing
            lease = ProjectLease(project) if project is not None else None
            try:
                return build_window(project, key, lease)
            except BaseException:
                if lease:
                    lease.close()
                raise

    def build_window(project, key, lease):
        api = ArgusAPI(project, project_required=project is None)
        api._persist_lock = persist_lock
        window = webview.create_window(
            "Argus" + (f" · {project.name}" if project else ""),
            url=str(WEB_DIR / "index.html"), js_api=api,
            width=1440, height=900, min_size=(1024, 680), background_color="#FAF9F5",
        )

        def open_project(folder=None):
            if folder is None:
                selected = window.create_file_dialog(webview.FileDialog.FOLDER)
                if not selected:
                    return {"ok": True, "cancelled": True}
                folder = Path(selected[0]).resolve(strict=True)
            if not folder.is_dir():
                raise ValueError("not a directory")
            create_project_window(folder)
            return {"ok": True, "project": str(folder)}

        api._project_opener = open_project

        def pick_input(kind):
            filters = {
                "iso": "Installation media (*.iso)", "runtime": "Argus guest runtime (*.zip)",
                "disk": "Virtual disks (*.qcow2;*.raw;*.vhdx)",
                "ca": "Certificates (*.pem;*.crt;*.cer)",
                "definition": "Environment definitions (*.yaml;*.yml)",
            }
            if kind == "folder":
                selected = window.create_file_dialog(webview.FileDialog.FOLDER)
            else:
                file_types = (filters[kind], "All files (*.*)") if kind in filters else ()
                selected = window.create_file_dialog(webview.FileDialog.OPEN, file_types=file_types)
            return selected[0] if selected else None

        api._file_picker = pick_input
        close_state = {"ready": False, "attempt": None}

        def notify_failed():
            try:
                window.evaluate_js("window.dispatchEvent(new Event('argusclosesavefailed'))")
            except Exception:
                pass

        def begin_flush(attempt):
            def saved(result):
                with api._lock:
                    if close_state["attempt"] != attempt:
                        return
                    close_state["attempt"] = None
                    if not isinstance(result, dict) or result.get("ok") is not True:
                        api._closing = False
                        success = False
                    else:
                        close_state["ready"] = True
                        success = True
                timer.cancel()
                # EdgeChromium invokes promise callbacks on its UI thread.
                # Native window operations/evaluate_js must run off that thread.
                threading.Thread(target=window.destroy if success else notify_failed,
                                 daemon=True).start()

            timer = threading.Timer(30, lambda: saved({"ok": False}))
            timer.daemon = True
            timer.start()
            try:
                window.evaluate_js("flushConversationsForClose()", callback=saved)
            except Exception:
                saved({"ok": False})

        def closing():
            with api._lock:
                if close_state["ready"]:
                    return True
                if close_state["attempt"] is not None:
                    return False
                if (api._ollama.status().get("job") or {}).get("running"):
                    def notify_downloading():
                        try:
                            window.evaluate_js("window.dispatchEvent(new Event('argusollamabusy'))")
                        except Exception:
                            pass
                    threading.Thread(target=notify_downloading, daemon=True).start()
                    return False
                if api._capsule_busy():
                    def notify_capsule_busy():
                        try:
                            window.evaluate_js("window.dispatchEvent(new Event('arguscapsulebusy'))")
                        except Exception:
                            pass
                    threading.Thread(target=notify_capsule_busy, daemon=True).start()
                    return False
                job = api._jobs.get(api._active_job) if api._active_job else None
                if job and job.get("running"):
                    api.stop()
                    blocked = True
                else:
                    api._closing = True
                    api.watch_stop()
                    attempt = uuid.uuid4().hex
                    close_state["attempt"] = attempt
                    blocked = False
            if blocked:
                def notify_blocked():
                    try:
                        window.evaluate_js("window.dispatchEvent(new Event('arguscloseblocked'))")
                    except Exception:
                        # A reloading/unavailable WebView must not bypass teardown.
                        pass
                threading.Thread(target=notify_blocked, daemon=True).start()
                return False
            # The native closing event must return before JS calls back into Python.
            threading.Thread(target=begin_flush, args=(attempt,), daemon=True).start()
            return False

        def closed():
            api._ollama.close()
            with windows_lock:
                if key is not None and windows.get(key) is window:
                    del windows[key]
                if lease:
                    lease.close()

        window.events.closing += closing
        window.events.closed += closed
        if key is not None:
            windows[key] = window
        return window

    current = Path.cwd().resolve()
    try:
        create_project_window(current if (current / ".argus").is_dir() else None)
    except ProjectInUse as exc:
        launcher = create_project_window()
        launcher._js_api._startup_error = str(exc)
    webview.start()
