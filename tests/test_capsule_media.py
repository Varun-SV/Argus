import hashlib
import os
from unittest.mock import patch

import pytest

from argus.gui import capsule_media as media

_CD = [b"\x01CD001\x01", b"\x00CD001\x01", b"\xffCD001\x01"]
_UDF = [b"\x00BEA01\x01", b"\x00NSR02\x01", b"\x00TEA01\x01"]


def _image(path, markers):
    payload = bytes(16 * 2048) + b"".join(marker.ljust(2048, b"\0") for marker in markers)
    payload += b"a" * (2 * 1024 * 1024)
    path.write_bytes(payload)
    return payload


@pytest.mark.parametrize(
    "markers,formats",
    [
        (_CD, ["ISO 9660"]),
        (_UDF, ["UDF"]),
        ([_UDF[0], b"\x00NSR03\x01", _UDF[2]], ["UDF"]),
        (_CD + _UDF, ["ISO 9660", "UDF"]),
    ],
)
def test_signature_size_and_streaming_digest(tmp_path, markers, formats):
    source = tmp_path / "Windows 11.ISO"
    data = _image(source, markers)
    result = media.inspect_media(str(source))
    assert result["ok"], result
    assert result["name"] == source.name and result["kind"] == "iso"
    assert result["size"] == len(data)
    assert result["sha256"] == hashlib.sha256(data).hexdigest()
    description = result["description"]
    assert all(f in description for f in formats)
    assert "trusted" in description.lower() and "Windows" not in description
    assert source.read_bytes() == data


@pytest.mark.parametrize("markers", [[], [_UDF[0]], [_UDF[1]], [b"xCD001y"], [_CD[2]]])
def test_name_and_partial_markers_do_not_establish_format(tmp_path, markers):
    source = tmp_path / "Win11_24H2_English_x64.iso"
    _image(source, markers)
    result = media.inspect_media(str(source))
    assert not result["ok"] and not result["sha256"]
    assert "ISO" in result["error"]


@pytest.mark.parametrize("kind", ["vhdx", "qcow2", "raw"])
def test_virtual_disks_are_handled_separately(tmp_path, kind):
    path = tmp_path / ("disk." + kind)
    result = media.inspect_media(str(path))
    assert not result["ok"] and result["kind"] == kind
    assert "Prepared disk" in result["error"]


@pytest.mark.parametrize(
    "value",
    [
        None,
        "",
        "relative.iso",
        "../image.iso",
        r"\\server\share\image.iso",
        "//server/share/image.iso",
        r"\\?\C:\folder\media.iso",
        r"\\.\PhysicalDrive0",
        r"C:\media.iso:alternate.iso",
        r"C:\NUL.iso",
        "/dev/physical.iso",
    ],
)
def test_invalid_paths_rejected_before_open(value):
    with patch.object(media.os, "open", side_effect=AssertionError("attempted unsafe open")):
        assert not media.inspect_media(value)["ok"]


def test_missing_directory_and_redirected_components_rejected(tmp_path, monkeypatch):
    source = tmp_path / "dir" / "test.iso"
    source.parent.mkdir()
    assert not media.inspect_media(str(source))["ok"]
    source.mkdir()
    assert not media.inspect_media(str(source))["ok"]
    source.rmdir()
    _image(source, _CD)
    for component in (source, source.parent):
        monkeypatch.setattr(media, "is_redirected_path", lambda path, part=component: path == part)
        assert not media.inspect_media(str(source))["ok"]


def test_change_during_hash_suppresses_digest(tmp_path, monkeypatch):
    source = tmp_path / "test.iso"
    _image(source, _CD)
    stat = os.fstat
    first = True

    def changed(fd):
        nonlocal first
        info = stat(fd)
        if first:
            first = False
            return info
        return os.stat_result((*info[:6], info.st_size + 1, *info[7:]))

    monkeypatch.setattr(media.os, "fstat", changed)
    result = media.inspect_media(str(source))
    assert not result["ok"] and not result["sha256"] and "changed" in result["error"]
