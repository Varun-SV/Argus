"""Windows Hyper-V provider for disposable Argus Capsules."""

from __future__ import annotations

import ipaddress
import os
import shutil
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Callable, Optional

from argus.capsule.base import (
    CapsuleCleanupError,
    CapsuleError,
    CapsuleHandle,
    CapsuleProvider,
    CapsuleRequest,
    FailureCapsule,
)
from argus.capsule.cleanup import describe_error, raise_cleanup_failure


def _remove_tree(root: Path, attempts: int = 5, delay: float = 0.1) -> None:
    """Remove session storage, retrying Windows sharing violations briefly.

    A file Argus just wrote (the session disk) can be held open for a moment by
    antivirus or the indexer; that transient lock must not turn a clean rollback into
    a cleanup failure. A lock that outlasts the retries is still reported.
    """
    record = root / "failure-capsule.json"
    if record.is_file() and not record.is_symlink():
        record.chmod(0o600)  # Windows does not delete the read-only record of a kept failure
    for attempt in range(attempts):
        try:
            shutil.rmtree(root)
            return
        except FileNotFoundError:
            return
        except PermissionError:
            if attempt == attempts - 1:
                raise
            time.sleep(delay * 2 ** attempt)


def _ps_quote(value: str) -> str:
    """Return a PowerShell single-quoted literal."""
    return "'" + str(value).replace("'", "''") + "'"


def powershell_environment() -> dict[str, str]:
    """Environment for a Windows PowerShell child, without the parent's module path.

    Started from a PowerShell 7 terminal, Argus inherits that version's PSModulePath, and
    Windows PowerShell then fails to load its own modules, such as the one with Set-Acl.
    Without the variable each version uses its own default.
    """
    return {name: value for name, value in os.environ.items() if name.upper() != "PSMODULEPATH"}


# The IPv4 addresses this PC has on a virtual switch, for every caller that needs them.
#
# A host vNIC does not report its addresses through the Hyper-V cmdlets (only guest adapters
# fill IPAddresses), so match it to the PC's own network adapter by interface GUID, or by MAC
# address, and read the address there. Going through the switch avoids guessing the adapter's
# display name, which an administrator can change. The built-in Default Switch adapter is
# hidden, hence -IncludeHidden.
HOST_SWITCH_IPV4_FUNCTION = r"""
function Get-ArgusSwitchIPv4([string]$SwitchName) {
    $adapters = @(Get-NetAdapter -IncludeHidden -ErrorAction Stop)
    foreach ($nic in @(Get-VMNetworkAdapter -ManagementOS -SwitchName $SwitchName -ErrorAction Stop)) {
        $id = ([string]$nic.DeviceId).Trim('{}')
        $mac = ([string]$nic.MacAddress) -replace '[^0-9A-Fa-f]',''
        $match = @($adapters | Where-Object { $id -and ([string]$_.InterfaceGuid).Trim('{}') -eq $id })
        if ($match.Count -eq 0) {
            $match = @($adapters | Where-Object { $mac -and
                (([string]$_.MacAddress) -replace '[^0-9A-Fa-f]','') -eq $mac })
        }
        foreach ($adapter in $match) {
            Get-NetIPAddress -InterfaceIndex $adapter.ifIndex -AddressFamily IPv4 `
                -ErrorAction SilentlyContinue | ForEach-Object { $_.IPAddress }
        }
    }
}
"""


class HyperVProvider(CapsuleProvider):
    """Create a Generation-2 VM backed by a per-session differencing VHDX.

    The golden image is never attached directly. A session child disk and VM
    configuration live under ``vm_root/<session_id>`` and are removed on close.

    The PR3 guest-agent transport is authenticated HTTP, not a confidential
    channel. Therefore only host-reachable **Internal** Hyper-V switches are
    accepted. External switches are rejected unconditionally until Argus gains
    a confidential host↔guest transport (for example Hyper-V sockets or TLS).
    Private switches cannot carry host-to-guest traffic and are also rejected.

    The control endpoint is provider-attested. Even when a caller supplies a
    preferred ``guest_address``, Argus will use it only if Hyper-V reports that
    exact IPv4 address for the VM created for this Capsule session.
    """

    provider_name = "hyperv"

    def __init__(
        self,
        *,
        runner: Optional[Callable[[str, float], str]] = None,
        sleeper: Callable[[float], None] = time.sleep,
        clock: Callable[[], float] = time.monotonic,
    ) -> None:
        self._runner = runner
        self._sleeper = sleeper
        self._clock = clock
        self._powershell: Optional[str] = None

    def _ensure_host(self) -> None:
        if self._runner is not None:
            return
        if sys.platform != "win32":
            raise CapsuleError("Hyper-V Capsules require a Windows host")
        self._powershell = shutil.which("powershell.exe") or shutil.which("pwsh.exe")
        if not self._powershell:
            raise CapsuleError("PowerShell is required for the Hyper-V Capsule provider")
        self._run_ps("Get-Command New-VM -ErrorAction Stop | Out-Null; 'ok'", 15)

    def _run_ps(self, script: str, timeout_seconds: float = 30.0) -> str:
        if self._runner is not None:
            return str(self._runner(script, timeout_seconds)).strip()
        assert self._powershell is not None
        flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
        try:
            completed = subprocess.run(
                [
                    self._powershell,
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    script,
                ],
                capture_output=True,
                text=True,
                errors="replace",
                timeout=timeout_seconds,
                env=powershell_environment(),
                creationflags=flags,
                check=False,
            )
        except subprocess.TimeoutExpired:
            # The exception quotes the whole script, which would bury the reason.
            raise CapsuleError(
                f"Hyper-V did not answer within {timeout_seconds:.0f} seconds"
            ) from None
        except OSError as exc:
            raise CapsuleError(f"Hyper-V PowerShell invocation failed: {exc}") from exc
        if completed.returncode != 0:
            detail = (completed.stderr or completed.stdout or "unknown PowerShell error").strip()
            raise CapsuleError(f"Hyper-V command failed: {detail[:800]}")
        return completed.stdout.strip()

    def _validate_switch(self, name: str) -> None:
        if not name:
            raise CapsuleError(
                "capsule.switch_name is required; use a Hyper-V Internal switch "
                "that lets the host reach the guest agent"
            )
        switch_type = self._run_ps(
            "$s=Get-VMSwitch -Name " + _ps_quote(name) + " -ErrorAction Stop; "
            "$s.SwitchType.ToString()",
            15,
        ).strip()
        lowered = switch_type.lower()
        if lowered == "private":
            raise CapsuleError(
                f"Hyper-V switch {name!r} is Private; the host cannot reach the guest agent"
            )
        if lowered == "external":
            raise CapsuleError(
                f"Hyper-V switch {name!r} is External; PR3 forbids External switches "
                "because the guest-agent bearer protocol is not transport-encrypted"
            )
        if lowered != "internal":
            raise CapsuleError(f"unsupported Hyper-V switch type for {name!r}: {switch_type!r}")

    def create(self, request: CapsuleRequest) -> CapsuleHandle:
        self._ensure_host()
        settings = request.settings
        if settings.secure_boot is not None or settings.tpm_version:
            raise CapsuleError(
                "provisioned firmware/TPM contracts require SecureCapsuleExecutionEnvironment"
            )
        if settings.provider.lower() != "hyperv":
            raise CapsuleError(f"HyperVProvider cannot handle provider {settings.provider!r}")
        if not settings.guest_token:
            raise CapsuleError(
                "Capsule guest token is missing; set ARGUS_CAPSULE_GUEST_TOKEN on the host"
            )
        if settings.allow_external_switch:
            raise CapsuleError(
                "allow_external_switch is not supported in PR3; External Hyper-V switches "
                "remain disabled until the guest transport is confidential"
            )
        if settings.guest_input_mode not in {"safe", "semantic", "physical", "legacy"}:
            raise CapsuleError("guest_input_mode must be safe/semantic or physical/legacy")
        if settings.memory_mb < 1024:
            raise CapsuleError("capsule.memory_mb must be at least 1024")
        if settings.cpu_count < 1:
            raise CapsuleError("capsule.cpu_count must be at least 1")
        if not (1 <= settings.guest_port <= 65535):
            raise CapsuleError("capsule.guest_port must be between 1 and 65535")

        image = Path(settings.image).expanduser()
        if not settings.image or not image.is_file():
            raise CapsuleError(f"Capsule golden image not found: {settings.image!r}")
        image = image.resolve()

        self._validate_switch(settings.switch_name)

        root_parent = settings.resolved_vm_root
        root_parent.mkdir(parents=True, exist_ok=True)
        root = root_parent / request.session_id
        if root.exists():
            raise CapsuleError(f"Capsule session directory already exists: {root}")
        root.mkdir(parents=False)

        vm_name = f"Argus-{request.session_id[:12]}"
        child_vhd = root / "session.vhdx"
        vm_path = root / "vm"
        try:
            self._run_ps(
                f"New-VHD -Path {_ps_quote(str(child_vhd))} "
                f"-ParentPath {_ps_quote(str(image))} -Differencing | Out-Null",
                45,
            )
            self._run_ps(
                "New-VM "
                f"-Name {_ps_quote(vm_name)} -Generation 2 "
                f"-MemoryStartupBytes {int(settings.memory_mb)}MB "
                f"-VHDPath {_ps_quote(str(child_vhd))} "
                f"-Path {_ps_quote(str(vm_path))} "
                f"-SwitchName {_ps_quote(settings.switch_name)} | Out-Null",
                45,
            )
            self._run_ps(
                "$ErrorActionPreference='Stop'; "
                f"Set-VMProcessor -VMName {_ps_quote(vm_name)} -Count {int(settings.cpu_count)}; "
                f"Set-VM -Name {_ps_quote(vm_name)} -AutomaticCheckpointsEnabled $false "
                "-AutomaticStartAction Nothing -AutomaticStopAction TurnOff; "
                f"Start-VM -Name {_ps_quote(vm_name)} | Out-Null",
                60,
            )

            address = self._wait_for_guest_address(
                vm_name,
                settings.boot_timeout_seconds,
                requested_address=settings.guest_address,
            )
            return CapsuleHandle(
                session_id=request.session_id,
                provider=self.provider_name,
                vm_name=vm_name,
                root_dir=str(root),
                address=address,
                guest_port=settings.guest_port,
            )
        except BaseException as create_exc:  # Ctrl+C must not leave a VM behind
            cleanup_exc = self._cleanup_partial(vm_name, root)
            if cleanup_exc is not None:
                raise_cleanup_failure(create_exc, CapsuleError(
                    "Hyper-V Capsule creation failed and partial cleanup also failed: "
                    f"create={describe_error(create_exc)}; cleanup={cleanup_exc}"
                ))
            raise

    @staticmethod
    def _validate_requested_address(value: str) -> str:
        requested = (value or "").strip()
        if not requested:
            return ""
        try:
            address = ipaddress.ip_address(requested)
        except ValueError as exc:
            raise CapsuleError(f"capsule.guest_address must be a valid IPv4 address: {requested!r}") from exc
        if address.version != 4 or address.is_link_local or address.is_loopback or address.is_unspecified:
            raise CapsuleError(
                f"capsule.guest_address is not a usable guest control IPv4 address: {requested!r}"
            )
        return str(address)

    def _reported_guest_ipv4s(self, vm_name: str) -> list[str]:
        query = (
            "$ips=(Get-VMNetworkAdapter -VMName " + _ps_quote(vm_name) + ").IPAddresses; "
            "$ips | Where-Object { $_ -match '^([0-9]{1,3}\\.){3}[0-9]{1,3}$' "
            "-and $_ -notlike '169.254.*' }"
        )
        raw = self._run_ps(query, 15).strip()
        addresses: list[str] = []
        for line in raw.splitlines():
            candidate = line.strip()
            if not candidate:
                continue
            try:
                address = ipaddress.ip_address(candidate)
            except ValueError:
                continue
            if (
                address.version == 4
                and not address.is_link_local
                and not address.is_loopback
                and not address.is_unspecified
            ):
                normalized = str(address)
                if normalized not in addresses:
                    addresses.append(normalized)
        return addresses

    def _wait_for_guest_address(
        self,
        vm_name: str,
        timeout_seconds: float,
        *,
        requested_address: str = "",
    ) -> str:
        requested = self._validate_requested_address(requested_address)
        deadline = self._clock() + max(1.0, float(timeout_seconds))
        while self._clock() < deadline:
            addresses = self._reported_guest_ipv4s(vm_name)
            if addresses:
                if requested:
                    if requested in addresses:
                        return requested
                    raise CapsuleError(
                        f"configured guest_address {requested!r} is not reported by Hyper-V "
                        f"for Capsule {vm_name!r}; reported: {', '.join(addresses)}"
                    )
                return addresses[0]
            self._sleeper(1.0)
        if requested:
            raise CapsuleError(
                f"configured guest_address {requested!r} could not be attested to Capsule "
                f"{vm_name!r} within {timeout_seconds:.0f}s"
            )
        raise CapsuleError(
            f"Capsule {vm_name!r} did not report an IPv4 address within "
            f"{timeout_seconds:.0f}s. An Internal switch you created hands out no addresses "
            "on its own; use Windows' built-in 'Default Switch' or give the guest a static "
            "address. The guest also needs the Hyper-V Data Exchange service."
        )

    def retain_failure(self, handle: CapsuleHandle, reason: str) -> FailureCapsule:
        """Power off a failed VM and retain its writable disk/configuration.

        PR4 intentionally does not use ``Save-VM``. The guest agent still uses
        the shared PR3 bootstrap/control token while the VM is live, and saving
        guest RAM would make that cross-session credential durable at rest.
        Until Argus has per-session host-bound credentials, failure retention is
        disk/configuration-only: power off the VM without serializing RAM, then
        keep the registered VM and session differencing VHDX for reproduction.
        """
        if handle.provider != self.provider_name:
            raise CapsuleError(
                f"HyperVProvider cannot retain handle owned by {handle.provider!r}"
            )
        root = Path(handle.root_dir)
        if not root.is_dir():
            raise CapsuleError(f"Capsule session storage is missing: {root}")

        vm_state = self._run_ps(
            "$vm=Get-VM -Name " + _ps_quote(handle.vm_name) + " -ErrorAction Stop; "
            "if ($vm.State -ne 'Off') { Stop-VM -VM $vm -TurnOff -Force -ErrorAction Stop; "
            "$vm=Get-VM -Name $vm.Name -ErrorAction Stop }; $vm.State.ToString()",
            60,
        ).strip().splitlines()[-1]
        retained_at = datetime.now(timezone.utc).isoformat()
        failure = FailureCapsule(
            failure_id=handle.capsule_id or handle.session_id,
            session_id=handle.session_id,
            provider=self.provider_name,
            vm_name=handle.vm_name,
            root_dir=str(root),
            reason=(reason or "test failure")[:2000],
            retained_at=retained_at,
            vm_state=vm_state or "Off",
            capsule_id=handle.capsule_id,
            failed_generation=handle.control_generation,
            execution_mode=handle.execution_mode,
            provider_resource_identity=handle.provider_resource_identity,
            mutable_disk_identity=handle.mutable_disk_identity,
        )
        manifest = root / "failure-capsule.json"
        failure.persist(manifest)
        return failure

    def _remove_vm(self, vm_name: str) -> None:
        self._run_ps(
            "$vm=Get-VM -Name " + _ps_quote(vm_name) + " -ErrorAction SilentlyContinue; "
            "if ($vm) { if ($vm.State -ne 'Off') { Stop-VM -VM $vm -TurnOff -Force }; "
            "Remove-VM -VM $vm -Force }",
            45,
        )

    def _cleanup_partial(
        self, vm_name: str, root: Path, *, expected_vm_path: Path | None = None,
        expected_disk: Path | None = None,
    ) -> Optional[Exception]:
        try:
            # Always query by name. New-VM may have succeeded even if the next
            # setup command failed before create() could record that fact.
            if expected_vm_path is None:
                self._remove_vm(vm_name)
            else:
                if expected_disk is None:
                    raise CapsuleCleanupError("partial allocation disk identity is missing")
                result = self._run_ps(
                    "$ErrorActionPreference='Stop'; "
                    f"$v=@(Get-VM -ErrorAction Stop | Where-Object {{ $_.Name -eq {_ps_quote(vm_name)} }}); "
                    "if ($v.Count -eq 0) { 'absent' } else { "
                    "if ($v.Count -ne 1) { throw 'ambiguous VM ownership' }; "
                    f"if ([IO.Path]::GetFullPath($v[0].Path) -ne {_ps_quote(str(expected_vm_path.resolve()))}) "
                    "{ throw 'VM configuration ownership mismatch' }; "
                    "$d=@(Get-VMHardDiskDrive -VM $v[0] -ErrorAction Stop); "
                    f"if ($d.Count -ne 1 -or [IO.Path]::GetFullPath($d[0].Path) -ne {_ps_quote(str(expected_disk.resolve()))}) "
                    "{ throw 'VM disk ownership mismatch' }; $id=$v[0].Id; "
                    "if ($v[0].State -ne 'Off') { Stop-VM -VM $v[0] -TurnOff -Force -ErrorAction Stop }; "
                    "Remove-VM -VM $v[0] -Force -ErrorAction Stop; "
                    "if (@(Get-VM -ErrorAction Stop | Where-Object { $_.Id -eq $id }).Count) "
                    "{ throw 'VM removal is incomplete' }; 'removed' }",
                    60,
                ).strip()
                if result not in {"absent", "removed"}:
                    raise CapsuleCleanupError("partial VM cleanup could not be confirmed")
        except Exception as exc:
            # Preserve recovery/configuration files whenever VM deregistration
            # fails. Removing storage first can turn a recoverable orphaned VM
            # into a broken registered VM with missing backing files.
            return CapsuleCleanupError(
                f"VM removal failed: {exc}; session storage preserved at {root}"
            )
        try:
            _remove_tree(root)
        except FileNotFoundError:
            pass
        except OSError as exc:
            return CapsuleCleanupError(f"session storage removal failed: {exc}")
        return None

    def destroy(self, handle: CapsuleHandle) -> None:
        if handle.provider != self.provider_name:
            raise CapsuleError(
                f"HyperVProvider cannot destroy handle owned by {handle.provider!r}"
            )
        root = Path(handle.root_dir)
        try:
            self._remove_vm(handle.vm_name)
        except Exception as exc:
            raise CapsuleError(
                f"VM removal failed: {exc}; session storage preserved at {root}"
            ) from exc
        try:
            _remove_tree(root)
        except FileNotFoundError:
            pass
        except OSError as exc:
            raise CapsuleError(f"session storage removal failed: {exc}") from exc
