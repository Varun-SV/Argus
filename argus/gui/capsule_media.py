"""Read a selected installation image without mounting it or approving its contents."""

from __future__ import annotations

import hashlib
import os
import stat
from pathlib import Path

from argus._path_safety import is_redirected_path
from argus.gui.windows_media import read_profiles
from argus.provisioning.integrity import _windows_final_path

_SECTOR = 2048
_CHANGED = "The file changed during inspection. Select the ISO again and retry."
_LOCAL = "Select a local ISO file directly, without links, redirected folders or network drives."


def _local_path(path: Path) -> bool:
    if not path.is_absolute() or ".." in path.parts:
        return False
    if os.name == "nt":
        import ctypes

        if len(path.drive) != 2 or ":" in str(path)[2:]:
            return False
        for part in path.parts[1:]:
            reserved = (
                os.path.isreserved(part)
                if hasattr(os.path, "isreserved")
                else Path(part).is_reserved()
            )
            if reserved or part.endswith((" ", ".")):
                return False
        # Reject network mappings before looking up any files on them.
        if ctypes.windll.kernel32.GetDriveTypeW(ctypes.c_wchar_p(path.anchor)) not in (2, 3):
            return False
    elif path.parts[1:2] in (("dev",), ("sys",), ("proc",)):
        return False
    # Check from the root down so we don't probe beyond a linked directory.
    return not any(is_redirected_path(p) for p in (*reversed(path.parents), path))


def _signature(header: bytes) -> str:
    """Inspect volume descriptors starting at logical sector 16, including hybrid DVDs."""
    descriptors = [
        header[offset : offset + 7]
        for offset in range(16 * _SECTOR, len(header) - _SECTOR + 1, _SECTOR)
    ]
    i = 0
    formats = []
    primary = False
    while i < len(descriptors) and descriptors[i][1:] == b"CD001\x01":
        kind = descriptors[i][0]
        i += 1
        if kind == 1:
            primary = True
        if kind == 255:
            if primary:
                formats.append("ISO 9660")
            break
    if (
        i + 2 < len(descriptors)
        and descriptors[i] == b"\x00BEA01\x01"
        and descriptors[i + 1] in (b"\x00NSR02\x01", b"\x00NSR03\x01")
        and descriptors[i + 2] == b"\x00TEA01\x01"
    ):
        formats.append("UDF")
    return " and ".join(formats)


def _identity(info: os.stat_result) -> tuple:
    # Windows lstat and fstat can report different ctime values for the same file.
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns


def inspect_media(path: str) -> dict:
    """Report the signature and digest of one stable regular file, never a trust decision."""
    result = {"ok": False, "name": "", "kind": "", "size": 0, "sha256": "", "description": ""}
    if (
        not isinstance(path, str)
        or not path
        or "\0" in path
        or path.replace("\\", "/").startswith("//")
    ):
        return {**result, "error": _LOCAL}
    source = Path(path)
    kind = source.suffix.lower().lstrip(".")
    if kind in {"vhdx", "qcow2", "raw"}:
        return {
            **result,
            "kind": kind,
            "error": "Use Prepared disk for a virtual disk. Select an installation ISO here.",
        }
    if kind != "iso":
        return {**result, "error": "Select an installation file with the .iso extension."}
    try:
        if not _local_path(source):
            return {**result, "error": _LOCAL}
        initial = source.lstat()
        if not stat.S_ISREG(initial.st_mode):
            return {**result, "error": _LOCAL}
        # Keep a path-valued stream.name for UDF detection on Windows. Use
        # the same handle for metadata, digest and all identity checks.
        def opener(name, flags):
            return os.open(name, flags | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))

        with open(source, "rb", opener=opener) as stream:
            fd = stream.fileno()
            before = os.fstat(fd)
            if not stat.S_ISREG(before.st_mode) or _identity(before) != _identity(initial):
                return {**result, "error": _CHANGED}
            if os.name == "nt" and _windows_final_path(fd) != source.resolve(strict=True):
                return {**result, "error": _CHANGED}
            header = stream.read(32 * _SECTOR)
            signature = _signature(header)
            if not signature:
                return {
                    **result,
                    "error": "No ISO 9660 or UDF volume signature found. Check the installation image.",
                }
            digest = hashlib.sha256(header)
            size = len(header)
            while block := stream.read(1024 * 1024):
                size += len(block)
                if size > before.st_size:
                    return {**result, "error": _CHANGED}
                digest.update(block)
            profiles = read_profiles(stream) if "UDF" in signature else []
            after = os.fstat(fd)
            if (
                size != before.st_size
                or _identity(after) != _identity(before)
                or after.st_ctime_ns != before.st_ctime_ns
                or not _local_path(source)
                or _identity(source.lstat()) != _identity(before)
            ):
                return {**result, "error": _CHANGED}
    except (OSError, ValueError, RuntimeError):
        return {
            **result,
            "error": "Could not read the ISO. Check that the file is available and readable.",
        }
    return {
        "ok": True,
        "name": source.name,
        "kind": "iso",
        "size": size,
        "sha256": digest.hexdigest(),
        "windows_profiles": profiles,
        "description": f"{signature} volume signature found. Compare SHA-256 with a trusted "
        "publisher reference before use. Image labels alone cannot verify authenticity.",
    }
