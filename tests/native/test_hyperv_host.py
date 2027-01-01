"""Host-side Capsule checks on a real Hyper-V, no guest operating system needed.

Opt in with ``ARGUS_NATIVE_CAPSULE=1`` in an elevated session: the tests create a private
Internal switch, small virtual machines and one local standard user, and remove them. Set
``ARGUS_NATIVE_SWITCH`` to check a switch that already exists, such as ``Default Switch``.
"""

from __future__ import annotations

from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import sys
import tempfile
import time

import pytest

from argus.capsule.base import CapsuleError, CapsuleRequest, CapsuleSettings
from argus.capsule.bootstrap import create_bootstrap_attempt
from argus.capsule.bootstrap_service import prepare_bootstrap_service
from argus.capsule.control import new_capsule_id
from argus.capsule.windows_bootstrap import create_windows_bootstrap_disk
from argus.capsule.hyperv_isolated import (
    _GUEST_SERVICE_INTERFACE_ID, _KVP_EXCHANGE_ID, IsolatedHyperVProvider,
)
from argus.gui import capsule_checks

pytestmark = pytest.mark.skipif(
    sys.platform != "win32" or os.environ.get("ARGUS_NATIVE_CAPSULE") != "1",
    reason="needs a real Hyper-V host and ARGUS_NATIVE_CAPSULE=1",
)

HOST_IP = "192.168.231.1"
RUNTIME = "runtime-sha256-" + "c" * 64


@pytest.fixture(scope="module")
def provider():
    provider = IsolatedHyperVProvider()
    provider._ensure_host()
    return provider


@pytest.fixture(scope="module")
def switch(provider):
    existing = os.environ.get("ARGUS_NATIVE_SWITCH")
    if existing:
        yield existing
        return
    name = "ArgusNative" + secrets.token_hex(3)
    provider._run_ps(
        "$ErrorActionPreference='Stop'; "
        f"New-VMSwitch -Name '{name}' -SwitchType Internal | Out-Null; "
        f"New-NetIPAddress -InterfaceAlias 'vEthernet ({name})' -IPAddress {HOST_IP} "
        "-PrefixLength 24 | Out-Null", 120,
    )
    yield name
    provider._run_ps(f"Remove-VMSwitch -Name '{name}' -Force", 60)


@pytest.fixture
def workspace():
    # A short path outside the profile; pytest's own directory is deep and per user.
    with tempfile.TemporaryDirectory(prefix="argus-native-", ignore_cleanup_errors=True) as name:
        yield Path(name).resolve()


def _request(provider, switch, workspace, **overrides) -> CapsuleRequest:
    golden = workspace / "golden.vhdx"
    if not golden.exists():
        provider._run_ps(f"New-VHD -Path '{golden}' -Dynamic -SizeBytes 1GB | Out-Null", 60)
    values = dict(
        image=str(golden), switch_name=switch, vm_root=str(workspace / "vm"), memory_mb=1024,
        cpu_count=1, boot_timeout_seconds=3, environment_id="env-sha256-" + "a" * 64,
        base_image_sha256="b" * 64, guest_runtime_identity=RUNTIME,
    )
    values.update(overrides)
    return CapsuleRequest(
        "session", "cli", CapsuleSettings(**values), capsule_id=new_capsule_id(),
        control_generation=1, execution_mode="isolated",
    )


def _state(provider, handle) -> str:
    return provider._run_ps(f"(Get-VM -Name '{handle.vm_name}').State.ToString()", 30)


def _service_enabled(provider, handle, service_id: str) -> str:
    return provider._run_ps(
        f"(Get-VMIntegrationService -VMName '{handle.vm_name}' | "
        f"Where-Object {{ ([string]$_.Id).ToUpperInvariant().EndsWith('{service_id}') }}).Enabled", 30,
    )


def _reporting(run):
    """Argus hides why building the disk failed, because the payload is secret. Show it here."""
    def wrapped(script, timeout):
        try:
            return run(script, timeout)
        except CapsuleError as exc:
            print("PowerShell:", exc)
            raise
    return wrapped


@pytest.fixture
def media(provider, workspace):
    attempt = create_bootstrap_attempt(
        workspace / "attempts", capsule_id=new_capsule_id(), control_generation=1,
        execution_mode="isolated", runtime_identity=RUNTIME,
    )
    disk = create_windows_bootstrap_disk(
        attempt.root, workspace / "bootstrap.vhdx", _reporting(provider._run_ps),
    )
    yield attempt, disk
    provider.destroy_bootstrap_media(disk)
    attempt.destroy()


def test_host_address_is_found_although_hyperv_reports_none(provider, switch):
    reported = provider._run_ps(
        f"@((Get-VMNetworkAdapter -ManagementOS -SwitchName '{switch}').IPAddresses) -join ','", 30,
    )
    assert reported == ""
    found = provider._host_switch_ipv4s(switch)
    print("host address", found)
    assert len(found) == 1
    assert found == [HOST_IP] or os.environ.get("ARGUS_NATIVE_SWITCH")


def test_readiness_page_accepts_the_switch(switch):
    started = time.monotonic()
    host = capsule_checks.hyperv_host()
    print("host", json.dumps(host), f"{time.monotonic() - started:.1f}s")
    rows = {}
    usable = capsule_checks._windows_checks(
        lambda label, ok, yes, no: rows.update({label: yes if ok else no}), switch,
    )
    assert switch in usable
    assert rows["Internal switch"] == f"{switch} has a host IPv4 address."


def test_capsule_lifecycle(provider, switch, workspace, media):
    _attempt, disk = media
    request = _request(provider, switch, workspace)
    handle = provider.create_stopped(request)
    try:
        assert _state(provider, handle) == "Off"
        assert _service_enabled(provider, handle, _GUEST_SERVICE_INTERFACE_ID) == "False"
        rules = json.loads(provider._run_ps(
            f"Get-VMNetworkAdapterExtendedAcl -VMName '{handle.vm_name}' | Sort-Object Weight | "
            "ForEach-Object { @{ d=[string]$_.Direction; a=[string]$_.Action; r=[string]$_.RemoteIPAddress; "
            "lp=[string]$_.LocalPort; p=[string]$_.Protocol; s=[bool]$_.Stateful; w=[int]$_.Weight } } | "
            "ConvertTo-Json", 30,
        ))
        print("rules", json.dumps(rules))
        allowed = [rule for rule in rules if rule["a"] == "Allow"]
        denied = [rule for rule in rules if rule["a"] == "Deny"]
        assert {rule["d"] for rule in denied} == {"Inbound", "Outbound"}
        assert max(rule["w"] for rule in denied) < min(rule["w"] for rule in allowed)
        control = [rule for rule in allowed if rule["lp"] == "8765"]
        assert [(rule["d"], rule["r"], rule["s"]) for rule in control] == [
            ("Inbound", *provider._host_switch_ipv4s(switch), True)
        ]

        provider.attach_bootstrap(handle, disk)
        identity = provider.inspect_ownership(handle)
        assert identity == (handle.provider_resource_identity, handle.mutable_disk_identity)

        # The disk has no operating system, so no address arrives. The start itself is real.
        with pytest.raises(CapsuleError, match="Default Switch"):
            provider.start_existing(handle, request)
        assert _state(provider, handle) == "Running"
        assert _service_enabled(provider, handle, _KVP_EXCHANGE_ID) == "False"
        with pytest.raises(CapsuleError, match="while VM is off"):
            provider.attach_bootstrap(handle, disk)

        provider.detach_bootstrap(handle, disk)
        provider.detach_bootstrap(handle, disk)
        attached = provider._run_ps(
            f"@(Get-VMHardDiskDrive -VMName '{handle.vm_name}').Count", 30,
        )
        assert attached == "1"

        failure = provider.retain_failure(handle, "native check")
        assert failure.vm_state == "Off"
        assert provider.inspect_ownership(handle) == identity
    finally:
        provider.destroy(handle)
    assert not Path(handle.root_dir).exists()
    assert provider._run_ps(f"@(Get-VM | Where-Object {{ $_.Name -eq '{handle.vm_name}' }}).Count", 30) == "0"


def test_two_capsules_share_nothing_but_the_base_image(provider, switch, workspace):
    handles = [provider.create_stopped(_request(provider, switch, workspace)) for _ in range(2)]
    try:
        first, second = handles
        assert first.provider_resource_identity != second.provider_resource_identity
        assert first.mutable_disk_identity != second.mutable_disk_identity
        assert first.root_dir != second.root_dir
    finally:
        for handle in handles:
            provider.destroy(handle)


@pytest.fixture(scope="module")
def standard_user(provider):
    import win32net
    import win32netcon
    import win32security

    name, password = "argus-native", secrets.token_urlsafe(24) + "aA1!"
    win32net.NetUserAdd(None, 1, {
        "name": name, "password": password, "priv": win32netcon.USER_PRIV_USER, "home_dir": "",
        "comment": "Argus native check", "flags": win32netcon.UF_SCRIPT, "script_path": "",
    })
    users, _, _ = win32security.LookupAccountSid(
        None, win32security.CreateWellKnownSid(win32security.WinBuiltinUsersSid, None),
    )
    win32net.NetLocalGroupAddMembers(None, users, 3, [{"domainandname": name}])

    @contextmanager
    def acting():
        token = win32security.LogonUser(
            name, ".", password, win32security.LOGON32_LOGON_NETWORK,
            win32security.LOGON32_PROVIDER_DEFAULT,
        )
        win32security.ImpersonateLoggedOnUser(token)
        try:
            yield
        finally:
            win32security.RevertToSelf()
            token.Close()

    yield acting
    win32net.NetUserDel(None, name)


def _denied(action) -> bool:
    try:
        action()
    except PermissionError:
        return True
    except Exception as exc:  # pywintypes.error carries the Windows code
        return getattr(exc, "winerror", None) == 5
    return False


def test_standard_user_cannot_touch_the_startup_disk_or_the_host_channel(
    provider, workspace, media, standard_user,
):
    """The part of the ADR-002 attack that needs a Windows kernel but no guest.

    Attached to the guest or mounted here, the medium is the same fixed NTFS disk.
    """
    import win32con
    import win32file
    import winreg

    attempt, disk = media
    mounted = provider._run_ps(
        f"$d=Mount-VHD -Path '{disk}' -PassThru | Get-Disk; "
        "$l=($d | Get-Partition | Where-Object DriveLetter).DriveLetter; \"$($d.Number) $l\"", 60,
    )
    number, letter = mounted.split()
    root = Path(f"{letter}:\\")
    identity = workspace / "runtime-identity.json"
    identity.write_text(json.dumps({"runtime_identity": RUNTIME}), encoding="utf-8")
    state = workspace / "state"

    def open_raw(name):
        win32file.CreateFile(
            name, win32con.GENERIC_READ, win32con.FILE_SHARE_READ | win32con.FILE_SHARE_WRITE,
            None, win32con.OPEN_EXISTING, 0, None,
        ).Close()

    def write_guest_channel():
        path = r"SOFTWARE\Microsoft\Virtual Machine\Guest"
        with winreg.CreateKeyEx(winreg.HKEY_LOCAL_MACHINE, path, 0, winreg.KEY_SET_VALUE) as key:
            winreg.SetValueEx(key, "ArgusNativeCheck", 0, winreg.REG_SZ, "forged")

    try:
        prepared = prepare_bootstrap_service(
            runtime_identity_file=identity, control_state_file=state / "control-state.json",
            staging_parent=state / "bootstrap",
        )
        assert prepared.manifest.capsule_id == attempt.manifest.capsule_id
        open_raw(f"\\\\.\\PhysicalDrive{number}")  # an administrator can, so the denials below mean something

        with standard_user():
            assert Path(r"C:\Windows\win.ini").read_bytes()
            attempts = {
                "list the disk": lambda: list(root.iterdir()),
                "read the token": lambda: (root / "bootstrap.token").read_bytes(),
                "read the key": lambda: (root / "tls-key.pem").read_bytes(),
                "write to the disk": lambda: (root / "added.txt").write_text("x"),
                "read the raw volume": lambda: open_raw(f"\\\\.\\{letter}:"),
                "read the raw disk": lambda: open_raw(f"\\\\.\\PhysicalDrive{number}"),
                "read the staged key": lambda: prepared.tls_key_path.read_bytes(),
                "write the host channel": write_guest_channel,
            }
            outcome = {name: _denied(action) for name, action in attempts.items()}
        print("denied", json.dumps(outcome))
        assert all(outcome.values()), outcome
        prepared.cleanup_all_staging()
    finally:
        provider._run_ps(f"Dismount-VHD -Path '{disk}'", 60)
