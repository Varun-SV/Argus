//! The kinds of checks that the Python version doesn't know (CHK-02).
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

mod common;

use std::fs;
use std::path::Path;

use argus_adapters::{Abilities, Adapter, AdapterError, Element, End, Observation};
use argus_core::actions::{Action, Scope};
use argus_core::spec::TestSpec;
use argus_core::stop::Stop;
use argus_engine::{Clock as _, Replay, Run};

use common::{Case, Heard, Time, TimeLimit, here, stage};

/// An application that looks another way at each of these times, in seconds.
#[derive(Debug)]
struct Screen {
    name: &'static str,
    clock: Time,
    sights: Vec<(f64, Observation)>,
    looks: usize,
}

impl Adapter for Screen {
    fn name(&self) -> &'static str {
        self.name
    }

    fn launch(&mut self, _: &str, _: &Stop) -> Result<(), AdapterError> {
        Ok(())
    }

    fn observe(&mut self, with_picture: bool) -> Result<Observation, AdapterError> {
        self.looks += 1;
        let now = self.clock.now().as_secs_f64();
        let (_, seen) = self.sights.iter().rfind(|(at, _)| *at <= now).unwrap();
        let mut seen = seen.clone();
        seen.picture = with_picture.then(|| b"picture".to_vec());
        Ok(seen)
    }

    fn live_picture(&mut self) -> Option<Vec<u8>> {
        None
    }

    fn abilities(&mut self) -> Abilities {
        unreachable!("there is no model")
    }

    fn act(&mut self, _: &Action, _: &Stop) -> Result<String, AdapterError> {
        unreachable!("there is no model")
    }

    fn close(&mut self) -> Result<(), AdapterError> {
        Ok(())
    }
}

/// How a check ends, what was there, and how often Argus looked.
fn run(
    project: &Path,
    name: &'static str,
    check: &str,
    sights: Vec<(f64, Observation)>,
) -> (String, String, usize) {
    let cases = include_str!("../../../tests/golden/runs/cases.json");
    let cases: Vec<Case> = serde_json::from_str(cases).unwrap();
    let (clock, _, model) = stage(&cases[0], project);
    let mut screen = Screen {
        name,
        clock: clock.clone(),
        sights,
        looks: 0,
    };
    let text = format!("target: {{adapter: {name}, launch: it}}\nsteps: [{{assert: {check}}}]\n");
    let test = TestSpec::parse(&text, None).unwrap();
    let result = Run {
        test: &test,
        project_dir: project,
        adapter: &mut screen,
        environment: here(),
        model: &model,
        scope: &Scope::of_test(&test),
        policy: None,
        replay: Replay::Off,
        stop: &Stop::default(),
        limit: &TimeLimit(None, clock.clone()),
        clock: &clock,
        signer: None,
        follower: Some(&mut Heard::default()),
        on_step: &mut |_| {},
        on_warning: &mut |warning| panic!("{warning}"),
    }
    .start();
    let [step] = result.steps.as_slice() else {
        panic!("{check}: {:?}", result.error);
    };
    let actual = step.actual.clone().unwrap();
    (step.status.name().to_owned(), actual, screen.looks)
}

fn answer(name: &'static str, check: &str, sights: Vec<(f64, Observation)>) -> (String, String) {
    let project = tempfile::tempdir().unwrap();
    let (status, actual, _) = run(project.path(), name, check, sights);
    (status, actual)
}

fn page(text: &str) -> Observation {
    Observation {
        page_text: Some(text.to_owned()),
        address: Some("https://shop.test/".to_owned()),
        ..Observation::new("Shop")
    }
}

fn printed(text: &str) -> Observation {
    Observation {
        stdout: Some(text.to_owned()),
        stderr: Some(String::new()),
        exit_code: Some(0),
        ..Observation::new("CLI: it --error")
    }
}

fn element(kind: &str, name: &str) -> Element {
    Element {
        id: 0,
        kind: kind.to_owned(),
        name: name.to_owned(),
        hint: String::new(),
        state: String::new(),
        edges: [0, 0, 9, 9],
        enabled: true,
        checked: None,
        value: None,
        near: None,
        depth: 0,
        actions: None,
    }
}

fn with(elements: Vec<Element>) -> Vec<(f64, Observation)> {
    let mut page = page("");
    page.elements = elements;
    vec![(0.0, page)]
}

fn expect(found: (String, String), status: &str, actual: &str) {
    assert_eq!((found.0.as_str(), found.1.as_str()), (status, actual));
}

#[test]
fn what_is_not_there_has_to_stay_away() {
    let check = "{text_absent: 'an  ERROR'}";
    let (good, bad) = (page("All is well"), page("There was an error"));
    let sights = |times: &[(f64, &Observation)]| {
        let times = times.iter().map(|(at, seen)| (*at, (*seen).clone()));
        times.collect::<Vec<_>>()
    };
    let project = tempfile::tempdir().unwrap();
    let (status, actual, looks) = run(project.path(), "browser", check, sights(&[(0.0, &good)]));
    expect((status, actual), "pass", "text not found");
    // At the beginning, and after 0.1, 0.3 and 0.5 seconds. The run looks once more.
    assert!((4..=5).contains(&looks), "{looks}");

    // It comes a moment later, and goes away again.
    let flash = sights(&[(0.0, &good), (0.2, &bad), (0.9, &good)]);
    let found = answer("browser", check, flash.clone());
    expect(found, "fail", "text found in window \"Shop\" (waited 0.3s)");
    // A look at one moment can't see that.
    let once = "{text_absent: an error, within: 0}";
    expect(answer("browser", once, flash), "pass", "text not found");

    // Argus waits until it is gone for good.
    let goes = [(0.0, &bad), (1.0, &good), (1.2, &bad), (3.0, &good)];
    expect(
        answer("browser", check, sights(&goes)),
        "pass",
        "text not found",
    );
    let short = "{text_absent: an error, within: 2}";
    let found = answer("browser", short, sights(&goes));
    expect(found, "fail", "text found in window \"Shop\" (waited 2.0s)");
    // It is gone just before the time is up. Argus still looks whether it stays away.
    let late = sights(&[(0.0, &bad), (1.9, &good)]);
    expect(answer("browser", short, late), "pass", "text not found");
    let late = sights(&[(0.0, &bad), (1.9, &good), (2.3, &bad), (2.6, &good)]);
    assert_eq!(answer("browser", short, late).0, "fail");
}

/// An application that shows nothing has not shown that something is absent.
#[test]
fn nothing_at_all_proves_no_absence() {
    let check = "{text_absent: error, within: 0}";
    let gone = Observation {
        alive: false,
        error: Some("the page or the browser has crashed".to_owned()),
        ..Observation::new("(no page)")
    };
    let why = "the application is gone: the page or the browser has crashed";
    expect(
        answer("browser", check, vec![(0.0, gone.clone())]),
        "fail",
        why,
    );
    let none = "{count: {control_type: tr, at_most: 3}, within: 0}";
    expect(answer("browser", none, vec![(0.0, gone)]), "fail", why);

    let mut unreachable = page("");
    unreachable.address = Some("chrome-error://chromewebdata/".to_owned());
    let found = answer("browser", check, vec![(0.0, unreachable)]);
    expect(found, "fail", "the browser could not open the page");

    let missing = Observation {
        alive: false,
        stderr: Some("command not found: it".to_owned()),
        ..printed("")
    };
    let found = answer("cli", check, vec![(0.0, missing)]);
    let why = "the command did not finish: command not found: it";
    expect(found, "fail", why);

    // What Argus can't see could be anywhere.
    let mut long = page("All is well");
    long.is_cut = true;
    let found = answer("browser", check, vec![(0.0, long)]);
    let why = "text not found, but the application shows more than Argus reads";
    expect(found, "error", why);
    let mut long = printed("fine");
    long.dropped = [9, 0];
    let found = answer("cli", check, vec![(0.0, long)]);
    let why = "text not found, but the program printed 9 bytes more than Argus keeps";
    expect(found, "error", why);

    let mut crashed = printed("All is well");
    (crashed.exit_code, crashed.end) = (Some(-11), Some(End::Crashed(-11)));
    let found = answer("cli", check, vec![(0.0, crashed)]);
    expect(found, "fail", "the command crashed (exit code -11)");
}

/// Where a text was cut, nobody knows whether it begins or ends there.
#[test]
fn a_cut_text_has_no_edge() {
    let output = || {
        let mut long = printed("apple pie\nbread\n");
        long.dropped = [9, 0];
        long
    };
    let shown = || {
        let mut long = page("apple pie\nbrea");
        long.is_cut = true;
        long
    };
    for (name, seen, pattern, status) in [
        ("cli", output(), "stdout_matches: '^apple'", "error"),
        ("cli", output(), r"stdout_matches: '\bapple'", "error"),
        ("cli", output(), "stdout_matches: '(?m)^bread$'", "pass"),
        ("cli", output(), "stdout_matches: 'apple'", "pass"),
        (
            "cli",
            output(),
            r"stdout_matches: '(?m)^(apple )?pie'",
            "error",
        ),
        ("cli", output(), r"stdout_matches: 'apple\b'", "pass"),
        (
            "cli",
            output(),
            r"stdout_matches: '(?u:\b)apple|(?-u:\B)apple'",
            "error",
        ),
        ("cli", output(), "stdout_matches: 'cake'", "fail"),
        ("cli", output(), "stderr_matches: '^$'", "pass"),
        ("browser", shown(), "text_matches: 'brea$'", "error"),
        ("browser", shown(), r"text_matches: 'brea\b'", "error"),
        // This one could be found behind the end.
        (
            "browser",
            Observation {
                is_cut: true,
                ..page("1a")
            },
            r"text_matches: 'a(?-u:\B)|a\b$|(?-u:\B)\b$'",
            "error",
        ),
        ("browser", shown(), "text_matches: '(?m)^brea$'", "error"),
        ("browser", shown(), "text_matches: 'brea'", "pass"),
        ("browser", shown(), r"text_matches: 'bre\w+'", "pass"),
        ("browser", shown(), r"text_matches: '[x\n]'", "pass"),
        ("browser", shown(), r"text_matches: '[xyz]'", "fail"),
        ("browser", shown(), r"text_matches: '[xz ]$'", "fail"),
        ("browser", shown(), r"text_matches: 'brea[x\s]'", "fail"),
        ("browser", shown(), "text_matches: '^apple pie'", "pass"),
        ("browser", shown(), "text_matches: '^Shop$'", "pass"),
        ("browser", shown(), "text_matches: 'x'", "fail"),
    ] {
        let check = format!("{{{pattern}, within: 0}}");
        let found = answer(name, &check, vec![(0.0, seen)]);
        assert_eq!(found.0, status, "{pattern}: {}", found.1);
    }
}

/// The title of a command is the command. What a page says in a dialog counts.
#[test]
fn a_text_is_looked_for_where_it_can_be_said() {
    let check = "{text_absent: error}";
    let project = tempfile::tempdir().unwrap();
    let (status, actual, looks) = run(project.path(), "cli", check, vec![(0.0, printed("fine"))]);
    expect((status, actual), "pass", "text not found");
    // A command that has ended isn't waited for.
    assert!(looks <= 3, "{looks}");
    let found = answer("cli", check, vec![(0.0, printed("An Error"))]);
    expect(
        found,
        "fail",
        "text found in the program output (waited 0.1s)",
    );
    let mut asks = page("All is well");
    asks.dialogs = vec!["alert: An error".to_owned()];
    let found = answer(
        "browser",
        "{text_absent: error, within: 0}",
        vec![(0.0, asks)],
    );
    expect(found, "fail", "text found in a dialog: 'alert: An error'");
}

#[test]
fn elements_are_counted() {
    let rows = || {
        let mut icon = element("button", "");
        icon.hint = "Delete".to_owned();
        with(vec![
            element("button", "Delete"),
            element("button", "delete"),
            icon,
            element("button", "Delete all"),
            element("h1", "How to delete"),
        ])
    };
    for (check, status, actual) in [
        ("{name: Delete, is: 5}", "pass", "5 matching elements"),
        (
            "{name: Delete, control_type: BUTTON, is: 4}",
            "pass",
            "4 matching elements",
        ),
        ("{name_is: Delete, is: 3}", "pass", "3 matching elements"),
        (
            "{name_is: Delete, at_least: 4}",
            "fail",
            "3 matching elements",
        ),
        (
            "{name_is: Delete, at_least: 2, at_most: 3}",
            "pass",
            "3 matching elements",
        ),
        (
            "{name_is: Delete, at_most: 2}",
            "fail",
            "3 matching elements",
        ),
        (
            "{control_type: h1, is: 1}",
            "pass",
            "1 matching element, h1 \"How to delete\"",
        ),
        ("{name: Undo, is: 0}", "pass", "no matching element"),
    ] {
        let found = answer("browser", &format!("{{count: {check}, within: 0}}"), rows());
        expect(found, status, actual);
    }
    for (check, status) in [
        ("{element_absent: Undo}", "pass"),
        ("{element_absent: {name: delete, control_type: h2}}", "pass"),
        (
            "{element_absent: {name: delete, control_type: h1}, within: 0}",
            "fail",
        ),
        ("{element_absent: 'Delete  all', within: 0}", "fail"),
    ] {
        assert_eq!(answer("browser", check, rows()).0, status, "{check}");
    }

    // A list that grows is not done at the right number.
    let list = |count: usize| with(vec![element("li", "Item"); count]).remove(0).1;
    let grows = vec![(0.0, list(1)), (0.1, list(3)), (0.5, list(4))];
    let check = "{count: {name: Item, is: 3}, within: 1}";
    let found = answer("browser", check, grows.clone());
    expect(found, "fail", "4 matching elements (waited 1.0s)");
    let check = "{count: {name: Item, at_least: 3}}";
    expect(
        answer("browser", check, grows),
        "pass",
        "3 matching elements",
    );
    // It is drawn anew.
    let redrawn = vec![(0.0, list(3)), (0.1, list(0)), (0.3, list(3))];
    let check = "{count: {name: Item, is: 3}}";
    expect(
        answer("browser", check, redrawn),
        "pass",
        "3 matching elements",
    );

    let mut long = list(3);
    long.is_cut = true;
    for (check, status) in [
        ("{name: Item, is: 3}", "error"),
        ("{name: Item, at_least: 3}", "pass"),
        ("{name: Item, at_most: 2}", "fail"),
    ] {
        let check = format!("{{count: {check}, within: 0}}");
        let found = answer("browser", &check, vec![(0.0, long.clone())]);
        assert_eq!(found.0, status, "{check}");
    }
}

#[test]
fn elements_have_a_state() {
    let form = || {
        let mut agree = element("input", "");
        agree.hint = "I agree".to_owned();
        agree.checked = Some(true);
        let mut save = element("button", "Save");
        save.enabled = false;
        let mut mail = element("input", "");
        mail.hint = "Email".to_owned();
        mail.value = Some("me@home.test".to_owned());
        let mut again = mail.clone();
        again.hint = "Email again".to_owned();
        again.value = Some(String::new());
        with(vec![agree, save, mail, again, element("input", "Password")])
    };
    for (check, status, actual) in [
        (
            "{name: i agree, checked: true}",
            "pass",
            "input \"I agree\" is checked",
        ),
        (
            "{name: I agree, checked: false}",
            "fail",
            "input \"I agree\" is checked",
        ),
        (
            "{name: I agree, checked: true, enabled: true}",
            "pass",
            "input \"I agree\" is enabled and is checked",
        ),
        (
            "{name: Save, enabled: true}",
            "fail",
            "button \"Save\" is disabled",
        ),
        (
            "{name: Save, enabled: false}",
            "pass",
            "button \"Save\" is disabled",
        ),
        (
            "{name: Save, checked: false}",
            "error",
            "button \"Save\" says nothing about being checked",
        ),
        (
            "{name: Email, value: me@home.test}",
            "fail",
            "input \"Email again\" holds ''",
        ),
        (
            "{name_is: Email, value: me@home.test}",
            "pass",
            "input \"Email\" holds 'me@home.test'",
        ),
        (
            "{name_is: Email, value: Me@home.test}",
            "fail",
            "input \"Email\" holds 'me@home.test'",
        ),
        (
            "{name: again, value: ''}",
            "pass",
            "input \"Email again\" holds ''",
        ),
        (
            "{name: Password, value: secret}",
            "error",
            "input \"Password\" holds nothing that Argus reads",
        ),
        (
            "{name: Email, enabled: true}",
            "pass",
            "input \"Email\" is enabled, and 1 more as they should be",
        ),
        (
            "{name: Nobody, enabled: true}",
            "fail",
            "no matching element",
        ),
    ] {
        let check = format!("{{element_state: {check}, within: 0}}");
        expect(answer("browser", &check, form()), status, actual);
    }

    // One that isn't in the list could be different.
    let mut long = form();
    long[0].1.is_cut = true;
    let answer = |check| answer("browser", check, long.clone());
    let check = "{element_state: {name: again, value: ''}, within: 0}";
    let why = "input \"Email again\" holds '', but the application shows more than Argus reads";
    expect(answer(check), "error", why);
    let check = "{element_state: {name: again, value: a}, within: 0}";
    expect(answer(check), "fail", "input \"Email again\" holds ''");
}

#[test]
fn texts_fit_a_pattern() {
    let said = || vec![(0.0, printed("Order 1234 saved\nBye\n"))];
    for (check, status, actual) in [
        (
            r"{text_matches: 'Order \d{4}\b'}",
            "pass",
            "text found: 'Order 1234'",
        ),
        (
            r"{stdout_matches: '(?m)^Bye$'}",
            "pass",
            "text found: 'Bye'",
        ),
        (
            r"{stdout_matches: '^Bye$', within: 0}",
            "fail",
            "no text fits the pattern",
        ),
        (
            r"{stdout_matches: 'order', within: 0}",
            "fail",
            "no text fits the pattern",
        ),
        (r"{stderr_matches: '^$'}", "pass", "text found: ''"),
        (
            r"{stdout_matches: '^$', within: 0}",
            "fail",
            "no text fits the pattern",
        ),
        // That would be the command itself.
        (
            r"{text_matches: '--error', within: 0}",
            "fail",
            "no text fits the pattern",
        ),
    ] {
        expect(answer("cli", check, said()), status, actual);
    }
    let mut seen = page("Total: 12.50 EUR");
    seen.elements = vec![element("button", "")];
    let check = r"{text_matches: '\d+\.\d\d (EUR|USD)'}";
    let found = answer("browser", check, vec![(0.0, seen.clone())]);
    expect(found, "pass", "text found: '12.50 EUR'");
    // A button without a name is no empty text.
    let check = "{text_matches: '^$', within: 0}";
    assert_eq!(answer("browser", check, vec![(0.0, seen)]).0, "fail");
}

#[test]
fn files_of_the_project_are_looked_at() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::create_dir(root.join("out")).unwrap();
    fs::write(root.join("out/report.txt"), "First\r\nAll DONE\r\n").unwrap();
    let wide: Vec<u8> = "\u{feff}Größe: 5"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(root.join("out/wide.txt"), wide).unwrap();
    let of = |check: &str| {
        let (status, actual, _) = run(root, "cli", check, vec![(0.0, printed("fine"))]);
        (status, actual)
    };
    for (check, status, actual) in [
        (
            "{file_exists: out/report.txt}",
            "pass",
            "out/report.txt is there",
        ),
        (
            "{file_exists: out/other.txt, within: 0}",
            "fail",
            "there is no out/other.txt",
        ),
        (
            "{file_exists: out/report.txt/a, within: 0}",
            "fail",
            "there is no out/report.txt/a",
        ),
        ("{file_exists: out, within: 0}", "fail", "out is a folder"),
        (
            r#"{file_contains: {path: out/report.txt, text: "first\nall done"}}"#,
            "pass",
            "text found in out/report.txt",
        ),
        (
            "{file_contains: {path: out/wide.txt, text: 'größe: 5'}}",
            "pass",
            "text found in out/wide.txt",
        ),
        (
            "{file_contains: {path: out/report.txt, text: failed}, within: 0}",
            "fail",
            "text not found in out/report.txt (17 bytes)",
        ),
    ] {
        expect(of(check), status, actual);
    }
    // A file is waited for, although the command has ended.
    expect(
        of("{file_exists: out/other.txt, within: 1}"),
        "fail",
        "there is no out/other.txt (waited 1.0s)",
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let elsewhere = tempfile::tempdir().unwrap();
        fs::write(elsewhere.path().join("a.txt"), "secret").unwrap();
        symlink(elsewhere.path(), root.join("away")).unwrap();
        symlink(root.join("out"), root.join("inside")).unwrap();
        let found = of("{file_contains: {path: away/a.txt, text: secret}, within: 0}");
        expect(found, "fail", "away/a.txt leads out of the project");
        assert_eq!(of("{file_exists: inside/report.txt}").0, "pass");
    }
}
