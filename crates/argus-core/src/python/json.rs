//! JSON as Python's `json` module reads and writes it.
//!
//! The files of a project are written by both versions. Python escapes every character
//! outside ASCII, which lets it store half of a surrogate pair, and it knows `NaN`.

use std::fmt::Write as _;

use serde_json::Value;

use super::repr_float;

/// `json.loads(text)`.
///
/// Half of a surrogate pair becomes U+FFFD and `NaN` or `Infinity` becomes null, because
/// Rust's text and JSON can't hold them. `None` if the text is not JSON.
#[must_use]
pub fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str(text)
        .ok()
        .or_else(|| serde_json::from_str(&without_python_extras(text)?).ok())
}

/// The text with everything replaced that only Python accepts. `None` if there is nothing.
fn without_python_extras(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut in_string = false;
    let mut changed = false;
    while let Some(ch) = rest.chars().next() {
        let taken = if !in_string {
            in_string = ch == '"';
            match ["NaN", "-Infinity", "Infinity"]
                .iter()
                .find(|word| rest.starts_with(**word))
            {
                Some(word) => {
                    out.push_str("null");
                    changed = true;
                    word.len()
                }
                None => {
                    out.push(ch);
                    ch.len_utf8()
                }
            }
        } else if ch == '\\' {
            match surrogate(rest) {
                Some(0xd800..=0xdbff) if matches!(surrogate(rest.get(6..)?), Some(0xdc00..)) => {
                    out.push_str(rest.get(..12)?);
                    12
                }
                Some(_) => {
                    out.push('\u{fffd}');
                    changed = true;
                    6
                }
                None => {
                    // A backslash and what it escapes, which may be a quote.
                    let length = 1 + rest.get(1..)?.chars().next()?.len_utf8();
                    out.push_str(rest.get(..length)?);
                    length
                }
            }
        } else {
            in_string = ch != '"';
            out.push(ch);
            ch.len_utf8()
        };
        rest = rest.get(taken..)?;
    }
    changed.then_some(out)
}

/// The surrogate that an escape at the start of the text stands for.
fn surrogate(text: &str) -> Option<u32> {
    let code = u32::from_str_radix(text.strip_prefix("\\u")?.get(..4)?, 16).ok()?;
    (0xd800..0xe000).contains(&code).then_some(code)
}

/// `json.dumps(value, indent=2)`.
#[must_use]
pub fn json_text(value: &Value) -> String {
    let mut out = String::new();
    write_value(value, 0, &mut out);
    out
}

fn write_value(value: &Value, depth: usize, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Value::Number(number) => match number.as_f64() {
            Some(float) if number.is_f64() => out.push_str(&repr_float(float)),
            _ => out.push_str(&number.to_string()),
        },
        Value::String(text) => write_string(text, out),
        Value::Array(items) => {
            let items = items.iter().map(|item| (None, item));
            write_items(items, ('[', ']'), depth, out);
        }
        Value::Object(entries) => {
            let entries = entries.iter().map(|(key, value)| (Some(key), value));
            write_items(entries, ('{', '}'), depth, out);
        }
    }
}

fn write_items<'a>(
    items: impl ExactSizeIterator<Item = (Option<&'a String>, &'a Value)>,
    (open, close): (char, char),
    depth: usize,
    out: &mut String,
) {
    out.push(open);
    let empty = items.len() == 0;
    for (index, (key, value)) in items.enumerate() {
        out.push_str(if index == 0 { "\n" } else { ",\n" });
        indent(depth + 1, out);
        if let Some(key) = key {
            write_string(key, out);
            out.push_str(": ");
        }
        write_value(value, depth + 1, out);
    }
    if !empty {
        out.push('\n');
        indent(depth, out);
    }
    out.push(close);
}

fn indent(depth: usize, out: &mut String) {
    out.extend(std::iter::repeat_n("  ", depth));
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(ch),
            _ => {
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_only_python_writes_can_be_read() {
        let parse = |text| parse_json(text).unwrap();
        assert_eq!(
            parse(r#"{"a": NaN, "b": [-Infinity, 1.5]}"#),
            json!({"a": null, "b": [null, 1.5]})
        );
        assert_eq!(parse(r#"["\ud800x", "NaN"]"#), json!(["\u{fffd}x", "NaN"]));
        assert_eq!(
            parse(r#"["\udc00\ud83d\ude00\ud83d"]"#),
            json!(["\u{fffd}😀\u{fffd}"])
        );
        assert_eq!(parse(r#"["\"\\ud800", NaN]"#), json!(["\"\\ud800", null]));
        for text in [
            "",
            "{",
            "{ not json",
            "[\"\\",
            "[\"\\ud8",
            "NaN x",
            "\u{feff}{}",
        ] {
            assert_eq!(parse_json(text), None, "{text:?}");
        }
    }

    #[test]
    fn text_is_written_like_python() {
        let value = json!({"é😀": "a\"\\\n\u{1}\u{7f}/", "list": [1, 0.5, 1e16, []], "no": {}});
        assert_eq!(
            json_text(&value),
            "{\n  \"\\u00e9\\ud83d\\ude00\": \"a\\\"\\\\\\n\\u0001\\u007f/\",\n  \"list\": [\n    \
             1,\n    0.5,\n    1e+16,\n    []\n  ],\n  \"no\": {}\n}"
        );
    }
}
