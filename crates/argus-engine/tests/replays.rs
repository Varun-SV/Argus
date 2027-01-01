//! Steps that are done again as they were recorded (REC-01 to REC-08, gates R01 to R06).
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

mod common;

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use argus_adapters::{Abilities, Ability, Adapter, AdapterError, Element, Elements, Observation};
use argus_core::actions::{Action, Click, Kind, Scope};
use argus_core::spec::TestSpec;
use argus_core::stop::Stop;
use argus_core::tokens::Usage;
use argus_engine::{Clock as _, Model, Replay, Run, RunResult};
use argus_providers::Question;
use serde_json::{Value, json};
use tempfile::TempDir;

use common::{Time, TimeLimit, here};

/// A page where somebody signs in, and then sees a list of things to buy.
#[derive(Debug, Clone)]
struct Shop {
    clock: Time,
    /// What the button says.
    button: &'static str,
    /// The button is there twice.
    is_twice: bool,
    /// The button comes first.
    is_moved: bool,
    heading: &'static str,
    /// What follows after signing in, and how many seconds later.
    answer: Option<&'static str>,
    takes: f64,
    /// How long a look takes.
    look: Duration,
    /// It goes away again, and then there is something else.
    is_brief: bool,
    /// Signing in asks once more.
    asks_again: bool,
    user: String,
    password: String,
    signed_in: Option<f64>,
    asked: bool,
    /// Everything that was done.
    done: Vec<String>,
}

type Shown = (
    &'static str,
    String,
    &'static str,
    Option<String>,
    Option<&'static str>,
);

impl Shop {
    fn new() -> Self {
        Self {
            clock: Time::default(),
            button: "Sign in",
            is_twice: false,
            is_moved: false,
            heading: "Welcome",
            answer: Some("Hello"),
            takes: 1.0,
            look: Duration::ZERO,
            is_brief: false,
            asks_again: false,
            user: String::new(),
            password: String::new(),
            signed_in: None,
            asked: false,
            done: Vec::new(),
        }
    }

    fn is_inside(&self) -> bool {
        let now = self.clock.now().as_secs_f64();
        self.signed_in
            .is_some_and(|since| now >= since + self.takes)
    }

    /// Kind, name, label, value and surroundings of each element.
    fn elements(&self) -> Vec<Shown> {
        let heading = ("h1", self.heading.to_owned(), "", None, None);
        if self.is_inside() {
            let delete = |near| ("button", "Delete".to_owned(), "", None, Some(near));
            return vec![heading, delete("Milk Delete"), delete("Bread Delete")];
        }
        let near = self.is_twice.then_some("Sign in");
        let button = ("button", self.button.to_owned(), "", None, near);
        let fields = [
            (
                "input",
                String::new(),
                "User",
                Some(self.user.clone()),
                None,
            ),
            ("input", String::new(), "Word", None, None),
        ];
        let mut elements = vec![heading];
        let buttons = vec![button; if self.is_twice { 2 } else { 1 }];
        if self.is_moved {
            elements.extend(buttons);
            elements.extend(fields);
        } else {
            elements.extend(fields);
            elements.extend(buttons);
        }
        if self.asked {
            elements.push(("button", "Yes, me".to_owned(), "", None, None));
        }
        elements
    }

    fn see(&self) -> Observation {
        let mut seen = Observation::new("Shop");
        let is_inside = self.is_inside();
        let page = if is_inside { "list" } else { "login" };
        seen.address = Some(format!("https://shop.test/{page}?session=812"));
        let now = self.clock.now().as_secs_f64();
        let is_gone = self.signed_in.is_some_and(|since| now > since + 2.0);
        let answer = if self.is_brief && is_gone {
            Some("Everything is there")
        } else {
            self.answer.filter(|_| is_inside)
        };
        seen.page_text =
            Some(answer.map_or_else(String::new, |answer| format!("{answer} {}", self.user)));
        let elements = self.elements().into_iter().zip(0..);
        let elements = elements.map(|((kind, name, hint, value, near), id)| Element {
            id,
            kind: kind.to_owned(),
            name,
            hint: hint.to_owned(),
            state: String::new(),
            edges: [0; 4],
            enabled: true,
            checked: None,
            value,
            near: near.map(str::to_owned),
            depth: 0,
            actions: None,
        });
        seen.elements = elements.collect();
        seen
    }
}

impl Adapter for Shop {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn launch(&mut self, _: &str, _: &Stop) -> Result<(), AdapterError> {
        (self.signed_in, self.asked) = (None, false);
        Ok(())
    }

    fn observe(&mut self, _: bool) -> Result<Observation, AdapterError> {
        self.clock.sleep(self.look, &Stop::default());
        Ok(self.see())
    }

    fn address(&mut self) -> Result<Option<String>, AdapterError> {
        Ok(self.see().address)
    }

    fn abilities(&mut self) -> Abilities {
        let optional = Elements::Optional;
        let click = Ability::Click {
            click: Click::Single,
            elements: optional,
            points: true,
        };
        Abilities {
            actions: vec![
                click,
                Ability::Type(optional),
                Ability::Navigate,
                Ability::Done,
            ],
            notes: Vec::new(),
        }
    }

    fn act(&mut self, action: &Action, _: &Stop) -> Result<String, AdapterError> {
        let elements = self.elements();
        let named = |id: i64| {
            let (_, name, label, _, near) = &elements[usize::try_from(id).unwrap()];
            format!(
                "{name}{label}{}",
                near.map_or_else(String::new, |near| format!(" of {near}"))
            )
        };
        let done = match action.kind() {
            Kind::Click(_, place) => match place.element {
                Some(element) => named(element),
                None => format!("{:?}", place.point.unwrap()),
            },
            Kind::Type { text, element } => {
                let name = named(element.unwrap());
                match name.as_str() {
                    "User" => self.user.clone_from(text),
                    _ => self.password.clone_from(text),
                }
                format!("{name}={text}")
            }
            other => panic!("{other:?}"),
        };
        if done == "Yes, me" || (done.starts_with(self.button) && !self.asks_again) {
            self.signed_in = Some(self.clock.now().as_secs_f64());
        } else if done.starts_with(self.button) {
            self.asked = true;
        }
        self.done.push(done.clone());
        Ok(done)
    }

    fn close(&mut self) -> Result<(), AdapterError> {
        Ok(())
    }
}

/// A model that says this, one after the other.
#[derive(Debug, Default)]
struct Script {
    answers: RefCell<Vec<Value>>,
    asked: Cell<u64>,
    is_away: bool,
}

impl Script {
    fn of(answers: &[Value]) -> Self {
        Self {
            answers: RefCell::new(answers.iter().rev().cloned().collect()),
            ..Self::default()
        }
    }

    /// Nobody can ask it.
    fn away() -> Self {
        Self {
            is_away: true,
            ..Self::default()
        }
    }
}

impl Model for Script {
    fn service(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "model-1"
    }

    fn sees(&self, _: &Stop) -> Result<bool, String> {
        if self.is_away {
            return Err("nobody is there".to_owned());
        }
        Ok(true)
    }

    fn ask(&self, _: &Question<'_>, _: &Stop) -> Result<String, String> {
        assert!(!self.is_away);
        self.asked.set(self.asked.get() + 1);
        let answer = self
            .answers
            .borrow_mut()
            .pop()
            .expect("one question too many");
        Ok(answer.to_string())
    }

    fn usage(&self) -> Usage {
        Usage {
            calls: self.asked.get(),
            ..Usage::default()
        }
    }
}

const TEST: &str = "\
target: {adapter: browser, launch: 'https://shop.test/login'}
steps:
  - Sign in as maria with hunter2
  - assert: {text_visible: Hello maria}
";

fn type_into(element: i64, text: &str) -> Value {
    json!({"action": "type", "element_id": element, "text": text, "why": "it is asked for"})
}

fn click(element: i64) -> Value {
    json!({"action": "click", "element_id": element})
}

fn done() -> Value {
    json!({"action": "done", "success": true, "note": "I see it"})
}

fn signs_in() -> Vec<Value> {
    vec![
        type_into(1, "maria"),
        type_into(2, "hunter2"),
        click(3),
        done(),
    ]
}

const SIGNS_IN: [&str; 3] = ["User=maria", "Word=hunter2", "Sign in"];

/// A project and what happened in its last run.
struct Project {
    folder: TempDir,
    /// When the time of the run is up.
    until: Option<u64>,
    warnings: Vec<String>,
}

impl Project {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().unwrap(),
            until: None,
            warnings: Vec::new(),
        }
    }

    fn run(&mut self, test: &str, shop: &mut Shop, model: &Script, replay: Replay) -> RunResult {
        shop.done.clear();
        let clock = shop.clock.clone();
        self.run_with(test, shop, &clock, model, replay)
    }

    fn run_with(
        &mut self,
        test: &str,
        adapter: &mut dyn Adapter,
        clock: &Time,
        model: &Script,
        replay: Replay,
    ) -> RunResult {
        let path = self.folder.path().join(".argus/shop.test.yaml");
        let test = TestSpec::parse(test, Some(&path)).unwrap();
        self.warnings.clear();
        let result = Run {
            test: &test,
            project_dir: self.folder.path(),
            adapter,
            environment: here(),
            model,
            scope: &Scope::of_test(&test),
            policy: None,
            replay,
            stop: &Stop::default(),
            limit: &TimeLimit(self.until, clock.clone()),
            clock,
            signer: None,
            follower: None,
            on_step: &mut |_| {},
            on_warning: &mut |warning| self.warnings.push(warning.to_owned()),
        }
        .start();
        assert!(result.finalization.is_some(), "{:?}", result.error);
        result
    }

    fn file(&self) -> PathBuf {
        self.folder.path().join(".argus/recordings/shop.test.json")
    }

    fn recorded(&self) -> String {
        fs::read_to_string(self.file()).unwrap()
    }
}

/// A project in which the test was run once with a model.
fn learned(shop: &mut Shop) -> Project {
    let mut project = Project::new();
    let result = project.run(TEST, shop, &Script::of(&signs_in()), Replay::Auto);
    assert_eq!(result.status.name(), "pass", "{:?}", result.steps);
    assert_eq!(result.recordings.unwrap().recorded, 1);
    assert_eq!(shop.done, SIGNS_IN);
    project
}

fn of(result: &RunResult) -> (&str, Option<&str>) {
    (result.status.name(), result.steps[0].replay)
}

/// R01 and R05.
#[test]
fn a_test_passes_again_without_a_model() {
    let mut shop = Shop::new();
    let mut project = learned(&mut shop);
    let recorded = project.recorded();
    assert!(!recorded.contains("hunter2"), "{recorded}");
    for part in [
        "\"name\": \"Sign in\"",
        "https://shop.test/login\"",
        "secret://step/1",
        "\"maria\"",
    ] {
        assert!(recorded.contains(part), "{part}: {recorded}");
    }
    assert!(!recorded.contains("it is asked for"), "{recorded}");
    for replay in [Replay::Only, Replay::Auto].into_iter().cycle().take(10) {
        let result = project.run(TEST, &mut shop, &Script::away(), replay);
        assert_eq!(
            of(&result),
            ("pass", Some("replayed")),
            "{:?}",
            result.steps
        );
        assert_eq!(shop.done, SIGNS_IN);
        assert_eq!(result.usage.calls, 0);
        assert_eq!(result.steps[0].verdict.unwrap().name(), "proven");
        let document = result.document();
        assert_eq!(document["steps"][0]["replay"], "replayed");
        assert!(document["steps"][1].get("replay").is_none());
        let recordings = result.recordings.unwrap();
        assert_eq!((recordings.replayed, recordings.recorded), (1, 0));
    }
    assert_eq!(project.recorded(), recorded);
    assert!(project.warnings.is_empty());

    // The password is another one now, and the recording doesn't say which.
    let test = TEST.replace("hunter2", "hunter3");
    project.run(&test, &mut shop, &Script::away(), Replay::Only);
    assert_eq!(shop.done[1], "Word=hunter3");

    // Somebody wants to know what the model does.
    let model = Script::of(&signs_in());
    let result = project.run(TEST, &mut shop, &model, Replay::Off);
    assert_eq!((of(&result), model.asked.get()), (("pass", None), 4));
    assert!(result.recordings.is_none());
}

/// R02.
#[test]
fn a_small_change_is_no_problem_and_a_larger_one_is_learned() {
    let mut shop = Shop::new();
    let mut project = learned(&mut shop);
    let recorded = project.recorded();
    (shop.is_moved, shop.heading) = (true, "Good morning");
    let result = project.run(TEST, &mut shop, &Script::away(), Replay::Auto);
    assert_eq!(of(&result), ("pass", Some("replayed")));
    assert_eq!(project.recorded(), recorded);

    shop.button = "Log in";
    let result = project.run(TEST, &mut shop, &Script::away(), Replay::Only);
    assert_eq!(of(&result), ("error", None));
    let note = result.steps[0].note.as_deref().unwrap();
    assert!(
        note.ends_with("no longer fits: there is no button \"Sign in\""),
        "{note}"
    );
    assert_eq!(project.recorded(), recorded);

    // The model goes on where the recording ended.
    let model = Script::of(&[click(1), done()]);
    let result = project.run(TEST, &mut shop, &model, Replay::Auto);
    assert_eq!(of(&result), ("pass", Some("healed")));
    assert!(!result.steps[0].flaky);
    assert_eq!(shop.done, ["User=maria", "Word=hunter2", "Log in"]);
    let healed = &result.recordings.unwrap().healed[0];
    assert_eq!(healed.before, ["click button \"Sign in\""]);
    assert_eq!(healed.after, ["click button \"Log in\""]);
    assert!(!project.recorded().contains("hunter2"));

    let result = project.run(TEST, &mut shop, &Script::away(), Replay::Auto);
    assert_eq!(of(&result), ("pass", Some("replayed")));
    assert_eq!(shop.done, ["User=maria", "Word=hunter2", "Log in"]);

    // Every action still works, and something is missing after them.
    shop.asks_again = true;
    let model = Script::of(&[click(4), done()]);
    let result = project.run(TEST, &mut shop, &model, Replay::Auto);
    assert_eq!(of(&result), ("pass", Some("healed")));
    let healed = &result.recordings.unwrap().healed[0];
    assert!(healed.before.is_empty());
    assert_eq!(healed.after, ["click button \"Yes, me\""]);
    let result = project.run(TEST, &mut shop, &Script::away(), Replay::Only);
    assert_eq!(of(&result), ("pass", Some("replayed")));
}

/// R03: whatever the model says, the checks decide.
#[test]
fn a_feature_that_is_gone_fails_in_every_mode() {
    let mut shop = Shop::new();
    let mut project = learned(&mut shop);
    let recorded = project.recorded();
    shop.answer = None;
    let result = project.run(TEST, &mut shop, &Script::away(), Replay::Only);
    assert_eq!(of(&result), ("fail", Some("replayed")));
    let result = project.run(TEST, &mut shop, &Script::of(&[done()]), Replay::Auto);
    assert_eq!(of(&result), ("fail", None));
    let note = result.steps[0].note.as_deref().unwrap();
    assert!(note.contains("no longer fits: text_visible"), "{note}");
    let result = project.run(TEST, &mut shop, &Script::of(&signs_in()), Replay::Off);
    assert_eq!(of(&result), ("fail", None));
    assert_eq!(project.recorded(), recorded);
}

/// R04.
#[test]
fn two_that_are_the_same_are_no_guess() {
    let mut shop = Shop::new();
    let mut project = learned(&mut shop);
    shop.is_twice = true;
    let result = project.run(TEST, &mut shop, &Script::away(), Replay::Only);
    assert_eq!(of(&result), ("error", None));
    assert_eq!(shop.done, ["User=maria", "Word=hunter2"]);
    let result = project.run(
        TEST,
        &mut shop,
        &Script::of(&[click(3), done()]),
        Replay::Auto,
    );
    assert_eq!(of(&result), ("pass", Some("healed")));
    let (step, why) = &result.recordings.unwrap().left_out[0];
    assert!(
        *step == 0 && why.contains("nothing tells button \"Sign in\""),
        "{why}"
    );

    // What is written around them does.
    let test = TEST.to_owned() + "  - Throw the bread away\n  - assert: {text_visible: Hello}\n";
    shop.is_twice = false;
    let mut project = Project::new();
    let answers = [signs_in(), vec![click(2), done()]].concat();
    project.run(&test, &mut shop, &Script::of(&answers), Replay::Auto);
    let result = project.run(&test, &mut shop, &Script::away(), Replay::Only);
    assert_eq!(result.status.name(), "pass", "{:?}", result.steps);
    assert_eq!(shop.done.last().unwrap(), "Delete of Bread Delete");
}

/// R06.
#[test]
fn only_what_was_proven_is_recorded() {
    let without_check = TEST.lines().take(3).collect::<Vec<_>>().join("\n");
    let sees_nothing = TEST.replace("Hello", "Goodbye");
    for (test, status) in [(&without_check, "pass"), (&sees_nothing, "fail")] {
        let mut project = Project::new();
        let result = project.run(
            test,
            &mut Shop::new(),
            &Script::of(&signs_in()),
            Replay::Auto,
        );
        assert_eq!(of(&result), (status, None), "{test}");
        assert!(!project.file().exists(), "{test}");
    }
    // It may have worked because of what the first try did.
    let gives_up = json!({"action": "done", "success": false, "note": "no"});
    let answers = [vec![type_into(1, "maria"), gives_up], signs_in()].concat();
    let test = format!("retries: 1\n{TEST}");
    let mut project = Project::new();
    let result = project.run(&test, &mut Shop::new(), &Script::of(&answers), Replay::Auto);
    assert!(result.status.name() == "pass" && result.steps[0].flaky);
    assert!(!project.file().exists());
    // A point is nothing that could be found again.
    let point = json!({"action": "click", "x": 5, "y": 5});
    let answers = [vec![point], signs_in()].concat();
    let result = project.run(TEST, &mut Shop::new(), &Script::of(&answers), Replay::Auto);
    assert_eq!(
        result.recordings.unwrap().left_out[0].1,
        "it clicks on a point, and not on an element"
    );
    assert!(!project.file().exists());
}

/// A step that only looks has nothing to do again. Its checks decide.
#[test]
fn a_step_without_actions_needs_no_model_either() {
    let test = TEST.to_owned() + "  - Look at the list\n  - assert: {url_contains: list}\n";
    let (mut shop, mut project) = (Shop::new(), Project::new());
    let model = Script::of(&[signs_in(), vec![done()]].concat());
    let result = project.run(&test, &mut shop, &model, Replay::Auto);
    assert!(result.steps[2].was_true);
    assert_eq!(result.recordings.unwrap().recorded, 2);
    for replay in [Replay::Only, Replay::Auto] {
        let result = project.run(&test, &mut shop, &Script::away(), replay);
        assert_eq!(result.status.name(), "pass", "{:?}", result.steps);
        assert!(result.steps[2].was_true);
        assert_eq!(result.recordings.unwrap().replayed, 2);
    }
}

/// The first check is for a message that is gone before the second one holds.
#[test]
fn what_is_there_for_a_moment_is_looked_for_once() {
    let mut shop = Shop::new();
    (shop.is_brief, shop.takes) = (true, 0.2);
    let test = format!("{TEST}  - assert: {{text_visible: Everything is there}}\n");
    let mut project = Project::new();
    let result = project.run(&test, &mut shop, &Script::of(&signs_in()), Replay::Auto);
    assert_eq!(result.status.name(), "pass", "{:?}", result.steps);
    for replay in [Replay::Only, Replay::Auto] {
        let result = project.run(&test, &mut shop, &Script::away(), replay);
        assert_eq!(
            of(&result),
            ("pass", Some("replayed")),
            "{:?}",
            result.steps
        );
        assert_eq!(result.steps.len(), 3);
    }
}

/// Its time was up while Argus looked for the last time, and what it saw counts.
#[test]
fn what_is_known_counts_after_the_time_is_up() {
    let mut shop = Shop::new();
    let mut project = learned(&mut shop);
    (shop.takes, shop.look) = (0.0, Duration::from_millis(500));
    for replay in [Replay::Only, Replay::Auto] {
        let now = shop.clock.now();
        let full = now.as_secs() + 1;
        shop.clock
            .sleep(Duration::from_secs(full) - now, &Stop::default());
        // Three actions with their looks and pauses take 2.7 seconds.
        project.until = Some(full + 3);
        let result = project.run(TEST, &mut shop, &Script::away(), replay);
        assert_eq!(
            of(&result),
            ("pass", Some("replayed")),
            "{:?}",
            result.steps
        );
    }
}

#[test]
fn a_recording_is_only_for_its_test() {
    let mut shop = Shop::new();
    let mut project = learned(&mut shop);
    for (part, other) in [
        ("Sign in as maria with", "Sign in as Maria with"),
        ("https://shop.test/login", "https://shop.test/other"),
    ] {
        let test = TEST.replace(part, other);
        let result = project.run(&test, &mut shop, &Script::away(), Replay::Only);
        assert_eq!(of(&result), ("error", None));
        let note = result.steps[0].note.as_deref().unwrap();
        assert!(
            note.starts_with("there is no recording of this step"),
            "{note}"
        );
        assert!(shop.done.is_empty());
    }
    // A new line before it changes nothing for the others.
    let (head, steps) = TEST.split_once("steps:\n").unwrap();
    let test = format!("{head}steps:\n  - assert: {{url_contains: login}}\n{steps}");
    let result = project.run(&test, &mut shop, &Script::away(), Replay::Only);
    assert_eq!(result.status.name(), "pass", "{:?}", result.steps);
}

/// Somebody else could have written the file.
#[test]
fn a_recording_has_no_more_rights_than_a_model() {
    let mut shop = Shop::new();
    let mut project = learned(&mut shop);
    let recorded = project.recorded();
    let mut document: Value = serde_json::from_str(&recorded).unwrap();
    let action = &mut document["steps"][0]["actions"][0];
    action["do"] = json!({"action": "navigate", "url": "https://elsewhere.test/"});
    action.as_object_mut().unwrap().remove("on");
    fs::write(project.file(), document.to_string()).unwrap();
    let result = project.run(TEST, &mut shop, &Script::away(), Replay::Only);
    assert!(result.out_of_scope && of(&result) == ("error", None));
    assert!(shop.done.is_empty());

    // One that Argus can't read is left alone.
    for (text, problem) in [
        ("<<<<<<< HEAD", "expected value"),
        (r#"{"format": 2}"#, "it is from another version of Argus"),
        (
            &recorded.replace("\"do\"", "\"does\""),
            "unknown field `does`",
        ),
    ] {
        fs::write(project.file(), text).unwrap();
        let result = project.run(TEST, &mut shop, &Script::of(&signs_in()), Replay::Auto);
        assert_eq!(of(&result), ("pass", None));
        assert!(
            project.warnings[0].contains(problem),
            "{:?}",
            project.warnings
        );
        assert_eq!(project.recorded(), text);
    }
}

/// The model isn't there when the recording no longer fits.
#[test]
fn a_model_that_is_away_is_said_to_be() {
    let mut shop = Shop::new();
    let mut project = learned(&mut shop);
    shop.button = "Log in";
    let result = project.run(TEST, &mut shop, &Script::away(), Replay::Auto);
    assert_eq!(of(&result), ("error", None));
    assert_eq!(
        result.steps[0].note.as_deref().unwrap(),
        "provider check failed: nobody is there; the recording no longer fits: there is no button \
         \"Sign in\""
    );
}

/// VER-10: a check that held before the step doesn't show that the step did anything.
#[test]
fn what_was_true_before_is_marked() {
    let test = TEST.to_owned()
        + "  - Look around\n  - assert: {text_visible: Hello}\n\
           \x20 - assert: {url_contains: list}\n\
           \x20 - Throw the bread away\n  - assert: {text_visible: Hello}\n\
           \x20 - assert: {text_visible: Goodbye, within: 0}\n";
    let answers = [signs_in(), vec![click(1), done(), click(2), done()]].concat();
    let (mut shop, mut project) = (Shop::new(), Project::new());
    for model in [Script::of(&answers), Script::of(&[done()])] {
        let result = project.run(&test, &mut shop, &model, Replay::Auto);
        let marks: Vec<_> = result
            .steps
            .iter()
            .filter(|step| step.verdict.is_some())
            .map(|step| (step.was_true, step.verdict.unwrap().name()))
            .collect();
        // The last one isn't proven at all.
        assert_eq!(
            marks,
            [(false, "proven"), (true, "proven"), (false, "failed")]
        );
        assert_eq!(result.document()["steps"][2]["already_true"], true);
        assert!(result.document()["steps"][0].get("already_true").is_none());
    }
}

/// A program that says where it is, and puts something there.
#[derive(Debug)]
struct Terminal {
    place: &'static str,
    done: usize,
}

impl Adapter for Terminal {
    fn name(&self) -> &'static str {
        "cli"
    }

    fn launch(&mut self, _: &str, _: &Stop) -> Result<(), AdapterError> {
        self.done = 0;
        Ok(())
    }

    fn observe(&mut self, _: bool) -> Result<Observation, AdapterError> {
        let mut seen = Observation::new("deploy");
        seen.stdout = Some(match self.done {
            0 => format!("The place is {}", self.place),
            _ => "It is there".to_owned(),
        });
        seen.exit_code = Some(0);
        Ok(seen)
    }

    fn abilities(&mut self) -> Abilities {
        Abilities {
            actions: vec![Ability::Run, Ability::Done],
            notes: Vec::new(),
        }
    }

    fn act(&mut self, _: &Action, _: &Stop) -> Result<String, AdapterError> {
        self.done += 1;
        Ok("ran deploy".to_owned())
    }

    fn close(&mut self) -> Result<(), AdapterError> {
        Ok(())
    }
}

/// On the command line nothing but the output says where a command would go.
#[test]
fn a_command_is_only_for_what_the_program_said() {
    const TEST: &str = "\
target: {adapter: cli, launch: deploy}
steps:
  - Put it there
  - assert: {stdout_contains: It is there}
";
    let clock = Time::default();
    let mut terminal = Terminal {
        place: "staging",
        done: 0,
    };
    let mut project = Project::new();
    let command = json!({"action": "run", "command": "deploy"});
    let model = Script::of(&[command, done()]);
    let result = project.run_with(TEST, &mut terminal, &clock, &model, Replay::Auto);
    assert_eq!(result.status.name(), "pass", "{:?}", result.steps);
    let result = project.run_with(TEST, &mut terminal, &clock, &Script::away(), Replay::Only);
    assert_eq!(
        of(&result),
        ("pass", Some("replayed")),
        "{:?}",
        result.steps
    );
    terminal.place = "production";
    let result = project.run_with(TEST, &mut terminal, &clock, &Script::away(), Replay::Only);
    assert_eq!((of(&result), terminal.done), (("error", None), 0));
}
