//! Why a Control Center doesn't do what a Node asks.

use std::fmt;
use std::io;

use argus_ates::EvidenceError;

use crate::identity::IdentityError;
use crate::messages::MessageError;

/// What the Node does next depends on this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalKind {
    /// Two versions of Argus that don't understand each other.
    Malformed,
    /// The content is wrong, and will be the next time.
    Rejected,
    /// It contradicts what is already there.
    Conflict,
    /// Events are missing between the last one that is there, which has this number, and the
    /// first one that came.
    Gap(u64),
    /// The Node has to sign in first.
    Session,
    /// The sign-in took too long.
    Challenge,
    /// The Node is not who it says.
    Identity,
    /// The Node doesn't belong to this Control Center any more.
    Removed,
    /// Too much at once.
    Busy,
    /// There is no such call.
    Unknown,
    /// The request doesn't say how long it is.
    LengthRequired,
    /// The request is too long.
    TooLarge,
    /// The request ended early.
    Truncated,
    /// Something is wrong on the side of the Control Center.
    Internal,
}

impl RefusalKind {
    /// The name on the wire, and the HTTP status that goes with it.
    pub(crate) fn code(self) -> (&'static str, u16) {
        match self {
            Self::Malformed => ("malformed", 400),
            Self::Rejected => ("rejected", 400),
            Self::Conflict => ("conflict", 409),
            Self::Gap(_) => ("gap", 409),
            Self::Session => ("session", 401),
            Self::Challenge => ("challenge", 401),
            Self::Identity => ("identity", 403),
            Self::Removed => ("removed", 403),
            Self::Busy => ("busy", 503),
            Self::Unknown => ("unknown", 404),
            Self::LengthRequired => ("length_required", 411),
            Self::TooLarge => ("too_large", 413),
            Self::Truncated => ("truncated", 400),
            Self::Internal => ("internal", 500),
        }
    }
}

/// Why a Control Center doesn't do what a Node asks.
#[derive(Debug)]
pub struct Refusal {
    /// What the Node does next depends on this.
    pub kind: RefusalKind,
    message: String,
    /// What the system says. It stays on this PC.
    cause: Option<String>,
}

impl Refusal {
    pub(crate) fn new(kind: RefusalKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            cause: None,
        }
    }

    pub(crate) fn rejected(message: impl Into<String>) -> Self {
        Self::new(RefusalKind::Rejected, message)
    }

    pub(crate) fn conflict(message: impl Into<String>) -> Self {
        Self::new(RefusalKind::Conflict, message)
    }

    pub(crate) fn removed() -> Self {
        Self::new(RefusalKind::Removed, "This PC was removed from that Argus.")
    }

    fn internal(cause: &dyn fmt::Display) -> Self {
        Self {
            kind: RefusalKind::Internal,
            message: "The Control Center could not store that.".to_owned(),
            cause: Some(cause.to_string()),
        }
    }

    /// What the Node may know.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cause {
            Some(cause) => write!(f, "{} ({cause})", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Refusal {}

impl From<MessageError> for Refusal {
    fn from(error: MessageError) -> Self {
        Self::rejected(error.to_string())
    }
}

impl From<IdentityError> for Refusal {
    fn from(error: IdentityError) -> Self {
        Self::rejected(error.to_string())
    }
}

impl From<EvidenceError> for Refusal {
    fn from(error: EvidenceError) -> Self {
        match error {
            EvidenceError::NotGenuine(what) => Self::rejected(what),
            EvidenceError::Unreadable { .. } => Self::internal(&error),
        }
    }
}

impl From<rusqlite::Error> for Refusal {
    fn from(error: rusqlite::Error) -> Self {
        Self::internal(&error)
    }
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::internal(&error)
    }
}
