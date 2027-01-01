//! Evidence that the Python version wrote (`tests/golden/ates`).

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use argus_ates::{
    EventKind, EvidenceError, EvidenceReader, Format, RunId, complete, verify, verify_reports,
};
use argus_core::python::parse_json;
use serde_json::Value;

const CASES: [&str; 5] = [
    "cli-pass",
    "cli-fail",
    "cli-launch-error",
    "cli-verdicts",
    "cli-verdicts-0.1.8",
];

fn golden(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/ates")
        .join(path)
}

fn expected(case: &str) -> Value {
    let text = fs::read_to_string(golden(&format!("expected/{case}.json"))).unwrap();
    parse_json(&text).unwrap()["value"].clone()
}

/// The folder of the only run in a store.
fn run_dir(case: &str) -> (PathBuf, RunId) {
    let runs = golden(&format!("stores/{case}/project/.argus/runs"));
    let mut runs = fs::read_dir(runs).unwrap().filter_map(|entry| {
        let entry = entry.unwrap();
        Some((
            entry.path(),
            RunId::from_folder_name(entry.file_name().to_str()?)?,
        ))
    });
    runs.next().unwrap()
}

/// A copy of a run that can be changed.
fn copy(from: &Path, to: &Path) -> PathBuf {
    let to = to.join(from.file_name().unwrap());
    fs::create_dir(&to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            copy(&path, &to);
        } else {
            fs::write(to.join(path.file_name().unwrap()), fs::read(&path).unwrap()).unwrap();
        }
    }
    to
}

#[test]
fn finished_runs_are_genuine() {
    for case in CASES {
        let (dir, run) = run_dir(case);
        let sealed = verify(&dir).unwrap();
        let expected = expected(case);
        assert_eq!(sealed.outcome.run, run);
        assert_eq!(sealed.outcome.status.name(), expected["effective_status"]);
        let outcome = &expected["verifiers"]["verify_finalized_run"]["value"]["outcome"];
        assert_eq!(sealed.outcome.id.as_str(), outcome["finalization_id"]);
        let kinds: Vec<&str> = sealed
            .events
            .iter()
            .map(|event| event.kind.name())
            .collect();
        assert_eq!(
            kinds,
            expected["event_types"].as_array().unwrap()[..],
            "{case}"
        );
    }
}

#[test]
fn what_python_refuses_is_refused() {
    let (original, _) = run_dir("cli-pass");
    let flip = |path: &Path| {
        let mut bytes = fs::read(path).unwrap();
        // The last one is the end of the line.
        let last = bytes.len() - 2;
        bytes[last] ^= 1;
        fs::write(path, bytes).unwrap();
    };
    let other_digest = |path: &Path| {
        let text = fs::read_to_string(path).unwrap();
        let start = text.find("\"sha256:").unwrap() + 8;
        let digit = if text[start..].starts_with('0') {
            "1"
        } else {
            "0"
        };
        fs::write(
            path,
            format!("{}{digit}{}", &text[..start], &text[start + 1..]),
        )
        .unwrap();
    };
    let without_last_line = |path: &Path| {
        let text = fs::read_to_string(path).unwrap();
        let end = text.trim_end().rfind('\n').unwrap() + 1;
        fs::write(path, &text[..end]).unwrap();
    };
    let mut refused = 0;
    for case in expected("tamper").as_array().unwrap() {
        let name = case["case"].as_str().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let dir = copy(&original, folder.path());
        let member = dir.join(case["member"].as_str().unwrap());
        match name.rsplit_once('-').unwrap().1 {
            "flipped" => flip(&member),
            "altered" => other_digest(&member),
            "removed" if name == "evidence-last-event-removed" => without_last_line(&member),
            "removed" => fs::remove_file(&member).unwrap(),
            other => panic!("unknown change {other}"),
        }
        let error = &case["verifiers"]["verify_finalized_run"]["error"];
        match verify(&dir) {
            // Reports and the audit trail are checked by others.
            Ok(_) => assert!(error.is_null(), "{name}"),
            Err(found) => {
                assert_eq!(found.to_string(), error["message"], "{name}");
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 8);
}

#[test]
fn a_running_test_can_be_followed() {
    let (original, run) = run_dir("cli-verdicts");
    let text = fs::read(original.join("evidence.jsonl")).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().join(run.folder_name());
    fs::create_dir(&dir).unwrap();
    let missing = EvidenceReader::open(&dir, run.clone()).unwrap_err();
    assert!(matches!(missing, EvidenceError::Unreadable { .. }));

    let path = dir.join("evidence.jsonl");
    let mut file = fs::File::create(&path).unwrap();
    let mut reader = EvidenceReader::open(&dir, run).unwrap();
    assert!(reader.read_new().unwrap().is_empty());
    let mut kinds = Vec::new();
    // The test writes, and now and then only a part of a line is there.
    for part in text.chunks(700) {
        file.write_all(part).unwrap();
        for event in reader.read_new().unwrap() {
            assert_eq!(event.sequence, kinds.len() as u64 + 1);
            kinds.push(event.kind);
        }
    }
    assert!(reader.is_at_the_end().unwrap());
    assert_eq!(kinds.first(), Some(&EventKind::RunStarted));
    assert_eq!(kinds.last(), Some(&EventKind::RunCompleted));
    assert_eq!(kinds.len(), 44);

    // A program that was stopped in the middle of a line leaves it behind. Python removes it
    // when it goes on.
    file.write_all(b"{\"ates_ver").unwrap();
    assert!(reader.read_new().unwrap().is_empty());
    assert!(!reader.is_at_the_end().unwrap());
    file.set_len(text.len() as u64).unwrap();
    assert!(reader.read_new().unwrap().is_empty());
    // Lines that were read don't go away.
    file.set_len(100).unwrap();
    assert!(reader.read_new().is_err());
}

#[test]
fn a_line_that_is_not_genuine_ends_the_reading() {
    let (original, run) = run_dir("cli-pass");
    let text = fs::read_to_string(original.join("evidence.jsonl")).unwrap();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let other = text.replace(run.as_str(), "RUN-1");
    let other: Vec<&str> = other.split_inclusive('\n').collect();
    for (third, message) in [
        (lines[3], "sequence gap"),
        (lines[1], "sequence gap"),
        (other[2], "belongs to RUN-1"),
        ("\n", "not valid strict JSON"),
        ("{}\n", "has no ates_version"),
        (
            &lines[2].replace("\"sequence\":", "\"sequence\": "),
            "not canonical",
        ),
        (
            &lines[2].replace(event_id(lines[2]), event_id(lines[0])),
            "duplicate event_id",
        ),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let text = [lines[0], lines[1], third, lines[3]].concat();
        fs::write(folder.path().join("evidence.jsonl"), text).unwrap();
        let mut reader = EvidenceReader::open(folder.path(), run.clone()).unwrap();
        // What came before is there, and then nothing more.
        assert_eq!(reader.read_new().unwrap().len(), 2);
        for _ in 0..2 {
            let error = reader.read_new().unwrap_err().to_string();
            assert!(
                error.contains("record 3") && error.contains(message),
                "{error}"
            );
        }
        assert_eq!(reader.last_sequence(), 2);
    }
}

fn event_id(line: &str) -> &str {
    let start = line.find("EVT-").unwrap();
    &line[start..start + 36]
}

#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    use std::os::unix::fs::symlink;
    let (original, run) = run_dir("cli-pass");
    let folder = tempfile::tempdir().unwrap();
    let dir = copy(&original, folder.path());

    let linked = folder.path().join("linked");
    fs::create_dir(&linked).unwrap();
    let linked = linked.join(run.folder_name());
    symlink(&dir, &linked).unwrap();
    assert!(verify(&linked).is_err());
    assert!(EvidenceReader::open(&linked, run.clone()).is_err());

    let evidence = dir.join("evidence.jsonl");
    fs::rename(&evidence, folder.path().join("evidence.jsonl")).unwrap();
    symlink(folder.path().join("evidence.jsonl"), &evidence).unwrap();
    assert!(verify(&dir).is_err());
    assert!(EvidenceReader::open(&dir, run).is_err());
}

/// Every byte of a report follows from the evidence, in both formats.
#[test]
fn reports_are_those_of_python() {
    for case in CASES {
        let (original, _) = run_dir(case);
        let has_sentences = case.starts_with("cli-verdicts");
        let format = if has_sentences {
            Format::V2
        } else {
            Format::V1
        };
        assert_eq!(verify_reports(&original).unwrap(), format, "{case}");

        // Making them again changes nothing, and a run without reports gets new ones.
        let project = tempfile::tempdir().unwrap();
        let runs = project.path().join(".argus/runs");
        fs::create_dir_all(&runs).unwrap();
        let run = copy(&original, &runs);
        let files = ["junit.xml", "report.html", "report.json", "report.md"];
        let files = files.map(|name| Path::new("reports").join(name));
        let read = || {
            let all = files.iter().map(|name| fs::read(run.join(name)).unwrap());
            all.collect::<Vec<_>>()
        };
        let before = read();
        complete(&run).unwrap();
        assert!(read() == before, "{case}");
        fs::remove_dir_all(run.join("reports")).unwrap();
        complete(&run).unwrap();
        assert_eq!(verify_reports(&run).unwrap(), Format::V2);
        assert_eq!(read() == before, has_sentences, "{case}");
        assert_eq!(
            fs::read(run.join("audit.jsonl")).unwrap(),
            fs::read(original.join("audit.jsonl")).unwrap()
        );
    }
}

/// A report that says something else than the evidence is none.
#[test]
fn a_changed_report_is_refused() {
    let (original, _) = run_dir("cli-verdicts");
    for (file, from, to) in [
        ("reports/junit.xml", "2 unproven", "0 unproven"),
        ("reports/report.html", "failed", "passed"),
        ("reports/report.json", "\"failed\": 1", "\"failed\": 0"),
        ("reports/report.md", "failed", "passed"),
        ("reports/report-manifest-0001.json", "sha256:", "sha256:0"),
        (
            "reports/report-manifest-0001.json",
            "renderer-v2",
            "renderer-v3",
        ),
        (
            "reports/report-manifest-0001.json",
            "renderer-v2",
            "renderer-v1",
        ),
        // Reports say how the lists beside the evidence were when they were made.
        ("audit.jsonl", "argus.finalizer", "somebody"),
        ("approvals.jsonl", "", "{}\n"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let run = copy(&original, folder.path());
        let text = fs::read_to_string(run.join(file)).unwrap();
        assert!(text.contains(from));
        fs::write(run.join(file), text.replacen(from, to, 1)).unwrap();
        let error = verify_reports(&run).unwrap_err();
        assert!(
            matches!(error, EvidenceError::NotGenuine(_)),
            "{file}: {error}"
        );
        fs::remove_file(run.join(file)).unwrap();
        assert!(verify_reports(&run).is_err(), "{file}");
    }
}
