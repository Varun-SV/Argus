//! Reports of every kind of run, as the Python version makes them (`tests/golden/reports`).

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::path::{Path, PathBuf};

use argus_ates::{Format, complete, verify, verify_reports};
use aws_lc_rs::digest::{SHA256, digest};
use serde_json::Value;

const SEALED: [&str; 6] = [
    "approvals.jsonl",
    "audit.jsonl",
    "evidence.jsonl",
    "manifests/manifest-0001.json",
    "manifests/package-manifest-0001.json",
    "run.json",
];

fn golden() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/reports")
}

/// Put a recorded run into a project, with the files that it kept.
fn run(name: &str, project: &Path) -> PathBuf {
    let run = project.join(".argus/runs/RUN-1");
    fs::create_dir_all(run.join("manifests")).unwrap();
    for file in SEALED {
        fs::write(
            run.join(file),
            fs::read(golden().join(name).join(file)).unwrap(),
        )
        .unwrap();
    }
    fs::write(run.join(".ates-artifact-hmac-key"), [7; 32]).unwrap();
    for line in fs::read_to_string(run.join("evidence.jsonl"))
        .unwrap()
        .lines()
    {
        let event: Value = serde_json::from_str(line).unwrap();
        if let Some(path) = event.pointer("/payload/artifact/path") {
            let path = path.as_str().unwrap();
            fs::create_dir_all(run.join(path).parent().unwrap()).unwrap();
            fs::write(run.join(path), path).unwrap();
        }
    }
    run
}

#[test]
fn every_run_gets_the_reports_of_python() {
    let expected = fs::read(golden().join("expected.json")).unwrap();
    let expected: Value = serde_json::from_slice(&expected).unwrap();
    for (name, formats) in expected.as_object().unwrap() {
        let project = tempfile::tempdir().unwrap();
        let run = run(name, project.path());
        verify(&run).unwrap();
        for (format, renderer) in [(Format::V1, "v1"), (Format::V2, "v2")] {
            // A run keeps the format that it has.
            let manifest = run.join("reports/report-manifest-0001.json");
            fs::create_dir_all(run.join("reports")).unwrap();
            let renderer = format!("argus-ates-stdlib-renderer-{renderer}");
            let chosen = serde_json::json!({"renderer": {"id": renderer}}).to_string();
            fs::write(&manifest, chosen).unwrap();
            let completed = complete(&run);
            if name == "broken-audit" {
                // Argus adds nothing to a list that somebody changed.
                assert!(completed.is_err());
                continue;
            }
            completed.unwrap();
            assert_eq!(verify_reports(&run).unwrap(), format);
            let version = if format == Format::V1 { "v1" } else { "v2" };
            for (report, wanted) in formats[version].as_object().unwrap() {
                let bytes = fs::read(run.join("reports").join(report)).unwrap();
                let found = digest(&SHA256, &bytes);
                let hex: String = found
                    .as_ref()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                if hex != *wanted {
                    let shown = std::env::temp_dir().join(format!("{name}-{version}-{report}"));
                    fs::write(&shown, &bytes).unwrap();
                    panic!(
                        "{name} {version} {report} is different: {}",
                        shown.display()
                    );
                }
            }
        }
    }
}

/// A copy of a run keeps what it is, and the run at the place that it would belong to isn't
/// touched.
#[test]
fn a_copy_somewhere_else_gets_no_reports() {
    let project = tempfile::tempdir().unwrap();
    let real = run("image", project.path());
    let other = tempfile::tempdir().unwrap();
    let copy = project.path().join("backups/runs/RUN-1");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::rename(run("image", other.path()), &copy).unwrap();
    verify(&copy).unwrap();
    let why = complete(&copy).unwrap_err().to_string();
    assert!(why.contains("isn't a run in the .argus folder"), "{why}");
    for place in [&real, &copy] {
        assert!(!place.join("reports").exists());
    }
    complete(&real).unwrap();
}

/// What isn't a file can keep a reader forever.
#[test]
#[cfg(unix)]
fn a_report_that_is_no_file_stops_nobody() {
    let project = tempfile::tempdir().unwrap();
    let run = run("image", project.path());
    fs::create_dir(run.join("reports")).unwrap();
    let pipe = run.join("reports/junit.xml");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let why = complete(&run).unwrap_err().to_string();
    assert!(why.contains("isn't a file"), "{why}");
}
