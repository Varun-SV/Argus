//! Which plain-language steps of a run a check confirmed, worked out from its evidence.
//!
//! Evidence never says it in so many words, but it lists the steps in order, how each try
//! ended and what each check found. The rules are those of `argus_core::verdicts`. They are
//! written out here, as are the words, because both belong to one format of reports: whoever
//! checks a stored report makes it again, and every byte has to be the same (RPT-04). A change
//! to any of them needs a new format, and this code stays for the old one.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::{Event, EventKind, json as form};

/// The name of these rules.
pub(crate) const RULES: &str = "argus-step-verdicts-v1";
const PROVEN: &str = "proven";
const UNPROVEN: &str = "unproven";
const FAILED: &str = "failed";
const ERROR: &str = "error";
const NOT_RUN: &str = "not_run";
const NOT_CLASSIFIED: &str = "not_classified";
const RESULTS: [&str; 6] = [PROVEN, UNPROVEN, FAILED, ERROR, NOT_RUN, NOT_CLASSIFIED];

/// The steps of a run with their results, and how many there are of each.
#[derive(Debug)]
pub(crate) struct Verdicts {
    /// For `report.json`.
    pub(crate) document: Value,
    counts: [usize; 6],
    has_steps: bool,
    note: Option<&'static str>,
}

impl Verdicts {
    pub(crate) fn new(run: &Map<String, Value>, steps: &[Value], events: &[Event]) -> Self {
        let facts = Facts::of(events);
        let is_reliable = has_reliable_checks(run.get("argus_version"));
        let proof = Proof {
            adapter: run.get("adapter_type").and_then(Value::as_str),
            is_reliable,
            facts: &facts,
        };
        let mut results = Vec::new();
        let mut entries = Vec::new();
        for (index, step) in steps.iter().enumerate() {
            let kind = step["kind"].as_str().unwrap_or_default();
            if !matches!(kind, "setup" | "step" | "teardown") {
                continue;
            }
            let checks = steps[index + 1..].iter();
            let checks: Vec<&[&Value]> = checks
                .take_while(|check| check["kind"] == "assert")
                .map(|check| facts.checks_of(&check["step_id"]))
                .collect();
            // A check that never got to a result was not reached, whatever ended it.
            let all_reached = checks.iter().all(|found| !found.is_empty());
            let checks = checks.concat();
            let ended: Vec<&str> = checks
                .iter()
                .map(|check| check["result"].as_str().unwrap_or_default())
                .collect();
            let result = match facts.end_of(&step["step_id"]) {
                Some("failed") => FAILED,
                Some("error" | "outcome_unknown") => ERROR,
                Some("passed") if ended.contains(&"error") => ERROR,
                Some("passed") if ended.contains(&"failed") => FAILED,
                Some("passed")
                    if all_reached
                        && checks.iter().any(|check| proof.is_given_by(check))
                        && ended.iter().all(|result| *result == "passed") =>
                {
                    PROVEN
                }
                // Closing the application is nothing that a check could confirm, and the
                // built-in `close` and a sentence look the same here.
                Some("passed") if kind == "teardown" && all_reached && checks.is_empty() => {
                    NOT_CLASSIFIED
                }
                Some("passed") => UNPROVEN,
                _ => NOT_RUN,
            };
            let names: Vec<&Value> = checks.iter().map(|check| &check["assertion_id"]).collect();
            results.push(result);
            entries.push(json!({
                "step_id": step["step_id"],
                "position": index + 1,
                "kind": kind,
                "result": result,
                "assertion_ids": names,
            }));
        }
        let counts = RESULTS.map(|name| results.iter().filter(|result| **result == name).count());
        let note = (!is_reliable && !entries.is_empty()).then_some(
            "This run was recorded by Argus 0.1.8 or earlier, or by an unknown version. Its checks \
             could hold without saying anything about the application, so \"proven\" means only \
             that a check after the step passed.",
        );
        let named: Map<String, Value> = RESULTS
            .into_iter()
            .zip(counts)
            .map(|(name, count)| (name.to_owned(), count.into()))
            .collect();
        Self {
            document: json!({
                "rules": RULES,
                "counts": named,
                "steps": entries,
                "note": note,
            }),
            counts,
            has_steps: !results.is_empty(),
            note,
        }
    }

    pub(crate) fn has_steps(&self) -> bool {
        self.has_steps
    }

    pub(crate) fn counts(&self) -> impl Iterator<Item = (&'static str, usize)> {
        RESULTS.into_iter().zip(self.counts)
    }

    /// The counts in one line.
    pub(crate) fn summary(&self) -> String {
        let shown = self
            .counts()
            .filter(|(name, count)| *count > 0 || matches!(*name, PROVEN | UNPROVEN))
            .map(|(name, count)| format!("{count} {}", name.replace('_', " ")));
        shown.collect::<Vec<_>>().join(", ")
    }

    /// What somebody has to know about the counts.
    pub(crate) fn notes(&self) -> Vec<&'static str> {
        let words = [
            (
                UNPROVEN,
                "Unproven: no check confirmed the step, only the AI model says that it worked.",
            ),
            (
                NOT_RUN,
                "Not run: the step was skipped, or the run ended before it was done.",
            ),
            (
                NOT_CLASSIFIED,
                "Not classified: a teardown step without a check, such as closing the application.",
            ),
        ];
        let notes = words.into_iter().filter_map(|(result, words)| {
            let found = self
                .counts()
                .any(|(name, count)| name == result && count > 0);
            found.then_some(words)
        });
        notes.chain(self.note).collect()
    }
}

/// What the events say about the steps.
struct Facts<'a> {
    /// How the last try of a step ended.
    ends: HashMap<&'a str, &'a str>,
    /// The checks in the last try of a step.
    checks: HashMap<&'a str, Vec<&'a Value>>,
    /// Whether what was seen had the output of a program.
    output: HashMap<&'a str, bool>,
}

impl<'a> Facts<'a> {
    fn of(events: &'a [Event]) -> Self {
        let mut facts = Self {
            ends: HashMap::new(),
            checks: HashMap::new(),
            output: HashMap::new(),
        };
        for event in events {
            let part = |name: &str| {
                event
                    .payload
                    .get(name)
                    .filter(|part| form::object(part).is_some())
            };
            let text = |part: &'a Value, name: &str| part[name].as_str().unwrap_or_default();
            match event.kind {
                EventKind::StepAttemptStarted | EventKind::StepAttemptCompleted => {
                    if let Some(attempt) = part("attempt") {
                        let step = text(attempt, "step_id");
                        facts.ends.insert(step, text(attempt, "status"));
                        if event.kind == EventKind::StepAttemptStarted {
                            facts.checks.remove(step);
                        }
                    }
                }
                EventKind::AssertionEvaluated => {
                    if let Some(check) = part("assertion") {
                        let step = text(check, "step_id");
                        facts.checks.entry(step).or_default().push(check);
                    }
                }
                EventKind::ObservationCaptured => {
                    if let Some(seen) = part("observation") {
                        let id = text(seen, "observation_id");
                        facts.output.insert(id, has_output(seen));
                    }
                }
                _ => {}
            }
        }
        facts
    }

    fn checks_of(&self, step: &Value) -> &[&'a Value] {
        let checks = step.as_str().and_then(|step| self.checks.get(step));
        checks.map_or(&[], Vec::as_slice)
    }

    fn end_of(&self, step: &Value) -> Option<&'a str> {
        self.ends.get(step.as_str()?).copied()
    }
}

/// `false` only if the evidence says that there was none, as for a window or a page.
fn has_output(seen: &Value) -> bool {
    let has = |name: &str| seen["facts"][name]["value"] != false;
    has("has_stdout") || has("has_stderr")
}

/// Which checks say something about the application.
struct Proof<'a> {
    adapter: Option<&'a str>,
    is_reliable: bool,
    facts: &'a Facts<'a>,
}

impl Proof<'_> {
    fn is_given_by(&self, check: &Value) -> bool {
        // On the command line the title is the command itself, and a command that ended
        // normally still counts as running: these checks hold whatever it did. Until 0.1.8,
        // two more could match the command, or Argus's own message.
        let says_nothing = match check["kind"].as_str() {
            Some("process_running" | "window_title_contains" | "page_title_contains") => true,
            Some("text_visible" | "stderr_contains") => !self.is_reliable,
            _ => false,
        };
        if !says_nothing {
            return true;
        }
        let is_command_line = match self.adapter {
            Some("cli") => true,
            // A Capsule keeps the adapter name of the test file, and evidence has every name
            // outside of its fixed list as this one.
            Some("custom-adapter") => {
                let seen = check["observation_id"].as_str();
                let output = seen.and_then(|seen| self.facts.output.get(seen));
                output.copied().unwrap_or(true)
            }
            _ => false,
        };
        !is_command_line
    }
}

/// Whether a run is from 0.1.9 or later. An unknown version counts as older, and a
/// development version comes before its number.
pub(crate) fn has_reliable_checks(version: Option<&Value>) -> bool {
    let version = version.and_then(Value::as_str).unwrap_or_default().trim();
    let mut rest = version;
    let mut numbers = [0_u64; 3];
    for (index, number) in numbers.iter_mut().enumerate() {
        if index > 0 {
            let Some(after) = rest.strip_prefix('.') else {
                return false;
            };
            rest = after;
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return false;
        }
        *number = rest[..digits].parse().unwrap_or(u64::MAX);
        rest = &rest[digits..];
    }
    let is_final = rest.is_empty() || rest.starts_with('+') || rest.starts_with(".post");
    numbers > [0, 1, 9] || (is_final && numbers == [0, 1, 9])
}

#[cfg(test)]
mod tests {
    use super::has_reliable_checks;

    #[test]
    fn versions_are_told_apart() {
        for (version, is_reliable) in [
            ("0.1.8", false),
            ("0.1.9", true),
            (" 0.1.9+local ", true),
            ("0.1.9.post1", true),
            ("0.1.9.dev3", false),
            ("0.1.9rc1", false),
            ("0.1.13.dev2", true),
            ("0.2.0.dev0", true),
            ("1.0.0", true),
            ("0.1", false),
            ("unknown", false),
            ("", false),
        ] {
            let found = has_reliable_checks(Some(&version.into()));
            assert_eq!(found, is_reliable, "{version}");
        }
        assert!(!has_reliable_checks(None));
    }
}
