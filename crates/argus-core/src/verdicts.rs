//! How far a plain-language step was confirmed, and what a run does about it.

use std::ops::Range;

use crate::spec::Step;
use crate::yaml::Value;

/// What a run with an unproven step means (`verdicts.policy`).
///
/// The model that carries out a step also says whether it worked. That is not proof, so a
/// step that rests on it alone is unproven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// A run with an unproven step does not pass.
    Strict,
    /// The run can pass, and the unproven steps are counted beside it.
    Report,
}

impl Policy {
    /// The name in the settings file.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Report => "report",
        }
    }

    /// Read `verdicts.policy`. An unknown name is never read as the lenient one.
    pub(crate) fn from_setting(value: &Value) -> Result<Self, String> {
        let name = value.as_str().map(|name| name.trim().to_lowercase());
        match name.as_deref() {
            Some("strict") => Ok(Self::Strict),
            Some("report") => Ok(Self::Report),
            _ => Err(format!(
                "verdicts.policy must be one of strict, report, got: {}",
                value.repr()
            )),
        }
    }
}

/// How one line of a test ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It did what it says, or a check held.
    Pass,
    /// It did not.
    Fail,
    /// Argus could not find out.
    Error,
    /// It never ran.
    Skipped,
}

/// How far a sentence was confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Every check directly after it held, and at least one of them says something about
    /// what the target did.
    Proven,
    /// Only the model says that it worked.
    Unproven,
    /// It or a check after it failed.
    Failed,
    /// Argus could not find out.
    Error,
}

impl Verdict {
    /// The name in saved results.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Proven => "proven",
            Self::Unproven => "unproven",
            Self::Failed => "failed",
            Self::Error => "error",
        }
    }
}

/// Positions of the checks written directly after `steps[index]`. They are its proof.
#[must_use]
pub fn checks_after(steps: &[Step], index: usize) -> Range<usize> {
    let start = steps.len().min(index + 1);
    let count = steps[start..]
        .iter()
        .take_while(|step| matches!(step, Step::Check(_)))
        .count();
    start..start + count
}

/// The verdict on every line, in order. A check has none, and neither has the built-in
/// `close` or a line that never ran.
///
/// `outcomes` holds how each line ended and may stop early.
#[must_use]
pub fn classify(steps: &[Step], outcomes: &[Outcome], adapter: &str) -> Vec<Option<Verdict>> {
    let outcome = |index: usize| outcomes.get(index).copied().unwrap_or(Outcome::Skipped);
    let verdict = |index: usize| {
        if !steps[index].needs_model() {
            return None;
        }
        let checks = checks_after(steps, index);
        let any_is = |wanted: Outcome| checks.clone().any(|check| outcome(check) == wanted);
        let proves = |check: usize| match &steps[check] {
            Step::Check(check) => check.can_prove(adapter),
            Step::Sentence { .. } => false,
        };
        Some(match outcome(index) {
            Outcome::Skipped => return None,
            Outcome::Fail => Verdict::Failed,
            Outcome::Error => Verdict::Error,
            Outcome::Pass if any_is(Outcome::Error) => Verdict::Error,
            Outcome::Pass if any_is(Outcome::Fail) => Verdict::Failed,
            Outcome::Pass if any_is(Outcome::Skipped) => Verdict::Unproven,
            Outcome::Pass if checks.clone().any(proves) => Verdict::Proven,
            Outcome::Pass => Verdict::Unproven,
        })
    };
    (0..steps.len()).map(verdict).collect()
}
