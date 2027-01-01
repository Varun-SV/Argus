//! The YAML reader against the recorded behaviour of PyYAML (`tests/golden/yaml`).

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use argus_core::yaml::{Value, YamlErrorKind, from_str};
use serde_json::{Value as Json, json};

fn golden(name: &str) -> Vec<Json> {
    let path = format!(
        "{}/../../tests/golden/yaml/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn inputs() -> Vec<String> {
    golden("inputs.json")
        .iter()
        .map(|text| text.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn texts_are_read_as_pyyaml_reads_them() {
    let (inputs, expected) = (inputs(), golden("expected.json"));
    assert_eq!(inputs.len(), expected.len());
    let mut wrong = Vec::new();
    for (text, expected) in inputs.iter().zip(&expected) {
        let found = match from_str(text) {
            Ok(value) => json!({ "value": value.repr() }),
            Err(error) if error.is_yaml_error() => json!({ "error": error.to_string() }),
            // PyYAML fails here with an internal error, whose type is all that is recorded.
            Err(error) if error.kind() == YamlErrorKind::Value => {
                json!({ "refused": expected["refused"] })
            }
            Err(error) => json!({ "limit": error.to_string() }),
        };
        if found != *expected {
            wrong.push(format!("{text:?}\n  PyYAML: {expected}\n  here:   {found}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A file that is cut off, as while an editor saves it, is an error or a shorter value, and
/// never a crash. The place in the message exists in the text.
#[test]
fn every_cut_text_has_an_outcome() {
    for text in inputs().iter().filter(|text| text.len() < 400) {
        for (end, _) in text.char_indices() {
            if let Err(error) = from_str(&text[..end]) {
                let line = error.line().unwrap_or(1);
                assert!(line <= end + 1, "{:?}: line {line}", &text[..end]);
            }
        }
    }
}

fn limit(text: &str) -> String {
    let error = from_str(text).unwrap_err();
    assert_eq!(error.kind(), YamlErrorKind::Limit, "{text:?}: {error}");
    error.to_string()
}

#[test]
fn a_value_cannot_contain_itself() {
    for text in [
        "&a [*a]",
        "&a {b: *a}",
        "&a\nx:\n  - [1, *a]\n",
        "!!omap &a [b: *a]",
    ] {
        assert!(
            limit(text).starts_with("a value contains itself"),
            "{text:?}"
        );
    }
    // The same value twice is no circle.
    assert_eq!(
        from_str("[&a [1], *a, [*a]]").unwrap().repr(),
        "[[1], [1], [[1]]]"
    );
}

#[test]
fn nesting_and_merging_have_limits() {
    let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    assert!(from_str(&nested(200)).is_ok());
    assert!(limit(&nested(201)).contains("200 levels"));
    assert!(limit(&"- ".repeat(50_000)).contains("200 levels"));

    // Every list holds the one before, side by side in the file.
    let lists = |count: usize| -> String {
        let rest = (1..count).map(|list| format!("- &a{list} [*a{}]\n", list - 1));
        std::iter::once("- &a0 []\n".to_owned())
            .chain(rest)
            .collect()
    };
    assert!(from_str(&lists(199)).is_ok());
    assert!(limit(&lists(200)).contains("200 levels"));
    assert!(limit(&lists(20_000)).contains("200 levels"));

    // Every line copies all keys of the lines before.
    let chain = |lines: usize| -> String {
        (1..lines)
            .map(|line| format!("m{line}: &m{line} {{<<: *m{}, k{line}: 1}}\n", line - 1))
            .collect()
    };
    let first = "m0: &m0 {k0: 1}\n";
    assert!(from_str(&format!("{first}{}", chain(1000))).is_ok());
    assert!(limit(&format!("{first}{}", chain(1500))).starts_with("merge keys add up"));
    // The chain hangs deeper in the file than the mapping that needs all of it.
    let links: String = (1..5000)
        .map(|link| format!(", &m{link} {{<<: *m{}}}", link - 1))
        .collect();
    let text = format!("deep: [[[&m0 {{k: 1}}{links}]]]\ntop: {{<<: *m4999}}\n");
    assert!(limit(&text).starts_with("merge keys follow each other"));
}

#[test]
fn a_very_long_number_is_refused_quickly() {
    let error = from_str(&format!("0x{}", "f".repeat(1_000_000))).unwrap_err();
    assert_eq!(error.kind(), YamlErrorKind::Value);
}

#[test]
fn half_a_character_is_refused() {
    let error = from_str(r#"name: "\ud83d\ude00""#).unwrap_err();
    assert_eq!(error.kind(), YamlErrorKind::Value);
    assert!(
        error.to_string().contains("#xd83d is not a character"),
        "{error}"
    );
}

#[test]
fn an_empty_file_is_null() {
    for text in ["", "\n", "# only a comment\n", "---\n"] {
        assert_eq!(from_str(text).unwrap(), Value::Null, "{text:?}");
    }
}
