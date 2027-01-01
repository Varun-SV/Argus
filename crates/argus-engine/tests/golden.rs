//! Tests run as in the Python version (`scripts/golden/export_runs.py`).
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

mod common;

use std::fs;

use argus_core::spec::TestSpec;
use argus_core::stop::Stop;
use argus_core::verdicts::Policy;
use argus_engine::Run;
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
    let differences: Vec<String> = cases
        .iter()
        .filter_map(|case| difference(&case.name, &expected[&case.name], &outcome(case)))
        .collect();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
