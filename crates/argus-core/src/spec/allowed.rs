//! What a test allows a model beyond the site or the command that it starts (UNT-02).
//!
//! ```yaml
//! allow:
//!   commands: ["npm test", "npm run *"]
//!   origins: ["https://login.example.com"]
//! ```

use super::SpecError;
use crate::actions::{CommandRule, Origin};
use crate::python::repr_str;
use crate::yaml::Value;

/// What else a model may do in a test.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Allowed {
    /// Other sites whose pages it may open.
    pub origins: Vec<Origin>,
    /// Other commands that it may run.
    pub commands: Vec<CommandRule>,
}

impl Allowed {
    pub(super) fn read(value: Option<&Value>) -> Result<Self, SpecError> {
        let mut allowed = Self::default();
        let parts = match value {
            None | Some(Value::Null) => return Ok(allowed),
            Some(value) => value.as_map().ok_or_else(wrong_form)?,
        };
        for (name, entries) in parts.iter() {
            match name.as_str() {
                Some("origins") => {
                    let why = "is no address of a site, such as https://example.com";
                    allowed.origins = each(entries, Origin::of, why)?;
                }
                Some("commands") => {
                    let why = "is no command. Every command can only be allowed when the test is \
                               started";
                    allowed.commands = each(entries, CommandRule::parse, why)?;
                }
                // A limit that was misspelled must not pass for one.
                _ => return Err(wrong_form()),
            }
        }
        Ok(allowed)
    }
}

fn wrong_form() -> SpecError {
    SpecError::new("allow must be {origins: [...], commands: [...]}")
}

fn each<T>(
    entries: &Value,
    read: impl Fn(&str) -> Option<T>,
    why: &str,
) -> Result<Vec<T>, SpecError> {
    let Value::Seq(entries) = entries else {
        return Err(wrong_form());
    };
    let entries = entries.iter().map(|entry| {
        // A number or a date would become another text than the one in the file.
        let Some(text) = entry.as_str() else {
            let message = format!("allow: {} must be a text", entry.repr());
            return Err(SpecError::new(message));
        };
        read(text).ok_or_else(|| SpecError::new(format!("allow: {} {why}", repr_str(text))))
    });
    entries.collect()
}
