"""Owned, bounded interactive command-line session (ARG-04, Python line).

``CLISession`` keeps one target process alive with its own stdin/stdout/stderr
pipes so Argus can send input, observe incremental output, wait for a prompt
or expected text, check process state and close the session.

Scope and limits (the Rust line replaces this with PTY/ConPTY, CLI-04):

* Transport is plain pipes, not a terminal. Programs that only behave
  interactively on a TTY need their own "interactive" flag; the adapter adds
  ``-i`` for a bare Python or Node interpreter for that reason.
* Text sent to the session goes to the target's stdin only. It is never
  parsed by a host shell (CLI-02).
* Output is drained continuously by reader threads and retained up to
  :data:`MAX_RETAINED_CHARS` per stream, so a flooding target can neither
  block on a full pipe nor grow Argus' memory without bound.
* The process runs in its own process group (POSIX session / Windows
  process group). On POSIX the session leader is not reaped until close has
  swept the whole group, so its PID/PGID cannot be reused while Argus still
  signals it; close therefore also stops background children the target left
  behind. Where ``os.waitid`` is unavailable the group is only signalled
  while the leader is still running. A process that moves itself to another
  session (``setsid``) is not owned. On Windows the process tree is stopped while the leader runs;
  children left behind after the leader exits are not tracked.
"""
from __future__ import annotations

import codecs
import locale
import os
import signal
import subprocess
import sys
import threading
import time
from typing import List, Optional

MAX_RETAINED_CHARS = 256_000
_READ_CHUNK = 4096


class CLISessionError(RuntimeError):
    """The session could not be started or driven."""


class _StreamBuffer:
    """Thread-safe, bounded text buffer with a monotonic write position."""

    def __init__(self, limit: int = MAX_RETAINED_CHARS) -> None:
        self._limit = limit
        self._text = ""
        self._total = 0  # characters ever appended (monotonic cursor)
        self.dropped = 0

    def append(self, text: str) -> None:
        if not text:
            return
        self._text += text
        self._total += len(text)
        overflow = len(self._text) - self._limit
        if overflow > 0:
            self._text = self._text[overflow:]
            self.dropped += overflow

    @property
    def total(self) -> int:
        return self._total

    def text(self) -> str:
        return self._text

    def since(self, position: int) -> str:
        """Text appended after monotonic *position* that is still retained."""
        start = max(0, position - (self._total - len(self._text)))
        return self._text[start:]


class CLISession:
    """One owned interactive process with bounded, incrementally read output."""

    #: How long one ``send`` may wait for the target to accept its input.
    input_write_timeout_s = 5.0

    def __init__(
        self,
        argv: List[str],
        *,
        cwd: Optional[str] = None,
        env: Optional[dict] = None,
        encoding: Optional[str] = None,
    ) -> None:
        if not argv:
            raise CLISessionError("interactive session needs a command")
        self.argv = [str(part) for part in argv]
        self.cwd = cwd
        self._encoding = encoding or locale.getpreferredencoding(False) or "utf-8"
        self._lock = threading.Lock()
        self._changed = threading.Condition(self._lock)
        self._stdout = _StreamBuffer()
        self._stderr = _StreamBuffer()
        self._closed = False
        self._stdin_closed = False
        self._writer: Optional[threading.Thread] = None
        self._exit_code: Optional[int] = None
        self._reaped = False  # True once the leader's PID may be reused
        self.started_at = time.monotonic()

        popen_kwargs: dict = {
            "stdin": subprocess.PIPE,
            "stdout": subprocess.PIPE,
            "stderr": subprocess.PIPE,
            "bufsize": 0,
            "cwd": cwd,
            "env": env,
        }
        if sys.platform == "win32":
            popen_kwargs["creationflags"] = getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0)
        else:
            popen_kwargs["start_new_session"] = True
        # FileNotFoundError / PermissionError propagate so the adapter can
        # classify "command not found" exactly like command mode does.
        self._proc = subprocess.Popen(self.argv, **popen_kwargs)
        self.pid = self._proc.pid

        self._readers = [
            threading.Thread(
                target=self._drain, args=(self._proc.stdout, self._stdout),
                name=f"argus-cli-stdout-{self.pid}", daemon=True,
            ),
            threading.Thread(
                target=self._drain, args=(self._proc.stderr, self._stderr),
                name=f"argus-cli-stderr-{self.pid}", daemon=True,
            ),
        ]
        for reader in self._readers:
            reader.start()

    # ------------------------------------------------------------------ I/O
    def _drain(self, pipe, buffer: _StreamBuffer) -> None:
        decoder = codecs.getincrementaldecoder(self._encoding)(errors="replace")
        try:
            while True:
                # Unbuffered pipe: one read returns whatever is available.
                chunk = pipe.read(_READ_CHUNK)
                if not chunk:
                    break
                text = decoder.decode(chunk).replace("\r\n", "\n")
                with self._changed:
                    buffer.append(text)
                    self._changed.notify_all()
        except (OSError, ValueError):
            pass
        finally:
            tail = decoder.decode(b"", final=True)
            with self._changed:
                buffer.append(tail)
                self._changed.notify_all()

    def send(self, text: str) -> None:
        """Write *text* to the target's stdin (never to a host shell)."""
        if self._stdin_closed:
            raise CLISessionError("session input is closed (end of input was sent)")
        if self.returncode is not None:
            raise CLISessionError(f"session has exited with code {self.returncode}")
        if self._writer is not None and self._writer.is_alive():
            raise CLISessionError(
                "the program is not reading its input; earlier input is still waiting"
            )
        data = str(text).encode(self._encoding, errors="replace")
        failure: list = []

        def write() -> None:
            try:
                self._proc.stdin.write(data)
                self._proc.stdin.flush()
            except (BrokenPipeError, OSError, ValueError) as exc:
                failure.append(exc)

        # A target that stops reading lets the pipe fill and would block this
        # write forever, so it runs on a daemon thread with a time limit.
        self._writer = threading.Thread(
            target=write, name=f"argus-cli-stdin-{self.pid}", daemon=True
        )
        self._writer.start()
        self._writer.join(self.input_write_timeout_s)
        if self._writer.is_alive():
            raise CLISessionError(
                f"the program did not accept {len(data)} bytes of input within "
                f"{self.input_write_timeout_s:g}s; it may not be reading its input"
            )
        if failure:
            raise CLISessionError(f"session stopped accepting input: {failure[0]}") from failure[0]

    def close_input(self) -> None:
        """Send end-of-input (EOF) to the target."""
        if self._stdin_closed:
            return
        self._stdin_closed = True
        if sys.platform == "win32" and self._writer is not None and self._writer.is_alive():
            # Closing a handle that a blocked write holds would block here too;
            # it is closed once the write fails (the target exits or is stopped).
            return
        try:
            self._proc.stdin.close()
        except OSError:
            pass

    def interrupt(self) -> None:
        """Deliver an interrupt to the owned process group."""
        if self.returncode is not None:
            raise CLISessionError(f"session has exited with code {self.returncode}")
        if sys.platform == "win32":
            # CTRL_C is disabled for a new process group; CTRL_BREAK is the
            # console signal Windows allows us to send to our own group.
            os.kill(self.pid, signal.CTRL_BREAK_EVENT)  # type: ignore[attr-defined]
        else:
            os.killpg(self.pid, signal.SIGINT)

    # --------------------------------------------------------------- state
    @property
    def returncode(self) -> Optional[int]:
        return self._peek_exit()

    def _peek_exit(self) -> Optional[int]:
        """Exit status without reaping the leader on POSIX (see module notes)."""
        if self._exit_code is not None:
            return self._exit_code
        if sys.platform == "win32" or not hasattr(os, "waitid"):
            return self._reap_with_poll()
        try:
            info = os.waitid(os.P_PID, self.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        except ChildProcessError:
            return self._reap_with_poll()
        if info is None or info.si_pid == 0:
            return None
        if info.si_code == os.CLD_EXITED:
            self._exit_code = info.si_status
        else:  # killed or dumped: match subprocess' negative-signal convention
            self._exit_code = -info.si_status
        return self._exit_code

    @property
    def alive(self) -> bool:
        return self.returncode is None

    @property
    def input_closed(self) -> bool:
        return self._stdin_closed

    def stdout(self) -> str:
        with self._lock:
            return self._stdout.text()

    def stderr(self) -> str:
        with self._lock:
            return self._stderr.text()

    @property
    def dropped_chars(self) -> int:
        with self._lock:
            return self._stdout.dropped + self._stderr.dropped

    def position(self) -> tuple[int, int]:
        """Opaque cursor over both streams, for :meth:`output_since`."""
        with self._lock:
            return (self._stdout.total, self._stderr.total)

    def output_since(self, position: tuple[int, int]) -> str:
        with self._lock:
            return self._stdout.since(position[0]) + self._stderr.since(position[1])

    def _reap_with_poll(self) -> Optional[int]:
        self._exit_code = self._proc.poll()
        if self._exit_code is not None:
            self._reaped = True
        return self._exit_code

    def _readers_done(self) -> bool:
        return not any(reader.is_alive() for reader in self._readers)

    # ------------------------------------------------------------- waiting
    def wait_for_text(self, needle: str, timeout: float, since: tuple[int, int]) -> bool:
        """Wait until *needle* appears in output after *since*.

        Returns False on timeout, or once the target has exited and all of its
        output has been read without the text appearing.
        """
        deadline = time.monotonic() + max(0.0, timeout)
        with self._changed:
            while True:
                stdout = self._stdout.since(since[0])
                stderr = self._stderr.since(since[1])
                if needle in stdout or needle in stderr:
                    return True
                if self._peek_exit() is not None and self._readers_done():
                    return False
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    return False
                self._changed.wait(min(remaining, 0.1))

    def settle(self, idle: float, timeout: float, *, after_output: bool = False) -> None:
        """Wait until output has been quiet for *idle* seconds (or exit/timeout).

        With *after_output*, quiet only counts once the target has written
        something, so a program that is silent while it works gets the whole
        *timeout* to finish instead of being taken for an idle prompt.
        """
        deadline = time.monotonic() + max(0.0, timeout)
        with self._changed:
            last = (self._stdout.total, self._stderr.total)
            quiet_since = time.monotonic()
            while True:
                now = time.monotonic()
                if self._peek_exit() is not None and self._readers_done():
                    return
                waiting_for_output = after_output and last == (0, 0)
                if now >= deadline or (not waiting_for_output and now - quiet_since >= idle):
                    return
                self._changed.wait(min(deadline - now, idle, 0.1))
                current = (self._stdout.total, self._stderr.total)
                if current != last:
                    last = current
                    quiet_since = time.monotonic()

    def wait_exit(self, timeout: float, *, join_readers: bool = True) -> Optional[int]:
        """Wait up to *timeout* for the target to exit (without reaping it).

        With *join_readers* it also waits briefly for the output readers, so
        the final output is in the buffers when it returns.
        """
        deadline = time.monotonic() + max(0.0, timeout)
        while self._peek_exit() is None:
            if time.monotonic() >= deadline:
                return None
            time.sleep(0.02)
        if join_readers:
            for reader in self._readers:
                reader.join(timeout=1.0)
        return self._exit_code

    # ------------------------------------------------------------- cleanup
    def release(self) -> None:
        """Let go of a target that already exited, without signalling anything.

        Used when a launch turns out to be an ordinary command that finished
        on its own. As in command mode, background work it started (a server
        behind ``nohup ... &``, say) is left running.
        """
        if self._closed:
            return
        if self.returncode is None:  # still running after all: stop it properly
            self.close()
            return
        self._closed = True
        self.close_input()
        self._proc.wait()  # it has exited, so this returns at once
        self._reaped = True
        self._finish_readers(join_timeout=0.1)

    def close(self, grace: float = 1.0) -> None:
        """Stop the session and every process in its owned group. Idempotent."""
        if self._closed:
            return
        self._closed = True
        if sys.platform == "win32":
            self.close_input()
            if self.wait_exit(min(grace, 0.5), join_readers=False) is None:
                self._stop_windows_tree()
        else:
            # While the leader is unreaped (running, or a zombie kept by
            # waitid(WNOWAIT)) its PGID cannot be reused, so signalling the
            # group reaches only processes this session owns, including
            # children the target left running in the background.
            self._signal_group(signal.SIGTERM)
            self.close_input()
            # Readers are joined only after the sweep: a child that ignores
            # SIGTERM and holds the pipes must not delay its SIGKILL.
            self.wait_exit(grace, join_readers=False)
            self._signal_group(signal.SIGKILL)
        try:
            self._proc.wait(timeout=max(grace, 1.0))  # reap the leader last
        except subprocess.TimeoutExpired:
            self._proc.kill()
            self._proc.wait(timeout=max(grace, 1.0))
        self._reaped = True
        self._finish_readers()

    def _finish_readers(self, join_timeout: float = 1.0) -> None:
        # A process outside our reach (on Windows, a child that outlived the
        # leader) can keep a pipe open. Closing a pipe while its reader is
        # blocked in read() can block on Windows, so only pipes whose reader
        # has finished are closed; the daemon reader keeps the other one.
        streams = (self._proc.stdout, self._proc.stderr)
        for reader, pipe in zip(self._readers, streams):
            reader.join(timeout=join_timeout)
            if reader.is_alive() or pipe is None:
                continue
            try:
                pipe.close()
            except OSError:
                pass
        if self._writer is None or not self._writer.is_alive():
            try:
                self._proc.stdin.close()
            except (OSError, ValueError):
                pass

    def _signal_group(self, signum: int) -> None:
        self._peek_exit()
        if self._reaped:  # PID/PGID may have been reused: never signal it
            return
        try:
            os.killpg(self.pid, signum)
        except (ProcessLookupError, PermissionError):
            pass

    def _stop_windows_tree(self) -> None:
        # The open Popen handle keeps the leader's PID from being reused.
        try:
            subprocess.run(
                ["taskkill", "/T", "/F", "/PID", str(self.pid)],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=10,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired):
            pass
        if self._proc.poll() is None:
            self._proc.kill()
