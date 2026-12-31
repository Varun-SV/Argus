"""Filesystem symlink and Windows reparse-point (junction) detection."""

from __future__ import annotations

import errno
import os
import stat
from pathlib import Path

FILE_ATTRIBUTE_REPARSE_POINT = getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)
_IGNORED_ERRNOS = frozenset({
    errno.ENOENT,
    errno.ENOTDIR,
    errno.EBADF,
    getattr(errno, "ELOOP", errno.ENOENT),
})
_IGNORED_WINERRORS = frozenset({21, 123, 1921})
_POSIX_OS_SYMLINKS = frozenset({Path("/tmp"), Path("/var"), Path("/etc")})


def is_redirected_stat(info: os.stat_result) -> bool:
    """Return True if ``stat_result`` describes a symlink or Windows reparse point."""
    return stat.S_ISLNK(info.st_mode) or bool(
        getattr(info, "st_file_attributes", 0) & FILE_ATTRIBUTE_REPARSE_POINT
    )


def is_redirected_path(path: Path) -> bool:
    """Return True if ``path`` is a symlink or Windows reparse point (junction, etc.).

    Missing or unresolvable paths return False, matching ``Path.is_symlink()``.
    """
    try:
        info = os.lstat(path)
    except OSError as exc:
        if exc.errno in _IGNORED_ERRNOS or getattr(exc, "winerror", None) in _IGNORED_WINERRORS:
            return False
        raise
    return is_redirected_stat(info)


def has_redirected_ancestor(path: Path) -> bool:
    """Return True if ``path`` or any ancestor is a symlink or Windows reparse point.

    On POSIX, top-level OS symlinks (``/tmp``, ``/var``, ``/etc``) are skipped so
    standard macOS ``/tmp`` -> ``/private/tmp`` and ``/var`` -> ``/private/var``
    layouts remain valid.
    """
    cur = path
    while True:
        if os.name != "nt" and cur in _POSIX_OS_SYMLINKS:
            pass
        elif is_redirected_path(cur):
            return True
        parent = cur.parent
        if parent == cur:
            break
        cur = parent
    return False
