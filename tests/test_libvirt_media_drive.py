"""Bootstrap media goes in and out of a fixed CD-ROM drive.

libvirt refuses to attach or detach a CD-ROM drive on a running domain; only its media can
change. ``Domain`` keeps that rule so a provider that relies on hot-unplug fails here too.
"""

from __future__ import annotations

from pathlib import Path
import xml.etree.ElementTree as ET

import pytest

from argus.capsule.base import CapsuleError, CapsuleHandle
from argus.capsule.libvirt import LibvirtProvider


class Domain:
    def __init__(self, arch: str = "x86_64", *, ignore_eject: bool = False):
        self.saved = LibvirtProvider._domain_xml(
            "Argus-test", Path("/images/session.qcow2"), "net", "filter",
            "52:54:00:aa:bb:cc", 1024, 1, arch, "", bootstrap_drive=True,
        )
        self.live: ET.Element | None = None
        self.ignore_eject = ignore_eject
        self.provider = LibvirtProvider(runner=self.run)
        self.handle = CapsuleHandle(
            session_id="session", provider="libvirt", vm_name="Argus-test",
            root_dir="/images", address="", guest_port=8765,
        )

    def start(self) -> None:
        self.live = ET.fromstring(ET.tostring(self.saved))

    @staticmethod
    def tray(root: ET.Element) -> ET.Element:
        return root.find("./devices/disk[@device='cdrom']")

    def media(self, root: ET.Element) -> str:
        source = self.tray(root).find("source")
        return "" if source is None else source.get("file")

    def run(self, argv, timeout):
        command, *args = [str(item) for item in argv][3:]
        if command == "domstate":
            return "running" if self.live is not None else "shut off"
        if command == "dumpxml":
            root = self.saved if "--inactive" in args or self.live is None else self.live
            return ET.tostring(root, encoding="unicode")
        if command in ("attach-disk", "detach-disk") and self.live is not None:
            raise CapsuleError("disk device type 'cdrom' cannot be detached")
        assert command == "change-media", command
        root = self.live if "--live" in args else self.saved
        tray = self.tray(root)
        assert tray.find("target").get("dev") == args[1]
        source = tray.find("source")
        if "--insert" in args:
            assert source is None
            ET.SubElement(tray, "source", {"file": args[2]})
        elif not self.ignore_eject:
            assert source is not None
            tray.remove(source)
        return ""


@pytest.fixture
def media(tmp_path):
    path = tmp_path / "generation-one.iso"
    path.write_bytes(b"iso")
    return path


@pytest.mark.parametrize("arch", ["x86_64", "aarch64"])
def test_media_is_removed_from_the_running_and_the_saved_domain(media, arch):
    domain = Domain(arch)
    domain.provider.attach_bootstrap(domain.handle, media)
    assert domain.media(domain.saved) == str(media)
    domain.start()

    domain.provider.detach_bootstrap(domain.handle, media)

    assert domain.media(domain.live) == domain.media(domain.saved) == ""


def test_a_later_generation_reuses_the_same_drive(media, tmp_path):
    domain = Domain()
    second = tmp_path / "generation-two.iso"
    second.write_bytes(b"iso")
    for item in (media, second):
        domain.live = None
        domain.provider.attach_bootstrap(domain.handle, item)
        domain.start()
        assert domain.media(domain.live) == str(item)
        domain.provider.detach_bootstrap(domain.handle, item)
    assert domain.media(domain.live) == ""


def test_repeating_a_detach_is_safe(media):
    domain = Domain()
    domain.provider.detach_bootstrap(domain.handle, media)
    domain.provider.attach_bootstrap(domain.handle, media)
    domain.provider.detach_bootstrap(domain.handle, media)
    domain.provider.detach_bootstrap(domain.handle, media)
    assert domain.media(domain.saved) == ""


def test_media_that_stays_inserted_is_an_error(media):
    domain = Domain(ignore_eject=True)
    domain.provider.attach_bootstrap(domain.handle, media)
    domain.start()
    with pytest.raises(CapsuleError, match="still inserted"):
        domain.provider.detach_bootstrap(domain.handle, media)


def test_media_is_never_inserted_into_a_running_or_occupied_domain(media):
    domain = Domain()
    domain.provider.attach_bootstrap(domain.handle, media)
    with pytest.raises(CapsuleError, match="already holds media"):
        domain.provider.attach_bootstrap(domain.handle, media)
    domain.start()
    with pytest.raises(CapsuleError, match="while domain is off"):
        domain.provider.attach_bootstrap(domain.handle, media)
