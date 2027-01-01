//! Applications are explored as in the Python version (`scripts/golden/export_roams.py`).
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

mod common;

use std::fs;
use std::path::Path;

use argus_core::stop::Stop;
use argus_core::yaml;
use argus_engine::{Ending, Exploration, Roam, explored};
use regex::Regex;
use serde_json::{Map, Value, json};

use common::{Case, Heard, TimeLimit, WithoutChance, difference, evidence, here, scope, stage};

fn explore(case: &Case, project: &Path, stop: &Stop) -> (Exploration, Value) {
    let (clock, mut adapter, model) = stage(case, project);
    let memory = project.join(".argus/roam/memory");
    if let Some(remembered) = &case.remembered {
        fs::create_dir_all(&memory).unwrap();
        let text = json!({"explored": remembered}).to_string();
        fs::write(memory.join("http-127-0-0-1-8000.memory.json"), text).unwrap();
    }
    let (mut told, mut heard) = (Vec::new(), Heard::default());
    let found = Roam {
        target: &case.target,
        project_dir: project,
        adapter: &mut adapter,
        environment: here(),
        model: &model,
        scope: &scope(case, &case.target),
        stop,
        limit: &TimeLimit(case.limit_s, clock.clone()),
        clock: &clock,
        explored: explored(project, &case.target),
        signer: None,
        follower: Some(&mut heard),
        on_event: &mut |line| told.push(line.to_owned()),
    }
    .start();
    let asked = json!({"told": told, "questions": model.questions, "heard": heard.0});
    (found, asked)
}

fn outcome(case: &Case) -> Value {
    let folder = tempfile::tempdir().unwrap();
    let project = folder.path();
    let (found, asked) = explore(case, project, &Stop::default());
    let mut names = WithoutChance::default();
    let events = evidence(project, found.run.as_ref().unwrap().as_str(), &mut names);
    let kept = found
        .save(project, case.regressions != Some(false))
        .unwrap();
    found.remember(project).unwrap();
    let mut files = Map::new();
    for entry in fs::read_dir(kept).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let text = fs::read_to_string(entry.path()).unwrap();
        files.insert(name, text.into());
    }
    let session: Value = serde_json::from_str(files["session.json"].as_str().unwrap()).unwrap();
    files.remove("session.json");
    let known: Vec<String> = explored(project, &case.target);
    json!({
        "session": names.of(session),
        "exit_code": found.exit_code(),
        "told": names.of(asked["told"].clone()),
        "questions": asked["questions"],
        "files": files,
        "remembered": {"target": case.target, "explored": known},
        "evidence": events,
    })
}

/// The parts of a draft. Comments and quotes don't matter.
fn parts(files: &mut Value) {
    let places = Regex::new(r", places: \{[^}]*\}").unwrap();
    let times = Regex::new(r"(?m)^\[\d+:\d\d\] |(\*\*Started:\*\* ).*").unwrap();
    for (name, text) in files.as_object_mut().unwrap() {
        if name.ends_with(".yaml") {
            let draft = yaml::from_str(text.as_str().unwrap()).unwrap();
            *text = places.replace_all(&format!("{draft:?}"), "").into();
        } else {
            // When it began, and the time of each line.
            *text = times.replace_all(text.as_str().unwrap(), "$1").into();
        }
    }
}

/// What is better here than in the Python version.
fn improve(name: &str, expected: &mut Value, found: &Value) {
    // It waits once more before it ends.
    let time = |found: &Value| found["session"]["duration_s"].as_f64().unwrap();
    if (time(expected) - time(found) - 0.4).abs() < 1e-6 {
        expected["session"]["duration_s"] = time(found).into();
    }
    // It says twice what was done twice.
    let mut known = Vec::new();
    for note in expected["remembered"]["explored"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if !known.contains(note) {
            known.push(note.clone());
        }
    }
    expected["remembered"] = json!({
        "target": found["remembered"]["target"],
        "explored": known,
    });
    if expected["session"]["tokens"] == json!({}) {
        expected["session"]["tokens"] = found["session"]["tokens"].clone();
    }
    // It doesn't say why such a run is an error.
    if name == "refused again and again" {
        let why = "stopped after 5 consecutive action failures; the model wanted something that \
                   was refused, and the evidence counts a run with such an action as an error";
        expected["session"]["stopped_reason"] = why.into();
        let report = expected["files"]["report.md"].as_str().unwrap();
        let report = report.replacen(
            "**Stopped because:** stopped after 5 consecutive action failures",
            &format!("**Stopped because:** {why}"),
            1,
        );
        expected["files"]["report.md"] = report.into();
    }
    // It writes no report if nothing could begin.
    if expected["files"] == json!({}) {
        let report = found["files"]["report.md"].as_str().unwrap();
        let reason = found["session"]["stopped_reason"].as_str().unwrap();
        assert!(report.contains(reason), "{report}");
        expected["files"] = found["files"].clone();
        let last = expected["told"].as_array_mut().unwrap();
        let end = found["told"].as_array().unwrap().last().unwrap().as_str();
        assert!(end.unwrap().starts_with("roam finished: "));
        *last.last_mut().unwrap() = end.into();
    }
}

#[test]
fn applications_are_explored_as_in_python() {
    let cases = include_str!("../../../tests/golden/roams/cases.json");
    let cases: Vec<Case> = serde_json::from_str(cases).unwrap();
    let expected = include_str!("../../../tests/golden/roams/expected.json")
        .replace(
            "action outcome unresolved after durable dispatch commit (ACTOP-1) — stopping safely",
            "an action went wrong, and nobody knows what it changed, so nothing more was done",
        )
        .replace("High", "high")
        .replace(
            "No bugs detected in this session.",
            "No bugs detected in this session. That doesn't show that everything works.",
        );
    let mut expected: Map<String, Value> = serde_json::from_str(&expected).unwrap();
    assert_eq!(cases.len(), expected.len());
    let mut differences = Vec::new();
    for case in &cases {
        let mut found = outcome(case);
        let expected = &mut expected[&case.name];
        parts(&mut found["files"]);
        parts(&mut expected["files"]);
        improve(&case.name, expected, &found);
        differences.extend(difference(&case.name, expected, &found));
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// A roam of a page with one button.
fn page(answers: &[Value], acts: &[&str]) -> Case {
    let answers: Vec<String> = answers.iter().map(ToString::to_string).collect();
    let case = json!({
        "name": "a page", "adapter": "browser", "target": "http://127.0.0.1:8000/", "limit_s": 60,
        "answers": answers, "acts": acts,
        "sights": [{"window_title": "Notes", "elements": [[0, "button", "New"]]}],
    });
    serde_json::from_value(case).unwrap()
}

#[test]
fn a_model_that_is_lost_ends_the_roam() {
    let folder = tempfile::tempdir().unwrap();
    let (found, asked) = explore(
        &page(
            &[json!("?"), json!("?"), json!("?"), json!("?"), json!("?")],
            &[],
        ),
        folder.path(),
        &Stop::default(),
    );
    assert_eq!(found.ending, Ending::Error);
    let why = "stopped after 5 answers in a row that can't be used";
    assert_eq!(found.stopped_because, why);
    assert_eq!(asked["questions"].as_array().unwrap().len(), 5);
}

/// A model likes to say the same again.
#[test]
fn a_bug_is_reported_once_and_gets_a_draft() {
    let bug = json!({"action": "report_bug", "title": "New does\nnothing", "severity": "awful"});
    let click = json!({"action": "click", "element_id": 0, "why": "again"});
    let wait = json!({"action": "wait", "seconds": 1});
    let mut answers = vec![click.clone(), bug.clone(), click, bug];
    answers.extend(std::iter::repeat_n(wait, 40));
    let mut acts = vec!["clicked element 0", "clicked\nelement 0"];
    acts.extend(["waited 1000ms"; 40]);
    let folder = tempfile::tempdir().unwrap();
    let (found, asked) = explore(&page(&answers, &acts), folder.path(), &Stop::default());
    assert_eq!(found.ending, Ending::Passed, "{}", found.stopped_because);
    let [finding] = &found.findings[..] else {
        panic!("{:?}", found.findings);
    };
    let told = (finding.title.as_str(), finding.severity.as_str());
    assert_eq!(told, ("New does nothing", "medium"));
    assert_eq!(finding.at_action, 1);
    let heard: Vec<String> = serde_json::from_value(asked["heard"].clone()).unwrap();
    let begins = "roam Free roam of http://127.0.0.1:8000/: ";
    assert_eq!(heard[..3], [begins, "a picture", "found: New does nothing"]);
    assert_eq!(heard.last().unwrap(), "pass (-) ");
    let last = asked["questions"][4]["text"].as_str().unwrap();
    assert!(
        last.contains("(already reported: New does nothing)"),
        "{last}"
    );

    let kept = found.save(folder.path(), true).unwrap();
    let draft = kept.join("regression-01-new-does-nothing.test.yaml");
    let draft = fs::read_to_string(draft).unwrap();
    let before = "  # Before this was found, Argus did:\n  #   clicked element 0\n  - \"[TODO";
    assert!(draft.contains(before), "{draft}");
}

#[test]
fn a_roam_can_be_stopped() {
    let cases = include_str!("../../../tests/golden/roams/cases.json");
    let cases: Vec<Case> = serde_json::from_str(cases).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let stop = Stop::default();
    stop.stop();
    let (found, asked) = explore(&cases[0], folder.path(), &stop);
    assert_eq!(found.ending, Ending::Cancelled);
    assert_eq!(found.stopped_because, "stopped by you");
    assert_eq!(asked["questions"], json!([]));
    assert_eq!(found.exit_code(), 1);
    assert!(found.reports.is_some());
}
