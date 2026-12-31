"""PR6 Hyper-V provider with host-only default network isolation."""

from __future__ import annotations

import ipaddress
from dataclasses import replace
from pathlib import Path

from argus.capsule.base import CapsuleCleanupError, CapsuleError, CapsuleHandle, CapsuleRequest
from argus.capsule.hyperv import HyperVProvider, _ps_quote
from argus.capsule.provider_identity import (
    mutable_disk_identity,
    provider_uuid_identity,
)


# Hyper-V integration-component IDs are stable across localized host display
# names. ``Get-VMIntegrationService`` exposes them as the suffix of ``Id``.
_GUEST_SERVICE_INTERFACE_ID = "6C09BB55-D683-4DA0-8931-C9BF705F6480"
_KVP_EXCHANGE_ID = "2A34B1C2-FD73-4043-8A5B-DD2159BC743F"


class IsolatedHyperVProvider(HyperVProvider):
    """Hyper-V provider that installs isolation before the VM is started.

    The virtual-switch ACL is authoritative from first boot packet onward:

    * host -> guest TCP control port is allowed statefully;
    * DHCP can be allowed explicitly for address bootstrap;
    * optional outbound CIDRs are stateful allow rules;
    * everything else is denied inbound and outbound.

    External switches remain rejected even with TLS. PR6's goal is to minimize
    authority, not to make broadly connected Capsule networking convenient.
    """

    bootstrap_media_suffix = ".vhdx"

    def create_bootstrap_media(self, source: Path, output: Path) -> Path:
        from argus.capsule.windows_bootstrap import create_windows_bootstrap_disk

        self._ensure_host()
        return create_windows_bootstrap_disk(source, output, self._run_ps)

    def destroy_bootstrap_media(self, media: Path) -> None:
        from argus.capsule.windows_bootstrap import destroy_windows_bootstrap_disk

        destroy_windows_bootstrap_disk(media, self._run_ps)

    def _validate_isolation_settings(self, request: CapsuleRequest) -> tuple[str, tuple[str, ...]]:
        settings = request.settings
        if not settings.disable_guest_file_copy:
            raise CapsuleError(
                "secure Hyper-V Capsules require Guest Service Interface file-copy isolation; "
                "disable_guest_file_copy cannot be false"
            )
        transport = (settings.guest_transport or "https").lower().strip()
        if transport not in {"https", "http"}:
            raise CapsuleError("capsule.guest_transport must be https or http")
        if transport == "https":
            provisioned = bool(
                settings.environment_id
                and settings.base_image_sha256
                and settings.guest_runtime_identity
            )
            ca = settings.resolved_guest_ca_cert
            if not provisioned and (ca is None or not ca.is_file()):
                raise CapsuleError(
                    "HTTPS Capsule control requires guest_ca_cert pointing to the "
                    "dedicated guest CA/self-signed certificate"
                )
        elif not settings.allow_insecure_http:
            raise CapsuleError(
                "plain HTTP Capsule control is disabled; set guest_transport=https "
                "or explicitly allow_insecure_http for disposable legacy development"
            )

        mode = (settings.network_mode or "host_only").lower().strip()
        if mode not in {"host_only", "allowlist"}:
            raise CapsuleError("capsule.network_mode must be host_only or allowlist")
        if mode == "host_only" and settings.egress_allowlist:
            raise CapsuleError(
                "egress_allowlist requires network_mode=allowlist; host_only permits no "
                "guest-initiated network destinations"
            )

        normalized = []
        for raw in settings.egress_allowlist:
            try:
                network = ipaddress.ip_network(str(raw).strip(), strict=False)
            except ValueError as exc:
                raise CapsuleError(f"invalid Capsule egress CIDR: {raw!r}") from exc
            if network.version != 4:
                raise CapsuleError("PR6 Hyper-V egress allowlist currently supports IPv4 CIDRs only")
            if network.is_multicast:
                raise CapsuleError(f"multicast egress is not permitted: {network}")
            value = str(network)
            if value not in normalized:
                normalized.append(value)
        return transport, tuple(normalized)

    def _host_switch_ipv4s(self, switch_name: str) -> list[str]:
        # Resolve the management-OS vNIC through Hyper-V identity rather than
        # guessing the default "vEthernet (<switch>)" display alias. The latter
        # can be renamed by an administrator without changing switch ownership.
        #
        # A host vNIC does not report its addresses through the Hyper-V cmdlets (only guest
        # adapters fill IPAddresses), so match it to the host's own network adapter by
        # interface GUID, or by MAC address, and read the address there. The built-in
        # Default Switch adapter is hidden, hence -IncludeHidden.
        script = (
            "$ErrorActionPreference='Stop'; "
            "$s=Get-VMSwitch -Name " + _ps_quote(switch_name) + "; "
            "$n=@(Get-NetAdapter -IncludeHidden); "
            "foreach ($a in @(Get-VMNetworkAdapter -ManagementOS -SwitchName $s.Name)) { "
            "$id=([string]$a.DeviceId).Trim('{}'); "
            "$mac=([string]$a.MacAddress) -replace '[^0-9A-Fa-f]',''; "
            "$m=@($n | Where-Object { $id -and ([string]$_.InterfaceGuid).Trim('{}') -eq $id }); "
            "if ($m.Count -eq 0) { $m=@($n | Where-Object { $mac -and "
            "(([string]$_.MacAddress) -replace '[^0-9A-Fa-f]','') -eq $mac }) }; "
            "foreach ($i in $m) { "
            "Get-NetIPAddress -InterfaceIndex $i.ifIndex -AddressFamily IPv4 "
            "-ErrorAction SilentlyContinue | ForEach-Object { $_.IPAddress } } }"
        )
        raw = self._run_ps(script, 20)
        addresses = []
        for line in raw.splitlines():
            candidate = line.strip()
            if not candidate:
                continue
            try:
                address = ipaddress.ip_address(candidate)
            except ValueError:
                continue
            if address.version == 4 and not address.is_link_local and not address.is_unspecified:
                value = str(address)
                if value not in addresses:
                    addresses.append(value)
        if not addresses:
            raise CapsuleError(
                f"Hyper-V switch {switch_name!r} gives this PC no usable IPv4 address, so "
                "Argus cannot limit control to the host. Windows' built-in 'Default Switch' "
                "has one; a switch you created needs a static address on its "
                "vEthernet adapter"
            )
        return addresses

    def _apply_network_isolation(
        self,
        vm_name: str,
        switch_name: str,
        guest_port: int,
        *,
        egress_allowlist: tuple[str, ...],
        allow_dhcp: bool,
    ) -> None:
        host_ips = self._host_switch_ipv4s(switch_name)
        commands = [
            "$ErrorActionPreference='Stop'",
            f"$vm={_ps_quote(vm_name)}",
            "Get-VMNetworkAdapterExtendedAcl -VMName $vm -ErrorAction SilentlyContinue | "
            "Remove-VMNetworkAdapterExtendedAcl -ErrorAction Stop",
        ]

        weight = 1000
        for host_ip in host_ips:
            # Hyper-V supports stateful inbound extended ACLs. A stateful inbound
            # allow dynamically permits only the matching outbound return flow,
            # so do not replace this with a broad outbound control response rule.
            commands.append(
                "Add-VMNetworkAdapterExtendedAcl -VMName $vm -Action Allow "
                f"-Direction Inbound -RemoteIPAddress {_ps_quote(host_ip)} "
                f"-LocalPort {_ps_quote(str(int(guest_port)))} -Protocol TCP "
                f"-Weight {weight} -Stateful $true"
            )
            weight -= 1

        if allow_dhcp:
            commands.extend(
                [
                    "Add-VMNetworkAdapterExtendedAcl -VMName $vm -Action Allow "
                    "-Direction Outbound -LocalPort 68 -RemotePort 67 -Protocol UDP "
                    "-Weight 900 -Stateful $true",
                    "Add-VMNetworkAdapterExtendedAcl -VMName $vm -Action Allow "
                    "-Direction Inbound -LocalPort 68 -RemotePort 67 -Protocol UDP "
                    "-Weight 899",
                ]
            )

        weight = 800
        for network in egress_allowlist:
            # Hyper-V rejects a stateful rule that names no protocol.
            for protocol in ("TCP", "UDP"):
                commands.append(
                    "Add-VMNetworkAdapterExtendedAcl -VMName $vm -Action Allow "
                    f"-Direction Outbound -RemoteIPAddress {_ps_quote(network)} "
                    f"-Protocol {protocol} -Weight {weight} -Stateful $true"
                )
                weight -= 1

        commands.extend(
            [
                "Add-VMNetworkAdapterExtendedAcl -VMName $vm -Action Deny "
                "-Direction Inbound -Weight 1",
                "Add-VMNetworkAdapterExtendedAcl -VMName $vm -Action Deny "
                "-Direction Outbound -Weight 1",
            ]
        )
        self._run_ps("; ".join(commands), 45)

    def _disable_and_verify_integration_service(
        self,
        vm_name: str,
        service_id: str,
        service_label: str,
    ) -> None:
        # ``Name`` is localized by Windows. Match the stable component GUID at
        # the end of the VMIntegrationComponent ``Id`` instead, e.g.
        # ``Microsoft:<VM-GUID>\<component-GUID>``.
        quoted_id = _ps_quote(service_id.upper())
        quoted_label = _ps_quote(service_label)
        service_query = (
            "Get-VMIntegrationService -VMName " + _ps_quote(vm_name) +
            " | Where-Object { ([string]$_.Id).ToUpperInvariant().EndsWith('\\' + " +
            quoted_id + ") }"
        )
        self._run_ps(
            "$ErrorActionPreference='Stop'; "
            "$svc=" + service_query + "; "
            "if (-not $svc) { throw (" + quoted_label + " + ' integration service not found') }; "
            "if (@($svc).Count -ne 1) { throw (" + quoted_label + " + ' integration service ID is ambiguous') }; "
            "if ($svc.Enabled) { Disable-VMIntegrationService -VMIntegrationService $svc -ErrorAction Stop }; "
            "$verify=" + service_query + "; "
            "if (-not $verify -or @($verify).Count -ne 1 -or $verify.Enabled) { throw (" +
            quoted_label + " + ' remains enabled') }",
            20,
        )

    def _disable_host_file_copy(self, vm_name: str) -> None:
        self._disable_and_verify_integration_service(
            vm_name,
            _GUEST_SERVICE_INTERFACE_ID,
            "Guest Service Interface",
        )

    def _disable_host_kvp(self, vm_name: str) -> None:
        self._disable_and_verify_integration_service(
            vm_name,
            _KVP_EXCHANGE_ID,
            "Key-Value Pair Exchange",
        )

    def create(self, request: CapsuleRequest) -> CapsuleHandle:
        self._ensure_host()
        settings = request.settings
        transport, egress_allowlist = self._validate_isolation_settings(request)

        if settings.provider.lower() != "hyperv":
            raise CapsuleError(f"IsolatedHyperVProvider cannot handle provider {settings.provider!r}")
        if not settings.guest_token:
            raise CapsuleError(
                "Capsule bootstrap token is missing; set ARGUS_CAPSULE_GUEST_TOKEN on the host"
            )
        if settings.allow_external_switch:
            raise CapsuleError(
                "External Hyper-V switches remain disabled in PR6; use an Internal switch "
                "plus an explicit egress allowlist"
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
                "-AutomaticStartAction Nothing -AutomaticStopAction TurnOff",
                30,
            )

            if settings.secure_boot is not None:
                boot_mode = (
                    "On -SecureBootTemplate MicrosoftWindows"
                    if settings.secure_boot else "Off"
                )
                self._run_ps(
                    f"Set-VMFirmware -VMName {_ps_quote(vm_name)} "
                    f"-EnableSecureBoot {boot_mode} -ErrorAction Stop",
                    30,
                )
            if settings.tpm_version:
                if settings.tpm_version != "2.0":
                    raise CapsuleError("Hyper-V Capsule supports TPM 2.0 only")
                self._run_ps(
                    f"Set-VMKeyProtector -VMName {_ps_quote(vm_name)} "
                    "-NewLocalKeyProtector -ErrorAction Stop; "
                    f"Enable-VMTPM -VMName {_ps_quote(vm_name)} -ErrorAction Stop",
                    30,
                )

            self._disable_host_file_copy(vm_name)
            self._apply_network_isolation(
                vm_name,
                settings.switch_name,
                settings.guest_port,
                egress_allowlist=egress_allowlist,
                allow_dhcp=settings.allow_dhcp,
            )

            self._run_ps(
                f"Start-VM -Name {_ps_quote(vm_name)} | Out-Null",
                60,
            )
            address = self._wait_for_guest_address(
                vm_name,
                settings.boot_timeout_seconds,
                requested_address=settings.guest_address,
            )
            self._disable_host_kvp(vm_name)
            return CapsuleHandle(
                session_id=request.session_id,
                provider=self.provider_name,
                vm_name=vm_name,
                root_dir=str(root),
                address=address,
                guest_port=settings.guest_port,
                transport=transport,
            )
        except BaseException as create_exc:  # Ctrl+C must not leave a VM behind
            cleanup_exc = self._cleanup_partial(vm_name, root)
            if cleanup_exc is not None:
                raise CapsuleError(
                    "Hyper-V Capsule creation failed and partial cleanup also failed: "
                    f"create={create_exc}; cleanup={cleanup_exc}"
                ) from create_exc
            raise


    def _enable_host_kvp(self, vm_name: str) -> None:
        quoted_id = _ps_quote(_KVP_EXCHANGE_ID.upper())
        query = (
            "Get-VMIntegrationService -VMName " + _ps_quote(vm_name)
            + " | Where-Object { ([string]$_.Id).ToUpperInvariant().EndsWith('\\' + "
            + quoted_id + ") }"
        )
        self._run_ps(
            "$ErrorActionPreference='Stop'; $svc=" + query + "; "
            "if (-not $svc -or @($svc).Count -ne 1) "
            "{ throw 'Key-Value Pair Exchange integration service unavailable' }; "
            "if (-not $svc.Enabled) "
            "{ Enable-VMIntegrationService -VMIntegrationService $svc -ErrorAction Stop }",
            20,
        )

    def create_stopped(self, request: CapsuleRequest) -> CapsuleHandle:
        self._ensure_host()
        settings = request.settings
        transport, egress_allowlist = self._validate_isolation_settings(request)
        if settings.provider.lower() != "hyperv":
            raise CapsuleError(
                f"IsolatedHyperVProvider cannot handle provider {settings.provider!r}"
            )
        if not request.capsule_id:
            raise CapsuleError("stopped Hyper-V allocation requires a stable Capsule ID")
        if settings.allow_external_switch:
            raise CapsuleError("External Hyper-V switches are not permitted")
        if settings.guest_input_mode not in {"safe", "semantic", "physical", "legacy"}:
            raise CapsuleError("guest_input_mode must be safe/semantic or physical/legacy")
        if settings.memory_mb < 1024 or settings.cpu_count < 1:
            raise CapsuleError("Capsule CPU/memory contract is invalid")
        if not (1 <= settings.guest_port <= 65535):
            raise CapsuleError("capsule.guest_port must be between 1 and 65535")

        image = Path(settings.image).expanduser()
        if not settings.image or not image.is_file():
            raise CapsuleError(f"Capsule golden image not found: {settings.image!r}")
        image = image.resolve()
        self._validate_switch(settings.switch_name)

        root_parent = settings.resolved_vm_root
        root_parent.mkdir(parents=True, exist_ok=True)
        root = root_parent / request.capsule_id
        if root.exists():
            raise CapsuleError(f"Capsule directory already exists: {root}")
        vm_name = "Argus-" + request.capsule_id.removeprefix("cap-")[:20]
        child_vhd = root / "session.vhdx"
        vm_path = root / "vm"
        collision = self._run_ps(
            "$ErrorActionPreference='Stop'; "
            f"$v=@(Get-VM -ErrorAction Stop | Where-Object {{ $_.Name -eq {_ps_quote(vm_name)} }}); "
            "if ($v.Count) { 'present' }", 15,
        ).strip()
        if collision:
            raise CapsuleError("Hyper-V Capsule VM already exists; refusing allocation")
        root.mkdir(parents=False)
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
                f"Set-VMProcessor -VMName {_ps_quote(vm_name)} "
                f"-Count {int(settings.cpu_count)}; "
                f"Set-VM -Name {_ps_quote(vm_name)} "
                "-AutomaticCheckpointsEnabled $false "
                "-AutomaticStartAction Nothing -AutomaticStopAction TurnOff",
                30,
            )
            if settings.secure_boot is not None:
                boot_mode = (
                    "On -SecureBootTemplate MicrosoftWindows"
                    if settings.secure_boot else "Off"
                )
                self._run_ps(
                    f"Set-VMFirmware -VMName {_ps_quote(vm_name)} "
                    f"-EnableSecureBoot {boot_mode} -ErrorAction Stop",
                    30,
                )
            if settings.tpm_version:
                if settings.tpm_version != "2.0":
                    raise CapsuleError("Hyper-V Capsule supports TPM 2.0 only")
                self._run_ps(
                    f"Set-VMKeyProtector -VMName {_ps_quote(vm_name)} "
                    "-NewLocalKeyProtector -ErrorAction Stop; "
                    f"Enable-VMTPM -VMName {_ps_quote(vm_name)} -ErrorAction Stop",
                    30,
                )
            self._disable_host_file_copy(vm_name)
            self._apply_network_isolation(
                vm_name,
                settings.switch_name,
                settings.guest_port,
                egress_allowlist=egress_allowlist,
                allow_dhcp=settings.allow_dhcp,
            )
            vm_id = self._run_ps(
                f"(Get-VM -Name {_ps_quote(vm_name)} -ErrorAction Stop).Id.ToString()",
                15,
            ).strip()
            return CapsuleHandle(
                session_id=request.session_id,
                provider=self.provider_name,
                vm_name=vm_name,
                root_dir=str(root),
                address="",
                guest_port=settings.guest_port,
                transport=transport,
                guest_os="windows",
                architecture="x86_64",
                capsule_id=request.capsule_id,
                execution_mode=request.execution_mode,
                provider_resource_identity=provider_uuid_identity(
                    "hyperv", vm_id
                ),
                mutable_disk_identity=mutable_disk_identity(child_vhd),
            )
        except BaseException as create_exc:  # Ctrl+C must not leave a VM behind
            cleanup_exc = self._cleanup_partial(
                vm_name, root, expected_vm_path=vm_path / vm_name, expected_disk=child_vhd,
            )
            if cleanup_exc is not None:
                raise CapsuleCleanupError(
                    "Hyper-V stopped allocation failed and cleanup also failed: "
                    f"create={create_exc}; cleanup={cleanup_exc}"
                ) from create_exc
            raise

    def inspect_ownership(self, handle: CapsuleHandle) -> tuple[str, str]:
        root = Path(handle.root_dir)
        disk = root / "session.vhdx"
        vm_id = self._run_ps(
            f"(Get-VM -Name {_ps_quote(handle.vm_name)} -ErrorAction Stop).Id.ToString()",
            15,
        ).strip()
        attached = self._run_ps(
            f"Get-VMHardDiskDrive -VMName {_ps_quote(handle.vm_name)} "
            "| ForEach-Object { $_.Path }",
            15,
        )
        expected = str(disk.resolve()).lower()
        if expected not in {line.strip().lower() for line in attached.splitlines()}:
            raise CapsuleError("Hyper-V mutable disk is no longer attached to the Capsule")
        return (
            provider_uuid_identity("hyperv", vm_id),
            mutable_disk_identity(disk),
        )

    def attach_bootstrap(self, handle: CapsuleHandle, media: Path) -> None:
        media = Path(media).resolve()
        if not media.is_file() or media.suffix.lower() != ".vhdx":
            raise CapsuleError("protected Capsule bootstrap VHDX is missing")
        state = self._run_ps(
            f"(Get-VM -Name {_ps_quote(handle.vm_name)} -ErrorAction Stop).State.ToString()",
            15,
        ).strip().lower()
        if state != "off":
            raise CapsuleError("Hyper-V bootstrap media must be attached while VM is off")
        self._run_ps(
            "$ErrorActionPreference='Stop'; "
            f"if ((Get-VHD -Path {_ps_quote(str(media))} -ErrorAction Stop).Attached) "
            "{ throw 'bootstrap disk is already attached' }; "
            f"Add-VMHardDiskDrive -VMName {_ps_quote(handle.vm_name)} "
            f"-ControllerType SCSI -Path {_ps_quote(str(media))} -ErrorAction Stop | Out-Null; "
            f"$d=Get-VMHardDiskDrive -VMName {_ps_quote(handle.vm_name)} "
            f"| Where-Object {{ $_.Path -eq {_ps_quote(str(media))} }}; "
            "if (@($d).Count -ne 1 -or $d.ControllerType -ne 'SCSI') "
            "{ throw 'bootstrap disk attachment failed' }",
            30,
        )

    def detach_bootstrap(self, handle: CapsuleHandle, media: Path) -> None:
        media = Path(media).resolve()
        self._run_ps(
            "$ErrorActionPreference='Stop'; "
            f"$d=Get-VMHardDiskDrive -VMName {_ps_quote(handle.vm_name)} "
            f"| Where-Object {{ $_.Path -eq {_ps_quote(str(media))} }}; "
            "if ($d) { $d | Remove-VMHardDiskDrive -ErrorAction Stop }; "
            f"$left=Get-VMHardDiskDrive -VMName {_ps_quote(handle.vm_name)} "
            f"| Where-Object {{ $_.Path -eq {_ps_quote(str(media))} }}; "
            "if ($left) { throw 'bootstrap disk remains attached' }",
            30,
        )

    def start_existing(
        self,
        handle: CapsuleHandle,
        request: CapsuleRequest,
    ) -> CapsuleHandle:
        if request.capsule_id != handle.capsule_id:
            raise CapsuleError("Hyper-V reconnect Capsule ID mismatch")
        self.inspect_ownership(handle)
        # The Default Switch gives the host a new subnet after a reboot, so a kept Capsule's
        # rules can name an address the host no longer has. Install them again before every
        # start; the VM is still off.
        _transport, egress_allowlist = self._validate_isolation_settings(request)
        self._apply_network_isolation(
            handle.vm_name,
            request.settings.switch_name,
            handle.guest_port,
            egress_allowlist=egress_allowlist,
            allow_dhcp=request.settings.allow_dhcp,
        )
        self._enable_host_kvp(handle.vm_name)
        self._run_ps(
            f"Start-VM -Name {_ps_quote(handle.vm_name)} -ErrorAction Stop | Out-Null",
            60,
        )
        try:
            address = self._wait_for_guest_address(
                handle.vm_name,
                request.settings.boot_timeout_seconds,
                requested_address=request.settings.guest_address,
            )
        finally:
            self._disable_host_kvp(handle.vm_name)
        return replace(
            handle,
            session_id=request.session_id,
            address=address,
            control_generation=request.control_generation,
            execution_mode=request.execution_mode,
        )

    def stop_existing(self, handle: CapsuleHandle) -> None:
        self._run_ps(
            "$vm=Get-VM -Name " + _ps_quote(handle.vm_name)
            + " -ErrorAction Stop; "
            "if ($vm.State -ne 'Off') "
            "{ Stop-VM -VM $vm -TurnOff -Force -ErrorAction Stop }",
            60,
        )
