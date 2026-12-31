"""Identify supported Windows installer profiles without attaching or extracting an ISO."""
from __future__ import annotations

import struct
import xml.etree.ElementTree as ET

from argus.provisioning.windows_unattended import WINDOWS_EDITION_NAMES

# Microsoft WIM v1.13, file header and the uncompressed XML resource.
# https://github.com/libyal/assorted/blob/main/documentation/Windows%20Imaging%20%28WIM%29%20file%20format.asciidoc
_RELEASES = {"22631": "23H2", "26100": "24H2"}
_MAX_XML = 512 * 1024


def windows_profiles(wim) -> list[dict]:
    header = wim.read(208)
    if len(header) != 208 or header[:8] != b"MSWIM\0\0\0":
        return []
    size, version = struct.unpack_from("<II", header, 8)
    part, parts, count = struct.unpack_from("<HHI", header, 40)
    packed, offset, length = struct.unpack_from("<QQQ", header, 72)
    if (size != 208 or version != 0x10D00 or (part, parts) != (1, 1) or not 1 <= count <= 64
            or packed >> 56 != 2 or packed & ((1 << 56) - 1) != length
            or not 0 < length <= _MAX_XML or offset < size or offset + length > wim.length()):
        return []
    wim.seek(offset)
    data = wim.read(length)
    if len(data) != length:
        return []
    try:
        xml = data.decode("utf-16-le").lstrip("\ufeff")
        if "<!" in xml or "\0" in xml:
            return []
        root = ET.fromstring(xml)
    except (UnicodeError, ET.ParseError, ValueError):
        return []
    images = root.findall("IMAGE")
    if root.tag != "WIM" or len(images) != count:
        return []
    result = []
    for index, entry in enumerate(images, start=1):
        if entry.get("INDEX") != str(index):
            return []
        edition = (entry.findtext("WINDOWS/EDITIONID") or "").lower()
        name = WINDOWS_EDITION_NAMES.get(edition)
        release = _RELEASES.get(entry.findtext("WINDOWS/VERSION/BUILD"))
        if (not name or not release or entry.findtext("NAME") != name
                or entry.findtext("WINDOWS/ARCH") != "9"
                or entry.findtext("WINDOWS/LANGUAGES/DEFAULT") != "en-US"):
            continue
        # Setup selects by /IMAGE/NAME. Reject ambiguous names even when
        # only one entry has the expected release or architecture.
        if sum(e.findtext("NAME") == name for e in images) != 1:
            continue
        result.append({"edition": edition, "name": name, "release": release, "index": index})
    return result


def read_profiles(stream) -> list[dict]:
    """Read only sources/install.wim in the UDF filesystem, on the same open file as hashing."""
    try:
        import pycdlib

        stream.seek(0)
        disc = pycdlib.PyCdlib()
        disc.open_fp(stream)
        try:
            if not disc.has_udf():
                return []
            with disc.open_file_from_iso(udf_path="/sources/install.wim") as wim:
                return windows_profiles(wim)
        finally:
            disc.close()
    except Exception:  # noqa: BLE001 - a malformed disc must never enable installation
        return []
