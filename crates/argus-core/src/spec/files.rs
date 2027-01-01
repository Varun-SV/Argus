//! Files that go into a Capsule and come back from it.
//!
//! A test names them by relative paths with `/`. The rules are those of Windows, because
//! they are the stricter ones, so that a test means the same in every guest.

use std::collections::HashSet;
use std::fmt;

use super::SpecError;
use crate::python::strip;
use crate::yaml::Value;

/// A file of the project that is copied into the Capsule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageFile {
    /// Where it is in the project.
    pub source: String,
    /// Where it goes.
    pub destination: GuestPath,
    /// What its SHA-256 has to be. Empty if the test doesn't say.
    pub sha256: String,
}

/// Write a path in the one accepted way.
///
/// # Errors
/// The path is absolute, leaves its folder, or has an empty part.
fn relative_path(value: &str) -> Result<String, SpecError> {
    let path = strip(value).replace('\\', "/");
    if path.is_empty() {
        return Err(SpecError::new("Capsule transfer path cannot be empty"));
    }
    if path.starts_with('/') || path.contains(':') {
        return Err(SpecError::new(
            "Capsule transfer paths must be relative and drive-free",
        ));
    }
    if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(SpecError::new(
            "Capsule transfer paths cannot contain empty, '.' or '..' segments",
        ));
    }
    if path.contains('\0') {
        return Err(SpecError::new("Capsule transfer path contains a NUL byte"));
    }
    Ok(path)
}

/// A file in the Capsule's work folder: a relative path that Windows and Linux take for the
/// same file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestPath(String);

impl GuestPath {
    /// Check a path and write it in the one accepted way.
    ///
    /// # Errors
    /// The path is absolute, leaves the work folder or has a part that Windows would change.
    pub fn parse(value: &str) -> Result<Self, SpecError> {
        let path = relative_path(value)?;
        for part in path.split('/') {
            if part.ends_with([' ', '.']) {
                return Err(SpecError::new(
                    "Capsule guest path segments cannot end in a space or dot",
                ));
            }
            if is_reserved(part) {
                return Err(SpecError::new(format!(
                    "Capsule guest path uses reserved Windows name: {part}"
                )));
            }
        }
        Ok(Self(path))
    }

    /// The path, with `/` between its parts.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Two paths with the same key are the same file on Windows.
    #[must_use]
    pub fn key(&self) -> String {
        fold_case(&self.0)
    }
}

impl fmt::Display for GuestPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Names that stand for a device on Windows, whatever comes after a dot.
fn is_reserved(part: &str) -> bool {
    let stem = fold_case(part.split('.').next().unwrap_or_default());
    match stem.as_str() {
        "con" | "prn" | "aux" | "nul" => true,
        _ => stem
            .strip_prefix("com")
            .or_else(|| stem.strip_prefix("lpt"))
            .is_some_and(|rest| matches!(rest.as_bytes(), [b'1'..=b'9'])),
    }
}

/// Text in which upper and lower case no longer matter (`str.casefold()`, except that the
/// letters it chooses may differ).
fn fold_case(text: &str) -> String {
    text.chars()
        .flat_map(|ch| -> Box<dyn Iterator<Item = char>> {
            if ch == 'ı' {
                // Its capital is the usual I, but it is a letter of its own.
                return Box::new(std::iter::once(ch));
            }
            Box::new(
                ch.to_lowercase()
                    .flat_map(char::to_uppercase)
                    .flat_map(char::to_lowercase),
            )
        })
        .collect()
}

/// A problem of one entry, with its place in the list.
fn entry_error(list: &str, index: usize, problem: impl fmt::Display) -> SpecError {
    SpecError::new(format!("{list}[{index}]{problem}"))
}

pub(super) fn staging(raw: Option<&Value>) -> Result<Vec<StageFile>, SpecError> {
    let Some(items) = list("staging", raw)? else {
        return Ok(Vec::new());
    };
    let mut files = Vec::with_capacity(items.len());
    let mut destinations = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let wrong = |problem: &str| entry_error("staging", index, problem);
        let invalid = |error: SpecError| wrong(&format!(" is invalid: {error}"));
        let Value::Map(fields) = item else {
            return Err(wrong(" must be a mapping"));
        };
        let mut unknown: Vec<String> = fields
            .iter()
            .map(|(name, _)| name.to_text())
            .filter(|name| !matches!(name.as_str(), "source" | "destination" | "sha256"))
            .collect();
        if !unknown.is_empty() {
            unknown.sort();
            return Err(wrong(&format!(
                " has unknown field(s): {}",
                unknown.join(", ")
            )));
        }
        let text = |name: &str| {
            let given = fields.get(name).filter(|value| value.is_truthy());
            given.map_or_else(String::new, |value| strip(&value.to_text()).to_owned())
        };
        let (source, destination) = (text("source"), text("destination"));
        if source.is_empty() || destination.is_empty() {
            return Err(wrong(" requires source and destination"));
        }
        let sha256 = text("sha256").to_lowercase();
        let is_digest = sha256.len() == 64 && sha256.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !sha256.is_empty() && !is_digest {
            return Err(wrong(".sha256 must be a 64-character hex digest"));
        }
        let source = relative_path(&source).map_err(invalid)?;
        let destination = GuestPath::parse(&destination).map_err(invalid)?;
        if !destinations.insert(destination.key()) {
            return Err(wrong(&format!(
                " duplicates destination under Windows semantics: {destination}"
            )));
        }
        files.push(StageFile {
            source,
            destination,
            sha256,
        });
    }
    Ok(files)
}

pub(super) fn collect(raw: Option<&Value>) -> Result<Vec<GuestPath>, SpecError> {
    let Some(items) = list("collect", raw)? else {
        return Ok(Vec::new());
    };
    let mut paths = Vec::with_capacity(items.len());
    let mut keys = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let wrong = |problem: &str| entry_error("collect", index, problem);
        let Some(text) = item.as_str().filter(|text| !strip(text).is_empty()) else {
            return Err(wrong(" must be a non-empty path string"));
        };
        let path =
            GuestPath::parse(text).map_err(|error| wrong(&format!(" is invalid: {error}")))?;
        if !keys.insert(path.key()) {
            return Err(wrong(&format!(
                " duplicates artifact path under Windows semantics: {path}"
            )));
        }
        paths.push(path);
    }
    Ok(paths)
}

fn list<'a>(name: &str, raw: Option<&'a Value>) -> Result<Option<&'a [Value]>, SpecError> {
    match raw {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Seq(items)) => Ok(Some(items)),
        Some(_) => Err(SpecError::new(format!("{name} must be a list"))),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn names_that_windows_takes_for_the_same_file_have_one_key() {
        let key = |path| GuestPath::parse(path).unwrap().key();
        for (one, other) in [
            ("out/Report.TXT", "OUT\\report.txt"),
            ("stra\u{df}e", "STRASSE"),
            ("\u{3c3}\u{3c2}", "\u{3a3}\u{3a3}"),
            ("\u{212a}", "k"),
        ] {
            assert_eq!(key(one), key(other));
        }
        assert_ne!(key("\u{131}"), key("i"));
    }

    #[test]
    fn device_names_are_refused_in_every_folder() {
        for path in ["nul", "a/COM1.txt", "Lpt9.tar.gz", "AUX.c"] {
            assert!(GuestPath::parse(path).is_err(), "{path}");
        }
        for path in ["com0", "com10", "console.txt", "a/nul1", ".con"] {
            assert!(GuestPath::parse(path).is_ok(), "{path}");
        }
    }
}
