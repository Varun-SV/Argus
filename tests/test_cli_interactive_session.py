"""Interactive CLI sessions (ARG-04, local half on the Python line).

Fixtures are owned and benign: the running Python interpreter, a small
prompt-echo program written to ``tmp_path`` and POSIX ``sh``.
"""
from __future__ import annotations

import os
import shlex
import signal
import subprocess
import sys
import textwrap
import time

import pytest

from argus.adapters.base import AdapterError, PolicyAdapter
from argus.adapters.cli_adapter import (
    CLIAdapter,
    _is_crash_exit,
    _session_argv,
    _split_session_command,
)
from argus.adapters.cli_session import MAX_RETAINED_CHARS
from argus.engine.agent import observation_prompt

POSIX_ONLY = pytest.mark.skipif(sys.platform == "win32", reason="POSIX fixture")

PROMPT_FIXTURE = """
import sys
while True:
    sys.stdout.write("fixture> ")
    sys.stdout.flush()
    line = sys.stdin.readline()
    if not line:
        print("bye: end of input")
        sys.exit(3)
    line = line.rstrip("\\n")
    if line == "quit":
        sys.exit(0)
    print("ECHO " + line.upper())
"""


def _cmdline(*args: str) -> str:
    """A command line in the quoting the adapter reads on this platform."""
    if os.name == "nt":
        return subprocess.list2cmdline([str(a) for a in args])
    return shlex.join(str(a) for a in args)


class FastCLIAdapter(CLIAdapter):
    startup_wait_s = 2.0
    settle_idle_s = 0.2
    input_settle_s = 2.0


@pytest.fixture
def adapter():
    cli = PolicyAdapter(FastCLIAdapter(timeout=10))
    yield cli
    cli.close()


@pytest.fixture
def prompt_fixture(tmp_path):
    script = tmp_path / "prompt_fixture.py"
    script.write_text(textwrap.dedent(PROMPT_FIXTURE), encoding="utf-8")
    return _cmdline(sys.executable, "-u", script)


def _start_fixture(adapter, command):
    note = adapter.act({"action": "run", "command": command, "interactive": True})
    assert note.startswith("interactive session started")
    assert adapter.act({"action": "wait", "seconds": 10, "until": "fixture> "}).startswith("saw")


def test_bare_python_launch_is_a_live_repl_that_accepts_typed_input(adapter):
    adapter.launch(sys.executable)

    obs = adapter.observe()
    assert obs.process_alive is True
    assert obs.exit_code is None
    caps = adapter.capabilities()["actions"]
    assert caps["type"] == {"element_id": "none"}
    assert "key" in caps

    adapter.act({"action": "type", "text": "print(6 * 7)"})
    assert adapter.act({"action": "wait", "seconds": 10, "until": "42"}) == "saw '42'"
    adapter.act({"action": "type", "text": "x = 'kept'"})
    adapter.act({"action": "type", "text": "print(x)"})
    assert adapter.act({"action": "wait", "seconds": 10, "until": "kept"}) == "saw 'kept'"
    assert "42" in adapter.observe().stdout


def test_bare_interpreters_get_the_pipe_repl_flag_and_others_are_untouched():
    assert _session_argv(["python"]) == ["python", "-i"]
    assert _session_argv([r"C:\Python312\python.exe"]) == [r"C:\Python312\python.exe", "-i"]
    assert _session_argv(["python3.12"]) == ["python3.12", "-i"]
    assert _session_argv(["node"]) == ["node", "-i"]
    assert _session_argv(["cmd.exe"]) == ["cmd.exe"]
    assert _session_argv(["python", "app.py"]) == ["python", "app.py"]
    assert _session_argv(["pythonw"]) == ["pythonw"]


def test_windows_session_commands_keep_backslashes_and_quoted_spaces():
    split = _split_session_command
    python = r"C:\Tools\Python312\python.exe"
    assert split(python, windows=True) == [python]
    assert split(r'"C:\Program Files\App\app.exe" --repl', windows=True) == [
        r"C:\Program Files\App\app.exe",
        "--repl",
    ]
    assert split("python3 -c 'print(1)'", windows=False) == ["python3", "-c", "print(1)"]


@pytest.mark.parametrize(
    "argv",
    [
        ["python", "-i", "-c", 'print("hello world")'],
        [r"C:\Program Files\App\app.exe", "--repl"],
        ["tool", "a b", "trailing\\", 'mixed\\"quote', "", r"\\server\share"],
    ],
)
def test_windows_session_commands_follow_windows_argument_rules(argv):
    assert _split_session_command(subprocess.list2cmdline(argv), windows=True) == argv


@pytest.mark.parametrize(
    "command, argv",
    [
        (r"'C:\Tools\tool.exe'", [r"C:\Tools\tool.exe"]),
        (r"'C:\Program Files\App\app.exe' --repl", [r"C:\Program Files\App\app.exe", "--repl"]),
        (shlex.quote(r"C:\Users\O'Brien\tool.exe"), [r"C:\Users\O'Brien\tool.exe"]),
        (r"C:\Tools\o'brien.exe", [r"C:\Tools\o'brien.exe"]),
    ],
)
def test_a_single_quoted_windows_program_loses_its_quotes(command, argv):
    assert _split_session_command(command, windows=True) == argv


def test_a_single_quoted_program_starts_a_session(adapter):
    adapter.launch(f"'{sys.executable}'")
    assert adapter.observe().process_alive is True


def test_only_signal_deaths_and_windows_fault_codes_count_as_crashes():
    assert _is_crash_exit(0, windows=False) is False
    assert _is_crash_exit(3, windows=False) is False
    assert _is_crash_exit(-11, windows=False) is True
    assert _is_crash_exit(0xC0000005, windows=True) is True
    assert _is_crash_exit(0xC0000005, windows=False) is False
    assert _is_crash_exit(1, windows=True) is False
    assert _is_crash_exit(0xFFFFFFFF, windows=True) is False  # exit(-1)
    assert _is_crash_exit(-1, windows=True) is False


@pytest.mark.skipif(os.name == "nt", reason="POSIX signal semantics")
def test_session_killed_by_a_signal_is_reported_as_a_crash(adapter, tmp_path):
    script = tmp_path / "crash.py"
    script.write_text(
        "import os, signal, sys\n"
        "sys.stdout.write('fixture> '); sys.stdout.flush()\n"
        "sys.stdin.readline()\n"
        "os.kill(os.getpid(), signal.SIGSEGV)\n",
        encoding="utf-8",
    )
    command = _cmdline(sys.executable, script)
    _start_fixture(adapter, command)
    adapter.act({"action": "type", "text": "go"})
    deadline = time.monotonic() + 10
    while adapter.observe().exit_code is None and time.monotonic() < deadline:
        time.sleep(0.05)

    obs = adapter.observe()
    assert obs.exit_code == -signal.SIGSEGV
    assert obs.process_alive is False
    assert "crashed" in obs.error


def test_prompt_wait_send_and_eof_with_exit_code(adapter, prompt_fixture):
    _start_fixture(adapter, prompt_fixture)

    adapter.act({"action": "type", "text": "hello"})
    assert adapter.act({"action": "wait", "seconds": 10, "until": "ECHO HELLO"}).startswith("saw")

    adapter.act({"action": "key", "keys": "ctrl+d"})
    deadline = time.monotonic() + 10
    while adapter.observe().exit_code is None and time.monotonic() < deadline:
        time.sleep(0.05)

    obs = adapter.observe()
    # A normal nonzero exit is a result to judge, not a crash (CLI-07), so the
    # run keeps going and the model sees the exit code and final output.
    assert obs.process_alive is True
    assert obs.error is None
    assert obs.exit_code == 3
    assert "(exited 3)" in obs.window_title
    assert "bye: end of input" in obs.stdout
    # A finished session no longer advertises or accepts input.
    assert "type" not in adapter.capabilities()["actions"]
    with pytest.raises(AdapterError):
        adapter.act({"action": "type", "text": "too late"})


def test_wait_until_reports_a_timeout_without_failing(adapter, prompt_fixture):
    _start_fixture(adapter, prompt_fixture)
    note = adapter.act({"action": "wait", "seconds": 0.3, "until": "never printed"})
    assert note == "did not see 'never printed' within 0.3s"
    assert adapter.observe().process_alive is True


def test_typed_text_goes_to_target_stdin_not_a_host_shell(adapter, prompt_fixture, tmp_path):
    marker = tmp_path / "pwned"
    _start_fixture(adapter, prompt_fixture)

    adapter.act({"action": "type", "text": f"echo owned > {marker}; touch {marker}"})
    adapter.act({"action": "wait", "seconds": 10, "until": "ECHO ECHO OWNED"})

    assert not marker.exists()
    assert adapter.observe().process_alive is True


def test_enter_false_sends_text_without_submitting(adapter, prompt_fixture):
    _start_fixture(adapter, prompt_fixture)
    adapter.act({"action": "type", "text": "par", "enter": False})
    adapter.act({"action": "type", "text": "tial"})
    assert adapter.act({"action": "wait", "seconds": 10, "until": "ECHO PARTIAL"}).startswith("saw")


def test_unsupported_input_is_rejected_before_dispatch(adapter, prompt_fixture):
    _start_fixture(adapter, prompt_fixture)
    with pytest.raises(AdapterError, match="not supported in a session"):
        adapter.act({"action": "key", "keys": "ctrl+s"})
    with pytest.raises(AdapterError, match="forbids element_id"):
        adapter.act({"action": "type", "text": "x", "element_id": 1})
    with pytest.raises(AdapterError, match="enter must be true or false"):
        adapter.act({"action": "type", "text": "x", "enter": "yes"})
    with pytest.raises(AdapterError, match="interactive must be true or false"):
        adapter.act({"action": "run", "command": "x", "interactive": "yes"})


def test_type_and_wait_until_need_a_session(adapter):
    with pytest.raises(AdapterError, match="does not declare capability 'type'"):
        adapter.act({"action": "type", "text": "hello"})
    with pytest.raises(AdapterError, match="needs an interactive session"):
        adapter.act({"action": "wait", "seconds": 1, "until": ">>> "})


@POSIX_ONLY
def test_no_argument_program_that_finishes_on_its_own_is_reported_as_a_command(adapter, tmp_path):
    tool = tmp_path / "quick_tool"
    tool.write_text("#!/bin/sh\necho quick-output\necho quick-err >&2\nexit 5\n", encoding="utf-8")
    tool.chmod(0o755)

    adapter.launch(str(tool))

    obs = adapter.observe()
    assert obs.stdout == "quick-output\n"
    assert obs.stderr == "quick-err\n"
    assert obs.exit_code == 5
    assert obs.process_alive is True  # same convention as command mode
    assert "type" not in adapter.capabilities()["actions"]


def test_no_argument_launch_of_missing_program_is_command_not_found(adapter):
    adapter.launch("argus_missing_interactive_program_xyz")
    obs = adapter.observe()
    assert obs.exit_code == 127
    assert obs.process_alive is False
    assert "command not found" in obs.stderr


def test_command_mode_never_inherits_argus_stdin(adapter):
    code = "import sys; print('read=' + repr(sys.stdin.read()))"
    # Command mode splits with POSIX shlex on every platform, unlike sessions.
    command = shlex.join([sys.executable, "-c", code])
    adapter.act({"action": "run", "command": command})
    obs = adapter.observe()
    assert obs.exit_code == 0
    assert "read=''" in obs.stdout


@POSIX_ONLY
def test_interrupt_stops_running_work_and_keeps_the_repl(adapter):
    adapter.launch(sys.executable)
    adapter.act({"action": "type", "text": "while True: pass"})
    note = adapter.act({"action": "key", "keys": "ctrl+c"})
    assert note.startswith("sent interrupt")
    adapter.act({"action": "wait", "seconds": 10, "until": "KeyboardInterrupt"})
    adapter.act({"action": "type", "text": "print('after-interrupt')"})
    waited = adapter.act({"action": "wait", "seconds": 10, "until": "after-interrupt"})
    assert waited.startswith("saw")
    assert adapter.observe().process_alive is True


def test_output_flood_is_bounded_and_close_is_prompt(adapter, tmp_path):
    script = tmp_path / "flood.py"
    script.write_text(
        "import sys\nwhile True:\n    sys.stdout.write('x' * 4096)\n", encoding="utf-8"
    )
    adapter.act({
        "action": "run",
        "command": _cmdline(sys.executable, script),
        "interactive": True,
    })
    time.sleep(0.5)
    obs = adapter.observe()
    assert obs.process_alive is True
    assert 0 < len(obs.stdout) <= MAX_RETAINED_CHARS

    started = time.monotonic()
    adapter.close()
    assert time.monotonic() - started < 10


def _gone(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return True
    try:
        with open(f"/proc/{pid}/status", encoding="utf-8") as handle:
            return "zombie" in handle.read()  # killed; only the reaper is pending
    except FileNotFoundError:
        return False  # no /proc (macOS): kill(0) succeeding means it still runs
    except (ProcessLookupError, OSError):
        return True  # it went away while we looked


@POSIX_ONLY
def test_close_stops_owned_background_children(adapter):
    # The leader (sh) is still running when close starts, so this holds with
    # or without os.waitid.
    adapter.act({
        "action": "run",
        "command": "sh -c 'sleep 300 & echo child=$!; cat'",
        "interactive": True,
    })
    adapter.act({"action": "wait", "seconds": 10, "until": "child="})
    child = int(adapter.observe().stdout.split("child=")[1].split()[0])
    assert not _gone(child)

    adapter.close()

    deadline = time.monotonic() + 5
    while not _gone(child) and time.monotonic() < deadline:
        time.sleep(0.05)
    assert _gone(child)


def test_close_is_idempotent(adapter, prompt_fixture):
    _start_fixture(adapter, prompt_fixture)
    adapter.close()
    adapter.close()


def test_session_uses_the_pinned_working_directory(tmp_path):
    cli = PolicyAdapter(FastCLIAdapter(timeout=10))
    cli.set_working_directory(str(tmp_path))
    try:
        cli.launch(sys.executable)
        cli.act({"action": "type", "text": "import os; print('cwd=' + os.getcwd())"})
        cli.act({"action": "wait", "seconds": 10, "until": "cwd="})
        cwd = cli.observe().stdout.split("cwd=")[1].splitlines()[0]
        assert os.path.realpath(cwd) == os.path.realpath(str(tmp_path))
    finally:
        cli.close()


def test_model_prompt_shows_bounded_terminal_output(adapter, prompt_fixture):
    _start_fixture(adapter, prompt_fixture)
    adapter.act({"action": "type", "text": "visible line"})
    adapter.act({"action": "wait", "seconds": 10, "until": "ECHO VISIBLE LINE"})

    prompt = observation_prompt(adapter.observe(), "Check the echo fixture", [])
    assert "TERMINAL OUTPUT (most recent):" in prompt
    assert "ECHO VISIBLE LINE" in prompt
    assert '{"action":"type","text":"...","why":"..."}' in prompt
    assert '{"action":"key","keys":"enter","why":"..."}' in prompt

    from argus.adapters.base import Observation

    huge = observation_prompt(Observation(window_title="cli", stdout="y" * 50_000), "g", [])
    assert "earlier characters omitted" in huge
    assert len(huge) < 10_000


def test_gui_observations_get_no_terminal_section():
    from argus.adapters.base import Observation

    prompt = observation_prompt(Observation(window_title="Notepad"), "g", [])
    assert "TERMINAL OUTPUT" not in prompt


@POSIX_ONLY
def test_session_ending_from_requested_interrupt_is_not_a_crash(adapter, tmp_path):
    script = tmp_path / "default_interrupt.py"
    script.write_text(
        "import signal, sys\n"
        "signal.signal(signal.SIGINT, signal.SIG_DFL)\n"
        "print('fixture> ', flush=True)\n"
        "sys.stdin.readline()\n",
        encoding="utf-8",
    )
    _start_fixture(adapter, _cmdline(sys.executable, "-u", script))

    assert adapter.act({"action": "key", "keys": "ctrl+c"}).startswith("sent interrupt")
    deadline = time.monotonic() + 5
    obs = adapter.observe()
    while obs.exit_code is None and time.monotonic() < deadline:
        time.sleep(0.05)
        obs = adapter.observe()

    assert obs.exit_code == -signal.SIGINT
    assert obs.error is None
    assert obs.process_alive is True


def test_wait_until_cannot_match_across_two_streams(tmp_path):
    from argus.adapters.cli_session import CLISession

    session = CLISession(
        [sys.executable, "-u", "-c",
         "import sys; sys.stdout.write('bright'); sys.stderr.write('blue')"],
        cwd=str(tmp_path),
    )
    try:
        assert session.wait_exit(5) == 0
        assert session.wait_for_text("bright", 0, (0, 0))
        assert session.wait_for_text("blue", 0, (0, 0))
        assert not session.wait_for_text("brightblue", 0, (0, 0))
    finally:
        session.close()


def test_startup_prompt_received_before_launch_returns_is_not_lost(adapter, monkeypatch):
    from argus.adapters import cli_adapter
    from argus.adapters.cli_session import CLISession

    class AlreadyReady(CLISession):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            if not self.wait_for_text(">>> ", 5, (0, 0)):
                self.close()
                pytest.fail("Python did not emit the initial prompt")

    monkeypatch.setattr(cli_adapter, "CLISession", AlreadyReady)
    adapter.launch(f'"{sys.executable}"')
    assert adapter.act({"action": "wait", "seconds": 0, "until": ">>> "}) == "saw '>>> '"


def test_guest_proxy_repl_actions_and_capabilities_after_eof():
    import shutil
    import threading
    from uuid import uuid4

    from argus.capsule.guest import GuestAdapterProxy, GuestAgentClient
    from argus.capsule.guest_agent import GuestAgentServer

    if not shutil.which("python"):
        pytest.skip("bare python is not on PATH")
    token = uuid4().hex
    with GuestAgentServer(("127.0.0.1", 0), token) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        client = GuestAgentClient(f"http://127.0.0.1:{server.server_port}", token)
        proxy = GuestAdapterProxy(client, "cli", "safe")
        try:
            proxy.launch("python")
            assert "type" in proxy.observe().action_capabilities["actions"]
            proxy.act({"action": "type", "text": "print(6*7)"})
            assert proxy.act({"action": "wait", "until": "42", "seconds": 5}) == "saw '42'"
            proxy.act({"action": "key", "keys": "ctrl+d"})
            deadline = time.monotonic() + 5
            result = proxy.observe()
            while result.exit_code is None and time.monotonic() < deadline:
                time.sleep(0.05)
                result = proxy.observe()
            assert result.exit_code == 0
            assert "42" in result.stdout
            assert "type" not in result.action_capabilities["actions"]
            assert "key" not in proxy.capabilities()["actions"]
        finally:
            proxy.close()
            server.shutdown()
            worker.join(timeout=5)


@pytest.mark.skipif(sys.platform != "win32", reason="requires cmd.exe")
def test_windows_cmd_echo_then_eof(adapter):
    adapter.launch("cmd.exe")
    session = adapter.inner._session
    assert session is not None and session.alive
    adapter.act({"action": "type", "text": "echo hello"})
    assert adapter.act({"action": "wait", "until": "hello", "seconds": 5}) == "saw 'hello'"
    adapter.act({"action": "key", "keys": "ctrl+d"})
    assert session.wait_exit(5) == 0
    assert "hello" in [line.strip() for line in adapter.observe().stdout.splitlines()]
    adapter.close()
    assert not session.alive


@pytest.mark.skipif(sys.platform != "win32", reason="requires a Windows console")
def test_windows_ctrl_break_ends_owned_python_without_a_crash(tmp_path):
    import subprocess

    script = tmp_path / "ctrl_break_probe.py"
    script.write_text(
        textwrap.dedent(
            """
            import time
            from argus.adapters.base import PolicyAdapter
            from argus.adapters.cli_adapter import CLIAdapter

            cli = PolicyAdapter(CLIAdapter())
            try:
                cli.act({"action": "run", "command": "python -i", "interactive": True})
                seen = cli.act({"action": "wait", "until": ">>> ", "seconds": 5})
                assert seen == "saw '>>> '", seen
                cli.act({"action": "key", "keys": "ctrl+c"})
                end = time.monotonic() + 5
                obs = cli.observe()
                while obs.exit_code is None and time.monotonic() < end:
                    time.sleep(0.05)
                    obs = cli.observe()
                assert obs.exit_code is not None, "Python didn't exit after CTRL_BREAK"
                assert obs.error is None, obs.error
                assert obs.process_alive, obs
                print(f"exit_code={obs.exit_code}; crash={obs.error}")
            finally:
                cli.close()
            """
        ),
        encoding="utf-8",
    )
    # The CI service need not have a console. Give the helper its own so that
    # it and the REPL share one, without signalling the runner's processes.
    env = dict(os.environ, PYTHONPATH=os.getcwd())
    checked = subprocess.run(
        [sys.executable, str(script)],
        creationflags=subprocess.CREATE_NEW_CONSOLE,
        env=env,
        capture_output=True,
        text=True,
        timeout=25,
        check=False,
    )
    assert checked.returncode == 0, checked.stdout + checked.stderr
    assert "crash=None" in checked.stdout


def test_interactive_action_schema_shows_prompt_matching_and_end_of_input(adapter):
    adapter.launch(f'"{sys.executable}"')

    prompt = observation_prompt(adapter.observe(), "use the current REPL", [])
    assert '{"action":"wait","seconds":1,"until":"...",' in prompt
    assert '{"action":"key","keys":"ctrl+d",' in prompt
    assert prompt.index('{"action":"type",') < prompt.index('{"action":"run",')


def _executable_script(tmp_path, name, body):
    script = tmp_path / name
    script.write_text("#!/bin/sh\n" + body, encoding="utf-8")
    script.chmod(0o755)
    return str(script)


@pytest.mark.skipif(os.name == "nt", reason="POSIX shell script fixture")
def test_silent_no_argument_command_gets_the_whole_startup_wait(adapter, tmp_path):
    target = _executable_script(tmp_path, "slow.sh", "sleep 0.8\necho finished\nexit 4\n")
    adapter.launch(target)
    obs = adapter.observe()
    assert obs.exit_code == 4
    assert obs.stdout == "finished\n"
    assert "type" not in adapter.capabilities()["actions"]


@pytest.mark.skipif(os.name == "nt", reason="POSIX process groups")
def test_no_argument_command_leaves_its_background_work_running(adapter, tmp_path):
    target = _executable_script(
        tmp_path, "start.sh", "sleep 30 >/dev/null 2>&1 &\necho child=$!\n"
    )
    adapter.launch(target)
    obs = adapter.observe()
    assert obs.exit_code == 0
    child = int(obs.stdout.strip().split("=")[1])
    try:
        assert not _gone(child), "command mode would have left this child running"
    finally:
        try:
            os.kill(child, signal.SIGKILL)
        except ProcessLookupError:
            pass


def test_input_the_program_never_reads_fails_instead_of_hanging(tmp_path):
    cli = FastCLIAdapter(timeout=10)
    script = tmp_path / "ignores_input.py"
    script.write_text(
        "import sys, time\nsys.stdout.write('fixture> '); sys.stdout.flush()\ntime.sleep(60)\n",
        encoding="utf-8",
    )
    adapter = PolicyAdapter(cli)
    try:
        _start_fixture(adapter, _cmdline(sys.executable, "-u", script))
        cli._session.input_write_timeout_s = 0.5
        started = time.monotonic()
        with pytest.raises(AdapterError, match="did not accept"):
            adapter.act({"action": "type", "text": "x" * (4 * 1024 * 1024)})
        assert time.monotonic() - started < 5
        with pytest.raises(AdapterError, match="not reading its input"):
            adapter.act({"action": "type", "text": "more"})
    finally:
        started = time.monotonic()
        adapter.close()
        assert time.monotonic() - started < 10


@pytest.mark.skipif(os.name == "nt", reason="POSIX signals")
def test_close_kills_a_pipe_holding_child_that_ignores_sigterm_without_delay(adapter):
    adapter.act({
        "action": "run",
        # Leader and child both ignore SIGTERM and EOF, so only the SIGKILL
        # sweep stops them; the leader stays alive until then.
        "command": (
            "sh -c 'trap \"\" TERM; (trap \"\" TERM; sleep 300) & echo child=$!; "
            "while :; do sleep 1; done'"
        ),
        "interactive": True,
    })
    adapter.act({"action": "wait", "seconds": 10, "until": "child="})
    child = int(adapter.observe().stdout.split("child=")[1].split()[0])
    session = adapter.inner._session
    events = []
    signal_group = session._signal_group
    session._signal_group = lambda signum: (events.append(signum), signal_group(signum))
    for reader in session._readers:
        join = reader.join
        reader.join = lambda timeout=None, _join=join: (events.append("join"), _join(timeout))
    started = time.monotonic()
    adapter.close()
    # The SIGKILL sweep comes before any reader is joined, so a child that
    # holds the pipes can't delay it.
    assert signal.SIGKILL in events
    assert "join" not in events[: events.index(signal.SIGKILL)]
    assert time.monotonic() - started < 5.0
    deadline = time.monotonic() + 5
    while not _gone(child) and time.monotonic() < deadline:
        time.sleep(0.05)
    assert _gone(child)
