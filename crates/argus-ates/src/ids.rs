//! Names of runs, events and results.

use std::fmt;
use std::io;
use std::str::FromStr;

use aws_lc_rs::rand;

use crate::EvidenceError;
use crate::sealed::hex;

/// The text is no such name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdError {
    prefix: &'static str,
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "expected {}- and 1 to 96 letters, digits, '_' or '-'",
            self.prefix
        )
    }
}

impl std::error::Error for IdError {}

macro_rules! id {
    ($(#[$doc:meta])* $name:ident, $prefix:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// The name as it is written.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// A new name, which nothing else has.
            ///
            /// # Errors
            /// This computer gives no random numbers.
            pub fn random() -> Result<Self, EvidenceError> {
                Ok(Self(format!("{}-{}", $prefix, random_digits()?)))
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(text: &str) -> Result<Self, IdError> {
                if is_id(text, $prefix) {
                    Ok(Self(text.to_owned()))
                } else {
                    Err(IdError { prefix: $prefix })
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

id!(
    /// Name of a run, such as `RUN-0ac4300f6bdd4e038fbb02d67fb8e258`.
    RunId,
    "RUN"
);
id!(
    /// Name of an event.
    EventId,
    "EVT"
);
id!(
    /// Name of a run's result.
    FinalizationId,
    "FINAL"
);

/// A new name for a part of a run, such as `STEP-...`.
pub(crate) fn random(prefix: &str) -> Result<String, EvidenceError> {
    Ok(format!("{prefix}-{}", random_digits()?))
}

pub(crate) fn random_digits() -> Result<String, EvidenceError> {
    let mut bytes = [0; 16];
    rand::fill(&mut bytes).map_err(|_| {
        let error = io::Error::other("this computer gives no random numbers");
        EvidenceError::unwritable("a new name", error)
    })?;
    Ok(hex(&bytes))
}

pub(crate) fn is_id(text: &str, prefix: &str) -> bool {
    let rest = text
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('-'));
    rest.is_some_and(|rest| {
        (1..=96).contains(&rest.len())
            && rest.starts_with(|ch: char| ch.is_ascii_alphanumeric())
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    })
}

impl RunId {
    /// Name of the run's folder in `.argus/runs`. Capital letters are written in another way,
    /// because Windows and macOS would mix up names that differ only in them.
    #[must_use]
    pub fn folder_name(&self) -> String {
        let rest = self.0.strip_prefix("RUN-").unwrap_or_default();
        let mut name = String::from("RUN-");
        for ch in rest.chars() {
            match ch {
                '_' => name.push_str("__"),
                'A'..='Z' => name.extend(['_', ch.to_ascii_lowercase()]),
                _ => name.push(ch),
            }
        }
        name
    }

    /// The run that a folder with this name belongs to.
    #[must_use]
    pub fn from_folder_name(name: &str) -> Option<Self> {
        let mut rest = name.strip_prefix("RUN-")?.chars();
        let mut id = String::from("RUN-");
        while let Some(ch) = rest.next() {
            id.push(match ch {
                '_' => match rest.next()? {
                    '_' => '_',
                    ch @ 'a'..='z' => ch.to_ascii_uppercase(),
                    _ => return None,
                },
                'A'..='Z' => return None,
                _ => ch,
            });
        }
        id.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{EventId, RunId};

    #[test]
    fn names_have_a_kind_and_few_characters() {
        let longest = format!("RUN-{}", "a".repeat(96));
        for good in ["RUN-1", "RUN-a_B-9", &longest] {
            assert_eq!(good.parse::<RunId>().unwrap().as_str(), good);
        }
        let too_long = format!("{longest}a");
        for bad in [
            "", "RUN", "RUN-", "run-1", "RUN-_a", "RUN--a", "RUN-a b", "RUN-é", "RUN-a\n", "EVT-1",
            " RUN-1", &too_long,
        ] {
            assert!(bad.parse::<RunId>().is_err(), "{bad:?}");
        }
        assert!("EVT-1".parse::<EventId>().is_ok());
    }

    #[test]
    fn folders_tell_capital_letters_apart() {
        for (id, folder) in [
            ("RUN-0ac4-x", "RUN-0ac4-x"),
            ("RUN-aB_c", "RUN-a_b__c"),
            ("RUN-Ab_C", "RUN-_ab___c"),
        ] {
            let id: RunId = id.parse().unwrap();
            assert_eq!(id.folder_name(), folder);
            assert_eq!(RunId::from_folder_name(folder), Some(id));
        }
        for odd in ["RUN-A", "RUN-a_", "RUN-a_1", "RUN-", "runs", "RUN-a.json"] {
            assert_eq!(RunId::from_folder_name(odd), None, "{odd}");
        }
    }
}
