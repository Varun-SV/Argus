//! How far a run is, made from its events.

use argus_ates::{Event, EventKind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::files::clean;

pub(crate) const MOST_STEPS: usize = 2000;
pub(crate) const MOST_FINDINGS: usize = 500;

/// Where a run or a step stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// It hasn't begun.
    Pending,
    /// It goes on.
    #[default]
    Running,
    /// Its result is known, and it cleans up.
    Finishing,
    /// Every check holds.
    Passed,
    /// A check doesn't hold.
    Failed,
    /// It couldn't be done.
    Error,
    /// Somebody stopped it.
    Cancelled,
    /// It ended without saying how.
    Interrupted,
    /// Nobody knows whether its last action was done.
    OutcomeUnknown,
    /// It was never begun.
    Skipped,
    /// Its PC doesn't answer.
    Unknown,
}

impl State {
    /// Whether a run is over.
    #[must_use]
    pub fn is_over(self) -> bool {
        use State::{Cancelled, Error, Failed, Interrupted, Passed};
        matches!(self, Passed | Failed | Error | Cancelled | Interrupted)
    }

    /// Read the name of a state.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        serde_json::from_value(name.into()).ok()
    }
}

/// How far a step is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Step {
    pub(crate) id: String,
    /// `step` or `assert`.
    pub(crate) kind: String,
    pub(crate) state: State,
    /// How often it was tried.
    pub(crate) attempt: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) started_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ended_at: Option<f64>,
}

/// The last thing that the model did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct LastAction {
    /// `click`, `type_text` and so on.
    #[serde(rename = "type")]
    pub(crate) kind: String,
    /// `proposed`, `sent`, `done` or `unknown`.
    pub(crate) state: String,
}

/// Something that looks wrong in the app. What it is, is not in the evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Finding {
    pub(crate) id: String,
    pub(crate) severity: String,
}

/// How far a run is. It can always be made again from the events.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct Progress {
    pub(crate) state: State,
    /// `scripted`, `exploration` and so on.
    pub(crate) kind: String,
    pub(crate) adapter: String,
    pub(crate) environment: String,
    pub(crate) isolated: bool,
    pub(crate) argus_version: String,
    /// By the clock of the PC where it runs, as all times here.
    pub(crate) started_at: Option<f64>,
    pub(crate) last_occurred_at: Option<f64>,
    pub(crate) last_sequence: u64,
    pub(crate) steps: Vec<Step>,
    pub(crate) actions: u64,
    pub(crate) observations: u64,
    pub(crate) last_action: Option<LastAction>,
    pub(crate) findings: Vec<Finding>,
    pub(crate) finding_count: u64,
}

fn part<'a>(payload: &'a Map<String, Value>, name: &str) -> &'a Value {
    payload.get(name).unwrap_or(&Value::Null)
}

fn text(part: &Value, name: &str, longest: usize) -> String {
    clean(part[name].as_str().unwrap_or_default(), longest)
}

impl Progress {
    /// Go on by one event. It comes from another PC, so what doesn't fit is left out.
    pub(crate) fn add(&mut self, event: &Event) {
        let payload = &event.payload;
        #[expect(
            clippy::cast_precision_loss,
            reason = "microseconds since 1970 fit for centuries"
        )]
        let time = event.occurred_at.as_microsecond() as f64 / 1e6;
        self.last_sequence = event.sequence;
        self.last_occurred_at = Some(time);
        match event.kind {
            EventKind::RunStarted => self.begin(payload, time),
            EventKind::EnvironmentPrepared => self.isolated = *part(payload, "isolated") == true,
            EventKind::StepAttemptStarted => self.step(part(payload, "attempt"), time, true),
            EventKind::StepAttemptCompleted => self.step(part(payload, "attempt"), time, false),
            EventKind::ObservationCaptured => self.observations += 1,
            EventKind::ActionProposed => {
                self.last_action = Some(LastAction {
                    kind: text(part(payload, "action"), "action_type", 32),
                    state: "proposed".to_owned(),
                });
            }
            EventKind::ActionDispatchCommitted => self.action("sent"),
            EventKind::ActionExecuted => {
                self.actions += 1;
                self.action("done");
            }
            EventKind::ActionOutcomeUnknown => self.action("unknown"),
            EventKind::FindingRecorded => {
                self.finding_count += 1;
                if self.findings.len() < MOST_FINDINGS {
                    let finding = part(payload, "finding");
                    self.findings.push(Finding {
                        id: text(finding, "finding_id", 128),
                        severity: text(finding, "classification", 32),
                    });
                }
            }
            EventKind::RunMarkedIncomplete => self.state = State::Finishing,
            EventKind::RunCompleted => {
                let state = part(payload, "effective_status").as_str();
                let state = state.and_then(State::from_name);
                self.state = state
                    .filter(|state| state.is_over())
                    .unwrap_or(State::Error);
            }
            _ => {}
        }
    }

    fn begin(&mut self, payload: &Map<String, Value>, time: f64) {
        let run = part(payload, "run");
        self.kind = text(run, "execution_kind", 32);
        self.adapter = text(run, "adapter_type", 64);
        self.environment = text(run, "environment_type", 64);
        self.argus_version = text(run, "argus_version", 64);
        self.started_at = Some(time);
        let steps = part(payload, "steps").as_array();
        let steps = steps.map(Vec::as_slice).unwrap_or_default();
        let steps = steps.iter().filter(|step| step.is_object());
        let steps = steps.take(MOST_STEPS).map(|step| Step {
            id: text(step, "step_id", 128),
            kind: text(step, "kind", 32),
            state: State::Pending,
            attempt: 0,
            started_at: None,
            ended_at: None,
        });
        self.steps = steps.collect();
    }

    fn step(&mut self, attempt: &Value, time: f64, begins: bool) {
        use State::{Cancelled, Error, Failed, OutcomeUnknown, Passed, Running};
        let state = attempt["status"].as_str().and_then(State::from_name);
        let state = state.filter(|state| {
            let fits = [Running, Passed, Failed, Error, Cancelled, OutcomeUnknown];
            fits.contains(state)
        });
        let id = attempt["step_id"].as_str().unwrap_or_default();
        let step = self.steps.iter_mut().find(|step| step.id == id);
        let (Some(step), Some(state)) = (step, state) else {
            return;
        };
        step.state = state;
        step.attempt = attempt["attempt"].as_u64().unwrap_or(step.attempt);
        if begins {
            (step.started_at, step.ended_at) = (Some(time), None);
        } else {
            step.ended_at = Some(time);
        }
    }

    fn action(&mut self, state: &str) {
        if let Some(action) = &mut self.last_action {
            state.clone_into(&mut action.state);
        }
    }
}
