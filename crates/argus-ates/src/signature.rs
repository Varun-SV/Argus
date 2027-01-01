//! Signed results: who made a run, for somebody who wasn't there (SIG-01 to SIG-04).
//!
//! The manifests of a run show that its files belong together, and anybody can make new ones.
//! A signature needs a key that only one person has. It is a DSSE envelope around an in-toto
//! statement, so that other tools can read it too. There are two of them for a run: the "Test
//! Result" that in-toto defines, and one with what only Argus knows, such as how many steps a
//! check confirmed. Both say nothing that the evidence doesn't say as well, so whoever checks
//! them makes them again and compares.
//!
//! A signature never shows that a result is right.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use argus_core::secret::Secret;
use aws_lc_rs::rand;
use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use serde_json::{Map, Value, json};

use crate::event::write_time;
use crate::report::{RULES, put, step_counts};
use crate::sealed::{LARGEST_DOCUMENT, PACKAGE, Sealed, read_file, sha256, verify};
use crate::writer::{lock_folder, sync_folder};
use crate::{EventKind, EvidenceError, RunStatus, json as form};

/// The signatures of a run, in its folder.
pub const SIGNATURES: &str = "run.intoto.jsonl";
/// More than any run needs.
const LARGEST_BUNDLE: u64 = 16 * 1024 * 1024;

const PAYLOAD_TYPE: &str = "application/vnd.in-toto+json";
const STATEMENT: &str = "https://in-toto.io/Statement/v1";
const TEST_RESULT: &str = "https://in-toto.io/attestation/test-result/v0.1";
const ARGUS_RUN: &str = "https://github.com/Varun-SV/Argus/attestation/run/v0.1";

const KEY_PREFIX: &str = "argus-ed25519:";

/// Why a text is no key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyError;

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a key looks like {KEY_PREFIX} and 43 letters and digits")
    }
}

impl std::error::Error for KeyError {}

/// The half of a key that everybody may know: `argus-ed25519:` and 43 characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    fn made(&self, signature: &[u8], message: &[u8]) -> bool {
        let key = UnparsedPublicKey::new(&ED25519, self.0);
        key.verify(message, signature).is_ok()
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{KEY_PREFIX}{}", BASE64_URL_SAFE_NO_PAD.encode(self.0))
    }
}

impl FromStr for PublicKey {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, KeyError> {
        let key = text.strip_prefix(KEY_PREFIX).ok_or(KeyError)?;
        let key = BASE64_URL_SAFE_NO_PAD.decode(key).map_err(|_| KeyError)?;
        key.try_into().map(Self).map_err(|_| KeyError)
    }
}

/// A key to sign runs with. Its secret half never appears in debug output.
pub struct SigningKey {
    pair: Ed25519KeyPair,
    seed: Secret,
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SigningKey").field(&self.public()).finish()
    }
}

impl SigningKey {
    /// A new key. `None` if this computer gives no random numbers.
    #[must_use]
    pub fn generate() -> Option<Self> {
        let mut seed = [0; 32];
        rand::fill(&mut seed).ok()?;
        Self::from_secret(&Secret::from(BASE64_URL_SAFE_NO_PAD.encode(seed)))
    }

    /// The key that was [kept](Self::secret). `None` if it is something else.
    #[must_use]
    pub fn from_secret(secret: &Secret) -> Option<Self> {
        let seed = BASE64_URL_SAFE_NO_PAD.decode(secret.expose()).ok()?;
        // It takes no other length.
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed).ok()?;
        Some(Self {
            pair,
            seed: secret.clone(),
        })
    }

    /// The whole key, to keep it where nobody else can read it.
    #[must_use]
    pub fn secret(&self) -> &Secret {
        &self.seed
    }

    /// The half that everybody may know.
    #[must_use]
    pub fn public(&self) -> PublicKey {
        let mut key = [0; 32];
        // An Ed25519 key always has this length.
        key.copy_from_slice(self.pair.public_key().as_ref());
        PublicKey(key)
    }
}

/// Whether somebody signed a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signature {
    /// Nobody did.
    None,
    /// There is a signature, and it is not one of this run. This is why.
    Invalid(&'static str),
    /// The owners of these keys did. Anybody can make a key and call it somebody's, so it only
    /// means something for a key that came from its owner.
    By(Vec<PublicKey>),
}

/// Sign a finished run. Other signatures that it has stay. The answer is the file with them.
///
/// # Errors
/// The run isn't genuine, or the file can't be written.
pub fn sign(run_dir: &Path, key: &SigningKey) -> Result<PathBuf, EvidenceError> {
    let sealed = verify(run_dir)?;
    let unwritable = |error| EvidenceError::unwritable(SIGNATURES, error);
    let _run = lock_folder(run_dir)?;
    let mut lines = bundle(run_dir)?.unwrap_or_default();
    if lines.last().is_some_and(|last| *last != b'\n') {
        lines.push(b'\n');
    }
    for statement in statements(run_dir, &sealed)? {
        let statement = form::canonical(&statement);
        let signature = key.pair.sign(&signed_bytes(PAYLOAD_TYPE, &statement));
        let mut line = form::canonical(&json!({
            "payloadType": PAYLOAD_TYPE,
            "payload": BASE64_STANDARD.encode(&statement),
            "signatures": [{
                "keyid": key.public().to_string(),
                "sig": BASE64_STANDARD.encode(signature.as_ref()),
            }],
        }));
        line.push(b'\n');
        if !lines
            .split_inclusive(|byte| *byte == b'\n')
            .any(|there| there == line)
        {
            lines.extend(line);
        }
    }
    let path = run_dir.join(SIGNATURES);
    put(&path, &lines)
        .and_then(|()| sync_folder(run_dir))
        .map_err(unwritable)?;
    Ok(path)
}

/// Who signed a run. This can be known even where other files of the run were changed.
///
/// # Errors
/// The file with the signatures can't be read.
pub fn signature(run_dir: &Path) -> Result<Signature, EvidenceError> {
    let Some(lines) = bundle(run_dir)? else {
        return Ok(Signature::None);
    };
    let package = read_file(&run_dir.join(PACKAGE), LARGEST_DOCUMENT);
    let package = package.map(|bytes| sha256(&bytes)).unwrap_or_default();
    let expected = match verify(run_dir) {
        Ok(sealed) => Some(statements(run_dir, &sealed)?),
        Err(_) => None,
    };
    let mut problem = None;
    let mut found: Vec<(PublicKey, [bool; 2])> = Vec::new();
    for line in lines.split(|byte| *byte == b'\n') {
        // A file like this can hold lines of other tools, which say nothing here.
        let Some(envelope) = Envelope::read(line) else {
            continue;
        };
        for (key, signature) in &envelope.signatures {
            if !key.made(signature, &signed_bytes(PAYLOAD_TYPE, &envelope.statement)) {
                problem = problem.or(Some("it was changed, or somebody else made it"));
                continue;
            }
            match envelope.kind(&package, expected.as_ref()) {
                Ok(Some(kind)) => {
                    let place = found.iter().position(|(other, _)| other == key);
                    let place = place.unwrap_or_else(|| {
                        found.push((key.clone(), [false; 2]));
                        found.len() - 1
                    });
                    found[place].1[kind] = true;
                }
                Ok(None) => {}
                Err(why) => problem = problem.or(Some(why)),
            }
        }
    }
    let whole = found.iter().filter(|(_, kinds)| *kinds == [true; 2]);
    let keys: Vec<PublicKey> = whole.map(|(key, _)| key.clone()).collect();
    Ok(if !keys.is_empty() {
        Signature::By(keys)
    } else if let Some(problem) = problem {
        Signature::Invalid(problem)
    } else if found.is_empty() {
        Signature::None
    } else {
        Signature::Invalid("a part of it is missing")
    })
}

fn bundle(run_dir: &Path) -> Result<Option<Vec<u8>>, EvidenceError> {
    match read_file(&run_dir.join(SIGNATURES), LARGEST_BUNDLE) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(EvidenceError::unreadable(SIGNATURES, error)),
    }
}

/// What is signed: the statement with its type and both lengths, so that no other text can
/// have the same bytes.
fn signed_bytes(payload_type: &str, payload: &[u8]) -> Vec<u8> {
    let head = format!(
        "DSSEv1 {} {payload_type} {} ",
        payload_type.len(),
        payload.len()
    );
    [head.as_bytes(), payload].concat()
}

/// One line of the file: a statement, and who signed it.
struct Envelope {
    statement: Vec<u8>,
    signatures: Vec<(PublicKey, Vec<u8>)>,
}

impl Envelope {
    /// `None` for anything that isn't made like one of Argus.
    fn read(line: &[u8]) -> Option<Self> {
        let envelope = form::read(line)?;
        if envelope["payloadType"] != PAYLOAD_TYPE {
            return None;
        }
        let signatures = envelope["signatures"].as_array()?.iter();
        let signatures = signatures.filter_map(|signature| {
            let key = signature["keyid"].as_str()?.parse().ok()?;
            Some((key, decoded(&signature["sig"])?))
        });
        Some(Self {
            statement: decoded(&envelope["payload"])?,
            signatures: signatures.collect(),
        })
    }

    /// Which of the two statements about this run it is. `None` if it is about something that
    /// isn't known here.
    fn kind(
        &self,
        package: &str,
        expected: Option<&[Value; 2]>,
    ) -> Result<Option<usize>, &'static str> {
        let Some(statement) = form::read(&self.statement) else {
            return Ok(None);
        };
        let kinds = [TEST_RESULT, ARGUS_RUN];
        let kind = kinds
            .iter()
            .position(|kind| statement["predicateType"] == *kind);
        let Some(kind) = kind.filter(|_| statement["_type"] == STATEMENT) else {
            return Ok(None);
        };
        let about = statement.pointer("/subject/0/digest/sha256");
        let about = about.and_then(Value::as_str).unwrap_or_default();
        if package.strip_prefix("sha256:") != Some(about) {
            return Err("it belongs to another run, or the manifest of this one was changed");
        }
        match expected {
            Some(expected) if expected[kind] != statement => {
                Err("it says something else than the files of the run")
            }
            _ => Ok(Some(kind)),
        }
    }
}

/// Both alphabets have to be accepted.
fn decoded(text: &Value) -> Option<Vec<u8>> {
    let text = text.as_str()?;
    let either =
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
    [&alphabet::STANDARD, &alphabet::URL_SAFE]
        .into_iter()
        .find_map(|alphabet| GeneralPurpose::new(alphabet, either).decode(text).ok())
}

/// What is signed about a run.
fn statements(run_dir: &Path, sealed: &Sealed) -> Result<[Value; 2], EvidenceError> {
    let package = read_file(&run_dir.join(PACKAGE), LARGEST_DOCUMENT)
        .map_err(|error| EvidenceError::unreadable(PACKAGE, error))?;
    let package = sha256(&package);
    let statement = |kind: &str, predicate: Value| {
        json!({
            "_type": STATEMENT,
            "subject": [{
                "name": PACKAGE,
                "digest": {"sha256": package.trim_start_matches("sha256:")},
            }],
            "predicateType": kind,
            "predicate": predicate,
        })
    };
    let Sealed { outcome, events } = sealed;
    let start = events
        .iter()
        .find(|event| event.kind == EventKind::RunStarted);
    let run = start.and_then(|start| start.payload.get("run"));
    let run = run.cloned().unwrap_or_default();
    let counts: Map<String, Value> = step_counts(sealed)
        .counts
        .into_iter()
        .map(|(name, count)| (in_camel_case(name), count.into()))
        .collect();
    let checks = |result: &str| {
        let about = events
            .iter()
            .filter_map(|event| event.payload.get("assertion"));
        about.filter(|check| check["result"] == result).count()
    };
    let findings = events
        .iter()
        .filter(|event| event.kind == EventKind::FindingRecorded);

    // A roam looks for bugs and confirms nothing. Neither does a step without a check.
    let is_roam = run["execution_kind"] == "roam";
    let is_unproven = is_roam || counts["unproven"] != 0;
    let (result, list) = match outcome.status {
        RunStatus::Passed if is_unproven => ("WARNED", "warnedTests"),
        RunStatus::Passed => ("PASSED", "passedTests"),
        _ => ("FAILED", "failedTests"),
    };
    let source = &run["source"];
    let name = source["test_case_id"].as_str().unwrap_or("roam");
    let committed = |name: &str, commitment: &Value| {
        let number = commitment["value"].as_str().unwrap_or_default();
        json!({
            "name": name,
            "digest": {"hmac-sha256": number.trim_start_matches("hmac:")},
        })
    };
    let own = if is_roam {
        &source["config_commitment"]
    } else {
        &source["commitment"]
    };
    let mut test_result = json!({
        "result": result,
        "configuration": [
            committed(name, own),
            committed("settings", &run["configuration_commitment"]),
        ],
        "passedTests": [],
        "warnedTests": [],
        "failedTests": [],
    });
    test_result[list] = json!([name]);
    let argus_run = json!({
        "runId": outcome.run.as_str(),
        "finalizationId": outcome.id.as_str(),
        "startedAt": run["started_at"],
        "finalizedAt": write_time(outcome.finalized_at),
        "argusVersion": run["argus_version"],
        "kind": run["execution_kind"],
        "test": source["test_case_id"],
        "status": outcome.status.name(),
        "stepRules": RULES,
        "steps": counts,
        "checks": {
            "passed": checks("passed"),
            "failed": checks("failed"),
            "error": checks("error"),
            "skipped": checks("skipped"),
        },
        "findings": findings.count(),
        "adapter": run["adapter_type"],
        "environment": {"type": run["environment_type"]},
        "model": {"provider": run["model_provider"], "identity": run["model"]},
    });
    Ok([
        statement(TEST_RESULT, test_result),
        statement(ARGUS_RUN, argus_run),
    ])
}

/// `not_run` as `notRun`, which is how in-toto writes names.
fn in_camel_case(name: &str) -> String {
    let mut parts = name.split('_');
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |name, part| {
        let (start, rest) = part.split_at(1);
        name + &start.to_uppercase() + rest
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;

    #[test]
    fn what_is_signed_is_what_the_format_says() {
        // The example of the DSSE protocol.
        let bytes = signed_bytes("http://example.com/HelloWorld", b"hello world");
        let wanted = b"DSSEv1 29 http://example.com/HelloWorld 11 hello world";
        assert_eq!(bytes, wanted);
    }

    #[test]
    fn a_signed_lie_is_none_about_this_run() {
        let runs = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/golden/ates/stores/cli-fail/project/.argus/runs");
        let run = fs::read_dir(runs).unwrap().map(|run| run.unwrap().path());
        let run = run.into_iter().find(|run| run.is_dir()).unwrap();
        let sealed = verify(&run).unwrap();
        let package = sha256(&fs::read(run.join(PACKAGE)).unwrap());
        let expected = statements(&run, &sealed).unwrap();
        let said = |statement: &Value, expected| {
            let envelope = Envelope {
                statement: form::canonical(statement),
                signatures: Vec::new(),
            };
            envelope.kind(&package, expected)
        };
        let mut lie = expected[1].clone();
        assert_eq!(said(&lie, Some(&expected)), Ok(Some(1)));
        lie["predicate"]["status"] = "passed".into();
        let why = "it says something else than the files of the run";
        assert_eq!(said(&lie, Some(&expected)), Err(why));
        // Nobody can tell where the files themselves are wrong. That is said already.
        assert_eq!(said(&lie, None), Ok(Some(1)));
        lie["predicateType"] = "https://slsa.dev/provenance/v1".into();
        assert_eq!(said(&lie, Some(&expected)), Ok(None));
    }
}
