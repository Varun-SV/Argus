//! Text that must not be shown, such as a model provider's key, and the place where Argus
//! keeps it for this user.

mod store;

use std::fmt;
use std::path::Path;

use crate::paths;

pub use store::{SecretError, SecretRef, SecretStore, default_dir};

/// Where the desktop app keeps the secrets of a project. It depends on the folder, so that
/// a copied settings file can't use them.
#[must_use]
pub fn desktop_scope(project_dir: &Path) -> String {
    let identity = paths::compared(project_dir);
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, identity.as_bytes());
    let digest: String = digest.as_ref()[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("secret://argus/desktop/{digest}/")
}

/// A secret value. It never appears in debug output and has to be asked for by name.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Whether there is nothing in it.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value itself, for the one place that uses it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.is_empty() {
            "Secret(empty)"
        } else {
            "Secret(hidden)"
        })
    }
}
