//! Tokens of model services: counted while something runs, kept in `.argus/usage.json`, and
//! limited by a budget.

use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::config::Limits;
use crate::paths;
use crate::python::{json_text, parse_json};

/// A number of tokens and calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// Tokens sent to the model.
    pub prompt_tokens: u64,
    /// Tokens that it answered with.
    pub completion_tokens: u64,
    /// Requests.
    pub calls: u64,
}

impl Usage {
    /// Tokens in both directions.
    #[must_use]
    pub fn total_tokens(&self) -> u64 {
        self.prompt_tokens.saturating_add(self.completion_tokens)
    }

    /// What was added since an earlier count.
    #[must_use]
    pub fn since(self, earlier: Self) -> Self {
        Self {
            prompt_tokens: self.prompt_tokens.saturating_sub(earlier.prompt_tokens),
            completion_tokens: self
                .completion_tokens
                .saturating_sub(earlier.completion_tokens),
            calls: self.calls.saturating_sub(earlier.calls),
        }
    }

    fn add(&mut self, other: Self) {
        self.prompt_tokens = self.prompt_tokens.saturating_add(other.prompt_tokens);
        self.completion_tokens = self
            .completion_tokens
            .saturating_add(other.completion_tokens);
        self.calls = self.calls.saturating_add(other.calls);
    }

    /// What a project has used so far. A project without the file, or with a damaged one,
    /// counts from zero.
    #[must_use]
    pub fn of_project(project_dir: &Path) -> Self {
        Self::from_document(&read(&file_of(project_dir)))
    }

    fn from_document(document: &Map<String, Value>) -> Self {
        let number = |name: &str| document.get(name).and_then(Value::as_u64).unwrap_or(0);
        Self {
            prompt_tokens: number("prompt_tokens"),
            completion_tokens: number("completion_tokens"),
            calls: number("calls"),
        }
    }

    /// Add this to what the project has used.
    ///
    /// # Errors
    /// The file can't be written, or `.argus` is a link to somewhere else.
    pub fn add_to_project(self, project_dir: &Path) -> io::Result<()> {
        let folder = paths::own_folder(project_dir, &[".argus"])?;
        let path = folder.join("usage.json");
        let saved = read(&path);
        let mut sum = Self::from_document(&saved);
        sum.add(self);
        let mut document = Map::new();
        for (name, value) in [
            ("prompt_tokens", sum.prompt_tokens),
            ("completion_tokens", sum.completion_tokens),
            ("calls", sum.calls),
            ("total_tokens", sum.total_tokens()),
        ] {
            document.insert(name.to_owned(), value.into());
        }
        // What this version does not know stays in the file.
        for (name, value) in saved {
            document.entry(name).or_insert(value);
        }
        // Another program never sees half of the file.
        let unfinished = path.with_extension(format!("json.{}.tmp", std::process::id()));
        // What a stopped program left here goes away. A new file is never opened through a link.
        let _ = std::fs::remove_file(&unfinished);
        let mut file = File::create_new(&unfinished)?;
        file.write_all(json_text(&Value::Object(document)).as_bytes())?;
        drop(file);
        std::fs::rename(&unfinished, &path).inspect_err(|_| {
            let _ = std::fs::remove_file(&unfinished);
        })
    }
}

fn file_of(project_dir: &Path) -> PathBuf {
    project_dir.join(".argus").join("usage.json")
}

fn read(path: &Path) -> Map<String, Value> {
    match std::fs::read_to_string(path)
        .ok()
        .as_deref()
        .and_then(parse_json)
    {
        Some(Value::Object(document)) => document,
        _ => Map::new(),
    }
}

/// Counts tokens while something runs. It can be read at any time.
#[derive(Debug, Default)]
pub struct Tracker(Mutex<Usage>);

impl Tracker {
    /// Count one call.
    pub fn add_call(&self, prompt_tokens: u64, completion_tokens: u64) {
        let mut usage = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        usage.add(Usage {
            prompt_tokens,
            completion_tokens,
            calls: 1,
        });
    }

    /// Everything counted so far.
    #[must_use]
    pub fn usage(&self) -> Usage {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The limits of a run that has started.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    limits: Limits,
    started: Instant,
}

impl Budget {
    /// The limits in a few words.
    #[must_use]
    pub fn describe(&self) -> String {
        let seconds = self.limits.max_seconds.map(|time| format!("{time:.0}s"));
        let tokens = self.limits.max_tokens.map(|most| format!("{most} tokens"));
        let parts: Vec<String> = seconds.into_iter().chain(tokens).collect();
        if parts.is_empty() {
            return "unbounded".to_owned();
        }
        parts.join(" + ")
    }

    /// The clock starts now.
    #[must_use]
    pub fn start(limits: Limits) -> Self {
        Self {
            limits,
            started: Instant::now(),
        }
    }

    /// Time that is left, or `None` without a time limit.
    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        let seconds = self.limits.max_seconds? - self.started.elapsed().as_secs_f64();
        // A limit beyond what a duration can hold is no limit.
        Duration::try_from_secs_f64(seconds.max(0.0)).ok()
    }

    /// Why the run has to end, or `None` while it may go on.
    #[must_use]
    pub fn exhausted(&self, used: Usage) -> Option<String> {
        if let Some(seconds) = self.limits.max_seconds
            && self.started.elapsed().as_secs_f64() >= seconds
        {
            return Some(format!("time budget reached ({seconds:.0}s)"));
        }
        let limit = self.limits.max_tokens?;
        let used = used.total_tokens();
        (i128::from(used) >= i128::from(limit))
            .then(|| format!("token budget reached ({used}/{limit} tokens)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_budget_ends_by_time_or_tokens() {
        let usage = |tokens| Usage {
            prompt_tokens: tokens,
            ..Usage::default()
        };
        let budget = |max_seconds, max_tokens| {
            Budget::start(Limits {
                max_seconds,
                max_tokens,
            })
        };
        let tokens = budget(None, Some(10));
        assert_eq!(tokens.exhausted(usage(9)), None);
        assert_eq!(
            tokens.exhausted(usage(10)).as_deref(),
            Some("token budget reached (10/10 tokens)")
        );
        assert_eq!(tokens.remaining(), None);
        let time = budget(Some(0.0), None);
        assert_eq!(
            time.exhausted(usage(0)).as_deref(),
            Some("time budget reached (0s)")
        );
        assert_eq!(time.remaining(), Some(Duration::ZERO));
        assert_eq!(budget(Some(600.0), None).exhausted(usage(u64::MAX)), None);
        assert_eq!(budget(Some(f64::INFINITY), None).remaining(), None);
    }

    #[test]
    fn calls_are_counted_from_several_threads() {
        let tracker = Tracker::default();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| (0..100).for_each(|_| tracker.add_call(3, 2)));
            }
        });
        let usage = tracker.usage();
        assert_eq!((usage.calls, usage.total_tokens()), (400, 2000));
    }
}
