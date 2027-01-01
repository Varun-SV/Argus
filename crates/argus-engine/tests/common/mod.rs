//! A made-up application and a made-up model, for the cases that the Python version recorded.
#![allow(dead_code)] // each test needs another part of it
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use argus_adapters::{
    Abilities, Ability, Adapter, AdapterError, Element, Elements, End, Observation,
};
use argus_core::actions::{Action, Click, CommandRule, Commands, Scope};
use argus_core::stop::Stop;
use argus_core::tokens::Usage;
use argus_engine::{Begun, Clock, Ended, Environment, Finding, Follower, Limit, Model};
use argus_providers::Question;
use regex::{Captures, Regex};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// How long the model thinks.
pub(crate) const THINKS: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Case {
    pub(crate) name: String,
    pub(crate) adapter: String,
    pub(crate) answers: Vec<Said>,
    #[serde(default)]
    pub(crate) sees: Sees,
    pub(crate) sights: Vec<Sight>,
    pub(crate) acts: Vec<Said>,
    pub(crate) limit_s: Option<u64>,
    pub(crate) policy: Option<String>,
    pub(crate) launch_problem: Option<String>,
    #[serde(default)]
    pub(crate) commands: Vec<String>,
    /// The text of a test.
    #[serde(default)]
    pub(crate) test: String,
    /// What is explored without a test.
    #[serde(default)]
    pub(crate) target: String,
    /// What an earlier roam did there.
    pub(crate) remembered: Option<Vec<String>>,
    /// Whether findings get drafts of tests.
    pub(crate) regressions: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Said {
    Text(String),
    Problem { problem: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Sees {
    Known(bool),
    Problem { problem: String },
}

impl Default for Sees {
    fn default() -> Self {
        Self::Known(false)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sight {
    #[serde(default)]
    after: usize,
    #[serde(default)]
    at: f64,
    /// So many looks were there before.
    #[serde(default)]
    looks: usize,
    /// A command crashed with this code.
    crashed: Option<i64>,
    /// There was no such command.
    #[serde(default)]
    missing: bool,
    window_title: String,
    #[serde(default)]
    elements: Vec<(i64, String, String)>,
    #[serde(default)]
    picture: bool,
    process_alive: Option<bool>,
    #[serde(default)]
    dialogs: Vec<String>,
    error: Option<String>,
    stdout: Option<String>,
    stderr: Option<String>,
    exit_code: Option<i64>,
    url: Option<String>,
    visible_text: Option<String>,
}

/// A clock that only moves when somebody waits.
#[derive(Debug, Clone, Default)]
pub(crate) struct Time(Arc<AtomicU64>);

impl Time {
    fn pass(&self, time: Duration) {
        let time = u64::try_from(time.as_nanos()).unwrap();
        self.0.fetch_add(time, Ordering::Relaxed);
    }
}

impl Clock for Time {
    fn now(&self) -> Duration {
        Duration::from_nanos(self.0.load(Ordering::Relaxed))
    }

    fn date(&self) -> f64 {
        0.0
    }

    fn sleep(&self, time: Duration, _: &Stop) {
        self.pass(time);
    }
}

#[derive(Debug)]
pub(crate) struct Application {
    case: Case,
    clock: Time,
    began: Duration,
    done: usize,
    looks: usize,
}

impl Adapter for Application {
    fn name(&self) -> &'static str {
        match self.case.adapter.as_str() {
            "cli" => "cli",
            "browser" => "browser",
            other => panic!("{other}"),
        }
    }

    fn launch(&mut self, _: &str, _: &Stop) -> Result<(), AdapterError> {
        self.began = self.clock.now();
        let problem = self.case.launch_problem.clone();
        problem.map_or(Ok(()), |problem| Err(AdapterError::Failed(problem)))
    }

    fn observe(&mut self, with_picture: bool) -> Result<Observation, AdapterError> {
        let passed = (self.clock.now() - self.began).as_secs_f64();
        let mut sights = self.case.sights.iter();
        let sight = sights.rfind(|sight| {
            sight.after <= self.done && sight.at <= passed && sight.looks <= self.looks
        });
        self.looks += 1;
        let sight = sight.unwrap().clone();
        let elements = sight.elements.into_iter();
        let mut seen = Observation::new(sight.window_title);
        seen.elements = elements
            .map(|(id, kind, name)| Element {
                id,
                kind,
                name,
                hint: String::new(),
                state: String::new(),
                edges: [1, 2, 3, 4],
                enabled: true,
                checked: None,
                value: None,
                near: None,
                depth: 0,
                actions: None,
            })
            .collect();
        seen.picture = (sight.picture && with_picture).then(|| b"picture".to_vec());
        seen.alive = sight.process_alive.unwrap_or(true);
        seen.dialogs = sight.dialogs;
        seen.error = sight.error;
        seen.stdout = sight.stdout;
        seen.stderr = sight.stderr;
        seen.exit_code = sight.crashed.or(sight.exit_code);
        seen.end = sight.crashed.map(End::Crashed);
        if sight.missing {
            (seen.end, seen.alive) = (Some(End::NotFound), false);
        }
        seen.address = sight.url;
        seen.page_text = sight.visible_text;
        Ok(seen)
    }

    fn live_picture(&mut self) -> Option<Vec<u8>> {
        Some(b"live".to_vec())
    }

    fn abilities(&mut self) -> Abilities {
        let optional = Elements::Optional;
        let (actions, notes): (_, &[&str]) = if self.case.adapter == "cli" {
            (
                vec![
                    Ability::Run,
                    Ability::Wait { for_text: false },
                    Ability::Done,
                ],
                &[
                    "Use run/execute with an explicit command; there is no GUI input.",
                    "Add \"interactive\": true to run/execute to start a persistent session (a \
                     REPL or shell) that you can then type into.",
                ],
            )
        } else {
            (
                vec![
                    Ability::Click {
                        click: Click::Single,
                        elements: optional,
                        points: true,
                    },
                    Ability::Type(optional),
                    Ability::Key(&[]),
                    Ability::Navigate,
                    Ability::Scroll,
                    Ability::Wait { for_text: false },
                    Ability::Done,
                ],
                &[
                    "Prefer element_id values from the UI tree over coordinates.",
                    "Key actions use Argus canonical syntax such as ctrl+s; Playwright-specific \
                     syntax is not accepted.",
                ],
            )
        };
        let notes = notes.iter().map(ToString::to_string).collect();
        Abilities { actions, notes }
    }

    fn act(&mut self, _: &Action, _: &Stop) -> Result<String, AdapterError> {
        self.done += 1;
        match self.case.acts[self.done - 1].clone() {
            Said::Text(note) => Ok(note),
            Said::Problem { problem } => Err(AdapterError::Failed(problem)),
        }
    }

    fn close(&mut self) -> Result<(), AdapterError> {
        Ok(())
    }
}

/// Somebody who follows a run. The recorded results are the same with and without one.
#[derive(Debug, Default)]
pub(crate) struct Heard(pub(crate) Vec<String>);

impl Follower for Heard {
    fn begins(&mut self, run: &Begun<'_>) {
        assert!(run.folder.join("evidence.jsonl").is_file());
        let (kind, name, steps) = (run.kind, run.name, run.steps.join("; "));
        self.0
            .push(format!("{kind} {name} of {}: {steps}", run.target));
    }

    fn wants_picture(&mut self) -> bool {
        // Only now and then.
        self.0.last().is_some_and(|last| last != "a picture")
    }

    fn sees(&mut self, picture: &[u8], observation: &str) {
        assert!(picture == b"live" && observation.starts_with("OBS-"));
        self.0.push("a picture".to_owned());
    }

    fn finds(&mut self, name: &str, finding: &Finding) {
        assert!(name.starts_with("FINDING-"));
        self.0.push(format!("found: {}", finding.title));
    }

    fn ends(&mut self, run: &Ended<'_>) {
        let steps = run.steps.iter().map(|step| step.status.name());
        let steps: Vec<_> = steps.collect();
        let error = run.error.unwrap_or("-");
        self.0
            .push(format!("{} ({error}) {}", run.status, steps.join(", ")));
    }
}

#[derive(Debug)]
pub(crate) struct Answers {
    case: Case,
    clock: Time,
    pub(crate) questions: RefCell<Vec<Value>>,
    usage: RefCell<Usage>,
}

impl Model for Answers {
    fn service(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "gemma3:4b"
    }

    fn sees(&self, _: &Stop) -> Result<bool, String> {
        match &self.case.sees {
            Sees::Known(sees) => Ok(*sees),
            Sees::Problem { problem } => Err(problem.clone()),
        }
    }

    fn ask(&self, question: &Question<'_>, _: &Stop) -> Result<String, String> {
        let asked = self.questions.borrow().len();
        // Only the Rust version has limits, and tells the model about them.
        let (limits, user): (Vec<&str>, Vec<&str>) = question
            .user
            .split('\n')
            .partition(|line| line.starts_with("This test may only "));
        assert_eq!(limits.len(), 1);
        let text = json!({ "text": user.join("\n"), "pictures": question.pictures.len() });
        self.questions.borrow_mut().push(text);
        self.clock.pass(THINKS);
        match self.case.answers[asked].clone() {
            Said::Text(text) => {
                let mut usage = self.usage.borrow_mut();
                usage.prompt_tokens += 100;
                usage.completion_tokens += 10;
                usage.calls += 1;
                Ok(text)
            }
            Said::Problem { problem } => Err(problem),
        }
    }

    fn usage(&self) -> Usage {
        *self.usage.borrow()
    }
}

/// So much time has the run.
#[derive(Debug)]
pub(crate) struct TimeLimit(pub(crate) Option<u64>, pub(crate) Time);

impl Limit for TimeLimit {
    fn reason(&self) -> Option<String> {
        let limit = self.0?;
        let is_over = self.1.now() >= Duration::from_secs(limit);
        is_over.then(|| format!("time budget reached ({limit}s)"))
    }

    fn describe(&self) -> String {
        self.0.map_or_else(String::new, |limit| format!("{limit}s"))
    }
}

/// Numbers in place of names and times that are new in every run, as in the script.
#[derive(Default)]
pub(crate) struct WithoutChance(BTreeMap<String, String>);

impl WithoutChance {
    pub(crate) fn of(&mut self, value: Value) -> Value {
        match value {
            Value::Object(parts) => self.of_object(parts),
            Value::Array(items) => items.into_iter().map(|item| self.of(item)).collect(),
            Value::String(text) => self.of_text(&text).into(),
            other => other,
        }
    }

    fn of_object(&mut self, mut parts: Map<String, Value>) -> Value {
        if let Some(digest) = parts.get_mut("content_digest") {
            digest["value"] = "DIGEST".into();
        }
        let is = |name: &str, usual: &Value| parts.get(name) == Some(usual);
        if parts.len() == 5 && is("secret_refs", &json!([])) && is("protected_ref", &Value::Null) {
            let kept = parts["disposition"].as_str().unwrap();
            let (usual, said) = match kept {
                "safe" => (parts["value"].clone(), "value"),
                "redacted" => ("<redacted>".into(), "reason"),
                _ => (Value::Null, "reason"),
            };
            if parts["value"] == usual {
                return json!([kept, parts[said]]);
            }
        }
        let parts = parts.into_iter();
        parts.map(|(name, part)| (name, self.of(part))).collect()
    }

    fn of_text(&mut self, text: &str) -> String {
        static TIME: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?\+00:00$").unwrap()
        });
        static PLACE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new("(protected://ates/)[0-9a-f]{32}").unwrap());
        static NAME: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\b([A-Z]+)-[0-9a-f]{32}\b").unwrap());
        if TIME.is_match(text) {
            return "TIME".to_owned();
        }
        let text = PLACE.replace_all(text, "${1}ID");
        let number = |found: &Captures<'_>| {
            let kind = format!("{}-", &found[1]);
            let count = self.0.values().filter(|name| name.starts_with(&kind));
            let next = format!("{kind}{}", count.count() + 1);
            self.0.entry(found[0].to_owned()).or_insert(next).clone()
        };
        NAME.replace_all(&text, number).into_owned()
    }
}

/// A project with a key that is always the same, and what a case needs to run there.
pub(crate) fn stage(case: &Case, project: &Path) -> (Time, Application, Answers) {
    fs::create_dir_all(project.join(".argus/runs")).unwrap();
    let key: Vec<u8> = (0..32).collect();
    fs::write(project.join(".argus/runs/.ates-runtime-identity.key"), key).unwrap();
    let clock = Time::default();
    let application = Application {
        case: case.clone(),
        clock: clock.clone(),
        began: Duration::ZERO,
        done: 0,
        looks: 0,
    };
    let model = Answers {
        case: case.clone(),
        clock: clock.clone(),
        questions: RefCell::default(),
        usage: RefCell::default(),
    };
    (clock, application, model)
}

pub(crate) fn here() -> Environment {
    Environment {
        kind: "local".to_owned(),
        isolated: false,
        location: "here".to_owned(),
    }
}

pub(crate) fn scope(case: &Case, target: &str) -> Scope {
    let mut scope = Scope::of_target(&case.adapter, target);
    if case.adapter == "cli" {
        let commands = case.commands.iter();
        let commands = commands.map(|command| CommandRule::parse(command).unwrap());
        scope.commands = Commands::Listed(commands.collect());
    }
    scope
}

/// Every event, as its kind and what it says.
pub(crate) fn evidence(project: &Path, run: &str, names: &mut WithoutChance) -> Value {
    let runs = fs::read_dir(project.join(".argus/runs")).unwrap();
    let mut folders = runs.map(|entry| entry.unwrap().path());
    let folder = folders.find(|folder| {
        let name = folder.file_name().unwrap().to_str().unwrap();
        name.contains(&run[4..]) && folder.is_dir()
    });
    let events = fs::read_to_string(folder.unwrap().join("evidence.jsonl")).unwrap();
    let events = events.lines().map(|event| {
        let mut event: Value = serde_json::from_str(event).unwrap();
        let mut payload = names.of(event["payload"].take());
        if event["event_type"] == "RUN_STARTED" {
            payload["run"]["argus_version"] = "VERSION".into();
        }
        json!([event["event_type"], payload])
    });
    events.collect()
}

/// The first part that isn't the same, with the way to it.
pub(crate) fn difference(way: &str, expected: &Value, found: &Value) -> Option<String> {
    match (expected, found) {
        (Value::Object(expected), Value::Object(found)) => {
            let names = expected.keys().chain(found.keys());
            names.into_iter().find_map(|name| {
                let part =
                    |parts: &Map<String, Value>| parts.get(name).cloned().unwrap_or_default();
                if expected.contains_key(name) != found.contains_key(name) {
                    return Some(format!("{way}.{name}: {expected:?}\n  but found {found:?}"));
                }
                difference(&format!("{way}.{name}"), &part(expected), &part(found))
            })
        }
        (Value::Array(expected), Value::Array(found)) if expected.len() == found.len() => {
            let mut parts = expected.iter().zip(found).enumerate();
            parts.find_map(|(index, (expected, found))| {
                difference(&format!("{way}[{index}]"), expected, found)
            })
        }
        _ => (expected != found).then(|| format!("{way}:\n  {expected}\n  but found\n  {found}")),
    }
}
