//! Tests run as in the Python version (`scripts/golden/export_runs.py`).
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

mod common;

use std::fs;

use argus_core::spec::TestSpec;
use argus_core::stop::Stop;
use argus_core::verdicts::Policy;
use argus_engine::{Replay, Run};
use serde_json::{Map, Value, json};

use common::{Case, Heard, TimeLimit, WithoutChance, difference, evidence, here, scope, stage};

fn outcome(case: &Case) -> Value {
    let folder = tempfile::tempdir().unwrap();
    let project = folder.path();
    let (clock, mut adapter, model) = stage(case, project);
    let path = project.join(".argus/case.test.yaml");
    fs::write(&path, &case.test).unwrap();
    let test = TestSpec::parse(&case.test, Some(&path)).unwrap();
    let scope = scope(case, &test.launch);
    let (mut told, mut warned) = (Vec::new(), Vec::new());
    let mut heard = Heard::default();
    let result = Run {
        test: &test,
        project_dir: project,
        adapter: &mut adapter,
        environment: here(),
        model: &model,
        scope: &scope,
        policy: case.policy.as_deref().map(|name| match name {
            "strict" => Policy::Strict,
            "report" => Policy::Report,
            other => panic!("{other}"),
        }),
        replay: Replay::Off,
        stop: &Stop::default(),
        limit: &TimeLimit(case.limit_s, clock.clone()),
        clock: &clock,
        signer: None,
        follower: Some(&mut heard),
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
        let end = heard.0.last().unwrap();
        assert!(end.starts_with(result.status.name()), "{end}");
        found["evidence"] = events;
    }
    found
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
        let mut found = outcome(case);
        let wanted = &mut expected[&case.name];
        // Only this version tells whether the checks held before the step already (VER-10).
        let steps = found["result"]["steps"].as_array_mut().unwrap();
        let steps = steps.iter_mut().filter_map(Value::as_object_mut);
        let marks = steps.filter_map(|step| step.remove("already_true"));
        if marks.count() > 0 {
            let report = found["report"].as_str().unwrap();
            let without = report.replace(", already true before the step", "");
            assert_ne!(report, without);
            found["report"] = without.into();
        }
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
    case.answers = answers
        .map(|text| common::Said::Text(text.to_owned()))
        .to_vec();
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
