//! Commands are read as in the Python version (`scripts/golden/export_commands.py`).
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use argus_adapters::cli::split;
use serde_json::{Value, json};

#[test]
fn commands_are_split_as_in_python() {
    let cases = include_str!("../../../tests/golden/commands/cases.json");
    let cases: Vec<(String, Value, Value, Value, Value)> = serde_json::from_str(cases).unwrap();
    assert!(cases.len() > 600);
    for (command, run, begin, run_on_windows, begin_on_windows) in cases {
        let expected = [run, begin, run_on_windows, begin_on_windows];
        let split = [
            split::command(&command, false),
            split::session(&command, false),
            split::command(&command, true),
            split::session(&command, true),
        ];
        let split = split.map(|words| match words {
            Ok(words) => json!(words),
            Err(error) => json!({"error": error.to_string()}),
        });
        assert_eq!(split, expected, "{command:?}");
    }
}
