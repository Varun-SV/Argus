//! Whether the events of a run fit together, and how the run ended.
//!
//! The result in the evidence counts only if the events lead to it. So each of them has to
//! be possible at its place: nothing happens in an application that isn't open, an action is
//! done only after the rules allowed it, and a step is tried again only after it ended.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use crate::image_build::ImageBuild;
use crate::records::{
    Action, Attempt, AttemptStatus, Check, CheckResult, Evidence, Fields, File, Finding,
    Observation, Run, RunKind, Step, is_word,
};
use crate::{BROWSER, Event, EventKind, EvidenceError, RunStatus};

type Checked<T> = Result<T, EvidenceError>;

fn wrong<T>(what: &str) -> Checked<T> {
    Err(EvidenceError::not_genuine(what))
}

fn expect(holds: bool, what: &str) -> Checked<()> {
    if holds { Ok(()) } else { wrong(what) }
}

/// How a run ended, from everything that happened before its result.
///
/// # Errors
/// The events don't fit together, or one of them holds something that Argus doesn't write.
pub fn status_from(events: &[Event]) -> Result<RunStatus, EvidenceError> {
    let Some((first, rest)) = events.split_first() else {
        return wrong("cannot finalize an empty ATES event stream");
    };
    let mut history = History::begin(first)?;
    for event in rest {
        expect(event.run == first.run, "the evidence mixes runs")?;
        history.add(event)?;
    }
    history.end()
}

/// How far an action came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Proposed,
    Allowed,
    Committed,
    Over,
}

/// The result that the run had before everything was cleaned up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    Passed,
    Failed,
    Error,
    Cancelled,
    /// It broke off.
    Nothing,
}

/// A step, and what came of it.
struct StepState<'a> {
    kind: &'a str,
    /// The newest try.
    attempt: Option<Attempt<'a>>,
    /// What the required checks of that try found.
    checks: Vec<CheckResult>,
}

/// A try that is planned.
#[derive(PartialEq)]
struct Retry<'a> {
    step: &'a str,
    number: u64,
    reason: Option<Evidence<'a>>,
}

struct History<'a> {
    run: Run<'a>,
    steps: HashMap<&'a str, StepState<'a>>,
    image_build: Option<ImageBuild<'a>>,

    /// Whether the application is kept apart from the rest of the PC. `None` before the
    /// place for it is ready.
    isolated: Option<bool>,
    launched: bool,
    closed: bool,
    released: bool,
    /// Whether the Capsule stays for a closer look.
    retained: bool,
    /// The same, and it was said after the last step and before the clean-up.
    retained_in_time: bool,

    /// The step that runs now.
    open: Option<Attempt<'a>>,
    /// Steps that will be tried again, by the name of the try.
    retries: HashMap<&'a str, Retry<'a>>,
    actions: HashMap<&'a str, (Stage, Action<'a>)>,

    /// Everything with a name, apart from steps.
    names: HashSet<&'a str>,
    /// Names of files that were not kept.
    suppressed: HashSet<&'a str>,
    paths: HashSet<&'a str>,
    /// Places among the files that the test asks for.
    numbers: HashSet<u64>,
    /// Tries and findings that something belongs to. They may come later.
    owners: Vec<&'a str>,
    /// What shows a finding.
    shown_by: Vec<&'a str>,
    /// What a check looked at, and the try that it has to be from.
    looked_at: Vec<(&'a str, &'a str)>,
    observed_in: HashMap<&'a str, &'a str>,

    /// What the run had found when everything was cleaned up. Nothing comes after it.
    found: Option<Found>,
    /// Nobody knows whether an action was done.
    unknown_action: bool,
    /// An action is said to be over that was never begun.
    unfounded_action: bool,
    /// A step doesn't say what it is.
    without_instruction: bool,
}

impl<'a> History<'a> {
    fn begin(first: &'a Event) -> Checked<Self> {
        expect(
            first.kind == EventKind::RunStarted,
            "RUN_STARTED must be the first canonical event",
        )?;
        let fields = Fields::of(&first.payload, "RUN_STARTED", &["run", "steps", "browser"])?;
        let run = Run::read(fields.object("run")?, &first.run)?;
        if fields.has("browser") {
            // The one thing that is ever said about it is that it ran without its sandbox.
            let about = Fields::exactly(
                fields.object("browser")?,
                "the browser of the run",
                &["schema", "sandbox"],
            )?;
            let without = about.get("sandbox") == Some(&Value::Bool(false));
            let schema = about.get("schema").and_then(Value::as_str);
            expect(
                schema == Some(BROWSER) && without,
                "RUN_STARTED has an unknown browser record",
            )?;
        }
        let steps = fields.get("steps").and_then(Value::as_array);
        let steps = steps.ok_or_else(|| fields.wrong("steps"))?;
        let steps: Vec<Step<'a>> = steps.iter().map(Step::read).collect::<Result<_, _>>()?;
        let mut image_build = None;
        match run.kind {
            RunKind::Scripted => {
                let kinds = ["step", "setup", "teardown", "assert"];
                expect(
                    steps.iter().all(|step| kinds.contains(&step.kind)),
                    "scripted runs may use only step/setup/teardown/assert step kinds",
                )?;
            }
            RunKind::Roam => expect(
                steps.len() == 1 && steps[0].kind == "roam",
                "roam runs must declare exactly one canonical roam step",
            )?,
            RunKind::ImageBuild => image_build = Some(ImageBuild::new(&steps)?),
        }
        let without_instruction = steps.iter().any(|step| step.instruction.is_none());
        let count = steps.len();
        let state = |step: Step<'a>| {
            let state = StepState {
                kind: step.kind,
                attempt: None,
                checks: Vec::new(),
            };
            (step.id, state)
        };
        let steps: HashMap<_, _> = steps.into_iter().map(state).collect();
        expect(
            steps.len() == count,
            "step IDs must be unique in canonical evidence",
        )?;
        Ok(Self {
            run,
            steps,
            image_build,
            isolated: None,
            launched: false,
            closed: false,
            released: false,
            retained: false,
            retained_in_time: false,
            open: None,
            retries: HashMap::new(),
            actions: HashMap::new(),
            names: HashSet::new(),
            suppressed: HashSet::new(),
            paths: HashSet::new(),
            numbers: HashSet::new(),
            owners: Vec::new(),
            shown_by: Vec::new(),
            looked_at: Vec::new(),
            observed_in: HashMap::new(),
            found: None,
            unknown_action: false,
            unfounded_action: false,
            without_instruction,
        })
    }

    fn add(&mut self, event: &'a Event) -> Checked<()> {
        expect(
            self.found.is_none(),
            "RUN_MARKED_INCOMPLETE must be the final pre-completion producer event",
        )?;
        let payload = &event.payload;
        let nothing = || Fields::of(payload, event.kind.name(), &[]).map(|_| ());
        if let Some(build) = &mut self.image_build {
            build.add(event)?;
        }
        match event.kind {
            EventKind::RunStarted => wrong("finalization requires exactly one RUN_STARTED event"),
            EventKind::RunCompleted => wrong("the run was completed before its end"),
            EventKind::EnvironmentPrepared => self.prepared(payload),
            EventKind::CapsuleCreated => nothing(),
            EventKind::TargetLaunched => {
                let fields = Fields::of(payload, "TARGET_LAUNCHED", &["target"])?;
                fields.evidence("target")?;
                expect(
                    self.isolated.is_some() && !self.launched && !self.released,
                    "target launch lifecycle is invalid",
                )?;
                self.launched = true;
                Ok(())
            }
            EventKind::TargetClosed => {
                nothing()?;
                expect(
                    self.is_target_open() && !self.released && self.open.is_none(),
                    "target close lifecycle is invalid",
                )?;
                self.closed = true;
                Ok(())
            }
            EventKind::FailureCapsuleRetained => {
                let fields = Fields::of(payload, "FAILURE_CAPSULE_RETAINED", &["retained"])?;
                if !fields.flag("retained")? {
                    return Err(fields.wrong("retained"));
                }
                // Only the first one counts.
                if !self.retained {
                    self.retained_in_time = self.launched && !self.released;
                }
                self.retained = true;
                Ok(())
            }
            EventKind::EnvironmentReleased => {
                nothing()?;
                expect(
                    self.isolated.is_some() && !self.released && self.open.is_none(),
                    "environment release lifecycle is invalid",
                )?;
                self.released = true;
                Ok(())
            }
            EventKind::RunMarkedIncomplete => self.marked(payload),
            EventKind::StepAttemptStarted => self.step_started(Attempt::read(payload)?),
            EventKind::StepAttemptCompleted => self.step_ended(Attempt::read(payload)?),
            EventKind::StepRetryScheduled => self.step_again(payload),
            EventKind::ObservationCaptured => self.observed(&Observation::read(payload)?),
            EventKind::ActionProposed => self.proposed(Action::read(payload)?),
            EventKind::ActionPolicyValidated => {
                self.action_goes_on(Stage::Allowed, Action::read(payload)?)
            }
            EventKind::ActionDispatchCommitted => {
                self.action_goes_on(Stage::Committed, Action::read(payload)?)
            }
            EventKind::ActionExecuted => {
                let known = ["action_id", "operation_id", "result"];
                self.action_ended(&Fields::exactly(payload, "ACTION_EXECUTED", &known)?)
            }
            EventKind::ActionOutcomeUnknown => {
                let known = ["action_id", "operation_id", "error"];
                let fields = Fields::exactly(payload, "ACTION_OUTCOME_UNKNOWN", &known)?;
                fields.maybe("error", Fields::evidence)?;
                self.unknown_action = true;
                self.action_ended(&fields)
            }
            EventKind::AssertionEvaluated => self.checked(&Check::read(payload)?),
            EventKind::CheckpointCaptured => self.file(&File::picture(payload)?),
            EventKind::ArtifactCollected => self.file(&File::collected(payload)?),
            EventKind::ArtifactSuppressed => self.file(&File::suppressed(payload)?),
            EventKind::FindingRecorded => {
                let finding = Finding::read(payload)?;
                self.shown_by.extend(finding.shown_by);
                self.name(finding.id)
            }
            EventKind::SequenceTombstone => {
                let fields = Fields::of(payload, "SEQUENCE_TOMBSTONE", &["reason"])?;
                fields.text("reason").map(|_| ())
            }
        }
    }

    /// Take a name that nothing else has.
    fn name(&mut self, name: &'a str) -> Checked<()> {
        match self.names.insert(name) {
            true => Ok(()),
            false => Err(EvidenceError::NotGenuine(format!("{name} comes twice"))),
        }
    }

    fn is_target_open(&self) -> bool {
        self.launched && !self.closed
    }

    /// Something happens in the application, as a part of this step.
    fn in_step(&self, attempt: &str) -> Checked<()> {
        expect(
            self.is_target_open(),
            "evidence from outside an active target lifecycle",
        )?;
        let is_open = self.open.as_ref().is_some_and(|open| open.id == attempt);
        expect(is_open, "evidence from outside its active step attempt")
    }

    fn prepared(&mut self, payload: &'a Map<String, Value>) -> Checked<()> {
        let known = ["environment_type", "isolated"];
        let fields = Fields::exactly(payload, "ENVIRONMENT_PREPARED", &known)?;
        let isolated = fields.flag("isolated")?;
        if fields.text("environment_type")? != self.run.environment {
            return Err(fields.wrong("environment_type"));
        }
        expect(
            self.isolated.is_none(),
            "environment preparation lifecycle is invalid",
        )?;
        self.isolated = Some(isolated);
        Ok(())
    }

    fn marked(&mut self, payload: &'a Map<String, Value>) -> Checked<()> {
        let known = ["reason", "execution_result"];
        let fields = Fields::of(payload, "RUN_MARKED_INCOMPLETE", &known)?;
        let reason = fields.text("reason")?;
        let words = reason.split('.');
        if !(2..=8).contains(&words.clone().count()) || !words.into_iter().all(|it| is_word(it, 32))
        {
            return Err(fields.wrong("reason"));
        }
        let results = [
            ("pass", Found::Passed),
            ("fail", Found::Failed),
            ("error", Found::Error),
            ("outcome_unknown", Found::Error),
            ("cancelled", Found::Cancelled),
        ];
        let is_usual = reason == "runtime.finalization_pending";
        let result = fields.maybe("execution_result", |fields, name| {
            fields.word(name, &results)
        })?;
        if is_usual && result.is_none() {
            return Err(fields.wrong("execution_result"));
        }
        expect(
            self.released && self.open.is_none(),
            "RUN_MARKED_INCOMPLETE precedes environment release",
        )?;
        self.found = result.filter(|_| is_usual).or(Some(Found::Nothing));
        Ok(())
    }

    fn step_started(&mut self, attempt: Attempt<'a>) -> Checked<()> {
        let Some(step) = self.steps.get_mut(attempt.step) else {
            return wrong("step attempt references an unknown logical step_id");
        };
        expect(
            attempt.status == AttemptStatus::Running,
            "step-attempt event type/status disagree",
        )?;
        // A model that looks around opens the application itself.
        let is_target_open = self.launched || step.kind == "roam";
        expect(
            self.isolated.is_some()
                && is_target_open
                && !self.closed
                && !self.released
                && self.open.is_none(),
            "step attempt started outside an active target lifecycle",
        )?;
        let planned = self.retries.remove(attempt.id);
        let last = step.attempt.as_ref();
        let number = last.map_or(1, |last| last.number + 1);
        let is_next = match planned {
            Some(planned) => {
                (planned.step, planned.number) == (attempt.step, attempt.number)
                    && planned.reason == attempt.retry_reason
            }
            None => attempt.number == 1,
        };
        expect(
            is_next && attempt.number == number,
            "retry start does not match STEP_RETRY_SCHEDULED",
        )?;
        expect(
            last.and_then(|last| last.ended_at) <= Some(attempt.started_at),
            "retry attempts cannot overlap or move backward in time",
        )?;
        step.attempt = Some(attempt.clone());
        step.checks.clear();
        self.name(attempt.id)?;
        self.open = Some(attempt);
        Ok(())
    }

    fn step_ended(&mut self, attempt: Attempt<'a>) -> Checked<()> {
        let is_right = self.open.take().is_some_and(|start| attempt.ends(&start));
        expect(
            is_right && attempt.status != AttemptStatus::Running,
            "step attempt completion does not match its start",
        )?;
        if let Some(step) = self.steps.get_mut(attempt.step) {
            step.attempt = Some(attempt);
        }
        self.retained_in_time = false;
        Ok(())
    }

    fn step_again(&mut self, payload: &'a Map<String, Value>) -> Checked<()> {
        let known = [
            "step_id",
            "previous_step_attempt_id",
            "next_step_attempt_id",
            "next_attempt",
            "reason",
        ];
        let fields = Fields::of(payload, "STEP_RETRY_SCHEDULED", &known)?;
        let reason = Some(fields.evidence("reason")?);
        let (step, next) = (
            fields.text("step_id")?,
            fields.text("next_step_attempt_id")?,
        );
        let before = fields.text("previous_step_attempt_id")?;
        let number = fields.number("next_attempt")?;
        let last = self.steps.get(step).and_then(|step| step.attempt.as_ref());
        let is_right = last.is_some_and(|last| {
            let may_come_again = [AttemptStatus::Failed, AttemptStatus::Error];
            last.id == before && number == last.number + 1 && may_come_again.contains(&last.status)
        });
        let is_new = !self.names.contains(next) && !self.retries.contains_key(next);
        expect(
            self.open.is_none() && is_right && is_new,
            "STEP_RETRY_SCHEDULED payload/causality is invalid",
        )?;
        let retry = Retry {
            step,
            number,
            reason,
        };
        self.retries.insert(next, retry);
        Ok(())
    }

    fn observed(&mut self, observation: &Observation<'a>) -> Checked<()> {
        self.in_step(observation.attempt)?;
        // What an image is belongs to the run that makes it.
        let is_image = observation
            .facts
            .iter()
            .any(|(name, _)| *name == "image_sha256");
        expect(
            !is_image || self.image_build.is_some(),
            "image digest observation requires a provisioning run",
        )?;
        self.observed_in.insert(observation.id, observation.attempt);
        self.name(observation.id)
    }

    fn proposed(&mut self, action: Action<'a>) -> Checked<()> {
        self.in_step(action.attempt)?;
        self.expect_owner(action.step)?;
        self.name(action.id)?;
        if let Some(operation) = action.operation {
            self.name(operation)?;
        }
        self.actions.insert(action.id, (Stage::Proposed, action));
        Ok(())
    }

    /// The step that runs now is this one.
    fn expect_owner(&self, step: &str) -> Checked<()> {
        let is_owner = self.open.as_ref().is_some_and(|open| open.step == step);
        expect(is_owner, "step_id does not match its step attempt owner")
    }

    fn action_goes_on(&mut self, to: Stage, action: Action<'a>) -> Checked<()> {
        self.in_step(action.attempt)?;
        let Some((stage, before)) = self.actions.get_mut(action.id) else {
            return wrong("an action does not match its proposal identity");
        };
        expect(
            before.is_same_action(&action),
            "an action does not match its proposal identity",
        )?;
        let is_next = match to {
            // Argus may have taken something out of what the model wanted.
            Stage::Allowed => *stage == Stage::Proposed,
            _ => *stage == Stage::Allowed && action.operation.is_some() && *before == action,
        };
        expect(is_next, "action policy/dispatch lifecycle is invalid")?;
        (*stage, *before) = (to, action);
        Ok(())
    }

    fn action_ended(&mut self, fields: &Fields<'a>) -> Checked<()> {
        let id = fields.get("action_id").and_then(Value::as_str);
        let id = id.filter(|id| !id.is_empty());
        let id = id.ok_or_else(|| fields.wrong("action_id"))?;
        expect(
            self.is_target_open(),
            "action terminal event occurred outside an active target lifecycle",
        )?;
        let action = self.actions.get(id);
        let Some((_, action)) = action.filter(|(stage, _)| *stage == Stage::Committed) else {
            self.unfounded_action = true;
            return Ok(());
        };
        expect(
            fields.get("operation_id").and_then(Value::as_str) == action.operation,
            "action terminal operation_id does not match dispatch commit",
        )?;
        self.in_step(action.attempt)?;
        if fields.has("result") {
            fields.word("result", &[("executed", ())])?;
        }
        if let Some((stage, _)) = self.actions.get_mut(id) {
            *stage = Stage::Over;
        }
        Ok(())
    }

    fn checked(&mut self, check: &Check<'a>) -> Checked<()> {
        self.in_step(check.attempt)?;
        self.expect_owner(check.step)?;
        self.name(check.id)?;
        let observation = check.observation.map(|id| (id, check.attempt));
        self.looked_at.extend(observation);
        if let Some(step) = self.steps.get_mut(check.step) {
            step.checks.extend(check.required.then_some(check.result));
        }
        Ok(())
    }

    fn file(&mut self, file: &File<'a>) -> Checked<()> {
        self.name(file.id)?;
        self.owners
            .extend(file.attempt.into_iter().chain(file.finding));
        match file.path {
            Some(path) => expect(
                self.paths.insert(path),
                "artifact identity/path is duplicated",
            )?,
            None => {
                self.suppressed.insert(file.id);
            }
        }
        expect(
            file.number.is_none_or(|number| self.numbers.insert(number)),
            "collection_ordinal is duplicated across retained and suppressed outcomes",
        )
    }

    fn end(self) -> Checked<RunStatus> {
        expect(
            self.open.is_none(),
            "canonical history contains an unfinished step attempt",
        )?;
        expect(
            self.retries.is_empty(),
            "canonical history contains an orphan/missing retry schedule",
        )?;
        let (Some(isolated), Some(found)) = (self.isolated, self.found) else {
            return wrong("full finalization requires a RUN_MARKED_INCOMPLETE producer handoff");
        };
        if let Some(build) = &self.image_build {
            build.end(found == Found::Passed)?;
        }
        let is_kept = |name: &&str| {
            (name.starts_with("OBS-") || name.starts_with("ART-"))
                && self.names.contains(name)
                && !self.suppressed.contains(name)
        };
        expect(
            self.shown_by.iter().all(is_kept),
            "FINDING_RECORDED references unknown canonical evidence",
        )?;
        expect(
            self.owners.iter().all(|owner| self.names.contains(owner)),
            "a file references an unknown step attempt or finding",
        )?;
        expect(
            self.looked_at
                .iter()
                .all(|(id, attempt)| self.observed_in.get(id) == Some(attempt)),
            "assertion observation_id must belong to the same step attempt",
        )?;
        Ok(self.status(isolated, found))
    }

    fn status(&self, isolated: bool, found: Found) -> RunStatus {
        let ended = |status: AttemptStatus| {
            let mut attempts = self.steps.values().filter_map(|step| step.attempt.as_ref());
            attempts.any(|attempt| attempt.status == status)
        };
        let action = |wanted: Stage| self.actions.values().any(|(stage, _)| *stage == wanted);
        let check = |wanted: CheckResult| {
            let mut checks = self.steps.values().flat_map(|step| &step.checks);
            checks.any(|result| *result == wanted)
        };

        // A Capsule that stays for a closer look keeps its application open.
        let may_stay_open = found == Found::Failed
            && self.retained_in_time
            && self.steps.values().any(|step| step.attempt.is_some())
            && self.run.environment == "capsule"
            && isolated;
        let is_clean = self.launched && self.released && (self.closed || may_stay_open);
        let error = !is_clean
            || matches!(found, Found::Error | Found::Nothing)
            || ended(AttemptStatus::Error)
            || ended(AttemptStatus::Unknown)
            || action(Stage::Proposed)
            || action(Stage::Allowed)
            || action(Stage::Committed)
            || self.unknown_action
            || self.unfounded_action
            || self.without_instruction
            || check(CheckResult::Error);
        if error {
            return RunStatus::Error;
        }
        if ended(AttemptStatus::Failed) || found == Found::Failed || check(CheckResult::Failed) {
            return RunStatus::Failed;
        }
        if ended(AttemptStatus::Cancelled) || found == Found::Cancelled {
            return RunStatus::Cancelled;
        }
        let is_done = |step: &StepState<'_>| {
            step.attempt.is_some() && (step.kind != "assert" || !step.checks.is_empty())
        };
        if check(CheckResult::Unevaluated)
            || check(CheckResult::Skipped)
            || !self.steps.values().all(is_done)
        {
            return RunStatus::Error;
        }
        RunStatus::Passed
    }
}
