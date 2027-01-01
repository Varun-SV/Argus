//! What goes wrong between two PCs, in words for the person in front of one.

use std::fmt;
use std::io;

use crate::code::CodeError;
use crate::identity::IdentityError;
use crate::messages::MessageError;
use crate::refusal::Refusal;

/// What to do about it depends on this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// No answer. It may work later.
    Unreachable,
    /// Somebody else answered. Nothing was sent.
    Impostor,
    /// The other PC said no, for the reason with this name.
    Refused,
    /// Something on this PC.
    Here,
}

/// Why something with another PC didn't work.
#[derive(Debug, Clone)]
pub struct FleetError {
    /// What to do about it depends on this.
    pub trouble: Trouble,
    message: String,
    /// The name of the reason, if the other PC said no.
    code: String,
    /// The last event that the other PC has, if some are missing.
    pub(crate) committed_sequence: Option<u64>,
}

impl FleetError {
    pub(crate) fn new(trouble: Trouble, message: impl Into<String>) -> Self {
        Self {
            trouble,
            message: message.into(),
            code: String::new(),
            committed_sequence: None,
        }
    }

    pub(crate) fn here(message: impl Into<String>) -> Self {
        Self::new(Trouble::Here, message)
    }

    pub(crate) fn refused(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            ..Self::new(Trouble::Refused, message)
        }
    }

    /// The name of the reason, such as `removed`, if the other PC said no.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }

    /// The same with other words.
    pub(crate) fn saying(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }
}

impl fmt::Display for FleetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FleetError {}

impl From<io::Error> for FleetError {
    fn from(error: io::Error) -> Self {
        Self::here(format!("A file of Argus can't be used: {error}"))
    }
}

impl From<CodeError> for FleetError {
    fn from(error: CodeError) -> Self {
        Self::here(error.to_string())
    }
}

impl From<IdentityError> for FleetError {
    fn from(error: IdentityError) -> Self {
        Self::here(error.to_string())
    }
}

impl From<MessageError> for FleetError {
    fn from(error: MessageError) -> Self {
        Self::here(error.to_string())
    }
}

impl From<Refusal> for FleetError {
    fn from(refusal: Refusal) -> Self {
        Self::here(refusal.to_string())
    }
}
