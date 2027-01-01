//! The evidence of a run that makes the image of a Capsule.
//!
//! Such a run tests nothing. It goes through a few stages, and one of them says which image
//! came out.

use crate::records::{Attempt, AttemptStatus, Observation, Step, is_digest};
use crate::{Event, EventKind, EvidenceError};

const STAGES: [&str; 6] = [
    "media_verified",
    "provider_selected",
    "installation",
    "baseline_validated",
    "image_hashed",
    "publication",
];

/// The stage that says which image came out.
const HASHED: usize = 4;

fn wrong<T>(what: &str) -> Result<T, EvidenceError> {
    Err(EvidenceError::not_genuine(what))
}

pub(crate) struct ImageBuild<'a> {
    /// The names of the stages.
    steps: Vec<&'a str>,
    /// How many of them are over.
    over: usize,
    /// Whether all of these went well.
    passed: bool,
    has_digest: bool,
}

impl<'a> ImageBuild<'a> {
    pub(crate) fn new(steps: &[Step<'a>]) -> Result<Self, EvidenceError> {
        let is_stage = |(step, stage): (&Step<'_>, &str)| {
            let instruction = step.instruction.as_ref();
            step.kind == stage && instruction.is_some_and(|it| it.is_text(stage))
        };
        if steps.len() != STAGES.len() || !steps.iter().zip(STAGES).all(is_stage) {
            return wrong("provisioning stage declaration is invalid");
        }
        Ok(Self {
            steps: steps.iter().map(|step| step.id).collect(),
            over: 0,
            passed: true,
            has_digest: false,
        })
    }

    /// Look at an event. Whether it is possible at its place is checked for every run.
    pub(crate) fn add(&mut self, event: &Event) -> Result<(), EvidenceError> {
        match event.kind {
            EventKind::StepAttemptStarted => {
                let attempt = Attempt::read(&event.payload)?;
                let is_next = self.steps.get(self.over) == Some(&attempt.step);
                if !is_next || attempt.number != 1 || !self.passed {
                    return wrong("provisioning stages are out of order");
                }
            }
            EventKind::StepAttemptCompleted => {
                let passed = Attempt::read(&event.payload)?.status == AttemptStatus::Passed;
                if self.over == HASHED && passed && !self.has_digest {
                    return wrong("passed image hash stage has no digest evidence");
                }
                self.over += 1;
                self.passed &= passed;
            }
            EventKind::ObservationCaptured => {
                let observation = Observation::read(&event.payload)?;
                let digest = match &observation.facts[..] {
                    [("image_sha256", digest)] => digest.safe().and_then(|it| it.as_str()),
                    _ => None,
                };
                let is_right = self.over == HASHED
                    && !self.has_digest
                    && observation.source == "provisioning"
                    && observation.policy == "ates-provisioning-v1"
                    && digest.is_some_and(is_digest);
                if !is_right {
                    return wrong("provisioning image hash observation is invalid");
                }
                self.has_digest = true;
            }
            EventKind::ActionProposed
            | EventKind::ActionPolicyValidated
            | EventKind::ActionDispatchCommitted
            | EventKind::ActionExecuted
            | EventKind::ActionOutcomeUnknown
            | EventKind::AssertionEvaluated
            | EventKind::FindingRecorded
            | EventKind::CheckpointCaptured
            | EventKind::ArtifactCollected
            | EventKind::ArtifactSuppressed
            | EventKind::FailureCapsuleRetained => {
                return wrong("provisioning run contains unsupported test evidence");
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn end(&self, as_passed: bool) -> Result<(), EvidenceError> {
        let is_whole = self.over == STAGES.len() && self.has_digest && self.passed;
        if as_passed && !is_whole {
            return wrong("passed provisioning run lacks required stages or image digest");
        }
        Ok(())
    }
}
