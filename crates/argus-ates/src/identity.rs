//! What a run is about, without saying it.
//!
//! Evidence can be passed on, so it holds neither the text of a test nor the name of a model.
//! Instead it has numbers made with a key that stays in the project. Two runs of one test
//! have the same number there, and nobody else can try out what it stands for.

use std::fs::OpenOptions;
use std::io::{self, Read as _, Write as _};
use std::path::Path;

use argus_core::paths;
use argus_core::spec::{Step, TestSpec};
use argus_core::yaml;
use aws_lc_rs::{hmac, rand};
use serde_json::{Map, Number, Value, json};

use crate::EvidenceError;
use crate::json::canonical;
use crate::sealed::hex;

const KEY: &str = ".ates-runtime-identity.key";
const KEY_LENGTH: usize = 32;

/// The key of a project.
pub(crate) struct Identity(hmac::Key);

impl Identity {
    /// Read the key, or make one for a project that has none.
    pub(crate) fn of_project(project_dir: &Path) -> Result<Self, EvidenceError> {
        let unusable = |error| EvidenceError::unwritable(KEY, error);
        let runs = paths::own_folder(project_dir, &[".argus", "runs"]).map_err(unusable)?;
        key_at(&runs.join(KEY)).map(Self).map_err(unusable)
    }

    fn number(&self, value: &Value) -> String {
        hex(hmac::sign(&self.0, &in_ascii(value)).as_ref())
    }

    /// A short name for something, such as `TEST-24f1a6e0f4c4ea96c0a72eb5`.
    pub(crate) fn name(&self, prefix: &str, kind: &str, value: &Value) -> String {
        let number = self.number(&json!({"namespace": kind, "value": value}));
        format!("{prefix}-{}", &number[..24])
    }

    /// What was true when the run began. Whoever has the key can check it later.
    pub(crate) fn commitment(&self, value: &Value, profile: &str) -> Value {
        json!({
            "method": "hmac-sha256",
            "value": format!("hmac:{}", self.number(value)),
            "canonicalization_profile": profile,
            "verification_ref": "protected://ates-runtime-identity-key",
        })
    }
}

/// Read a key, or make one where there is none.
pub(crate) fn key_at(path: &Path) -> io::Result<hmac::Key> {
    let mut key = Vec::new();
    for _ in 0..2 {
        let mut options = OpenOptions::new();
        let found = match paths::open_own_file(path, options.read(true)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => make_key(path),
            file => file.and_then(|file| {
                let limit = KEY_LENGTH as u64 + 1;
                file.take(limit).read_to_end(&mut key).map(|_| ())
            }),
        };
        match found {
            // Another program was faster, or the new key is to be read.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
            Ok(()) if !key.is_empty() => break,
            Ok(()) => {}
        }
    }
    if key.len() != KEY_LENGTH {
        // With another key, nothing that it was used for could be recognized again. Somebody
        // has to decide that.
        return Err(io::Error::other("the key is damaged"));
    }
    Ok(hmac::Key::new(hmac::HMAC_SHA256, &key))
}

fn make_key(path: &Path) -> io::Result<()> {
    let mut key = [0; KEY_LENGTH];
    rand::fill(&mut key).map_err(|_| io::Error::other("this computer gives no random numbers"))?;
    // It gets its name when it is complete, so that nobody reads half of it.
    let folder = path.parent().unwrap_or(path);
    let mut file = tempfile::Builder::new()
        .prefix(".unfinished-")
        .tempfile_in(folder)?;
    file.write_all(&key)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

/// JSON in the one way that it has, with nothing but ASCII.
fn in_ascii(value: &Value) -> Vec<u8> {
    let text = String::from_utf8(canonical(value)).unwrap_or_default();
    let mut ascii = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, ' '..='~') {
            ascii.push(ch);
        } else {
            for unit in ch.encode_utf16(&mut [0; 2]) {
                ascii.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    ascii.into_bytes()
}

/// Everything that a test says.
pub(crate) fn source_of(test: &TestSpec) -> Value {
    let steps = test.steps.iter().map(|step| match step {
        Step::Sentence { text, .. } => json!({
            "kind": step.kind(),
            "type": "natural_language",
            "text": text,
        }),
        Step::Check(check) => {
            let mut step = json!({
                "kind": "assert",
                "type": "assertion",
                "assertion": check.assertion.name(),
                "expected": plain(&check.expected),
            });
            // Only where the test has it, so that older tests keep their number.
            if let Some(seconds) = check.own_limit_s() {
                step["within"] = json!(seconds);
            }
            step
        }
    });
    let staging = test.staging.iter().map(|file| {
        json!({
            "source": file.source,
            "destination": file.destination.to_string(),
            "sha256": file.sha256,
        })
    });
    let mut source = json!({
        "kind": "test_spec",
        "name": test.name,
        "adapter": test.adapter,
        "launch": test.launch,
        "steps": steps.collect::<Vec<_>>(),
        "continue_on_failure": test.continue_on_failure,
        "retries": test.retries,
        "staging": staging.collect::<Vec<_>>(),
        "collect": test.collect.iter().map(ToString::to_string).collect::<Vec<_>>(),
    });
    // As above.
    for (name, rules) in [
        ("allowed_origins", texts(&test.allow.origins)),
        ("allowed_commands", texts(&test.allow.commands)),
    ] {
        if !rules.is_empty() {
            source[name] = rules.into();
        }
    }
    source
}

fn texts(items: &[impl ToString]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

/// What makes a test the same one in every run: its name and its file.
pub(crate) fn test_of(project_dir: &Path, test: &TestSpec) -> Value {
    let path = test.path.as_deref().map(|path| {
        let full = |path: &Path| path.canonicalize().ok();
        let inside = full(path).zip(full(project_dir)).and_then(|(path, root)| {
            let inside = path.strip_prefix(root).ok()?;
            let parts = inside.iter().map(|part| part.to_string_lossy());
            Some(parts.collect::<Vec<_>>().join("/"))
        });
        let name = || path.file_name().unwrap_or_default().to_string_lossy();
        inside.unwrap_or_else(|| name().into_owned())
    });
    json!({"kind": "test_case", "name": test.name, "path": path})
}

/// A value of a test as JSON. What JSON doesn't know becomes text.
fn plain(value: &yaml::Value) -> Value {
    match value {
        yaml::Value::Null => Value::Null,
        yaml::Value::Bool(value) => (*value).into(),
        yaml::Value::Int(number) => match number.as_i64() {
            Some(number) => number.into(),
            None => value.to_text().into(),
        },
        yaml::Value::Float(number) => {
            Number::from_f64(*number).map_or_else(|| value.to_text().into(), Value::Number)
        }
        yaml::Value::Seq(items) => items.iter().map(plain).collect(),
        yaml::Value::Map(entries) => {
            let entries = entries
                .iter()
                .map(|(name, value)| (name.to_text(), plain(value)));
            Value::Object(entries.collect::<Map<_, _>>())
        }
        other => other.to_text().into(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_project_has_one_key() {
        let project = tempfile::tempdir().unwrap();
        let number = |identity: &Identity| identity.name("TEST", "test", &json!({"a": "é\u{7f}"}));
        let first = number(&Identity::of_project(project.path()).unwrap());
        assert_eq!(
            number(&Identity::of_project(project.path()).unwrap()),
            first
        );
        assert_eq!(first.len(), "TEST-".len() + 24);

        let key = project.path().join(".argus/runs").join(KEY);
        assert_eq!(fs::read(&key).unwrap().len(), KEY_LENGTH);
        fs::write(&key, [7; KEY_LENGTH]).unwrap();
        // `hmac.new(bytes([7]) * 32, json.dumps(...).encode(), "sha256")` in Python.
        assert_eq!(
            number(&Identity::of_project(project.path()).unwrap()),
            "TEST-f81ef45feba8ed4b00b2dc90"
        );
        for damaged in [&b""[..], b"short", &[7; KEY_LENGTH + 1]] {
            fs::write(&key, damaged).unwrap();
            assert!(Identity::of_project(project.path()).is_err());
        }
    }
}
