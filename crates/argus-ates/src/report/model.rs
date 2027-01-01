//! What a report says, as one document.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::Format;
use super::verdicts::Verdicts;
use crate::event::write_time;
use crate::ledger::{self, APPROVALS, AUDIT};
use crate::sealed::{LARGEST_DOCUMENT, MANIFEST, STATUS_RULES, read_file, sha256};
use crate::{Event, EventKind, EvidenceError, Sealed, json as form};

/// What a report says.
#[derive(Debug)]
pub(super) struct Model {
    pub(super) document: Map<String, Value>,
    /// Only the second format has them.
    pub(super) verdicts: Option<Verdicts>,
}

impl Model {
    pub(super) fn new(
        folder: &Path,
        sealed: &Sealed,
        format: Format,
    ) -> Result<Self, EvidenceError> {
        let Sealed { outcome, events } = sealed;
        let start = events
            .iter()
            .find(|event| event.kind == EventKind::RunStarted)
            .ok_or_else(|| EvidenceError::not_genuine("canonical evidence has no RUN_STARTED"))?;
        let run = start.payload.get("run").and_then(form::object);
        let run = run.cloned().unwrap_or_default();
        let steps = start.payload.get("steps").and_then(Value::as_array);
        let steps = steps.cloned().unwrap_or_default();
        let manifest = digest_of_manifest(folder)?;
        let lists = lists(folder)?;
        let events = Events::of(events);
        let mut document = json!({
            "detached_ledger_snapshot": lists,
            "report_version": format.version(),
            "renderer": {"id": format.renderer(), "active_artifact_links": false},
            "evidence_trust_state": "bound_verified",
            "report_trust_state": "unverified_derived",
            "source": {
                "detached_ledger_snapshot": lists,
                "run_id": outcome.run.as_str(),
                "finalization_id": outcome.id.as_str(),
                "evidence_revision": 1,
                "evidence_manifest_path": MANIFEST,
                "evidence_manifest_sha256": manifest,
            },
            "outcome": {
                "authorization": null,
                "correction_ids": [],
                "effective_status": outcome.status.name(),
                "evidence_revision": 1,
                "finalization_id": outcome.id.as_str(),
                "finalized_at": write_time(outcome.finalized_at),
                "revision": 1,
                "run_id": outcome.run.as_str(),
                "status_policy_version": STATUS_RULES,
                "supersedes_finalization_id": null,
                "verification": null,
            },
            "traceability": events.traces(&run, outcome.run.as_str()),
            "attempts": events.attempts,
            "assertions": events.checks,
            "observations": events.seen,
            "findings": events.findings,
            "artifacts": events.kept,
            "failures_and_ambiguities": events.problems(),
            "timeline": events.timeline,
            "approvals": approvals(folder, sealed, &manifest)?,
            "audit": audit(folder)?,
        });
        let verdicts = match format {
            Format::V1 => None,
            Format::V2 => Some(Verdicts::new(&run, &steps, &sealed.events)),
        };
        if let Some(verdicts) = &verdicts {
            document["step_verdicts"] = verdicts.document.clone();
        }
        document["run"] = run.into();
        document["steps"] = steps.into();
        Ok(Self {
            document: document.as_object().cloned().unwrap_or_default(),
            verdicts,
        })
    }
}

/// Digest of the manifest that seals the evidence.
pub(super) fn digest_of_manifest(folder: &Path) -> Result<String, EvidenceError> {
    let bytes = read_file(&folder.join(MANIFEST), LARGEST_DOCUMENT)
        .map_err(|error| EvidenceError::unreadable(MANIFEST, error))?;
    Ok(sha256(&bytes))
}

/// The two lists beside the evidence, as they are now.
pub(super) fn lists(folder: &Path) -> Result<Value, EvidenceError> {
    let list = |name: &'static str| {
        let bytes = match read_file(&folder.join(name), LARGEST_DOCUMENT) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(json!({
                    "path": name, "state": "absent", "size_bytes": 0, "sha256": null,
                }));
            }
            Err(error) => return Err(EvidenceError::unreadable(name, error)),
        };
        Ok(json!({
            "path": name, "state": "present", "size_bytes": bytes.len(), "sha256": sha256(&bytes),
        }))
    };
    Ok(json!({
        "snapshot_version": "ates-detached-ledger-snapshot-v1",
        "members": [list(APPROVALS)?, list(AUDIT)?],
        "freshness_note": "These entries identify the detached-ledger state used to render this \
            report. A member may be explicitly absent; present-member digests do not prove the \
            files are still current. Call verify_report_bundle().",
    }))
}

fn approvals(folder: &Path, sealed: &Sealed, manifest: &str) -> Result<Value, EvidenceError> {
    let records: Vec<Value> = match ledger::approvals(folder, &sealed.outcome, manifest) {
        Ok(approvals) => {
            let entry = |(index, approval): (usize, ledger::Approval)| {
                let mut entry = json!({
                    "ledger_index": index + 1,
                    "verification_status": if approval.is_valid { "unverified" } else { "invalid" },
                    "effective": false,
                    "verification_reason": approval.reason,
                });
                if approval.is_valid {
                    entry["record_state"] = "included".into();
                    entry["record"] = approval.record;
                } else {
                    let mut line = form::canonical(&approval.record);
                    line.push(b'\n');
                    entry["record_state"] = "omitted_invalid".into();
                    entry["record_digest"] = sha256(&line).into();
                }
                entry
            };
            approvals.into_iter().enumerate().map(entry).collect()
        }
        Err(EvidenceError::NotGenuine(why)) => vec![json!({
            "verification_status": "invalid", "effective": false, "verification_reason": why,
        })],
        Err(error) => return Err(error),
    };
    Ok(json!({"verified_effective_approval_count": 0, "records": records}))
}

fn audit(folder: &Path) -> Result<Value, EvidenceError> {
    let (state, records) = match ledger::audit(folder) {
        Ok(records) => ("locally_chain_verified".to_owned(), records),
        Err(EvidenceError::NotGenuine(why)) => (format!("invalid: {why}"), Vec::new()),
        Err(error) => return Err(error),
    };
    Ok(json!({
        "local_chain_state": state,
        "records": records,
        "trust_note": "The local chain is not an external tamper-evidence boundary.",
    }))
}

/// What happened, sorted by kind.
#[derive(Debug, Default)]
struct Events {
    attempts: Vec<Value>,
    checks: Vec<Value>,
    seen: Vec<Value>,
    findings: Vec<Value>,
    kept: Vec<Value>,
    timeline: Vec<Value>,
    problems: Vec<(u64, Value)>,
    /// How far each action got, and the event that says so. `None` once it is over.
    actions: Vec<(String, Option<&'static str>, u64)>,
}

impl Events {
    fn of(events: &[Event]) -> Self {
        let mut all = Self::default();
        for event in events {
            all.timeline.push(json!({
                "sequence": event.sequence,
                "event_id": event.id.as_str(),
                "event_type": event.kind.name(),
                "occurred_at": write_time(event.occurred_at),
            }));
            all.add(event);
        }
        all
    }

    fn add(&mut self, event: &Event) {
        let sequence = event.sequence;
        let get = |name: &str| event.payload.get(name).unwrap_or(&Value::Null);
        let record = |name: &str| {
            Some(get(name))
                .filter(|record| form::object(record).is_some())
                .cloned()
        };
        match event.kind {
            EventKind::StepAttemptCompleted => {
                if let Some(attempt) = record("attempt") {
                    if attempt["status"] != "passed" {
                        self.problem(sequence, "step_attempt", json!({"record": attempt}));
                    }
                    self.attempts.push(attempt);
                }
            }
            EventKind::AssertionEvaluated => {
                if let Some(check) = record("assertion") {
                    if !matches!(check["result"].as_str(), Some("passed" | "skipped")) {
                        self.problem(sequence, "assertion", json!({"record": check}));
                    }
                    self.checks.push(check);
                }
            }
            EventKind::ObservationCaptured => self.seen.extend(record("observation")),
            EventKind::FindingRecorded => self.findings.extend(record("finding")),
            EventKind::CheckpointCaptured | EventKind::ArtifactCollected => {
                if let Some(artifact) = record("artifact") {
                    let mut kept = json!({
                        "record": artifact,
                        "sequence": sequence,
                        "step_attempt_id": get("step_attempt_id"),
                    });
                    if event.kind == EventKind::CheckpointCaptured {
                        kept["context"] = get("context").clone();
                        kept["finding_id"] = get("finding_id").clone();
                    }
                    self.kept.push(kept);
                }
            }
            EventKind::ArtifactSuppressed => {
                let suppressed = json!({"suppressed": event.payload, "sequence": sequence});
                self.kept.push(suppressed);
            }
            EventKind::ActionProposed => self.action(record("action"), "proposed", sequence),
            EventKind::ActionPolicyValidated => {
                self.action(record("action"), "policy_validated", sequence);
            }
            EventKind::ActionDispatchCommitted => {
                self.action(record("action"), "dispatch_committed", sequence);
            }
            EventKind::ActionExecuted | EventKind::ActionOutcomeUnknown => {
                let id = get("action_id");
                if let Some(id) = id.as_str() {
                    self.step_of(id, None, sequence);
                }
                if event.kind == EventKind::ActionOutcomeUnknown {
                    self.problem(sequence, "action_outcome_unknown", json!({"action_id": id}));
                }
            }
            EventKind::RunMarkedIncomplete => {
                let (reason, found) = (get("reason"), get("execution_result"));
                if *reason != "runtime.finalization_pending" || *found != "pass" {
                    let mut problem = json!({"reason": reason});
                    if !found.is_null() {
                        problem["execution_result"] = found.clone();
                    }
                    self.problem(sequence, "run_incomplete", problem);
                }
            }
            _ => {}
        }
    }

    fn problem(&mut self, sequence: u64, kind: &str, mut problem: Value) {
        problem["type"] = kind.into();
        problem["sequence"] = sequence.into();
        self.problems.push((sequence, problem));
    }

    fn action(&mut self, action: Option<Value>, state: &'static str, sequence: u64) {
        if let Some(id) = action
            .as_ref()
            .and_then(|action| action["action_id"].as_str())
        {
            self.step_of(id, Some(state), sequence);
        }
    }

    fn step_of(&mut self, id: &str, state: Option<&'static str>, sequence: u64) {
        match self.actions.iter_mut().find(|action| action.0 == id) {
            Some(action) => (action.1, action.2) = (state, sequence),
            None => self.actions.push((id.to_owned(), state, sequence)),
        }
    }

    /// Everything that did not go well, in the order in which it happened.
    fn problems(&self) -> Vec<Value> {
        let mut problems = self.problems.clone();
        for (id, state, sequence) in &self.actions {
            if let Some(state) = state {
                let problem = json!({
                    "type": "action_lifecycle_incomplete",
                    "sequence": sequence,
                    "action_id": id,
                    "state": state,
                });
                problems.push((*sequence, problem));
            }
        }
        problems.sort_by_key(|(sequence, _)| *sequence);
        problems.into_iter().map(|(_, problem)| problem).collect()
    }

    /// Which check is about which requirement.
    fn traces(&self, run: &Map<String, Value>, run_id: &str) -> Vec<Value> {
        let test = run
            .get("source")
            .map_or(&Value::Null, |source| &source["test_case_id"]);
        let about = self.checks.iter().filter_map(|check| {
            let requirement = &check["requirement"];
            form::object(requirement).map(|_| {
                json!({
                    "requirement_identity": requirement,
                    "requirement_identity_digest": sha256(&form::canonical(requirement)),
                    "test_case_id": test,
                    "run_id": run_id,
                    "step_id": check["step_id"],
                    "step_attempt_id": check["step_attempt_id"],
                    "assertion_id": check["assertion_id"],
                    "observation_id": check["observation_id"],
                    "artifact_ids": [],
                    "artifact_binding_state": "unbound_no_explicit_assertion_relation",
                })
            })
        });
        about.collect()
    }
}
