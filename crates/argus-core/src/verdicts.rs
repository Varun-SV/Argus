//! How far a plain-language step was confirmed, and what a run does about it.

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
