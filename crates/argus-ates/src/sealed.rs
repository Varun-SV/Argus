//! Whether a finished run is genuine.
//!
//! When a run ends, its last event holds the result. Two manifests then name the evidence,
//! its length and its digest, and `run.json` names the manifests with theirs. Changing any
//! of them afterwards shows.

use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{self, Read as _};
use std::path::Path;

use argus_core::paths;
use aws_lc_rs::digest::{Context, Digest, SHA256, digest};
use aws_lc_rs::{constant_time, hmac};
use jiff::Timestamp;
use serde_json::{Map, Value, json};

use crate::event::read_time;
use crate::history::status_from;
use crate::reader::{EVIDENCE, Lines};
use crate::records::is_kept_path;
use crate::{ATES_VERSION, Event, EventKind, EvidenceError, FinalizationId, RunId, json};

const BINDING: &str = "run.json";
const MANIFEST: &str = "manifests/manifest-0001.json";
const PACKAGE: &str = "manifests/package-manifest-0001.json";
const STATUS_RULES: &str = "ates-status-v1";
/// More than any run has ever needed.
const LARGEST_EVIDENCE: u64 = 1024 * 1024 * 1024;
const LARGEST_DOCUMENT: u64 = 64 * 1024 * 1024;

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// Everything held.
    Passed,
    /// Something did not.
    Failed,
    /// Argus could not find out.
    Error,
    /// Somebody stopped it.
    Cancelled,
}

impl RunStatus {
    /// The name in the evidence.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }

    /// The status with this name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let all = [Self::Passed, Self::Failed, Self::Error, Self::Cancelled];
        all.into_iter().find(|status| status.name() == name)
    }
}

/// The result of a run, as its last event has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Name of the result.
    pub id: FinalizationId,
    /// The run.
    pub run: RunId,
    /// How it ended.
    pub status: RunStatus,
    /// When.
    pub finalized_at: Timestamp,
}

/// A finished run whose files belong together.
#[derive(Debug, Clone)]
pub struct Sealed {
    /// The result.
    pub outcome: Outcome,
    /// Everything that happened.
    pub events: Vec<Event>,
}

/// Check the files in the folder of a finished run.
///
/// The evidence, both manifests, `run.json` and every file that the run kept have to be
/// exactly those that were sealed when the run ended, and the result has to follow from what
/// happened.
///
/// # Errors
/// A file is missing or can't be read, or something was changed. A run that still goes on
/// has no `run.json`.
pub fn verify(run_dir: &Path) -> Result<Sealed, EvidenceError> {
    let links =
        paths::refuse_link(run_dir).and_then(|()| paths::refuse_link(&run_dir.join("manifests")));
    links.map_err(|error| EvidenceError::unreadable(BINDING, error))?;
    let read = |name: &'static str, limit: u64| {
        read_file(&run_dir.join(name), limit)
            .map_err(|error| EvidenceError::unreadable(name, error))
    };
    let binding_bytes = read(BINDING, LARGEST_DOCUMENT)?;
    let manifest_bytes = read(MANIFEST, LARGEST_DOCUMENT)?;
    let package_bytes = read(PACKAGE, LARGEST_DOCUMENT)?;
    let evidence = read(EVIDENCE, LARGEST_EVIDENCE)?;

    let binding = document(&binding_bytes, "run.json")?;
    let manifest = document(&manifest_bytes, "manifest-0001.json")?;
    document(&package_bytes, "package-manifest-0001.json")?;
    let named = |document: &Value, place: &str, path: &str, wrong: &str| {
        let meta = document.pointer(place).filter(|meta| meta["path"] == path);
        meta.cloned()
            .ok_or_else(|| EvidenceError::not_genuine(wrong))
    };
    for (document, place, path, bytes, label, wrong) in [
        (
            &binding,
            "/manifests/evidence",
            MANIFEST,
            &manifest_bytes,
            "bound evidence manifest",
            "run binding evidence-manifest path is invalid",
        ),
        (
            &binding,
            "/manifests/package",
            PACKAGE,
            &package_bytes,
            "bound package manifest",
            "run binding package-manifest path is invalid",
        ),
        (
            &manifest,
            "/evidence",
            EVIDENCE,
            &evidence,
            "canonical evidence",
            "evidence manifest member metadata is malformed",
        ),
    ] {
        expect_digest(&named(document, place, path, wrong)?, bytes, label)?;
    }

    let run = binding["run_id"].as_str().and_then(|id| id.parse().ok());
    let run: RunId =
        run.ok_or_else(|| EvidenceError::not_genuine("run binding has no valid run_id"))?;
    let folder = run_dir.file_name().and_then(|name| name.to_str());
    if folder != Some(&run.folder_name()) {
        return Err(EvidenceError::not_genuine(
            "run binding resolves to another run directory",
        ));
    }
    let mut lines = Lines::new(run);
    let events = evidence.split_inclusive(|byte| *byte == b'\n');
    let events: Vec<Event> = events
        .map(|line| lines.read(line))
        .collect::<Result<_, _>>()?;
    let outcome = outcome(&events)?;
    if status_from(&events[..events.len() - 1])? != outcome.status {
        return Err(EvidenceError::not_genuine(
            "bound status does not match canonical derivation",
        ));
    }

    // From here on, all three documents follow from the evidence.
    let kept = kept_files(run_dir, &events)?;
    let expected = Documents::new(&events, &outcome, &evidence, &kept);
    for (found, expected, label) in [
        (&manifest_bytes, &expected.manifest, "evidence manifest"),
        (&package_bytes, &expected.package, "package manifest"),
        (&binding_bytes, &expected.binding, "run binding"),
    ] {
        if found != expected {
            return Err(EvidenceError::NotGenuine(format!(
                "{label} does not match canonical finalization candidate"
            )));
        }
    }
    Ok(Sealed { outcome, events })
}

fn read_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = paths::open_own_file(path, OpenOptions::new().read(true))?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "it is too large",
        ));
    }
    Ok(bytes)
}

fn document(bytes: &[u8], label: &str) -> Result<Value, EvidenceError> {
    let wrong = |what: &str| EvidenceError::NotGenuine(format!("{label} {what}"));
    let value = json::read(bytes).ok_or_else(|| wrong("is not strict JSON"))?;
    if !value.is_object() {
        return Err(wrong("must contain an object"));
    }
    if canonical_line(&value) != bytes {
        return Err(wrong("is not in canonical persisted representation"));
    }
    Ok(value)
}

fn canonical_line(value: &Value) -> Vec<u8> {
    let mut line = json::canonical(value);
    line.push(b'\n');
    line
}

fn expect_digest(meta: &Value, bytes: &[u8], label: &str) -> Result<(), EvidenceError> {
    let wrong = |what: &str| Err(EvidenceError::NotGenuine(format!("{label} {what}")));
    match &meta["size_bytes"] {
        Value::Null => {}
        size if size.as_u64().is_none() => return wrong("size is invalid"),
        size if *size != bytes.len() => return wrong("size does not match binding"),
        _ => {}
    }
    match meta["sha256"].as_str() {
        Some(digest) if digest == sha256(bytes) => Ok(()),
        Some(digest) if digest.starts_with("sha256:") => wrong("digest does not match binding"),
        _ => wrong("digest is invalid"),
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex(digest(&SHA256, bytes).as_ref()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The result in the last event.
fn outcome(events: &[Event]) -> Result<Outcome, EvidenceError> {
    let wrong = |what: &str| EvidenceError::not_genuine(what);
    let is_end = |event: &&Event| event.kind == EventKind::RunCompleted;
    let Some(last) = events.last().filter(is_end) else {
        return Err(wrong("final canonical event is not RUN_COMPLETED"));
    };
    if events.iter().filter(is_end).count() > 1 {
        return Err(wrong("the run was completed more than once"));
    }
    let text = |name: &str| last.payload.get(name).and_then(Value::as_str);
    let outcome = (|| {
        Some(Outcome {
            id: text("finalization_id")?.parse().ok()?,
            run: last.run.clone(),
            status: RunStatus::from_name(text("effective_status")?)?,
            finalized_at: read_time(text("finalized_at")?)?,
        })
    })();
    let outcome = outcome.ok_or_else(|| wrong("finalization record is invalid"))?;
    // Newer kinds of results would say something else about themselves.
    if last.occurred_at != outcome.finalized_at || last.payload != payload(&outcome, last) {
        return Err(wrong("RUN_COMPLETED does not match normalized outcome"));
    }
    Ok(outcome)
}

/// What the last event and the head of every document say about the result.
fn payload(outcome: &Outcome, last: &Event) -> Map<String, Value> {
    let finalized_at = &last.payload["finalized_at"];
    let roots = json!({
        "run_id": outcome.run.as_str(),
        "finalization_id": outcome.id.as_str(),
        "revision": 1,
        "evidence_revision": 1,
        "effective_status": outcome.status.name(),
        "status_policy_version": STATUS_RULES,
        "finalized_at": finalized_at,
    });
    let Value::Object(mut roots) = roots else {
        return Map::new();
    };
    let mut whole = roots.clone();
    for (name, value) in [
        ("supersedes_finalization_id", Value::Null),
        ("correction_ids", json!([])),
        ("verification", Value::Null),
        ("authorization", Value::Null),
    ] {
        whole.insert(name.to_owned(), value);
    }
    roots.insert("finalization".to_owned(), whole.into());
    roots
}

/// The three documents that belong to this evidence, as they are on disk.
struct Documents {
    manifest: Vec<u8>,
    package: Vec<u8>,
    binding: Vec<u8>,
}

impl Documents {
    fn new(events: &[Event], outcome: &Outcome, evidence: &[u8], kept: &[Value]) -> Self {
        let last = &events[events.len() - 1];
        let head = payload(outcome, last);
        let with_head = |rest: Value| {
            let mut document = head.clone();
            document.insert("ates_version".to_owned(), ATES_VERSION.into());
            if let Value::Object(rest) = rest {
                document.extend(rest);
            }
            canonical_line(&document.into())
        };
        let evidence_digest = sha256(evidence);
        let manifest = with_head(json!({
            "manifest_version": "ates-manifest-v1",
            "evidence": {
                "path": EVIDENCE,
                "size_bytes": evidence.len(),
                "sha256": evidence_digest,
                "event_count": events.len(),
                "final_sequence": last.sequence,
                "final_event_id": last.id.as_str(),
                "final_event_type": last.kind.name(),
            },
            "artifacts": kept,
        }));
        let package = with_head(json!({
            "package_manifest_version": "ates-package-manifest-v1",
            "members": [
                { "path": EVIDENCE, "size_bytes": evidence.len(), "sha256": evidence_digest },
                { "path": MANIFEST, "size_bytes": manifest.len(), "sha256": sha256(&manifest) },
            ],
            "artifact_members": kept,
        }));
        let binding = with_head(json!({
            "binding_version": "ates-finalization-binding-v1",
            "completion_event": { "event_id": last.id.as_str(), "sequence": last.sequence },
            "manifests": {
                "evidence": { "path": MANIFEST, "sha256": sha256(&manifest) },
                "package": { "path": PACKAGE, "sha256": sha256(&package) },
            },
            "trust_state": "bound_verified",
        }));
        Self {
            manifest,
            package,
            binding,
        }
    }
}

/// The files that the run kept, such as pictures, as the manifests list them. Each has to be
/// the one that was kept.
fn kept_files(run_dir: &Path, events: &[Event]) -> Result<Vec<Value>, EvidenceError> {
    let is_kept = |event: &&Event| {
        let kinds = [EventKind::CheckpointCaptured, EventKind::ArtifactCollected];
        kinds.contains(&event.kind)
    };
    let collected = events.iter().filter(is_kept);
    collected
        .map(|event| {
            let record = kept_file(event.payload.get("artifact")).ok_or_else(|| {
                EvidenceError::not_genuine("retained artifact metadata is invalid")
            })?;
            check_kept_file(run_dir, &record)?;
            Ok(record)
        })
        .collect()
}

/// What an event says about a file, with every part that it can have.
fn kept_file(artifact: Option<&Value>) -> Option<Value> {
    let with = |source: &Value, names: &[&str]| -> Map<String, Value> {
        let value = |name: &&str| ((*name).to_owned(), source[*name].clone());
        names.iter().map(value).collect()
    };
    let artifact = artifact?;
    let mut record = with(
        artifact,
        &[
            "artifact_id",
            "kind",
            "path",
            "sensitivity",
            "capture_policy",
            "size_bytes",
            "protection_state",
            "protected_ref",
            "access_policy",
            "retention_policy",
            "authorization_ref",
        ],
    );
    let digest = with(
        &artifact["content_digest"],
        &[
            "method",
            "value",
            "canonicalization_profile",
            "verification_ref",
        ],
    );
    record.insert("content_digest".to_owned(), digest.into());
    Some(record.into())
}

fn check_kept_file(run_dir: &Path, record: &Value) -> Result<(), EvidenceError> {
    const FILE: &str = "a kept file";
    let wrong = |what: &str| EvidenceError::not_genuine(what);
    let unreadable = |error| EvidenceError::unreadable(FILE, error);
    let path = record["path"].as_str().filter(|path| is_kept_path(path));
    let path = path.ok_or_else(|| wrong("artifact path is invalid"))?;
    let (size, digest) = digest_of(run_dir, path).map_err(unreadable)?;
    if record["size_bytes"] != size {
        return Err(wrong(
            "retained artifact size does not match canonical evidence",
        ));
    }
    let expected = &record["content_digest"]["value"];
    let expected = expected.as_str().unwrap_or_default();
    if record["protection_state"] != "protected_ref" {
        if expected == format!("sha256:{}", hex(digest.as_ref())) {
            return Ok(());
        }
        return Err(wrong(
            "retained artifact SHA-256 does not match canonical evidence",
        ));
    }
    let key = read_file(&run_dir.join(".ates-artifact-hmac-key"), 32).map_err(unreadable)?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, &key);
    let found = format!("hmac:{}", hex(hmac::sign(&key, digest.as_ref()).as_ref()));
    constant_time::verify_slices_are_equal(expected.as_bytes(), found.as_bytes())
        .map_err(|_| wrong("protected artifact HMAC does not match retained bytes"))
}

/// Size and digest of a file below the folder of the run. Links are refused on the way.
fn digest_of(run_dir: &Path, path: &str) -> io::Result<(u64, Digest)> {
    let mut place = run_dir.to_owned();
    for part in path.split('/') {
        place.push(part);
        paths::refuse_link(&place)?;
    }
    let mut file = paths::open_own_file(&place, OpenOptions::new().read(true))?;
    let mut context = Context::new(&SHA256);
    let mut size = 0;
    let mut part = vec![0; 64 * 1024];
    loop {
        let length = file.read(&mut part)?;
        if length == 0 {
            return Ok((size, context.finish()));
        }
        context.update(&part[..length]);
        size += length as u64;
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use aws_lc_rs::digest::{SHA256, digest};
    use aws_lc_rs::hmac;
    use serde_json::{Value, json};

    use super::{BINDING, Documents, MANIFEST, PACKAGE, hex, kept_files, outcome, payload, verify};
    use crate::event::read_time;
    use crate::json::canonical;
    use crate::{ATES_VERSION, Event, Outcome, RunStatus, json};

    const KEY: [u8; 32] = [7; 32];
    const PICTURES: [&str; 3] = ["seen.png", "found.png", "files/log.txt"];

    /// A run with two pictures and a file, which ended with this status.
    fn seal(folder: &Path, status: RunStatus) -> PathBuf {
        let dir = folder.join("RUN-1");
        fs::create_dir_all(dir.join("artifacts/files")).unwrap();
        fs::create_dir(dir.join("manifests")).unwrap();
        fs::write(dir.join(".ates-artifact-hmac-key"), KEY).unwrap();

        let runs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/histories");
        let runs = json::read(&fs::read(runs.join("runs.json")).unwrap()).unwrap();
        let mut events = runs["script"].as_array().unwrap().clone();
        let at = "2026-01-01T00:01:00+00:00";
        events.push(json!(["RUN_COMPLETED", { "finalized_at": at }]));
        let mut evidence = Vec::new();
        let mut read = Vec::new();
        for (index, event) in events.iter_mut().enumerate() {
            if let Some(artifact) = event[1].get_mut("artifact") {
                keep(&dir, artifact);
            }
            let line = |payload: &Value| {
                json!({
                    "ates_version": ATES_VERSION,
                    "run_id": "RUN-1",
                    "event_id": format!("EVT-{}", index + 1),
                    "sequence": index + 1,
                    "event_type": event[0],
                    "occurred_at": at,
                    "payload": payload,
                })
            };
            let mut line = {
                let first = Event::read(&canonical(&line(&event[1]))).unwrap();
                let result = Outcome {
                    id: "FINAL-1".parse().unwrap(),
                    run: first.run.clone(),
                    status,
                    finalized_at: read_time(at).unwrap(),
                };
                match event[0].as_str() {
                    Some("RUN_COMPLETED") => canonical(&line(&payload(&result, &first).into())),
                    _ => canonical(&line(&event[1])),
                }
            };
            read.push(Event::read(&line).unwrap());
            line.push(b'\n');
            evidence.extend(line);
        }
        let kept = kept_files(&dir, &read).unwrap();
        let documents = Documents::new(&read, &outcome(&read).unwrap(), &evidence, &kept);
        for (name, bytes) in [
            ("evidence.jsonl", &evidence),
            (MANIFEST, &documents.manifest),
            (PACKAGE, &documents.package),
            (BINDING, &documents.binding),
        ] {
            fs::write(dir.join(name), bytes).unwrap();
        }
        dir
    }

    /// Write a file that an event names, and give the event its digest.
    fn keep(dir: &Path, artifact: &mut Value) {
        let path = artifact["path"].as_str().unwrap().to_owned();
        fs::write(dir.join(&path), &path).unwrap();
        let found = digest(&SHA256, path.as_bytes());
        artifact["size_bytes"] = path.len().into();
        artifact["content_digest"]["value"] = if artifact["protection_state"] == "protected_ref" {
            let key = hmac::Key::new(hmac::HMAC_SHA256, &KEY);
            format!("hmac:{}", hex(hmac::sign(&key, found.as_ref()).as_ref())).into()
        } else {
            format!("sha256:{}", hex(found.as_ref())).into()
        };
    }

    #[test]
    fn pictures_and_files_belong_to_the_run() {
        let folder = tempfile::tempdir().unwrap();
        let dir = seal(folder.path(), RunStatus::Passed);
        let sealed = verify(&dir).unwrap();
        assert_eq!(sealed.outcome.status, RunStatus::Passed);
        for name in PICTURES {
            let path = dir.join("artifacts").join(name);
            let before = fs::read(&path).unwrap();
            let mut other = before.clone();
            other[0] ^= 1;
            fs::write(&path, other).unwrap();
            assert!(verify(&dir).is_err(), "{name}");
            fs::remove_file(&path).unwrap();
            assert!(verify(&dir).is_err(), "{name}");
            fs::write(&path, before).unwrap();
        }
        assert!(verify(&dir).is_ok());
    }

    #[test]
    fn a_result_has_to_follow_from_the_events() {
        let folder = tempfile::tempdir().unwrap();
        let dir = seal(folder.path(), RunStatus::Failed);
        let error = verify(&dir).unwrap_err().to_string();
        assert!(error.contains("canonical derivation"), "{error}");
    }
}
