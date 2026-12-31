import json

import pytest

from argus.engine.roam import roam
from argus.tokens import Budget
from tests.conftest import FakeAdapter, FakeProvider


@pytest.mark.parametrize("message", ["missing executable", "stopped by user.exe is missing"])
def test_launch_failure_is_an_error_and_nonzero_exit(tmp_path, message):
    from argus.adapters.base import AdapterError
    from argus.engine.roam import roam_exit_code

    class MissingTarget(FakeAdapter):
        def launch(self, target):
            raise AdapterError(message)

    provider = FakeProvider([])
    session = roam(target="missing", provider=provider, adapter=MissingTarget(),
                   budget=Budget(max_seconds=1, tracker=provider.tracker), session_dir=tmp_path / "s")
    assert session.execution_status == "error"
    assert roam_exit_code(session) != 0
    assert not (tmp_path / "s" / "report.md").exists()
    assert not provider.calls


def _action(**kw):
    return json.dumps(kw)


def test_roam_skips_an_unavailable_control_and_finishes_verified(tmp_path):
    from argus.gui.app import ArgusAPI

    class EditOnly(FakeAdapter):
        def observe(self, include_screenshot=True):
            obs = super().observe(include_screenshot)
            for el in obs.elements:
                el.supported_actions = ("type",) if el.control_type == "Edit" else ()
            return obs

    provider = FakeProvider([
        _action(action="click", element_id=1),
        _action(action="type", element_id=1, text="sample"),
    ])
    target = EditOnly()
    folder = tmp_path / ".argus/roam/20261223-121212-aabbccdd"
    session = roam("editor.exe", provider, target, Budget(max_tokens=241, tracker=provider.tracker),
                   folder, project_dir=tmp_path)
    assert target._action_count == 1
    assert target.app.text_content == "sample"
    assert "actions: type" in provider.calls[0]["user"]
    assert "skipped" in provider.calls[1]["user"].lower()
    assert session.execution_status == "pass"
    assert session.actions[0]["skipped"] is True
    assert "**Actions taken:** 1" in (folder / "report.md").read_text(encoding="utf-8")
    api = ArgusAPI(tmp_path)
    assert api.evidence(session.ates_run_id)["verified"]
    row = api.recent_runs()[0]
    assert row["actions"] == 1 and row["skipped"] == 1
    assert [s["status"] for s in api.run_details(row["id"])["steps"]] == ["skipped", "done"]


def test_roam_stops_before_sharing_a_file_dialog(tmp_path):
    from argus.adapters.base import ProtectedDialogError

    class Picker(FakeAdapter):
        def observe(self, include_screenshot=True):
            raise ProtectedDialogError("stopped for privacy at a Windows file dialog")

        def close(self):
            self.closed = True

    provider = FakeProvider([])
    adapter = Picker()
    folder = tmp_path / "session"
    session = roam("app.exe", provider, adapter, Budget(max_seconds=1), folder)
    assert adapter.closed
    assert not provider.calls and not session.actions and not session.findings
    assert session.execution_status == "cancelled"
    saved = json.loads((folder / "session.json").read_text(encoding="utf-8"))
    assert saved["ates_run_id"] == session.ates_run_id
    assert saved["execution_status"] == "cancelled"
    assert "privacy" in saved["stopped_reason"]


def test_roam_explores_and_reports_model_bug(tmp_path):
    provider = FakeProvider([
        _action(action="click", element_id=2, why="open File menu"),
        _action(action="report_bug", title="Save is greyed out", severity="medium",
                expected="Save enabled after typing", actual="Save disabled", why="looks wrong"),
        _action(action="type", text="x" * 50, element_id=1, why="long input edge case"),
    ])
    budget = Budget(max_tokens=120 * 3 + 1, tracker=provider.tracker)
    session_dir = tmp_path / "session"
    session = roam(
        target="fake.exe",
        provider=provider,
        adapter=FakeAdapter(),
        budget=budget,
        session_dir=session_dir,
    )

    assert len(session.findings) == 1
    finding = session.findings[0]
    assert finding.title == "Save is greyed out"
    assert finding.source == "model"
    assert len(session.actions) == 2  # click + type (report_bug is not an app action)
    assert session.tokens["total_tokens"] > 0

    report = (session_dir / "report.md").read_text()
    assert "Save is greyed out" in report
    assert "fake.exe" in report
    assert "## Session journal" in report
    assert (session_dir / "session.json").exists()
    regressions = list(session_dir.glob("regression-*.test.yaml"))
    assert len(regressions) == 1
    assert "process_running" in regressions[0].read_text()


def test_roam_detects_crash(tmp_path):
    provider = FakeProvider([
        _action(action="click", element_id=2, why="poke"),
        _action(action="click", element_id=1, why="poke again"),
    ])
    budget = Budget(max_seconds=30, tracker=provider.tracker)
    session = roam(
        target="fake.exe",
        provider=provider,
        adapter=FakeAdapter(crash_after=1),  # crashes after first action
        budget=budget,
        session_dir=tmp_path / "s",
    )
    assert session.stopped_reason == "target crashed"
    assert any(f.source == "crash" for f in session.findings)
    crash = next(f for f in session.findings if f.source == "crash")
    assert crash.severity == "high"


def test_roam_detects_error_dialog(tmp_path):
    adapter = FakeAdapter()
    adapter.app.dialogs = ["Error: could not save file"]
    provider = FakeProvider([_action(action="wait", seconds=0.01)])
    budget = Budget(max_tokens=121, tracker=provider.tracker)
    session = roam(
        target="fake.exe", provider=provider, adapter=adapter,
        budget=budget, session_dir=tmp_path / "s",
    )
    assert any(f.source == "dialog" for f in session.findings)


def test_roam_respects_stop_flag(tmp_path):
    provider = FakeProvider([_action(action="wait", seconds=0.01)] * 100)
    budget = Budget(max_seconds=60, tracker=provider.tracker)
    session = roam(
        target="fake.exe", provider=provider, adapter=FakeAdapter(),
        budget=budget, session_dir=tmp_path / "s",
        stop_flag=lambda: True,
    )
    assert session.stopped_reason == "stopped by user"
    assert session.actions == []


def test_roam_text_only_model_never_gets_images(tmp_path):
    provider = FakeProvider([_action(action="wait", seconds=0.01)] * 3, vision=False)
    budget = Budget(max_tokens=121 * 2, tracker=provider.tracker)
    roam(
        target="fake.exe", provider=provider, adapter=FakeAdapter(),
        budget=budget, session_dir=tmp_path / "s",
    )
    assert provider.calls, "model should have been consulted"
    assert all(c["images"] is None for c in provider.calls)
