//! Programs with windows, with real ones. The tests need a desktop.
#![cfg(windows)]
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::time::Instant;

use argus_adapters::desktop::Desktop;
use argus_adapters::{Adapter, Observation};
use argus_core::actions::Action;
use argus_core::stop::Stop;
use serde_json::{Value, json};

fn script(name: &str) -> String {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), r"\tests\windows");
    format!(r#"powershell.exe -NoProfile -ExecutionPolicy Bypass -File "{folder}\{name}""#)
}

fn open(target: &str) -> Desktop {
    let mut desktop = Desktop::default();
    desktop.launch(target, &Stop::default()).unwrap();
    desktop
}

fn show(seen: &Observation) {
    println!(
        "--- {} {:?} {:?} cut {}",
        seen.title, seen.dialogs, seen.error, seen.is_cut
    );
    for element in &seen.elements {
        println!(
            "{element} = {:?} hint {:?} near {:?}",
            element.value, element.hint, element.near
        );
    }
}

fn look(desktop: &mut Desktop) -> Observation {
    let began = Instant::now();
    let seen = desktop.observe(true).unwrap();
    println!("looked {:?}", began.elapsed());
    show(&seen);
    seen
}

fn act(desktop: &mut Desktop, action: &Value) {
    let action = Action::from_model(action).unwrap();
    let began = Instant::now();
    let reached = desktop.reach(&action);
    println!(">>> {action:?} reach {reached:?} {:?}", began.elapsed());
    let began = Instant::now();
    println!(
        ">>> {:?} {:?}",
        desktop.act(&action, &Stop::default()),
        began.elapsed()
    );
}

fn click(desktop: &mut Desktop, name: &str) {
    let seen = desktop.observe(false).unwrap();
    let Some(element) = seen.elements.iter().find(|element| element.name == name) else {
        println!("no {name}");
        show(&seen);
        return;
    };
    act(
        desktop,
        &json!({"action": "click", "element_id": element.id}),
    );
}

#[test]
fn probe_forms() {
    let mut desktop = open(&script("forms.ps1"));
    let seen = look(&mut desktop);
    std::fs::write("forms.png", seen.picture.unwrap()).unwrap();
    for (kind, text) in [("Edit", "Maria"), ("Document", "x")] {
        for element in seen.elements.iter().filter(|element| element.kind == kind) {
            act(
                &mut desktop,
                &json!({"action": "type", "element_id": element.id, "text": text}),
            );
        }
    }
    for name in [
        "I agree",
        "Slow",
        "Save",
        "Not now",
        "Another window",
        "File",
    ] {
        click(&mut desktop, name);
    }
    look(&mut desktop);
    click(&mut desktop, "Exit");
    std::thread::sleep(std::time::Duration::from_secs(1));
    look(&mut desktop);
}

#[test]
fn probe_dialogs() {
    let mut desktop = open(&script("forms.ps1"));
    click(&mut desktop, "Size");
    look(&mut desktop);
    click(&mut desktop, "Large");
    click(&mut desktop, "Ask");
    let seen = look(&mut desktop);
    std::fs::write("dialog.png", seen.picture.unwrap()).unwrap();
    click(&mut desktop, "Save");
    click(&mut desktop, "Yes");
    look(&mut desktop);
    click(&mut desktop, "Open a file");
    println!("{:?}", desktop.observe(false).map(|seen| show(&seen)));
    std::thread::sleep(std::time::Duration::from_secs(2));
    println!("{:?}", desktop.observe(false).map(|seen| show(&seen)));
}

#[test]
fn probe_presentation() {
    let mut desktop = open(&script("presentation.ps1"));
    let seen = look(&mut desktop);
    std::fs::write("garden.png", seen.picture.unwrap()).unwrap();
    for element in seen
        .elements
        .iter()
        .filter(|element| element.kind == "Edit")
    {
        act(
            &mut desktop,
            &json!({"action": "type", "element_id": element.id, "text": "Rose"}),
        );
    }
    for name in [
        "Plants",
        "Water all",
        "Color",
        "Blue",
        "Trees",
        "Trees",
        "Tools",
        "Spade",
        "Spade",
    ] {
        click(&mut desktop, name);
    }
    look(&mut desktop);
}

#[test]
fn probe_notepad() {
    let mut desktop = Desktop::default();
    println!("{:?}", desktop.launch("notepad.exe", &Stop::default()));
    println!("{:?}", desktop.observe(false).map(|seen| show(&seen)));
    let windows = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-CimInstance Win32_Process | Where-Object Name -like '*otepad*' | Select-Object ProcessId, ParentProcessId, ExecutablePath, CommandLine | Format-List; [Environment]::OSVersion.VersionString; (Get-CimInstance Win32_OperatingSystem).Caption"])
        .output()
        .unwrap();
    println!("{}", String::from_utf8_lossy(&windows.stdout));
}
