//! Black-box checks of the `argus-next` preview binary.

use std::process::Command;

fn argus_next() -> Command {
    Command::new(env!("CARGO_BIN_EXE_argus-next"))
}

#[test]
fn version_prints_name_and_version() {
    let out = argus_next().arg("--version").output().expect("binary runs");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf-8");
    assert_eq!(
        stdout.trim(),
        format!("argus-next {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn help_succeeds_and_mentions_preview() {
    let out = argus_next().arg("--help").output().expect("binary runs");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf-8");
    assert!(stdout.contains("Usage: argus-next"));
    assert!(stdout.contains("preview"));
}

#[test]
fn no_arguments_list_the_commands() {
    let out = argus_next().output().expect("binary runs");
    assert_eq!(out.status.code(), Some(2));
    let text = String::from_utf8(out.stderr).expect("utf-8");
    assert!(text.contains("Usage: argus-next"), "{text}");
    assert!(text.contains("init"), "{text}");
}

#[test]
fn a_command_that_is_not_there_yet_exits_with_usage_error() {
    let out = argus_next().arg("run").output().expect("binary runs");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn init_says_what_it_made_and_what_comes_next() {
    let project = tempfile::tempdir().expect("temporary folder");
    let out = argus_next()
        .arg("init")
        .current_dir(project.path())
        .output()
        .expect("binary runs");
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).expect("utf-8");
    for part in [
        "✓ initialized ",
        "config.yaml",
        "notepad.test.yaml",
        "argus run",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert!(
        !text.contains('\u{1b}'),
        "colors without a terminal: {text:?}"
    );
    assert!(project.path().join(".argus/config.yaml").is_file());
}

#[test]
fn init_explains_why_it_could_not_work() {
    let project = tempfile::tempdir().expect("temporary folder");
    std::fs::write(project.path().join(".argus"), "a file").expect("written");
    let out = argus_next()
        .arg("init")
        .current_dir(project.path())
        .output()
        .expect("binary runs");
    assert_eq!(out.status.code(), Some(2));
    let text = String::from_utf8(out.stderr).expect("utf-8");
    assert!(text.contains("can't be set up"), "{text}");
    assert!(text.contains(".argus"), "{text}");
}
