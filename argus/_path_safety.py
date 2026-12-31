"""Filesystem symlink and Windows reparse-point (junction) detection."""

from __future__ import annotations

import errno
import os
import stat
import sys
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


def user_folders() -> list[Path]:
    """The folders that the system gives this user: home and the application-data folders."""
    home = os.path.expanduser("~")
    env = os.environ.get
    if os.name == "nt":
        named = [env("APPDATA"), env("LOCALAPPDATA"), os.path.join(home, "AppData", "Local")]
    elif sys.platform == "darwin":
        named = [os.path.join(home, "Library", "Application Support")]
    else:
        named = [env("XDG_DATA_HOME") or os.path.join(home, ".local", "share"),
                 env("XDG_STATE_HOME") or os.path.join(home, ".local", "state")]
    state = env("ARGUS_GUI_STATE_DIR")
    if state:
        # This one names Argus's own folder, so only the folders above it are given.
        # Path drops a trailing slash, which would otherwise make the folder its own parent.
        named.append(str(Path(os.path.expanduser(state)).parent))
    return [Path(folder) for folder in (home, *named) if folder and os.path.isabs(folder)]


def _leads_to_user_folder(link: Path) -> bool:
    """Whether ``link`` is a user folder, or lies on the way to one.

    A home folder on another disk, or ``/home`` as a link to ``/var/home``, is how the
    computer is set up. On POSIX the link must belong to root or to this user, so nobody
    else can place one in a shared folder.
    """
    if os.name != "nt" and os.lstat(link).st_uid not in (0, os.getuid()):
        return False
    return any(link == folder or link in folder.parents for folder in user_folders())


def has_redirected_ancestor(path: Path) -> bool:
    """Return True if ``path`` or any ancestor is a symlink or Windows reparse point.

    Links that the system itself has are skipped: on POSIX the top-level ``/tmp``,
    ``/var`` and ``/etc``, so standard macOS ``/tmp`` -> ``/private/tmp`` and
    ``/var`` -> ``/private/var`` layouts remain valid, and everywhere the links on the
    way to the user's own folders (see :func:`user_folders`). Every link below those
    folders counts.
    """
    cur = path
    while True:
        if os.name != "nt" and cur in _POSIX_OS_SYMLINKS:
            pass
        elif is_redirected_path(cur) and not _leads_to_user_folder(cur):
            return True
        parent = cur.parent
        if parent == cur:
            break
        cur = parent
    return False
