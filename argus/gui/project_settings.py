"""Desktop forms for the shared project configuration."""

from __future__ import annotations

from dataclasses import asdict
from ipaddress import ip_address, ip_network
import math
import os
import sys
from pathlib import Path
from urllib.parse import urlsplit

import yaml

from argus._path_safety import has_redirected_ancestor
from argus.config import (
    DEFAULT_CONFIG, _default_model, _resolve_api_key, _stored_api_key, config_from_mapping,
)
from argus.knowledge.embeddings import local_ollama_url
from argus.providers.registry import PROVIDER_TYPES

PROVIDER_NAMES = {
    "chatgpt": "ChatGPT plan",
    "ollama": "Ollama", "anthropic": "Anthropic", "openai": "OpenAI",
    "azure": "Azure OpenAI", "gemini": "Gemini", "litellm": "LiteLLM / compatible API",
}
_KEY_ENV = {
    "anthropic": "ANTHROPIC_API_KEY", "openai": "OPENAI_API_KEY", "azure": "AZURE_OPENAI_API_KEY",
    "gemini": "GEMINI_API_KEY", "litellm": "LITELLM_API_KEY",
}


def new_project_settings() -> dict:
    """What the desktop app writes for a project without settings. It holds the choices
    ``argus init`` makes for a new project, such as strict verdicts."""
    settings = yaml.safe_load(DEFAULT_CONFIG)
    settings["knowledge"] = {"type": "json"}
    return settings


def restored_settings(data: bytes) -> dict:
    """Defaults for a project whose settings Argus can't use, with its verdict policy kept."""
    settings = new_project_settings()
    try:
        saved = yaml.safe_load(data)
    except (ValueError, yaml.YAMLError):
        return settings
    if not isinstance(saved, dict):
        return settings
    if saved.get("verdicts") is None:
        settings.pop("verdicts")  # an older project that never chose keeps its warning period
    elif isinstance(saved["verdicts"], dict) and saved["verdicts"].get("policy") == "report":
        settings["verdicts"] = {"policy": "report"}
    return settings


def mapping_section(parent: dict, key: str) -> dict:
    entry = parent.get(key)
    if entry is None:
        entry = parent[key] = {}
    if not isinstance(entry, dict):
        raise ValueError("Open Settings to recover the saved project settings.")
    return entry


def endpoint_url(value: str, *, allow_http: bool = False) -> str:
    try:
        url = urlsplit(value)
        port = url.port
    except ValueError:
        raise ValueError("Enter a valid endpoint URL and port.") from None
    if (url.scheme not in ({"http", "https"} if allow_http else {"https"})
            and not (url.scheme == "http" and url.hostname in {"localhost", "127.0.0.1", "::1"})):
        raise ValueError("Enter an HTTPS endpoint or an HTTP loopback endpoint.")
    if not url.hostname or url.username or url.password or url.query or url.fragment:
        raise ValueError("Enter an endpoint without credentials, a query, or a fragment.")
    if port == 0:
        raise ValueError("Enter a valid endpoint port.")
    return value.rstrip("/")


def _shown_endpoint(name: str, entry: dict) -> str:
    """The saved endpoint, or nothing when the form can't take it. Old custom URLs may
    carry credentials, so those are never sent to the web view."""
    try:
        return endpoint_url(str(entry["base_url"]), allow_http=name == "ollama") if entry.get("base_url") else ""
    except ValueError:
        return ""


def _own_key_env(name: str, entry: dict) -> bool:
    """Whether the project names its own key variable instead of the provider's usual one."""
    return entry.get("api_key_env") not in (None, "", _KEY_ENV.get(name))


def settings_view(project: Path, raw: dict) -> dict:
    providers = raw.get("providers") or {}
    default = raw.get("provider") or "ollama"
    rows = []
    for name in PROVIDER_TYPES:
        entry = providers.get(name) or {}
        if name == "chatgpt":
            rows.append({"id": name, "label": PROVIDER_NAMES[name], "model": entry.get("model") or "",
                         "configured": name == default or bool(entry), "endpoint": "", "has_key": False,
                         "key_source": "ChatGPT sign-in"})
            continue
        endpoint = _shown_endpoint(name, entry)
        stored = _stored_api_key(entry, project_dir=project, provider=name)
        rows.append({
            "id": name, "label": PROVIDER_NAMES[name], "model": entry.get("model") or _default_model(name),
            "endpoint": endpoint, "endpoint_kept": bool(entry.get("base_url")) and not endpoint,
            "configured": name == default or bool(entry),
            "has_key": bool(_resolve_api_key(entry, allow_generic_env=False, project_dir=project, provider=name)),
            "key_kept": bool(entry.get("api_key_ref") or entry.get("api_key") or _own_key_env(name, entry)
                             or (entry.get("api_key_env") and entry.get("base_url"))),
            "key_source": "Stored for this project" if stored else
                          ("Existing project credential" if entry.get("api_key") else
                           (entry.get("api_key_env") or _KEY_ENV.get(name, ""))),
        })
    cfg = config_from_mapping(project, raw)
    cc = cfg.execution.capsule
    kc = cfg.knowledge
    machine = asdict(cc)
    machine["has_guest_key"] = bool(machine.pop("guest_token_ref") or os.getenv(cc.guest_token_env))
    machine["network_name"] = cc.switch_name or "argus-build"
    try:
        vector_url = endpoint_url(kc.vector_url) if kc.vector_url else ""
    except (TypeError, ValueError):
        vector_url = ""
    try:
        embedding_url = local_ollama_url(kc.embedding_url)
    except ValueError:
        embedding_url = ""
    return {
        "provider": default, "providers": rows, "effective_provider": cfg.provider.type,
        "effective_model": cfg.provider.model,
        "provider_pin": bool(os.getenv("ARGUS_PROVIDER")),
        "environment_pin": bool(os.getenv("ARGUS_EXECUTION_ENVIRONMENT")),
        "time_minutes": cfg.time_minutes, "max_tokens": cfg.max_tokens,
        "environment": cfg.execution.environment,
        "capsule": machine,
        "host_controls": sorted(key for key, value in os.environ.items() if value and
                                (key.startswith("ARGUS_CAPSULE_") or key in {
                                    "ARGUS_PROVIDER", "ARGUS_BASE_URL", "ARGUS_MODEL",
                                    "ARGUS_API_KEY", "ARGUS_EXECUTION_ENVIRONMENT"})),
        "knowledge": {
            "enabled": kc.enabled, "type": kc.type, "vector_backend": kc.vector_backend,
            "persist_dir": kc.persist_dir or "", "embedding_model": kc.embedding_model, "vector_url": vector_url,
            "vector_url_kept": bool(kc.vector_url) and not vector_url,
            "embedding_backend": kc.embedding_backend, "embedding_url": embedding_url,
        },
    }


def update_model(raw: dict, values: dict, secret_ref: str) -> None:
    name = values.get("provider")
    if name not in PROVIDER_TYPES:
        raise ValueError("Select a model provider.")
    model = str(values.get("model", "")).strip()
    if not model or len(model) > 300:
        raise ValueError("Enter the model name or deployment ID.")
    if name == "chatgpt":
        if secret_ref or values.get("endpoint") or not values.get("binding"):
            raise ValueError("Sign in and select an available ChatGPT plan model.")
        mapping_section(raw, "providers")[name] = {"model": model, "binding": values["binding"]}
        if values.get("use_by_default"):
            raw["provider"] = name
        return
    entries = mapping_section(raw, "providers")
    entry = mapping_section(entries, name)
    previous_endpoint = str(entry.get("base_url") or "").rstrip("/")
    endpoint = str(values.get("endpoint", "")).strip()
    if endpoint and name != "anthropic":
        endpoint = endpoint_url(endpoint, allow_http=name == "ollama")
    elif name != "anthropic" and previous_endpoint and not _shown_endpoint(name, entry) and not values.get("clear_endpoint"):
        # The form could not show this endpoint, so a blank field doesn't mean "remove it".
        endpoint = previous_endpoint
    if name in {"litellm", "azure"} and not endpoint:
        raise ValueError("Enter the provider's base URL.")
    # A key that belongs to one endpoint must never follow the project to another one.
    moves = name != "anthropic" and endpoint != previous_endpoint
    key_env = entry.get("api_key_env")
    if (name not in {"anthropic", "ollama"} and endpoint != previous_endpoint
            and os.getenv("ARGUS_API_KEY") and not os.getenv("ARGUS_BASE_URL")
            and (values.get("use_by_default") or name == (os.getenv("ARGUS_PROVIDER") or raw.get("provider") or "ollama"))):
        raise ValueError("Host settings supply the active key. A custom endpoint requires a matching host endpoint.")
    if (moves and not secret_ref and not values.get("clear_key")
            and (entry.get("api_key_ref") or entry.get("api_key") or (key_env and previous_endpoint))):
        raise ValueError("Enter the key again or clear the saved key when changing the endpoint.")
    entry["model"] = model
    if key_env and (moves or values.get("clear_key")):
        entry.pop("api_key_env")
    if name != "anthropic":
        if endpoint == previous_endpoint and endpoint:
            pass
        elif endpoint:
            entry["base_url"] = endpoint
        else:
            entry.pop("base_url", None)
    # The provider's usual variable suits its own address, or the first one a project gets.
    if name in _KEY_ENV and (not endpoint or (name in {"azure", "litellm"} and not previous_endpoint)):
        entry.setdefault("api_key_env", _KEY_ENV[name])
    if secret_ref or values.get("clear_key"):
        entry.pop("api_key", None)
        entry.pop("api_key_ref", None)
    if secret_ref:
        entry["api_key_ref"] = secret_ref
    if values.get("use_by_default"):
        raw["provider"] = name


def _update_vector_url(knowledge: dict, values: dict) -> None:
    url = str(values.get("vector_url") or "").strip()
    saved = str(knowledge.get("vector_url") or "")
    if url or not saved:  # blank keeps an address that the form can't show
        knowledge["vector_url"] = url if url == saved.rstrip("/") else endpoint_url(url)


def update_defaults(raw: dict, values: dict) -> None:
    minutes = values.get("time_minutes")
    minutes = None if minutes in {None, ""} else float(minutes)
    if minutes is not None and (not math.isfinite(minutes) or not 0 < minutes <= 240):
        raise ValueError("Choose a run duration greater than 0 and at most 240 minutes.")
    tokens = values.get("max_tokens")
    tokens = None if tokens in {None, ""} else int(str(tokens))
    if tokens is not None and tokens < 1:
        raise ValueError("The token limit must be at least 1.")
    mapping_section(raw, "budgets").update(time_minutes=minutes, max_tokens=tokens)
    environment = values.get("environment")
    if environment not in {"local", "capsule"}:
        raise ValueError("Choose Local or Capsule execution.")
    execution = mapping_section(raw, "execution")
    execution["environment"] = environment
    capsule = mapping_section(execution, "capsule")
    capsule["retain_on_failure"] = values.get("retain") is True
    # Also accept the previous combined form, without overwriting memory
    # preferences when saving execution settings from the new form.
    if "memory" not in values:
        return
    knowledge = mapping_section(raw, "knowledge")
    knowledge["enabled"] = values.get("memory") is True
    kind = values.get("knowledge_type")
    if kind in {"json", "auto", "local", "docker", "external"}:
        knowledge["type"] = kind
        if kind == "external":
            _update_vector_url(knowledge, values)
        model = str(values.get("embedding_model") or "").strip()
        if model and kind != "json":
            knowledge["embedding_model"] = model


def update_knowledge(raw: dict, values: dict, project: Path) -> None:
    kind = values.get("type")
    if kind not in {"auto", "json", "semantic", "local", "docker", "external"}:
        raise ValueError("Choose a memory backend.")
    knowledge = mapping_section(raw, "knowledge")
    path = str(values.get("persist_dir") or "").strip()
    if path:
        candidate = Path(path).expanduser()
        if not candidate.is_absolute() and not (project / candidate).resolve().is_relative_to(project):
            raise ValueError("Relative memory folders must stay inside the project.")
        folder = project / candidate
        if has_redirected_ancestor(folder) or (folder.exists() and not folder.is_dir()):
            raise ValueError("Choose a folder without links or redirected directories.")
        knowledge["persist_dir"] = path
    else:
        knowledge.pop("persist_dir", None)
    if kind == "external":
        _update_vector_url(knowledge, values)
    if kind in {"local", "external", "docker"}:
        knowledge["vector_backend"] = "chroma" if kind == "local" else "qdrant"
    if kind != "json":
        model = str(values.get("embedding_model") or "").strip()
        if not model:
            raise ValueError("Enter an embedding model for vector search.")
        backend = values.get("embedding_backend", "sentence-transformers")
        if backend not in {"ollama", "sentence-transformers"}:
            raise ValueError("Choose an embedding service.")
        if backend == "ollama":
            knowledge["embedding_url"] = local_ollama_url(str(values.get("embedding_url") or ""))
        knowledge["embedding_backend"] = backend
        knowledge["embedding_model"] = model
    knowledge.update(type=kind, enabled=values.get("enabled") is True)


_OPTIONS = {
    "guest_os": {"auto", "windows", "linux"},
    "guest_input_mode": {"safe", "semantic", "physical", "legacy"},
    "network_mode": {"host_only", "allowlist"},
    "default_execution_mode": {"isolated", "shared_user"},
    "libvirt_arch": {"", "aarch64", "x86_64"},
}
_TOGGLES = {"allow_dhcp", "allow_llm_mode_change", "failure_allow_reconnect",
            "failure_allow_llm_reconnect", "disable_guest_file_copy"}
_LIMITS = {"memory_mb": 1024, "cpu_count": 1, "guest_port": 1}
_TIMEOUTS = {"boot_timeout_seconds", "agent_timeout_seconds"}
_STRINGS = {"guest_address", "libvirt_machine", "libvirt_network_cidr", "libvirt_uri",
            "libvirt_qemu_group", "switch_name", "vm_root", "control_root"}


def update_machine(raw: dict, values: dict, project: Path) -> None:
    """Only expose configurable policy. Keep secure transport and rotation mandatory."""
    machine = mapping_section(mapping_section(raw, "execution"), "capsule")
    for key, value in values.items():
        label = key.replace("_", " ").capitalize()
        if key in _LIMITS:
            if key in {"cpu_count", "memory_mb"} and value in ("", None):
                machine.pop(key, None)
                continue
            if not str(value).isascii() or not str(value).isdecimal() or int(value) < _LIMITS[key]:
                raise ValueError(f"{label} must be a whole number of at least {_LIMITS[key]}.")
            value = int(value)
            if key == "guest_port" and value > 65535:
                raise ValueError("Guest port must be between 1 and 65535.")
        elif key in _TIMEOUTS:
            try:
                value = float(value)
            except (ValueError, TypeError):
                raise ValueError(f"{label} must be a number.") from None
            if not math.isfinite(value) or value <= 0:
                raise ValueError(f"{label} must be greater than zero.")
        elif key in _TOGGLES:
            if not isinstance(value, bool):
                raise ValueError(f"Choose whether to enable {label}.")
        elif key in _OPTIONS:
            if value not in _OPTIONS[key]:
                raise ValueError(f"Choose a valid option for {label}.")
        elif key == "egress_allowlist":
            try:
                value = [str(ip_network(item.strip())) for item in str(value).replace(",", "\n").splitlines() if item.strip()]
            except ValueError:
                raise ValueError("Enter one valid network prefix per line, such as 10.2.0.0/16.") from None
        elif key == "allowed_execution_modes":
            if not isinstance(value, list) or not value or not set(value) <= _OPTIONS["default_execution_mode"]:
                raise ValueError("Select at least one permitted execution mode.")
        elif key in _STRINGS:
            value = str(value).strip()
            if key == "guest_address" and value:
                try:
                    value = str(ip_address(value))
                except ValueError:
                    raise ValueError("Enter a guest IP address or leave it blank for discovery.") from None
            if key == "libvirt_network_cidr" and value:
                try:
                    net = ip_network(value)
                    if net.version != 4 or net.prefixlen != 24 or not net.is_private:
                        raise ValueError
                except ValueError:
                    raise ValueError("Choose a private IPv4 /24 network for libvirt.") from None
            if key == "libvirt_uri" and value != "qemu:///system":
                raise ValueError("Only the local qemu:///system connection is supported.")
            if key in {"vm_root", "control_root"} and value:
                path = project / Path(value).expanduser()
                if has_redirected_ancestor(path) or (path.exists() and not path.is_dir()):
                    raise ValueError(f"{label} requires a folder without links.")
                if key == "control_root" and not path.resolve().is_relative_to(project / ".argus"):
                    raise ValueError("Keep the control registry inside this project's .argus folder.")
                value = str(path.resolve())
        else:
            raise ValueError("This option cannot be changed in machine settings.")
        machine[key] = value
    if machine.get("default_execution_mode", "isolated") not in machine.get("allowed_execution_modes", ["isolated"]):
        raise ValueError("The default mode must be one of the permitted execution modes.")
    if machine.get("network_mode") == "allowlist" and not machine.get("egress_allowlist"):
        raise ValueError("Enter the network prefixes permitted for outbound traffic.")
    if machine.get("failure_allow_llm_reconnect") and not machine.get("failure_allow_reconnect", True):
        raise ValueError("Enable reconnection before allowing model requests to reconnect.")


def update_capsule(raw: dict, values: dict, project: Path, secret_ref: str) -> None:
    provider = values.get("provider")
    if provider not in {"auto", "libvirt", "hyperv"}:
        raise ValueError("Choose a Capsule provider.")
    capsule = mapping_section(mapping_section(raw, "execution"), "capsule")
    path = str(values.get("image") or "").strip()
    suffix = Path(path).suffix.lower()
    valid = {"auto": {".vhdx", ".qcow2", ".raw"}, "hyperv": {".vhdx"}, "libvirt": {".qcow2", ".raw"}}
    if suffix == ".iso":
        raise ValueError("Open Build from ISO to create an image from installation media.")
    # The legacy image factory resolves these two paths from the process cwd.
    image = (project / Path(path).expanduser()).resolve()
    effective = {"win32": "hyperv", "linux": "libvirt"}.get(sys.platform, "auto") if provider == "auto" else provider
    if suffix not in valid[effective] or not image.is_file():
        raise ValueError("Select an existing virtual disk matching the Capsule provider.")
    ca = str(values.get("guest_ca_cert") or "").strip()
    ca_path = (project / Path(ca).expanduser()).resolve()
    if not ca or not ca_path.is_file():
        raise ValueError("Select the prepared guest's HTTPS CA certificate.")
    capsule.update(provider=provider, image=str(image), guest_ca_cert=str(ca_path),
                   guest_transport="https", allow_insecure_http=False, rotate_session_token=True)
    for key in ("switch_name", "vm_root", "libvirt_qemu_group"):
        capsule[key] = str(values.get(key) or "").strip()
    if capsule["vm_root"]:
        capsule["vm_root"] = str((project / Path(capsule["vm_root"]).expanduser()).resolve())
    # An explicit switch to a prepared disk removes only the ISO image binding.
    for key in ("environment_definition", "image_cache_root", "provisioning_evidence_root", "image_format"):
        capsule.pop(key, None)
    if secret_ref:
        capsule["guest_token_ref"] = secret_ref


def select_published_image(raw: dict, binding: dict, project: Path) -> str:
    """Bind a published image; returns the reference of a guest token it replaces."""
    capsule = mapping_section(mapping_section(raw, "execution"), "capsule")
    token_ref = str(capsule.get("guest_token_ref") or "")
    # A published image makes its own certificate and token, and refuses a prepared disk's.
    for key in ("image", "memory_mb", "cpu_count", "guest_ca_cert", "guest_token_ref"):
        capsule.pop(key, None)
    capsule.update(binding)
    if not capsule.get("control_root"):
        capsule["control_root"] = str(project / ".argus" / "capsule-control")
    return token_ref
