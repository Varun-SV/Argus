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

/// A command that crashed doesn't end the roam, and each kind of crash is one finding.
#[test]
fn a_crash_of_a_command_is_found() {
    let run = json!({"action": "run", "command": "my-tool --all"}).to_string();
    let case = json!({
        "name": "a tool", "adapter": "cli", "target": "my-tool", "limit_s": 9,
        "answers": vec![run; 20], "acts": vec!["exit 139"; 20],
        "commands": ["my-tool *"],
        "sights": [
            {"window_title": "cli: my-tool", "exit_code": 0},
            {"window_title": "cli: my-tool", "crashed": 139, "after": 1},
            {"window_title": "cli: my-tool", "crashed": 134, "after": 3},
        ],
    });
    let case: Case = serde_json::from_value(case).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (found, _) = explore(&case, folder.path(), &Stop::default());
    assert_eq!(found.ending, Ending::Passed, "{}", found.stopped_because);
    let findings = found.findings.iter();
    let findings: Vec<_> = findings
        .map(|f| (&*f.title, &*f.severity, f.at_action))
        .collect();
    assert_eq!(
        findings,
        [
            ("Program crashed with exit code 139", "high", 1),
            ("Program crashed with exit code 134", "high", 3)
        ]
    );
}

/// A program that isn't there hasn't crashed.
#[test]
fn a_command_that_is_missing_is_no_finding() {
    for (after, answered) in [(0, 0), (1, 1)] {
        let run = json!({"action": "run", "command": "my-tool --all"}).to_string();
        let case = json!({
            "name": "a tool", "adapter": "cli", "target": "my-tool", "limit_s": 60,
            "answers": vec![run; 3], "acts": vec!["command not found"; 3],
            "commands": ["my-tool *"],
            "sights": [
                {"window_title": "cli: my-tool", "exit_code": 0},
                {"window_title": "cli: my-tool", "missing": true, "after": after,
                 "stderr": "command not found: my-tool"},
            ],
        });
        let case: Case = serde_json::from_value(case).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let (found, asked) = explore(&case, folder.path(), &Stop::default());
        assert_eq!(asked["questions"].as_array().unwrap().len(), answered);
        let why = (found.ending, found.stopped_because.as_str());
        assert_eq!(why, (Ending::Error, "command not found: my-tool"));
        assert!(found.findings.is_empty());
    }
}

/// The time can be up before anybody has seen what the last command did.
#[test]
fn a_crash_at_the_end_is_found() {
    let run = json!({"action": "run", "command": "my-tool --all"}).to_string();
    for (after, count) in [(3, 1), (4, 0)] {
        let case = json!({
            "name": "a tool", "adapter": "cli", "target": "my-tool", "limit_s": 7,
            "answers": vec![run.clone(); 3], "acts": vec!["exit 139"; 3],
            "commands": ["my-tool *"],
            "sights": [
                {"window_title": "cli: my-tool", "exit_code": 0},
                {"window_title": "cli: my-tool", "crashed": 139, "after": after},
            ],
        });
        let case: Case = serde_json::from_value(case).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let (found, asked) = explore(&case, folder.path(), &Stop::default());
        assert_eq!(asked["questions"].as_array().unwrap().len(), 3);
        assert_eq!(
            (found.ending, found.findings.len()),
            (Ending::Passed, count)
        );
    }
}

/// To keep a picture of a finding, the application is looked at again. A number that the model
/// answers with has to be one of that look.
#[test]
fn the_model_hears_of_the_newest_look() {
    let case = json!({
        "name": "a page", "adapter": "browser", "target": "http://127.0.0.1:8000/", "limit_s": 1,
        "answers": ["?"], "acts": [],
        "sights": [
            {"window_title": "Notes", "dialogs": ["alert: Error 7"], "elements": [[0, "button", "New"]]},
            {"window_title": "Notes", "looks": 1,
             "elements": [[0, "button", "Delete"], [1, "button", "New"]]},
        ],
    });
    let case: Case = serde_json::from_value(case).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (found, asked) = explore(&case, folder.path(), &Stop::default());
    assert_eq!(found.findings.len(), 1);
    let question = asked["questions"][0]["text"].as_str().unwrap();
    assert!(question.contains("[1] button \"New\""), "{question}");
}

/// The picture of a bug is from before the next question, and the page may have changed since.
#[test]
fn an_older_look_is_not_used_again() {
    let bug = json!({"action": "report_bug", "title": "Broken"}).to_string();
    let case = json!({
        "name": "a page", "adapter": "browser", "target": "http://127.0.0.1:8000/", "limit_s": 3,
        "answers": [bug, "?"], "acts": [],
        "sights": [
            {"window_title": "Notes", "elements": [[0, "button", "New"]]},
            {"window_title": "Notes", "looks": 1, "elements": [[0, "button", "Open"]]},
            {"window_title": "Notes", "looks": 2, "elements": [[0, "button", "Delete"]]},
        ],
    });
    let case: Case = serde_json::from_value(case).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (found, asked) = explore(&case, folder.path(), &Stop::default());
    assert_eq!(found.findings.len(), 1);
    let question = asked["questions"][1]["text"].as_str().unwrap();
    assert!(question.contains("[0] button \"Delete\""), "{question}");
}

#[test]
fn targets_with_names_that_look_alike_are_kept_apart() {
    let folder = tempfile::tempdir().unwrap();
    let long = format!("http://localhost:3000/{}", "a".repeat(80));
    let targets = [
        "http://localhost:3000/a/b",
        "http://localhost:3000/a-b",
        &long,
        &format!("{long}/more"),
    ];
    for target in targets {
        let click = json!({"action": "click", "element_id": 0});
        let note = format!("clicked on {target}");
        let mut case = page(&vec![click; 40], &[note.as_str(); 40]);
        target.clone_into(&mut case.target);
        let (found, _) = explore(&case, folder.path(), &Stop::default());
        found.remember(folder.path()).unwrap();
        // Twice, so that a file that is there is found again.
        found.remember(folder.path()).unwrap();
    }
    for target in targets {
        let known = explored(folder.path(), target);
        assert_eq!(known.len(), 1, "{known:?}");
        assert!(known[0].ends_with(target), "{known:?}");
    }
    let memory = folder.path().join(".argus/roam/memory");
    assert_eq!(fs::read_dir(memory).unwrap().count(), 4);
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
