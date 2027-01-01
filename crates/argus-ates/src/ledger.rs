//! What happened to a run after its end: who looked at its result, and who approved it.
//!
//! Both lists stand beside the sealed evidence and change none of it. In `audit.jsonl` each
//! line names the digest of the one before, so a line that was changed or taken out shows.
//! Argus writes one line there, when the run ends. `approvals.jsonl` is for people.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

use jiff::Timestamp;
use serde_json::{Map, Value, json};

use crate::event::write_time;
use crate::ids;
use crate::records::{Evidence, is_code, is_word};
use crate::sealed::{LARGEST_DOCUMENT, read_file, sha256};
use crate::writer::open_private;
use crate::{EvidenceError, Outcome, RunId, RunStatus, json};

pub(crate) const APPROVALS: &str = "approvals.jsonl";
pub(crate) const AUDIT: &str = "audit.jsonl";

const AUDIT_VERSION: &str = "ates-audit-ledger-v1";
const APPROVAL_VERSION: &str = "ates-approval-ledger-v1";
/// Who writes the line at the end of a run.
const FINALIZER: &str = "argus.finalizer";

/// An approval that can't count, because nobody vouches for who gave it, or because it is not
/// right.
#[derive(Debug)]
pub(crate) struct Approval {
    pub(crate) record: Value,
    /// It has the right form and belongs to this result.
    pub(crate) is_valid: bool,
    /// What speaks against it.
    pub(crate) reason: Option<String>,
}

fn wrong(what: impl Into<String>) -> EvidenceError {
    EvidenceError::not_genuine(what)
}

/// The lines of a list. A list that isn't there has none.
fn records(folder: &Path, name: &'static str) -> Result<Vec<Value>, EvidenceError> {
    let bytes = match read_file(&folder.join(name), LARGEST_DOCUMENT) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(EvidenceError::unreadable(name, error)),
    };
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        return Err(wrong(format!("{name} has an unterminated trailing record")));
    }
    let mut records = Vec::new();
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let index = index + 1;
        if line == b"\n" {
            return Err(wrong(format!(
                "{name} contains a blank record at line {index}"
            )));
        }
        let line = &line[..line.len() - 1];
        let label = format!("{name} line {index}");
        let value = json::read(line).ok_or_else(|| wrong(format!("{label} is not strict JSON")))?;
        if json::object(&value).is_none() {
            return Err(wrong(format!("{label} must be a JSON object")));
        }
        if json::canonical(&value) != line {
            let what = "is not in canonical persisted representation";
            return Err(wrong(format!("{label} {what}")));
        }
        records.push(value);
    }
    Ok(records)
}

fn text<'a>(record: &'a Value, name: &str) -> Option<&'a str> {
    let text = record.get(name)?.as_str()?;
    (!text.trim().is_empty()).then_some(text)
}

/// Why this is no time with a time zone, if it is none.
fn time_problem(record: &Value) -> Option<&'static str> {
    let Some(time) = text(record, "occurred_at") else {
        return Some("has invalid occurred_at");
    };
    if time.parse::<Timestamp>().is_ok() {
        return None;
    }
    let is_local = time.parse::<jiff::civil::DateTime>().is_ok();
    Some(if is_local {
        "occurred_at must be timezone-aware"
    } else {
        "has invalid occurred_at"
    })
}

/// Everything in `audit.jsonl`, if the lines belong together.
pub(crate) fn audit(folder: &Path) -> Result<Vec<Value>, EvidenceError> {
    const FIELDS: [&str; 8] = [
        "actor",
        "audit_id",
        "dedupe_key",
        "details",
        "event_type",
        "ledger_version",
        "occurred_at",
        "previous_record_digest",
    ];
    let records = records(folder, AUDIT)?;
    let mut previous = Value::Null;
    let (mut ids, mut keys) = (HashSet::new(), HashSet::new());
    for (index, record) in records.iter().enumerate() {
        let wrong = |what: &str| Err(wrong(format!("audit record {} {what}", index + 1)));
        let fields = record.as_object().into_iter().flat_map(Map::keys);
        let fields: Vec<&str> = fields.map(String::as_str).collect();
        let missing = FIELDS.into_iter().filter(|name| !fields.contains(name));
        let missing: Vec<&str> = missing.collect();
        let mut more: Vec<&str> = fields.into_iter().filter(|n| !FIELDS.contains(n)).collect();
        more.sort_unstable();
        if !missing.is_empty() || !more.is_empty() {
            let named = |label: &str, names: &[&str]| {
                (!names.is_empty()).then(|| format!("{label}={}", names.join(",")))
            };
            let details = [named("missing", &missing), named("unexpected", &more)];
            let details: Vec<String> = details.into_iter().flatten().collect();
            return wrong(&format!(
                "does not match the canonical field set ({})",
                details.join("; ")
            ));
        }
        if record["ledger_version"] != AUDIT_VERSION {
            return wrong("has unsupported ledger version");
        }
        let id = record["audit_id"].as_str();
        if !id.is_some_and(|id| is_numbered(id, "AUDIT-") && ids.insert(id)) {
            return wrong("has invalid/duplicate audit_id");
        }
        for name in ["event_type", "actor"] {
            if text(record, name).is_none() {
                return wrong(&format!("has invalid {name}"));
            }
        }
        if let Some(problem) = time_problem(record) {
            return wrong(problem);
        }
        if json::object(&record["details"]).is_none() {
            return wrong("has invalid details");
        }
        let key = &record["dedupe_key"];
        if !key.is_null() && text(record, "dedupe_key").is_none() {
            return wrong("has invalid dedupe_key");
        }
        if record["previous_record_digest"] != previous {
            return wrong("breaks the append hash chain");
        }
        if let Some(key) = key.as_str()
            && !keys.insert(key)
        {
            return wrong("has duplicate dedupe_key");
        }
        previous = sha256(&json::canonical(record)).into();
    }
    for (index, record) in records.iter().enumerate() {
        let wrong = |what: &str| Err(wrong(format!("audit record {} {what}", index + 1)));
        if let Some(problem) = name_problem(record) {
            return wrong(&format!("has unsafe structural identifiers: {problem}"));
        }
        match details_problem(record) {
            Err(problem) => return wrong(&format!("has unsafe details: {problem}")),
            Ok(false) => return wrong("contains unclassified free-form detail text"),
            Ok(true) => {}
        }
    }
    Ok(records)
}

/// Whether a text has only such signs and isn't too long.
fn is_made_of(text: &str, first: fn(&u8) -> bool, more: &[u8], longest: usize) -> bool {
    let bytes = text.as_bytes();
    bytes.first().is_some_and(first)
        && bytes.len() <= longest
        && bytes.iter().all(|byte| first(byte) || more.contains(byte))
}

fn is_lowercase_or_digit(byte: &u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit()
}

fn is_actor(text: Option<&str>) -> bool {
    text.is_some_and(|text| is_made_of(text, u8::is_ascii_alphanumeric, b"._@:+-", 128))
}

fn is_approval(text: Option<&str>) -> bool {
    text.is_some_and(|text| is_numbered(text, "APPROVAL-") || is_numbered(text, "APR-"))
}

/// Names in the list are for programs, so a text of an application can't get there.
fn name_problem(record: &Value) -> Option<&'static str> {
    let kind = record["event_type"].as_str().unwrap_or_default();
    let is_part = |part: &str| {
        part.starts_with(|ch: char| ch.is_ascii_lowercase())
            && is_made_of(part, is_lowercase_or_digit, b"_-", 32)
    };
    if kind.split('.').count() > 4 || !kind.split('.').all(is_part) {
        return Some("audit event_type must be a bounded machine-safe identifier");
    }
    if !is_actor(record["actor"].as_str()) {
        return Some("audit actor must be a bounded machine-safe principal identifier");
    }
    let key = record["dedupe_key"].as_str()?;
    if let Some(id) = key.strip_prefix("approval:") {
        (!is_approval(Some(id))).then_some("approval audit dedupe_key is invalid")
    } else if let Some(id) = key.strip_prefix("finalization:") {
        (!is_numbered(id, "FINAL-")).then_some("finalization audit dedupe_key is invalid")
    } else {
        let is_right = is_made_of(key, is_lowercase_or_digit, b"._:-", 128);
        (!is_right).then_some("audit dedupe_key must be a bounded machine-safe identifier")
    }
}

/// What is wrong with the details of a line. `false` if they have a text that nobody
/// classified.
fn details_problem(record: &Value) -> Result<bool, String> {
    let details = &record["details"];
    let names: HashSet<&str> = json::object(details)
        .into_iter()
        .flat_map(Map::keys)
        .map(String::as_str)
        .collect();
    let is_digest = |value: &Value| value.as_str().is_some_and(is_sha256);
    let kind = record["event_type"].as_str().unwrap_or_default();
    let problem = match kind {
        "approval.changed" => {
            let after = &details["supersedes_approval_id"];
            [
                (
                    names
                        == HashSet::from([
                            "approval_id",
                            "approval_record_digest",
                            "action",
                            "supersedes_approval_id",
                            "verification_status",
                        ]),
                    "audit details have unexpected fields",
                ),
                (
                    is_approval(details["approval_id"].as_str()),
                    "approval_id is invalid",
                ),
                (
                    is_digest(&details["approval_record_digest"]),
                    "approval_record_digest is invalid",
                ),
                (
                    after.is_null() || is_approval(after.as_str()),
                    "supersedes_approval_id is invalid",
                ),
                (
                    matches!(
                        details["action"].as_str(),
                        Some("approved" | "rejected" | "revoked")
                    ),
                    "action is invalid",
                ),
                (
                    matches!(
                        details["verification_status"].as_str(),
                        Some("verified" | "unverified" | "invalid")
                    ),
                    "verification_status is invalid",
                ),
            ]
            .into_iter()
            .find(|(is_right, _)| !is_right)
        }
        "finalization.bound" => {
            let is_number = |name: &str| details[name].as_u64().is_some_and(|number| number > 0);
            let run = details["run_id"].as_str();
            let id = details["finalization_id"].as_str();
            let status = details["effective_status"].as_str();
            [
                (
                    names
                        == HashSet::from([
                            "run_id",
                            "finalization_id",
                            "revision",
                            "evidence_revision",
                            "effective_status",
                            "manifest_digest",
                        ]),
                    "audit details have unexpected fields",
                ),
                (
                    run.is_some_and(|run| run.parse::<RunId>().is_ok()),
                    "run_id is invalid",
                ),
                (
                    id.is_some_and(|id| is_numbered(id, "FINAL-")),
                    "finalization_id is invalid",
                ),
                (is_number("revision"), "revision is invalid"),
                (
                    is_number("evidence_revision"),
                    "evidence_revision is invalid",
                ),
                (
                    status.and_then(RunStatus::from_name).is_some(),
                    "effective_status is invalid",
                ),
                (
                    is_digest(&details["manifest_digest"]),
                    "manifest_digest is invalid",
                ),
            ]
            .into_iter()
            .find(|(is_right, _)| !is_right)
        }
        _ => {
            let mut is_classified = true;
            for (name, value) in json::object(details).into_iter().flatten() {
                if !is_word(name, 64) {
                    return Err("audit details contain an unsafe structural key".to_owned());
                }
                is_classified &= is_classified_value(value, &format!("audit detail {name}"))?;
            }
            return Ok(is_classified);
        }
    };
    problem.map_or(Ok(true), |(_, problem)| Err(format!("{kind} {problem}")))
}

fn is_sha256(text: &str) -> bool {
    let digits = text.strip_prefix("sha256:").unwrap_or_default();
    digits.len() == 64
        && digits
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether a value holds no text that could be private. A text has to say what it is.
fn is_classified_value(value: &Value, label: &str) -> Result<bool, String> {
    const PARTS: [&str; 5] = [
        "disposition",
        "value",
        "reason",
        "secret_refs",
        "protected_ref",
    ];
    match value {
        Value::String(_) => Ok(false),
        Value::Array(items) => {
            let mut is_classified = true;
            for (index, item) in items.iter().enumerate() {
                is_classified &= is_classified_value(item, &format!("{label}[{index}]"))?;
            }
            Ok(is_classified)
        }
        // A large integer looks like one.
        Value::Object(_) if json::object(value).is_none() => Ok(true),
        Value::Object(parts) if parts.contains_key("disposition") => {
            if parts.keys().any(|name| !PARTS.contains(&name.as_str())) {
                return Err(format!("{label} contains unexpected evidence fields"));
            }
            if parts
                .get("secret_refs")
                .is_some_and(|refs| !refs.is_array())
            {
                return Err(format!("{label} secret_refs are malformed"));
            }
            if Evidence::read(parts).is_none() {
                return Err(format!("{label} is invalid privacy-classified evidence"));
            }
            Ok(parts.len() == PARTS.len())
        }
        Value::Object(parts) => {
            let mut is_classified = true;
            for (name, part) in parts {
                if !is_word(name, 64) {
                    return Err(format!("{label} contains an unsafe structural key"));
                }
                is_classified &= is_classified_value(part, &format!("{label}.{name}"))?;
            }
            Ok(is_classified)
        }
        _ => Ok(true),
    }
}

fn is_numbered(text: &str, prefix: &str) -> bool {
    let digits = text.strip_prefix(prefix).unwrap_or_default();
    let is_digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    digits.len() == 32 && digits.bytes().all(is_digit)
}

/// What `approvals.jsonl` holds. Nothing in it counts here, because a report is made without
/// knowing whom to trust.
pub(crate) fn approvals(
    folder: &Path,
    outcome: &Outcome,
    manifest_digest: &str,
) -> Result<Vec<Approval>, EvidenceError> {
    let records = records(folder, APPROVALS)?;
    audit(folder)?;
    let mut seen = HashSet::new();
    let mut approvals = Vec::new();
    for record in records {
        let problem = approval_problem(&record, outcome, manifest_digest, &mut seen);
        let (is_valid, reason) = match problem {
            Some(problem) => (false, Some(problem)),
            None => match authentication_problem(&record["authentication"]) {
                Err(problem) => (false, Some(problem)),
                Ok(reason) => (true, reason),
            },
        };
        approvals.push(Approval {
            record,
            is_valid,
            reason: reason.map(str::to_owned),
        });
    }
    Ok(approvals)
}

/// What is wrong with the form of an approval. One without a problem goes into `seen`.
fn approval_problem(
    record: &Value,
    outcome: &Outcome,
    manifest_digest: &str,
    seen: &mut HashSet<String>,
) -> Option<&'static str> {
    const FIELDS: [&str; 16] = [
        "ledger_version",
        "approval_id",
        "run_id",
        "finalization_id",
        "evidence_revision",
        "manifest_revision",
        "manifest_digest",
        "role",
        "actor",
        "action",
        "occurred_at",
        "reason",
        "supersedes_approval_id",
        "authentication",
        "request_id",
        "request_generation_after_approval_id",
    ];
    let only = |value: &Value, known: &[&str]| {
        let names = json::object(value).into_iter().flat_map(Map::keys);
        names.into_iter().all(|name| known.contains(&name.as_str()))
    };
    let get = |name: &str| record.get(name).filter(|value| !value.is_null());
    if !get("role").and_then(Value::as_str).is_some_and(is_code) {
        return Some("approval role must be a bounded machine-safe identifier");
    }
    let key = record["authentication"]
        .get("key_id")
        .filter(|key| !key.is_null());
    if key.is_some_and(|key| !key.as_str().is_some_and(is_code)) {
        return Some("approval key_id must be a bounded machine-safe identifier");
    }
    if !is_actor(get("actor").and_then(Value::as_str)) {
        return Some("approval actor must be a bounded machine-safe principal identifier");
    }
    if !only(record, &FIELDS) {
        return Some("approval record contains unexpected fields");
    }
    let authentication = get("authentication").filter(|value| json::object(value).is_some());
    let Some(authentication) = authentication else {
        return Some("authentication metadata is malformed");
    };
    if !only(authentication, &["status", "method", "key_id", "signature"]) {
        return Some("authentication metadata contains unexpected fields");
    }
    if let Some(reason) = get("reason") {
        let Some(parts) = json::object(reason) else {
            return Some("approval reason must be privacy-classified evidence");
        };
        if !only(reason, &Evidence::FIELDS) {
            return Some("approval reason contains unexpected fields");
        }
        if parts
            .get("secret_refs")
            .is_some_and(|refs| !refs.is_array())
        {
            return Some("approval reason secret_refs are malformed");
        }
        if Evidence::read(parts).is_none() {
            return Some("approval reason is invalid");
        }
    }
    if let Some(request) = get("request_id") {
        let digits = request.as_str().and_then(|id| id.strip_prefix("APRREQ-"));
        let is_digest = |digits: &str| {
            digits.len() == 64 && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
        };
        if !digits.is_some_and(is_digest) {
            return Some("approval request_id is invalid");
        }
    }
    if let Some(after) = get("request_generation_after_approval_id") {
        let after = after.as_str().filter(|id| is_numbered(id, "APPROVAL-"));
        let Some(after) = after else {
            return Some("approval request generation anchor is invalid");
        };
        if !seen.contains(after) {
            return Some("approval request generation anchor is not historical");
        }
    }
    let supersedes = get("supersedes_approval_id");
    if record["action"] == "revoked" && supersedes.is_none() {
        return Some("approval revocation must identify the record being revoked");
    }
    if record["ledger_version"] != APPROVAL_VERSION {
        return Some("unsupported approval ledger version");
    }
    let id = record["approval_id"].as_str();
    let Some(id) = id.filter(|id| is_numbered(id, "APPROVAL-")) else {
        return Some("approval_id is invalid");
    };
    if seen.contains(id) {
        return Some("approval_id is duplicated");
    }
    if record["run_id"] != outcome.run.as_str() {
        return Some("approval is bound to another run");
    }
    if record["finalization_id"] != outcome.id.as_str() {
        return Some("approval is bound to another finalization");
    }
    if record["evidence_revision"].as_u64() != Some(1) {
        return Some("approval evidence revision is stale");
    }
    if record["manifest_revision"].as_u64() != Some(1)
        || record["manifest_digest"] != manifest_digest
    {
        return Some("approval manifest binding is stale or invalid");
    }
    if !matches!(
        record["action"].as_str(),
        Some("approved" | "rejected" | "revoked")
    ) {
        return Some("approval action is invalid");
    }
    match time_problem(record) {
        Some("has invalid occurred_at") => return Some("approval occurred_at is invalid"),
        Some(_) => return Some("approval occurred_at must be timezone-aware"),
        None => {}
    }
    if let Some(supersedes) = supersedes
        && !supersedes.as_str().is_some_and(|id| seen.contains(id))
    {
        return Some("approval supersession target is invalid or not historical");
    }
    seen.insert(id.to_owned());
    None
}

/// Why it is not known who gave an approval. An error if what it says about that is wrong.
fn authentication_problem(authentication: &Value) -> Result<Option<&'static str>, &'static str> {
    let [status, method, key, signature] =
        ["status", "method", "key_id", "signature"].map(|name| &authentication[name]);
    if *status == "unverified" {
        if method.is_null() && key.is_null() && signature.is_null() {
            return Ok(None);
        }
        return Err("unverified record carries authentication material");
    }
    if *status != "verified" || *method != "hmac-sha256" {
        return Err("unsupported approval authentication state");
    }
    if !key.as_str().is_some_and(|key| !key.is_empty()) || !signature.is_string() {
        return Err("authenticated approval is missing key/signature metadata");
    }
    Ok(Some("trusted reviewer credential was not supplied"))
}

/// Write down that a run ended, once. The caller has the locks of the run.
pub(crate) fn add_result(
    folder: &Path,
    outcome: &Outcome,
    manifest_digest: &str,
) -> Result<(), EvidenceError> {
    open(folder, APPROVALS)?;
    let mut file = open(folder, AUDIT)?;
    let records = audit(folder)?;
    let key = format!("finalization:{}", outcome.id.as_str());
    let (kind, details) = (
        "finalization.bound",
        json!({
            "run_id": outcome.run.as_str(),
            "finalization_id": outcome.id.as_str(),
            "revision": 1,
            "evidence_revision": 1,
            "effective_status": outcome.status.name(),
            "manifest_digest": manifest_digest,
        }),
    );
    let time = write_time(outcome.finalized_at);
    if let Some(record) = records.iter().find(|record| record["dedupe_key"] == *key) {
        let is_same = record["event_type"] == kind
            && record["actor"] == FINALIZER
            && record["details"] == details
            && record["occurred_at"] == *time;
        return if is_same {
            Ok(())
        } else {
            Err(wrong("audit.jsonl has another result for this run"))
        };
    }
    let previous = records.last().map(|last| sha256(&json::canonical(last)));
    let mut line = json::canonical(&json!({
        "ledger_version": AUDIT_VERSION,
        "audit_id": ids::random("AUDIT")?,
        "event_type": kind,
        "actor": FINALIZER,
        "occurred_at": time,
        "previous_record_digest": previous,
        "dedupe_key": key,
        "details": details,
    }));
    line.push(b'\n');
    file.seek(SeekFrom::End(0))
        .and_then(|_| file.write_all(&line))
        .and_then(|()| file.sync_all())
        .map_err(|error| EvidenceError::unwritable(AUDIT, error))
}

/// Open a list for writing. A last line that was never finished goes away.
fn open(folder: &Path, name: &'static str) -> Result<File, EvidenceError> {
    let unfinished = || {
        let file = open_private(&folder.join(name))?;
        let mut bytes = Vec::new();
        (&file).take(LARGEST_DOCUMENT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LARGEST_DOCUMENT {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "it is too large",
            ));
        }
        if bytes.last().is_some_and(|last| *last != b'\n') {
            let end = bytes.iter().rposition(|byte| *byte == b'\n');
            file.set_len(end.map_or(0, |end| end as u64 + 1))?;
            file.sync_all()?;
        }
        Ok(file)
    };
    unfinished().map_err(|error| EvidenceError::unwritable(name, error))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use serde_json::Value;

    use super::{AUDIT, audit};
    use crate::json;

    /// Lists with one thing wrong, and what the Python version says about them
    /// (`scripts/golden/export_reports.py`).
    #[test]
    fn a_list_is_checked_as_in_python() {
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/reports");
        let cases = json::read(&fs::read(golden.join("audits.json")).unwrap()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let mut wrong = Vec::new();
        for case in cases.as_array().unwrap() {
            fs::write(folder.path().join(AUDIT), case[0].as_str().unwrap()).unwrap();
            let found = audit(folder.path());
            let found = found.map_or_else(|error| error.to_string().into(), |_| Value::Null);
            if found != case[1] {
                wrong.push(format!(
                    "{}\n  here:   {found}\n  Python: {}",
                    case[0], case[1]
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
