//! Programs with windows, with real ones (ARG-08, ACT-03). The tests need a desktop.
#![cfg(windows)]
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::time::{Duration, Instant};

use argus_adapters::desktop::Desktop;
use argus_adapters::{Adapter, AdapterError, Element, Observation};
use argus_core::actions::Action;
use argus_core::stop::Stop;
use serde_json::{Value, json};

fn open(script: &str) -> Desktop {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), r"\tests\windows");
    let target =
        format!(r#"powershell.exe -NoProfile -ExecutionPolicy Bypass -File "{folder}\{script}""#);
    let mut desktop = Desktop::default();
    desktop.launch(&target, &Stop::default()).unwrap();
    desktop
}

/// Everything that is there, for the message of a failure.
fn all(seen: &Observation) -> String {
    let elements = seen.elements.iter().map(|element| {
        let about = (&element.value, &element.hint, &element.near);
        format!("{element} {about:?}\n")
    });
    let about = (&seen.title, &seen.dialogs, &seen.error, seen.is_cut);
    format!("{about:?}\n{}", elements.collect::<String>())
}

/// Look until something is so.
fn until(desktop: &mut Desktop, is_so: impl Fn(&Observation) -> bool) -> Observation {
    let began = Instant::now();
    loop {
        let seen = desktop.observe(false).unwrap();
        if is_so(&seen) {
            return seen;
        }
        assert!(began.elapsed() < Duration::from_secs(15), "{}", all(&seen));
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn find<'a>(seen: &'a Observation, kind: &str, name: &str) -> Option<&'a Element> {
    let mut found = seen.elements.iter();
    found.find(|element| element.kind == kind && (element.name == name || element.hint == name))
}

/// The state of an element, once it is there.
fn look(desktop: &mut Desktop, kind: &str, name: &str) -> Element {
    let seen = until(desktop, |seen| find(seen, kind, name).is_some());
    find(&seen, kind, name).unwrap().clone()
}

fn act(desktop: &mut Desktop, what: &Value) -> Result<String, AdapterError> {
    let action = Action::from_model(what).unwrap();
    desktop.reach(&action)?;
    let before = argus_platform::desktop::hands();
    let done = desktop.act(&action, &Stop::default());
    let after = argus_platform::desktop::hands();
    println!("{what} {done:?}\n  {before}\n  {after}");
    done
}

fn click(desktop: &mut Desktop, kind: &str, name: &str) -> String {
    let id = look(desktop, kind, name).id;
    let done = act(desktop, &json!({"action": "click", "element_id": id}));
    done.unwrap_or_else(|error| panic!("{kind} {name}: {error}"))
}

fn write(desktop: &mut Desktop, kind: &str, name: &str, text: &str) -> String {
    let id = look(desktop, kind, name).id;
    let action = json!({"action": "type", "element_id": id, "text": text});
    act(desktop, &action).unwrap_or_else(|error| panic!("{kind} {name}: {error}"))
}

fn says(desktop: &mut Desktop, text: &str) {
    until(desktop, |seen| {
        let mut names = seen.elements.iter().map(|element| element.name.as_str());
        names.any(|name| name == text)
    });
}

#[test]
fn a_form_is_filled_in() {
    let mut desktop = open("forms.ps1");
    let seen = desktop.observe(true).unwrap();
    assert_eq!((seen.title.as_str(), seen.alive), ("Shop", true));
    let picture = seen.picture.unwrap();
    assert!(picture.starts_with(b"\x89PNG") && picture.len() > 2000);
    assert!(desktop.live_picture().unwrap().starts_with(b"\xff\xd8"));

    assert_eq!(
        write(&mut desktop, "Edit", "customer", "Maria \"1\""),
        format!(
            "filled element {} with 'Maria \"1\"'",
            look(&mut desktop, "Edit", "customer").id
        )
    );
    let done = write(&mut desktop, "Edit", "Word", "hunter2");
    assert!(
        done.ends_with("(password field) with 7 characters"),
        "{done}"
    );
    write(&mut desktop, "Edit", "Notes", "one\ntwo");
    click(&mut desktop, "CheckBox", "I agree");
    click(&mut desktop, "RadioButton", "Slow");

    let seen = desktop.observe(false).unwrap();
    let get = |kind, name| find(&seen, kind, name).unwrap();
    assert_eq!(get("CheckBox", "I agree").checked, Some(true));
    assert_eq!(get("RadioButton", "Slow").checked, Some(true));
    assert_eq!(get("RadioButton", "Fast").checked, Some(false));
    let word = get("Edit", "Word");
    assert!(
        word.value.is_none() && word.state.contains("password"),
        "{word:?}"
    );
    assert_eq!(get("Edit", "Notes").value.as_deref(), Some("one\ntwo"));
    // What can't be done isn't offered, and nothing is done.
    for (kind, name, action) in [
        ("Button", "Not now", "click"),
        ("Edit", "Log", "type"),
        ("TitleBar", "TitleBar", "type"),
        ("Text", "Welcome", "click"),
    ] {
        let element = get(kind, name);
        let offered = element.actions.as_ref().unwrap();
        assert!(!offered.contains(&action), "{element}");
        let what = json!({"action": action, "element_id": element.id, "text": "x"});
        let refused = act(&mut desktop, &what).unwrap_err();
        assert!(
            matches!(refused, AdapterError::Refused(_)),
            "{name}: {refused}"
        );
    }
    let unknown = act(&mut desktop, &json!({"action": "click", "element_id": 999}));
    assert!(unknown.unwrap_err().to_string().contains("look again"));

    click(&mut desktop, "Button", "Save");
    says(&mut desktop, "Saved Maria \"1\", 7, True, , True");
}

/// While a dialog waits for its answer, the click that opened it isn't over. All the same the
/// dialog has to be read and answered.
#[test]
fn a_dialog_is_read_and_answered() {
    let mut desktop = open("forms.ps1");
    for (menu, button, answer, said) in [
        (None, "Ask", "Yes", "Answer: Yes"),
        (Some("File"), "Empty", "No", "Emptied: No"),
    ] {
        let kind = if let Some(menu) = menu {
            click(&mut desktop, "MenuItem", menu);
            "MenuItem"
        } else {
            "Button"
        };
        let done = click(&mut desktop, kind, button);
        assert!(done.ends_with("a window has opened"), "{done}");
        let began = Instant::now();
        let seen = until(&mut desktop, |seen| seen.dialogs == ["Question"]);
        assert!(find(&seen, "Button", answer).unwrap().enabled);
        // What is behind it can't be used now.
        let behind = find(&seen, "Button", "Save").unwrap();
        assert!(!behind.enabled, "{}", all(&seen));
        click(&mut desktop, "Button", answer);
        says(&mut desktop, said);
        assert!(began.elapsed() < Duration::from_secs(10));
    }
}

#[test]
fn a_list_and_more_windows() {
    let mut desktop = open("forms.ps1");
    write(&mut desktop, "ComboBox", "Size", "Large");
    click(&mut desktop, "Button", "Save");
    says(&mut desktop, "Saved , 0, False, Large, False");

    click(&mut desktop, "Button", "Another window");
    let seen = until(&mut desktop, |seen| seen.dialogs == ["Basket"]);
    assert_eq!(seen.title, "Shop");
    let close = |seen: &Observation| {
        let mut buttons = seen
            .elements
            .iter()
            .filter(|element| element.name == "Close");
        buttons
            .find(|button| button.near.as_deref() == Some("Basket"))
            .map(|button| button.id)
    };
    let id = close(&seen).unwrap_or_else(|| panic!("{}", all(&seen)));
    act(&mut desktop, &json!({"action": "click", "element_id": id})).unwrap();
    until(&mut desktop, |seen| seen.dialogs.is_empty());

    click(&mut desktop, "MenuItem", "File");
    click(&mut desktop, "MenuItem", "Exit");
    let seen = until(&mut desktop, |seen| !seen.alive);
    assert_eq!(
        (seen.title.as_str(), seen.exit_code),
        ("(process exited)", Some(0))
    );
}

/// It would show what else is on this computer.
#[test]
fn a_file_dialog_ends_the_test() {
    let mut desktop = open("forms.ps1");
    let _ = act_on(&mut desktop, "Button", "Open a file");
    let began = Instant::now();
    loop {
        match desktop.observe(true) {
            Err(error) => {
                assert!(error.to_string().contains("stopped for privacy"), "{error}");
                break;
            }
            Ok(seen) => assert!(seen.dialogs.is_empty(), "{}", all(&seen)),
        }
        assert!(began.elapsed() < Duration::from_secs(20));
    }
    assert!(desktop.live_picture().is_none());
}

fn act_on(desktop: &mut Desktop, kind: &str, name: &str) -> Result<String, AdapterError> {
    let id = look(desktop, kind, name).id;
    act(desktop, &json!({"action": "click", "element_id": id}))
}

/// Windows Presentation Foundation draws everything itself.
#[test]
fn a_window_of_another_kind_works_too() {
    let mut desktop = open("presentation.ps1");
    write(&mut desktop, "Edit", "plant", "Rose");
    write(&mut desktop, "Edit", "secret", "hunter2");
    click(&mut desktop, "ComboBox", "Color");
    click(&mut desktop, "ListItem", "Blue");
    until(&mut desktop, |seen| {
        find(seen, "ComboBox", "Color").is_some_and(|list| list.state.contains("Blue"))
    });
    click(&mut desktop, "TreeItem", "Trees");
    click(&mut desktop, "TreeItem", "Trees");
    look(&mut desktop, "TreeItem", "Oak");
    click(&mut desktop, "MenuItem", "Plants");
    click(&mut desktop, "MenuItem", "Water all");
    until(&mut desktop, |seen| {
        find(seen, "Text", "said").is_some_and(|said| said.name != "Nothing grows yet")
    });
    click(&mut desktop, "TabItem", "Tools");
    click(&mut desktop, "CheckBox", "Spade");
    until(&mut desktop, |seen| {
        find(seen, "CheckBox", "Spade").is_some_and(|spade| spade.checked == Some(true))
    });
}

#[test]
fn what_cannot_be_started_says_why() {
    let mut desktop = Desktop::default();
    for (target, why) in [
        ("argus-has-no-such-program", "there is no program"),
        ("", "doesn't say which program"),
        (
            "cmd.exe /c exit 3",
            "ended with code 3 before it showed a window",
        ),
    ] {
        let error = desktop.launch(target, &Stop::default()).unwrap_err();
        assert!(error.to_string().contains(why), "{target}: {error}");
    }
}

/// Trial only: the ways to open a menu of an older program.
#[test]
fn probe_notepad() {
    use argus_platform::desktop::{hands, key_menu, leave_menu, read, windows_of};
    use argus_platform::process::{Console, Program};
    for way in ["expand", "msaa", "key", "click"] {
        let started = Program::start(std::process::Command::new("notepad.exe"), Console::Hidden);
        let mut program = started.unwrap();
        let began = Instant::now();
        while windows_of(&program.processes().unwrap())
            .unwrap()
            .is_empty()
        {
            assert!(began.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_secs(1));
        println!("== {way} {:?}", program.processes().unwrap());
        for (name, inner) in [("Help", "About Notepad"), ("File", "Exit")] {
            let all = || {
                let processes = program.processes().unwrap();
                let windows = windows_of(&processes).unwrap();
                let controls = read(&windows, &processes);
                (windows, controls)
            };
            let (windows, controls) = all();
            let Ok(controls) = controls else {
                println!("{controls:?}");
                continue;
            };
            let place = |controls: &argus_platform::desktop::Controls, name: &str| {
                let mut all = controls.all.iter();
                all.position(|one| one.kind == "MenuItem" && one.name == name)
            };
            let Some(number) = place(&controls, name) else {
                println!("no {name}");
                continue;
            };
            println!("before {}", hands());
            let done = match way {
                "key" => {
                    key_menu(
                        windows[0].id,
                        name.chars().next().unwrap().to_ascii_lowercase(),
                    );
                    String::new()
                }
                "click" => format!("{:?}", controls.press(number, || false)),
                way => controls.probe(number, way),
            };
            println!("{name} {done}\nafter {}", hands());
            std::thread::sleep(Duration::from_millis(400));
            let (windows, controls) = all();
            let controls = controls.unwrap();
            println!("later {} windows {}", hands(), windows.len());
            let Some(number) = place(&controls, inner) else {
                println!("{inner} isn't there");
                leave_menu(windows[0].id);
                continue;
            };
            let done = match way {
                "expand" => controls.probe(number, "invoke"),
                _ => controls.probe(number, "msaa"),
            };
            println!("{inner} {done}\nafter {}", hands());
            std::thread::sleep(Duration::from_millis(600));
            let now = windows_of(&program.processes().unwrap()).unwrap();
            let titles: Vec<_> = now.iter().map(|window| &window.title).collect();
            println!("windows {titles:?}");
            for window in &now[..now.len().saturating_sub(1)] {
                argus_platform::desktop::close(window.id);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        program.stop(Duration::ZERO);
    }
}
