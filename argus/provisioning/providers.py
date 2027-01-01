"""ISO installation backends for the existing Capsule image formats.

These builders advertise only machine contracts they can carry through to
Capsule. Their narrow unattended profiles reject unsupported installation
inputs rather than silently dropping them. A Hyper-V virtual TPM is recreated
for the disposable Capsule; its installer state is not portable with the VHDX.
"""

from __future__ import annotations

import json
import os
import platform
import shutil
import stat
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET
from collections.abc import Callable, Sequence
from dataclasses import replace
from pathlib import Path
from uuid import uuid4

from argus.capsule.base import CapsuleSettings
from argus.capsule.hyperv import _ps_quote, powershell_environment
from argus.capsule.hyperv_isolated import IsolatedHyperVProvider
from argus.capsule.permissions import ensure_private_directory
from argus.provisioning.baseline import validate_secure_capsule_baseline
from argus.provisioning.build import (
    ProvisioningCleanupError,
    _copy_verified_media,
    _remove_private_dir,
    publish_derived_image,
)
from argus.provisioning.build_payload import BuildPayload, create_build_payload
from argus.provisioning.model import EnvironmentDefinition, ProvisioningError
from argus.provisioning.planner import (
    EnvironmentProvisioner,
    ProvisioningPlan,
    ProvisioningProviderCapabilities,
    ProvisioningResult,
    validate_provider_capabilities,
)
from argus.provisioning.ubuntu_unattended import (
    UbuntuAutoinstallProfile,
    temporary_nocloud_seed_iso,
    validate_ubuntu_source_id,
)
from argus.provisioning.windows_unattended import (
    create_windows_11_answer_iso,
    create_windows_build_payload_iso,
    windows_11_answer_xml,
)
from argus.secrets import ArgusSecretStore


def _require_unattended(definition: EnvironmentDefinition) -> None:
    if not definition.installation.unattended:
        raise ProvisioningError(
            "attended provisioning is unsupported: use unattended=true to install "
            "the verified guest runtime and bootstrap service"
        )


def _require_default_guest_port(settings: CapsuleSettings | None) -> None:
    if settings is not None and settings.guest_port != 8765:
        raise ProvisioningError("provisioned guest runtime requires guest_port=8765")


def _command(argv: Sequence[str], timeout: float, env: dict[str, str] | None = None) -> str:
    try:
        completed = subprocess.run(
            list(argv), text=True, capture_output=True, timeout=timeout, check=False, env=env
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ProvisioningError("provisioning hypervisor command failed or timed out") from exc
    if completed.returncode:
        # Hypervisor output may contain operator-entered installer data. Do not
        # copy stderr/stdout into exceptions, logs, manifests, or ATES.
        raise ProvisioningError("provisioning hypervisor command failed")
    return completed.stdout.strip()


class HyperVProvisioner(EnvironmentProvisioner):
    """Build a Generation-2 VHDX via a licensed, operator-supplied ISO."""

    def __init__(
        self, *, switch_name: str, install_timeout_seconds: float = 7200,
        runner: Callable[[str, float], str] | None = None,
        on_started: Callable[[str], None] | None = None,
        sleeper: Callable[[float], None] = time.sleep,
        baseline_settings: CapsuleSettings | None = None,
        baseline_validator: Callable[[Path], None] | None = None,
        on_stage: Callable[[str], None] | None = None,
    ) -> None:
        self.switch_name = switch_name
        self.install_timeout_seconds = install_timeout_seconds
        self._runner = runner
        self._on_started = on_started
        self._sleep = sleeper
        self._baseline_settings = baseline_settings
        self._baseline_validator = baseline_validator
        self._on_stage = on_stage
        self._powershell = None

    def capabilities(self) -> ProvisioningProviderCapabilities:
        return ProvisioningProviderCapabilities(
            provider="hyperv", host_platforms=("windows",),
            architectures=("x86_64",), media_types=("iso",), image_formats=("vhdx",),
            firmware_modes=("uefi",), disk_buses=("scsi",),
            network_modes=("host_only",),
            secure_boot=True, tpm_versions=("2.0",),
        )

    def _ps(self, script: str, timeout: float = 30) -> str:
        if self._runner is not None:
            return str(self._runner(script, timeout)).strip()
        if self._powershell is None:
            self._powershell = shutil.which("powershell.exe") or shutil.which("pwsh.exe")
        if not self._powershell:
            raise ProvisioningError("PowerShell is required for Hyper-V provisioning")
        return _command([
            self._powershell, "-NoProfile", "-NonInteractive", "-Command",
            "$ErrorActionPreference='Stop'; " + script,
        ], timeout, powershell_environment())

    def install_candidate(self, definition: EnvironmentDefinition, parent: Path, *,
                          terms_accepted: bool) -> Path:
        """Run only the installer. No control media, guest session, cache or publication.

        Keep the result outside the image library with an unusable extension.
        An installer shutdown says nothing about the guest's security or readiness.
        """
        if terms_accepted is not True:
            raise ProvisioningError("Review and accept the guest license terms before installation.")
        if self._runner is None and platform.system() != "Windows":
            raise ProvisioningError("Windows guest installation requires a Windows host.")
        validate_provider_capabilities(definition, self.capabilities(), output_format="vhdx")
        _require_unattended(definition)
        if not self.switch_name:
            raise ProvisioningError("Select an Internal switch.")
        windows_11_answer_xml(definition)
        progress = self._on_stage or (lambda _: None)
        folder = Path(tempfile.mkdtemp(prefix="Argus-install-", dir=parent))
        try:
            ensure_private_directory(folder)
            scratch = folder / "installer"
            scratch.mkdir()
            progress("media_verified")
            staged = scratch / "installation.iso"
            _copy_verified_media(definition, staged)
            payload = create_build_payload(definition, scratch / "runtime")
            image = scratch / "guest.vhdx"
            progress("installation")
            self._install(definition, staged, image, payload)
            progress("quarantine")
            pending = folder / "guest.vhdx.pending"
            image.rename(pending)
            (folder / "profile.json").write_bytes(definition.canonical_bytes())
            _remove_private_dir(scratch)
            return pending
        except ProvisioningCleanupError as exc:
            raise ProvisioningCleanupError(
                f"Installer cleanup is uncertain. Check Hyper-V before removing {folder}."
            ) from exc
        except BaseException:
            _remove_private_dir(folder)
            raise

    def _install(
        self,
        definition: EnvironmentDefinition,
        iso: Path,
        image: Path,
        build_payload: BuildPayload,
    ) -> None:
        if self._ps("(Get-VMSwitch -Name " + _ps_quote(self.switch_name) +
                    " -ErrorAction Stop).SwitchType.ToString()", 15).lower() != "internal":
            raise ProvisioningError("provisioning requires a Hyper-V Internal switch")
        name = "ArgusProvision-" + uuid4().hex[:20]
        vm = _ps_quote(name)
        # Collision is checked before mutation; cleanup is restricted to this
        # randomly named VM and runs after success, failure or interruption.
        if self._vm_path(name):
            raise ProvisioningError("provisioning VM name already exists")
        owned = False
        vm_dir = image.parent / "vm"
        answer_iso = (
            create_windows_11_answer_iso(
                definition,
                image.parent,
                build_payload.runtime_manifest,
            )
            if definition.installation.unattended else None
        )
        build_payload_iso = (
            create_windows_build_payload_iso(build_payload, image.parent)
            if definition.installation.unattended else None
        )
        try:
            size = definition.machine.disk_size_gib
            self._ps(f"New-VHD -Path {_ps_quote(str(image))} -SizeBytes {size}GB "
                     "-Dynamic -ErrorAction Stop | Out-Null", 90)
            self._ps(
                f"New-VM -Name {vm} -Generation 2 "
                f"-MemoryStartupBytes {definition.machine.memory_mb}MB "
                f"-VHDPath {_ps_quote(str(image))} "
                f"-Path {_ps_quote(str(vm_dir))} "
                f"-SwitchName {_ps_quote(self.switch_name)} -ErrorAction Stop | Out-Null", 90
            )
            owned = True
            secure_boot = (
                "On -SecureBootTemplate MicrosoftWindows"
                if definition.machine.secure_boot else "Off"
            )
            tpm_setup = (
                f"Set-VMKeyProtector -VMName {vm} -NewLocalKeyProtector; "
                f"Enable-VMTPM -VMName {vm}; "
                if definition.machine.tpm_version == "2.0" else ""
            )
            setup_script = (
                f"Set-VMProcessor -VMName {vm} -Count {definition.machine.cpu_count}; "
                f"Set-VM -Name {vm} -AutomaticCheckpointsEnabled $false "
                "-AutomaticStartAction Nothing -AutomaticStopAction TurnOff; "
                f"Add-VMDvdDrive -VMName {vm} -Path {_ps_quote(str(iso))}; "
                f"$installDrive=Get-VMDvdDrive -VMName {vm} | "
                f"Where-Object {{ $_.Path -eq {_ps_quote(str(iso))} }}; "
                "if (!$installDrive) { throw 'installer DVD is unavailable' }; "
                + (
                    f"Add-VMDvdDrive -VMName {vm} -Path "
                    f"{_ps_quote(str(answer_iso))}; "
                    if answer_iso is not None else ""
                )
                + (
                    f"Add-VMDvdDrive -VMName {vm} -Path "
                    f"{_ps_quote(str(build_payload_iso))}; "
                    if build_payload_iso is not None else ""
                )
                + f"Set-VMFirmware -VMName {vm} -EnableSecureBoot {secure_boot} "
                "-FirstBootDevice $installDrive; "
            ) + tpm_setup + (
                f"Add-VMNetworkAdapterExtendedAcl -VMName {vm} -Action Deny "
                "-Direction Inbound -Weight 1; "
                f"Add-VMNetworkAdapterExtendedAcl -VMName {vm} -Action Deny "
                "-Direction Outbound -Weight 1"
            )
            self._ps(setup_script, 60)
            self._start_installer(name)
            if self._on_started is not None:
                self._on_started(name)
            deadline = time.monotonic() + self.install_timeout_seconds
            while time.monotonic() < deadline:
                if self._ps(f"(Get-VM -Name {vm} -ErrorAction Stop).State.ToString()", 15
                            ).lower() == "off":
                    break
                self._sleep(5)
            else:
                raise ProvisioningError("Hyper-V OS installation did not shut down before timeout")
        finally:
            if not owned:
                # New-VM may have created the VM before a transport failure.
                # Only claim it when Hyper-V reports our private VM path.
                try:
                    reported_path = self._vm_path(name)
                    expected_path = vm_dir / name
                    if reported_path and Path(reported_path).resolve() != expected_path.resolve():
                        raise ProvisioningCleanupError("provisioning VM ownership path differs")
                    owned = bool(reported_path)
                except Exception as exc:
                    raise ProvisioningCleanupError(
                        "cannot establish provisioning VM ownership after failure"
                    ) from exc
            if owned:
                try:
                    self._ps(f"Stop-VM -Name {vm} -TurnOff -Force -ErrorAction SilentlyContinue; "
                             f"Remove-VM -Name {vm} -Force -ErrorAction Stop", 60)
                    if self._vm_path(name):
                        raise ProvisioningCleanupError("provisioning VM remains after removal")
                    if vm_dir.exists():
                        shutil.rmtree(vm_dir)
                except Exception as exc:
                    raise ProvisioningCleanupError("cannot clean up provisioning VM") from exc
        if answer_iso is not None:
            answer_iso.unlink()
        if build_payload_iso is not None:
            build_payload_iso.unlink()
        metadata = self._ps(
            f"$v=Get-VHD -Path {_ps_quote(str(image))} -ErrorAction Stop; "
            "\"$($v.VhdType):$($v.Size)\"", 30,
        )
        try:
            disk_type, virtual_size = metadata.split(":", 1)
            valid = disk_type in {"Dynamic", "Fixed"} and (
                int(virtual_size) >= definition.machine.disk_size_gib * 1024**3
            )
        except (ValueError, TypeError):
            valid = False
        if not valid:
            raise ProvisioningError("Hyper-V image type or virtual size is invalid")

    def _start_installer(self, name: str) -> None:
        # Stock Windows DVDs require a boot-confirmation key. Warm WMI before
        # power-on; the virtual keyboard is exposed only while the VM runs.
        # This applies only to the newly allocated installer's first boot.
        vm = _ps_quote(name)
        self._ps(
            f"$installer=Get-VM -Name {vm} -ErrorAction Stop; "
            "$id=$installer.Id.ToString(); "
            "$system=Get-WmiObject -Namespace root/virtualization/v2 "
            "-Class Msvm_ComputerSystem -Filter (\"Name='\"+$id+\"'\") -ErrorAction Stop; "
            "if ($null -eq $system) { throw 'installer system is unavailable' }; "
            "Get-WmiObject -Namespace root/virtualization/v2 -List "
            "-Class Msvm_Keyboard -ErrorAction Stop | Out-Null; "
            "Start-VM -VM $installer -ErrorAction Stop | Out-Null; "
            "for ($lookup=0; $lookup -lt 20; $lookup++) { "
            "$keyboards=@($system.GetRelated('Msvm_Keyboard')); "
            "if ($keyboards.Count -ne 0) { break }; Start-Sleep -Milliseconds 100 }; "
            "if ($keyboards.Count -ne 1) { throw 'installer keyboard is unavailable' }; "
            "$key=$keyboards[0].GetMethodParameters('TypeKey'); "
            "$key.keyCode=[uint32]32; "
            "$delivered=$false; "
            "for ($i=0; $i -lt 9; $i++) { Start-Sleep -Milliseconds 500; "
            "$result=$keyboards[0].InvokeMethod('TypeKey',$key,$null); "
            "if ($null -eq $result -or $null -eq $result.ReturnValue) "
            "{ throw 'installer boot confirmation failed' }; "
            # Hyper-V may withdraw the firmware keyboard during the handoff.
            # Stop sending keys only after an acknowledged delivery; boot and
            # installation success still require the normal baseline gates.
            "if ($result.ReturnValue -eq 32775 -and $delivered) { break }; "
            "if ($result.ReturnValue -ne 0) { throw 'installer boot confirmation failed' }; "
            "$delivered=$true }",
            60,
        )

    def _vm_path(self, name: str) -> str:
        # A missing-name Get-VM with SilentlyContinue leaves $? false on
        # Windows PowerShell 5.1. Enumerate authoritatively instead: an empty
        # successful query proves absence, while access/WMI failures propagate.
        return self._ps(
            "$v=@(Get-VM -ErrorAction Stop | Where-Object { $_.Name -eq "
            + _ps_quote(name) + " }); "
            "if ($v.Count -gt 1) { throw 'ambiguous provisioning VM ownership' }; "
            "if ($v.Count -eq 1) { "
            "if (![string]::IsNullOrWhiteSpace($v[0].Path)) { $v[0].Path } "
            "else { throw 'provisioning VM ownership path is unavailable' } }", 15,
        )

    def provision(
        self, definition: EnvironmentDefinition, plan: ProvisioningPlan
    ) -> ProvisioningResult:
        if plan.provider != "hyperv" or plan.output_format != "vhdx":
            raise ProvisioningError("Hyper-V plan provider or output format mismatch")
        validate_provider_capabilities(definition, self.capabilities(), output_format="vhdx")
        _require_unattended(definition)
        _require_default_guest_port(self._baseline_settings)
        windows_11_answer_xml(definition)
        if platform.system().lower() != "windows" and self._runner is None:
            raise ProvisioningError("Hyper-V provisioning requires Windows")
        if not self.switch_name:
            raise ProvisioningError("Hyper-V Internal switch name is required")
        if self._baseline_validator is not None and self._runner is None:
            raise ProvisioningError("baseline test hook requires an injected hypervisor runner")
        if self._baseline_validator is None and self._baseline_settings is None:
            raise ProvisioningError("secure Capsule baseline settings are required")
        if (
            self._baseline_validator is None
            and not IsolatedHyperVProvider.provider_capabilities.protected_bootstrap_media
        ):
            # The finished image has to start once as a Capsule, which this provider refuses.
            # Say so now rather than after an hour of installing Windows.
            raise ProvisioningError(
                "Windows images cannot be published yet: starting one needs a protected way to "
                "hand the guest its credentials, and that is not verified. Nothing was installed."
            )

        def validate(image: Path) -> None:
            if self._baseline_validator is not None:
                self._baseline_validator(image)
            else:
                assert self._baseline_settings is not None
                validate_secure_capsule_baseline(
                    definition, image, provider="hyperv", image_format="vhdx",
                    settings=self._baseline_settings,
                )
        return publish_derived_image(
            definition,
            plan,
            lambda iso, image, build_payload: self._install(
                definition, iso, image, build_payload
            ),
            validate_baseline=validate,
            on_stage=self._on_stage,
        )


class LibvirtProvisioner(EnvironmentProvisioner):
    """Build a BIOS/virtio qcow2 or raw image on local system libvirt."""

    def __init__(
        self, *, network_name: str, install_timeout_seconds: float = 7200,
        runner: Callable[[Sequence[str], float], str] | None = None,
        on_started: Callable[[str], None] | None = None,
        sleeper: Callable[[float], None] = time.sleep,
        baseline_settings: CapsuleSettings | None = None,
        baseline_validator: Callable[[Path], None] | None = None,
        qemu_group: str = "",
        secret_store: ArgusSecretStore | None = None,
        on_stage: Callable[[str], None] | None = None,
    ) -> None:
        self.network_name = network_name
        self.install_timeout_seconds = install_timeout_seconds
        self._runner = runner
        self._on_started = on_started
        self._sleep = sleeper
        self._baseline_settings = baseline_settings
        self._baseline_validator = baseline_validator
        self.qemu_group = qemu_group
        self._secret_store = secret_store
        self._on_stage = on_stage

    def capabilities(self) -> ProvisioningProviderCapabilities:
        return ProvisioningProviderCapabilities(
            provider="libvirt", host_platforms=("linux",),
            architectures=("x86_64",), media_types=("iso",),
            image_formats=("qcow2", "raw"), firmware_modes=("bios",),
            disk_buses=("virtio",), network_modes=("host_only",),
        )

    def _run(self, argv: Sequence[str], timeout: float = 30) -> str:
        if self._runner is not None:
            return str(self._runner(tuple(argv), timeout)).strip()
        # virsh translates states such as "shut off", which are compared below.
        return _command(argv, timeout, env={**os.environ, "LC_ALL": "C"})

    def _virsh(self, *args: str, timeout: float = 30) -> str:
        return self._run(("virsh", "-c", "qemu:///system", *args), timeout)

    def _network(self) -> None:
        if not self.network_name or any(c not in "abcdefghijklmnopqrstuvwxyz0123456789-_"
                                        for c in self.network_name):
            raise ProvisioningError("libvirt network name must be a safe lowercase identifier")
        try:
            root = ET.fromstring(self._virsh("net-dumpxml", self.network_name, timeout=15))
        except ET.ParseError as exc:
            raise ProvisioningError("libvirt network XML is invalid") from exc
        if root.tag != "network" or root.findtext("name") != self.network_name or (
            root.find("forward") is not None or root.find("bridge") is None
        ):
            raise ProvisioningError("libvirt provisioning requires a non-forwarding host network")
        if self.network_name not in self._virsh("net-list", "--name", timeout=15).split():
            raise ProvisioningError("libvirt host-only network is not active")

    def _qemu_gid(self) -> int:
        if not self.qemu_group:
            raise ProvisioningError("libvirt provisioning requires an explicit QEMU group")
        import grp

        try:
            gid = grp.getgrnam(self.qemu_group).gr_gid
            if gid not in {*os.getgroups(), os.getgid()}:
                raise ProvisioningError("Argus process must belong to the QEMU group")
            return gid
        except (KeyError, OSError) as exc:
            raise ProvisioningError("cannot resolve configured QEMU group") from exc

    def _grant_qemu_access(self, iso: Path, image: Path) -> None:
        """Let the configured QEMU group traverse/read/write only this build."""
        gid = self._qemu_gid()
        try:
            # A group grant on the private workspace cannot bypass an opaque
            # ancestor such as a user's mode-0700 home directory.
            for parent in (image.parent.parent, *image.parent.parent.parents):
                info = parent.stat()
                if not (info.st_mode & stat.S_IXOTH) and not (
                    info.st_gid == gid and info.st_mode & stat.S_IXGRP
                ):
                    raise ProvisioningError("QEMU cannot traverse the provisioning cache root")
            for path, mode in ((image.parent, 0o2770), (iso, 0o640), (image, 0o660)):
                if path.is_symlink():
                    raise ProvisioningError("libvirt build resource cannot be a symlink")
                os.chown(path, -1, gid)
                path.chmod(mode)
        except OSError as exc:
            raise ProvisioningError("cannot grant QEMU access to private build resources") from exc

    def _domain_xml(
        self,
        name: str,
        iso: Path,
        image: Path,
        definition: EnvironmentDefinition,
        fmt: str,
        *,
        kernel: Path | None = None,
        initrd: Path | None = None,
        seed: Path | None = None,
        build_payload_iso: Path | None = None,
    ) -> str:
        machine = definition.machine
        root = ET.Element("domain", {"type": "kvm"})
        ET.SubElement(root, "name").text = name
        ET.SubElement(root, "memory", {"unit": "MiB"}).text = str(machine.memory_mb)
        ET.SubElement(root, "vcpu").text = str(machine.cpu_count)
        os_node = ET.SubElement(root, "os")
        ET.SubElement(os_node, "type", {"arch": "x86_64"}).text = "hvm"
        if kernel is not None and initrd is not None and seed is not None:
            ET.SubElement(os_node, "kernel").text = str(kernel)
            ET.SubElement(os_node, "initrd").text = str(initrd)
            ET.SubElement(os_node, "cmdline").text = "autoinstall"
        else:
            ET.SubElement(os_node, "boot", {"dev": "cdrom"})
            ET.SubElement(os_node, "boot", {"dev": "hd"})
        # Without ACPI the installer cannot power the machine off, which is how it ends.
        ET.SubElement(ET.SubElement(root, "features"), "acpi")
        ET.SubElement(root, "on_poweroff").text = "destroy"
        ET.SubElement(root, "on_reboot").text = "destroy"
        devices = ET.SubElement(root, "devices")
        disk = ET.SubElement(devices, "disk", {"type": "file", "device": "disk"})
        ET.SubElement(disk, "driver", {"name": "qemu", "type": fmt})
        ET.SubElement(disk, "source", {"file": str(image)})
        ET.SubElement(disk, "target", {"dev": "vda", "bus": "virtio"})
        cd = ET.SubElement(devices, "disk", {"type": "file", "device": "cdrom"})
        ET.SubElement(cd, "driver", {"name": "qemu", "type": "raw"})
        ET.SubElement(cd, "source", {"file": str(iso)})
        ET.SubElement(cd, "target", {"dev": "hda", "bus": "ide"})
        ET.SubElement(cd, "readonly")
        if seed is not None:
            answers = ET.SubElement(
                devices, "disk", {"type": "file", "device": "cdrom"}
            )
            ET.SubElement(answers, "driver", {"name": "qemu", "type": "raw"})
            ET.SubElement(answers, "source", {"file": str(seed)})
            ET.SubElement(answers, "target", {"dev": "hdb", "bus": "ide"})
            ET.SubElement(answers, "readonly")
        if build_payload_iso is not None:
            payload = ET.SubElement(
                devices, "disk", {"type": "file", "device": "cdrom"}
            )
            ET.SubElement(payload, "driver", {"name": "qemu", "type": "raw"})
            ET.SubElement(payload, "source", {"file": str(build_payload_iso)})
            ET.SubElement(payload, "target", {"dev": "hdc", "bus": "ide"})
            ET.SubElement(payload, "readonly")
        interface = ET.SubElement(devices, "interface", {"type": "network"})
        ET.SubElement(interface, "source", {"network": self.network_name})
        ET.SubElement(interface, "model", {"type": "virtio"})
        ET.SubElement(devices, "graphics", {
            "type": "vnc", "autoport": "yes", "port": "-1", "listen": "127.0.0.1"
        })
        ET.SubElement(devices, "console", {"type": "pty"})
        return ET.tostring(root, encoding="unicode")

    def _install(
        self,
        definition: EnvironmentDefinition,
        iso: Path,
        image: Path,
        fmt: str,
        *,
        kernel: Path | None = None,
        initrd: Path | None = None,
        seed: Path | None = None,
        build_payload_iso: Path | None = None,
    ) -> None:
        self._network()
        name = "argus-provision-" + uuid4().hex[:20]
        if self._virsh("list", "--all", "--name").splitlines().count(name):
            raise ProvisioningError("provisioning VM name already exists")
        self._run(("qemu-img", "create", "-f", fmt, str(image),
                   f"{definition.machine.disk_size_gib}G"), 90)
        if self._runner is None or self.qemu_group:
            self._grant_qemu_access(iso, image)
        xml = image.parent / "domain.xml"
        xml.write_text(
            self._domain_xml(
                name,
                iso,
                image,
                definition,
                fmt,
                kernel=kernel,
                initrd=initrd,
                seed=seed,
                build_payload_iso=build_payload_iso,
            ),
            encoding="utf-8",
        )
        owned = False
        try:
            self._virsh("define", str(xml), timeout=60)
            owned = True
            self._virsh("start", name, timeout=60)
            if self._on_started is not None:
                self._on_started(name)
            deadline = time.monotonic() + self.install_timeout_seconds
            while time.monotonic() < deadline:
                if self._virsh("domstate", name, timeout=15).lower() == "shut off":
                    break
                self._sleep(5)
            else:
                raise ProvisioningError("libvirt OS installation did not shut down before timeout")
        finally:
            try:
                if not owned:
                    # virsh define may succeed before an invocation error.
                    # Never destroy a VM unless its disk source is our workdir.
                    try:
                        xml_text = self._virsh("dumpxml", name, timeout=15)
                        root = ET.fromstring(xml_text) if xml_text else None
                        owned = root is not None and any(
                            disk.attrib.get("file") == str(image)
                            for disk in root.findall("./devices/disk/source")
                        )
                    except Exception as exc:
                        raise ProvisioningCleanupError(
                            "cannot establish provisioning VM ownership after failure"
                        ) from exc
                if owned:
                    if self._virsh("domstate", name, timeout=15).lower() != "shut off":
                        self._virsh("destroy", name, timeout=30)
                    self._virsh("undefine", name, timeout=30)
            except Exception as exc:
                raise ProvisioningCleanupError("cannot clean up provisioning VM") from exc
            finally:
                xml.unlink(missing_ok=True)
        if fmt == "qcow2":
            self._run(("qemu-img", "check", "-f", "qcow2", str(image)), 90)
        try:
            metadata = json.loads(self._run(
                ("qemu-img", "info", "--output=json", str(image)), 30
            ))
            valid = metadata.get("format") == fmt and (
                int(metadata.get("virtual-size", 0)) >=
                definition.machine.disk_size_gib * 1024**3
            )
        except (ValueError, TypeError, AttributeError):
            valid = False
        if not valid:
            raise ProvisioningError("libvirt image format or virtual size is invalid")

    def _install_unattended(
        self,
        definition: EnvironmentDefinition,
        iso: Path,
        image: Path,
        fmt: str,
        profile: UbuntuAutoinstallProfile,
        build_payload: BuildPayload,
    ) -> None:
        runner = self._run if self._runner is not None else None
        validate_ubuntu_source_id(iso, profile, runner=runner)
        kernel = image.parent / "ubuntu-vmlinuz"
        initrd = image.parent / "ubuntu-initrd"
        build_payload_iso = image.parent / "argus-build-payload.iso"
        preserve_boot = False
        try:
            self._run(
                (
                    "xorriso",
                    "-as",
                    "mkisofs",
                    "-quiet",
                    "-V",
                    "ARGUS_BUILD",
                    "-o",
                    str(build_payload_iso),
                    str(build_payload.root),
                ),
                90,
            )
            payload_info = build_payload_iso.lstat()
            if (
                not stat.S_ISREG(payload_info.st_mode)
                or payload_info.st_size == 0
                or payload_info.st_nlink != 1
            ):
                raise ProvisioningError(
                    "Ubuntu build payload ISO is missing or invalid"
                )
            for source, destination in (
                ("/casper/vmlinuz", kernel), ("/casper/initrd", initrd),
            ):
                self._run((
                    "xorriso", "-osirrox", "on", "-indev", str(iso),
                    "-extract", source, str(destination),
                ), 90)
                info = destination.lstat()
                if not stat.S_ISREG(info.st_mode) or info.st_size == 0 or info.st_nlink != 1:
                    raise ProvisioningError("Ubuntu installer kernel or initrd is invalid")
            gid = (
                self._qemu_gid()
                if self._runner is None or self.qemu_group
                else None
            )
            if gid is not None:
                for path in (kernel, initrd, build_payload_iso):
                    os.chown(path, -1, gid)
                    path.chmod(0o640)
            with temporary_nocloud_seed_iso(
                profile, workspace=image.parent, qemu_gid=gid, runner=runner,
            ) as seed:
                self._install(
                    definition,
                    iso,
                    image,
                    fmt,
                    kernel=kernel,
                    initrd=initrd,
                    seed=seed,
                    build_payload_iso=build_payload_iso,
                )
        except ProvisioningCleanupError:
            preserve_boot = True
            raise
        finally:
            if not preserve_boot:
                kernel.unlink(missing_ok=True)
                initrd.unlink(missing_ok=True)
                build_payload_iso.unlink(missing_ok=True)

    def provision(self, definition: EnvironmentDefinition,
                  plan: ProvisioningPlan) -> ProvisioningResult:
        if plan.provider != "libvirt" or plan.output_format not in {"qcow2", "raw"}:
            raise ProvisioningError("libvirt plan provider or output format mismatch")
        validate_provider_capabilities(
            definition, self.capabilities(), output_format=plan.output_format
        )
        _require_unattended(definition)
        _require_default_guest_port(self._baseline_settings)
        if platform.system().lower() != "linux" and self._runner is None:
            raise ProvisioningError("libvirt provisioning requires Linux")
        if self._baseline_validator is not None and self._runner is None:
            raise ProvisioningError("baseline test hook requires an injected hypervisor runner")
        if self._baseline_validator is None and self._baseline_settings is None:
            raise ProvisioningError("secure Capsule baseline settings are required")
        if self._runner is None and not self.qemu_group:
            raise ProvisioningError("libvirt provisioning requires an explicit QEMU group")
        baseline_settings = self._baseline_settings
        if baseline_settings is not None and not baseline_settings.libvirt_qemu_group:
            baseline_settings = replace(baseline_settings, libvirt_qemu_group=self.qemu_group)

        def validate(image: Path) -> None:
            if self._baseline_validator is not None:
                self._baseline_validator(image)
            else:
                assert baseline_settings is not None
                validate_secure_capsule_baseline(
                    definition, image, provider="libvirt", image_format=plan.output_format,
                    settings=baseline_settings,
                )
        return publish_derived_image(
            definition, plan,
            lambda iso, image, build_payload: (
                self._install_unattended(
                    definition,
                    iso,
                    image,
                    plan.output_format,
                    UbuntuAutoinstallProfile(
                        definition=definition,
                        password_hash="!",
                        runtime_manifest=build_payload.runtime_manifest,
                    ),
                    build_payload,
                )
            ),
            validate_baseline=validate,
            on_stage=self._on_stage,
        )
