//! The steps of a test: sentences that a model carries out, and checks.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use argus_adapters::{Abilities, Ability, Adapter, AdapterError, Observation};
use argus_ates::{AttemptEnd, CheckResult, EvidenceError, NoPicture, Recorder, Seen, Shows};
use argus_core::actions::{Action, ActionError, Scope};
use argus_core::python::strip;
use argus_core::spec::Check;
use argus_core::stop::Stop;
use argus_core::tokens::{Budget, Tracker};
use argus_core::yaml;
use argus_providers::Question;
use serde_json::Value;

use crate::checks::{Answer, Outcome};
use crate::clock::Clock;
use crate::follow::Follower;
use crate::model::{Model, STOPPED};
use crate::recording::{Recorded, Replay, Taken};
use crate::replay::{self, Replayed};
use crate::result::{REPLAYED, Status, StepResult};
use crate::{checks, prompt, reply};

/// So many actions may one sentence take.
const ACTIONS: usize = 10;
/// How long an application gets to react to an action.
pub(crate) const REACTS: Duration = Duration::from_millis(400);

/// Why a run can't go on.
#[derive(Debug)]
pub(crate) enum Trouble {
    Adapter(AdapterError),
    Evidence(EvidenceError),
    /// An action went wrong, and nobody knows what it changed.
    Uncertain,
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Adapter(error) => error.fmt(f),
            Self::Evidence(error) => error.fmt(f),
            Self::Uncertain => f.write_str(
                "an action went wrong, and nobody knows what it changed, so nothing more was done",
            ),
        }
    }
}

impl From<AdapterError> for Trouble {
    fn from(error: AdapterError) -> Self {
        Self::Adapter(error)
    }
}

impl From<EvidenceError> for Trouble {
    fn from(error: EvidenceError) -> Self {
        Self::Evidence(error)
    }
}

/// What every step needs of its run.
pub(crate) struct Watch<'a> {
    /// Folder of the project. Checks may look at its files.
    pub(crate) project: &'a Path,
    pub(crate) clock: &'a dyn Clock,
    pub(crate) stop: &'a Stop,
    pub(crate) limit: &'a dyn Limit,
    pub(crate) recorder: Recorder,
    /// See [`Trouble::Uncertain`].
    pub(crate) is_uncertain: bool,
    /// The model wanted more than the test allows.
    pub(crate) is_out_of_scope: bool,
    /// The model wanted something that can't be done, or that it may not do.
    pub(crate) has_refused: bool,
    pub(crate) follower: Option<&'a mut dyn Follower>,
    /// The application as somebody has looked at it since, for a picture of a finding.
    pub(crate) newer: Option<Observation>,
    /// The checks of a step that has begun. They are evaluated once on its first look (VER-10).
    pub(crate) awaited: Option<Vec<&'a Check>>,
    /// They all held then, so they don't show that the step did anything.
    pub(crate) was_true: bool,
    /// What was done in this step, for its recording.
    pub(crate) taken: Taken,
    /// What came of the checks after a step that was done again. They decided whether the model
    /// is needed. A message can be gone since, so nobody looks for it twice.
    pub(crate) decided: BTreeMap<usize, Outcome>,
    /// What the person should hear that isn't part of a step.
    pub(crate) warnings: Vec<String>,
}

/// Says why a run has to end, if it has to.
pub trait Limit: fmt::Debug {
    /// The reason, or `None` while it may go on.
    fn reason(&self) -> Option<String>;

    /// The limits in a few words.
    fn describe(&self) -> String;
}

/// The limits of a run in time and tokens.
#[derive(Debug)]
pub struct BudgetLimit {
    /// The limits. Its clock has started.
    pub budget: Budget,
    /// What counts the tokens of the model.
    pub tracker: Arc<Tracker>,
}

impl Limit for BudgetLimit {
    fn reason(&self) -> Option<String> {
        self.budget.exhausted(self.tracker.usage())
    }

    fn describe(&self) -> String {
        self.budget.describe()
    }
}

impl Watch<'_> {
    /// Why the run has to end, or `None` while it may go on.
    pub(crate) fn is_over(&self) -> Option<String> {
        if self.stop.is_stopped() {
            return Some(STOPPED.to_owned());
        }
        self.limit.reason()
    }

    pub(crate) fn pause(&self, time: Duration) {
        self.clock.sleep(time, self.stop);
    }

    /// Look at the application, and record that.
    pub(crate) fn look(
        &mut self,
        adapter: &mut dyn Adapter,
        with_picture: bool,
    ) -> Result<Observation, Trouble> {
        if self.is_uncertain {
            return Err(Trouble::Uncertain);
        }
        let seen = adapter.observe(with_picture)?;
        let name = self.recorder.seen(&Seen {
            alive: seen.alive,
            elements: seen.elements.len(),
            dialogs: seen.dialogs.len(),
            error: seen.error.as_ref().is_some_and(|error| !error.is_empty()),
            stdout: seen.stdout.is_some(),
            stderr: seen.stderr.is_some(),
            address: seen.address.is_some(),
            picture: seen.picture.is_some(),
        })?;
        if let Some(follower) = &mut self.follower
            && follower.wants_picture()
            && let Some(picture) = adapter.live_picture()
        {
            follower.sees(&picture, &name);
        }
        Ok(seen)
    }

    /// Whether somebody still has to look what the checks of the step say before it.
    pub(crate) fn awaits(&self) -> bool {
        self.awaited
            .as_ref()
            .is_some_and(|checks| !checks.is_empty())
    }

    /// Evaluate the checks of the step on its first look.
    pub(crate) fn look_ahead(&mut self, seen: &Observation, adapter: &str) {
        if let Some(checks) = self.awaited.take() {
            self.was_true = seen.alive && checks::hold_on(&checks, seen, adapter, self.project);
        }
    }

    /// Look once more after a failure, because a picture can show what went wrong.
    fn look_after_failure(&mut self, adapter: &mut dyn Adapter) -> Result<(), Trouble> {
        match self.look(adapter, true) {
            Err(Trouble::Evidence(error)) => Err(error.into()),
            Err(_) => Ok(self
                .recorder
                .no_picture(NoPicture::NotSeen, Shows::Failure)?),
            Ok(seen) => self.keep(seen.picture.as_deref(), Shows::Failure),
        }
    }

    pub(crate) fn keep(&mut self, picture: Option<&[u8]>, of: Shows<'_>) -> Result<(), Trouble> {
        let kept = match picture {
            Some(picture) => self.recorder.picture(picture, of),
            None => self.recorder.no_picture(NoPicture::NotShown, of),
        };
        Ok(kept?)
    }
}

/// Evaluate a check.
pub(crate) fn check(
    check: &Check,
    index: usize,
    adapter: &mut dyn Adapter,
    watch: &mut Watch<'_>,
) -> Result<StepResult, Trouble> {
    watch.recorder.begin(index)?;
    let outcome = match watch.decided.remove(&index) {
        Some(outcome) => outcome,
        None => checks::wait_for(check, adapter, watch)?,
    };
    let mut result = StepResult::new(index, "assert", check.to_string());
    result.expected = Some(check.to_string());
    let mut actual = outcome.actual;
    let recorded = if let Some(reason) = outcome.interrupted {
        // Nobody waited long enough, so it decided nothing.
        result.status = Status::Error;
        result.note = Some(format!("check not finished: {reason}"));
        CheckResult::Error
    } else if outcome.answer == Answer::Holds {
        result.status = Status::Pass;
        CheckResult::Passed
    } else if outcome.answer == Answer::CannotTell {
        result.status = Status::Error;
        result.note = Some("Argus can't see enough to decide this check".to_owned());
        CheckResult::Error
    } else {
        result.status = Status::Fail;
        let waited = outcome.waited.as_secs_f64();
        if waited >= 0.1 {
            actual += &format!(" (waited {waited:.1}s)");
        }
        CheckResult::Failed
    };
    result.actual = Some(actual);
    if recorded != CheckResult::Passed {
        watch.keep(outcome.picture.as_deref(), Shows::Failure)?;
    }
    watch.recorder.checked(check, recorded)?;
    watch.recorder.end(result.status.as_end())?;
    Ok(result)
}

/// Who carries out the sentences.
#[derive(Debug)]
pub(crate) struct Actor<'a> {
    pub(crate) model: &'a dyn Model,
    pub(crate) scope: &'a Scope,
    /// Whether the model sees pictures. `None` if nobody has asked it yet.
    pub(crate) sees: Option<bool>,
}

/// A sentence of a test.
#[derive(Debug)]
pub(crate) struct Sentence<'a> {
    pub(crate) text: &'a str,
    pub(crate) kind: &'a str,
    pub(crate) index: usize,
    pub(crate) retries: i64,
    /// What was done the last time.
    pub(crate) recorded: Option<Vec<Recorded>>,
    pub(crate) replay: Replay,
    /// The checks that prove it. They are the next lines.
    pub(crate) checks: Vec<&'a Check>,
    /// All that the test itself says.
    pub(crate) given: String,
}

/// Carry out a sentence, as it is recorded or with the model, and try it again if it doesn't
/// work.
pub(crate) fn sentence<'a>(
    sentence: &Sentence<'a>,
    actor: &mut Actor<'_>,
    adapter: &mut dyn Adapter,
    watch: &mut Watch<'a>,
) -> Result<StepResult, Trouble> {
    watch.awaited = Some(sentence.checks.clone());
    watch.was_true = false;
    let mut result = carry_out(sentence, actor, adapter, watch)?;
    result.was_true = watch.was_true;
    Ok(result)
}

fn carry_out(
    sentence: &Sentence<'_>,
    actor: &mut Actor<'_>,
    adapter: &mut dyn Adapter,
    watch: &mut Watch<'_>,
) -> Result<StepResult, Trouble> {
    let Sentence { text, index, .. } = *sentence;
    watch.recorder.begin(index)?;
    watch.taken = Taken::new(sentence.given.clone());
    // What cleans up may go on when the time or the tokens are used up, as it may begin then.
    let has_limit = sentence.kind != "teardown";
    let mut attempts = 1_u32;
    let mut before = StepResult::new(index, sentence.kind, text.to_owned());
    if sentence.recorded.is_some() || sentence.replay == Replay::Only {
        sentence.replay(has_limit, &mut before, actor, adapter, watch)?;
        let attempt = watch.recorder.end(before.status.as_end())?;
        if before.status != Status::Fail {
            return Ok(before);
        }
        attempts += 1;
        watch
            .recorder
            .begin_again(index, &attempt, attempts.into())?;
    }
    let mut number = 1_u32;
    loop {
        let mut result = StepResult::new(index, sentence.kind, text.to_owned());
        result.unfit.clone_from(&before.unfit);
        // The model goes on from where the recording has led.
        result.actions = std::mem::take(&mut before.actions);
        actor.carry_out(text, has_limit, &mut result, adapter, watch)?;
        let attempt = watch.recorder.end(result.status.as_end())?;
        // It worked at last, or never.
        result.flaky = number > 1;
        let is_over = watch.stop.is_stopped() || (has_limit && watch.is_over().is_some());
        let is_last = i64::from(number) > sentence.retries || is_over;
        if result.status == Status::Pass || is_last {
            if let Some(why) = &result.unfit {
                let note = result.note.take().filter(|note| !note.is_empty());
                let note = note.map_or_else(String::new, |note| note + "; ");
                result.note = Some(format!("{note}the recording no longer fits: {why}"));
            }
            return Ok(result);
        }
        number += 1;
        attempts += 1;
        watch.taken.spoil("it worked only when it was tried again");
        watch
            .recorder
            .begin_again(index, &attempt, attempts.into())?;
    }
}

impl Sentence<'_> {
    /// Do it as it is recorded. It fails if that no longer works and the model may be asked.
    fn replay(
        &self,
        has_limit: bool,
        result: &mut StepResult,
        actor: &Actor<'_>,
        adapter: &mut dyn Adapter,
        watch: &mut Watch<'_>,
    ) -> Result<(), Trouble> {
        let Some(recorded) = &self.recorded else {
            result.status = Status::Error;
            let why = "there is no recording of this step, and no model may be asked";
            result.note = Some(why.to_owned());
            return Ok(());
        };
        let mut came = replay::replay(recorded, has_limit, result, actor, adapter, watch)?;
        // Without a model nothing else could be done, so there the checks come later.
        if self.replay == Replay::Auto && matches!(came, Replayed::Well) {
            match checks::come_true(&self.checks, adapter, watch)? {
                Ok(outcomes) => watch.decided.extend((self.index + 1..).zip(outcomes)),
                Err(why) => came = Replayed::Unfit(why),
            }
        }
        if let Replayed::Unfit(_) = came
            && has_limit
            && let Some(reason) = watch.is_over()
        {
            came = Replayed::Over(reason);
        }
        let problem = match came {
            Replayed::Well => {
                result.status = Status::Pass;
                result.replay = Some(REPLAYED);
                return Ok(());
            }
            Replayed::Unfit(why) if self.replay == Replay::Auto => {
                result.status = Status::Fail;
                result.unfit = Some(why);
                return Ok(());
            }
            Replayed::Unfit(why) => format!("the recording of this step no longer fits: {why}"),
            Replayed::Over(reason) => format!("step not finished: {reason}"),
        };
        result.status = Status::Error;
        result.note = Some(problem);
        watch.look_after_failure(adapter)
    }
}

/// What came of an action.
#[derive(Debug)]
pub(crate) enum Done {
    /// It was carried out. The note says what happened.
    Well(String),
    /// Nothing happened, because what it names can't be reached now.
    Missed(AdapterError),
    /// Nothing happened, because it can't be done here or isn't allowed.
    Refused(AdapterError),
    /// It went wrong.
    Failed(AdapterError),
}

/// What came of one question to the model.
enum Turn {
    /// The step is finished, or can't go on.
    Over(Status, String),
    /// An action was done, or refused. This goes into the next question.
    Next(String),
}

impl Actor<'_> {
    /// Find out what the model can do, before it is asked for the first time.
    pub(crate) fn meet_model(&mut self, watch: &mut Watch<'_>) -> Result<(), String> {
        if self.sees.is_some() {
            return Ok(());
        }
        let sees = self.model.sees(watch.stop);
        let sees = sees.map_err(|problem| format!("provider check failed: {problem}"))?;
        if !sees {
            watch.warnings.push(format!(
                "model '{}' is not multimodal \u{2014} vision-related testing is disabled; \
                 Argus will rely on the accessibility tree only.",
                self.model.name()
            ));
        }
        self.sees = Some(sees);
        Ok(())
    }

    fn carry_out(
        &mut self,
        goal: &str,
        has_limit: bool,
        result: &mut StepResult,
        adapter: &mut dyn Adapter,
        watch: &mut Watch<'_>,
    ) -> Result<(), Trouble> {
        if let Err(problem) = self.meet_model(watch) {
            result.status = Status::Error;
            result.note = Some(problem);
            return watch.look_after_failure(adapter);
        }
        for number in 0..ACTIONS {
            // Whoever started this step has just looked.
            if has_limit
                && number > 0
                && !watch.stop.is_stopped()
                && let Some(reason) = watch.limit.reason()
            {
                result.status = Status::Error;
                result.note = Some(format!("step not finished: {reason}"));
                return watch.look_after_failure(adapter);
            }
            match self.turn(goal, &result.actions, adapter, watch)? {
                Turn::Over(status, note) => {
                    result.status = status;
                    result.note = Some(note);
                    if status != Status::Pass {
                        watch.look_after_failure(adapter)?;
                    }
                    return Ok(());
                }
                Turn::Next(what) => result.actions.push(what),
            }
            watch.pause(REACTS);
        }
        result.status = Status::Fail;
        result.note = Some(format!("step not completed within {ACTIONS} actions"));
        watch.look_after_failure(adapter)
    }

    /// Look, ask the model and do what it says.
    fn turn(
        &self,
        goal: &str,
        history: &[String],
        adapter: &mut dyn Adapter,
        watch: &mut Watch<'_>,
    ) -> Result<Turn, Trouble> {
        let wrong = |note: String| Ok(Turn::Over(Status::Error, note));
        if watch.stop.is_stopped() {
            return wrong(STOPPED.to_owned());
        }
        let sees = self.sees == Some(true);
        let mut seen = watch.look(adapter, sees)?;
        watch.look_ahead(&seen, adapter.name());
        if !seen.alive {
            return wrong(
                seen.error
                    .unwrap_or_else(|| "target process exited".to_owned()),
            );
        }
        let abilities = self.abilities(adapter, seen.address.as_deref());
        let user = prompt::question(goal, history, &seen, &abilities);
        let pictures: Vec<Vec<u8>> = seen.picture.take().into_iter().filter(|_| sees).collect();
        let question = Question {
            system: prompt::SYSTEM,
            user: &user,
            pictures: &pictures,
        };
        let answer = match self.model.ask(&question, watch.stop) {
            Ok(answer) => answer,
            Err(problem) => return wrong(problem),
        };
        let answer = match reply::action_in(&answer) {
            Ok(action) => action,
            Err(problem) => return wrong(problem),
        };
        let text = |name: &str| {
            let value = answer.get(name)?;
            Some(yaml::Value::from(value).to_text())
        };
        let kind = text("action").unwrap_or_default();
        if kind == "done" {
            // Some models put the value in quotes.
            let success = text("success").unwrap_or_default();
            let status = if strip(&success).eq_ignore_ascii_case("true") {
                Status::Pass
            } else {
                Status::Fail
            };
            return Ok(Turn::Over(status, text("note").unwrap_or_default()));
        }
        match self.act(&answer, adapter, watch)? {
            Done::Well(note) => {
                watch.taken.add(&answer, &seen);
                Ok(Turn::Next(note + &why(&answer)))
            }
            Done::Failed(AdapterError::Stopped) => wrong(STOPPED.to_owned()),
            Done::Missed(error) | Done::Refused(error) | Done::Failed(error) => {
                Ok(Turn::Next(format!("{kind} FAILED: {error}")))
            }
        }
    }

    /// What can be done, with the limits of the test. The address is that of the page that is
    /// open.
    pub(crate) fn abilities(&self, adapter: &mut dyn Adapter, address: Option<&str>) -> Abilities {
        let mut abilities = adapter.abilities();
        let limits = abilities
            .actions
            .iter()
            .filter_map(|ability| match ability {
                Ability::Run => self.scope.about_commands(),
                Ability::Navigate => Some(self.scope.about_pages()),
                _ => None,
            });
        let limits: Vec<String> = limits.collect();
        abilities.notes.extend(limits);
        if address.is_some_and(|address| self.scope.check_address(address).is_err()) {
            let note = "This page is somewhere else. Only look at it, or leave it with navigate.";
            abilities.notes.push(note.to_owned());
        }
        abilities
    }

    /// Carry out an action. From the moment when it is committed, nobody knows what it
    /// changed until it is done.
    pub(crate) fn act(
        &self,
        answer: &Value,
        adapter: &mut dyn Adapter,
        watch: &mut Watch<'_>,
    ) -> Result<Done, Trouble> {
        let mut blocked = |error| {
            watch.is_out_of_scope |= matches!(error, ActionError::OutOfScope(_));
            AdapterError::Refused(format!("action blocked: {error}"))
        };
        let allowed = Action::from_model(answer)
            .and_then(|action| self.scope.check(&action).map(|()| action))
            .map_err(&mut blocked)
            .and_then(|action| adapter.check(&action).map(|()| action))
            .and_then(|action| {
                // A link may have led anywhere since the last look.
                if let Some(address) = adapter.address()? {
                    let checked = self.scope.check_on_page(&action, &address);
                    checked.map_err(&mut blocked)?;
                }
                Ok(action)
            });
        // A button that is covered or gone is a plan that no longer fits. It is no action.
        // To find out, the browser scrolls, and a page that isn't allowed would notice.
        if let Ok(action) = &allowed
            && let Err(error) = adapter.reach(action)
        {
            return Ok(match error {
                AdapterError::Stopped => Done::Failed(error),
                _ => Done::Missed(error),
            });
        }
        let allowed = allowed.and_then(|action| {
            for address in adapter.frames(&action)? {
                let checked = self.scope.check_on_page(&action, &address);
                checked.map_err(&mut blocked)?;
            }
            Ok(action)
        });
        let proposed = watch.recorder.proposed(answer)?;
        let action = match allowed {
            Ok(action) => action,
            Err(error) => {
                watch.has_refused = true;
                return Ok(Done::Refused(error));
            }
        };
        watch.recorder.committed(&proposed, &action)?;
        match adapter.act(&action, watch.stop) {
            Ok(note) => {
                watch.recorder.executed(&proposed)?;
                Ok(Done::Well(note))
            }
            Err(error) => {
                watch.is_uncertain = true;
                watch.recorder.unknown(&proposed)?;
                Ok(Done::Failed(error))
            }
        }
    }
}

/// Why the model wanted something, to put after a note.
pub(crate) fn why(answer: &Value) -> String {
    let why = answer.get("why").map(yaml::Value::from);
    let why = why.filter(yaml::Value::is_truthy);
    why.map_or_else(String::new, |why| format!(" \u{2014} {}", why.to_text()))
}

impl Status {
    fn as_end(self) -> AttemptEnd {
        match self {
            Self::Pass => AttemptEnd::Passed,
            Self::Fail => AttemptEnd::Failed,
            Self::Error | Self::Skipped => AttemptEnd::Error,
        }
    }
}
