//! `argus-next keys` and `argus-next verify`, on two made-up computers.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::json;
use tempfile::TempDir;

/// A computer with a user of its own, as far as Argus can tell.
struct Computer(TempDir);

impl Computer {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    /// Exit code and everything that was printed.
    fn argus(&self, arguments: &[&str], typed: &str) -> (i32, String) {
        let home = self.0.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_argus-next"));
        command.current_dir(self.0.path()).args(arguments);
        for name in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            command.env(name, &home);
        }
        command.env("XDG_DATA_HOME", home.join("data"));
        command.env_remove("ARGUS_EXECUTION_ENVIRONMENT");
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let _ = child.stdin.take().unwrap().write_all(typed.as_bytes());
        let output = child.wait_with_output().unwrap();
        let text = [output.stdout, output.stderr].concat();
        (
            output.status.code().unwrap(),
            String::from_utf8(text).unwrap(),
        )
    }

    fn verify(&self, run: &Path, more: &[&str]) -> (i32, String) {
        let run = run.to_str().unwrap();
        self.argus(&[&["verify", run], more].concat(), "")
    }

    /// Run a test and answer with the folder of the run.
    fn run_a_test(&self) -> (PathBuf, String) {
        let argus = self.0.path().join(".argus");
        fs::create_dir_all(&argus).unwrap();
        fs::write(argus.join("config.yaml"), r#"{"provider": "ollama"}"#).unwrap();
        let program = format!("\"{}\" --version", env!("CARGO_BIN_EXE_argus-next"));
        let test = json!({
            "target": {"adapter": "cli", "launch": program},
            "steps": [{"assert": {"exit_code_is": 0}}],
        });
        fs::write(argus.join("one.test.yaml"), test.to_string()).unwrap();
        let (code, text) = self.argus(&["run"], "");
        assert_eq!(code, 0, "{text}");
        let report = text.lines().find(|line| line.starts_with("report: "));
        let report = Path::new(report.unwrap().trim_start_matches("report: "));
        let run = self
            .0
            .path()
            .join(report)
            .ancestors()
            .nth(2)
            .unwrap()
            .into();
        (run, text)
    }
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

#[test]
fn somebody_else_can_check_a_result() {
    let (ada, ben) = (Computer::new(), Computer::new());
    let (code, text) = ada.argus(&["keys", "show"], "");
    assert!(code == 2 && text.contains("there is no key yet"), "{text}");
    // Without a key nothing is signed.
    let (unsigned, text) = ada.run_a_test();
    assert!(!text.contains("signed:"), "{text}");
    let (code, text) = ada.verify(&unsigned, &[]);
    assert!(code == 1 && text.contains("✓ Files:"), "{text}");
    assert!(
        text.contains("✗ Signature: this run isn't signed"),
        "{text}"
    );

    let (code, text) = ada.argus(&["keys", "create"], "");
    assert_eq!(code, 0, "{text}");
    let (_, key) = ada.argus(&["keys", "show"], "");
    let key = key.trim();
    assert!(
        key.starts_with("argus-ed25519:") && text.contains(key),
        "{text}"
    );
    let (code, text) = ada.argus(&["keys", "create"], "");
    assert!(
        code == 2 && text.contains(&format!("there is a key already: {key}")),
        "{text}"
    );
    let (run, text) = ada.run_a_test();
    assert!(text.contains("signed: "), "{text}");
    let (code, text) = ada.verify(&run, &[]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("trusted, your own"), "{text}");
    assert!(text.contains("The test passed on 2"), "{text}");
    assert!(text.contains("1 of 1 checks held."), "{text}");

    // Ben gets the folder, and nothing else.
    let here = ben.0.path().join(run.file_name().unwrap());
    copy(&run, &here);
    let (code, text) = ben.verify(&here, &[]);
    assert_eq!(code, 1, "{text}");
    for part in [
        "✓ Files:",
        "✓ Signature: valid",
        &format!("✗ Key:       not trusted here: {key}"),
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    // Then he hears from Ada what her key is.
    let (code, text) = ben.verify(&here, &["--key", key]);
    assert!(
        code == 0 && text.contains("trusted, the one that you gave"),
        "{text}"
    );
    let trusted = ben.0.path().join("trusted.txt");
    fs::write(
        &trusted,
        format!("# people\n\n{key} Ada from the test team\n"),
    )
    .unwrap();
    let trusted = trusted.to_str().unwrap();
    let (code, text) = ben.verify(&here, &["--trust", trusted]);
    assert!(
        code == 0 && text.contains("trusted, Ada from the test team"),
        "{text}"
    );
    // Somebody else's key says nothing about this run.
    ben.argus(&["keys", "create"], "");
    let (_, other) = ben.argus(&["keys", "show"], "");
    let (code, text) = ben.verify(&here, &["--key", other.trim()]);
    assert!(code == 1 && text.contains("not trusted here"), "{text}");

    // A report that says something better doesn't get through.
    let report = here.join("reports/report.html");
    let words = fs::read(&report).unwrap();
    fs::write(
        &report,
        [&words, &b"<p>Ada checked everything</p>"[..]].concat(),
    )
    .unwrap();
    let (code, text) = ben.verify(&here, &["--key", key]);
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("✗ Files:     the reports can't be relied on: report.html"),
        "{text}"
    );
    fs::write(&report, words).unwrap();
    fs::remove_file(here.join("evidence.jsonl")).unwrap();
    let (code, text) = ben.verify(&here, &["--key", key]);
    assert!(
        code == 1 && text.contains("✗ Files:     evidence.jsonl can't be read"),
        "{text}"
    );
    let renamed = ben.0.path().join("result");
    copy(&run, &renamed);
    let (code, text) = ben.verify(&renamed, &["--key", key]);
    assert!(
        code == 1 && text.contains("has another name than the run"),
        "{text}"
    );

    // Without the key, new runs aren't signed, and the old ones still are.
    let (code, text) = ada.argus(&["keys", "remove"], "n\n");
    assert!(code == 0 && !text.contains("Key removed."), "{text}");
    let (code, text) = ada.argus(&["keys", "remove"], "y\n");
    assert!(code == 0 && text.contains("Key removed."), "{text}");
    let (_, text) = ada.run_a_test();
    assert!(!text.contains("signed:"), "{text}");
    let (code, text) = ada.verify(&run, &["--key", key]);
    assert_eq!(code, 0, "{text}");
}

/// The checks of old versions could hold whatever happened.
#[test]
fn a_result_of_an_old_version_says_so() {
    let stores = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/ates/stores");
    let here = Computer::new();
    for (name, is_old) in [("cli-verdicts-0.1.8", true), ("cli-verdicts", false)] {
        let runs = format!("{name}/project/.argus/runs");
        let entries = fs::read_dir(stores.join(runs)).unwrap();
        let mut folders = entries.map(|entry| entry.unwrap().path());
        let run = folders.find(|path| path.is_dir()).unwrap();
        let (_, text) = here.verify(&run, &[]);
        assert!(text.contains(" confirmed by a check"), "{text}");
        let warning = "An old version of Argus made this run, or an unknown one.";
        assert_eq!(text.contains(warning), is_old, "{text}");
    }
}

#[test]
fn what_is_no_run_or_no_key_is_refused() {
    let here = Computer::new();
    let folder = here.0.path().to_str().unwrap().to_owned();
    fs::write(here.0.path().join("keys.txt"), "ssh-ed25519 AAAA\n").unwrap();
    for (arguments, why) in [
        (vec!["verify", &folder], "is not the folder of a run"),
        (vec!["verify", "nothing-here"], "can't be read"),
        (vec!["verify", "keys.txt"], "give the folder of a run"),
        (
            vec!["verify", ".", "--key", "ssh-ed25519"],
            "a key looks like",
        ),
        (
            vec!["verify", ".", "--trust", "keys.txt"],
            "line 1 of keys.txt: a key looks like argus-ed25519:",
        ),
        (
            vec!["verify", ".", "--trust", "gone.txt"],
            "gone.txt can't be read",
        ),
    ] {
        let (code, text) = here.argus(&arguments, "");
        assert!(code == 2 && text.contains(why), "{arguments:?}: {text}");
    }
}
