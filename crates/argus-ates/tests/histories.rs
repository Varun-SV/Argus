//! How runs end, as the Python version decides it (`tests/golden/histories`).

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::path::Path;

use argus_ates::{ATES_VERSION, Event, RunStatus, json, status_from};
use serde_json::{Value, json};

fn golden(name: &str) -> Value {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/histories");
    json::read(&fs::read(folder.join(name)).unwrap()).unwrap()
}

/// Change one thing in a run, as `cases.json` says.
fn change(events: &mut Vec<Value>, step: &Value) {
    let index = |place: usize| usize::try_from(step[place].as_u64().unwrap()).unwrap();
    match step[0].as_str().unwrap() {
        "cut" => {
            events.remove(index(1));
        }
        "move" => {
            let event = events.remove(index(1));
            events.insert(index(2), event);
        }
        "copy" => events.insert(index(2), events[index(1)].clone()),
        what => {
            let (owner, name) = step[2].as_str().unwrap().rsplit_once('/').unwrap();
            let payload = &mut events[index(1)][1];
            match (payload.pointer_mut(owner).unwrap(), what) {
                (Value::Object(owner), "set") => {
                    owner.insert(name.to_owned(), step[3].clone());
                }
                (Value::Object(owner), _) => {
                    owner.remove(name).unwrap();
                }
                (owner, "set") => owner[name.parse::<usize>().unwrap()] = step[3].clone(),
                (owner, _) => {
                    let owner = owner.as_array_mut().unwrap();
                    owner.remove(name.parse().unwrap());
                }
            }
        }
    }
}

fn read(events: &[Value]) -> Vec<Event> {
    let read = |(index, event): (usize, &Value)| {
        let line = json!({
            "ates_version": ATES_VERSION,
            "run_id": "RUN-1",
            "event_id": format!("EVT-{}", index + 1),
            "sequence": index + 1,
            "event_type": event[0],
            "occurred_at": "2026-01-01T00:00:00+00:00",
            "payload": event[1],
        });
        Event::read(&json::canonical(&line)).unwrap()
    };
    events.iter().enumerate().map(read).collect()
}

#[test]
fn runs_end_as_in_python() {
    let (runs, cases) = (golden("runs.json"), golden("cases.json"));
    let mut wrong = Vec::new();
    for case in cases.as_array().unwrap() {
        let mut events = runs[case[0].as_str().unwrap()].as_array().unwrap().clone();
        if !case[1].is_null() {
            change(&mut events, &case[1]);
        }
        let status = status_from(&read(&events));
        if status.as_ref().ok().map(|status| status.name()) != case[2].as_str() {
            wrong.push(format!("{case}: {status:?}"));
        }
    }
    let count = wrong.len();
    wrong.truncate(20);
    assert!(wrong.is_empty(), "{count} differ:\n{}", wrong.join("\n"));
    assert_eq!(status_from(&[]).ok(), None::<RunStatus>);
}

/// Only the Rust version writes this, and only into runs that use it (Linux platform 4).
#[test]
fn a_browser_without_its_sandbox_is_on_record() {
    let mut events = golden("runs.json")["script"].as_array().unwrap().clone();
    let plain = status_from(&read(&events)).unwrap();
    let right = json!({"schema": "argus-browser-v1", "sandbox": false});
    events[0][1]["browser"] = right.clone();
    assert_eq!(status_from(&read(&events)).unwrap(), plain);
    for (name, value) in [
        ("sandbox", json!(true)),
        ("sandbox", json!("false")),
        ("sandbox", Value::Null),
        ("schema", json!("argus-browser-v2")),
        ("more", json!(1)),
    ] {
        let mut wrong = right.clone();
        wrong[name] = value;
        events[0][1]["browser"] = wrong;
        assert!(status_from(&read(&events)).is_err(), "{name}");
    }
    for wrong in [Value::Null, json!({}), json!([])] {
        events[0][1]["browser"] = wrong;
        assert!(status_from(&read(&events)).is_err());
    }
}
