"""Run the generated Hyper-V scripts in a real PowerShell with stand-in cmdlets.

The other Hyper-V tests replace the whole PowerShell call, so they cannot notice a script
that does not parse or that reads a property Hyper-V leaves empty.
"""

from __future__ import annotations

import base64
import json
from pathlib import Path
import shutil
import subprocess

import pytest

from argus.capsule.base import CapsuleError, CapsuleRequest, CapsuleSettings
from argus.capsule.control import new_capsule_id
from argus.capsule.hyperv_isolated import IsolatedHyperVProvider
from argus.gui import capsule_checks

PWSH = shutil.which("pwsh") or shutil.which("powershell.exe")
pytestmark = pytest.mark.skipif(PWSH is None, reason="PowerShell is not installed")


def _powershell(script: str) -> str:
    encoded = base64.b64encode(script.encode("utf-16-le")).decode("ascii")
    done = subprocess.run(
        [PWSH, "-NoProfile", "-NonInteractive", "-EncodedCommand", encoded],
        capture_output=True, text=True, errors="replace", timeout=60, check=False,
    )
    if done.returncode:
        raise CapsuleError(done.stderr or done.stdout)
    return done.stdout.strip()


# As documented for VMInternalNetworkAdapter: a host vNIC carries identity but no IPAddresses.
HOST = """
function Get-VMSwitch { param($Name, $ErrorAction) [pscustomobject]@{ Name = $Name } }
function Get-VMNetworkAdapter { param([switch]$ManagementOS, $SwitchName, $ErrorAction)
  [pscustomobject]@{ DeviceId = '%(device)s'; MacAddress = '00155D0A0B0C'; IPAddresses = @() } }
function Get-NetAdapter { param([switch]$IncludeHidden, $ErrorAction)
  [pscustomobject]@{ ifIndex = 4; InterfaceGuid = '{11111111-1111-1111-1111-111111111111}'; MacAddress = 'A4-BB-6D-00-00-01' }
  if ($IncludeHidden) {
    [pscustomobject]@{ ifIndex = 9; InterfaceGuid = '{ABCDEF01-2345-6789-ABCD-EF0123456789}'; MacAddress = '00-15-5D-0A-0B-0C' } } }
function Get-NetIPAddress { param($InterfaceIndex, $AddressFamily, $ErrorAction)
  if ($InterfaceIndex -eq 4) { [pscustomobject]@{ IPAddress = '192.168.1.20' } }
  if ($InterfaceIndex -eq 9) { %(address)s } }
"""


def _host_addresses(device: str, address: str) -> list[str]:
    prelude = HOST % {"device": device, "address": address}
    provider = IsolatedHyperVProvider(runner=lambda script, timeout: _powershell(prelude + script))
    return provider._host_switch_ipv4s("Default Switch")


@pytest.mark.parametrize("device", [
    "{abcdef01-2345-6789-abcd-ef0123456789}",  # matched by interface GUID
    "",  # matched by MAC address
])
def test_host_address_comes_from_the_switch_adapter_only(device):
    assert _host_addresses(device, "[pscustomobject]@{ IPAddress = '172.24.48.1' }") == ["172.24.48.1"]


def test_unconfigured_switch_adapter_is_rejected_with_a_way_out():
    with pytest.raises(CapsuleError, match="Default Switch"):
        _host_addresses("", "[pscustomobject]@{ IPAddress = '169.254.10.1' }")


@pytest.mark.parametrize("address, ready", [("172.24.48.1", True), ("169.254.10.1", False)])
def test_readiness_page_reads_the_same_switch_address(monkeypatch, address, ready):
    """A host vNIC reports no address through Hyper-V, which the page took for a broken switch."""
    prelude = HOST % {
        "device": "{abcdef01-2345-6789-abcd-ef0123456789}",
        "address": f"[pscustomobject]@{{ IPAddress = '{address}' }}",
    } + """
function Get-VMSwitch { param($ErrorAction) [pscustomobject]@{ Name = "Bob's switch"; SwitchType = 'Internal' } }
function Get-VMHost { param($ErrorAction) 'host' }
function New-VM {} function New-VHD {} function Get-VMNetworkAdapterExtendedAcl {}
"""
    monkeypatch.setattr(
        capsule_checks, "hyperv_host",
        lambda: json.loads(_powershell(prelude + capsule_checks._HOST)),
    )
    rows = {}
    usable = capsule_checks._windows_checks(
        lambda label, ok, yes, no: rows.update({label: bool(ok)}), "bob's SWITCH",
    )
    assert rows["Account access"] and rows["Management tools"]
    assert rows["Internal switch"] is ready
    assert usable == (["Bob's switch"] if ready else [])


def _collected_scripts(tmp_path: Path) -> list[str]:
    scripts: list[str] = []

    def runner(script: str, timeout: float) -> str:
        scripts.append(script)
        if "SwitchType.ToString()" in script:
            return "Internal"
        if "-ManagementOS" in script:
            return "172.24.48.1"
        if ".IPAddresses" in script:
            return "172.24.48.20"
        if ".Id.ToString()" in script:
            return "12345678-1234-5678-1234-567812345678"
        if "Get-VMHardDiskDrive" in script and "ForEach-Object { $_.Path }" in script:
            return str(disk)
        if ".State.ToString()" in script:
            return "Off"
        if script.startswith("New-VHD"):
            disk.write_bytes(b"child")
        return ""

    image = tmp_path / "it's a golden image.vhdx"
    image.write_bytes(b"golden")
    capsule_id = new_capsule_id()
    disk = tmp_path / "vm" / capsule_id / "session.vhdx"
    settings = CapsuleSettings(
        image=str(image), switch_name="Bob's switch", vm_root=str(tmp_path / "vm"),
        environment_id="env-sha256-" + "a" * 64, base_image_sha256="b" * 64,
        guest_runtime_identity="runtime-sha256-" + "c" * 64, secure_boot=True, tpm_version="2.0",
        network_mode="allowlist", egress_allowlist=("10.20.30.0/24",),
    )
    request = CapsuleRequest(
        "session", "cli", settings, capsule_id=capsule_id, control_generation=1,
        execution_mode="isolated",
    )
    provider = IsolatedHyperVProvider(runner=runner)
    media = tmp_path / "generation-one.vhdx"
    media.write_bytes(b"disk")
    handle = provider.create_stopped(request)
    provider.attach_bootstrap(handle, media)
    handle = provider.start_existing(handle, request)
    provider.detach_bootstrap(handle, media)
    provider.retain_failure(handle, "it's broken")
    provider.stop_existing(handle)
    provider._cleanup_partial(
        handle.vm_name, tmp_path / "missing", expected_vm_path=tmp_path, expected_disk=disk,
    )
    provider.destroy(handle)
    return scripts


def test_every_provider_script_parses(tmp_path):
    scripts = _collected_scripts(tmp_path)
    assert len(scripts) > 15
    listing = tmp_path / "scripts.json"
    listing.write_text(json.dumps(scripts), encoding="utf-8")
    errors = _powershell(
        f"foreach ($s in (Get-Content -Raw -LiteralPath '{listing}' | ConvertFrom-Json)) {{ "
        "$e=$null; [void][System.Management.Automation.Language.Parser]::ParseInput($s, [ref]$null, [ref]$e); "
        "$e | ForEach-Object { $_.Message + ' in: ' + $s } }"
    )
    assert errors == ""


def test_every_start_installs_the_network_rules_for_the_current_host_address(tmp_path):
    scripts = _collected_scripts(tmp_path)
    start = next(i for i, script in enumerate(scripts) if script.startswith("Start-VM"))
    rules = [i for i, script in enumerate(scripts) if "Add-VMNetworkAdapterExtendedAcl" in script]
    assert len(rules) == 2  # at allocation and again right before the start
    assert rules[-1] < start


def test_windows_powershell_gets_its_own_module_path(monkeypatch):
    monkeypatch.setenv("PSModulePath", r"C:\Program Files\PowerShell\7\Modules")
    seen = {}

    def run(argv, **options):
        seen.update(options["env"])
        return subprocess.CompletedProcess(argv, 0, stdout="ok", stderr="")

    monkeypatch.setattr("argus.capsule.hyperv.subprocess.run", run)
    provider = IsolatedHyperVProvider()
    provider._powershell = "powershell.exe"
    assert provider._run_ps("'ok'") == "ok"
    assert "PATH" in {name.upper() for name in seen}
    assert "PSMODULEPATH" not in {name.upper() for name in seen}

    def page(argv, **options):
        seen.clear()
        seen.update(options["env"])
        return subprocess.CompletedProcess(argv, 0, stdout=b"{}", stderr=b"")

    monkeypatch.setenv("SystemRoot", r"C:\Windows")
    monkeypatch.setattr("argus.gui.capsule_checks.subprocess.run", page)
    assert capsule_checks.hyperv_host() == {}
    assert "PSMODULEPATH" not in {name.upper() for name in seen}


def test_a_hanging_hyperv_is_named_without_the_script(monkeypatch):
    def hang(argv, **options):
        raise subprocess.TimeoutExpired(argv, options["timeout"])

    monkeypatch.setattr("argus.capsule.hyperv.subprocess.run", hang)
    provider = IsolatedHyperVProvider()
    provider._powershell = "powershell.exe"
    with pytest.raises(CapsuleError) as raised:
        provider._host_switch_ipv4s("Default Switch")
    assert str(raised.value) == "Hyper-V did not answer within 20 seconds"


def test_every_stateful_rule_names_its_protocol(tmp_path):
    rules = [
        part for script in _collected_scripts(tmp_path) for part in script.split("; ")
        if part.startswith("Add-VMNetworkAdapterExtendedAcl")
    ]
    assert [rule for rule in rules if "-Stateful $true" in rule and "-Protocol" not in rule] == []
    allowed = [rule for rule in rules if "10.20.30.0/24" in rule]
    assert {"TCP", "UDP"} == {word for rule in allowed for word in rule.split() if word in ("TCP", "UDP")}
    weights = [rule.split("-Weight ")[1].split()[0] for rule in rules[: len(rules) // 2]]
    assert len(weights) == len(set(weights)) + 1  # both denials share the lowest weight


def test_the_denials_are_in_place_before_anything_is_allowed(tmp_path):
    """So a rule that Hyper-V refuses leaves a machine that reaches nothing, not an open one."""
    for script in _collected_scripts(tmp_path):
        actions = [
            part.split("-Action ")[1].split()[0] for part in script.split("; ")
            if part.startswith("Add-VMNetworkAdapterExtendedAcl")
        ]
        if actions:
            assert actions[:2] == ["Deny", "Deny"] and set(actions[2:]) == {"Allow"}
