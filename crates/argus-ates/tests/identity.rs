//! What a run says about the settings that it had, without saying them.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;

use argus_ates::{About, Recorder};
use argus_core::spec::TestSpec;
use argus_core::verdicts::Policy;
use serde_json::Value;

/// Runs with other rights or other rules are not the same.
#[test]
fn other_settings_give_another_number() {
    let project = tempfile::tempdir().unwrap();
    let file = project.path().join("one.test.yaml");
    let number = |more: &str, any_command, policy| {
        let test =
            "target: {adapter: cli, launch: my-tool}\nsteps: [{assert: {exit_code_is: 0}}]\n";
        fs::write(&file, format!("{test}{more}")).unwrap();
        let test = TestSpec::load(&file).unwrap();
        let about = About {
            argus: "0.2.0",
            provider: "ollama",
            model: "model-1",
            adapter: "cli",
            environment: "local",
            isolated: false,
            any_command,
            policy,
        };
        let recorder = Recorder::of_test(project.path(), &test, &about).unwrap();
        let runs = project.path().join(".argus/runs");
        let run = runs.join(recorder.run().folder_name());
        let events = fs::read_to_string(run.join("evidence.jsonl")).unwrap();
        let start: Value = serde_json::from_str(events.lines().next().unwrap()).unwrap();
        let run = &start["payload"]["run"];
        let number = |place: &str| run.pointer(place).unwrap().as_str().unwrap().to_owned();
        (
            number("/source/commitment/value"),
            number("/configuration_commitment/value"),
        )
    };
    let (source, settings) = number("", false, None);
    assert_eq!(
        number("allow: {commands: []}", false, None),
        (source.clone(), settings.clone())
    );

    let mut seen = vec![settings.clone()];
    for (any_command, policy) in [
        (true, None),
        (false, Some(Policy::Strict)),
        (false, Some(Policy::Report)),
        (true, Some(Policy::Report)),
    ] {
        let (same_source, other) = number("", any_command, policy);
        assert_eq!(same_source, source);
        assert!(!seen.contains(&other), "{any_command} {policy:?}");
        seen.push(other);
    }

    let mut seen = vec![source];
    for more in [
        "allow: {commands: [other-tool]}",
        "allow: {commands: [\"other-tool *\"]}",
        "allow: {origins: [\"https://example.com\"]}",
    ] {
        let (other, same_settings) = number(more, false, None);
        assert_eq!(same_settings, settings);
        assert!(!seen.contains(&other), "{more}");
        seen.push(other);
    }
}
