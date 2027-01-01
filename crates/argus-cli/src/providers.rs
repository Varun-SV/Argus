//! `argus providers`.

use std::process::ExitCode;
use std::sync::Arc;

use anstyle::Style;
use argus_core::tokens::Tracker;
use argus_providers::{Pictures, Readiness, State, check};

use crate::output::{FAILED, OK, PATH, QUIET, WARNING, failed, project_config, styled};

pub(crate) fn run() -> ExitCode {
    let settings = match project_config() {
        Ok(config) => config.provider,
        Err(code) => return code,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(error) => return failed(format!("Can't make web requests: {error}")),
    };
    let model = Some(settings.model.as_str()).filter(|model| !model.is_empty());
    anstream::println!(
        "{} {} {} {}",
        styled(QUIET, "active provider:"),
        styled(PATH, &settings.name),
        styled(QUIET, "model:"),
        styled(PATH, model.unwrap_or("none chosen yet"))
    );
    let found = runtime.block_on(check(&settings, Arc::new(Tracker::default())));
    for (style, mark, text) in lines(&found) {
        anstream::println!("{} {text}", styled(style, mark));
    }
    if let Some(problem) = &found.problem {
        anstream::println!("\n{problem}");
    } else if found.pictures == Pictures::NotSeen {
        anstream::println!(
            "\nThis model can't look at a window. Argus reads the texts and controls that the \
             window reports instead. For pictures, choose a model that sees, such as gemma3:4b in \
             Ollama."
        );
    }
    if found.is_ready() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// One line for each question, with the sign in front of it.
fn lines(found: &Readiness) -> Vec<(Style, char, String)> {
    let line = |name: &str, state: State, yes: &str, no: &str| {
        let (style, mark, text) = match state {
            State::Yes => (OK, '✓', yes),
            State::No => (FAILED, '✗', no),
            State::NotChecked => (QUIET, '·', "not checked"),
        };
        (style, mark, format!("{name:<11} {text}"))
    };
    let mut lines = vec![line(
        "settings",
        found.settings,
        "complete",
        "can't be used",
    )];
    if let Some(key) = found.key {
        let no = if found.reachable == State::Yes {
            "refused"
        } else {
            "missing"
        };
        lines.push(line("key", key, "accepted", no));
    }
    lines.push(line(
        "connection",
        found.reachable,
        "the service answers",
        "no usable answer",
    ));
    lines.push(line("model", found.model, "ready", "can't be used"));
    let (style, mark, text) = match found.pictures {
        Pictures::Seen => (OK, '✓', "the model sees them"),
        Pictures::NotSeen => (WARNING, '!', "the model can't see them"),
        Pictures::NotKnown => (QUIET, '·', "not known"),
    };
    lines.push((style, mark, format!("{:<11} {text}", "pictures")));
    lines
}

#[cfg(test)]
mod tests {
    use super::{Pictures, Readiness, State, lines};

    #[test]
    fn every_question_has_its_own_line() {
        let found = |key, reachable, model, pictures| {
            let found = Readiness {
                settings: State::Yes,
                key,
                reachable,
                model,
                pictures,
                problem: None,
            };
            let lines: Vec<String> = lines(&found)
                .into_iter()
                .map(|(_, mark, text)| format!("{mark} {text}"))
                .collect();
            lines.join("\n")
        };
        assert_eq!(
            found(None, State::Yes, State::Yes, Pictures::NotSeen),
            "✓ settings    complete\n\
             ✓ connection  the service answers\n\
             ✓ model       ready\n\
             ! pictures    the model can't see them"
        );
        assert_eq!(
            found(
                Some(State::No),
                State::NotChecked,
                State::NotChecked,
                Pictures::NotKnown
            ),
            "✓ settings    complete\n\
             ✗ key         missing\n\
             · connection  not checked\n\
             · model       not checked\n\
             · pictures    not known"
        );
        let refused = found(
            Some(State::No),
            State::Yes,
            State::NotChecked,
            Pictures::NotKnown,
        );
        assert!(refused.contains("key         refused"), "{refused}");
    }
}
