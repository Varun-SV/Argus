//! The action in what a model answered.

use std::sync::LazyLock;

use argus_core::python::{parse_json, repr_str, strip};
use regex::Regex;
use serde_json::Value;

/// A block of code, which many models put around their answer.
#[allow(clippy::unwrap_used)] // The pattern is fixed, and the tests use it.
static BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)```(?:json)?\s*([\[{].*?[\]}])\s*```").unwrap());

/// The first action in an answer.
///
/// # Errors
/// There is none. The text says what is wrong.
pub(crate) fn action_in(answer: &str) -> Result<Value, String> {
    let begin = || repr_str(&answer.chars().take(200).collect::<String>());
    let text = strip(answer);
    let text = BLOCK
        .captures(text)
        .and_then(|block| block.get(1))
        .map_or(text, |block| strip(block.as_str()));
    if text.starts_with('[')
        && let Some(end) = text.rfind(']')
        && let Some(Value::Array(actions)) = parse_json(&text[..=end])
        && let Some(action) = actions.into_iter().find(is_action)
    {
        return Ok(action);
    }
    let start = text.find('{');
    let start = start.ok_or_else(|| format!("no JSON in model reply: {}", begin()))?;
    let text = &text[start..];
    let mut depth = 0_usize;
    // A text in the action can hold braces too, and they open and close nothing.
    let (mut in_text, mut is_escaped) = (false, false);
    for (at, ch) in text.char_indices() {
        if in_text {
            match ch {
                _ if is_escaped => is_escaped = false,
                '\\' => is_escaped = true,
                '"' => in_text = false,
                _ => {}
            }
            continue;
        }
        match ch {
            '"' => {
                in_text = true;
                continue;
            }
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => continue,
        }
        if depth > 0 {
            continue;
        }
        let object = &text[..=at];
        let action = parse_json(object).ok_or_else(|| {
            let object: String = object.chars().take(200).collect();
            format!("invalid JSON action: {object}")
        })?;
        if !is_action(&action) {
            let object: String = object.chars().take(200).collect();
            return Err(format!("JSON has no 'action' field: {object}"));
        }
        return Ok(action);
    }
    Err(format!("unbalanced JSON in model reply: {}", begin()))
}

fn is_action(value: &Value) -> bool {
    value.get("action").is_some()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::action_in;

    #[test]
    fn the_first_action_is_found() {
        let click = json!({"action": "click", "element_id": 3});
        for answer in [
            r#"{"action": "click", "element_id": 3}"#,
            "Sure! Here it is:\n```json\n{\"action\": \"click\", \"element_id\": 3}\n```\nDone.",
            r#"I click. {"action": "click", "element_id": 3} {"action": "done"}"#,
            r#"[{"note": 1}, {"action": "click", "element_id": 3}, {"action": "done"}]"#,
            "```\n[{\"action\": \"click\", \"element_id\": 3}]\n```",
        ] {
            assert_eq!(action_in(answer), Ok(click.clone()), "{answer}");
        }
        for text in ["a }", "a {", "}{", r"\", r#"say "}""#, r#"\"}"#] {
            let typed = json!({"action": "type", "text": text});
            let answer = format!("So: {typed} and then {click}");
            assert_eq!(action_in(&answer), Ok(typed), "{answer}");
        }
        for (answer, problem) in [
            (
                "I can't do that.",
                "no JSON in model reply: \"I can't do that.\"",
            ),
            (
                r#"{"act": "click"}"#,
                "JSON has no 'action' field: {\"act\": \"click\"}",
            ),
            (r#"{"action": "click""#, "unbalanced JSON in model reply: "),
            (r#"{action: click}"#, "invalid JSON action: {action: click}"),
        ] {
            let error = action_in(answer).unwrap_err();
            assert!(error.starts_with(problem), "{error}");
        }
    }
}
