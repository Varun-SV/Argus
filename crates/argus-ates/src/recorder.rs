//! Writes down what happens in the run of a test, or while Argus explores an application.
//!
//! Only facts go into evidence that say nothing about the application or the test: how many
//! elements there were, whether a check held, where a click went. Every text is left out, and
//! its place says why (privacy profile `ates-privacy-v1`). So evidence can be passed on.

use std::path::Path;

use argus_core::actions::{Action, KeyChord, Kind};
use argus_core::spec::{Check, TestSpec};
use argus_core::verdicts::Policy;
use jiff::Timestamp;
use serde_json::{Map, Value, json};

use crate::event::write_time;
use crate::identity::{self, Identity};
use crate::{EventKind, EvidenceError, EvidenceWriter, RunId, Sealed, ids};

const PRIVACY: &str = "ates-privacy-v1";
/// What is left out of pictures and files follows this profile.
const PICTURES: &str = "ates-artifact-v1";

const LARGEST_PICTURE: usize = 64 * 1024 * 1024;

/// What runs a test.
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    /// The version of Argus.
    pub argus: &'a str,
    /// Name of the model service.
    pub provider: &'a str,
    /// Name of the model. Evidence has only a number for it.
    pub model: &'a str,
    /// Name of the adapter.
    pub adapter: &'a str,
    /// Where it runs, such as `local` or `capsule`.
    pub environment: &'a str,
    /// Whether nothing outside of it can be touched.
    pub isolated: bool,
    /// Somebody let the model run every command, whatever the test says.
    pub any_command: bool,
    /// What a step means that no check confirmed, if the project has chosen that.
    pub policy: Option<Policy>,
}

/// What an application looked like, without what it said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Seen {
    /// It can be used.
    pub alive: bool,
    /// How many elements it has.
    pub elements: usize,
    /// How many dialogs are open.
    pub dialogs: usize,
    /// Something went wrong.
    pub error: bool,
    /// It has output.
    pub stdout: bool,
    /// It has output for errors.
    pub stderr: bool,
    /// It has an address.
    pub address: bool,
    /// There is a picture.
    pub picture: bool,
}

/// How a try of a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptEnd {
    /// It worked.
    Passed,
    /// It didn't.
    Failed,
    /// Nobody can tell, because something else went wrong.
    Error,
    /// Somebody stopped it.
    Cancelled,
    /// An action went wrong, and nobody knows what it changed.
    Unknown,
}

/// What something looks like that a picture shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows<'a> {
    /// A failure of the step that goes on.
    Failure,
    /// A finding, by the name that [`Recorder::finding`] gave it.
    Finding(&'a str),
}

/// How a check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckResult {
    /// It held.
    Passed,
    /// It didn't.
    Failed,
    /// It was never finished.
    Error,
}

/// Why there is no picture of a failure or finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPicture {
    /// The application has none, as on the command line.
    NotShown,
    /// The application can't be seen any more.
    NotSeen,
    /// It is larger than any screen.
    TooLarge,
}

/// A try of a step that goes on.
#[derive(Debug)]
struct Attempt {
    step: String,
    id: String,
    number: u64,
    began: String,
    /// The last thing that was seen in it.
    seen: Option<String>,
}

/// Records one run. Nothing more can be recorded after an error.
#[derive(Debug)]
pub struct Recorder {
    writer: EvidenceWriter,
    adapter: String,
    steps: Vec<String>,
    attempt: Option<Attempt>,
    /// The application was closed during a try, which has to end first.
    closed: bool,
}

/// An action that is on its way.
#[derive(Debug)]
pub struct Proposed {
    id: String,
    operation: String,
    step: String,
    attempt: String,
}

const SEVERITIES: [&str; 4] = ["low", "medium", "high", "critical"];
/// What can find something.
const FINDERS: [&str; 5] = ["model", "crash", "dialog", "hang", "runtime"];
const PROVIDERS: [&str; 7] = [
    "base",
    "ollama",
    "anthropic",
    "openai",
    "azure",
    "gemini",
    "litellm",
];
const ADAPTERS: [&str; 5] = ["base", "browser", "cli", "linux-gui", "desktop-gui"];
const ENVIRONMENTS: [&str; 4] = ["base", "direct", "local", "capsule"];

/// A name that says nothing new, or another word for it.
fn known<'a>(name: &str, names: &[&'a str], other: &'a str) -> &'a str {
    let name = name.trim().to_lowercase();
    names.iter().find(|known| **known == name).unwrap_or(&other)
}

fn model_of<'a>(about: &About<'a>) -> &'a str {
    match about.model.trim() {
        "" => "unknown-model",
        model => model,
    }
}

fn time() -> String {
    write_time(Timestamp::now())
}

/// Something that can be said.
fn said(value: impl Into<Value>) -> Value {
    json!({
        "disposition": "safe",
        "value": value.into(),
        "reason": null,
        "secret_refs": [],
        "protected_ref": null,
    })
}

/// Something that somebody wrote or chose, and that isn't said.
fn hidden(reason: &str) -> Value {
    json!({
        "disposition": "redacted",
        "value": "<redacted>",
        "reason": format!("privacy.{reason}"),
        "secret_refs": [],
        "protected_ref": null,
    })
}

/// Something that the application showed, and that isn't said. Nothing at all can be said.
fn left_out(is_there: bool, reason: &str) -> Value {
    if !is_there {
        return said(Value::Null);
    }
    json!({
        "disposition": "suppressed",
        "value": null,
        "reason": format!("privacy.{reason}"),
        "secret_refs": [],
        "protected_ref": null,
    })
}

fn payload(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(fields) => fields,
        _ => Map::new(),
    }
}

fn no_attempt() -> EvidenceError {
    EvidenceError::not_genuine("something happened outside of a step")
}

impl Recorder {
    /// Begin to record the run of a test.
    ///
    /// # Errors
    /// The project can't hold evidence.
    pub fn of_test(
        project_dir: &Path,
        test: &TestSpec,
        about: &About<'_>,
    ) -> Result<Self, EvidenceError> {
        let identity = Identity::of_project(project_dir)?;
        let case = identity::test_of(project_dir, test);
        let source = identity::source_of(test);
        let source = json!({
            "kind": "test_spec",
            "test_case_id": identity.name("TEST", "test-case", &case),
            "commitment": identity.commitment(&source, "ates-runtime-scripted-source-v1"),
        });
        let settings = json!({
            "continue_on_failure": test.continue_on_failure,
            "retries": test.retries,
            "staging_count": test.staging.len(),
            "collect_count": test.collect.len(),
        });
        let steps = test.steps.iter();
        let steps = steps.map(|step| (step.kind(), hidden("authored_text")));
        Self::new(
            project_dir,
            &identity,
            about,
            ("scripted", source, settings),
            steps.collect(),
        )
    }

    /// Begin to record how Argus explores an application. That is one long step. Call
    /// [`begin`](Self::begin) with 0 before the application is started.
    ///
    /// # Errors
    /// As above.
    pub fn of_roam(
        project_dir: &Path,
        target: &str,
        about: &About<'_>,
    ) -> Result<Self, EvidenceError> {
        let identity = Identity::of_project(project_dir)?;
        let source = json!({
            "kind": "roam_session",
            "target": target,
            "provider_type": known(about.provider, &PROVIDERS, "custom-provider"),
            "provider_model": model_of(about),
            "adapter_type": known(about.adapter, &ADAPTERS, "custom-adapter"),
            "privacy_policy": PRIVACY,
        });
        let source = json!({
            "kind": "roam_session",
            "objective_present": false,
            "objective_commitment": null,
            "policy_ref": null,
            "config_commitment": identity.commitment(&source, "ates-runtime-roam-source-v1"),
        });
        let settings = json!({
            "target_identity": identity.name("TARGET", "roam-target", &target.into()),
        });
        Self::new(
            project_dir,
            &identity,
            about,
            ("roam", source, settings),
            vec![("roam", hidden("target_value"))],
        )
    }

    /// `what` is the kind of the run, what it was made from, and the settings that only this
    /// kind has. Each step has a kind and its text.
    fn new(
        project_dir: &Path,
        identity: &Identity,
        about: &About<'_>,
        (kind, source, settings): (&str, Value, Value),
        steps: Vec<(&str, Value)>,
    ) -> Result<Self, EvidenceError> {
        let run = RunId::random()?;
        let provider = known(about.provider, &PROVIDERS, "custom-provider");
        let adapter = known(about.adapter, &ADAPTERS, "custom-adapter");
        let environment = known(about.environment, &ENVIRONMENTS, "custom-environment");
        let model = identity.name("MODEL", "model", &model_of(about).into());
        let mut configuration = payload(json!({
            "execution_kind": kind,
            "provider_type": provider,
            "model_identity": model,
            "adapter_type": adapter,
            "environment_type": environment,
            "isolated": about.isolated,
            "privacy_policy": PRIVACY,
        }));
        configuration.extend(payload(settings));
        // Both versions give the same number to a run that has neither.
        if about.any_command {
            configuration.insert("any_command".to_owned(), true.into());
        }
        if let Some(policy) = about.policy {
            configuration.insert("verdict_policy".to_owned(), policy.name().into());
        }
        let configuration = configuration.into();
        let (mut ids, mut records) = (Vec::new(), Vec::new());
        for (kind, text) in steps {
            let id = ids::random("STEP")?;
            records.push(json!({"step_id": id, "instruction": text, "kind": kind}));
            ids.push(id);
        }
        let begin = json!({
            "run": {
                "run_id": run.as_str(),
                "execution_kind": kind,
                "source": source,
                "started_at": time(),
                "argus_version": about.argus,
                "adapter_type": adapter,
                "environment_type": environment,
                "evidence_profile": PRIVACY,
                "configuration_commitment":
                    identity.commitment(&configuration, "ates-runtime-config-v1"),
                "provider": provider,
                "model_provider": provider,
                "model": model,
            },
            "steps": records,
        });
        let mut recorder = Self {
            writer: EvidenceWriter::open(project_dir, run)?,
            adapter: adapter.to_owned(),
            steps: ids,
            attempt: None,
            closed: false,
        };
        recorder.write(EventKind::RunStarted, begin)?;
        recorder.write(
            EventKind::EnvironmentPrepared,
            json!({"environment_type": environment, "isolated": about.isolated}),
        )?;
        Ok(recorder)
    }

    fn write(&mut self, kind: EventKind, what: Value) -> Result<(), EvidenceError> {
        self.writer.append(kind, payload(what)).map(|_| ())
    }

    /// The run.
    #[must_use]
    pub fn run(&self) -> &RunId {
        self.writer.run()
    }

    /// Whether a step is being tried.
    #[must_use]
    pub fn is_in_a_step(&self) -> bool {
        self.attempt.is_some()
    }

    /// The application was started.
    ///
    /// # Errors
    /// It can't be written, as with everything here.
    pub fn launched(&mut self) -> Result<(), EvidenceError> {
        let target = json!({"target": hidden("target_value")});
        self.write(EventKind::TargetLaunched, target)
    }

    /// The application was closed.
    ///
    /// # Errors
    /// As above.
    pub fn closed(&mut self) -> Result<(), EvidenceError> {
        self.closed = self.attempt.is_some();
        if self.closed {
            return Ok(());
        }
        self.write(EventKind::TargetClosed, json!({}))
    }

    /// A step is tried for the first time.
    ///
    /// # Errors
    /// As above. There is no such step, or another one goes on.
    pub fn begin(&mut self, step: usize) -> Result<(), EvidenceError> {
        let id = ids::random("STEPATT")?;
        self.attempt(step, 1, id)
    }

    /// The same step is tried again. Call it after [`end`](Self::end).
    ///
    /// # Errors
    /// As above.
    pub fn begin_again(
        &mut self,
        step: usize,
        last: &str,
        number: u64,
    ) -> Result<(), EvidenceError> {
        let id = ids::random("STEPATT")?;
        let again = json!({
            "step_id": self.steps.get(step),
            "previous_step_attempt_id": last,
            "next_step_attempt_id": id,
            "next_attempt": number,
            "reason": hidden("retry_reason"),
        });
        self.write(EventKind::StepRetryScheduled, again)?;
        self.attempt(step, number, id)
    }

    fn attempt(&mut self, step: usize, number: u64, id: String) -> Result<(), EvidenceError> {
        let step = self.steps.get(step).filter(|_| self.attempt.is_none());
        let attempt = Attempt {
            step: step.ok_or_else(no_attempt)?.clone(),
            id,
            number,
            began: time(),
            seen: None,
        };
        let record = attempt.record("running", None);
        self.write(EventKind::StepAttemptStarted, record)?;
        self.attempt = Some(attempt);
        Ok(())
    }

    /// The step has ended. The answer is the name of this try.
    ///
    /// # Errors
    /// As above.
    pub fn end(&mut self, end: AttemptEnd) -> Result<String, EvidenceError> {
        let attempt = self.attempt.take().ok_or_else(no_attempt)?;
        let end = match end {
            AttemptEnd::Passed => "passed",
            AttemptEnd::Failed => "failed",
            AttemptEnd::Error => "error",
            AttemptEnd::Cancelled => "cancelled",
            AttemptEnd::Unknown => "outcome_unknown",
        };
        self.write(
            EventKind::StepAttemptCompleted,
            attempt.record(end, Some(time())),
        )?;
        if self.closed {
            self.closed()?;
        }
        Ok(attempt.id)
    }

    /// Somebody looked at the application. The answer is the name of this observation.
    ///
    /// # Errors
    /// As above.
    pub fn seen(&mut self, seen: &Seen) -> Result<String, EvidenceError> {
        let attempt = self.attempt.as_mut().ok_or_else(no_attempt)?;
        let id = ids::random("OBS")?;
        attempt.seen = Some(id.clone());
        let shown = |is_there: bool| left_out(is_there, "target_generated");
        let observation = json!({
            "observation_id": id,
            "step_attempt_id": attempt.id,
            "source": self.adapter,
            "captured_at": time(),
            "capture_policy": PRIVACY,
            "facts": {
                "process_alive": said(seen.alive),
                "element_count": said(seen.elements),
                "dialog_count": said(seen.dialogs),
                "has_error": said(seen.error),
                "has_stdout": said(seen.stdout),
                "has_stderr": said(seen.stderr),
                "has_url": said(seen.address),
                "screenshot_present": said(seen.picture),
                "window_title": shown(true),
                "ui_tree": shown(true),
                "dialogs": shown(true),
                "error": left_out(seen.error, "error_text"),
                "stdout": shown(seen.stdout),
                "stderr": shown(seen.stderr),
                "url": shown(seen.address),
            },
        });
        let observation = json!({"observation": observation});
        self.write(EventKind::ObservationCaptured, observation)?;
        Ok(id)
    }

    /// The model wants to do something. What it says can be anything.
    ///
    /// # Errors
    /// As above.
    pub fn proposed(&mut self, answer: &Value) -> Result<Proposed, EvidenceError> {
        let attempt = self.attempt.as_ref().ok_or_else(no_attempt)?;
        let proposed = Proposed {
            id: ids::random("ACTION")?,
            operation: ids::random("ACTOP")?,
            step: attempt.step.clone(),
            attempt: attempt.id.clone(),
        };
        let kind = answer.get("action").and_then(Value::as_str);
        let kind = kind.unwrap_or_default().trim().to_lowercase();
        let (kind, names) = match parameters(&kind) {
            Some(names) => (kind.as_str(), names),
            None => ("invalid", &[][..]),
        };
        let given = names.iter().filter_map(|name| {
            let value = match answer.get(name)? {
                Value::Null => said(Value::Null),
                _ => hidden("action_value"),
            };
            Some(((*name).to_owned(), value))
        });
        let action = proposed.record(kind, given.collect());
        self.write(EventKind::ActionProposed, action)?;
        Ok(proposed)
    }

    /// The action can be carried out, and that happens next. Whatever comes after this may
    /// have changed the application.
    ///
    /// # Errors
    /// As above. Nothing may be done then.
    pub fn committed(&mut self, proposed: &Proposed, action: &Action) -> Result<(), EvidenceError> {
        let document = action.document();
        let kind = document.get("action").and_then(Value::as_str);
        let kind = kind.unwrap_or_default();
        let names = parameters(kind).unwrap_or_default();
        let given = names.iter().filter_map(|name| {
            let value = match document.get(*name)? {
                Value::Null => said(Value::Null),
                value if can_be_said(action.kind(), name, value) => said(value.clone()),
                _ => hidden("action_value"),
            };
            Some(((*name).to_owned(), value))
        });
        let action = proposed.record(kind, given.collect());
        self.write(EventKind::ActionPolicyValidated, action.clone())?;
        self.write(EventKind::ActionDispatchCommitted, action)
    }

    /// The action was carried out.
    ///
    /// # Errors
    /// As above.
    pub fn executed(&mut self, action: &Proposed) -> Result<(), EvidenceError> {
        let result = json!({
            "action_id": action.id,
            "operation_id": action.operation,
            "result": "executed",
        });
        self.write(EventKind::ActionExecuted, result)
    }

    /// Something went wrong during the action. Nobody knows what it changed.
    ///
    /// # Errors
    /// As above.
    pub fn unknown(&mut self, action: &Proposed) -> Result<(), EvidenceError> {
        let result = json!({
            "action_id": action.id,
            "operation_id": action.operation,
            "error": left_out(true, "error_text"),
        });
        self.write(EventKind::ActionOutcomeUnknown, result)
    }

    /// A check was evaluated.
    ///
    /// # Errors
    /// As above.
    pub fn checked(&mut self, check: &Check, result: CheckResult) -> Result<(), EvidenceError> {
        let attempt = self.attempt.as_ref().ok_or_else(no_attempt)?;
        let assertion = json!({
            "assertion_id": ids::random("ASSERT")?,
            "step_id": attempt.step,
            "step_attempt_id": attempt.id,
            "kind": check.assertion.name(),
            "expected": match check.expected {
                argus_core::yaml::Value::Null => said(Value::Null),
                _ => hidden("assertion_value"),
            },
            "result": match result {
                CheckResult::Passed => "passed",
                CheckResult::Failed => "failed",
                CheckResult::Error => "error",
            },
            "method": "deterministic.adapter_observation",
            "observation_id": attempt.seen,
            "actual": left_out(true, "target_generated"),
            "required": true,
            "requirement": null,
        });
        self.write(
            EventKind::AssertionEvaluated,
            json!({"assertion": assertion}),
        )
    }

    /// Something looks wrong in the application. `finder` is what noticed it, such as `model`
    /// or `crash`. The answer is the name of the finding.
    ///
    /// # Errors
    /// As above.
    pub fn finding(&mut self, finder: &str, severity: &str) -> Result<String, EvidenceError> {
        let attempt = self.attempt.as_ref().ok_or_else(no_attempt)?;
        let id = ids::random("FINDING")?;
        let seen: Vec<&String> = attempt.seen.iter().collect();
        let finding = json!({
            "finding_id": id,
            "title": left_out(true, "finding_text"),
            "description": left_out(true, "finding_text"),
            "evidence_refs": seen,
            "classification_source": known(finder, &FINDERS, "runtime"),
            "classification": known(severity, &SEVERITIES, "unclassified"),
        });
        self.write(EventKind::FindingRecorded, json!({"finding": finding}))?;
        Ok(id)
    }

    /// Keep a picture (PNG) of a failure or a finding. It stays in the folder of the run.
    ///
    /// # Errors
    /// As above.
    pub fn picture(&mut self, picture: &[u8], of: Shows<'_>) -> Result<(), EvidenceError> {
        if picture.len() > LARGEST_PICTURE {
            return self.no_picture(NoPicture::TooLarge, of);
        }
        let id = ids::random("ART")?;
        let mut record = self.writer.keep_picture(&id, picture)?;
        record["artifact_id"] = id.into();
        for (name, value) in [
            ("kind", "screenshot"),
            ("sensitivity", of.name()),
            ("capture_policy", PICTURES),
            ("protection_state", "protected_ref"),
            ("access_policy", "ates.host-filesystem-protected-v1"),
            ("retention_policy", "ates.run-retention-v1"),
            ("authorization_ref", "auth://ates/host-filesystem"),
        ] {
            record[name] = value.into();
        }
        let reference = ids::random_digits()?;
        record["protected_ref"] = format!("protected://ates/{reference}").into();
        let picture = self.belongs_to(of, json!({"artifact": record}));
        self.write(EventKind::CheckpointCaptured, picture)
    }

    /// What a picture shows, and when.
    fn belongs_to(&self, of: Shows<'_>, mut picture: Value) -> Value {
        picture["context"] = of.name().into();
        picture["step_attempt_id"] = self.attempt.as_ref().map(|attempt| &*attempt.id).into();
        if let Shows::Finding(finding) = of {
            picture["finding_id"] = finding.into();
        }
        picture
    }

    /// There is no picture of a failure or a finding.
    ///
    /// # Errors
    /// As above.
    pub fn no_picture(&mut self, why: NoPicture, of: Shows<'_>) -> Result<(), EvidenceError> {
        let reason = match why {
            NoPicture::NotShown => "artifact.screenshot_unavailable",
            NoPicture::NotSeen => "artifact.screenshot_observation_failed",
            NoPicture::TooLarge => "artifact.too_large",
        };
        let picture = json!({
            "artifact_id": ids::random("ART")?,
            "kind": "screenshot",
            "capture_policy": PICTURES,
            "reason": reason,
        });
        let picture = self.belongs_to(of, picture);
        self.write(EventKind::ArtifactSuppressed, picture)
    }

    /// End the run and seal its evidence. `found` is what it found: `pass`, `fail` or
    /// `error`.
    ///
    /// # Errors
    /// As above, or the events don't fit together.
    pub fn finish(mut self, reason: &str, found: &str) -> Result<Sealed, EvidenceError> {
        if self.attempt.is_some() {
            self.end(AttemptEnd::Error)?;
        }
        self.write(EventKind::EnvironmentReleased, json!({}))?;
        self.write(
            EventKind::RunMarkedIncomplete,
            json!({"reason": reason, "execution_result": found}),
        )?;
        self.writer.finish()
    }
}

impl Shows<'_> {
    fn name(self) -> &'static str {
        match self {
            Self::Failure => "failure_screenshot",
            Self::Finding(_) => "finding_screenshot",
        }
    }
}

impl Attempt {
    fn record(&self, status: &str, ended: Option<String>) -> Value {
        json!({"attempt": {
            "step_attempt_id": self.id,
            "step_id": self.step,
            "attempt": self.number,
            "status": status,
            "started_at": self.began,
            "ended_at": ended,
            "retry_reason": (self.number > 1).then(|| hidden("retry_reason")),
        }})
    }
}

impl Proposed {
    fn record(&self, kind: &str, parameters: Map<String, Value>) -> Value {
        json!({"action": {
            "action_id": self.id,
            "step_id": self.step,
            "step_attempt_id": self.attempt,
            "action_type": kind,
            "parameters": parameters,
            "operation_id": self.operation,
        }})
    }
}

/// The parts of an action that evidence names. `None` if there is no such action.
fn parameters(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "click" | "double_click" | "right_click" => &["element_id", "x", "y"],
        "type" => &["text", "element_id"],
        "key" => &["keys"],
        "scroll" => &["direction", "amount"],
        "menu" => &["path"],
        "wait" => &["seconds"],
        "done" => &["success"],
        "navigate" => &["url"],
        "run" | "execute" => &["command"],
        "report_bug" => &["title", "severity", "expected", "actual", "why"],
        _ => return None,
    })
}

/// Whether a part says nothing about the application or the test.
fn can_be_said(kind: &Kind, name: &str, value: &Value) -> bool {
    match kind {
        Kind::Click(..) => true,
        Kind::Type { .. } => name == "element_id",
        Kind::Key(chord) => !types_a_letter(chord),
        Kind::Scroll { .. } | Kind::Wait { .. } | Kind::Done { .. } => true,
        Kind::ReportBug => {
            let levels = ["low", "medium", "high", "critical"];
            name == "severity" && value.as_str().is_some_and(|level| levels.contains(&level))
        }
        Kind::Menu(_) | Kind::Navigate(_) | Kind::Run(_) => false,
    }
}

/// A single key can be one of a password.
fn types_a_letter(chord: &KeyChord) -> bool {
    let signs = [
        "space",
        "minus",
        "equals",
        "comma",
        "period",
        "slash",
        "semicolon",
        "quote",
        "backquote",
        "bracketleft",
        "bracketright",
        "backslash",
    ];
    let key = chord.key();
    let is_sign = (key.len() == 1 && key.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        || signs.contains(&key);
    is_sign && !chord.ctrl() && !chord.alt()
}
