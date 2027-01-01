//! What the events of a run say, with every part checked.
//!
//! A record has only known parts. Something else in it may be text that nobody has looked
//! through for secrets, so evidence with it is refused.

use argus_core::python::strip;
use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::event::read_time;
use crate::ids::is_id;
use crate::{EvidenceError, RunId, json};

type Checked<T> = Result<T, EvidenceError>;

/// The parts of a record.
#[derive(Clone, Copy)]
pub(crate) struct Fields<'a> {
    record: &'a Map<String, Value>,
    label: &'static str,
}

impl<'a> Fields<'a> {
    /// A record with no other parts than these. Each of them may be missing.
    pub(crate) fn of(
        record: &'a Map<String, Value>,
        label: &'static str,
        known: &[&str],
    ) -> Checked<Self> {
        match record.keys().find(|name| !known.contains(&name.as_str())) {
            Some(name) => Err(EvidenceError::NotGenuine(format!(
                "{label} has an unexpected field {name}"
            ))),
            None => Ok(Self { record, label }),
        }
    }

    /// A record with exactly these parts.
    pub(crate) fn exactly(
        record: &'a Map<String, Value>,
        label: &'static str,
        known: &[&str],
    ) -> Checked<Self> {
        let fields = Self::of(record, label, known)?;
        match known.iter().find(|name| !record.contains_key(**name)) {
            Some(name) => Err(fields.wrong(name)),
            None => Ok(fields),
        }
    }

    pub(crate) fn wrong(&self, name: &str) -> EvidenceError {
        EvidenceError::NotGenuine(format!("{} has no valid {name}", self.label))
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        self.record.contains_key(name)
    }

    /// A part. `None` if it is missing or `null`.
    pub(crate) fn get(&self, name: &str) -> Option<&'a Value> {
        self.record.get(name).filter(|value| !value.is_null())
    }

    pub(crate) fn object(&self, name: &str) -> Checked<&'a Map<String, Value>> {
        let object = self.get(name).and_then(Value::as_object);
        object.ok_or_else(|| self.wrong(name))
    }

    /// Text that isn't empty.
    pub(crate) fn text(&self, name: &str) -> Checked<&'a str> {
        let text = self.get(name).and_then(Value::as_str);
        let text = text.filter(|text| !strip(text).is_empty());
        text.ok_or_else(|| self.wrong(name))
    }

    /// A short word for programs, such as `browser` or `ates-privacy-v1`. Reports show it as it
    /// is, so nothing else may hide in it.
    pub(crate) fn code(&self, name: &str) -> Checked<&'a str> {
        let code = self.get(name).and_then(Value::as_str);
        code.filter(|code| is_code(code))
            .ok_or_else(|| self.wrong(name))
    }

    pub(crate) fn id(&self, name: &str, prefix: &str) -> Checked<&'a str> {
        let id = self.get(name).and_then(Value::as_str);
        id.filter(|id| is_id(id, prefix))
            .ok_or_else(|| self.wrong(name))
    }

    /// A whole number from 1.
    pub(crate) fn number(&self, name: &str) -> Checked<u64> {
        let number = self.get(name).and_then(Value::as_u64);
        number
            .filter(|number| *number > 0)
            .ok_or_else(|| self.wrong(name))
    }

    pub(crate) fn flag(&self, name: &str) -> Checked<bool> {
        let flag = self.get(name).and_then(Value::as_bool);
        flag.ok_or_else(|| self.wrong(name))
    }

    pub(crate) fn time(&self, name: &str) -> Checked<Timestamp> {
        let time = self.get(name).and_then(Value::as_str).and_then(read_time);
        time.ok_or_else(|| self.wrong(name))
    }

    /// One of a few words.
    pub(crate) fn word<T: Copy>(&self, name: &str, words: &[(&str, T)]) -> Checked<T> {
        let text = self.get(name).and_then(Value::as_str);
        let found = words.iter().find(|(word, _)| Some(*word) == text);
        found
            .map(|(_, value)| *value)
            .ok_or_else(|| self.wrong(name))
    }

    /// Texts that aren't empty. None of them if the part is missing.
    fn texts(&self, name: &str) -> Checked<Vec<&'a str>> {
        let Some(value) = self.record.get(name) else {
            return Ok(Vec::new());
        };
        let texts = value.as_array().and_then(|items| {
            let text = |item: &'a Value| item.as_str().filter(|text| !strip(text).is_empty());
            items.iter().map(text).collect()
        });
        texts.ok_or_else(|| self.wrong(name))
    }

    pub(crate) fn evidence(&self, name: &str) -> Checked<Evidence<'a>> {
        Evidence::read(self.object(name)?).ok_or_else(|| self.wrong(name))
    }

    /// Several values with names.
    fn evidences(&self, name: &str) -> Checked<Vec<(&'a str, Evidence<'a>)>> {
        let values = self.object(name)?.iter();
        let values = values.map(|(name, value)| {
            let value = value.as_object().and_then(Evidence::read);
            Some((name.as_str(), value?))
        });
        values
            .collect::<Option<_>>()
            .ok_or_else(|| self.wrong(name))
    }

    /// Something that may be missing or `null`, and otherwise has to be right.
    pub(crate) fn maybe<T>(
        &self,
        name: &str,
        read: impl FnOnce(&Self, &str) -> Checked<T>,
    ) -> Checked<Option<T>> {
        self.get(name).map(|_| read(self, name)).transpose()
    }
}

/// What may be kept of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Disposition {
    /// The value itself.
    Safe,
    /// That there was one.
    Redacted,
    /// Not even that.
    Suppressed,
    /// Where it is kept apart from the evidence.
    Protected,
}

const DISPOSITIONS: [(&str, Disposition); 4] = [
    ("safe", Disposition::Safe),
    ("redacted", Disposition::Redacted),
    ("suppressed", Disposition::Suppressed),
    ("protected_ref", Disposition::Protected),
];

/// A value from the test or from the application, as far as it may be kept.
#[derive(Debug, Clone)]
pub(crate) struct Evidence<'a> {
    disposition: Disposition,
    value: &'a Value,
    reason: Option<&'a str>,
    secrets: Vec<&'a str>,
    protected: Option<&'a str>,
}

impl PartialEq for Evidence<'_> {
    fn eq(&self, other: &Self) -> bool {
        // Two values are the same if they are written in the same way.
        self.disposition == other.disposition
            && json::canonical(self.value) == json::canonical(other.value)
            && (self.reason, self.protected) == (other.reason, other.protected)
            && self.secrets == other.secrets
    }
}

impl<'a> Evidence<'a> {
    pub(crate) const FIELDS: [&'static str; 5] = [
        "disposition",
        "value",
        "reason",
        "secret_refs",
        "protected_ref",
    ];

    pub(crate) fn read(record: &'a Map<String, Value>) -> Option<Self> {
        let fields = Fields::of(record, "evidence", &Self::FIELDS).ok()?;
        let disposition = fields.word("disposition", &DISPOSITIONS).ok()?;
        let value = record.get("value").unwrap_or(&Value::Null);
        let reason = fields.maybe("reason", Fields::text).ok()?;
        let protected = fields.maybe("protected_ref", Fields::text).ok()?;
        let is_right = match disposition {
            Disposition::Safe => reason.is_none() && protected.is_none(),
            _ if !reason.is_some_and(is_reason) => false,
            Disposition::Redacted => value == "<redacted>" && protected.is_none(),
            Disposition::Suppressed => value.is_null() && protected.is_none(),
            Disposition::Protected => value.is_null() && protected.is_some(),
        };
        is_right.then_some(Self {
            disposition,
            value,
            reason,
            secrets: fields.texts("secret_refs").ok()?,
            protected,
        })
    }

    /// The value, if it may be kept.
    pub(crate) fn safe(&self) -> Option<&'a Value> {
        (self.disposition == Disposition::Safe).then_some(self.value)
    }

    /// Whether it is nothing but this text.
    pub(crate) fn is_text(&self, text: &str) -> bool {
        self.safe().is_some_and(|value| value == text) && self.secrets.is_empty()
    }
}

/// A word with a kind, such as `privacy.target_value`.
fn is_reason(text: &str) -> bool {
    let rest = |byte: u8| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
    };
    text.len() <= 64
        && text.starts_with(|ch: char| ch.is_ascii_lowercase())
        && text.bytes().all(rest)
}

pub(crate) fn is_code(text: &str) -> bool {
    let rest = |byte: u8| byte.is_ascii_alphanumeric() || b"._@:/+#~-".contains(&byte);
    text.len() <= 128
        && text.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        && text.bytes().all(rest)
}

/// Letters, digits and `_` after a letter, up to a length.
pub(crate) fn is_word(text: &str, longest: usize) -> bool {
    let rest = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
    text.len() <= longest
        && text.starts_with(|ch: char| ch.is_ascii_lowercase())
        && text.bytes().all(rest)
}

/// What was true of a source when the run began.
fn commitment(fields: &Fields<'_>, name: &str) -> Checked<()> {
    let known = [
        "method",
        "value",
        "canonicalization_profile",
        "verification_ref",
    ];
    let parts = Fields::of(fields.object(name)?, "commitment", &known)?;
    parts.text("method")?;
    parts.text("value")?;
    parts.maybe("canonicalization_profile", Fields::text)?;
    parts.maybe("verification_ref", Fields::text)?;
    Ok(())
}

/// The same, written with every part.
fn whole_commitment(fields: &Fields<'_>, name: &str) -> Checked<()> {
    commitment(fields, name)?;
    match fields.object(name)?.len() {
        4 => Ok(()),
        _ => Err(fields.wrong(name)),
    }
}

/// What a run does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunKind {
    /// It follows the steps of a test.
    Scripted,
    /// A model looks around on its own.
    Roam,
    /// It makes the image of a Capsule.
    ImageBuild,
}

/// What runs, where and with which model.
pub(crate) struct Run<'a> {
    pub(crate) kind: RunKind,
    pub(crate) environment: &'a str,
}

impl<'a> Run<'a> {
    pub(crate) fn read(value: &'a Map<String, Value>, run: &RunId) -> Checked<Self> {
        let known = [
            "run_id",
            "execution_kind",
            "source",
            "started_at",
            "argus_version",
            "adapter_type",
            "environment_type",
            "evidence_profile",
            "configuration_commitment",
            "provider",
            "model_provider",
            "model",
        ];
        let fields = Fields::exactly(value, "run record", &known)?;
        if fields.id("run_id", "RUN")? != run.as_str() {
            return Err(fields.wrong("run_id"));
        }
        let kinds = [
            ("scripted", RunKind::Scripted),
            ("roam", RunKind::Roam),
            ("provisioning", RunKind::ImageBuild),
        ];
        let kind = fields.word("execution_kind", &kinds)?;
        fields.time("started_at")?;
        fields.text("argus_version")?;
        fields.code("evidence_profile")?;
        let adapter = fields.code("adapter_type")?;
        let provider = fields.maybe("provider", Fields::code)?;
        let model_provider = fields.maybe("model_provider", Fields::code)?;
        let model = fields.maybe("model", Fields::text)?;
        whole_commitment(&fields, "configuration_commitment")?;
        let environment = fields.code("environment_type")?;

        let source = fields.object("source")?;
        match kind {
            RunKind::Scripted => scripted(source)?,
            RunKind::Roam => roam(source)?,
            RunKind::ImageBuild => {
                let builder = image_build(source)?;
                let is_right = adapter == "provisioning"
                    && environment == "provisioning"
                    && provider == Some(builder)
                    && model_provider.is_none()
                    && model.is_none();
                if !is_right {
                    return Err(fields.wrong("source"));
                }
            }
        }
        Ok(Self { kind, environment })
    }
}

fn source_kind(source: &Fields<'_>, kind: &str) -> Checked<()> {
    source.word("kind", &[(kind, ())])
}

fn scripted(source: &Map<String, Value>) -> Checked<()> {
    let known = ["kind", "test_case_id", "commitment"];
    let source = Fields::exactly(source, "test", &known)?;
    source_kind(&source, "test_spec")?;
    source.text("test_case_id")?;
    whole_commitment(&source, "commitment")
}

fn roam(source: &Map<String, Value>) -> Checked<()> {
    let known = [
        "kind",
        "objective_present",
        "objective_commitment",
        "config_commitment",
        "policy_ref",
    ];
    let source = Fields::exactly(source, "roam session", &known)?;
    source_kind(&source, "roam_session")?;
    let whole = |source: &Fields<'_>, name: &str| whole_commitment(source, name);
    let objective = source.maybe("objective_commitment", whole)?.is_some();
    let config = source.maybe("config_commitment", whole)?.is_some();
    let policy = source.maybe("policy_ref", Fields::code)?.is_some();
    if source.flag("objective_present")? != objective {
        return Err(source.wrong("objective_commitment"));
    }
    if !(objective || config || policy) {
        return Err(source.wrong("config_commitment"));
    }
    Ok(())
}

/// What an image is made of. The answer is who makes it.
fn image_build(source: &Map<String, Value>) -> Checked<&str> {
    let known = [
        "kind",
        "environment_id",
        "definition_sha256",
        "source_sha256",
        "provider",
        "image_format",
        "architecture",
        "machine",
    ];
    let source = Fields::exactly(source, "image build", &known)?;
    source_kind(&source, "os_environment")?;
    for name in ["definition_sha256", "source_sha256"] {
        if !is_digest(source.text(name)?) {
            return Err(source.wrong(name));
        }
    }
    let id = source.text("environment_id")?.strip_prefix("env-sha256-");
    if id != Some(source.text("definition_sha256")?) {
        return Err(source.wrong("environment_id"));
    }
    let builder = source.text("provider")?;
    if !is_word(&builder.replace('-', "_"), 64) {
        return Err(source.wrong("provider"));
    }
    let same = |names: &[&'static str]| -> Vec<(&'static str, ())> {
        names.iter().map(|name| (*name, ())).collect()
    };
    source.word("image_format", &same(&["vhdx", "qcow2", "raw"]))?;
    source.word("architecture", &same(&["x86_64", "aarch64"]))?;

    let known = [
        "architecture",
        "cpu_count",
        "memory_mb",
        "firmware",
        "secure_boot",
        "tpm_version",
        "disk_size_gib",
        "disk_bus",
        "network_mode",
    ];
    let machine = Fields::exactly(source.object("machine")?, "machine", &known)?;
    if machine.get("architecture") != source.get("architecture") {
        return Err(machine.wrong("architecture"));
    }
    for name in ["cpu_count", "memory_mb", "disk_size_gib"] {
        machine.number(name)?;
    }
    machine.word("firmware", &same(&["bios", "uefi"]))?;
    let buses = ["ide", "sata", "scsi", "virtio", "nvme"];
    machine.word("disk_bus", &same(&buses))?;
    machine.word("network_mode", &same(&["isolated", "host_only"]))?;
    let tpm = same(&["1.2", "2.0"]);
    machine.maybe("tpm_version", |machine, name| machine.word(name, &tpm))?;
    if machine.flag("secure_boot")? && machine.text("firmware")? != "uefi" {
        return Err(machine.wrong("secure_boot"));
    }
    Ok(builder)
}

/// A SHA-256 digest without anything before it.
pub(crate) fn is_digest(text: &str) -> bool {
    is_hex(text, 64)
}

fn is_hex(text: &str, length: usize) -> bool {
    let digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    text.len() == length && text.bytes().all(digit)
}

/// A step as the test has it.
pub(crate) struct Step<'a> {
    pub(crate) id: &'a str,
    pub(crate) kind: &'a str,
    /// What it says. `None` if the evidence doesn't have it, which is an error of the run.
    pub(crate) instruction: Option<Evidence<'a>>,
}

impl<'a> Step<'a> {
    pub(crate) fn read(value: &'a Value) -> Checked<Self> {
        let record = value.as_object();
        let record = record.ok_or_else(|| EvidenceError::not_genuine("a step is no object"))?;
        let fields = Fields::of(record, "step", &["step_id", "instruction", "kind"])?;
        Ok(Self {
            id: fields.id("step_id", "STEP")?,
            kind: fields.text("kind")?,
            instruction: if fields.has("instruction") {
                Some(fields.evidence("instruction")?)
            } else {
                None
            },
        })
    }
}

/// How a try of a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttemptStatus {
    Running,
    Passed,
    Failed,
    Error,
    Cancelled,
    Unknown,
}

/// One try of a step.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Attempt<'a> {
    pub(crate) id: &'a str,
    pub(crate) step: &'a str,
    /// 1 for the first one.
    pub(crate) number: u64,
    pub(crate) status: AttemptStatus,
    pub(crate) started_at: Timestamp,
    pub(crate) ended_at: Option<Timestamp>,
    pub(crate) retry_reason: Option<Evidence<'a>>,
}

impl<'a> Attempt<'a> {
    pub(crate) fn read(payload: &'a Map<String, Value>) -> Checked<Self> {
        let known = [
            "step_attempt_id",
            "step_id",
            "attempt",
            "status",
            "started_at",
            "ended_at",
            "retry_reason",
        ];
        let event = Fields::of(payload, "event", &["attempt"])?;
        let fields = Fields::of(event.object("attempt")?, "step attempt", &known)?;
        let statuses = [
            ("running", AttemptStatus::Running),
            ("passed", AttemptStatus::Passed),
            ("failed", AttemptStatus::Failed),
            ("error", AttemptStatus::Error),
            ("cancelled", AttemptStatus::Cancelled),
            ("outcome_unknown", AttemptStatus::Unknown),
        ];
        let attempt = Self {
            id: fields.id("step_attempt_id", "STEPATT")?,
            step: fields.id("step_id", "STEP")?,
            number: fields.number("attempt")?,
            status: fields.word("status", &statuses)?,
            started_at: fields.time("started_at")?,
            ended_at: fields.maybe("ended_at", Fields::time)?,
            retry_reason: fields.maybe("retry_reason", Fields::evidence)?,
        };
        let is_ended = attempt.status != AttemptStatus::Running;
        if attempt.ended_at.is_some() != is_ended
            || attempt.ended_at.is_some_and(|end| end < attempt.started_at)
        {
            return Err(fields.wrong("ended_at"));
        }
        let has_reason = attempt.retry_reason.as_ref().is_some_and(|reason| {
            let text = reason.safe().map(|value| value.as_str().map(strip));
            text.is_none_or(|text| text.is_some_and(|text| !text.is_empty()))
        });
        if attempt.retry_reason.is_some() != has_reason || has_reason != (attempt.number > 1) {
            return Err(fields.wrong("retry_reason"));
        }
        Ok(attempt)
    }

    /// Whether this is how `start` ended.
    pub(crate) fn ends(&self, start: &Self) -> bool {
        (self.id, self.step, self.number, self.started_at)
            == (start.id, start.step, start.number, start.started_at)
            && self.retry_reason == start.retry_reason
    }
}

/// Something that the model wants to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Action<'a> {
    pub(crate) id: &'a str,
    pub(crate) step: &'a str,
    pub(crate) attempt: &'a str,
    kind: &'a str,
    parameters: Vec<(&'a str, Evidence<'a>)>,
    pub(crate) operation: Option<&'a str>,
}

impl<'a> Action<'a> {
    pub(crate) fn read(payload: &'a Map<String, Value>) -> Checked<Self> {
        let known = [
            "action_id",
            "step_id",
            "step_attempt_id",
            "action_type",
            "parameters",
            "operation_id",
        ];
        let event = Fields::of(payload, "event", &["action"])?;
        let fields = Fields::of(event.object("action")?, "action", &known)?;
        let mut parameters = fields.evidences("parameters")?;
        parameters.sort_unstable_by_key(|(name, _)| *name);
        let kind = fields.text("action_type")?;
        let known = parameters_of(kind).ok_or_else(|| fields.wrong("action_type"))?;
        if parameters.iter().any(|(name, _)| !known.contains(name)) {
            return Err(fields.wrong("parameters"));
        }
        Ok(Self {
            id: fields.id("action_id", "ACTION")?,
            step: fields.id("step_id", "STEP")?,
            attempt: fields.id("step_attempt_id", "STEPATT")?,
            kind,
            parameters,
            operation: fields.maybe("operation_id", |fields, name| fields.id(name, "ACTOP"))?,
        })
    }

    /// Whether only the values in it may differ.
    pub(crate) fn is_same_action(&self, other: &Self) -> bool {
        (self.id, self.step, self.attempt, self.kind, self.operation)
            == (
                other.id,
                other.step,
                other.attempt,
                other.kind,
                other.operation,
            )
    }
}

/// The parameters that a kind of action can have. `None` if there is no such action.
fn parameters_of(kind: &str) -> Option<&'static [&'static str]> {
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
        "toggle" => &["enabled"],
        // What the model answered was no action.
        "invalid" => &[],
        _ => return None,
    })
}

const FACTS: [&str; 16] = [
    "process_alive",
    "element_count",
    "dialog_count",
    "has_error",
    "has_stdout",
    "has_stderr",
    "has_url",
    "screenshot_present",
    "window_title",
    "ui_tree",
    "dialogs",
    "error",
    "stdout",
    "stderr",
    "url",
    "image_sha256",
];

/// What Argus saw.
pub(crate) struct Observation<'a> {
    pub(crate) id: &'a str,
    pub(crate) attempt: &'a str,
    pub(crate) source: &'a str,
    pub(crate) policy: &'a str,
    pub(crate) facts: Vec<(&'a str, Evidence<'a>)>,
}

impl<'a> Observation<'a> {
    pub(crate) fn read(payload: &'a Map<String, Value>) -> Checked<Self> {
        let known = [
            "observation_id",
            "step_attempt_id",
            "source",
            "captured_at",
            "capture_policy",
            "facts",
        ];
        let event = Fields::of(payload, "event", &["observation"])?;
        let fields = Fields::of(event.object("observation")?, "observation", &known)?;
        fields.time("captured_at")?;
        let facts = fields.evidences("facts")?;
        if facts.iter().any(|(name, _)| !FACTS.contains(name)) {
            return Err(fields.wrong("facts"));
        }
        Ok(Self {
            id: fields.id("observation_id", "OBS")?,
            attempt: fields.id("step_attempt_id", "STEPATT")?,
            source: fields.code("source")?,
            policy: fields.code("capture_policy")?,
            facts,
        })
    }
}

/// What a check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckResult {
    Passed,
    Failed,
    Error,
    Skipped,
    Unevaluated,
}

/// A check of a step.
pub(crate) struct Check<'a> {
    pub(crate) id: &'a str,
    pub(crate) step: &'a str,
    pub(crate) attempt: &'a str,
    pub(crate) observation: Option<&'a str>,
    pub(crate) result: CheckResult,
    /// Whether the result of the run hangs on it.
    pub(crate) required: bool,
}

impl<'a> Check<'a> {
    pub(crate) fn read(payload: &'a Map<String, Value>) -> Checked<Self> {
        let known = [
            "assertion_id",
            "step_id",
            "step_attempt_id",
            "kind",
            "expected",
            "result",
            "method",
            "observation_id",
            "actual",
            "required",
            "requirement",
        ];
        let event = Fields::of(payload, "event", &["assertion"])?;
        let fields = Fields::of(event.object("assertion")?, "assertion", &known)?;
        fields.text("kind")?;
        fields.text("method")?;
        fields.evidence("expected")?;
        fields.maybe("actual", Fields::evidence)?;
        fields.maybe("requirement", requirement)?;
        let results = [
            ("passed", CheckResult::Passed),
            ("failed", CheckResult::Failed),
            ("error", CheckResult::Error),
            ("skipped", CheckResult::Skipped),
            ("unevaluated", CheckResult::Unevaluated),
        ];
        Ok(Self {
            id: fields.id("assertion_id", "ASSERT")?,
            step: fields.id("step_id", "STEP")?,
            attempt: fields.id("step_attempt_id", "STEPATT")?,
            observation: fields.maybe("observation_id", |fields, name| fields.id(name, "OBS"))?,
            result: fields.word("result", &results)?,
            required: !fields.has("required") || fields.flag("required")?,
        })
    }
}

/// Where a check comes from.
fn requirement(fields: &Fields<'_>, name: &str) -> Checked<()> {
    let known = [
        "requirement_id",
        "source_system",
        "version",
        "source_revision",
        "commitment",
    ];
    let parts = Fields::of(fields.object(name)?, "requirement", &known)?;
    parts.text("requirement_id")?;
    parts.text("source_system")?;
    let version = parts.maybe("version", Fields::text)?.is_some();
    let revision = parts.maybe("source_revision", Fields::text)?.is_some();
    let commitment = parts.maybe("commitment", commitment)?.is_some();
    if version || revision || commitment {
        Ok(())
    } else {
        Err(parts.wrong("version"))
    }
}

/// Something about the application that looks wrong.
pub(crate) struct Finding<'a> {
    pub(crate) id: &'a str,
    /// The observations and the kept files that show it.
    pub(crate) shown_by: Vec<&'a str>,
}

impl<'a> Finding<'a> {
    pub(crate) fn read(payload: &'a Map<String, Value>) -> Checked<Self> {
        let known = [
            "finding_id",
            "title",
            "description",
            "evidence_refs",
            "classification_source",
            "classification",
        ];
        let event = Fields::of(payload, "event", &["finding"])?;
        let fields = Fields::of(event.object("finding")?, "finding", &known)?;
        fields.evidence("title")?;
        fields.evidence("description")?;
        for name in ["classification_source", "classification"] {
            if fields.has(name) {
                fields.code(name)?;
            }
        }
        Ok(Self {
            id: fields.id("finding_id", "FINDING")?,
            shown_by: fields.texts("evidence_refs")?,
        })
    }
}

/// Why a picture or a file was kept, or was not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Occasion {
    /// A step failed.
    Failure,
    /// It shows a finding.
    Finding,
    /// The test asks for a picture.
    Checkpoint,
    /// The test asks for a file.
    File,
}

const OCCASIONS: [(&str, Occasion); 4] = [
    ("failure_screenshot", Occasion::Failure),
    ("finding_screenshot", Occasion::Finding),
    ("checkpoint_screenshot", Occasion::Checkpoint),
    ("collected_file", Occasion::File),
];

/// A picture or a file, kept or not.
pub(crate) struct File<'a> {
    pub(crate) id: &'a str,
    /// Where it is. `None` if it was not kept.
    pub(crate) path: Option<&'a str>,
    pub(crate) attempt: Option<&'a str>,
    pub(crate) finding: Option<&'a str>,
    /// Its place among the files that the test asks for.
    pub(crate) number: Option<u64>,
}

impl<'a> File<'a> {
    /// A picture that was kept.
    pub(crate) fn picture(payload: &'a Map<String, Value>) -> Checked<Self> {
        let known = ["artifact", "context", "step_attempt_id", "finding_id"];
        let fields = Fields::of(payload, "checkpoint", &known)?;
        let occasion = fields.word("context", &OCCASIONS)?;
        let finding = finding(&fields)?;
        if occasion == Occasion::File {
            return Err(fields.wrong("context"));
        }
        if (occasion == Occasion::Finding) != finding.is_some() {
            return Err(fields.wrong("finding_id"));
        }
        if !fields.has("step_attempt_id") {
            return Err(fields.wrong("step_attempt_id"));
        }
        let (id, path) = kept(&fields)?;
        Ok(Self {
            id,
            path: Some(path),
            attempt: attempt(&fields)?,
            finding,
            number: None,
        })
    }

    /// A file that was kept.
    pub(crate) fn collected(payload: &'a Map<String, Value>) -> Checked<Self> {
        let known = ["artifact", "collection_ordinal"];
        let fields = Fields::of(payload, "collected file", &known)?;
        let (id, path) = kept(&fields)?;
        Ok(Self {
            id,
            path: Some(path),
            attempt: None,
            finding: None,
            number: Some(fields.number("collection_ordinal")?),
        })
    }

    /// A picture or a file that was not kept.
    pub(crate) fn suppressed(payload: &'a Map<String, Value>) -> Checked<Self> {
        let known = [
            "artifact_id",
            "context",
            "kind",
            "capture_policy",
            "reason",
            "step_attempt_id",
            "finding_id",
            "collection_ordinal",
        ];
        let reasons = [
            ("artifact.capture_unavailable", ()),
            ("artifact.collection_aborted", ()),
            ("artifact.policy_suppressed", ()),
            ("artifact.sanitized_too_large", ()),
            ("artifact.screenshot_observation_failed", ()),
            ("artifact.screenshot_unavailable", ()),
            ("artifact.too_large", ()),
        ];
        let fields = Fields::of(payload, "suppressed file", &known)?;
        fields.word("reason", &reasons)?;
        // The policy may end with a digest of its settings.
        let policy = fields.text("capture_policy")?;
        let (name, digest) = policy.rsplit_once('.').unwrap_or((policy, ""));
        if !is_reason(policy) && !(is_reason(name) && is_hex(digest, 12)) {
            return Err(fields.wrong("capture_policy"));
        }
        if !fields.has("step_attempt_id") {
            return Err(fields.wrong("step_attempt_id"));
        }
        let kinds = [("screenshot", false), ("collected_file", true)];
        let is_file = fields.word("kind", &kinds)?;
        let occasion = fields.word("context", &OCCASIONS)?;
        let number = fields.maybe("collection_ordinal", Fields::number)?;
        let finding = finding(&fields)?;
        if (occasion == Occasion::File) != is_file || number.is_some() != is_file {
            return Err(fields.wrong("collection_ordinal"));
        }
        if is_file && finding.is_some() {
            return Err(fields.wrong("finding_id"));
        }
        Ok(Self {
            id: fields.id("artifact_id", "ART")?,
            path: None,
            attempt: attempt(&fields)?,
            finding,
            number,
        })
    }
}

fn attempt<'a>(fields: &Fields<'a>) -> Checked<Option<&'a str>> {
    fields.maybe("step_attempt_id", |fields, name| fields.id(name, "STEPATT"))
}

fn finding<'a>(fields: &Fields<'a>) -> Checked<Option<&'a str>> {
    fields.maybe("finding_id", |fields, name| fields.id(name, "FINDING"))
}

/// Name and path of a file that was kept.
fn kept<'a>(fields: &Fields<'a>) -> Checked<(&'a str, &'a str)> {
    let known = [
        "artifact_id",
        "kind",
        "path",
        "sensitivity",
        "capture_policy",
        "content_digest",
        "size_bytes",
        "protection_state",
        "protected_ref",
        "access_policy",
        "retention_policy",
        "authorization_ref",
    ];
    let file = Fields::of(fields.object("artifact")?, "kept file", &known)?;
    for name in ["kind", "sensitivity", "capture_policy"] {
        file.code(name)?;
    }
    commitment(&file, "content_digest")?;
    if file.get("size_bytes").and_then(Value::as_u64).is_none() {
        return Err(file.wrong("size_bytes"));
    }
    let state = file.word("protection_state", &DISPOSITIONS)?;
    if state == Disposition::Suppressed {
        return Err(file.wrong("protection_state"));
    }
    let is_protected = state == Disposition::Protected;
    if file.maybe("protected_ref", Fields::text)?.is_some() != is_protected {
        return Err(file.wrong("protected_ref"));
    }
    for name in ["access_policy", "retention_policy", "authorization_ref"] {
        if file.maybe(name, Fields::code)?.is_some() != is_protected {
            return Err(file.wrong(name));
        }
    }
    // A digest of a file that is kept apart would tell something about it.
    let digest = file.object("content_digest")?;
    let part = |name: &str| digest.get(name).and_then(Value::as_str);
    let (method, profile, reference) = if is_protected {
        let reference = Some("secret://ates/run-artifact-hmac-key");
        ("hmac-sha256", "ates-artifact-sha256-hmac-v1", reference)
    } else {
        ("sha256", "ates-artifact-final-bytes-v1", None)
    };
    if (part("method"), part("canonicalization_profile")) != (Some(method), Some(profile))
        || part("verification_ref") != reference
    {
        return Err(file.wrong("content_digest"));
    }
    let path = file.text("path")?;
    if !is_kept_path(path) {
        return Err(file.wrong("path"));
    }
    Ok((file.id("artifact_id", "ART")?, path))
}

/// A path below `artifacts/` that means the same file on every system.
pub(crate) fn is_kept_path(path: &str) -> bool {
    let mut parts = path.split('/');
    let is_name = |part: &str| {
        let odd = |ch: char| ch.is_ascii_control() || "\\%:<>\"|?*".contains(ch);
        let stem = part.split('.').next().unwrap_or_default().to_uppercase();
        let number = |prefix: &str| {
            let rest = stem.strip_prefix(prefix);
            rest.is_some_and(|rest| {
                let mut rest = rest.chars();
                matches!(rest.next(), Some('1'..='9' | '¹' | '²' | '³')) && rest.next().is_none()
            })
        };
        let of_windows = ["CON", "PRN", "AUX", "NUL", "CLOCK$", "CONIN$", "CONOUT$"];
        !part.is_empty()
            && !part.contains(odd)
            && !part.ends_with([' ', '.'])
            && !of_windows.contains(&stem.as_str())
            && !number("COM")
            && !number("LPT")
    };
    parts.next() == Some("artifacts") && parts.clone().next().is_some() && parts.all(is_name)
}

#[cfg(test)]
mod tests {
    use super::is_kept_path;

    #[test]
    fn kept_files_stay_in_their_folder() {
        for good in [
            "artifacts/a.png",
            "artifacts/step 1/ü.png",
            "artifacts/com10",
        ] {
            assert!(is_kept_path(good), "{good}");
        }
        for bad in [
            "",
            "artifacts",
            "artifacts/",
            "/artifacts/a",
            "a.png",
            "artifacts/../run.json",
            "artifacts/./a",
            "artifacts//a",
            "artifacts\\a",
            "artifacts/a\\b",
            "artifacts/%2e",
            "artifacts/c:a",
            "artifacts/a ",
            "artifacts/a.",
            "artifacts/nul.png",
            "artifacts/COM1",
            "artifacts/lpt²",
            "artifacts/a\n",
            "artifacts/a?",
        ] {
            assert!(!is_kept_path(bad), "{bad:?}");
        }
    }
}
