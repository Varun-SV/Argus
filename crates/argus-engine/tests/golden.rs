//! Tests run as in the Python version (`scripts/golden/export_runs.py`).
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use argus_adapters::{Abilities, Ability, Adapter, AdapterError, Element, Elements, Observation};
use argus_core::actions::{Action, Click, CommandRule, Commands, Scope};
use argus_core::spec::TestSpec;
use argus_core::stop::Stop;
use argus_core::tokens::Usage;
use argus_core::verdicts::Policy;
use argus_engine::{Clock, Environment, Limit, Model, Run};
use argus_providers::Question;
use regex::{Captures, Regex};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// How long the model thinks.
const THINKS: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    test: String,
    adapter: String,
    answers: Vec<Said>,
    sees: Sees,
    sights: Vec<Sight>,
    acts: Vec<Said>,
    limit_s: Option<u64>,
    policy: Option<String>,
    launch_problem: Option<String>,
    #[serde(default)]
    commands: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Said {
    Text(String),
    Problem { problem: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Sees {
    Known(bool),
    Problem { problem: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sight {
    #[serde(default)]
    after: usize,
    #[serde(default)]
    at: f64,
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
struct Time(Arc<AtomicU64>);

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
struct Application {
    case: Case,
    clock: Time,
    began: Duration,
    done: usize,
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
        let sight = sights.rfind(|sight| sight.after <= self.done && sight.at <= passed);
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
        seen.exit_code = sight.exit_code;
        seen.address = sight.url;
        seen.page_text = sight.visible_text;
        Ok(seen)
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

#[derive(Debug)]
struct Answers {
    case: Case,
    clock: Time,
    questions: RefCell<Vec<Value>>,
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
struct TimeLimit(Option<u64>, Time);

impl Limit for TimeLimit {
    fn reason(&self) -> Option<String> {
        let limit = self.0?;
        let is_over = self.1.now() >= Duration::from_secs(limit);
        is_over.then(|| format!("time budget reached ({limit}s)"))
    }
}

/// Numbers in place of names and times that are new in every run, as in the script.
#[derive(Default)]
struct WithoutChance(BTreeMap<String, String>);

impl WithoutChance {
    fn of(&mut self, value: Value) -> Value {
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

/// Every event, as its kind and what it says.
fn evidence(project: &Path, run: &str, names: &mut WithoutChance) -> Value {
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

fn outcome(case: &Case) -> Value {
    let folder = tempfile::tempdir().unwrap();
    let project = folder.path();
    fs::create_dir_all(project.join(".argus/runs")).unwrap();
    let key: Vec<u8> = (0..32).collect();
    fs::write(project.join(".argus/runs/.ates-runtime-identity.key"), key).unwrap();
    let path = project.join(".argus/case.test.yaml");
    fs::write(&path, &case.test).unwrap();
    let test = TestSpec::parse(&case.test, Some(&path)).unwrap();
    let clock = Time::default();
    let mut adapter = Application {
        case: case.clone(),
        clock: clock.clone(),
        began: Duration::ZERO,
        done: 0,
    };
    let model = Answers {
        case: case.clone(),
        clock: clock.clone(),
        questions: RefCell::default(),
        usage: RefCell::default(),
    };
    let mut scope = Scope::of_target(&case.adapter, &test.launch);
    if case.adapter == "cli" {
        let commands = case.commands.iter();
        let commands = commands.map(|command| CommandRule::parse(command).unwrap());
        scope.commands = Commands::Listed(commands.collect());
    }
    let (mut told, mut warned) = (Vec::new(), Vec::new());
    let result = Run {
        test: &test,
        project_dir: project,
        adapter: &mut adapter,
        environment: Environment {
            kind: "local".to_owned(),
            isolated: false,
            location: "here".to_owned(),
        },
        model: &model,
        scope: &scope,
        policy: case.policy.as_deref().map(|name| match name {
            "strict" => Policy::Strict,
            "report" => Policy::Report,
            other => panic!("{other}"),
        }),
        stop: &Stop::default(),
        limit: &TimeLimit(case.limit_s, clock.clone()),
        clock: &clock,
        on_step: &mut |step| told.push(format!("{}: {}", step.index, step.status.name())),
        on_warning: &mut |text| warned.push(text.to_owned()),
    }
    .start();
    let mut names = WithoutChance::default();
    let run = result.run.as_ref();
    let events = run.map(|run| evidence(project, run.as_str(), &mut names));
    let kept = result.save(project).unwrap();
    let report = fs::read_to_string(kept.join("report.md")).unwrap();
    let mut found = json!({
        "result": names.of(result.document()),
        "told": told,
        "warned": warned,
        "questions": model.questions,
        "report": names.of(report.into()),
    });
    if let Some(events) = events {
        found["evidence"] = events;
    }
    found
}

/// The first part that isn't the same, with the way to it.
fn difference(way: &str, expected: &Value, found: &Value) -> Option<String> {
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

#[test]
fn tests_run_as_in_python() {
    let cases = include_str!("../../../tests/golden/runs/cases.json");
    let cases: Vec<Case> = serde_json::from_str(cases).unwrap();
    let expected = include_str!("../../../tests/golden/runs/expected.json").replace(
        "ActionOutcomeUnresolvedError: action outcome unresolved after durable dispatch commit \
         (ACTOP-1); refusing further target interaction until reconciled",
        "an action went wrong, and nobody knows what it changed, so nothing more was done",
    );
    let mut expected: Map<String, Value> = serde_json::from_str(&expected).unwrap();
    // The Python version doesn't say why such a run is an error.
    let why = "the model wanted something that was refused, and the evidence counts a run with \
               such an action as an error";
    for name in ["refused actions", "a page with a dialog"] {
        let run = &mut expected[name];
        run["result"]["error"] = why.into();
        let report = run["report"].as_str().unwrap();
        let error = format!("\n\n**Error:** {why}\n\n## Steps");
        run["report"] = report.replacen("\n\n## Steps", &error, 1).into();
    }
    assert_eq!(cases.len(), expected.len());
    let differences = cases.iter().filter_map(|case| {
        let found = outcome(case);
        let wanted = &mut expected[&case.name];
        if case.policy.is_some() {
            // Only this version has the rule in the number of the settings.
            let number = "/evidence/0/1/run/configuration_commitment/value";
            let own = found.pointer(number).unwrap();
            let python = std::mem::replace(wanted.pointer_mut(number).unwrap(), own.clone());
            assert_ne!(python, *own);
        }
        difference(&case.name, wanted, &found)
    });
    let differences: Vec<String> = differences.collect();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// In the Python version, a step that has begun goes on for as long as it likes.
#[test]
fn a_step_ends_with_the_time() {
    let cases = include_str!("../../../tests/golden/runs/cases.json");
    let cases: Vec<Case> = serde_json::from_str(cases).unwrap();
    let mut case = cases[0].clone();
    "steps: [Press it until it works]\nretries: 2\nteardown: [Put it back]\n"
        .clone_into(&mut case.test);
    case.test
        .insert_str(0, "target: {adapter: cli, launch: my-tool}\n");
    case.limit_s = Some(3);
    let press = r#"{"action": "key", "key": "enter"}"#;
    let done = r#"{"action": "done", "success": true}"#;
    let answers = [press, press, press, press, done];
    case.answers = answers.map(|text| Said::Text(text.to_owned())).to_vec();
    let found = outcome(&case);
    // Each answer takes two seconds. What cleans up gets the time that it needs.
    assert_eq!(found["told"], json!(["0: error", "1: pass"]), "{found:#}");
    assert_eq!(found["questions"].as_array().unwrap().len(), 5);
    let step = &found["result"]["steps"][0];
    assert_eq!(step["actions"].as_array().unwrap().len(), 2);
    assert_eq!(
        step["note"], "step not finished: time budget reached (3s)",
        "{step:#}"
    );
}
