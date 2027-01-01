//! Test files: `.argus/*.test.yaml`.
//!
//! A test has sentences, which a model carries out, and checks, which Argus evaluates
//! itself. A check proves the sentence directly before it (see [`crate::verdicts`]). The
//! same file means the same as in the Python version (specification C-01).

mod allowed;
mod checks;
mod condition;
mod excerpt;
mod files;

use std::fmt;
use std::path::{Path, PathBuf};

pub use allowed::Allowed;
pub(crate) use checks::Adapter;
pub use checks::unusable_checks;
pub use condition::{Condition, Wanted, Which};
pub use excerpt::Excerpt;
pub use files::{GuestPath, StageFile};

use crate::python::{format_g, strip, universal_newlines};
use crate::yaml::{self, Mapping, Value};

/// Seconds that a check waits for its condition, unless it says otherwise.
pub const DEFAULT_WITHIN_S: f64 = 5.0;
/// Longest time that a check may wait.
pub const MAX_WITHIN_S: f64 = 3600.0;

/// A test file that can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecError(String);

impl SpecError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SpecError {}

/// Part of a test that a sentence belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Before the steps.
    Setup,
    /// The test itself.
    Step,
    /// After the steps, also when they failed.
    Teardown,
}

impl Part {
    /// The name in messages and results.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Step => "step",
            Self::Teardown => "teardown",
        }
    }
}

/// What a check looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assertion {
    /// Some text of the target contains it.
    TextVisible,
    /// The title of the window contains it.
    WindowTitleContains,
    /// An element with this name and type is there.
    ElementExists,
    /// The program runs, or does not.
    ProcessRunning,
    /// A dialog with this in its title is open.
    DialogOpen,
    /// The program printed it.
    StdoutContains,
    /// The program printed it as an error.
    StderrContains,
    /// The program ended with this number.
    ExitCodeIs,
    /// The address of the page contains it.
    UrlContains,
    /// The title of the page contains it.
    PageTitleContains,
    /// No text of the target contains it.
    TextAbsent,
    /// No element with this name and type is there.
    ElementAbsent,
    /// The elements with this name and type can be used, are ticked, or hold a text.
    ElementState,
    /// There are so many elements with this name and type.
    Count,
    /// Some text of the target fits this pattern.
    TextMatches,
    /// What the program printed fits this pattern.
    StdoutMatches,
    /// What the program printed as errors fits this pattern.
    StderrMatches,
    /// The project has this file.
    FileExists,
    /// A file of the project contains a text.
    FileContains,
}

impl Assertion {
    /// Every kind, in the order of Argus's messages. The Python version knows the first ten.
    pub const ALL: [Self; 19] = [
        Self::TextVisible,
        Self::WindowTitleContains,
        Self::ElementExists,
        Self::ProcessRunning,
        Self::DialogOpen,
        Self::StdoutContains,
        Self::StderrContains,
        Self::ExitCodeIs,
        Self::UrlContains,
        Self::PageTitleContains,
        Self::TextAbsent,
        Self::ElementAbsent,
        Self::ElementState,
        Self::Count,
        Self::TextMatches,
        Self::StdoutMatches,
        Self::StderrMatches,
        Self::FileExists,
        Self::FileContains,
    ];

    /// The name in a test file.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::TextVisible => "text_visible",
            Self::WindowTitleContains => "window_title_contains",
            Self::ElementExists => "element_exists",
            Self::ProcessRunning => "process_running",
            Self::DialogOpen => "dialog_open",
            Self::StdoutContains => "stdout_contains",
            Self::StderrContains => "stderr_contains",
            Self::ExitCodeIs => "exit_code_is",
            Self::UrlContains => "url_contains",
            Self::PageTitleContains => "page_title_contains",
            Self::TextAbsent => "text_absent",
            Self::ElementAbsent => "element_absent",
            Self::ElementState => "element_state",
            Self::Count => "count",
            Self::TextMatches => "text_matches",
            Self::StdoutMatches => "stdout_matches",
            Self::StderrMatches => "stderr_matches",
            Self::FileExists => "file_exists",
            Self::FileContains => "file_contains",
        }
    }

    /// The kind with this name.
    ///
    /// # Errors
    /// There is none.
    pub fn from_name(name: &str) -> Result<Self, SpecError> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.name() == name)
            .ok_or_else(|| {
                let names = Self::ALL.map(Self::name).join(", ");
                SpecError::new(format!("unknown assertion '{name}' — supported: {names}"))
            })
    }
}

/// A condition that Argus evaluates itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    /// What it looks at.
    pub assertion: Assertion,
    /// What should be there.
    pub expected: Value,
    within: Option<f64>,
}

impl Check {
    /// A check that waits for the usual time.
    #[must_use]
    pub fn new(assertion: Assertion, expected: Value) -> Self {
        Self {
            assertion,
            expected,
            within: None,
        }
    }

    /// Wait for another time. 0 looks exactly once.
    ///
    /// # Errors
    /// The time is negative or longer than an hour.
    pub fn with_limit(self, seconds: f64) -> Result<Self, SpecError> {
        self.with_limit_value(&Value::Float(seconds))
    }

    fn with_limit_value(mut self, limit: &Value) -> Result<Self, SpecError> {
        let seconds = match limit {
            Value::Int(seconds) => Some(seconds.as_f64()),
            Value::Float(seconds) => Some(*seconds),
            _ => None,
        };
        self.within = seconds.filter(|seconds| (0.0..=MAX_WITHIN_S).contains(seconds));
        if self.within.is_none() {
            return Err(SpecError::new(format!(
                "within must be a number of seconds from 0 to {MAX_WITHIN_S:.0}, got: {}",
                limit.repr()
            )));
        }
        Ok(self)
    }

    /// The time limit that the test gives this check.
    #[must_use]
    pub fn own_limit_s(&self) -> Option<f64> {
        self.within
    }

    /// Seconds that the check waits for its condition.
    #[must_use]
    pub fn limit_s(&self) -> f64 {
        self.within.unwrap_or(DEFAULT_WITHIN_S)
    }
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.assertion.name())?;
        match &self.expected {
            Value::Map(fields) => {
                let fields: Vec<String> = fields
                    .iter()
                    .map(|(name, value)| format!("{}: {}", name.to_text(), value.to_text()))
                    .collect();
                write!(f, "{{{}}}", fields.join(", "))?;
            }
            other => f.write_str(&other.repr())?,
        }
        match self.within {
            Some(seconds) => write!(f, " (within {}s)", format_g(seconds)),
            None => Ok(()),
        }
    }
}

/// One line of a test.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Something that the model does.
    Sentence {
        /// What to do.
        text: String,
        /// Where it stands.
        part: Part,
    },
    /// Something that Argus checks.
    Check(Check),
}

impl Step {
    /// `setup`, `step`, `teardown` or `assert`.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Sentence { part, .. } => part.name(),
            Self::Check(_) => "assert",
        }
    }

    /// Whether a model carries it out. `close` at the end is built into Argus.
    #[must_use]
    pub fn needs_model(&self) -> bool {
        match self {
            Self::Sentence { text, part } => !(*part == Part::Teardown && text == "close"),
            Self::Check(_) => false,
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sentence { text, .. } => f.write_str(text),
            Self::Check(check) => check.fmt(f),
        }
    }
}

/// A test.
#[derive(Debug, Clone, PartialEq)]
pub struct TestSpec {
    /// Its name.
    pub name: String,
    /// What drives the target, such as `desktop-gui`, `browser` or `cli`.
    pub adapter: String,
    /// What to start: a program, an address or a command.
    pub launch: String,
    /// Setup, steps and teardown, in this order.
    pub steps: Vec<Step>,
    /// Its file.
    pub path: Option<PathBuf>,
    /// Whether the steps after a failure still run.
    pub continue_on_failure: bool,
    /// How often a failed step is tried again.
    pub retries: i64,
    /// Files of the project that a Capsule gets.
    pub staging: Vec<StageFile>,
    /// Files that are brought back from a Capsule.
    pub collect: Vec<GuestPath>,
    /// What the model may do beyond the target. The Python version doesn't know this part and
    /// has no such limit.
    pub allow: Allowed,
}

impl TestSpec {
    /// Read a test from a text. `path` is the file that it came from.
    ///
    /// # Errors
    /// The text is no usable test.
    pub fn parse(text: &str, path: Option<&Path>) -> Result<Self, SpecError> {
        let data = match yaml::from_str(text) {
            Ok(Value::Map(data)) => data,
            Ok(_) => return Err(SpecError::new("test file must be a YAML mapping")),
            Err(error) => return Err(SpecError::new(format!("invalid YAML: {error}"))),
        };
        let given = |name: &str| data.get(name).filter(|value| value.is_truthy());

        let no_target = || SpecError::new("test needs target: {adapter: ..., launch: ...}");
        let target = given("target")
            .and_then(Value::as_map)
            .ok_or_else(no_target)?;
        let in_target = |name: &str| target.get(name).filter(|value| value.is_truthy());
        let launch = in_target("launch").ok_or_else(no_target)?.to_text();

        let mut steps = Vec::new();
        for (name, part) in [
            ("setup", Part::Setup),
            ("steps", Part::Step),
            ("teardown", Part::Teardown),
        ] {
            if let Some(value) = given(name) {
                for item in items(name, value)? {
                    steps.push(step(&item, part)?);
                }
            }
        }
        if steps.is_empty() {
            return Err(SpecError::new("test has no steps"));
        }

        let retries = match data.get("retries") {
            None => 0,
            Some(value) => value.to_i64().ok_or_else(|| {
                SpecError::new(format!(
                    "retries must be a whole number, got: {}",
                    value.repr()
                ))
            })?,
        };
        Ok(Self {
            name: given("name").map(Value::to_text).unwrap_or_else(|| {
                let stem = path.and_then(Path::file_stem);
                stem.map_or_else(
                    || "unnamed test".to_owned(),
                    |stem| stem.to_string_lossy().into_owned(),
                )
            }),
            adapter: in_target("adapter").map_or_else(|| "desktop-gui".to_owned(), Value::to_text),
            launch,
            steps,
            path: path.map(Path::to_owned),
            continue_on_failure: data
                .get("continue_on_failure")
                .is_some_and(Value::is_truthy),
            retries,
            staging: files::staging(data.get("staging"))?,
            collect: files::collect(data.get("collect"))?,
            allow: Allowed::read(data.get("allow"))?,
        })
    }

    /// Read a test file. One that is not UTF-8 is read as Windows wrote it for a long time
    /// (code page 1252).
    ///
    /// # Errors
    /// The file can't be read or is no usable test.
    pub fn load(path: &Path) -> Result<Self, SpecError> {
        let bytes = std::fs::read(path).map_err(|error| {
            SpecError::new(format!("{} can't be read: {error}", path.display()))
        })?;
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => error.as_bytes().iter().copied().map(windows_1252).collect(),
        };
        Self::parse(&universal_newlines(&text), Some(path))
    }

    /// What somebody still has to fill in, such as `[EXPECTED TEXT]`. A test with such a place
    /// is a draft and must not run (DRF-01).
    ///
    /// An expected value has to be nothing else, because an app may print `[TODO] milk`. A
    /// sentence can hold one anywhere. So can a target, if it says what is missing: a command
    /// may pass `[TODO]` on.
    #[must_use]
    pub fn missing(&self) -> Option<&str> {
        let in_steps = self.steps.iter().find_map(|step| match step {
            Step::Sentence { text, .. } => places(text).next(),
            Step::Check(check) => is_place(&check.expected),
        });
        // `[TODO]` is as long as its word and the two brackets.
        let says_what = |place: &&str| WORDS.iter().all(|word| place.len() != word.len() + 2);
        let in_target = || places(&self.launch).find(says_what);
        in_steps.or_else(in_target)
    }

    /// Whether a model is needed to run it.
    #[must_use]
    pub fn requires_model(&self) -> bool {
        self.steps.iter().any(Step::needs_model)
    }

    /// The name of its file, or its own where it has none.
    #[must_use]
    pub fn file_name(&self) -> String {
        match self.path.as_deref().and_then(Path::file_name) {
            Some(name) => name.to_string_lossy().into_owned(),
            None => self.name.clone(),
        }
    }
}

/// What the name of a place in a draft begins with.
const WORDS: [&str; 4] = ["EXPECTED", "TODO", "REPLACE", "INSERT"];

/// The places in a text that somebody has to fill in, such as `[TODO: say how]`.
fn places(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices('[').filter_map(|(start, _)| {
        let end = start + text[start..].find(']')?;
        let inside = &text[start + 1..end];
        let is_one = WORDS.iter().any(|word| {
            let (Some(begin), Some(rest)) = (inside.get(..word.len()), inside.get(word.len()..))
            else {
                return false;
            };
            begin.eq_ignore_ascii_case(word)
                && (rest.is_empty() || rest.starts_with([' ', '_', ':', '-']))
        });
        is_one.then_some(&text[start..=end])
    })
}

/// The expected value, or a part of it, if it is only such a place.
fn is_place(expected: &Value) -> Option<&str> {
    match expected {
        Value::Str(text) => places(text).find(|place| *place == text.trim()),
        Value::Map(parts) => parts.iter().find_map(|(_, part)| is_place(part)),
        _ => None,
    }
}

/// The test files of a project, sorted by name.
#[must_use]
pub fn discover(project_dir: &Path) -> Vec<PathBuf> {
    let fold = |name: &str| {
        if cfg!(windows) {
            name.to_lowercase()
        } else {
            name.to_owned()
        }
    };
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(project_dir.join(".argus"))
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = fold(&entry.file_name().to_string_lossy());
            name.ends_with(".test.yaml").then(|| (name, entry.path()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, path)| path).collect()
}

/// What Python's `for` goes through: a text is its characters, and a mapping its keys.
fn items(name: &str, value: &Value) -> Result<Vec<Value>, SpecError> {
    Ok(match value {
        Value::Seq(items) | Value::Set(items) => items.to_vec(),
        Value::Map(entries) => entries.iter().map(|(key, _)| key.clone()).collect(),
        Value::Str(text) => text
            .chars()
            .map(|ch| Value::from(ch.encode_utf8(&mut [0; 4]) as &str))
            .collect(),
        _ => {
            return Err(SpecError::new(format!(
                "{name} must be a list, got: {}",
                value.repr()
            )));
        }
    })
}

fn step(raw: &Value, part: Part) -> Result<Step, SpecError> {
    if let Value::Str(text) = raw {
        let closes = part == Part::Teardown && strip(text).to_lowercase() == "close";
        let text = if closes {
            "close".to_owned()
        } else {
            text.to_string()
        };
        return Ok(Step::Sentence { text, part });
    }
    let Some(body) = raw.as_map().and_then(|raw| raw.get("assert")) else {
        return Err(SpecError::new(format!(
            "step must be a string or an assert block, got: {}",
            raw.repr()
        )));
    };
    let one_only = |body: &str| {
        SpecError::new(format!(
            "assert block must contain exactly one assertion, got: {body}"
        ))
    };
    let Value::Map(body) = body else {
        return Err(one_only(&body.repr()));
    };
    let limit = body.get("within");
    if limit == Some(&Value::Null) {
        return Err(SpecError::new("within needs a number of seconds"));
    }
    let conditions: Mapping = body
        .iter()
        .filter(|(name, _)| name.as_str() != Some("within"))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let mut entries = conditions.iter();
    let (Some((name, expected)), None) = (entries.next(), entries.next()) else {
        drop(entries);
        return Err(one_only(&Value::Map(conditions.into()).repr()));
    };
    let check = Check::new(Assertion::from_name(&name.to_text())?, expected.clone());
    Ok(Step::Check(match limit {
        Some(limit) => check.with_limit_value(limit)?,
        None => check,
    }))
}

/// A byte in code page 1252. Five bytes stand for nothing.
fn windows_1252(byte: u8) -> char {
    const FROM_0X80: [char; 32] = [
        '€', '\u{fffd}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{fffd}', 'Ž',
        '\u{fffd}', '\u{fffd}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ',
        '\u{fffd}', 'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => FROM_0X80[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}
