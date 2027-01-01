"""Ctrl+C while a Capsule starts removes what was created, and stays an interrupt.

Each test interrupts the allocation at one hypervisor command after another, before or after
it took effect, and then looks at what the host still holds.
"""

from __future__ import annotations

import json
from pathlib import Path
import re
import uuid
import xml.etree.ElementTree as ET

import pytest

from argus.capsule.base import CapsuleCleanupError, CapsuleError, CapsuleRequest, CapsuleSettings
from argus.capsule.cleanup import raise_cleanup_failure
from argus.capsule.control import new_capsule_id
from argus.capsule.hyperv_isolated import IsolatedHyperVProvider
from argus.capsule.libvirt import LibvirtProvider


class _Host:
    """Runs commands until ``stop_at``, interrupts there once, and then works again."""

    def __init__(self, stop_at=None, *, after=False, stuck=False):
        self.stop_at, self.after, self.stuck = stop_at, after, stuck
        self.count, self.interrupted = 0, False

    def __call__(self, command, timeout):
        index, self.count = self.count, self.count + 1
        if index == self.stop_at:
            self.interrupted = True
            if self.after:
                self.run(command)
            raise KeyboardInterrupt
        if self.interrupted and self.stuck:
            raise CapsuleError("host is busy")
        return self.run(command)


class _Libvirt(_Host):
    def __init__(self, *args, **options):
        super().__init__(*args, **options)
        self.objects = {"domain": {}, "network": {}, "filter": {}}
        self.running, self.paused = set(), set()

    def left(self):
        return [name for kind in self.objects.values() for name in kind]

    def run(self, command):
        argv = [str(item) for item in command]
        if argv[0].endswith("qemu-img"):
            if "info" in argv:
                return json.dumps({"format": "qcow2"})
            Path(argv[-1]).write_bytes(b"overlay")
            return ""
        if argv[1:2] != ["-c"]:
            return ""
        verb, args = argv[3], argv[4:]
        define = {"define": "domain", "net-define": "network", "net-create": "network",
                  "nwfilter-define": "filter"}
        undefine = {"undefine": "domain", "net-undefine": "network", "nwfilter-undefine": "filter"}
        listing = {"list": "domain", "net-list": "network", "nwfilter-list": "filter"}
        if verb in define:
            root = ET.parse(args[0]).getroot()
            name = root.get("name") or root.findtext("name")
            self.objects[define[verb]][name] = root
            if verb == "net-create":
                self.running.add(name)
        elif verb in undefine:
            del self.objects[undefine[verb]][args[0]]
        elif verb in listing:
            names = [name for name in self.objects[listing[verb]]
                     if "--all" in args or verb == "nwfilter-list" or name in self.running]
            return "\n".join(f" {uuid.UUID(int=1)} {name}" if verb == "nwfilter-list" else name for name in names)
        elif verb in ("start", "net-start"):
            self.running.add(args[0])
            if "--paused" in args:
                self.paused.add(args[0])
        elif verb == "resume":
            self.paused.remove(args[0])
        elif verb == "destroy":
            self.running.discard(args[0])
            self.paused.discard(args[0])
        elif verb == "net-destroy":
            self.running.discard(args[0])
            del self.objects["network"][args[0]]
        elif verb == "dumpxml":
            return ET.tostring(self.objects["domain"][args[0]], encoding="unicode")
        elif verb == "domuuid":
            return str(uuid.UUID(int=2))
        elif verb == "domstate":
            return "paused" if args[0] in self.paused else "running" if args[0] in self.running else "shut off"
        elif verb == "domifaddr" and not self.paused:
            network = next(iter(self.objects["network"].values()))
            return f" vnet0 52:54:00:aa:bb:cc ipv4 {network.find('./ip/dhcp/host').get('ip')}/24"
        return ""


class _HyperV(_Host):
    def __init__(self, *args, **options):
        super().__init__(*args, **options)
        self.machines = []

    def left(self):
        return self.machines

    def run(self, command):
        script = str(command)
        if "New-VHD" in script:
            Path(re.search(r"New-VHD -Path '([^']+)'", script)[1]).write_bytes(b"child")
        if script.startswith("New-VM") or " New-VM -Name" in script:
            self.machines.append(re.search(r"New-VM -Name '([^']+)'", script)[1])
        if "Remove-VM " in script:
            found, self.machines = self.machines, []
            return "removed" if found else "absent"
        if "SwitchType.ToString()" in script:
            return "Internal"
        if "-ManagementOS" in script:
            return "172.24.48.1"
        if ".IPAddresses" in script:
            return "172.24.48.20"
        if ".Id.ToString()" in script:
            return str(uuid.UUID(int=3))
        return ""


def _request(tmp_path: Path, provider: str) -> CapsuleRequest:
    tmp_path.mkdir(parents=True, exist_ok=True)
    image = tmp_path / ("golden.qcow2" if provider == "libvirt" else "golden.vhdx")
    image.write_bytes(b"golden")
    (tmp_path / "ca.pem").write_text("ca", encoding="utf-8")
    settings = CapsuleSettings(
        provider=provider, guest_os="linux" if provider == "libvirt" else "windows", image=str(image),
        vm_root=str(tmp_path / "vm"), switch_name="Default Switch", guest_token="bootstrap",
        guest_ca_cert=str(tmp_path / "ca.pem"), boot_timeout_seconds=2,
        environment_id="env-sha256-" + "a" * 64, base_image_sha256="b" * 64,
        guest_runtime_identity="runtime-sha256-" + "c" * 64,
        libvirt_network_cidr="10.250.77.0/24",
    )
    return CapsuleRequest(
        "session", "cli", settings, capsule_id=new_capsule_id(), control_generation=1,
        execution_mode="isolated",
    )


CASES = [(_Libvirt, "create"), (_Libvirt, "create_stopped"), (_HyperV, "create"), (_HyperV, "create_stopped")]


def _provider(host):
    kind = LibvirtProvider if isinstance(host, _Libvirt) else IsolatedHyperVProvider
    return kind(runner=host, sleeper=lambda _seconds: None)


def _allocate(host, method, tmp_path):
    name = "libvirt" if isinstance(host, _Libvirt) else "hyperv"
    return getattr(_provider(host), method)(_request(tmp_path, name))


@pytest.mark.parametrize("after", [False, True], ids=["before", "after"])
@pytest.mark.parametrize("kind, method", CASES)
def test_an_interrupt_at_any_command_leaves_nothing_behind(tmp_path, kind, method, after):
    whole = kind()
    _allocate(whole, method, tmp_path / "whole")
    assert whole.left() and whole.count > 5
    for index in range(whole.count):
        host, folder = kind(index, after=after), tmp_path / str(index)
        with pytest.raises(KeyboardInterrupt):
            _allocate(host, method, folder)
        assert host.left() == [], f"command {index}"
        assert list((folder / "vm").glob("*")) == [], f"command {index}"


@pytest.mark.parametrize("kind, method", CASES)
def test_an_interrupt_stays_one_when_the_clean_up_fails(tmp_path, caplog, kind, method):
    """As an ordinary error it would fail one test, and the suite would start the next Capsule."""
    whole = kind()
    _allocate(whole, method, tmp_path / "whole")
    host = kind(whole.count - 1, after=True, stuck=True)
    with pytest.raises(KeyboardInterrupt) as raised:
        _allocate(host, method, tmp_path / "stuck")
    assert host.left()
    assert "host is busy" in caplog.text and str(tmp_path / "stuck") in caplog.text
    assert isinstance(raised.value.__cause__, CapsuleError)
    if method == "create_stopped":
        assert isinstance(raised.value.__cause__, CapsuleCleanupError)


def test_an_ordinary_failure_is_reported_with_its_clean_up():
    first, report = CapsuleError("no address"), CapsuleError("and the clean-up failed")
    with pytest.raises(CapsuleError, match="clean-up") as raised:
        raise_cleanup_failure(first, report)
    assert raised.value.__cause__ is first


@pytest.mark.parametrize("method", ["create", "start_existing"])
def test_a_linux_capsule_is_removed_when_the_host_does_not_filter(tmp_path, monkeypatch, method):
    host = _Libvirt()
    provider = _provider(host)

    def refuse():
        machine, = host.objects["domain"]
        assert machine in host.running, "the setting exists only once a filtered machine started"
        assert machine in host.paused, "the guest must not run before its traffic is filtered"
        raise CapsuleError("a guest would not be isolated")

    monkeypatch.setattr(provider, "_require_packet_filtering", refuse)
    request = _request(tmp_path, "libvirt")
    if method == "create":
        with pytest.raises(CapsuleError, match="would not be isolated"):
            provider.create(request)
    else:
        handle = provider.create_stopped(request)
        drives = host.objects["domain"][handle.vm_name].findall("./devices/disk[@device='cdrom']")
        assert len(drives) == 1, "the startup disk needs its drive from the beginning"
        with pytest.raises(CapsuleError, match="would not be isolated"):
            provider.start_existing(handle, request)
        provider.stop_existing(handle)
        provider.destroy(handle)
    assert host.left() == []
