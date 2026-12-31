"""What the generated libvirt packet filter lets through.

libvirt splits one filter into a frame layer (ebtables: ``mac``, ``arp`` and rules without
a protocol) and a packet layer (iptables: ``tcp``, ``udp``, ``all``). Asserting single XML
rules cannot show whether DHCP and control traffic survive both, so these tests evaluate
the filter the way the host does.
"""

from __future__ import annotations

from dataclasses import dataclass
import xml.etree.ElementTree as ET

import pytest

from argus.capsule.base import CapsuleError
from argus.capsule.libvirt import LibvirtProvider

HOST, GUEST, PORT = "10.250.77.1", "10.250.77.2", 8765
FRAME_ELEMENTS = {"mac", "arp", "rarp", "vlan", "stp", "ip", "ipv6"}


@dataclass(frozen=True)
class Packet:
    direction: str
    ethertype: str = "ipv4"
    protocol: str = ""
    src: str = ""
    dst: str = ""
    sport: int = 0
    dport: int = 0
    state: str = "NEW"


def _matches(element, packet: Packet, *, frame_layer: bool) -> bool:
    if frame_layer:
        if element is None:
            return True
        if element.tag == "mac":
            return element.get("protocolid") in (None, packet.ethertype)
        return element.tag == packet.ethertype
    if element.tag not in ("all", packet.protocol):
        return False
    checks = {
        "srcipaddr": packet.src, "dstipaddr": packet.dst,
        "srcportstart": str(packet.sport), "dstportstart": str(packet.dport),
    }
    if any(element.get(name) not in (None, value) for name, value in checks.items()):
        return False
    return packet.state in (element.get("state") or packet.state).split(",")


def _accepted(filter_xml: ET.Element, packet: Packet) -> bool:
    rules = sorted(filter_xml.findall("rule"), key=lambda rule: int(rule.get("priority")))
    layers = [True] if packet.ethertype != "ipv4" else [True, False]
    for frame_layer in layers:
        verdict = "accept"  # libvirt's default once no rule matches
        for rule in rules:
            element = next(iter(rule), None)
            if (element is None or element.tag in FRAME_ELEMENTS) is not frame_layer:
                continue
            if rule.get("direction") not in ("inout", packet.direction):
                continue
            if _matches(element, packet, frame_layer=frame_layer):
                verdict = rule.get("action")
                break
        if verdict != "accept":
            return False
    return True


@pytest.fixture
def capsule_filter() -> ET.Element:
    return LibvirtProvider._filter_xml("argus-test-control", HOST, GUEST, PORT)


@pytest.mark.parametrize("packet", [
    Packet("out", "arp"),
    Packet("in", "arp"),
    Packet("out", protocol="udp", src="0.0.0.0", dst="255.255.255.255", sport=68, dport=67),
    Packet("in", protocol="udp", src=HOST, dst=GUEST, sport=67, dport=68),
    Packet("in", protocol="tcp", src=HOST, dst=GUEST, sport=50000, dport=PORT),
    Packet("out", protocol="tcp", src=GUEST, dst=HOST, sport=PORT, dport=50000, state="ESTABLISHED"),
], ids=["arp-out", "arp-in", "dhcp-request", "dhcp-reply", "control-request", "control-reply"])
def test_filter_admits_address_assignment_and_control(capsule_filter, packet):
    assert _accepted(capsule_filter, packet)


@pytest.mark.parametrize("packet", [
    Packet("out", "ipv6"),
    Packet("in", "ipv6"),
    Packet("out", protocol="tcp", src=GUEST, dst="203.0.113.10", sport=50000, dport=443),
    Packet("out", protocol="tcp", src=GUEST, dst=HOST, sport=50000, dport=22),
    Packet("out", protocol="tcp", src=GUEST, dst=HOST, sport=PORT, dport=22, state="NEW"),
    Packet("out", protocol="udp", src=GUEST, dst="203.0.113.53", sport=50000, dport=53),
    Packet("out", protocol="icmp", src=GUEST, dst=HOST),
    Packet("in", protocol="tcp", src="10.250.77.9", dst=GUEST, sport=50000, dport=PORT),
    Packet("in", protocol="tcp", src=HOST, dst=GUEST, sport=50000, dport=22),
], ids=["ipv6-out", "ipv6-in", "internet", "host-service", "guest-opens-from-control-port", "dns",
        "ping", "neighbour-to-control", "host-to-other-port"])
def test_filter_drops_everything_else(capsule_filter, packet):
    assert not _accepted(capsule_filter, packet)


@pytest.mark.parametrize("setting, isolated", [("1\n", True), ("0\n", False), (None, False)])
def test_capsule_is_refused_when_the_host_does_not_filter_bridged_traffic(
    tmp_path, monkeypatch, setting, isolated,
):
    switch = tmp_path / "bridge-nf-call-iptables"
    if setting is not None:
        switch.write_text(setting, encoding="ascii")
    monkeypatch.setattr("argus.capsule.libvirt._BRIDGE_FILTER_SWITCH", switch)
    provider = LibvirtProvider()
    if isolated:
        provider._require_packet_filtering()
    else:
        with pytest.raises(CapsuleError, match="would not be isolated"):
            provider._require_packet_filtering()
