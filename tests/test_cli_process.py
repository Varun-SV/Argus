"""Exercise the real CLI with redirected, non-UTF-8 standard output."""

import os
import subprocess
import sys
from pathlib import Path

import pytest

from argus.ates import verify_finalized_run
from argus.engine.results import load_runs


@pytest.mark.parametrize("errors", ["strict", "surrogateescape"])
@pytest.mark.parametrize(
    ("expected_text", "expected_exit", "history_status", "evidence_status", "summary"),
    [
        ("ARGUS_CLI_SMOKE", 0, "pass", "passed", "2 passed"),
        ("NOT_IN_OUTPUT", 1, "fail", "failed", "1 failed"),
    ],
)
def test_run_keeps_verdict_and_evidence_with_legacy_stdout(
    tmp_path, errors, expected_text, expected_exit, history_status, evidence_status, summary,
):
    argus_dir = tmp_path / ".argus"
    argus_dir.mkdir()
    (argus_dir / "config.yaml").write_text(
        "provider: ollama\n"
        "providers:\n"
        "  ollama: {model: offline-fixture, base_url: 'http://127.0.0.1:1'}\n"
        "knowledge: {enabled: false}\n"
        "execution: {environment: local}\n",
        encoding="utf-8",
    )
    launch = "cmd.exe /d /c echo" if sys.platform == "win32" else "/bin/echo"
    (argus_dir / "smoke.test.yaml").write_text(
        f"name: CLI stdout smoke\n"
        f"target: {{adapter: cli, launch: '{launch} ARGUS_CLI_SMOKE'}}\n"
        "steps:\n"
        "  - assert: {exit_code_is: 0}\n"
        f"  - assert: {{stdout_contains: {expected_text}}}\n",
        encoding="utf-8",
    )
    env = {
        key: os.environ[key]
        for key in ("PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP")
        if key in os.environ
    }
    env.update({
        "HOME": str(tmp_path),
        "USERPROFILE": str(tmp_path),
        "APPDATA": str(tmp_path),
        "LOCALAPPDATA": str(tmp_path),
        "PYTHONPATH": str(Path(__file__).resolve().parents[1]),
        "PYTHONIOENCODING": f"cp1252:{errors}",
        "NO_COLOR": "1",
    })
    result = subprocess.run(
        [sys.executable, "-m", "argus", "run", "smoke.test.yaml"],
        cwd=tmp_path, env=env, capture_output=True, check=False,
        encoding="cp1252", timeout=30,
    )
    assert (result.returncode, result.stderr) == (expected_exit, "")
    assert summary in result.stdout
    assert "0 tokens" in result.stdout
    history = load_runs(tmp_path)
    assert len(history) == 1
    assert history[0]["status"] == history_status
    run_dir, = (argus_dir / "runs").glob("RUN-*")
    assert verify_finalized_run(run_dir).outcome.effective_status.value == evidence_status
