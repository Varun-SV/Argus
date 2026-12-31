"""Smoke-test a packaged Argus CLI using captured output and local fixtures.

With ``--browser`` it also opens a local page in the Chromium that
``playwright install chromium`` put in this user's usual place.
"""

import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from argus.ates import verify_finalized_run
from argus.engine.results import load_runs


def check(executable: Path, root: Path, browser: bool = False) -> None:
    fixture_dir = root / ".argus"
    fixture_dir.mkdir()
    (fixture_dir / "config.yaml").write_text(
        "provider: ollama\n"
        "providers:\n"
        "  ollama: {model: offline-fixture, base_url: 'http://127.0.0.1:1'}\n"
        "knowledge: {enabled: false}\n"
        "execution: {environment: local}\n",
        encoding="utf-8",
    )
    profile = root / "profile"
    profile.mkdir()
    env = {
        key: os.environ[key]
        for key in ("PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP")
        if key in os.environ
    }
    env.update({key: str(profile) for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
    env["NO_COLOR"] = "1"

    def invoke(*args: str, extra: dict = {}) -> subprocess.CompletedProcess:
        return subprocess.run(
            [executable, *args], cwd=root, env={**env, **extra},
            capture_output=True, check=False, timeout=90,
        )

    version = invoke("--version")
    if version.returncode != 0 or b"argus, version " not in version.stdout:
        raise RuntimeError(f"Frozen Argus --version failed: {version.stderr!r}")

    command = "cmd.exe /d /c echo" if sys.platform == "win32" else "/bin/echo"
    cases = (
        ("pass", "ARGUS_FROZEN_SMOKE", 0, b"2 passed", "passed"),
        ("fail", "ARGUS_MISSING_MARKER", 1, b"1 failed", "failed"),
    )
    for status, marker, exit_code, summary, verified_status in cases:
        filename = f"smoke-{status}.test.yaml"
        (fixture_dir / filename).write_text(
            f"name: Frozen CLI smoke ({status})\n"
            f"target: {{adapter: cli, launch: '{command} ARGUS_FROZEN_SMOKE'}}\n"
            "steps:\n"
            "  - assert: {exit_code_is: 0}\n"
            f"  - assert: {{stdout_contains: {marker}}}\n",
            encoding="utf-8",
        )
        before = set((fixture_dir / "runs").glob("RUN-*"))
        result = invoke("run", filename)
        if result.returncode != exit_code or summary not in result.stdout or (
            b"0 tokens" not in result.stdout or result.stderr
        ):
            raise RuntimeError(
                f"{status} fixture: exit {result.returncode}, "
                f"stdout={result.stdout!r}, stderr={result.stderr!r}"
            )
        runs = set((fixture_dir / "runs").glob("RUN-*")) - before
        if len(runs) != 1 or len([
            run for run in load_runs(root)
            if Path(run["test_file"]).name == filename and run["status"] == status
        ]) != 1:
            raise RuntimeError(f"{status} fixture did not save the expected run")
        verified = verify_finalized_run(runs.pop())
        if verified.outcome.effective_status.value != verified_status:
            raise RuntimeError(f"{status} fixture recorded a different evidence verdict")
        print(f"Frozen CLI fixture {status}: exit {exit_code}, verified {verified_status}, 0 tokens")

    if browser:
        page = root / "page.html"
        page.write_text("<title>Frozen page</title><h1>ARGUS_FROZEN_BROWSER</h1>", encoding="utf-8")
        (fixture_dir / "smoke-browser.test.yaml").write_text(
            "name: Frozen browser smoke\n"
            f"target: {{adapter: browser, launch: '{page.as_uri()}'}}\n"
            "steps:\n"
            "  - assert: {page_title_contains: Frozen page}\n"
            "  - assert: {text_visible: ARGUS_FROZEN_BROWSER}\n",
            encoding="utf-8",
        )
        folders = ("HOME", "USERPROFILE", "LOCALAPPDATA", "XDG_CACHE_HOME")
        result = invoke("run", "smoke-browser.test.yaml",
                        extra={key: os.environ[key] for key in folders if key in os.environ})
        if result.returncode != 0 or b"2 passed" not in result.stdout:
            raise RuntimeError(f"browser fixture: exit {result.returncode}, "
                               f"stdout={result.stdout!r}, stderr={result.stderr!r}")
        print("Frozen CLI fixture browser: exit 0")


if __name__ == "__main__":
    exe = Path(sys.argv[1]).resolve(strict=True)
    with TemporaryDirectory(prefix="argus-frozen-cli-") as project:
        check(exe, Path(project), browser="--browser" in sys.argv[2:])
