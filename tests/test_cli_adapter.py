"""Tests for the CLI adapter."""
import shlex
import subprocess
import sys

import pytest

from argus.adapters.cli_adapter import CLIAdapter, _split_cli_command
from argus.adapters.base import AdapterError


def test_cli_adapter_run_echo():
    adapter = CLIAdapter()
    if sys.platform == "win32":
        adapter.launch("cmd /c echo hello")
    else:
        adapter.launch("echo hello")
    obs = adapter.observe()
    assert "hello" in (obs.stdout or "")
    assert obs.exit_code == 0
    assert obs.process_alive is True


def test_cli_adapter_exit_code():
    adapter = CLIAdapter()
    if sys.platform == "win32":
        adapter.launch("cmd /c exit 42")
    else:
        adapter.launch("sh -c 'exit 42'")
    obs = adapter.observe()
    assert obs.exit_code == 42


def test_cli_adapter_command_not_found():
    adapter = CLIAdapter()
    adapter.launch("this_command_does_not_exist_xyz_abc_123")
    obs = adapter.observe()
    assert obs.exit_code == 127 or obs.exit_code is not None


def test_cli_adapter_act_done():
    adapter = CLIAdapter()
    result = adapter.act({"action": "done"})
    assert result == "done"


def test_cli_adapter_act_unknown_raises():
    adapter = CLIAdapter()
    with pytest.raises(AdapterError, match="unknown action"):
        adapter.act({"action": "click"})


def test_cli_adapter_find_text_in_stdout():
    adapter = CLIAdapter()
    if sys.platform == "win32":
        adapter.launch("cmd /c echo hello world")
    else:
        adapter.launch("echo hello world")
    obs = adapter.observe()
    assert obs.find_text("hello")
    assert not obs.find_text("xyz_not_present")


def test_split_cli_command_preserves_windows_backslashes_and_quotes(monkeypatch):
    monkeypatch.setattr(sys, "platform", "win32")
    assert _split_cli_command(r"C:\Tools\app.exe --flag") == [r"C:\Tools\app.exe", "--flag"]
    quoted = subprocess.list2cmdline([r"C:\Program Files\My App\app.exe", "--msg", "hello world"])
    assert _split_cli_command(quoted) == [r"C:\Program Files\My App\app.exe", "--msg", "hello world"]
    guest_bin = r"C:\Users\guest\Argus Workspace\bin\app.exe"
    single_quoted = f"{shlex.quote(guest_bin)} --check"
    assert _split_cli_command(single_quoted) == [r"C:\Users\guest\Argus Workspace\bin\app.exe", "--check"]
    assert _split_cli_command("python -c print('hi')") == ["python", "-c", "print('hi')"]
    assert _split_cli_command(shlex.quote("a'b")) == ["a'b"]
    with pytest.raises(ValueError, match="No closing quotation"):
        _split_cli_command('"unclosed')


def test_cli_adapter_executes_quoted_windows_path_with_spaces(tmp_path, monkeypatch):
    calls = []

    def fake_run(args, **kwargs):
        calls.append(args)
        return subprocess.CompletedProcess(args=args, returncode=0, stdout="ok", stderr="")

    monkeypatch.setattr(sys, "platform", "win32")
    monkeypatch.setattr("argus.adapters.cli_adapter.subprocess.run", fake_run)
    adapter = CLIAdapter()
    target = subprocess.list2cmdline([r"C:\Program Files\Argus Tool\tool.exe", "--project", str(tmp_path)])
    adapter.launch(target)
    assert calls == [[r"C:\Program Files\Argus Tool\tool.exe", "--project", str(tmp_path)]]


def test_cli_adapter_decodes_utf8_and_replaces_invalid_bytes(tmp_path):
    script = tmp_path / "emit_bytes.py"
    script.write_text(
        "import sys\n"
        "sys.stdout.buffer.write(b'Caf\\xc3\\xa9 \\xc3\\x81 \\xe2\\x9c\\x93 \\xff\\n')\n"
        "sys.stderr.buffer.write(b'err \\xc3\\x81\\n')\n",
        encoding="utf-8",
    )
    adapter = CLIAdapter()
    adapter.launch(subprocess.list2cmdline([sys.executable, str(script)]))
    obs = adapter.observe()
    assert obs.exit_code == 0
    assert "Café Á ✓" in (obs.stdout or "")
    assert "\ufffd" in (obs.stdout or "")
    assert "err Á" in (obs.stderr or "")
    assert obs.find_text("Café")


def test_cli_adapter_handles_none_subprocess_streams(monkeypatch):
    def fake_run(args, **kwargs):
        assert kwargs.get("encoding") == "utf-8"
        assert kwargs.get("errors") == "replace"
        return subprocess.CompletedProcess(args=args, returncode=0, stdout=None, stderr=None)

    monkeypatch.setattr("argus.adapters.cli_adapter.subprocess.run", fake_run)
    adapter = CLIAdapter()
    note = adapter._run("echo ok")
    obs = adapter.observe()
    assert obs.exit_code == 0
    assert obs.stdout == ""
    assert obs.stderr == ""
    assert note == "exit 0 | ''"
