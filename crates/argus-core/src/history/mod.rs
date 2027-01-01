//! Earlier runs of a project: the files in `.argus/runs`.
//!
//! Every run has a folder with its evidence and, beside it, a file with its result. The
//! Python version reads and writes the same files (specification C-02).

mod order;

use std::cmp::Reverse;
use std::io;
use std::path::{Path, PathBuf};

pub use order::reserve;
use serde_json::{Map, Value};

use crate::python::{parse_json, strip};
use crate::verdicts::{Counts, Verdict};

/// One earlier run.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Name of its file in `.argus/runs`.
    pub file_name: String,
    /// What the file says, with parts that this version does not know.
    pub document: Map<String, Value>,
}

/// How many steps of a run ended in which way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepCounts {
    /// All steps of the test.
    pub total: usize,
    /// Steps that passed.
    pub passed: usize,
    /// Plain-language steps that only the model says worked.
    pub unproven: usize,
}

impl Run {
    /// Read a result. `None` if it is damaged or no result of a run.
    #[must_use]
    pub fn from_json(file_name: &str, text: &str) -> Option<Self> {
        match parse_json(text)? {
            Value::Object(document) if is_run(&document) => Some(Self {
                file_name: file_name.to_owned(),
                document,
            }),
            _ => None,
        }
    }

    fn text(&self, name: &str) -> &str {
        self.document
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or("?")
    }

    /// The test's file, as it was given to the run.
    #[must_use]
    pub fn test_file(&self) -> &str {
        self.text("test_file")
    }

    /// `pass`, `fail`, `error`, `running` or `skipped`.
    #[must_use]
    pub fn status(&self) -> &str {
        self.text("status")
    }

    /// The model service.
    #[must_use]
    pub fn provider(&self) -> &str {
        self.text("provider")
    }

    /// Seconds that the run took.
    #[must_use]
    pub fn duration_s(&self) -> f64 {
        self.document
            .get("duration_s")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    }

    /// Tokens of the model service.
    #[must_use]
    pub fn total_tokens(&self) -> f64 {
        self.document
            .get("tokens")
            .and_then(|tokens| tokens.get("total_tokens"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    }

    /// How the steps ended.
    #[must_use]
    pub fn steps(&self) -> StepCounts {
        let steps = self
            .document
            .get("steps")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let count = |name: &str, wanted: &str| {
            steps
                .iter()
                .filter(|step| step.get(name).and_then(Value::as_str) == Some(wanted))
                .count()
        };
        StepCounts {
            total: steps.len(),
            passed: count("status", "pass"),
            unproven: count("verdict", "unproven"),
        }
    }

    /// How far the sentences of the test were confirmed. `None` for runs of older versions.
    #[must_use]
    pub fn verdicts(&self) -> Option<Counts> {
        let steps = self.document.get("steps").and_then(Value::as_array)?;
        let names = steps
            .iter()
            .filter_map(|step| step.get("verdict")?.as_str());
        Counts::of(names.filter_map(Verdict::from_name))
    }

    /// What to say beside a pass with unproven steps, or `None`.
    #[must_use]
    pub fn pass_warning(&self) -> Option<String> {
        let is_chosen = self.document.get("verdict_policy_chosen") == Some(&Value::Bool(true));
        let counts = self.verdicts().filter(|_| self.status() == "pass")?;
        counts.pass_warning(is_chosen)
    }
}

/// Accept older results, and refuse what a list of runs could not show. A damaged file must
/// not take the place of a real run.
fn is_run(document: &Map<String, Value>) -> bool {
    let text_or_missing = |name: &str| document.get(name).is_none_or(Value::is_string);
    let named = document
        .get("test_file")
        .and_then(Value::as_str)
        .is_some_and(|name| !strip(name).is_empty());
    let ended = matches!(
        document.get("status").and_then(Value::as_str),
        Some("pass" | "fail" | "error" | "running" | "skipped")
    );
    let steps_fit = match document.get("steps") {
        None => true,
        Some(Value::Array(steps)) => steps.iter().all(|step| {
            step.as_object()
                .is_some_and(|step| step.get("status").is_none_or(Value::is_string))
        }),
        Some(_) => false,
    };
    let tokens_fit = match document.get("tokens") {
        None => true,
        Some(Value::Object(tokens)) => tokens.get("total_tokens").is_none_or(Value::is_number),
        Some(_) => false,
    };
    named
        && ended
        && ["test_name", "provider", "adapter"]
            .into_iter()
            .all(text_or_missing)
        && steps_fit
        && tokens_fit
        && document.get("duration_s").is_none_or(Value::is_number)
}

/// The parts of a file name that Argus writes today:
/// `<date>-<time>-<number>-<random>-<test>.json`.
fn run_number(file_name: &str) -> Option<&str> {
    let parts = file_name.strip_suffix(".json")?;
    let digits = |text: &str, length: usize| {
        text.len() == length && text.bytes().all(|byte| byte.is_ascii_digit())
    };
    let mut parts = parts.splitn(5, '-');
    let (date, time, number, random) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    parts.next()?;
    let random_fits = random.len() == 32
        && random
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    (digits(date, 8) && digits(time, 6) && digits(number, 20) && random_fits).then_some(number)
}

/// The result files of a folder, newest first. The number decides, because it keeps rising
/// when the clock is set back. Files from before there were numbers come last.
///
/// # Errors
/// The folder can't be read.
pub fn files(runs_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut named = Vec::new();
    for entry in std::fs::read_dir(runs_dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let suffix = if cfg!(windows) {
            name.to_lowercase().ends_with(".json")
        } else {
            name.ends_with(".json")
        };
        if suffix {
            named.push((name.into_owned(), path));
        }
    }
    named.sort_by_cached_key(|(name, _)| {
        let (numbered, place) = match run_number(name) {
            Some(number) => (true, number.to_owned()),
            None => (false, name.chars().take(15).collect()),
        };
        Reverse((numbered, place, name.clone()))
    });
    Ok(named.into_iter().map(|(_, path)| path).collect())
}

/// The newest runs of a project, at most `limit`. Damaged files are left out and don't
/// count. A project without runs has none.
#[must_use]
pub fn load(project_dir: &Path, limit: usize) -> Vec<Run> {
    let runs_dir = project_dir.join(".argus").join("runs");
    files(&runs_dir)
        .unwrap_or_default()
        .iter()
        .filter_map(|path| {
            let text = std::fs::read_to_string(path).ok()?;
            Run::from_json(&path.file_name()?.to_string_lossy(), &text)
        })
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_whole_names_have_a_number() {
        let random = "a".repeat(32);
        let number = "00000000000000000007";
        let name = format!("20260101-000000-{number}-{random}-a-b.test.yaml.json");
        assert_eq!(run_number(&name), Some(number));
        assert_eq!(
            run_number(&format!("20260101-000000-{number}-{random}-.json")),
            Some(number)
        );
        for other in [
            "20251231-000000-legacy.test.yaml.json".to_owned(),
            format!("20260101-000000-{number}-{random}.json"),
            format!("20260101-000000-7-{random}-a.json"),
            name.replace(&random, &"A".repeat(32)),
            name.replace(".json", ".txt"),
        ] {
            assert_eq!(run_number(&other), None, "{other}");
        }
    }

    #[test]
    fn documents_that_a_list_could_not_show_are_refused() {
        let run = json!({"test_file": "a", "status": "pass"});
        let accepts = |change: &str| {
            let mut document = run.as_object().unwrap().clone();
            document.extend(parse_json(change).unwrap().as_object().unwrap().clone());
            is_run(&document)
        };
        for fits in [
            "{}",
            r#"{"steps": [{}], "tokens": {}, "duration_s": 3}"#,
            r#"{"status": "running", "new": null}"#,
        ] {
            assert!(accepts(fits), "{fits}");
        }
        for wrong in [
            r#"{"test_file": " \u001f"}"#,
            r#"{"test_file": 3}"#,
            r#"{"status": "cancelled"}"#,
            r#"{"status": ["pass"]}"#,
            r#"{"provider": null}"#,
            r#"{"steps": {}}"#,
            r#"{"steps": [1]}"#,
            r#"{"steps": [{"status": 1}]}"#,
            r#"{"tokens": []}"#,
            r#"{"tokens": {"total_tokens": true}}"#,
            r#"{"duration_s": NaN}"#,
            r#"{"duration_s": "3"}"#,
        ] {
            assert!(!accepts(wrong), "{wrong}");
        }
    }
}
