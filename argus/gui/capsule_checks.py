"""Read-only desktop checks and a separate explicit disposable guest boot test."""

from __future__ import annotations

import ipaddress
import json
import os
import ssl
import subprocess
import sys
from pathlib import Path

from argus._path_safety import has_redirected_ancestor
from argus.capsule.base import CapsuleRequest
from argus.capsule.hyperv import HOST_SWITCH_IPV4_FUNCTION, powershell_environment
from argus.gui import iso_images

# Fixed script. Do not interpolate switch names, paths or other project data.
_HOST = HOST_SWITCH_IPV4_FUNCTION + r"""
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$r = [ordered]@{hypervisor=$null; service=$false; tools=$false; access='unknown'; switches=@()}
try { $r.hypervisor = [bool](Get-CimInstance Win32_ComputerSystem -ErrorAction Stop).HypervisorPresent } catch {}
try { $r.service = (Get-Service vmms -ErrorAction Stop).Status -eq 'Running' } catch {}
try {
    Get-Command Get-VMHost,Get-VMSwitch,Get-VMNetworkAdapter,New-VM,New-VHD,Get-VMNetworkAdapterExtendedAcl -ErrorAction Stop | Out-Null
    $r.tools=$true
    Get-VMHost -ErrorAction Stop | Out-Null
    $switches = @(Get-VMSwitch -ErrorAction Stop)
    $r.access='ok'
    foreach ($s in $switches) {
        $ips = @()
        if ($s.SwitchType -eq 'Internal') {
            try { $ips = @(Get-ArgusSwitchIPv4 $s.Name) } catch {}
        }
        $r.switches += @{name=$s.Name; kind=[string]$s.SwitchType; addresses=$ips}
    }
} catch {
    if ($_.CategoryInfo.Category -in 'PermissionDenied','SecurityError' -or
        $_.FullyQualifiedErrorId -match 'AccessDenied|Unauthorized' -or
        $_.Exception.Message -match 'required permission|denied|not authorized') {
        $r.access='denied'
        # Group membership changes do not refresh an existing logon token.
        try {
            $me=[System.Security.Principal.WindowsIdentity]::GetCurrent()
            $group='S-1-5-32-578'
            if ($group -notin $me.Groups.Value -and
                (Get-LocalGroupMember -SID $group -ErrorAction Stop | Where-Object { $_.SID.Value -eq $me.User.Value })) {
                $r.access='pending'
            }
        } catch {}
    }
}
$r | ConvertTo-Json -Depth 5 -Compress
"""


def hyperv_host() -> dict:
    powershell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    result = subprocess.run(
        [str(powershell), "-NoProfile", "-NonInteractive", "-Command", _HOST],
        capture_output=True, timeout=25, check=True, env=powershell_environment(),
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    )
    return json.loads(result.stdout.decode("utf-8-sig"))


def _has_ipv4(values) -> bool:
    for value in values or ():
        try:
            ip = ipaddress.IPv4Address(value)
        except ValueError:
            continue
        if not (ip.is_link_local or ip.is_unspecified or ip.is_loopback or ip.is_multicast):
            return True
    return False


def _windows_checks(check, switch_name):
    try:
        host = hyperv_host()
    except (OSError, KeyError, ValueError, subprocess.SubprocessError):
        check("Hyper-V", False, "", "Windows could not complete the read-only host check. Check Hyper-V and PowerShell.")
        return []
    check("Hypervisor", host.get("hypervisor") is True, "Windows reports an active hypervisor.",
          "Windows did not confirm a running hypervisor. Check virtualization and the Hyper-V feature.")
    check("VM management", host.get("service"), "The Hyper-V management service is running.",
          "Check the Hyper-V Virtual Machine Management service (VMMS).")
    check("Management tools", host.get("tools"), "Hyper-V PowerShell tools are available.",
          "Install the Hyper-V management tools in Windows Features.")
    access = host.get("access") == "ok"
    problems = {
        "denied": "Windows denied access. Ask an administrator for Hyper-V management access, then sign out and back in.",
        "pending": "Your account is in Hyper-V Administrators. Save your work, sign out of Windows and sign back in to apply the change.",
    }
    check("Account access", access, "This account can query Hyper-V.",
          problems.get(host.get("access"), "Unable to query Hyper-V. Check its service, tools and account access."))
    internal = [s for s in host.get("switches", []) if s.get("kind") == "Internal"]
    names = [s["name"] for s in internal if _has_ipv4(s.get("addresses"))]
    selected = next((s for s in internal if s["name"].casefold() == switch_name.casefold()), None)
    if not access:
        reason = "Recheck after Hyper-V access is available. An Internal switch with host IPv4 is required."
    elif not selected:
        reason = "Select an Internal switch with host IPv4. External and Private switches are unsupported."
    else:
        reason = "The selected switch needs a usable host IPv4 address."
    check("Internal switch", access and selected and selected["name"] in names,
          f"{switch_name} has a host IPv4 address.", reason)
    return names if access else []


def _disk(path: str, windows: bool) -> bool:
    disk = Path(path).expanduser()
    formats = {".vhdx": b"vhdxfile"} if windows else {".raw": b"", ".qcow2": b"QFI\xfb"}
    signature = formats.get(disk.suffix.lower())
    try:
        if (signature is None or str(disk).startswith(("\\\\", "//")) or has_redirected_ancestor(disk)
                or not disk.is_file() or disk.stat().st_size < 512):
            return False
        with disk.open("rb") as stream:
            return stream.read(len(signature)) == signature
    except OSError:
        return False


def _ca(path: str) -> bool:
    try:
        cert = Path(path).expanduser()
        if (not path or str(cert).startswith(("\\\\", "//")) or has_redirected_ancestor(cert)
                or not cert.is_file() or cert.stat().st_size > 4 * 1024 * 1024):
            return False
        ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT).load_verify_locations(cafile=str(cert))
        return True
    except (OSError, ValueError):
        return False


def inspect(api, provider=None, *, boot=False):
    """Use the effective Capsule factory. Never prepare a guest during inspection."""
    rows = []
    switches = []

    def check(name, passed, yes, no):
        rows.append({"label": name, "ok": bool(passed), "detail": yes if passed else no})

    try:
        cfg = api._config()
        session = api._session_view(cfg, "capsule", provider)
        if session["environment"] != "capsule":
            raise ValueError
    except (TypeError, AttributeError, RuntimeError, ValueError, OSError):
        return {"ok": False, "ready": False, "error": "Check the project settings, Capsule provider and execution policy."}
    cc = cfg.execution.capsule
    selected = session["capsule_provider"]
    if selected == "auto":
        selected = "hyperv" if sys.platform == "win32" else "libvirt"
    windows = selected == "hyperv"
    compatible = sys.platform == "win32" if windows else sys.platform.startswith("linux")
    if windows and compatible:
        switches = _windows_checks(check, os.getenv("ARGUS_CAPSULE_SWITCH") or cc.switch_name)
    else:
        check("Platform", compatible, "Linux host selected. The boot test checks the hypervisor.",
              "Hyper-V requires Windows." if windows else "libvirt/KVM requires Linux.")
    ca = os.getenv("ARGUS_CAPSULE_GUEST_CA_CERT") or cc.guest_ca_cert
    valid_ca = not cc.environment_definition and _ca(ca)
    env = None
    try:
        env = cfg.make_execution_environment("cli", "capsule", {
            "provider": selected, "retain_on_failure": False if boot else session["retain"],
        })
        if env.environment_type != "capsule":
            env = None
            raise ValueError
        env._validate_provider_host_platform(env.provider)
        env._resolved_guest_os()
        if cc.environment_definition:
            env._validate_provisioned_security()
        elif windows and valid_ca:
            env.provider._validate_isolation_settings(CapsuleRequest(
                session_id="readiness", adapter_type="cli", settings=env.settings,
            ))
        check("Project policy", True, "The provider matches the configured guest OS and host.", "")
    except Exception:  # noqa: BLE001
        # Exceptions here can include file contents, secret locators or provider output.
        check("Project policy", False, "", "Review guest OS, network isolation, image and guest control settings.")
    if cc.environment_definition:
        blocker = iso_images.host_blocker("windows-11") if windows else ""
        check("Published image", not blocker and rows[-1]["ok"], "Image and provisioning evidence verified.",
              blocker or "Verify the image definition, cache and evidence in Published image.")
    else:
        disk = os.getenv("ARGUS_CAPSULE_IMAGE") or cc.image
        check("Prepared disk", _disk(disk, windows), "The virtual disk header matches the provider.",
              "Select a prepared Generation 2 Windows VHDX with the Argus guest agent. An ISO is installation media."
              if windows else "Select a prepared Linux QCOW2 or RAW disk with the Argus guest agent.")
        check("Guest certificate", valid_ca, "The guest CA file can be loaded.",
              "Choose the HTTPS CA certificate for this guest. The boot test checks the connection.")
        check("Guest credential", env is not None and env.settings.guest_token,
              "The bootstrap token is available.", "Save the prepared guest’s bootstrap token in Prepared disk.")
        check("Control channel", env is not None and env.settings.guest_transport == "https"
              and env.settings.rotate_session_token and not env.settings.allow_insecure_http
              and not env.settings.allow_external_switch,
              "HTTPS and session credential rotation are enabled.",
              "Use HTTPS, session token rotation and an isolated network. Check Machine and host overrides.")
    errors = [row for row in rows if not row["ok"]]
    result = {"ok": True, "provider": selected, "ready": not errors, "checks": rows, "switches": switches,
              "summary": ("Host and project checks passed. Test the guest boot to verify the connection."
                          if not errors else errors[0]["detail"])}
    if not boot or errors or env is None:
        return result
    try:
        env.prepare()
        result["booted"] = True
        result["summary"] = "The guest started, authenticated and closed. The disposable VM was removed."
    except Exception:  # noqa: BLE001 - provider failures may contain credentials
        result.update(booted=False, summary="The guest could not start or authenticate. Check its agent, network, HTTPS certificate and token.")
    finally:
        try:
            env.close()
        except Exception:  # noqa: BLE001 - surface any unconfirmed cleanup without raw provider text
            result.update(booted=False, summary="VM cleanup could not be confirmed. Check the hypervisor before retrying.")
    return result
