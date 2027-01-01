//! Several PCs in one Argus.
//!
//! One PC watches: it is the Control Center. The others are its Nodes. Each has a key of its
//! own and signs what it says, so nobody can speak for another PC. The messages are those of
//! the Python version, byte for byte (specification C-04).

#![forbid(unsafe_code)]

mod identity;
pub mod messages;

pub use identity::{IdentityError, NodeKey, fingerprint, signed_message, verify_signature};
