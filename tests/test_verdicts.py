"""A pass needs proof: how plain-language steps are classified, and what a run does about it."""

from __future__ import annotations

import json
import sys
import xml.etree.ElementTree as ET
from types import SimpleNamespace

import pytest

from argus.adapters import create_adapter
from argus.adapters.base import Observation
from argus.ates.reports import render_reports
from argus.config import init_project, load_config
from argus.engine.results import load_runs
from argus.engine.runner import run_test
from argus.engine.spec import parse_spec
from argus.engine.verdicts import check_policy, count_verdicts, default_policy, unproven_note
from tests.conftest import FakeAdapter, FakeProvider

DONE = json.dumps({"action": "done", "success": True, "note": "the total is 500 dollars"})
TYPE_HELLO = json.dumps({"action": "type", "text": "hello", "element_id": 1})

# The false pass this module exists for: the program prints "hello", and nothing
# but the model's word says anything about an invoice.
ECHO = "cmd.exe /d /c echo" if sys.platform == "win32" else "/bin/echo"
UNCHECKED = f"""\
name: invoice total
target: {{adapter: cli, launch: {ECHO} hello}}
steps:
  - "Check that the program reports the invoice total as 500 dollars"
"""


def spec(*steps: str, setup: str = "", teardown: str = "", extra: str = ""):
    body = "\n".join(f"  - {step}" for step in steps)
    return parse_spec(
        f"name: t\ntarget: {{adapter: desktop-gui, launch: fake.exe}}\n{extra}\n"
        f"setup: [{setup}]\nteardown: [{teardown}]\nsteps:\n{body}\n"
    )


def verdicts(result):
    return [step.verdict for step in result.steps]


def test_unchecked_step_does_not_pass_a_strict_run(tmp_path):
    result = run_test(parse_spec(UNCHECKED), FakeProvider([DONE]), create_adapter("cli"),
                      project_dir=tmp_path, verdict_policy="strict")

    assert (result.status, result.exit_code) == ("error", 2)
    assert result.error.startswith("unproven: 1 of 1 plain-language steps unproven")
    assert verdicts(result) == ["unproven"]
    # The evidence agrees, so nothing that reads it can show this run as passed.
    assert result.ates_effective_status == "error"
    runs = tmp_path / ".argus" / "runs"
    [evidence] = runs.glob("*/evidence.jsonl")
    render_reports(evidence.parent)
    suite = ET.parse(evidence.parent / "reports" / "junit.xml").getroot()
    assert suite.get("errors") == "1"


def test_unchecked_step_is_counted_by_a_reporting_run(tmp_path):
    result = run_test(parse_spec(UNCHECKED), FakeProvider([DONE]), create_adapter("cli"),
                      project_dir=tmp_path, verdict_policy="report")

    assert (result.status, result.exit_code) == ("pass", 0)
    assert result.unproven == 1
    run_dir = result.save(tmp_path).parent
    report = (run_dir / "report.md").read_text(encoding="utf-8")
    assert "0 proven · 1 unproven" in report and "only the model says it worked" in report
    [saved] = load_runs(tmp_path)
    assert saved["steps"][0]["verdict"] == "unproven"
    assert saved["verdict_policy"] == "report"


def test_a_check_directly_after_the_sentence_proves_it():
    result = run_test(spec('"Type hello"', "assert: {text_visible: hello}"),
                      FakeProvider([TYPE_HELLO, DONE]), FakeAdapter(), verdict_policy="strict")
    assert result.status == "pass"
    assert verdicts(result) == ["proven", None]


def test_a_check_proves_only_the_sentence_right_before_it():
    result = run_test(
        spec('"Open the File menu"', '"Type hello"', "assert: {text_visible: hello}",
             "assert: {process_running: true}"),
        FakeProvider([DONE, TYPE_HELLO, DONE]), FakeAdapter(), verdict_policy="strict")
    assert verdicts(result) == ["unproven", "proven", None, None]
    assert result.status == "error"


@pytest.mark.parametrize("checks, verdict", [
    (["{process_running: true}"], "unproven"),
    (["{window_title_contains: echo}"], "unproven"),
    (["{process_running: true}", "{page_title_contains: cli}"], "unproven"),
    (["{process_running: true}", "{stdout_contains: hello}"], "proven"),
    (["{exit_code_is: 0}"], "proven"),
])
def test_a_check_that_holds_for_every_command_proves_nothing(tmp_path, checks, verdict):
    asserts = "".join(f"  - assert: {check}\n" for check in checks)
    result = run_test(parse_spec(UNCHECKED + asserts), FakeProvider([DONE]), create_adapter("cli"),
                      project_dir=tmp_path, verdict_policy="report")
    assert result.status == "pass"
    assert result.steps[0].verdict == verdict


@pytest.mark.parametrize("name", ["cli", "terminal", "shell"])
@pytest.mark.parametrize("check, status", [
    ("{process_running: true}", "error"), ("{text_visible: save-report}", "fail"),
])
def test_the_command_line_rules_hold_under_every_name_of_the_adapter(tmp_path, name, check, status):
    class Terminal(FakeAdapter):  # an environment keeps the name the test file uses
        type_name = name

        def observe(self, include_screenshot=True):
            return Observation(window_title="cli: save-report", stdout="", stderr="", exit_code=1)

    result = run_test(parse_spec(f"name: t\ntarget: {{adapter: {name}, launch: save-report}}\n"
                                 f'steps:\n  - "Save the report"\n  - assert: {check}\n'),
                      FakeProvider([DONE]), Terminal(), project_dir=tmp_path, verdict_policy="strict")
    assert result.status == status


def test_a_failed_check_fails_the_run_and_the_sentence_it_belongs_to():
    result = run_test(spec('"Type hello"', "assert: {text_visible: goodbye}"),
                      FakeProvider([TYPE_HELLO, DONE]), FakeAdapter(), verdict_policy="strict")
    assert (result.status, result.exit_code) == ("fail", 1)
    assert verdicts(result) == ["failed", None]


def test_the_models_own_failure_still_fails():
    gives_up = json.dumps({"action": "done", "success": False, "note": "no such menu"})
    result = run_test(spec('"Open the Edit menu"', '"Paste"'), FakeProvider([gives_up]),
                      FakeAdapter(), verdict_policy="report")
    assert result.status == "fail"
    assert verdicts(result) == ["failed", None]  # the second sentence never ran


@pytest.mark.parametrize("claimed, status", [
    (True, "pass"), ("true", "pass"), ("false", "fail"), ("no", "fail"), (1, "fail"), (None, "fail"),
])
def test_only_a_true_success_flag_counts_as_success(claimed, status):
    reply = json.dumps({"action": "done", "success": claimed})
    result = run_test(spec('"Type hello"'), FakeProvider([reply]), FakeAdapter())
    assert result.steps[0].status == status


def test_setup_and_teardown_sentences_need_proof_too_but_closing_does_not():
    result = run_test(
        spec("assert: {process_running: true}", setup='"Sign in"', teardown='"Delete the draft", close'),
        FakeProvider([DONE, DONE]), FakeAdapter(), verdict_policy="strict")
    # The check that opens ``steps`` comes directly after the last setup sentence.
    assert verdicts(result) == ["proven", None, "unproven", None]
    assert result.status == "error"


def test_a_run_of_checks_alone_passes_strictly_without_a_model():
    provider = FakeProvider([])
    result = run_test(spec("assert: {process_running: true}"), provider, FakeAdapter(),
                      verdict_policy="strict")
    assert result.status == "pass"
    assert result.verdicts == {} and provider.calls == []


def test_older_runs_have_no_verdicts_to_count():
    assert count_verdicts([{"kind": "step", "status": "pass"}]) == {}
    assert unproven_note({}) == ""


# ---------------------------------------------------------------- policy ----


def write_config(tmp_path, text):
    (tmp_path / ".argus").mkdir()
    (tmp_path / ".argus" / "config.yaml").write_text(text, encoding="utf-8")


def test_new_projects_choose_strict_and_older_ones_have_not_chosen(tmp_path):
    old, new = tmp_path / "old", tmp_path / "new"
    old.mkdir()
    new.mkdir()
    write_config(old, "provider: ollama\n")
    init_project(new)
    assert load_config(old).verdict_policy is None
    assert load_config(new).verdict_policy == "strict"


@pytest.mark.parametrize("version, policy", [
    ("0.1.8", "report"), ("0.1.10", "report"), ("0.1.9.dev3+g1234567", "report"),
    ("0+unknown", "report"), ("0.2.0", "strict"), ("0.2.0.dev1", "strict"), ("0.10.0", "strict"),
    ("1.0.0", "strict"),
])
def test_a_project_that_has_not_chosen_turns_strict_with_the_next_minor_version(version, policy):
    assert default_policy(version) == policy


@pytest.mark.parametrize("version, chosen, status, warned", [
    ("0.1.9", None, "pass", True),
    ("0.1.9", "report", "pass", False),
    ("0.2.0", None, "error", False),
    ("0.2.0", "report", "pass", False),
])
def test_the_warning_says_when_strict_starts_and_how_to_choose(
        monkeypatch, version, chosen, status, warned):
    monkeypatch.setattr("argus.engine.runner_impl.__version__", version)
    result = run_test(spec('"Type hello"'), FakeProvider([DONE]), FakeAdapter(), verdict_policy=chosen)
    assert result.status == status
    assert ("From Argus 0.2.0, a run like this will not pass" in result.pass_warning) == warned
    assert ("Set verdicts.policy in .argus/config.yaml to strict" in result.pass_warning) == warned
    if status == "pass":
        assert result.pass_warning.startswith("1 of 1 plain-language steps unproven")


@pytest.mark.parametrize("text", [
    "verdicts: {policy: lenient}", "verdicts: {policy: }", "verdicts: strict", "verdicts: [strict]",
    "verdicts: {plicy: strict}", "verdicts: {policy: strict, extra: 1}",
])
def test_an_unclear_policy_is_refused(tmp_path, text):
    write_config(tmp_path, text)
    with pytest.raises(ValueError, match="verdicts"):
        load_config(tmp_path)


def test_run_test_refuses_an_unknown_policy():
    with pytest.raises(ValueError, match="verdicts.policy"):
        run_test(spec('"Type hello"'), FakeProvider([]), FakeAdapter(), verdict_policy="off")
    assert check_policy(" Strict ") == "strict"


def test_the_example_test_of_a_new_project_can_be_proven(tmp_path):
    from argus.engine.spec import discover_tests, load_spec
    from argus.engine.verdicts import checks_after, is_model_step

    init_project(tmp_path)
    [path] = discover_tests(tmp_path)
    steps = load_spec(path).steps
    assert all(checks_after(steps, i) for i, step in enumerate(steps) if is_model_step(step))


# ----------------------------------------------------------- what people see ----


@pytest.fixture
def cli_project(tmp_path, monkeypatch):
    pytest.importorskip("rich")
    from click.testing import CliRunner

    import argus.cli as cli

    def run(policy, *args):
        if not (tmp_path / ".argus").exists():
            choice = f"verdicts: {{policy: {policy}}}\n" if policy else ""
            write_config(tmp_path, choice + "knowledge: {enabled: false}\n")
            (tmp_path / ".argus" / "total.test.yaml").write_text(UNCHECKED, encoding="utf-8")
        monkeypatch.chdir(tmp_path)
        monkeypatch.setattr("argus.config.create_provider", lambda *a, **k: FakeProvider([DONE]))
        result = CliRunner().invoke(cli.main, list(args))
        return SimpleNamespace(code=result.exit_code, text=" ".join(result.output.split()))

    return run


def test_command_line_shows_the_unproven_step_and_exits_2(cli_project):
    result = cli_project("strict", "run")
    assert result.code == 2
    assert "unproven: 1 of 1 plain-language steps unproven" in result.text
    assert "0 proven · 1 unproven" in result.text


def test_watch_says_why_a_run_ended_as_an_error(cli_project, tmp_path, monkeypatch, capsys):
    import argus.cli as cli

    cli_project("strict", "--version")
    monkeypatch.chdir(tmp_path)
    cli._run_all(None, load_config(), None, None)
    assert "unproven: 1 of 1 plain-language steps unproven" in " ".join(capsys.readouterr().out.split())


def test_command_line_names_a_setting_it_cannot_use(cli_project):
    result = cli_project("lenient", "run")
    assert result.code == 2
    assert "verdicts.policy must be one of strict, report, got: 'lenient'" in result.text


def test_command_line_warns_beside_a_reported_pass(cli_project):
    result = cli_project("report", "run")
    assert result.code == 0
    assert "passed, but 1 of 1 plain-language steps unproven" in result.text


def test_command_line_warns_a_project_that_has_not_chosen(cli_project, monkeypatch):
    monkeypatch.setattr("argus.engine.runner_impl.__version__", "0.1.9")
    result = cli_project(None, "run")
    assert result.code == 0
    assert "From Argus 0.2.0, a run like this will not pass" in result.text


def test_desktop_app_notes_a_pass_with_unproven_steps():
    pytest.importorskip("argus.gui.app")
    from argus.gui.app import _run_notes

    steps = [{"status": "pass", "verdict": "unproven"}, {"status": "pass", "verdict": "proven"}]
    notes = _run_notes({"status": "pass", "steps": steps})
    assert any(note.startswith("1 of 2 plain-language steps unproven") for note in notes)
    assert any("From Argus 0.2.0" in note for note in notes)
    # A strict run already says it in its error.
    assert len(_run_notes({"status": "error", "error": "unproven: …", "steps": steps})) == 2


def test_dashboard_lists_unproven_steps(tmp_path):
    pytest.importorskip("flask")
    from argus.serve.app import create_app

    result = run_test(parse_spec(UNCHECKED), FakeProvider([DONE]), create_adapter("cli"),
                      project_dir=tmp_path)
    result.save(tmp_path)
    app = create_app(load_config(tmp_path), access_token="t" * 43)
    client = app.test_client()
    client.get("/?token=" + "t" * 43)
    page = client.get("/").get_data(as_text=True)
    assert "<th>Unproven</th>" in page and "<td>1</td>" in page
