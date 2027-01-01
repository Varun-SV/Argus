//! What a model is told. The words are those of the Python version, so that a model that
//! worked there works here.

use argus_adapters::{Abilities, Ability, Elements, Observation};
use argus_core::actions::Click;

/// How a model carries out the sentence of a test.
pub(crate) const SYSTEM: &str = include_str!("system.txt");

/// So many elements are shown.
const ELEMENTS: usize = 120;
/// So many characters of the output are shown, from its end.
const STDOUT: usize = 3000;
const STDERR: usize = 1500;
/// So many of the last actions are shown.
const HISTORY: usize = 8;

/// What the application looks like, what was done so far and what can be done next.
pub(crate) fn question(
    goal: &str,
    history: &[String],
    seen: &Observation,
    abilities: &Abilities,
) -> String {
    let mut lines = vec![format!("GOAL: {goal}"), String::new()];
    if !history.is_empty() {
        lines.push("ACTIONS SO FAR:".to_owned());
        let last = &history[history.len().saturating_sub(HISTORY)..];
        let numbered = last.iter().enumerate();
        lines.extend(numbered.map(|(index, action)| format!("  {}. {action}", index + 1)));
        lines.push(String::new());
    }
    lines.push(format!("WINDOW TITLE: {}", seen.title));
    if !seen.dialogs.is_empty() {
        lines.push(format!("OPEN DIALOGS/POPUPS: {}", seen.dialogs.join(", ")));
    }
    if let Some(error) = seen.error.as_deref().filter(|error| !error.is_empty()) {
        lines.push(format!("OBSERVATION ERROR: {error}"));
    }
    lines.push(String::new());
    lines.push("UI TREE (element_id, type, name, rect):".to_owned());
    if seen
        .elements
        .iter()
        .any(|element| element.actions.is_some())
    {
        lines.push(
            "Use only the actions listed on each element. Skip elements marked [actions: none]. \
             To enter text, use type directly on an editable field without clicking it first."
                .to_owned(),
        );
    }
    lines.push(elements(seen));
    lines.push(String::new());
    if let Some(output) = output(seen) {
        lines.push(output);
        lines.push(String::new());
    }
    lines.push(actions(abilities));
    lines.join("\n")
}

fn elements(seen: &Observation) -> String {
    if seen.elements.is_empty() {
        return "(no accessible elements found)".to_owned();
    }
    let shown = seen.elements.iter().take(ELEMENTS);
    let mut lines: Vec<String> = shown.map(ToString::to_string).collect();
    let more = seen.elements.len().saturating_sub(ELEMENTS);
    if more > 0 {
        lines.push(format!("... ({more} more elements truncated)"));
    }
    lines.join("\n")
}

/// What the program printed. `None` if it is none of the command line.
fn output(seen: &Observation) -> Option<String> {
    if seen.stdout.is_none() && seen.stderr.is_none() && seen.exit_code.is_none() {
        return None;
    }
    let end = |text: &Option<String>, limit: usize| {
        let text = text.as_deref().unwrap_or_default();
        let length = text.chars().count();
        if text.is_empty() {
            return "(empty)".to_owned();
        }
        if length <= limit {
            return text.to_owned();
        }
        let omitted = length - limit;
        let end: String = text.chars().skip(omitted).collect();
        format!("[... {omitted} earlier characters omitted ...]\n{end}")
    };
    let mut lines = vec![
        "TERMINAL OUTPUT (most recent):".to_owned(),
        "stdout:".to_owned(),
        end(&seen.stdout, STDOUT),
        "stderr:".to_owned(),
        end(&seen.stderr, STDERR),
    ];
    lines.extend(seen.exit_code.map(|code| format!("exit code: {code}")));
    Some(lines.join("\n"))
}

/// The actions that the model can choose from, with the form of each.
fn actions(abilities: &Abilities) -> String {
    let mut lines = vec![
        "Reply with EXACTLY ONE JSON object (no markdown fence, no prose) choosing one action:"
            .to_owned(),
    ];
    let mut add = |fields: &str| lines.push(format!("  {{{fields}}}"));
    for ability in &abilities.actions {
        match ability {
            Ability::Click {
                click,
                elements,
                points,
            } => {
                let name = match click {
                    Click::Single => "click",
                    Click::Double => "double_click",
                    Click::Right => "right_click",
                };
                if *elements != Elements::Never {
                    add(&format!(
                        r#""action":"{name}","element_id":<id>,"why":"...""#
                    ));
                }
                if *points {
                    add(&format!(
                        r#""action":"{name}","x":<px>,"y":<px>,"why":"...""#
                    ));
                }
            }
            Ability::Type(Elements::Required) => {
                add(r#""action":"type","text":"...","element_id":<id>,"why":"...""#);
            }
            Ability::Type(Elements::Optional) => {
                add(r#""action":"type","text":"...","element_id":<id optional>,"why":"...""#);
            }
            Ability::Type(Elements::Never) => add(r#""action":"type","text":"...","why":"...""#),
            Ability::Key(keys) => {
                let keys = if keys.is_empty() { &["ctrl+s"] } else { *keys };
                for key in keys {
                    add(&format!(r#""action":"key","keys":"{key}","why":"...""#));
                }
            }
            Ability::Scroll => {
                add(r#""action":"scroll","direction":"down","amount":3,"why":"...""#);
            }
            Ability::Menu => add(r#""action":"menu","path":"File->Save","why":"...""#),
            Ability::Navigate => add(r#""action":"navigate","url":"https://...","why":"...""#),
            Ability::Run => {
                for name in ["run", "execute"] {
                    add(&format!(r#""action":"{name}","command":"...","why":"...""#));
                }
            }
            Ability::Wait { for_text } => {
                add(r#""action":"wait","seconds":1,"why":"...""#);
                if *for_text {
                    add(r#""action":"wait","seconds":1,"until":"...","why":"...""#);
                }
            }
            Ability::Done => add(r#""action":"done","success":true|false,"note":"...""#),
        }
    }
    lines.extend(abilities.notes.iter().cloned());
    lines.join("\n")
}
