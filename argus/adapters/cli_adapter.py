"""CLI/terminal adapter — command mode plus an owned interactive session mode.

Command mode runs one command to completion and observes stdout, stderr and
exit code. Interactive mode (ARG-04) keeps one target process alive so the
model can type into it, wait for a prompt or expected text, and read its
output as it arrives. See :mod:`argus.adapters.cli_session` for the
transport and its limits.
"""
from __future__ import annotations

import os
import re
import shlex
import signal
import subprocess
import sys
import time
from typing import List, Optional

from argus.adapters.base import Adapter, AdapterError, Observation
from argus.adapters.cli_session import CLISession, CLISessionError

# Keys an interactive session understands. Anything else is rejected before
# dispatch so the model never believes an unsupported key took effect.
SESSION_KEYS = ("enter", "ctrl+c", "ctrl+d")

# Interpreters that only run a REPL on piped stdin when asked explicitly.
_PIPE_REPL_NEEDS_I = re.compile(r"^(?:python(?:\d+(?:\.\d+)*)?|py|node)$", re.IGNORECASE)


def _program_name(argv0: str) -> str:
    name = os.path.basename(argv0.replace("\\", "/"))
    if name.lower().endswith(".exe"):
        name = name[:-4]
    return name


def _session_argv(argv: List[str]) -> List[str]:
    """Return the argv used to start an interactive session.

    Sessions use pipes, not a terminal, so a bare Python or Node interpreter
    would read its input as a script and print nothing until end of input.
    ``-i`` asks it for the line-by-line REPL instead.
    """
    if len(argv) == 1 and _PIPE_REPL_NEEDS_I.match(_program_name(argv[0])):
        return [argv[0], "-i"]
    return list(argv)


def _split_windows_command(command: str) -> List[str]:
    """Split a command line the way the Microsoft C runtime builds argv.

    This is the inverse of :func:`subprocess.list2cmdline`: quotes group
    words, ``\\"`` is a literal quote, backslashes are literal unless they
    precede a quote, and ``""`` inside quotes is a literal quote. The program
    name (first word) takes its quotes literally and never escapes.
    """
    args: List[str] = []
    i, n = 0, len(command)
    while i < n and command[i] in " \t":
        i += 1
    if i >= n:
        return args
    # argv[0]: quotes toggle, backslashes are plain characters.
    word, in_quotes = [], False
    while i < n and (in_quotes or command[i] not in " \t"):
        if command[i] == '"':
            in_quotes = not in_quotes
        else:
            word.append(command[i])
        i += 1
    args.append("".join(word))
    while True:
        while i < n and command[i] in " \t":
            i += 1
        if i >= n:
            return args
        word, in_quotes = [], False
        while i < n and (in_quotes or command[i] not in " \t"):
            ch = command[i]
            if ch == "\\":
                start = i
                while i < n and command[i] == "\\":
                    i += 1
                count = i - start
                if i < n and command[i] == '"':
                    word.append("\\" * (count // 2))
                    if count % 2:
                        word.append('"')
                        i += 1
                else:
                    word.append("\\" * count)
                continue
            if ch == '"':
                if in_quotes and i + 1 < n and command[i + 1] == '"':
                    word.append('"')
                    i += 2
                    continue
                in_quotes = not in_quotes
                i += 1
                continue
            word.append(ch)
            i += 1
        args.append("".join(word))


def _split_session_command(command: str, *, windows: Optional[bool] = None) -> List[str]:
    """Split a session command line into argv.

    POSIX quoting treats a backslash as an escape, which turns a Windows path
    such as ``C:\\Tools\\python.exe`` into ``C:Toolspython.exe``. On Windows
    the command is split by the Windows rules instead (see
    :func:`_split_windows_command`), so ``subprocess.list2cmdline`` output
    round-trips and the program sees the arguments the command line means.

    Those rules know no single quotes. A command that opens with one, such as
    ``'C:\\Tools\\tool.exe'`` from ``shlex.quote``, is read the way ``run``
    reads it, so the quotes never become part of the program's name.
    """
    if windows is None:
        windows = os.name == "nt"
    if not windows:
        return shlex.split(command)
    if command.lstrip().startswith("'"):
        return _split_cli_command(command, windows=True)
    return _split_windows_command(command)


def _is_crash_exit(code: int, *, windows: Optional[bool] = None) -> bool:
    """True for exits that mean the process died rather than finished.

    POSIX reports death by signal as a negative code. Windows reports
    unhandled exceptions as NTSTATUS error values such as 0xC0000005.
    """
    if windows is None:
        windows = os.name == "nt"
    if not windows:
        return code < 0
    # NTSTATUS error values from the system (0xC0000005 access violation,
    # 0xC00000FD stack overflow, ...). Ordinary exit(-1) is 0xFFFFFFFF and is
    # not one of them.
    return 0xC0000000 <= (code & 0xFFFFFFFF) < 0xD0000000


def _is_interrupt_exit(code: int) -> bool:
    if os.name == "nt":
        # STATUS_CONTROL_C_EXIT, with or without signed conversion.
        return (code & 0xFFFFFFFF) == 0xC000013A
    return code == -signal.SIGINT


def _preview(text: str, limit: int = 80) -> str:
    return " ".join(text.split())[:limit]


def _split_cli_command(cmd: str, *, windows: Optional[bool] = None) -> list[str]:
    """Split a CLI command string, preserving Windows backslashes on win32."""
    if windows is None:
        windows = sys.platform == "win32"
    if not windows:
        return shlex.split(cmd)
    args: list[str] = []
    buf: list[str] = []
    in_token = False
    quote: Optional[str] = None
    i = 0
    n = len(cmd)
    while i < n:
        ch = cmd[i]
        if quote is None:
            if ch.isspace():
                if in_token:
                    args.append("".join(buf))
                    buf.clear()
                    in_token = False
                i += 1
                continue
            if ch == '"' or (ch == "'" and (not in_token or (i > 0 and cmd[i - 1] in ('"', "'")))):
                quote = ch
                in_token = True
                i += 1
                continue
            if ch == "\\":
                j = i
                while j < n and cmd[j] == "\\":
                    j += 1
                if j < n and cmd[j] == '"':
                    slashes = j - i
                    buf.append("\\" * (slashes // 2))
                    if slashes % 2 == 1:
                        buf.append('"')
                    else:
                        quote = '"'
                    in_token = True
                    i = j + 1
                    continue
            buf.append(ch)
            in_token = True
            i += 1
        elif quote == '"':
            if ch == "\\":
                j = i
                while j < n and cmd[j] == "\\":
                    j += 1
                if j < n and cmd[j] == '"':
                    slashes = j - i
                    buf.append("\\" * (slashes // 2))
                    if slashes % 2 == 1:
                        buf.append('"')
                    else:
                        quote = None
                    i = j + 1
                    continue
                buf.append("\\" * (j - i))
                i = j
                continue
            if ch == '"':
                quote = None
                i += 1
                continue
            buf.append(ch)
            i += 1
        else:
            if ch == "'":
                quote = None
                i += 1
                continue
            buf.append(ch)
            i += 1
    if quote is not None:
        raise ValueError("No closing quotation")
    if in_token:
        args.append("".join(buf))
    return args


class CLIAdapter(Adapter):
    """
    Runs shell commands; all assertions are text-based (stdout, stderr, exit code).
    No vision — screenshots are never captured.

    A launch target with no arguments (for example ``python`` or ``cmd.exe``)
    starts an interactive session. If that program finishes on its own while
    the session is starting, it is reported as a completed command, exactly as
    command mode would. A ``run``/``execute`` action with ``"interactive": true``
    starts a session for a command that has arguments.
    """

    type_name = "cli"

    # How long a no-argument launch may take to show it is interactive.
    startup_wait_s = 3.0
    # Output must be quiet this long before a launch/input is considered settled.
    settle_idle_s = 0.4
    # Upper bound on waiting for output after sending input.
    input_settle_s = 3.0

    def __init__(self, timeout: int = 60, shell: bool = False) -> None:
        self._command: str = ""
        self._timeout = timeout
        self._shell = shell
        self._cwd: Optional[str] = None
        self._last_obs = Observation(window_title="")
        self._session: Optional[CLISession] = None
        self._session_command = ""
        self._session_interrupted = False
        self._input_cursor: tuple[int, int] = (0, 0)
        self._mode = "command"

    def set_working_directory(self, path: str) -> None:
        """Pin all subprocesses to an execution-environment-owned workspace."""
        self._cwd = str(path) if path else None

    # ---------------------------------------------------------- contract
    def _session_alive(self) -> bool:
        return self._session is not None and self._session.alive

    def capabilities(self) -> dict:
        actions: dict = {
            "run": {"command": "required"},
            "execute": {"command": "required"},
            "wait": {},
            "done": {},
        }
        notes = [
            "Use run/execute with an explicit command; there is no GUI input.",
            (
                'Add "interactive": true to run/execute to start a persistent session '
                "(a REPL or shell) that you can then type into."
            ),
        ]
        if self._session_alive():
            actions = {
                "type": {"element_id": "none"},
                "key": {"keys": list(SESSION_KEYS)},
                "wait": {"until": "optional"},
                "run": actions["run"],
                "execute": actions["execute"],
                "done": actions["done"],
            }
            notes = [
                (
                    "An interactive session is running: type sends one line to its input "
                    '(Enter is added; set "enter": false to send text without it).'
                ),
                "key supports only enter, ctrl+c (interrupt) and ctrl+d (end of input)."
                + (
                    " On Windows ctrl+c sends Ctrl+Break, which usually ends the program."
                    if os.name == "nt"
                    else ""
                ),
                'wait accepts "until":"text" to wait for a prompt or expected output.',
                "Use type for input to the current program. Run and execute start other commands.",
            ] + notes[1:]
        return {"actions": actions, "notes": notes}

    def validate_action(self, action: dict) -> None:
        kind = action.get("action")
        if kind in {"type", "key"} and not self._session_alive():
            raise AdapterError(f"CLI adapter: '{kind}' needs a running interactive session")
        if kind == "type" and not isinstance(action.get("enter", True), bool):
            raise AdapterError("CLI adapter: type.enter must be true or false")
        if kind == "key" and action.get("keys") not in SESSION_KEYS:
            raise AdapterError(
                f"CLI adapter: key '{action.get('keys')}' is not supported in a session "
                f"(supported: {', '.join(SESSION_KEYS)})"
            )
        if kind in {"run", "execute"} and not isinstance(action.get("interactive", False), bool):
            raise AdapterError(f"CLI adapter: {kind}.interactive must be true or false")
        if kind == "wait" and "until" in action:
            until = action.get("until")
            if not isinstance(until, str) or not until:
                raise AdapterError("CLI adapter: wait.until must be non-empty text")
            if self._session is None:
                raise AdapterError("CLI adapter: wait.until needs an interactive session")

    # ------------------------------------------------------------ launch
    def launch(self, target: str) -> None:
        self._command = target
        if not self._shell:
            try:
                argv = _split_session_command(target)
            except ValueError:
                argv = []
            if len(argv) == 1:
                self._start_session(argv, target, classify_startup=True)
                return
        self._run(target)

    def launch_literal(self, target: str) -> None:
        """Execute one exact staged path without command-string reparsing."""
        self._command = str(target)
        self._run(str(target), literal=True)

    def observe(self, include_screenshot: bool = True) -> Observation:
        if self._mode == "session" and self._session is not None:
            return self._session_observation()
        return self._last_obs

    # --------------------------------------------------------------- act
    def act(self, action: dict) -> str:
        kind = (action.get("action") or "").lower()
        if kind in ("run", "execute"):
            if action.get("interactive"):
                try:
                    argv = _split_session_command(action["command"])
                except ValueError as exc:
                    raise AdapterError(f"CLI adapter: cannot parse command: {exc}") from exc
                if not argv:
                    raise AdapterError("CLI adapter: interactive command is empty")
                return self._start_session(argv, action["command"], classify_startup=False)
            return self._run(action["command"])
        if kind == "type":
            text = str(action.get("text", ""))
            if action.get("enter", True) and not text.endswith("\n"):
                text += "\n"
            return self._send(text, f"typed {len(text)} chars")
        if kind == "key":
            return self._key(str(action.get("keys")))
        if kind == "done":
            return "done"
        if kind == "wait":
            seconds = min(float(action.get("seconds", 1)), 30)
            until = action.get("until")
            if until and self._session is not None:
                self._mode = "session"
                found = self._session.wait_for_text(until, seconds, self._input_cursor)
                return f"saw {until!r}" if found else f"did not see {until!r} within {seconds:g}s"
            time.sleep(seconds)
            return "waited"
        raise AdapterError(f"CLI adapter: unknown action '{kind}' — use run/execute/done")

    # ---------------------------------------------------------- sessions
    def _start_session(self, argv: List[str], command: str, *, classify_startup: bool) -> str:
        self._close_session()
        env = dict(os.environ)
        env.setdefault("PYTHONUNBUFFERED", "1")
        try:
            session = CLISession(_session_argv(argv), cwd=self._cwd, env=env)
        except FileNotFoundError:
            self._mode = "command"
            self._last_obs = Observation(
                window_title=f"cli: {command[:60]}",
                stderr=f"command not found: {argv[0]}",
                exit_code=127,
                process_alive=False,
            )
            return f"command not found: {command!r}"
        except Exception as exc:  # same contract as command mode
            raise AdapterError(f"CLI session failed to start: {exc}") from exc

        self._session = session
        self._session_command = command
        self._session_interrupted = False
        # Reader threads may already have captured the first prompt.
        self._input_cursor = (0, 0)
        session.settle(idle=self.settle_idle_s, timeout=self.startup_wait_s, after_output=True)

        if classify_startup and not session.alive:
            # It finished on its own: report it as the completed command it was.
            code = session.wait_exit(1.0)
            out, err = session.stdout(), session.stderr()
            # It already exited: leave anything it started in the background
            # running, as command mode does, rather than stopping its group.
            self._session = None
            session.release()
            self._mode = "command"
            self._last_obs = Observation(
                window_title=f"cli: {command[:60]}",
                stdout=out,
                stderr=err,
                exit_code=code,
                process_alive=True,
            )
            preview = _preview(out) or _preview(err)
            return f"exit {code} | {preview!r}"

        self._mode = "session"
        preview = _preview(session.output_since((0, 0)))
        return f"interactive session started | {preview!r}"

    def _send(self, text: str, note: str) -> str:
        session = self._require_session()
        before = session.position()
        try:
            session.send(text)
        except CLISessionError as exc:
            raise AdapterError(f"CLI session: {exc}") from exc
        self._input_cursor = before
        # The program took new input, so it outlived any earlier interrupt.
        self._session_interrupted = False
        session.settle(idle=self.settle_idle_s, timeout=self.input_settle_s)
        self._mode = "session"
        return f"{note} | {_preview(session.output_since(before))!r}"

    def _key(self, keys: str) -> str:
        if keys == "enter":
            return self._send("\n", "pressed enter")
        session = self._require_session()
        before = session.position()
        try:
            if keys == "ctrl+d":
                session.close_input()
                note = "sent end of input"
            elif keys == "ctrl+c":
                session.interrupt()
                self._session_interrupted = True
                note = "sent interrupt"
            else:  # validate_action already rejects anything else
                raise AdapterError(f"CLI adapter: unsupported key {keys!r}")
        except (CLISessionError, OSError) as exc:
            raise AdapterError(f"CLI session: {exc}") from exc
        self._input_cursor = before
        session.settle(idle=self.settle_idle_s, timeout=self.input_settle_s)
        self._mode = "session"
        return f"{note} | {_preview(session.output_since(before))!r}"

    def _require_session(self) -> CLISession:
        if self._session is None or not self._session.alive:
            raise AdapterError("CLI adapter: no interactive session is running")
        return self._session

    def _session_observation(self) -> Observation:
        session = self._session
        assert session is not None
        code = session.returncode
        title = f"cli session: {self._session_command[:60]}"
        error = None
        crashed = False
        if code is not None:
            title += f" (exited {code})"
            # An exit, zero or not, is a result for the model to judge, as in
            # command mode (CLI-07). Only a death the model did not cause by
            # interrupting it is reported as a crash.
            requested_interrupt = self._session_interrupted and _is_interrupt_exit(code)
            crashed = _is_crash_exit(code) and not requested_interrupt
            if crashed:
                error = f"interactive session crashed with exit code {code}"
        return Observation(
            window_title=title,
            stdout=session.stdout(),
            stderr=session.stderr(),
            exit_code=code,
            process_alive=not crashed,
            error=error,
        )

    def _close_session(self) -> None:
        session, self._session = self._session, None
        if session is not None:
            session.close()

    # ----------------------------------------------------- command mode
    def _run(self, cmd: str, *, literal: bool = False) -> str:
        if not cmd:
            cmd = self._command
        self._mode = "command"
        try:
            if literal:
                args = [str(cmd)]
                use_shell = False
            else:
                args = _split_cli_command(cmd) if not self._shell else cmd
                use_shell = self._shell
            result = subprocess.run(
                args,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=self._timeout,
                shell=use_shell,
                cwd=self._cwd,
                # Never hand Argus' own stdin to the target: a command that
                # reads input gets end-of-input instead of hanging or reading
                # the operator's terminal.
                stdin=subprocess.DEVNULL,
            )
            stdout = result.stdout or ""
            stderr = result.stderr or ""
            self._last_obs = Observation(
                window_title=f"cli: {cmd[:60]}",
                stdout=stdout,
                stderr=stderr,
                exit_code=result.returncode,
                process_alive=True,
            )
            preview = stdout[:80].strip() or stderr[:80].strip()
            return f"exit {result.returncode} | {preview!r}"
        except subprocess.TimeoutExpired:
            self._last_obs = Observation(
                window_title=f"cli: {cmd[:60]}",
                stderr=f"command timed out after {self._timeout}s",
                exit_code=-1,
                process_alive=False,
            )
            return f"timeout after {self._timeout}s"
        except FileNotFoundError:
            self._last_obs = Observation(
                window_title=f"cli: {cmd[:60]}",
                stderr=f"command not found: {cmd.split()[0] if cmd else '(empty)'}",
                exit_code=127,
                process_alive=False,
            )
            return f"command not found: {cmd!r}"
        except Exception as exc:
            raise AdapterError(f"CLI run failed: {exc}") from exc

    def close(self) -> None:
        self._close_session()
