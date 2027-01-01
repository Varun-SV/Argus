//! How far a plain-language step was confirmed, and what a run does about it.

use std::fmt;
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

/// First version in which a project that hasn't chosen is strict. Until then it is told so
/// beside every pass that it would lose.
const STRICT_FROM: (u32, u32) = (0, 2);

impl Policy {
    /// What holds in a project that hasn't chosen, in this version of Argus. New projects
    /// choose `strict` when they are created.
    #[must_use]
    pub fn unless_chosen(argus_version: &str) -> Self {
        let version = argus_version.split_once('.').and_then(|(major, rest)| {
            let end = rest.find(|ch: char| !ch.is_ascii_digit());
            let minor = &rest[..end.unwrap_or(rest.len())];
            Some((major.parse().ok()?, minor.parse().ok()?))
        });
        match version {
            Some(version) if version >= STRICT_FROM => Self::Strict,
            _ => Self::Report,
        }
    }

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

    /// The verdict with this name in saved results.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let all = [Self::Proven, Self::Unproven, Self::Failed, Self::Error];
        all.into_iter().find(|verdict| verdict.name() == name)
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

/// How many sentences of a run got which verdict.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// [`Verdict::Proven`].
    pub proven: usize,
    /// [`Verdict::Unproven`].
    pub unproven: usize,
    /// [`Verdict::Failed`].
    pub failed: usize,
    /// [`Verdict::Error`].
    pub error: usize,
}

impl Counts {
    /// Count the verdicts of a run. `None` if there are none, as in older runs.
    pub fn of(verdicts: impl IntoIterator<Item = Verdict>) -> Option<Self> {
        let mut counts = Self::default();
        for verdict in verdicts {
            *match verdict {
                Verdict::Proven => &mut counts.proven,
                Verdict::Unproven => &mut counts.unproven,
                Verdict::Failed => &mut counts.failed,
                Verdict::Error => &mut counts.error,
            } += 1;
        }
        (counts.total() > 0).then_some(counts)
    }

    /// All sentences that ran.
    #[must_use]
    pub fn total(self) -> usize {
        self.proven + self.unproven + self.failed + self.error
    }

    /// One sentence on what is unproven and what to do about it, or `None` if nothing is.
    #[must_use]
    pub fn unproven_note(self) -> Option<String> {
        let count = self.unproven;
        (count > 0).then(|| {
            format!(
                "{count} of {} plain-language steps unproven: only the model says {} worked. \
                 Directly after each one, add an assert on what it should have changed.",
                self.total(),
                if count == 1 { "it" } else { "they" }
            )
        })
    }

    /// What to say beside a pass with unproven steps, or `None`. A project that hasn't chosen
    /// a policy learns that the next ones count.
    #[must_use]
    pub fn pass_warning(self, policy_is_chosen: bool) -> Option<String> {
        let note = self.unproven_note()?;
        if policy_is_chosen {
            return Some(note);
        }
        let (major, minor) = STRICT_FROM;
        Some(format!(
            "{note} From Argus {major}.{minor}.0, a run like this will not pass. Set \
             verdicts.policy in .argus/config.yaml to strict to start now, or to report to keep \
             today's behavior."
        ))
    }
}

impl fmt::Display for Counts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} proven · {} unproven · {} failed · {} error",
            self.proven, self.unproven, self.failed, self.error
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Counts, Policy, Verdict};

    #[test]
    fn a_project_that_has_not_chosen_is_strict_from_version_0_2() {
        for (version, policy) in [
            ("0.1.14", Policy::Report),
            ("0.2.0", Policy::Strict),
            ("0.2.0.dev3", Policy::Strict),
            ("0.2rc1", Policy::Strict),
            ("0.10.1", Policy::Strict),
            ("1.0", Policy::Strict),
            ("0+unknown", Policy::Report),
            ("0", Policy::Report),
            ("x", Policy::Report),
            ("", Policy::Report),
        ] {
            assert_eq!(Policy::unless_chosen(version), policy, "{version}");
        }
    }

    /// The texts are those of the Python version.
    #[test]
    fn a_pass_says_what_is_unproven() {
        use Verdict::{Error, Failed, Proven, Unproven};
        assert_eq!(Counts::of([]), None);
        let proven = Counts::of([Proven, Proven]).unwrap();
        assert_eq!(proven.pass_warning(false), None);

        let one = Counts::of([Proven, Unproven]).unwrap();
        assert_eq!(
            one.to_string(),
            "1 proven · 1 unproven · 0 failed · 0 error"
        );
        let note = "1 of 2 plain-language steps unproven: only the model says it worked. \
                    Directly after each one, add an assert on what it should have changed.";
        assert_eq!(one.pass_warning(true).as_deref(), Some(note));
        assert_eq!(
            one.pass_warning(false).unwrap(),
            format!(
                "{note} From Argus 0.2.0, a run like this will not pass. Set verdicts.policy in \
                 .argus/config.yaml to strict to start now, or to report to keep today's behavior."
            )
        );

        let several = Counts::of([Unproven, Failed, Error, Unproven, Error, Error]).unwrap();
        assert_eq!(
            several.to_string(),
            "0 proven · 2 unproven · 1 failed · 3 error"
        );
        let note = several.unproven_note().unwrap();
        assert!(note.starts_with("2 of 6 plain-language steps unproven: only the model says they"));
    }
}
