//! What came of a run, and its place in the history of the project.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use argus_ates::{FinalizationId, RunId};
use argus_core::paths;
use argus_core::tokens::Usage;
use argus_core::verdicts::{Counts, Policy, Verdict};
use aws_lc_rs::digest;
use jiff::Timestamp;
use serde::{Serialize, Serializer};
use serde_json::{Value, json};

use crate::{Recordings, report};

/// How a run or a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// It worked.
    Pass,
    /// It didn't.
    Fail,
    /// Nobody can tell, because something else went wrong.
    Error,
    /// It never ran.
    Skipped,
}

impl Status {
    /// The name in saved results.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Error => "error",
            Self::Skipped => "skipped",
        }
    }
}

/// See [`StepResult::replay`].
pub(crate) const REPLAYED: &str = "replayed";
pub(crate) const HEALED: &str = "healed";

/// What came of one line of a test.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StepResult {
    /// Its place in the test, from 0.
    pub index: usize,
    /// `setup`, `step`, `teardown` or `assert`.
    pub kind: &'static str,
    /// What it says.
    pub text: String,
    /// How it ended.
    pub status: Status,
    /// How long it took.
    pub duration_s: f64,
    /// What the model did.
    pub actions: Vec<String>,
    /// What a check wanted to see.
    pub expected: Option<String>,
    /// What was there instead.
    pub actual: Option<String>,
    /// What else there is to say.
    pub note: Option<String>,
    /// It worked only when it was tried again, or not even then.
    pub flaky: bool,
    screenshot_path: Option<String>,
    /// `replayed` if it was done as recorded, and `healed` if that no longer worked and the
    /// model found another way that was proven.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replay: Option<&'static str>,
    /// It is proven, but the checks after it already held before it began. So they don't show
    /// that it did anything (VER-10).
    #[serde(rename = "already_true", skip_serializing_if = "std::ops::Not::not")]
    pub was_true: bool,
    /// Why the recording no longer fits.
    #[serde(skip)]
    pub(crate) unfit: Option<String>,
    /// How far it was confirmed. Only a sentence that ran has this.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "verdict")]
    pub verdict: Option<Verdict>,
}

fn verdict<S: Serializer>(verdict: &Option<Verdict>, serializer: S) -> Result<S::Ok, S::Error> {
    verdict.map(Verdict::name).serialize(serializer)
}

impl StepResult {
    pub(crate) fn new(index: usize, kind: &str, text: String) -> Self {
        let kinds = ["setup", "teardown", "assert"];
        let kind = kinds.into_iter().find(|known| *known == kind);
        Self {
            index,
            kind: kind.unwrap_or("step"),
            text,
            status: Status::Skipped,
            duration_s: 0.0,
            actions: Vec::new(),
            expected: None,
            actual: None,
            note: None,
            flaky: false,
            screenshot_path: None,
            replay: None,
            was_true: false,
            unfit: None,
            verdict: None,
        }
    }

    /// Whether it was done without a model.
    pub(crate) fn is_replayed(&self) -> bool {
        self.replay == Some(REPLAYED)
    }

    pub(crate) fn skipped(mut self, why: &str) -> Self {
        self.note = Some(why.to_owned());
        self
    }
}

/// What came of a run.
#[derive(Debug, Clone)]
pub struct RunResult {
    /// Name of the test.
    pub test_name: String,
    /// Its file.
    pub test_file: String,
    /// The adapter that the test names.
    pub adapter: String,
    /// Service and model, such as `ollama:gemma3:4b`.
    pub provider: String,
    /// Where it ran.
    pub environment: crate::Environment,
    /// How it ended.
    pub status: Status,
    /// When it began, in seconds since 1970.
    pub started_at: f64,
    /// How long it took.
    pub duration_s: f64,
    /// What came of each line.
    pub steps: Vec<StepResult>,
    /// What the model cost.
    pub usage: Usage,
    /// Why there is no result, or what else went wrong.
    pub error: Option<String>,
    /// The model wanted to do something that the test doesn't allow.
    pub out_of_scope: bool,
    /// What unproven steps mean here.
    pub policy: Policy,
    /// The project chose that.
    pub policy_is_chosen: bool,
    /// Its evidence, if there is any.
    pub run: Option<RunId>,
    /// Its sealed result.
    pub finalization: Option<FinalizationId>,
    /// The folder of its reports.
    pub reports: Option<PathBuf>,
    /// What the recordings of earlier runs did for it. `None` if they weren't used.
    pub recordings: Option<Recordings>,
    /// Its place in the history.
    pub(crate) number: Option<u128>,
}

impl RunResult {
    /// How many lines ended like this.
    #[must_use]
    pub fn count(&self, status: Status) -> usize {
        let steps = self.steps.iter();
        steps.filter(|step| step.status == status).count()
    }

    /// How far the sentences were confirmed. `None` if there were none.
    #[must_use]
    pub fn verdicts(&self) -> Option<Counts> {
        Counts::of(self.steps.iter().filter_map(|step| step.verdict))
    }

    /// What to say beside a pass that rests on the word of the model.
    #[must_use]
    pub fn pass_warning(&self) -> Option<String> {
        let counts = self.verdicts().filter(|_| self.status == Status::Pass)?;
        counts.pass_warning(self.policy_is_chosen)
    }

    /// 0 for a pass, 1 for a failure, and 2 if something else went wrong.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self.status {
            Status::Pass => 0,
            Status::Error => 2,
            Status::Fail | Status::Skipped => 1,
        }
    }

    pub(crate) fn add_error(&mut self, message: &str) {
        match &mut self.error {
            Some(error) if error.contains(message) => {}
            Some(error) => *error += &format!("; {message}"),
            None => self.error = Some(message.to_owned()),
        }
    }

    /// The result as it is saved. The Python version reads and writes the same.
    #[must_use]
    pub fn document(&self) -> Value {
        let mut document = json!({
            "test_name": self.test_name,
            "test_file": self.test_file,
            "adapter": self.adapter,
            "provider": self.provider,
            "environment_type": self.environment.kind,
            "isolated": self.environment.isolated,
            "location": self.environment.location,
            "status": self.status,
            "started_at": self.started_at,
            "duration_s": self.duration_s,
            "steps": self.steps,
            "tokens": {
                "prompt_tokens": self.usage.prompt_tokens,
                "completion_tokens": self.usage.completion_tokens,
                "total_tokens": self.usage.total_tokens(),
                "calls": self.usage.calls,
            },
            "error": self.error,
            "staged_files": [],
            "artifacts": [],
            "transfer_error": null,
            "failure_capsule": null,
            "failure_capsule_error": null,
            "verdict_policy": self.policy.name(),
        });
        if self.policy_is_chosen {
            document["verdict_policy_chosen"] = true.into();
        }
        document
    }

    /// Add the run to the history of the project, with a report to read. The answer is the
    /// folder of the report.
    ///
    /// # Errors
    /// The project can't be written to.
    pub fn save(&self, project_dir: &Path) -> io::Result<PathBuf> {
        let number = self.number.ok_or_else(|| {
            io::Error::other("the run has no place in the history, so it was not added")
        })?;
        let runs = paths::own_folder(project_dir, &[".argus", "runs"])?;
        let microseconds = Timestamp::from_microsecond(whole_microseconds(self.started_at));
        let stamp = microseconds.map_err(io::Error::other)?;
        let stamp = stamp.strftime("%Y%m%d-%H%M%S");
        let unique: String = RunId::random().map_err(io::Error::other)?.as_str()[4..].to_owned();
        let name = file_name(&self.test_file);
        let name = format!("{stamp}-{number:020}-{unique}-{name}");
        let folder = runs.join(&name);
        fs::create_dir(&folder)?;
        let mut document = self.document();
        let text = serde_json::to_string_pretty(&document)?;
        write_new(&folder.join("result.json"), &text)?;
        write_new(&folder.join("report.md"), &report::of(self))?;
        // With this name, the history finds the evidence again.
        if let Some(run) = &self.run {
            document["ates_run_id"] = run.as_str().into();
        }
        let text = serde_json::to_string_pretty(&document)?;
        write_new(&runs.join(format!("{name}.json")), &text)?;
        Ok(folder)
    }
}

#[allow(clippy::cast_possible_truncation)] // A date is far from the limits.
fn whole_microseconds(seconds: f64) -> i64 {
    (seconds * 1e6) as i64
}

fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    let mut file = options.write(true).create_new(true).open(path)?;
    file.write_all(text.as_bytes())
}

/// The name of the test, with nothing that a file name can't have, and not too long.
pub(crate) fn file_name(test: &str) -> String {
    const LONGEST: usize = 120;
    let allowed = |ch: char| ch.is_alphanumeric() || "-_.".contains(ch);
    let name: String = test
        .chars()
        .map(|ch| if allowed(ch) { ch } else { '_' })
        .collect();
    if name.len() <= LONGEST {
        return name;
    }
    let digest = digest::digest(&digest::SHA256, test.as_bytes());
    let digest: String = digest.as_ref()[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mut short = String::new();
    for ch in name.chars() {
        if short.len() + ch.len_utf8() > LONGEST - 13 {
            break;
        }
        short.push(ch);
    }
    format!("{short}-{digest}")
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn a_name_fits_into_a_folder() {
        assert_eq!(file_name("my test: 1.test.yaml"), "my_test__1.test.yaml");
        let long = file_name(&"ä".repeat(100));
        // `_bounded_name("ä" * 100)` in Python.
        assert_eq!(long, format!("{}-8c8b9015d474", "ä".repeat(53)));
    }
}
