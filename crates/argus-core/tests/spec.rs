//! Test files against the recorded behaviour of the Python version (`tests/golden/config`),
//! and the rules for checks that those files don't reach.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

mod common;

use std::fs;
use std::path::Path;

use argus_core::actions::Scope;
use argus_core::spec::{Assertion, Check, GuestPath, Step, TestSpec, discover, unusable_checks};
use argus_core::verdicts::{Outcome, Verdict, checks_after, classify};
use serde_json::{Value as Json, json};

use common::{golden, plain, read_json};

fn parse(text: &str) -> TestSpec {
    TestSpec::parse(text, None).unwrap()
}

fn problem(text: &str) -> String {
    TestSpec::parse(text, None).unwrap_err().to_string()
}

fn step(step: &Step) -> Json {
    match step {
        Step::Sentence { text, .. } => {
            json!({ "class": "NLStep", "kind": step.kind(), "text": text })
        }
        Step::Check(check) => {
            let mut value = json!({
                "assertion": check.assertion.name(),
                "class": "AssertStep",
                "describe": check.to_string(),
                "expected": plain(&check.expected),
                "kind": step.kind(),
            });
            if let Some(seconds) = check.own_limit_s() {
                value["within"] = json!(seconds);
            }
            value
        }
    }
}

fn interpretation(spec: &TestSpec) -> Json {
    let staging = |file: &argus_core::spec::StageFile| {
        json!({
            "source": file.source,
            "destination": file.destination.as_str(),
            "sha256": file.sha256,
        })
    };
    json!({
        "adapter": spec.adapter,
        "collect": spec.collect.iter().map(GuestPath::as_str).collect::<Vec<_>>(),
        "continue_on_failure": spec.continue_on_failure,
        "file_name": spec.file_name(),
        "launch": spec.launch,
        "name": spec.name,
        "path": format!("<PROJECT>/.argus/{}", spec.file_name()),
        "retries": spec.retries,
        "staging": spec.staging.iter().map(staging).collect::<Vec<_>>(),
        "steps": spec.steps.iter().map(step).collect::<Vec<_>>(),
    })
}

#[test]
fn test_files_mean_the_same_as_in_python() {
    let mut count = 0;
    for file in fs::read_dir(golden().join("expected/spec")).unwrap() {
        let file = file.unwrap().path();
        let expected = read_json(&file);
        let case = expected["case"].as_str().unwrap();
        let input = expected["input"]["files"][0]["path"].as_str().unwrap();
        let read = TestSpec::load(&golden().join(input));
        if expected["outcome"] == "loaded" {
            assert_eq!(interpretation(&read.unwrap()), expected["value"], "{case}");
        } else {
            let message = read.unwrap_err().to_string();
            // Where Python fails inside itself, Argus says in its own words what is wrong.
            let wanted = match case {
                "spec/retries-list" => "retries must be a whole number, got: [1]",
                "spec/retries-not-integer" => "retries must be a whole number, got: 'twice'",
                "spec/steps-not-iterable" => "steps must be a list, got: 5",
                _ => expected["error"]["message"].as_str().unwrap(),
            };
            // The Python version has only the first kinds of checks.
            let message = match message.split_once(", text_absent, ") {
                Some((first, more)) if case == "spec/assert-unknown-kind" => {
                    assert!(more.ends_with("file_exists, file_contains"), "{more}");
                    first.to_owned()
                }
                _ => message,
            };
            assert_eq!(message, wanted, "{case}");
        }
        count += 1;
    }
    assert_eq!(count, 52);
}

const RUNS: &str = "target: {adapter: cli, launch: tool}\n";

#[test]
fn a_number_of_seconds_is_checked() {
    let within = |value: &str| {
        let text = format!("{RUNS}steps: [{{assert: {{text_visible: a, within: {value}}}}}]");
        TestSpec::parse(&text, None).map(|spec| spec.steps[0].to_string())
    };
    assert_eq!(within("3600").unwrap(), "text_visible: 'a' (within 3600s)");
    assert_eq!(within("0.25").unwrap(), "text_visible: 'a' (within 0.25s)");
    for (value, shown) in [
        ("3600.5", "3600.5"),
        (".nan", "nan"),
        ("true", "True"),
        ("'5'", "'5'"),
        ("1000000000000000000000000", "1000000000000000000000000"),
    ] {
        let message = within(value).unwrap_err().to_string();
        assert_eq!(
            message,
            format!("within must be a number of seconds from 0 to 3600, got: {shown}")
        );
    }
    let message = within("~").unwrap_err().to_string();
    assert_eq!(message, "within needs a number of seconds");

    let check = Check::new(Assertion::TextVisible, "a".into());
    assert!((check.limit_s() - 5.0).abs() < f64::EPSILON);
    assert!(check.clone().with_limit(0.0).unwrap().limit_s().abs() < f64::EPSILON);
    assert!(check.with_limit(-1.0).is_err());
}

#[test]
fn a_check_that_could_never_decide_anything_is_named() {
    for (adapter, check, reason) in [
        ("cli", "text_visible: ''", Some("no text to look for")),
        ("cli", "text_visible: ' '", Some("no text to look for")),
        ("cli", "text_visible: ~", Some("no text to look for")),
        ("cli", "text_visible: [a]", Some("needs one text")),
        ("cli", "text_visible: 0", None),
        ("gui", "element_exists: {name: Save}", None),
        ("gui", "element_exists: Save", None),
        (
            "gui",
            "element_exists: {name: ''}",
            Some("names no element"),
        ),
        ("gui", "element_exists: {}", Some("names no element")),
        (
            "gui",
            "element_exists: {role: a, id: b, name: c}",
            Some("can't check id, role;"),
        ),
        (
            "gui",
            "process_running: 'true'",
            Some("true or false, without quotes"),
        ),
        ("gui", "process_running: false", None),
        ("cli", "exit_code_is: ' 3 '", None),
        ("cli", "exit_code_is: true", Some("needs a whole number")),
        ("cli", "exit_code_is: 1.0", Some("needs a whole number")),
        ("cli", "exit_code_is: done", Some("needs a whole number")),
        (
            " CLI ",
            "url_contains: a",
            Some("the cli adapter reads no web address"),
        ),
        (
            "terminal",
            "dialog_open: a",
            Some("the terminal adapter reads no dialogs"),
        ),
        ("web", "dialog_open: a", Some("reads no dialogs")),
        ("web", "url_contains: a", None),
        ("web", "stdout_contains: a", Some("reads no program output")),
        ("desktop-gui", "exit_code_is: 0", Some("reads no exit code")),
        ("desktop-gui", "dialog_open: a", None),
        (
            "x11",
            "element_exists: a",
            Some("reads no interface elements"),
        ),
        ("something-else", "element_exists: a", None),
        ("web", "text_absent: Error", None),
        ("web", "text_absent: ' '", Some("no text to look for")),
        ("web", "element_absent: Save", None),
        (
            "web",
            "element_absent: {name_is: Save, control_type: button}",
            None,
        ),
        (
            "web",
            "element_absent: {name_is: a, name: b}",
            Some("not both"),
        ),
        ("web", "element_absent: {}", Some("names no element")),
        (
            "web",
            "element_absent: {role: a}",
            Some("can't check role; only name, name_is and control_type are"),
        ),
        (
            "cli",
            "element_absent: a",
            Some("the cli adapter reads no interface elements, so this can never decide anything"),
        ),
        (
            "x11",
            "count: {name: a, is: 0}",
            Some("so this can never decide anything"),
        ),
        (
            "cli",
            "element_state: {name: a, enabled: true}",
            Some("so this can never hold"),
        ),
        (
            "web",
            "element_state: {name: a, checked: true, value: ''}",
            None,
        ),
        ("web", "element_state: {name: a, value: 5}", None),
        (
            "web",
            "element_state: {name: a}",
            Some("needs enabled, checked or value"),
        ),
        (
            "web",
            "element_state: {enabled: true}",
            Some("names no element"),
        ),
        (
            "web",
            "element_state: {name: a, enabled: 'yes'}",
            Some("enabled must be true or false, without quotes"),
        ),
        (
            "web",
            "element_state: {name: a, value: ~}",
            Some("value must be a text"),
        ),
        (
            "web",
            "element_state: Save",
            Some("must be written like {name: I agree, checked: true}"),
        ),
        (
            "web",
            "element_state: {name: [a], value: b}",
            Some("name must be one text"),
        ),
        ("web", "count: {name: a, is: 3}", None),
        ("web", "count: {name: a, at_least: 1, at_most: 1}", None),
        (
            "web",
            "count: {name: a}",
            Some("needs is, at_least or at_most"),
        ),
        (
            "web",
            "count: {name: a, is: '3'}",
            Some("is must be a whole number from 0 on"),
        ),
        (
            "web",
            "count: {name: a, at_most: -1}",
            Some("at_most must be a whole number from 0 on"),
        ),
        (
            "web",
            "count: {name: a, at_least: 0}",
            Some("always at least 0"),
        ),
        (
            "web",
            "count: {name: a, is: 1, at_most: 2}",
            Some("can't be together"),
        ),
        (
            "web",
            "count: {name: a, at_least: 3, at_most: 2}",
            Some("can never hold"),
        ),
        ("cli", r"stdout_matches: '^Order \d+$'", None),
        ("cli", "stdout_matches: '^$'", None),
        (
            "cli",
            "stdout_matches: '(a'",
            Some("no pattern that Argus understands: unclosed group"),
        ),
        ("cli", "stdout_matches: 'a*'", Some("fits any text")),
        ("cli", "stdout_matches: '^.{0,10}$'", None),
        ("cli", "stdout_matches: ''", Some("no text to look for")),
        ("web", "stderr_matches: a", Some("reads no program output")),
        ("web", "text_matches: a", None),
        ("cli", "file_exists: out/a.txt", None),
        (
            "cli",
            "file_exists: ../a.txt",
            Some("needs a path inside the project"),
        ),
        (
            "cli",
            "file_exists: /etc/passwd",
            Some("needs a path inside the project"),
        ),
        (
            "cli",
            "file_exists: 'C:\\a.txt'",
            Some("needs a path inside the project"),
        ),
        ("gui", "file_contains: {path: a.txt, text: b}", None),
        (
            "gui",
            "file_contains: {path: a.txt}",
            Some("no text to look for"),
        ),
        (
            "gui",
            "file_contains: a.txt",
            Some("must be written like {path: out/report.txt, text: Done}"),
        ),
    ] {
        let spec = parse(&format!("{RUNS}steps: [Do it, {{assert: {{{check}}}}}]"));
        let found = unusable_checks(&spec.steps, adapter);
        match reason {
            None => assert!(found.is_empty(), "{adapter} {check}: {found:?}"),
            Some(reason) => {
                assert_eq!(found.len(), 1, "{adapter} {check}");
                assert!(found[0].starts_with("step 2 ("), "{}", found[0]);
                assert!(found[0].contains(reason), "{}", found[0]);
            }
        }
    }
}

#[test]
fn a_sentence_is_proven_by_the_checks_directly_after_it() {
    use Outcome::{Error, Fail, Pass, Skipped};

    let spec = parse(&format!(
        "{RUNS}setup: [Prepare]\nsteps:\n- Do it\n- assert: {{stdout_contains: a}}\n\
         - assert: {{process_running: true}}\n- Look\n- assert: {{process_running: true}}\n\
         teardown: [Close]\n"
    ));
    let steps = &spec.steps;
    assert_eq!(checks_after(steps, 0), 1..1);
    assert_eq!(checks_after(steps, 1), 2..4);
    assert_eq!(checks_after(steps, 6), 7..7);
    assert!(spec.requires_model());
    assert!(!steps[6].needs_model());

    let verdicts = |outcomes: &[Outcome], adapter: &str| {
        let verdicts = classify(steps, outcomes, adapter);
        assert!([2, 3, 5, 6].iter().all(|check| verdicts[*check].is_none()));
        [0, 1, 4].map(|sentence| verdicts[sentence].map_or("-", Verdict::name))
    };
    let all = [Pass; 7];
    assert_eq!(verdicts(&all, "cli"), ["unproven", "proven", "unproven"]);
    // In a window, a program that still runs does say something.
    assert_eq!(verdicts(&all, "gui"), ["unproven", "proven", "proven"]);
    assert_eq!(
        verdicts(&[Pass, Pass, Pass, Fail], "cli"),
        ["unproven", "failed", "-"]
    );
    assert_eq!(
        verdicts(&[Pass, Pass, Fail, Error], "cli"),
        ["unproven", "error", "-"]
    );
    assert_eq!(
        verdicts(&[Pass, Pass, Pass, Skipped], "cli"),
        ["unproven", "unproven", "-"]
    );
    assert_eq!(verdicts(&[Fail], "cli"), ["failed", "-", "-"]);
    assert_eq!(verdicts(&[Error, Skipped], "cli"), ["error", "-", "-"]);
}

#[test]
fn test_files_are_found_in_the_order_of_their_names() {
    let folder = tempfile::tempdir().unwrap();
    assert!(discover(folder.path()).is_empty());
    let argus = folder.path().join(".argus");
    fs::create_dir(&argus).unwrap();
    for name in [
        "b.test.yaml",
        "a.test.yaml",
        "a.yaml",
        "config.yaml",
        ".test.yaml",
    ] {
        fs::write(argus.join(name), "").unwrap();
    }
    let found: Vec<_> = discover(folder.path())
        .iter()
        .map(|path| path.strip_prefix(&argus).unwrap().to_owned())
        .collect();
    let wanted = [".test.yaml", "a.test.yaml", "b.test.yaml"];
    assert_eq!(found, wanted.map(|name| Path::new(name).to_owned()));
}

#[test]
fn a_problem_is_said_in_plain_words() {
    assert_eq!(
        problem(&format!("{RUNS}steps: [a]\nretries: 1e400")),
        "retries must be a whole number, got: '1e400'"
    );
    assert_eq!(
        problem(&format!("{RUNS}setup: 5")),
        "setup must be a list, got: 5"
    );
    let missing = TestSpec::load(Path::new("no-such-file.test.yaml")).unwrap_err();
    assert!(
        missing
            .to_string()
            .starts_with("no-such-file.test.yaml can't be read")
    );
}

/// The same as in the desktop app of the Python version.
#[test]
fn a_draft_says_what_is_missing() {
    let missing = |launch: &str, step: &str| {
        let text = format!("target: {{adapter: cli, launch: '{launch}'}}\nsteps: [{step}]\n");
        let test = TestSpec::parse(&text, None).unwrap();
        test.missing().map(str::to_owned)
    };
    for (launch, step, place) in [
        (
            "tool",
            "'[TODO: say how] and wait'",
            Some("[TODO: say how]"),
        ),
        (
            "tool",
            "'press [Save] and [insert-NAME]'",
            Some("[insert-NAME]"),
        ),
        ("tool", "'press [TODOS]'", None),
        (
            "tool",
            "{assert: {text_visible: ' [EXPECTED] '}}",
            Some("[EXPECTED]"),
        ),
        ("tool", "{assert: {text_visible: '[TODO] milk'}}", None),
        ("tool", "{assert: {exit_code_is: 0}}", None),
        ("tool [REPLACE_FILE]", "wait", Some("[REPLACE_FILE]")),
        ("tool [TODO]", "wait", None),
        ("tool [ü", "'[expecteü]'", None),
    ] {
        assert_eq!(missing(launch, step).as_deref(), place, "{launch} {step}");
    }
}

/// What a test file allows comes on top of its target (UNT-02).
#[test]
fn a_test_can_allow_more_than_its_target() {
    let steps = "steps: [{assert: {exit_code_is: 0}}]\n";
    let allows = |allow: &str, adapter: &str, launch: &str| {
        let target = format!("target: {{adapter: {adapter}, launch: '{launch}'}}\n");
        let spec = TestSpec::parse(&format!("{target}{steps}{allow}"), None);
        spec.map(|spec| Scope::of_test(&spec))
            .map_err(|error| error.to_string())
    };
    let scope = allows("allow: {commands: [npm test, npm run *]}", "cli", "tool").unwrap();
    assert_eq!(
        scope.about_commands().as_deref(),
        Some(
            "This test may only run these commands: tool, npm test, npm run *. Where * stands, \
             arguments can follow."
        )
    );
    let scope = allows("allow:\n", "cli", "tool").unwrap();
    assert_eq!(scope, Scope::of_target("cli", "tool"));
    assert_eq!(
        scope.about_commands().as_deref(),
        Some("This test may only run these commands: tool.")
    );
    let login = "allow: {origins: ['https://login.test/start?a=b']}";
    let scope = allows(login, "browser", "https://shop.test/cart").unwrap();
    assert_eq!(
        scope.about_pages(),
        "This test may only open pages of: https://shop.test, https://login.test."
    );
    assert!(scope.check_address("https://login.test/other").is_ok());
    assert!(scope.check_address("https://login.test.evil/").is_err());

    let form = "allow must be {origins: [...], commands: [...]}";
    for (allow, problem) in [
        ("allow: everything", form),
        ("allow: {commands: npm test}", form),
        ("allow: {command: [npm test]}", form),
        ("allow: {1: [npm test]}", form),
        ("allow: {commands: [1]}", "allow: 1 must be a text"),
        (
            "allow: {commands: ['*']}",
            "allow: '*' is no command. Every command can only be allowed when the test is started",
        ),
        (
            "allow: {origins: ['javascript:alert(1)']}",
            "allow: 'javascript:alert(1)' is no address of a site, such as https://example.com",
        ),
    ] {
        assert_eq!(
            allows(allow, "cli", "tool").unwrap_err(),
            problem,
            "{allow}"
        );
    }
}

/// A pattern that is found in any text proves nothing. One that isn't is never refused.
#[test]
fn a_pattern_says_something() {
    let fits_any = |pattern: &str| {
        let check = format!("stdout_matches: '{pattern}'");
        let spec = parse(&format!("{RUNS}steps: [{{assert: {{{check}}}}}]"));
        let found = unusable_checks(&spec.steps, "cli");
        assert!(found.len() < 2, "{found:?}");
        found
            .iter()
            .any(|problem| problem.contains("fits any text"))
    };
    for pattern in [
        "a*",
        "a?b*",
        "(a*)",
        "a|b*",
        "^",
        "$",
        "^a*",
        "a*$",
        "(^.*)",
        "(?s)^.*$",
        r"^[\s\S]*$",
        r"^(.|\n)*$",
        r"^\s*(?s:.*)$",
        "(?m)^.*$",
        "x|(?m)^(.*)$",
    ] {
        assert!(fits_any(pattern), "{pattern}");
    }
    for pattern in [
        "a",
        "a+",
        "^$",
        "^a*$",
        ".",
        "^.*$",
        "^.{0,10}$",
        "(?s)^.{0,10}$",
        "^[^a-z]*$",
        "^([^E]|E[^R])*$",
        r"\b",
        "(?m)^a*$",
        "(?m)^$",
        r"^\s*$",
        "^.*x",
        "(?s)^.+$",
    ] {
        assert!(!fits_any(pattern), "{pattern}");
    }
}
