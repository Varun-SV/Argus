"""Windows installer setup. No secrets, grants or install consent in saved settings."""
from __future__ import annotations

import json
import platform
import re
import shutil
import tempfile
from pathlib import Path

from argus._path_safety import has_redirected_ancestor
from argus.capsule.permissions import ensure_private_directory
from argus.gui.capsule_checks import _windows_checks
from argus.gui.capsule_media import _local_path, inspect_media
from argus.provisioning.build import _remove_private_dir
from argus.provisioning.build_payload import create_build_payload
from argus.provisioning.model import (
    EnvironmentDefinition,
    GuestRuntimeIdentity,
    InstallationMediaSource,
    InstallationSpec,
    MachineSpec,
    ProvisioningError,
)
from argus.provisioning.providers import HyperVProvisioner
from argus.provisioning.windows_unattended import create_windows_build_payload_iso

_DRAFT = ("iso", "edition", "storage", "cpu_count", "memory_mb", "disk_size_gib", "switch_name")


def bundled_runtime() -> GuestRuntimeIdentity | None:
    try:
        from _argus_guest_pin import SHA256, VERSION
    except ImportError:
        return None
    path = Path(__file__).with_name("windows-guest.zip")
    if not path.is_file() or has_redirected_ancestor(path):
        return None
    return GuestRuntimeIdentity(str(path), SHA256, VERSION, "windows-11")


def _host() -> tuple[str, list[str]]:
    if platform.system() != "Windows" or platform.machine().lower() not in ("amd64", "x86_64"):
        return "The installer needs a Windows x64 host with Hyper-V.", []
    errors = []

    def collect(label, ok, yes, no):
        if not ok and label != "Internal switch":
            errors.append(no)

    switches = _windows_checks(collect, "")
    if errors:
        return errors[0], []
    if not switches:
        return "Configure an Internal switch with host IPv4, then check readiness again.", []
    return "", switches


def draft(values: dict) -> dict:
    return {k: str(values[k])[:4096] for k in _DRAFT if type(values.get(k)) in (str, int)}


def setup(path: Path) -> dict:
    saved = {}
    if not has_redirected_ancestor(path) and path.is_file() and path.stat().st_size <= 32768:
        try:
            raw = json.loads(path.read_bytes())
            if isinstance(raw, dict):
                saved = draft(raw)
        except (ValueError, RecursionError):
            pass
    issue, switches = _host()
    runtime = bundled_runtime()
    return {"ok": True, "settings": saved, "switches": switches, "host_issue": issue,
            "storage": str(path.parent), "runtime": runtime.runtime_version if runtime else ""}


def _number(values, name, minimum, maximum):
    value = str(values.get(name, ""))
    if not re.fullmatch(r"[0-9]{1,7}", value) or not minimum <= int(value) <= maximum:
        raise ProvisioningError(f"Check {name.replace('_', ' ')}. Expected {minimum} to {maximum}.")
    return int(value)


def _runtime(values):
    bundled = bundled_runtime()
    if bundled:
        return bundled
    path = Path(str(values.get("runtime", "")))
    if path.suffix.lower() != ".zip" or not _local_path(path) or not path.is_file():
        raise ProvisioningError("Select an approved local Windows guest runtime ZIP.")
    return GuestRuntimeIdentity(str(path), str(values.get("runtime_sha256", "")),
                                str(values.get("runtime_version", "")), "windows-11")


def _profile(values: dict, report: dict) -> EnvironmentDefinition:
    if not report["ok"]:
        raise ProvisioningError(report["error"])
    if report["sha256"] != values.get("inspected_sha256"):
        raise ProvisioningError("The ISO changed. Inspect it again before continuing.")
    match = next((item for item in report["windows_profiles"]
                  if item["edition"] == values.get("edition")), None)
    if not match:
        raise ProvisioningError("Choose an edition available on this Windows 11 ISO.")
    return EnvironmentDefinition(
        name="windows-11-" + match["edition"] + "-" + match["release"],
        source=InstallationMediaSource(path=values["iso"], sha256=report["sha256"]),
        machine=MachineSpec(
            architecture="x86_64", firmware="uefi", tpm_version="2.0", secure_boot=True,
            network_mode="host_only", disk_bus="scsi", cpu_count=_number(values, "cpu_count", 2, 64),
            memory_mb=_number(values, "memory_mb", 4096, 1048576),
            disk_size_gib=_number(values, "disk_size_gib", 64, 4096)),
        installation=InstallationSpec(unattended=True, target_os="windows-11",
            target_release=match["release"], edition=match["edition"], update_policy="manual"),
        guest_runtime=_runtime(values),
    )


def _offline_files(definition, parent, stage):
    directory = Path(tempfile.mkdtemp(prefix="Argus-setup-", dir=parent))
    try:
        ensure_private_directory(directory)
        payload = create_build_payload(definition, directory / "runtime")
        stage("support_media")
        support = create_windows_build_payload_iso(payload, directory)
        (directory / "profile.json").write_bytes(definition.canonical_bytes())
        _remove_private_dir(payload.root)
        stage("saving_setup")
        return support
    except BaseException:
        _remove_private_dir(directory)
        raise


def check_request(values):
    if not isinstance(values, dict) or values.get("operation") not in ("files", "install"):
        raise ProvisioningError("Choose a Windows guest setup action.")
    if values["operation"] == "install":
        if values.get("license_confirmed") is not True or values.get("install_confirmed") is not True:
            raise ProvisioningError("Confirm the Windows licensing terms and guest installation.")
        trusted = str(values.get("approved_sha256", "")).strip().lower()
        if not re.fullmatch("[0-9a-f]{64}", trusted) or trusted != values.get("inspected_sha256"):
            raise ProvisioningError("The approved SHA-256 must match the inspected ISO.")


def run(values: dict, *, stage, sleeper) -> dict:
    """Recheck all inputs server-side. Preparing files cannot create an installer or accept terms."""
    check_request(values)
    installing = values["operation"] == "install"
    switch = str(values.get("switch_name") or "")
    if installing:
        issue, switches = _host()
        if issue or not switch or switch not in switches or any(c in switch for c in "*?[]\r\n"):
            raise ProvisioningError(issue or "Select an available Internal switch with host IPv4.")
    parent = Path(str(values.get("storage", "")))
    if not _local_path(parent) or not parent.is_dir():
        raise ProvisioningError("Select an existing local folder without redirected paths for guest storage.")
    stage("inspect_windows")
    report = inspect_media(values.get("iso"))
    definition = _profile(values, report)
    title = definition.name
    if not installing:
        stage("guest_runtime")
        path = _offline_files(definition, parent, stage)
        return {"state": "files_ready", "name": title, "output": str(path)}
    required = report["size"] + (definition.machine.disk_size_gib + 2) * 1024**3
    if shutil.disk_usage(parent).free < required:
        raise ProvisioningError("Choose storage with space for the virtual disk, ISO and setup media.")
    provider = HyperVProvisioner(switch_name=switch, sleeper=sleeper, on_stage=stage)
    pending = provider.install_candidate(definition, parent, terms_accepted=values["license_confirmed"])
    return {"state": "pending_validation", "name": title, "output": str(pending)}
