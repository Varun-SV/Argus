"""Small per-user state helpers shared by test runs and Fleet.

Runs and the Fleet Node Agent are usually different processes, so everything
they exchange locally is a private file: written whole and swapped into place,
or guarded by an OS lock that disappears with the process that held it.
"""
from __future__ import annotations

import errno
import json
import os
import stat
import tempfile
import time
import unicodedata
from pathlib import Path
from typing import Optional

from argus.gui.state import gui_state_root

_NOFOLLOW = getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)


def fleet_root() -> Path:
    """Where this user's Fleet identity, Control Center and run feed live."""
    override = os.environ.get("ARGUS_FLEET_DIR")
    return Path(override).expanduser() if override else gui_state_root() / "fleet"


def private_dir(path: Path) -> Path:
    path = Path(path)
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    info = path.lstat()
    if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
        raise OSError(f"Argus state path is not a real directory: {path}")
    if os.name != "nt" and stat.S_IMODE(info.st_mode) & 0o077:
        path.chmod(0o700)
    return path


def write_bytes(path: Path, data: bytes) -> None:
    """Replace ``path`` with ``data`` so that readers never see half a file."""
    path = Path(path)
    fd, name = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        for attempt in range(20):
            try:
                os.replace(name, path)
                return
            except PermissionError:
                # Windows refuses to replace a file while a reader has it open.
                if os.name != "nt" or attempt == 19:
                    raise
                time.sleep(0.02)
    except BaseException:
        try:
            os.unlink(name)
        except OSError:
            pass
        raise


def write_json(path: Path, value: object) -> None:
    write_bytes(path, json.dumps(value, ensure_ascii=False, sort_keys=True,
                                 separators=(",", ":"), allow_nan=False).encode("utf-8"))


def read_json(path: Path) -> Optional[dict]:
    """The JSON object in ``path``, or None when it is absent or unreadable."""
    try:
        value = json.loads(Path(path).read_bytes())
    except (OSError, ValueError, RecursionError):
        return None
    return value if isinstance(value, dict) else None


def clean_text(value: object, limit: int = 200) -> str:
    """One line of printable text; control and formatting characters are dropped."""
    text = value if isinstance(value, str) else "" if value is None else str(value)
    kept = "".join(" " if ch.isspace() else ch for ch in text[: limit * 4]
                   if ch.isspace() or unicodedata.category(ch)[0] != "C")
    line = " ".join(kept.split())
    return line if len(line) <= limit else line[: limit - 1].rstrip() + "…"


class LeaseHeld(OSError):
    """Another live owner holds this lock."""


def _lock(fd: int) -> None:
    if os.name == "nt":
        import msvcrt
        os.lseek(fd, 0, os.SEEK_SET)
        msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
    else:
        import fcntl
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)


def _unlock(fd: int) -> None:
    if os.name == "nt":
        import msvcrt
        os.lseek(fd, 0, os.SEEK_SET)
        msvcrt.locking(fd, msvcrt.LK_UNLCK, 1)
    # A POSIX flock goes away with its descriptor.


class FileLease:
    """An OS lock held until ``close`` or until this process dies.

    ``wait`` rides out the instant in which another process only checks the
    lock with :meth:`held`.
    """

    def __init__(self, path: Path, *, wait: float = 1.0) -> None:
        self._fd: Optional[int] = None
        fd = os.open(path, os.O_RDWR | os.O_CREAT | _NOFOLLOW, 0o600)
        try:
            if not stat.S_ISREG(os.fstat(fd).st_mode):
                raise OSError(f"Argus lock must be a regular file: {path}")
            if os.fstat(fd).st_size == 0:
                os.write(fd, b"\0")
            deadline = time.monotonic() + wait
            while True:
                try:
                    _lock(fd)
                    break
                except OSError as exc:
                    if exc.errno not in (errno.EACCES, errno.EAGAIN, errno.EDEADLK):
                        raise
                    if time.monotonic() >= deadline:
                        raise LeaseHeld(errno.EAGAIN, "already in use", str(path)) from exc
                    time.sleep(0.05)
        except BaseException:
            os.close(fd)
            raise
        self._fd = fd

    @staticmethod
    def held(path: Path) -> bool:
        try:
            fd = os.open(path, os.O_RDWR | _NOFOLLOW)
        except OSError:
            return False
        try:
            _lock(fd)
        except OSError:
            return True
        else:
            _unlock(fd)
            return False
        finally:
            os.close(fd)

    def close(self) -> None:
        fd, self._fd = self._fd, None
        if fd is not None:
            try:
                _unlock(fd)
            finally:
                os.close(fd)

    def __enter__(self) -> "FileLease":
        return self

    def __exit__(self, *_exc) -> None:
        self.close()
