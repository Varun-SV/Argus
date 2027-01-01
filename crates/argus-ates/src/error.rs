//! Why evidence can't be used.

use std::fmt;
use std::io;
use std::sync::Arc;

/// Why evidence can't be used.
#[derive(Debug, Clone)]
pub enum EvidenceError {
    /// A file can't be read. It may work later.
    Unreadable {
        /// Its name.
        file: &'static str,
        /// What the system says.
        error: Arc<io::Error>,
    },
    /// A file can't be written. What was written before is safe.
    Unwritable {
        /// Its name.
        file: &'static str,
        /// What the system says.
        error: Arc<io::Error>,
    },
    /// Another program writes this run.
    Busy,
    /// What the file holds is not what Argus writes. It was damaged or changed.
    NotGenuine(String),
}

impl EvidenceError {
    pub(crate) fn unreadable(file: &'static str, error: io::Error) -> Self {
        Self::Unreadable {
            file,
            error: Arc::new(error),
        }
    }

    pub(crate) fn unwritable(file: &'static str, error: io::Error) -> Self {
        Self::Unwritable {
            file,
            error: Arc::new(error),
        }
    }

    pub(crate) fn not_genuine(what: impl Into<String>) -> Self {
        Self::NotGenuine(what.into())
    }
}

impl fmt::Display for EvidenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { file, error } => write!(f, "{file} can't be read: {error}"),
            Self::Unwritable { file, error } => write!(f, "{file} can't be written: {error}"),
            Self::Busy => f.write_str("another Argus writes this run"),
            Self::NotGenuine(what) => f.write_str(what),
        }
    }
}

impl std::error::Error for EvidenceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unreadable { error, .. } | Self::Unwritable { error, .. } => Some(error),
            Self::Busy | Self::NotGenuine(_) => None,
        }
    }
}
