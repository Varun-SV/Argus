"""Checks wait for the application, stop when nothing can change, and refuse to be empty."""

from __future__ import annotations

import pytest

from argus.adapters import create_adapter
from argus.adapters.base import Observation
from argus.engine.checks import evaluate, unusable_reason, wait_for_check
from argus.engine.runner import run_test
from argus.engine.spec import DEFAULT_WITHIN_S, AssertStep, SpecError, parse_spec
from argus.tokens import Budget
from tests.conftest import FakeAdapter, FakeProvider


class ScreenAt(FakeAdapter):
    """Shows whatever ``screen(seconds since the first look)`` returns."""

    def __init__(self, clock, screen):
        super().__init__()
        self.clock, self.screen, self.looks = clock, screen, []

    def observe(self, include_screenshot=True):
        self.looks.append((round(self.clock.now, 3), include_screenshot))
        shown = self.screen(self.clock.now)
        obs = shown if isinstance(shown, Observation) else Observation(window_title=shown)
        obs.screenshot_png = b"\x89PNG" if include_screenshot else None
        return obs


def ready_after(seconds):
    return lambda now: "Ready" if now >= seconds else "Loading"


READY = AssertStep("text_visible", "Ready")


def test_a_label_that_appears_after_a_second_passes(check_clock):
    outcome = wait_for_check(READY, ScreenAt(check_clock, ready_after(1.0)))
    assert outcome.ok and 1.0 <= outcome.waited_s < 1.6


def test_a_check_that_already_holds_looks_once(check_clock):
    adapter = ScreenAt(check_clock, ready_after(0))
    assert wait_for_check(READY, adapter).waited_s == 0
    assert adapter.looks == [(0.0, True)]


def test_a_label_that_never_appears_fails_at_the_limit(check_clock):
    adapter = ScreenAt(check_clock, ready_after(99))
    outcome = wait_for_check(READY, adapter)
    assert not outcome.ok
    assert outcome.waited_s == pytest.approx(DEFAULT_WITHIN_S) and DEFAULT_WITHIN_S == 5.0
    # The last look is the one the failure picture comes from.
    assert outcome.observation.screenshot_png
    assert [shot for _, shot in adapter.looks[1:-1]] == [False] * (len(adapter.looks) - 2)


def test_within_changes_the_limit(check_clock):
    slow = AssertStep("text_visible", "Ready", within=10)
    assert wait_for_check(slow, ScreenAt(check_clock, ready_after(8))).ok
    once = ScreenAt(check_clock, ready_after(99))
    assert not wait_for_check(AssertStep("text_visible", "Ready", within=0), once).ok
    assert len(once.looks) == 1


def test_a_finished_command_is_not_waited_for(check_clock):
    ended = Observation(window_title="cli", stdout="hello", exit_code=0)
    adapter = ScreenAt(check_clock, lambda now: Observation(**vars(ended)))
    outcome = wait_for_check(AssertStep("stdout_contains", "goodbye"), adapter)
    assert not outcome.ok and len(adapter.looks) == 2


def test_the_last_output_of_an_ending_command_still_counts(check_clock):
    texts = iter(["", "", "done"])
    adapter = ScreenAt(check_clock, lambda now: Observation(
        window_title="cli", stdout=next(texts), exit_code=0 if now else None))
    assert wait_for_check(AssertStep("stdout_contains", "done"), adapter).ok


def test_a_page_that_errors_while_loading_is_looked_at_again(check_clock):
    adapter = ScreenAt(check_clock, lambda now: (
        Observation(window_title="(page error)", process_alive=False) if now < 1 else "Ready"))
    assert wait_for_check(READY, adapter).ok


SLOW = """\
name: t
target: {adapter: desktop-gui, launch: fake.exe}
steps:
  - assert: {text_visible: Ready}
"""


def test_a_failed_check_says_what_it_last_saw_and_how_long_it_waited(check_clock):
    result = run_test(parse_spec(SLOW), FakeProvider([]), ScreenAt(check_clock, ready_after(2)))
    assert result.status == "pass" and 2 <= check_clock.now < 3

    check_clock.now = 0
    result = run_test(parse_spec(SLOW), FakeProvider([]), ScreenAt(check_clock, ready_after(99)))
    [step] = result.steps
    assert (result.status, step.expected) == ("fail", "text_visible: 'Ready'")
    assert step.actual == 'text not found in window "Loading" (waited 5.0s)'


def test_a_check_cut_off_by_the_budget_decides_nothing(check_clock):
    class StopsAtOneSecond(Budget):
        def exhausted(self):
            return "stopped by you" if check_clock.now >= 1 else None

    result = run_test(parse_spec(SLOW), FakeProvider([]), ScreenAt(check_clock, ready_after(99)),
                      StopsAtOneSecond())
    assert result.status == "error"
    assert result.steps[0].note == "check not finished: stopped by you"
    assert check_clock.now < 2


@pytest.mark.parametrize("ready_at, spent_at", [
    (0.5, 0.5),   # both during the same pause
    (0.5, 0.55),  # the condition holds first, but nobody looked before the end
    (4.99, 4.9),  # just before the check's own limit
])
def test_a_condition_seen_after_the_budget_ended_is_no_pass(check_clock, ready_at, spent_at):
    class EndsAt(Budget):
        def exhausted(self):
            return "stopped by you" if check_clock.now >= spent_at else None

    result = run_test(parse_spec(SLOW), FakeProvider([]),
                      ScreenAt(check_clock, ready_after(ready_at)), EndsAt())
    assert result.status == "error"
    assert result.steps[0].note == "check not finished: stopped by you"


def test_the_budget_can_end_during_the_look_itself(check_clock):
    class SlowScreen(ScreenAt):
        def observe(self, include_screenshot=True):
            check_clock.now += 1
            return super().observe(include_screenshot)

    class EndsAt(Budget):
        def exhausted(self):
            return "time budget reached (2s)" if check_clock.now >= 2 else None

    outcome = wait_for_check(READY, SlowScreen(check_clock, ready_after(2)), EndsAt())
    assert not outcome.ok and outcome.interrupted == "time budget reached (2s)"


def test_a_look_cut_off_by_the_budget_still_leaves_a_picture(check_clock):
    class SlowScreen(ScreenAt):
        def observe(self, include_screenshot=True):
            check_clock.now += 1
            return super().observe(include_screenshot)

    class EndsAt(Budget):
        def exhausted(self):
            return "stopped by you" if check_clock.now >= 2 else None

    adapter = SlowScreen(check_clock, ready_after(2))
    outcome = wait_for_check(READY, adapter, EndsAt())
    # The look that was cut off took no picture, so one more did. It sees the text, too
    # late to count.
    assert [shot for _, shot in adapter.looks] == [True, False, True]
    assert outcome.observation.screenshot_png and outcome.actual == "text found"
    assert not outcome.ok and outcome.interrupted == "stopped by you"


def test_a_target_that_is_gone_after_a_stop_keeps_the_last_look(check_clock):
    class ClosesAfterTwoLooks(ScreenAt):
        def observe(self, include_screenshot=True):
            if len(self.looks) == 2:
                raise RuntimeError("the window is gone")
            check_clock.now += 1
            return super().observe(include_screenshot)

    class EndsAt(Budget):
        def exhausted(self):
            return "stopped by you" if check_clock.now >= 2 else None

    outcome = wait_for_check(READY, ClosesAfterTwoLooks(check_clock, ready_after(99)), EndsAt())
    assert not outcome.ok and outcome.interrupted == "stopped by you"
    assert outcome.actual == 'text not found in window "Loading"'


def test_a_long_wait_looks_less_and_less_often(check_clock):
    adapter = ScreenAt(check_clock, ready_after(9999))
    outcome = wait_for_check(AssertStep("text_visible", "Ready", within=600), adapter)
    assert outcome.waited_s == pytest.approx(600)
    assert len(adapter.looks) < 400
    # Stop is noticed between two looks, so they never get far apart.
    times = [at for at, _ in adapter.looks]
    assert max(b - a for a, b in zip(times, times[1:])) < 2.01


# ----------------------------------------------------------- the test file ----


def one_check(text):
    return parse_spec(
        f"name: t\ntarget: {{adapter: cli, launch: x}}\nsteps:\n  - assert: {text}\n").steps[0]


def test_within_is_read_beside_the_check():
    step = one_check("{text_visible: Saved, within: 20}")
    assert (step.assertion, step.expected, step.within) == ("text_visible", "Saved", 20.0)
    assert step.describe() == "text_visible: 'Saved' (within 20s)"
    assert one_check("{text_visible: Saved}").within is None


@pytest.mark.parametrize("text", [
    "{text_visible: a, within: -1}", "{text_visible: a, within: soon}", "{text_visible: a, within: .nan}",
    "{text_visible: a, within: true}", "{text_visible: a, within: }", "{within: 5}",
    "{text_visible: a, url_contains: b, within: 5}", "{text_visible: a, within: 9999}",
])
def test_an_unclear_limit_is_refused(text):
    with pytest.raises(SpecError):
        one_check(text)


# ------------------------------------------------- checks that check nothing ----


def printed(stdout="", stderr=""):
    return Observation(window_title="cli: save-report --name Saved", stdout=stdout, stderr=stderr,
                       exit_code=0)


@pytest.mark.parametrize("adapter, obs, found", [
    ("cli", printed(), False),
    ("cli", printed(stdout="Saved 3 rows"), True),
    ("cli", printed(stderr="warning: saved"), True),
    ("desktop-gui", printed(), True),  # there the title belongs to the application
])
def test_text_in_the_command_itself_is_not_text_it_printed(adapter, obs, found):
    assert evaluate(AssertStep("text_visible", "Saved"), obs, adapter)[0] is found


@pytest.mark.parametrize("kind", ["text_visible", "stderr_contains"])
def test_argus_own_message_about_a_missing_program_is_not_its_output(tmp_path, kind):
    spec = parse_spec("name: t\ntarget: {adapter: cli, launch: no-such-tool-argus --version}\n"
                      f"steps:\n  - assert: {{{kind}: no-such-tool-argus}}\n")
    result = run_test(spec, FakeProvider([]), create_adapter("cli"), project_dir=tmp_path)
    assert result.status == "fail"
    assert "command not found: no-such-tool-argus" in result.steps[0].actual


@pytest.mark.parametrize("text", [
    "{text_visible: ''}", "{stdout_contains: ' '}", "{window_title_contains: }", "{text_visible: [a]}",
    "{element_exists: {}}", "{element_exists: {name: ''}}", "{element_exists: {nmae: Save}}",
    "{element_exists: {name: Save, enabled: true}}",
    "{process_running: 'false'}", "{process_running: }", "{exit_code_is: }", "{exit_code_is: 0.5}",
])
def test_a_check_that_cannot_decide_stops_the_test_before_launch(text):
    spec = parse_spec(f"name: t\ntarget: {{adapter: desktop-gui, launch: x}}\nsteps:\n  - assert: {text}\n")
    adapter = FakeAdapter()
    result = run_test(spec, FakeProvider([]), adapter)
    assert (result.status, result.exit_code) == ("error", 2)
    assert "step 1" in result.error
    assert adapter.launched_with is None


@pytest.mark.parametrize("text", [
    "{text_visible: 500}", "{text_visible: true}", "{exit_code_is: '0'}", "{exit_code_is: -1}",
    "{process_running: false}", "{element_exists: Save}", "{element_exists: {control_type: MenuItem}}",
])
def test_ordinary_values_stay_usable(text):
    assert unusable_reason(one_check(text), "fake") is None


@pytest.mark.parametrize("adapter, check, usable", [
    ("linux-gui", "{element_exists: Save}", False),
    ("desktop-gui", "{element_exists: Save}", True),
    ("browser", "{element_exists: button}", True),
    ("cli", "{element_exists: Save}", False),
    ("browser", "{stdout_contains: ok}", False),
    ("cli", "{stdout_contains: ok}", True),
    ("desktop-gui", "{url_contains: example}", False),
    ("browser", "{url_contains: example}", True),
    ("an-adapter-we-do-not-know", "{url_contains: example}", True),
])
def test_a_check_the_adapter_can_never_satisfy_is_named(adapter, check, usable):
    reason = unusable_reason(one_check(check), adapter)
    assert (reason is None) == usable
    assert usable or adapter in reason
