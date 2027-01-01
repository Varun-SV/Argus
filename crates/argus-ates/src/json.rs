//! JSON with only one way to write each value.
//!
//! Evidence is compared byte for byte, so names are sorted, nothing is spaced out, and text
//! outside ASCII stays as it is. This is `json.dumps(value, ensure_ascii=False,
//! sort_keys=True, separators=(",", ":"))` in Python.

use std::borrow::Cow;
use std::fmt;

use argus_core::python::repr_float;
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

/// Python counts as far as it likes, and a [`Value`] only to 64 bits. A larger integer is an
/// object with only this name, and its digits. So no digit gets lost, and no other number is
/// the same.
const LARGE: &str = "\0integer";

/// Read JSON. `None` if it is none, or if an object names something twice.
#[must_use]
pub fn read(bytes: &[u8]) -> Option<Value> {
    let (text, integers) = mark_large_integers(bytes);
    let Strict(value) = serde_json::from_slice(&text).ok()?;
    // An object that only looks like a large integer would be another value once written.
    (large_integers(&value) == integers).then_some(value)
}

/// Put an object in place of each integer that is too large, and count them.
fn mark_large_integers(bytes: &[u8]) -> (Cow<'_, [u8]>, usize) {
    let mut marked = Vec::new();
    let (mut count, mut copied, mut at) = (0, 0, 0);
    let mut in_text = false;
    while let Some(byte) = bytes.get(at) {
        match byte {
            b'"' => in_text = !in_text,
            b'\\' if in_text => at += 1,
            b'-' | b'0'..=b'9' if !in_text => {
                let is_part = |byte: &u8| byte.is_ascii_digit() || b"+-.eE".contains(byte);
                let length = bytes[at..].iter().take_while(|byte| is_part(byte)).count();
                let number = str::from_utf8(&bytes[at..at + length]).unwrap_or_default();
                if is_large(number) {
                    marked.extend_from_slice(&bytes[copied..at]);
                    marked.extend_from_slice(b"{\"\\u0000integer\":\"");
                    marked.extend_from_slice(number.as_bytes());
                    marked.extend_from_slice(b"\"}");
                    copied = at + length;
                    count += 1;
                }
                at += length;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    if count == 0 {
        return (bytes.into(), 0);
    }
    marked.extend_from_slice(&bytes[copied..]);
    (marked.into(), count)
}

/// Whether this is an integer that needs more than 64 bits.
fn is_large(number: &str) -> bool {
    let digits = number.strip_prefix('-').unwrap_or(number);
    digits.len() > 18
        && digits.bytes().all(|digit| digit.is_ascii_digit())
        && !digits.starts_with('0')
        && number.parse::<i64>().is_err()
        && number.parse::<u64>().is_err()
}

fn large_integers(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().map(large_integers).sum(),
        Value::Object(entries) if large_integer(entries).is_some() => 1,
        Value::Object(entries) => entries.values().map(large_integers).sum(),
        _ => 0,
    }
}

/// What is in an object. `None` for everything else, so also for a large integer.
#[must_use]
pub(crate) fn object(value: &Value) -> Option<&Map<String, Value>> {
    let entries = value.as_object()?;
    large_integer(entries).is_none().then_some(entries)
}

fn large_integer(entries: &Map<String, Value>) -> Option<&str> {
    let number = entries.get(LARGE).filter(|_| entries.len() == 1)?;
    number.as_str().filter(|number| is_large(number))
}

/// Write a value in the one way that it has.
#[must_use]
pub fn canonical(value: &Value) -> Vec<u8> {
    let mut out = String::new();
    write(value, &mut out);
    out.into_bytes()
}

/// Write a value for people to read, with two spaces more for each level, as
/// `json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2)` does in Python.
#[must_use]
pub(crate) fn pretty(value: &Value) -> String {
    let mut out = String::new();
    write_pretty(value, 0, &mut out);
    out
}

fn write_pretty(value: &Value, level: usize, out: &mut String) {
    let new_line = |level: usize, out: &mut String| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", level));
    };
    match value {
        Value::Array(items) if !items.is_empty() => {
            for (index, item) in items.iter().enumerate() {
                out.push(if index == 0 { '[' } else { ',' });
                new_line(level + 1, out);
                write_pretty(item, level + 1, out);
            }
            new_line(level, out);
            out.push(']');
        }
        Value::Object(entries) if !entries.is_empty() && large_integer(entries).is_none() => {
            let mut entries: Vec<(&String, &Value)> = entries.iter().collect();
            entries.sort_unstable_by_key(|(name, _)| *name);
            for (index, (name, value)) in entries.into_iter().enumerate() {
                out.push(if index == 0 { '{' } else { ',' });
                new_line(level + 1, out);
                write_text(name, out);
                out.push_str(": ");
                write_pretty(value, level + 1, out);
            }
            new_line(level, out);
            out.push('}');
        }
        value => write(value, out),
    }
}

fn write(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Value::Number(number) => match number.as_f64() {
            Some(float) if number.is_f64() => out.push_str(&repr_float(float)),
            _ => out.push_str(&number.to_string()),
        },
        Value::String(text) => write_text(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write(item, out);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            if let Some(number) = large_integer(entries) {
                out.push_str(number);
                return;
            }
            let mut entries: Vec<(&String, &Value)> = entries.iter().collect();
            entries.sort_unstable_by_key(|(name, _)| *name);
            out.push('{');
            for (index, (name, value)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_text(name, out);
                out.push(':');
                write(value, out);
            }
            out.push('}');
        }
    }
}

fn write_text(text: &str, out: &mut String) {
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
            '\0'..='\u{1f}' => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

/// A value without names that come twice.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor).map(Strict)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON without names that come twice")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E: Error>(self, value: f64) -> Result<Value, E> {
        let number = Number::from_f64(value).map(Value::Number);
        number.ok_or_else(|| E::custom("a number is too large"))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let mut list = Vec::new();
        while let Some(Strict(item)) = items.next_element()? {
            list.push(item);
        }
        Ok(Value::Array(list))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut map = Map::new();
        while let Some((name, Strict(value))) = entries.next_entry::<String, Strict>()? {
            if map.insert(name, value).is_some() {
                return Err(A::Error::custom("a name comes twice"));
            }
        }
        Ok(Value::Object(map))
    }
}

#[cfg(test)]
mod tests {
    use super::{canonical, pretty, read};

    #[test]
    fn each_value_has_one_form() {
        for (text, form) in [
            (
                r#"{ "b": 1, "a": [1.0, -0.5, null] }"#,
                r#"{"a":[1.0,-0.5,null],"b":1}"#,
            ),
            (r#"{"é": "é\u00e9\/", "z": {}}"#, r#"{"z":{},"é":"éé/"}"#),
            // U+FFFF is sorted before U+10000, as in Python.
            (
                "{\"\u{10000}\":1,\"\u{ffff}\":2}",
                "{\"\u{ffff}\":2,\"\u{10000}\":1}",
            ),
            (
                r#""\u0000\u001f\b\f\n\r\t\"\\\u007f""#,
                "\"\\u0000\\u001f\\b\\f\\n\\r\\t\\\"\\\\\u{7f}\"",
            ),
            (
                "[1e5, 1E-7, 1e16, 18446744073709551615]",
                "[100000.0,1e-07,1e+16,18446744073709551615]",
            ),
            // The nearest of two numbers that are close to each other.
            (
                "[0.1, 2.2250738585072014e-308, 9007199254740993.0]",
                "[0.1,2.2250738585072014e-308,9007199254740992.0]",
            ),
        ] {
            let value = read(text.as_bytes()).unwrap();
            assert_eq!(String::from_utf8(canonical(&value)).unwrap(), form);
        }
    }

    /// Python counts further than 64 bits, and evidence keeps every digit.
    #[test]
    fn large_integers_keep_their_digits() {
        let text = concat!(
            r#"{"a":[18446744073709551616,-9223372036854775809,18446744073709551615],"#,
            r#""b \"1":18446744073709551617,"c":"18446744073709551617 \\","#,
            r#""d":123456789012345678901234567890,"e":-9223372036854775808}"#,
        );
        let value = read(text.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(canonical(&value)).unwrap(), text);
        let number = |text: &str| read(text.as_bytes()).unwrap();
        assert_eq!(number(" 18446744073709551616 "), value["a"][0]);
        assert_ne!(number("18446744073709551617"), value["a"][0]);
        assert_ne!(number("18446744073709551616.0"), value["a"][0]);
        assert_eq!(
            canonical(&number("18446744073709551616.0")),
            b"1.8446744073709552e+19"
        );
    }

    #[test]
    fn people_can_read_it() {
        let text = r#"{"b":[1,{"z":[],"a":{}}],"a":"é","c":18446744073709551617}"#;
        assert_eq!(
            pretty(&read(text.as_bytes()).unwrap()),
            "{\n  \"a\": \"é\",\n  \"b\": [\n    1,\n    {\n      \"a\": {},\n      \"z\": []\n    }\n  \
             ],\n  \"c\": 18446744073709551617\n}"
        );
    }

    #[test]
    fn odd_json_is_none() {
        let text = [
            "",
            "{",
            "NaN",
            "[Infinity]",
            "[1e999]",
            r#"{"a":1,"a":1}"#,
            r#"[{"a":{"b":1,"b":2}}]"#,
            r#""\ud800""#,
            "1 2",
            "018446744073709551617",
            "-",
            "--18446744073709551617",
            "18446744073709551617 1",
            "{18446744073709551617:1}",
            // Nobody can write such a number in another way.
            r#"{"\u0000integer":"18446744073709551617"}"#,
            r#"[18446744073709551617,{"\u0000integer":"18446744073709551617"}]"#,
            "\u{feff}1",
        ];
        for text in text {
            assert_eq!(read(text.as_bytes()), None, "{text}");
        }
        assert_eq!(read(b"\"\xff\""), None);
    }
}
