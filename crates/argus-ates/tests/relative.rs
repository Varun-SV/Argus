//! A run can be named from the folder of its project. This test moves there, so it is alone in
//! its program.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::path::Path;

use argus_ates::{Format, complete, verify_reports};

#[test]
fn a_run_is_found_from_its_project() {
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/reports/image");
    let project = tempfile::tempdir().unwrap();
    let run = Path::new(".argus/runs/RUN-1");
    for file in [
        "approvals.jsonl",
        "audit.jsonl",
        "evidence.jsonl",
        "manifests/manifest-0001.json",
        "manifests/package-manifest-0001.json",
        "run.json",
    ] {
        let to = project.path().join(run).join(file);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(to, fs::read(golden.join(file)).unwrap()).unwrap();
    }
    fs::write(
        project.path().join(run).join(".ates-artifact-hmac-key"),
        [7; 32],
    )
    .unwrap();
    let before = std::env::current_dir().unwrap();
    std::env::set_current_dir(project.path()).unwrap();
    let found = complete(run).map(|folder| folder.join("report.html").is_file());
    let checked = verify_reports(run);
    std::env::set_current_dir(before).unwrap();
    assert!(found.unwrap());
    assert_eq!(checked.unwrap(), Format::V2);
}
