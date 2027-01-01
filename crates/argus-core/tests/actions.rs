//! Actions of a model against the decisions of the Python version
//! (`tests/golden/actions`), and the limits of a test.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::path::Path;

use argus_core::actions::{
    Action, ActionError, Click, CommandRule, Commands, Kind, Origin, Place, Scope,
};
use serde_json::{Value, json};

fn read(file: &str) -> Vec<Value> {
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/actions");
    serde_json::from_slice(&fs::read(golden.join(file)).unwrap()).unwrap()
}

fn action(answer: Value) -> Action {
    Action::from_model(&answer).unwrap()
}

#[test]
fn actions_are_decided_as_in_python() {
    let (inputs, expected) = (read("inputs.json"), read("expected.json"));
    assert!(inputs.len() > 350 && inputs.len() == expected.len());
    let mut wrong = Vec::new();
    for (input, wanted) in inputs.iter().zip(&expected) {
        let found = match Action::from_model(input) {
            Ok(action) => json!({ "action": action.document() }),
            Err(ActionError::Invalid(message)) => json!({ "invalid": message }),
            Err(ActionError::Forbidden(message)) => json!({ "forbidden": message }),
            Err(ActionError::OutOfScope(message)) => json!({ "out of scope": message }),
        };
        if &found != wanted {
            wrong.push(format!("{input}\n  Python: {wanted}\n  here:   {found}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn an_action_has_only_possible_parts() {
    let clicked = action(json!({"action": "Double_Click", "element_id": "7", "x": 1.9, "y": 2}));
    let place = Place {
        element: Some(7),
        point: Some((1, 2)),
    };
    assert_eq!(clicked.kind(), &Kind::Click(Click::Double, place));
    let Kind::Key(chord) = action(json!({"action": "key", "keys": "Shift+Ctrl+F12"}))
        .kind()
        .clone()
    else {
        panic!("a key is pressed");
    };
    assert_eq!(
        (chord.ctrl(), chord.alt(), chord.shift(), chord.key()),
        (true, false, true, "f12")
    );
    assert_eq!(chord.to_string(), "ctrl+shift+f12");

    // Python lets these through, and the application can't do anything with them.
    for answer in [
        json!({"action": "wait", "seconds": "nan"}),
        json!({"action": "click", "element_id": 1e300}),
        json!({"action": "click", "x": 1, "y": u64::MAX}),
    ] {
        assert!(Action::from_model(&answer).is_err(), "{answer}");
    }
}

fn opens(scope: &Scope, url: &str) -> bool {
    scope
        .check(&action(json!({"action": "navigate", "url": url})))
        .is_ok()
}

#[test]
fn a_web_test_stays_on_its_site() {
    let scope = Scope::of_target("browser", "https://shop.example.test/start?x=1");
    for url in [
        "https://shop.example.test",
        "https://shop.example.test:443/a/../b#c",
        "HTTPS://Shop.Example.test/a",
        "https://user:word@shop.example.test/",
        "https:\\\\shop.example.test\\a",
    ] {
        assert!(opens(&scope, url), "{url}");
    }
    for url in [
        "http://shop.example.test/",
        "https://shop.example.test:8443/",
        "https://example.test/",
        "https://shop.example.test.evil.test/",
        "https://shop.example.test@evil.test/",
        "https://evil.test/?https://shop.example.test",
        "https://evil.test\\@shop.example.test/",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,hi",
        "about:blank",
        "blob:https://shop.example.test/1",
        "view-source:https://shop.example.test/",
        "shop.example.test",
        "/start",
    ] {
        assert!(!opens(&scope, url), "{url}");
        // A link may have led there. Then a test can look and go back, and do nothing else.
        let click = action(json!({"action": "click", "x": 1, "y": 1}));
        assert!(scope.check_on_page(&click, url).is_err(), "{url}");
        let back = action(json!({"action": "navigate", "url": "https://shop.example.test/"}));
        assert!(scope.check_on_page(&back, url).is_ok(), "{url}");
    }
    // The message names the place and keeps the rest of the address to itself.
    let open = json!({"action": "navigate", "url": "https://a.test/private?word=1"});
    assert_eq!(
        scope.check(&action(open)),
        Err(ActionError::OutOfScope(
            "https://a.test is outside of what this test may open (https://shop.example.test)"
                .to_owned()
        ))
    );

    let mut wider = scope;
    wider
        .origins
        .push(Origin::of("https://login.example.test/any").unwrap());
    assert!(opens(&wider, "https://login.example.test/other"));
    assert!(opens(&wider, "https://shop.example.test/"));
}

#[test]
fn a_test_of_local_pages_stays_in_their_folder() {
    let scope = Scope::of_target("browser", "file:///home/me/site/index.html");
    for url in [
        "file:///home/me/site/a.html",
        "file:///home/me/site/b/c.html?x#y",
    ] {
        assert!(opens(&scope, url), "{url}");
    }
    for url in [
        "file:///home/me/secret.txt",
        "file:///home/me/site/../secret.txt",
        "file:///home/me/site/%2e%2e/secret.txt",
        "file:///home/me/site/..%2fsecret.txt",
        "file:///home/me/site/..%5Csecret.txt",
        "file:///home/me/site2/a.html",
        "file://server/home/me/site/a.html",
        "http://localhost/home/me/site/a.html",
    ] {
        assert!(!opens(&scope, url), "{url}");
    }
}

fn runs(scope: &Scope, command: &str) -> bool {
    scope
        .check(&action(json!({"action": "run", "command": command})))
        .is_ok()
}

#[test]
fn a_command_line_test_runs_only_what_it_names() {
    let mut scope = Scope::of_target("cli", " python ");
    assert!(runs(&scope, "python"));
    for command in ["python -c 1", "Python", "pythonw", "echo hi"] {
        assert!(!runs(&scope, command), "{command}");
    }

    let Commands::Listed(rules) = &mut scope.commands else {
        panic!("commands are listed");
    };
    rules.push(CommandRule::parse("npm run *").unwrap());
    rules.push(CommandRule::parse("echo a; echo b").unwrap());
    for command in [
        "npm run",
        "npm run build --port=80 \"a b\"",
        "echo a; echo b",
    ] {
        assert!(runs(&scope, command), "{command}");
    }
    for command in [
        "npm runs",
        "npm run a; rm b",
        "npm run a && b",
        "npm run a | b",
        "npm run $(b)",
        "npm run `b`",
        "npm run %B%",
        "npm run a > b",
        "npm run a\nb",
        "npm  run a",
        "echo a; echo b; echo c",
        "x npm run a",
    ] {
        assert!(!runs(&scope, command), "{command:?}");
    }
    let refused = scope.check(&action(
        json!({"action": "execute", "command": "rm -r 'x'"}),
    ));
    assert_eq!(
        refused.unwrap_err().to_string(),
        "\"rm -r 'x'\" is not a command that this test may run (python, npm run *, echo a; echo b)"
    );
    scope.commands = Commands::Any;
    assert!(runs(&scope, "anything; at all"));

    for nothing in ["", " ", "*", " * "] {
        assert_eq!(CommandRule::parse(nothing), None, "{nothing:?}");
    }
}

#[test]
fn a_desktop_test_opens_no_page_and_runs_no_command() {
    for (adapter, launch) in [
        ("desktop-gui", "notepad.exe"),
        ("own-adapter", "https://a.test"),
    ] {
        let scope = Scope::of_target(adapter, launch);
        assert!(!opens(&scope, "https://a.test"));
        assert!(!runs(&scope, launch));
        for answer in [
            json!({"action": "click", "element_id": 1}),
            json!({"action": "type", "text": "a"}),
            json!({"action": "done"}),
        ] {
            assert_eq!(scope.check(&action(answer)), Ok(()));
        }
    }
}
