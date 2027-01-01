"""ATES reports say which plain-language steps a check confirmed (report format 2)."""

from __future__ import annotations

import hashlib
import json
import shutil
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

import pytest

from argus.adapters import create_adapter
from argus.adapters.base import Observation
from argus.ates import EventType, recover_revision_one, render_reports, verify_report_bundle
from argus.ates.reports import REPORT_RENDERER_ID, REPORT_RENDERER_ID_V1, ReportError, _json
from argus.ates.step_verdicts import _checks_are_reliable
from argus.engine.runner import run_test
from argus.engine.spec import parse_spec
from tests.ates_test_support import _finalized_package, _report_model
from tests.conftest import FakeAdapter, FakeProvider

DONE = json.dumps({"action": "done", "success": True, "note": "the total is 500 dollars"})
GIVES_UP = json.dumps({"action": "done", "success": False, "note": "no such menu"})
TYPE_HELLO = json.dumps({"action": "type", "text": "hello", "element_id": 1})
ECHO = "cmd.exe /d /c echo" if sys.platform == "win32" else "/bin/echo"
GOLDEN = Path(__file__).parent / "golden" / "ates" / "stores"
MEMBERS = ("report.json", "report.md", "report.html", "junit.xml", "report-manifest-0001.json")


@pytest.fixture(autouse=True)
def released_version(monkeypatch):
    """The reports read from the evidence which version made the checks."""
    monkeypatch.setattr("argus.engine.ates_runtime.__version__", "0.1.13")


def run(tmp_path, steps, *, adapter="desktop-gui", replies=(DONE,), setup="", teardown="",
        target=None, extra="", policy="report", launch="fake.exe", budget=None):
    body = "".join(f"  - {step}\n" for step in steps)
    spec = parse_spec(f"name: t\ntarget: {{adapter: {adapter}, launch: {launch}}}\n{extra}\n"
                      f"setup: [{setup}]\nteardown: [{teardown}]\nsteps:\n{body}")
    result = run_test(spec, FakeProvider(list(replies)), target or FakeAdapter(),
                      project_dir=tmp_path, verdict_policy=policy, budget=budget)
    [evidence] = (tmp_path / ".argus" / "runs").glob("*/evidence.jsonl")
    return result, evidence.parent


def cli_run(tmp_path, checks=()):
    return run(tmp_path, ['"Check that the program reports the invoice total as 500 dollars"',
                          *(f"assert: {check}" for check in checks)],
               adapter="cli", launch=f"{ECHO} hello", target=create_adapter("cli"))


def reported(run_dir):
    return [step["result"] for step in _report_model(run_dir)["step_verdicts"]["steps"]]


def junit(run_dir):
    suite = ET.parse(run_dir / "reports" / "junit.xml").getroot()
    return suite, {item.get("name"): item.get("value") for item in suite.iter("property")}


def test_a_pass_that_only_the_model_vouches_for_says_so_in_all_four_reports(tmp_path):
    result, run_dir = cli_run(tmp_path)
    assert result.status == "pass"

    model = _report_model(run_dir)
    assert model["report_version"] == "ates-report-v2"
    [entry] = model["step_verdicts"]["steps"]
    assert (entry["result"], entry["position"], entry["assertion_ids"]) == ("unproven", 1, [])
    assert entry["step_id"] == model["steps"][0]["step_id"]

    suite, properties = junit(run_dir)
    # The policy decides the outcome, so the build stays green and the text says why not to trust it.
    assert (suite.get("failures"), suite.get("errors")) == ("0", "0")
    assert (properties["ates.steps.proven"], properties["ates.steps.unproven"]) == ("0", "1")
    texts = [suite.findtext("testcase/system-out")]
    texts += [(run_dir / "reports" / name).read_text("utf-8") for name in ("report.md", "report.html")]
    for text in texts:
        assert "0 proven, 1 unproven" in text
        assert "only the AI model says that it worked" in text
    assert verify_report_bundle(run_dir).trust_state.value == "regenerated_verified"


def test_the_report_names_the_checks_that_confirm_a_step(tmp_path):
    _result, run_dir = cli_run(tmp_path, ["{exit_code_is: 0}", "{stdout_contains: hello}"])
    model = _report_model(run_dir)
    [entry] = model["step_verdicts"]["steps"]
    assert entry["result"] == "proven"
    assert entry["assertion_ids"] == [item["assertion_id"] for item in model["assertions"]]
    assert model["step_verdicts"]["note"] is None


class StoppedLater:
    """A budget that ends after it was asked a number of times."""

    def __init__(self, times):
        self.times = times

    def exhausted(self):
        self.times -= 1
        return "stopped by you" if self.times < 0 else None


CASES = {
    "two sentences, one check": dict(
        steps=['"Open the File menu"', '"Type hello"', "assert: {text_visible: hello}"],
        replies=[DONE, TYPE_HELLO, DONE]),
    "failing check": dict(steps=['"Type hello"', "assert: {text_visible: goodbye, within: 0}"],
                          replies=[TYPE_HELLO, DONE]),
    "one check holds, one fails": dict(
        steps=['"Type hello"', "assert: {text_visible: hello}", "assert: {dialog_open: x, within: 0}"],
        replies=[TYPE_HELLO, DONE]),
    "model gives up, the rest is skipped": dict(
        steps=['"Paste"', "assert: {process_running: true}", '"Save"'], replies=[GIVES_UP]),
    "goes on after a failure": dict(
        steps=['"Paste"', '"Save"', "assert: {process_running: true}"], replies=[GIVES_UP, DONE],
        extra="continue_on_failure: true"),
    "works on the second attempt": dict(
        steps=['"Paste"', "assert: {process_running: true}"], replies=[GIVES_UP, DONE], extra="retries: 1"),
    "fails on every attempt": dict(steps=['"Paste"'], replies=[GIVES_UP, GIVES_UP], extra="retries: 1"),
    "setup is confirmed by the first check": dict(
        steps=["assert: {process_running: true}"], setup='"Sign in"'),
    "only checks": dict(steps=["assert: {process_running: true}"]),
    "an answer that makes no sense": dict(steps=['"Paste"', '"Save"'], replies=["no idea"]),
    "stopped while a check waits": dict(
        steps=['"Paste"', "assert: {text_visible: goodbye}", '"Save"'], budget=2),
    "stopped before the check": dict(steps=['"Paste"', "assert: {text_visible: hello}"], budget=1),
}


@pytest.mark.parametrize("policy", ["report", "strict"])
@pytest.mark.parametrize("case", CASES)
def test_the_report_and_the_result_agree_on_every_step(tmp_path, monkeypatch, case, policy):
    monkeypatch.setattr("argus.engine.runner_impl.time.sleep", lambda seconds: None)
    options = dict(CASES[case])
    if "budget" in options:
        options["budget"] = StoppedLater(options["budget"])
    result, run_dir = run(tmp_path, policy=policy, **options)
    sentences = [step for step in result.steps if step.kind != "assert"]
    assert reported(run_dir) == [step.verdict or "not_run" for step in sentences]


@pytest.mark.parametrize("check, verdict", [
    ("{process_running: true}", "unproven"), ("{window_title_contains: echo}", "unproven"),
    ("{page_title_contains: cli}", "unproven"), ("{text_visible: hello}", "proven"),
    ("{exit_code_is: 0}", "proven"), ("{stdout_contains: hello}", "proven"),
])
def test_a_check_that_holds_for_every_command_proves_nothing_here_either(tmp_path, check, verdict):
    result, run_dir = cli_run(tmp_path, [check])
    assert result.steps[0].verdict == verdict
    assert reported(run_dir) == [verdict]


def test_a_capsule_command_line_is_held_to_the_same_rule(tmp_path):
    class Terminal(FakeAdapter):  # an environment keeps the name the test file uses
        type_name = "terminal"

        def observe(self, include_screenshot=True):
            return Observation(window_title="cli: save", stdout="", stderr="", exit_code=0)

    result, run_dir = run(tmp_path, ['"Save"', "assert: {process_running: true}"], adapter="terminal",
                          target=Terminal())
    assert _report_model(run_dir)["run"]["adapter_type"] == "custom-adapter"
    assert (result.steps[0].verdict, reported(run_dir)) == ("unproven", ["unproven"])


@pytest.mark.parametrize("name", ["web", "playwright", "desktop", "gui"])
def test_a_capsule_window_or_page_is_not_taken_for_a_command_line(tmp_path, name):
    class Other(FakeAdapter):
        type_name = name

    result, run_dir = run(tmp_path, ['"Save"', "assert: {process_running: true}"], adapter=name,
                          target=Other())
    assert _report_model(run_dir)["run"]["adapter_type"] == "custom-adapter"
    assert (result.steps[0].verdict, reported(run_dir)) == ("proven", ["proven"])


def test_closing_the_application_is_not_counted_as_unproven(tmp_path):
    result, run_dir = run(tmp_path, ["assert: {process_running: true}"],
                          teardown='"Delete the draft", close', replies=[DONE])
    # The evidence does not tell a teardown sentence from the built-in close.
    assert reported(run_dir) == ["not_classified", "not_classified"]
    assert [step.verdict for step in result.steps] == [None, "unproven", None]
    _suite, properties = junit(run_dir)
    assert (properties["ates.steps.unproven"], properties["ates.steps.not_classified"]) == ("0", "2")
    assert "such as closing the application" in (run_dir / "reports" / "report.md").read_text("utf-8")


def test_a_teardown_sentence_that_fails_is_reported_as_failed(tmp_path):
    _result, run_dir = run(tmp_path, ["assert: {process_running: true}"],
                           teardown='"Delete the draft"', replies=[GIVES_UP])
    assert reported(run_dir) == ["failed"]


def test_runs_without_plain_language_steps_say_nothing_about_them(tmp_path):
    _result, run_dir = run(tmp_path, ["assert: {process_running: true}"])
    suite, properties = junit(run_dir)
    assert suite.find("testcase/system-out") is None
    assert not [name for name in properties if name.startswith("ates.steps.")]
    assert "Plain-language" not in (run_dir / "reports" / "report.md").read_text("utf-8")


@pytest.mark.parametrize("version, reliable", [
    ("0.1.8", False), ("0.1.9", True), ("0.1.10", True), ("0.2.0", True), ("1.0.0", True),
    ("0.1.9.dev3+g1234567", False), ("0.1.9rc1", False), ("0.1.13.dev2+g1234567", True),
    ("0.1.9+local", True), ("0.1.9.post1", True), ("0+unknown", False), ("", False), (None, False),
])
def test_which_versions_made_checks_that_can_prove_a_command_line_step(version, reliable):
    assert _checks_are_reliable(version) is reliable


@pytest.mark.parametrize("check, verdict", [
    ("{text_visible: hello}", "unproven"), ("{exit_code_is: 0}", "proven")])
def test_checks_of_an_older_version_count_for_less(tmp_path, monkeypatch, check, verdict):
    monkeypatch.setattr("argus.engine.ates_runtime.__version__", "0.1.8")
    _result, run_dir = cli_run(tmp_path, [check])
    assert reported(run_dir) == [verdict]
    for name in ("report.md", "report.html"):
        assert "recorded by Argus 0.1.8 or earlier" in (run_dir / "reports" / name).read_text("utf-8")
    assert "recorded by Argus 0.1.8 or earlier" in junit(run_dir)[0].findtext("testcase/system-out")


def test_an_interrupted_step_is_not_reported_as_done(tmp_path):
    result, run_dir = run(tmp_path, ['"Type hello"', "assert: {text_visible: hello}"],
                          replies=[TYPE_HELLO, DONE])
    assert reported(run_dir) == ["proven"]
    # Keep the run only up to the moment the sentence was being carried out.
    lines = (run_dir / "evidence.jsonl").read_bytes().splitlines(keepends=True)
    end = next(i for i, line in enumerate(lines)
               if json.loads(line)["event_type"] == EventType.STEP_ATTEMPT_COMPLETED.value)
    (run_dir / "evidence.jsonl").write_bytes(b"".join(lines[:end]))
    for name in ("run.json", "audit.jsonl", "approvals.jsonl"):
        (run_dir / name).unlink(missing_ok=True)
    for name in ("manifests", "reports"):
        shutil.rmtree(run_dir / name)
    render_reports(run_dir)
    assert reported(run_dir) == ["not_run"]
    assert "the run ended before it was done" in (run_dir / "reports" / "report.md").read_text("utf-8")


# ------------------------------------------------------------ report formats ----


def members(run_dir):
    return {name: (run_dir / "reports" / name).read_bytes() for name in MEMBERS}


@pytest.fixture(params=["cli-pass", "cli-fail", "cli-launch-error"])
def stored_run(tmp_path, request):
    """A run with reports of format 1, as an earlier release wrote them."""
    shutil.copytree(GOLDEN / request.param / "project", tmp_path / "project")
    [run_dir] = (tmp_path / "project" / ".argus" / "runs").glob("RUN-*")
    return run_dir


def test_reports_of_an_earlier_release_still_verify(stored_run):
    before = members(stored_run)
    assert json.loads(before["report.json"])["report_version"] == "ates-report-v1"
    assert verify_report_bundle(stored_run).trust_state.value == "regenerated_verified"
    assert members(stored_run) == before
    # The same bytes come out again when the earlier format is asked for.
    render_reports(stored_run, renderer_id=REPORT_RENDERER_ID_V1)
    assert members(stored_run) == before


def test_argus_keeps_the_format_of_reports_that_exist(stored_run):
    before = members(stored_run)
    run_id = json.loads((stored_run / "run.json").read_text("utf-8"))["run_id"]
    recover_revision_one(stored_run.parents[2], run_id)
    assert members(stored_run) == before
    # Asking for reports makes them in the current format, from the same evidence.
    evidence = (stored_run / "evidence.jsonl").read_bytes()
    render_reports(stored_run)
    assert json.loads(members(stored_run)["report.json"])["renderer"]["id"] == REPORT_RENDERER_ID
    assert (stored_run / "evidence.jsonl").read_bytes() == evidence
    assert verify_report_bundle(stored_run).trust_state.value == "regenerated_verified"


def test_an_unknown_format_is_refused(tmp_path):
    root = _finalized_package(tmp_path).run_dir
    with pytest.raises(ReportError, match="unsupported report renderer"):
        render_reports(root, renderer_id="argus-ates-stdlib-renderer-v3")
    path = root / "reports" / "report-manifest-0001.json"
    manifest = json.loads(path.read_text("utf-8"))
    manifest["renderer"]["id"] = "argus-ates-stdlib-renderer-v3"
    path.write_bytes(_json(manifest))
    assert verify_report_bundle(root).error == "unsupported report renderer identity"


@pytest.mark.parametrize("renderer", [REPORT_RENDERER_ID, REPORT_RENDERER_ID_V1])
def test_a_report_that_calls_an_unproven_step_proven_does_not_verify(tmp_path, renderer):
    _result, run_dir = cli_run(tmp_path)
    reports = run_dir / "reports"
    changed = (reports / "report.json").read_bytes().replace(
        b'"result": "unproven"', b'"result": "proven"')
    (reports / "report.json").write_bytes(changed)
    manifest = json.loads((reports / "report-manifest-0001.json").read_text("utf-8"))
    manifest["renderer"]["id"] = renderer  # claiming the earlier format does not help either
    for item in manifest["members"]:
        if item["path"] == "reports/report.json":
            item["size_bytes"] = len(changed)
            item["sha256"] = "sha256:" + hashlib.sha256(changed).hexdigest()
    (reports / "report-manifest-0001.json").write_bytes(_json(manifest))
    assert verify_report_bundle(run_dir).error == "semantic regeneration differs for report.json"
