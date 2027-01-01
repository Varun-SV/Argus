//! Calls to the operating system that need unsafe Rust (specification, section 14).
//!
//! Every other crate forbids unsafe code and uses the safe functions here.

#[cfg(windows)]
pub mod protect;
