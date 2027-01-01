//! Earlier runs and token use against the files that the Python version wrote
//! (`tests/golden/state`), and the run counter that both versions share.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use argus_core::history::{self, Run};
use argus_core::tokens::Usage;
use serde_json::{Value, json};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn golden(name: &str) -> PathBuf {
    repository().join("tests/golden/state").join(name)
}

fn expected(name: &str) -> Value {
    let text = fs::read(golden(name)).unwrap();
    serde_json::from_slice::<Value>(&text).unwrap()["value"].take()
}

#[test]
fn runs_are_listed_as_in_python() {
    let expected = expected("history/expected/history_order.json");
    let runs_dir = golden("history/project/.argus/runs");
    let names: Vec<String> = history::files(&runs_dir)
        .unwrap()
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    let ordered = expected["ordered"].as_array().unwrap();
    let wanted: Vec<&str> = ordered
        .iter()
        .map(|row| row["history_id"].as_str().unwrap())
        .collect();
    assert_eq!(names, wanted);
    for row in ordered {
        let name = row["history_id"].as_str().unwrap();
        let text = fs::read_to_string(runs_dir.join(name)).unwrap();
        let valid = Run::from_json(name, &text).is_some();
        assert_eq!(valid, row["valid_run_history"].as_bool().unwrap(), "{name}");
    }
}

#[test]
fn runs_hold_the_same_as_in_python() {
    let expected = expected("history/expected/load_runs.json");
    let project = golden("history/project");
    for (name, limit) in [("limit_3", 3), ("limit_50_default", 50)] {
        let Some(wanted) = expected[name].as_array() else {
            panic!(
                "{name} is missing: {:?}",
                expected.as_object().unwrap().keys()
            );
        };
        let runs: Vec<Value> = history::load(&project, limit)
            .into_iter()
            .map(|run| Value::Object(run.document))
            .collect();
        assert_eq!(&runs, wanted, "{name}");
    }
    assert_eq!(history::load(&project, 0), []);
    assert_eq!(history::load(&project.join("nothing"), 5), []);
}

#[test]
fn a_run_answers_what_a_list_shows() {
    let text = r#"{"test_file": "a.test.yaml", "status": "pass", "provider": "ollama",
        "duration_s": 1.25, "tokens": {"total_tokens": 12}, "steps": [
        {"status": "pass", "verdict": "proven"}, {"status": "pass", "verdict": "unproven"},
        {"status": "fail"}, {}], "error": "\ud800 from a broken window title"}"#;
    let run = Run::from_json("x.json", text).unwrap();
    assert_eq!(
        (run.test_file(), run.status(), run.provider()),
        ("a.test.yaml", "pass", "ollama")
    );
    assert!((run.duration_s() - 1.25).abs() < 1e-9 && (run.total_tokens() - 12.0).abs() < 1e-9);
    let steps = run.steps();
    assert_eq!((steps.passed, steps.total, steps.unproven), (2, 4, 1));
    let run = Run::from_json("x.json", r#"{"test_file": "a", "status": "error"}"#).unwrap();
    assert_eq!((run.provider(), run.steps().total), ("?", 0));
}

#[test]
fn token_use_is_kept_as_in_python() {
    let expected = expected("tokens/expected/token_usage.json");
    let usage = |value: &Value| Usage {
        prompt_tokens: value["prompt_tokens"].as_u64().unwrap(),
        completion_tokens: value["completion_tokens"].as_u64().unwrap(),
        calls: value["calls"].as_u64().unwrap(),
    };
    let project = tempfile::tempdir().unwrap();
    assert_eq!(Usage::of_project(project.path()), Usage::default());
    for step in expected["persistence_steps"].as_array().unwrap() {
        usage(&step["tracker_snapshot"])
            .add_to_project(project.path())
            .unwrap();
        let text = fs::read_to_string(project.path().join(".argus/usage.json")).unwrap();
        assert_eq!(text, step["usage_json"].as_str().unwrap());
    }
    let saved = Usage::of_project(&golden("tokens/project"));
    assert_eq!(saved, usage(&expected["load_persisted"]));
}

#[test]
fn damaged_token_files_are_treated_as_in_python() {
    let expected = expected("tokens/expected/tokens_command.json");
    let project = tempfile::tempdir().unwrap();
    fs::create_dir(project.path().join(".argus")).unwrap();
    let file = project.path().join(".argus/usage.json");
    let mut compared = 0;
    for case in expected["edge_cases"].as_array().unwrap() {
        fs::write(&file, case["usage_json_before"].as_str().unwrap()).unwrap();
        let call = Usage {
            prompt_tokens: 5,
            completion_tokens: 5,
            calls: 1,
        };
        call.add_to_project(project.path()).unwrap();
        let after = fs::read_to_string(&file).unwrap();
        if case["persist_one_call"].get("error").is_none() {
            assert_eq!(after, case["usage_json_after"].as_str().unwrap(), "{case}");
            compared += 1;
        } else {
            // Python stops with an internal error. Here counting starts again.
            assert_eq!(Usage::of_project(project.path()), call, "{case}");
        }
    }
    assert!(compared >= 3, "only {compared} cases compared");
    let files: Vec<_> = fs::read_dir(project.path().join(".argus"))
        .unwrap()
        .collect();
    assert_eq!(files.len(), 1, "nothing unfinished stays behind: {files:?}");
}

fn run_file(project: &Path, number: u128) {
    let runs = project.join(".argus/runs");
    fs::create_dir_all(&runs).unwrap();
    let name = format!("20260101-000000-{number:020}-{}-a.json", "0".repeat(32));
    fs::write(runs.join(name), "{}").unwrap();
}

#[test]
fn numbers_rise_even_when_the_clock_does_not() {
    let project = tempfile::tempdir().unwrap();
    let first = history::reserve(project.path(), None).unwrap();
    assert!(history::reserve(project.path(), None).unwrap() > first);

    // A run from a computer whose clock is far ahead.
    let counter = project.path().join(".argus/runs/.storage-order");
    let far = 9_000_000_000_000_000_000;
    run_file(project.path(), far);
    fs::write(&counter, "not a number").unwrap();
    assert_eq!(history::reserve(project.path(), None).unwrap(), far + 1);
    fs::write(&counter, format!("{}\n", far + 50)).unwrap();
    assert_eq!(history::reserve(project.path(), None).unwrap(), far + 51);

    // An earlier number stays as long as nobody else has gone past it.
    assert_eq!(
        history::reserve(project.path(), Some(far + 51)).unwrap(),
        far + 51
    );
    assert!(history::reserve(project.path(), Some(5)).unwrap() > far + 51);
}

#[test]
fn a_project_that_is_missing_gets_no_number() {
    let folder = tempfile::tempdir().unwrap();
    assert!(history::reserve(&folder.path().join("missing"), None).is_err());
    assert!(!folder.path().join("missing").exists());
}

#[cfg(unix)]
#[test]
fn links_out_of_the_project_are_refused() {
    use std::os::unix::fs::symlink;
    let folder = tempfile::tempdir().unwrap();
    let outside = folder.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let project = |name: &str| {
        let project = folder.path().join(name);
        fs::create_dir(&project).unwrap();
        project
    };

    let linked = project("linked-argus");
    symlink(&outside, linked.join(".argus")).unwrap();
    assert!(history::reserve(&linked, None).is_err());
    assert!(Usage::default().add_to_project(&linked).is_err());

    let linked = project("linked-runs");
    fs::create_dir(linked.join(".argus")).unwrap();
    symlink(&outside, linked.join(".argus/runs")).unwrap();
    assert!(history::reserve(&linked, None).is_err());

    let linked = project("linked-counter");
    fs::create_dir_all(linked.join(".argus/runs")).unwrap();
    let precious = outside.join("precious");
    fs::write(&precious, "7").unwrap();
    let counter = linked.join(".argus/runs/.storage-order");
    symlink(&precious, &counter).unwrap();
    assert!(history::reserve(&linked, None).is_err());
    fs::remove_file(&counter).unwrap();
    fs::hard_link(&precious, &counter).unwrap();
    assert!(history::reserve(&linked, None).is_err());

    // Token use replaces links in place of its files and leaves what they lead to alone.
    let linked = project("linked-usage");
    fs::create_dir(linked.join(".argus")).unwrap();
    let unfinished = format!("usage.json.{}.tmp", std::process::id());
    for name in ["usage.json", &unfinished] {
        symlink(&precious, linked.join(".argus").join(name)).unwrap();
    }
    let used = Usage {
        calls: 1,
        ..Usage::default()
    };
    used.add_to_project(&linked).unwrap();
    assert_eq!(Usage::of_project(&linked), used);

    assert_eq!(fs::read_to_string(&precious).unwrap(), "7");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
}

/// The Python version and this one start runs in one project at the same time. No number
/// may come twice.
#[test]
fn python_and_rust_share_the_counter() {
    const EACH: usize = 60;
    let python = std::env::var("PYTHON").unwrap_or_else(|_| {
        let name = if cfg!(windows) { "python" } else { "python3" };
        name.to_owned()
    });
    let project = tempfile::tempdir().unwrap();
    let script = format!(
        "import sys; from pathlib import Path; sys.path.insert(0, sys.argv[1])\n\
         from argus.engine.results import reserve_storage_order as take\n\
         for _ in range({EACH}): print(take(Path(sys.argv[2])))"
    );
    let others: Vec<_> = (0..2)
        .map(|_| {
            Command::new(&python)
                .args(["-c", &script])
                .arg(repository())
                .arg(project.path())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("Python is needed for this test (set PYTHON to its path)")
        })
        .collect();
    let mut numbers: Vec<u128> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    (0..EACH)
                        .map(|_| {
                            std::thread::sleep(std::time::Duration::from_millis(3));
                            history::reserve(project.path(), None).unwrap()
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect()
    });
    for other in others {
        let output = other.wait_with_output().unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        numbers.extend(text.lines().map(|line| line.parse::<u128>().unwrap()));
    }
    assert_eq!(numbers.len(), 4 * EACH);
    assert_eq!(numbers.iter().collect::<BTreeSet<_>>().len(), 4 * EACH);
}

#[test]
fn unknown_parts_of_a_run_are_kept() {
    let run = Run::from_json(
        "x.json",
        r#"{"z": 1, "test_file": "a", "status": "pass", "b": {"y": 1, "a": 2}}"#,
    );
    let document = run.unwrap().document;
    assert_eq!(
        document.keys().collect::<Vec<_>>(),
        ["z", "test_file", "status", "b"]
    );
    assert_eq!(document["b"], json!({"y": 1, "a": 2}));
}

#[test]
fn a_run_that_passed_says_what_is_unproven() {
    let run = |status: &str, more: Value| {
        let mut document = json!({
            "test_file": "a.test.yaml",
            "status": status,
            "steps": [
                { "status": "pass", "verdict": "proven" },
                { "status": "pass" },
                { "status": "pass", "verdict": "unproven" },
            ],
        });
        document
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        Run::from_json("1.json", &document.to_string()).unwrap()
    };
    let chosen = json!({ "verdict_policy": "report", "verdict_policy_chosen": true });
    let warning = run("pass", chosen.clone()).pass_warning().unwrap();
    assert!(warning.starts_with("1 of 2 plain-language steps unproven"));
    assert!(!warning.contains("0.2.0"));
    let warning = run("pass", json!({})).pass_warning().unwrap();
    assert!(warning.contains("From Argus 0.2.0"));
    assert_eq!(run("fail", chosen).pass_warning(), None);
    // Results of older versions have no verdicts, and newer ones may have others.
    for steps in [
        json!([{ "status": "pass" }]),
        json!([{ "status": "pass", "verdict": "?" }]),
    ] {
        assert_eq!(run("pass", json!({ "steps": steps })).verdicts(), None);
    }
}
