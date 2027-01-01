//! The Argus Test Evidence Specification (ATES): what a run writes down while it happens,
//! and whether a finished run is genuine.
//!
//! Each run has a folder in `.argus/runs`. `evidence.jsonl` gets one line for everything that
//! happens ([`Recorder`], [`EvidenceWriter`]), and can be followed while the run goes on
//! ([`EvidenceReader`]). At the end, `run.json` and two manifests seal it ([`verify`]), and the
//! reports are made from it ([`complete`]). Both versions of Argus write and accept the same
//! bytes (specification C-03). Whoever has a key can [`sign`] a run, which only this version
//! can.

#![forbid(unsafe_code)]

mod error;
mod event;
mod history;
mod identity;
mod ids;
mod image_build;
pub mod json;
mod ledger;
mod reader;
mod recorder;
mod records;
mod report;
mod sealed;
mod signature;
mod writer;

pub use error::EvidenceError;
pub use event::{Event, EventKind};
pub use history::status_from;
pub use ids::{EventId, FinalizationId, IdError, RunId};
pub use reader::EvidenceReader;
pub use recorder::{About, AttemptEnd, CheckResult, NoPicture, Proposed, Recorder, Seen, Shows};
pub use report::{Format, StepCounts, complete, step_counts, verify_reports};
pub use sealed::{Outcome, RunStatus, Sealed, verify};
pub use signature::{KeyError, PublicKey, SIGNATURES, Signature, SigningKey, sign, signature};
pub use writer::EvidenceWriter;

/// Version of the evidence format that this crate reads.
pub const ATES_VERSION: &str = "0.1";
