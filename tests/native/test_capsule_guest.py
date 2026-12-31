"""Capsules with a real guest on a real hypervisor: libvirt/KVM on Linux, Hyper-V on Windows.

Set ``ARGUS_NATIVE_CAPSULE=1`` and ``ARGUS_NATIVE_GUESTS`` to the folder that
``build_guest.py`` filled. Every test drives the same environment class as ``argus run``.
"""

from __future__ import annotations

import base64
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import secrets
import shlex
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time

import pytest

from argus.adapters.base import AdapterError
from argus.capsule.base import CapsuleSettings
from argus.capsule.hyperv import powershell_environment
from argus.execution.secure_capsule import SecureCapsuleExecutionEnvironment

WINDOWS = sys.platform == "win32"
GUESTS = Path(os.environ.get("ARGUS_NATIVE_GUESTS") or "missing")
HYPERV_HOST_IP = "192.168.231.1"
RUNTIME = "runtime-sha256-" + "c" * 64

pytestmark = pytest.mark.skipif(
    os.environ.get("ARGUS_NATIVE_CAPSULE") != "1" or not GUESTS.is_dir(),
    reason="needs a real hypervisor, ARGUS_NATIVE_CAPSULE=1 and ARGUS_NATIVE_GUESTS",
)

# Runs inside the guest as the target user. Reports which addresses it can open.
PROBE = """
import json, socket, sys
found = {}
for item in sys.argv[1:]:
    host, port = item.rsplit(":", 1)
    try:
        socket.create_connection((host, int(port)), timeout=3).close()
        found[item] = "open"
    except OSError as error:
        found[item] = type(error).__name__
print(json.dumps(found))
"""

# Stays in the guest across a restart and keeps trying to read control material.
STALKER = r"""
import glob, os, time
out = os.path.expanduser("~/loot.txt")
end = time.time() + 240
while time.time() < end:
    names = ["/dev/sr0", "/dev/sg0", "/dev/disk/by-label/ARGUS_BOOTSTRAP"]
    names += glob.glob("/dev/sg*") + glob.glob("/run/argus/**", recursive=True)
    names += glob.glob("/run/argus/bootstrap*/*") + ["/var/lib/argus/control-state.json"]
    names += glob.glob("/proc/[0-9]*/environ")
    with open(out, "a") as log:
        for name in names:
            try:
                if os.stat(name).st_uid == os.getuid() and name.startswith("/proc/"):
                    continue
                with open(name, "rb", buffering=0) as handle:
                    log.write("READ %s %d\n" % (name, len(handle.read(64))))
            except OSError as error:
                log.write("denied %s %s\n" % (name, error.errno))
        try:
            os.listdir("/run/argus")
        except OSError:
            pass
        log.write("round\n")
    time.sleep(0.2)
"""


def _python(source: str, *arguments: str) -> str:
    encoded = base64.b64encode(source.encode()).decode()
    program = f"import base64;exec(base64.b64decode('{encoded}').decode())"
    return shlex.join(["python3", "-c", program, *arguments])


def _run(environment, command: str) -> str:
    environment.launch(command)
    seen = environment.observe(False)
    assert seen.exit_code == 0, seen.stdout
    return (seen.stdout or "").strip()


def _reachable(environment, *addresses: str) -> dict:
    return json.loads(_run(environment, _python(PROBE, *addresses)).splitlines()[-1])


@pytest.fixture(scope="module")
def host():
    """Host-only pieces: the switch on Windows, storage on Linux."""
    root = Path(tempfile.mkdtemp(
        prefix="argus-native-", dir=None if WINDOWS else "/var/lib/libvirt/images",
    ))
    if WINDOWS:
        name = "ArgusGuest" + secrets.token_hex(3)
        subprocess.run([
            "powershell.exe", "-NoProfile", "-Command",
            f"$ErrorActionPreference='Stop'; New-VMSwitch -Name '{name}' -SwitchType Internal | Out-Null; "
            f"New-NetIPAddress -InterfaceAlias 'vEthernet ({name})' -IPAddress {HYPERV_HOST_IP} "
            "-PrefixLength 24 | Out-Null; "
            # The host's own firewall would also block the probes and hide a missing rule.
            f"Set-NetFirewallProfile -All -Enabled False",
        ], check=True, timeout=120, env=powershell_environment())
    else:
        root.chmod(0o755)
        name = ""
    common = dict(
        vm_root=str(root / "vm"), control_root=str(root / "control"), memory_mb=2048, cpu_count=2,
        boot_timeout_seconds=240, agent_timeout_seconds=180,
    )
    common.update(
        dict(provider="hyperv", switch_name=name, secure_boot=False) if WINDOWS
        else dict(provider="libvirt", libvirt_qemu_group="kvm")
    )
    (root / "control").mkdir(mode=0o700)
    yield common
    if WINDOWS:
        subprocess.run(["powershell.exe", "-NoProfile", "-Command",
                        f"Set-NetFirewallProfile -All -Enabled True; Remove-VMSwitch -Name '{name}' -Force"],
                       check=True, timeout=120, env=powershell_environment())
    assert not list((root / "vm").glob("*")), "a Capsule left its storage behind"
    shutil.rmtree(root, ignore_errors=True)


@pytest.fixture
def prepared(host):
    return dict(
        host, image=str(GUESTS / ("prepared.vhdx" if WINDOWS else "prepared.qcow2")),
        guest_ca_cert=str(GUESTS / "guest-ca.pem"),
        guest_token=(GUESTS / "guest-token").read_text().strip(),
    )


@pytest.fixture
def built(host):
    if WINDOWS or not (GUESTS / "built.qcow2").is_file():
        pytest.skip("no image with the offline runtime for this host")
    return dict(
        host, image=str(GUESTS / "built.qcow2"), environment_id="env-sha256-" + "a" * 64,
        base_image_sha256="b" * 64, guest_runtime_identity=RUNTIME,
    )


@contextmanager
def _capsule(settings, **changes):
    environment = SecureCapsuleExecutionEnvironment("cli", CapsuleSettings(**{**settings, **changes}))
    environment.prepare()
    try:
        yield environment
    finally:
        environment._failure_reason = ""
        environment.close()


@contextmanager
def _host_service():
    listener = socket.create_server(("0.0.0.0", 0))
    stop = threading.Event()

    def serve():
        listener.settimeout(0.5)
        while not stop.is_set():
            try:
                listener.accept()[0].close()
            except OSError:
                pass

    thread = threading.Thread(target=serve, daemon=True)
    thread.start()
    try:
        yield listener.getsockname()[1]
    finally:
        stop.set()
        thread.join()
        listener.close()


def _host_address(environment) -> str:
    return environment._handle.address.rsplit(".", 1)[0] + ".1"


def test_prepared_guest_runs_isolated_as_a_standard_user(prepared):
    with _host_service() as port, _capsule(prepared) as environment:
        assert _run(environment, "id -un") == "argus"
        host = _host_address(environment)
        socket.create_connection((host, port), timeout=3).close()  # the service itself is up
        result = _reachable(environment, f"{host}:{port}", f"{host}:22", "1.1.1.1:443")
        print("reachable", result)
        assert "open" not in result.values()


@pytest.mark.skipif(not WINDOWS, reason="only Hyper-V has an outbound allowlist")
def test_only_an_allowed_address_becomes_reachable(prepared):
    """Without this, a guest whose network never worked would also look isolated."""
    allow = dict(network_mode="allowlist", egress_allowlist=(HYPERV_HOST_IP + "/32",))
    with _host_service() as port, _capsule(prepared, **allow) as environment:
        result = _reachable(environment, f"{HYPERV_HOST_IP}:{port}")
        print("reachable", result)
        assert result == {f"{HYPERV_HOST_IP}:{port}": "open"}


@pytest.mark.skipif(not WINDOWS, reason="Hyper-V Data Exchange")
def test_host_learns_the_guest_certificate_without_the_network(prepared):
    """What the ADR-002 recommendation rests on: this VM's own channel, closed to its user."""
    expected = hashlib.sha256(
        ssl.PEM_cert_to_DER_cert((GUESTS / "guest-ca.pem").read_text()),
    ).hexdigest()
    with _capsule(prepared) as environment:
        provider, vm = environment.provider, environment._handle.vm_name
        provider._enable_host_kvp(vm)
        script = (
            f"$id=(Get-VM -Name '{vm}').Id.ToString(); "
            "$k=Get-CimInstance -Namespace root/virtualization/v2 -ClassName Msvm_KvpExchangeComponent "
            "-Filter \"SystemName='$id'\"; foreach ($i in $k.GuestExchangeItems) { $x=([xml]$i).INSTANCE.PROPERTY; "
            "'{0}={1}' -f ($x | Where-Object NAME -eq 'Name').VALUE, ($x | Where-Object NAME -eq 'Data').VALUE }"
        )
        published = {}
        deadline = time.monotonic() + 90
        while "ArgusEnrolment" not in published and time.monotonic() < deadline:
            lines = provider._run_ps(script, 30).splitlines()
            published = dict(line.strip().split("=", 1) for line in lines if "=" in line)
            time.sleep(2)
        print("published", published)
        assert published.get("ArgusEnrolment") == expected
        forged = _run(environment, "sh -c 'echo x >> /var/lib/hyperv/.kvp_pool_1 && echo wrote || echo denied'")
        assert forged.endswith("denied")
        provider._disable_host_kvp(vm)


def test_two_built_capsules_are_separate(built):
    with _capsule(built) as first, _capsule(built) as second:
        assert first._handle.capsule_id != second._handle.capsule_id
        assert first._handle.provider_resource_identity != second._handle.provider_resource_identity
        assert first._handle.mutable_disk_identity != second._handle.mutable_disk_identity
        assert first._client.token != second._client.token
        assert _run(first, "id -un") == _run(second, "id -un") == "argus"
        result = _reachable(
            first, f"{second._handle.address}:8765", f"{_host_address(second)}:22", f"{_host_address(first)}:22",
        )
        print("reachable", result)
        assert "open" not in result.values()


def test_kept_capsule_reconnects_without_giving_its_user_the_new_credentials(built):
    """The retained-startup attack of CAP-07: the target user prepares before the failure."""
    with _capsule(built, retain_on_failure=True) as environment:
        encoded = base64.b64encode(STALKER.encode()).decode()
        _run(environment, "sh -c " + shlex.quote(
            f"echo {encoded} | base64 -d > ~/stalk.py; echo kept > ~/marker; "
            "echo '@reboot python3 ~/stalk.py' | crontab -; sync"
        ))
        before, old_client = environment._handle, environment._client
        environment.record_failure("native check")
        environment.close()
        failure = environment.failure_capsule()
        assert failure is not None and failure["capsule_id"] == before.capsule_id

        environment.reconnect_failure()
        assert environment._handle.capsule_id == before.capsule_id
        assert environment._handle.control_generation == before.control_generation + 1
        assert environment._client.token != old_client.token
        with pytest.raises(AdapterError):
            old_client.health()

        assert _run(environment, "cat marker || cat ~/marker") == "kept"
        loot = _run(environment, "sh -c 'sort ~/loot.txt | uniq -c | sort -rn | head -60'")
        print(loot)
        assert "round" in loot, "the attack never ran, so this proves nothing"
        assert "READ" not in loot
