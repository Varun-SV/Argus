//! What goes wrong with a model service, in a few kinds that a person can act on.
//!
//! A message never holds what the service answered, the address or the key. An answer can
//! repeat a part of the request, and an address can hold a password (CFG-02).

use std::fmt;

/// The kind of problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// A setting can't be used.
    Settings,
    /// The service needs a key, and this program has none.
    NoKey,
    /// The service refuses the key.
    KeyRefused,
    /// The service doesn't know the model, or doesn't have it.
    NoSuchModel,
    /// The model can't do what it is asked for, such as an embedding model in a chat.
    WrongModel,
    /// Too many requests, or the quota is used up.
    LimitReached,
    /// No answer in time.
    TimedOut,
    /// No connection.
    Unreachable,
    /// The service has a problem of its own.
    ServiceDown,
    /// The service refuses the request.
    Refused,
    /// The answer is not one that this service gives.
    OddAnswer,
}

/// A request to a model service that didn't work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    /// What kind of problem it is.
    pub problem: Problem,
    /// What HTTP calls it, if the service answered.
    pub(crate) status: Option<u16>,
    message: String,
}

impl ProviderError {
    pub(crate) fn new(problem: Problem, message: impl Into<String>) -> Self {
        Self {
            problem,
            status: None,
            message: message.into(),
        }
    }

    /// The problem that a status of HTTP stands for.
    pub(crate) fn from_status(status: u16) -> Self {
        let (problem, message) = match status {
            401 | 403 => (
                Problem::KeyRefused,
                "The provider rejected the credential. Check the API key and model access.",
            ),
            404 => (
                Problem::NoSuchModel,
                "The model or endpoint was not found. Check the model ID and base URL.",
            ),
            429 => (
                Problem::LimitReached,
                "The provider rate limit was reached. Wait before retrying or check your quota.",
            ),
            408 | 504 => (
                Problem::TimedOut,
                "The model request timed out. Try again after the service responds.",
            ),
            500.. => (
                Problem::ServiceDown,
                "The model service is unavailable. Check the server and retry.",
            ),
            300..=399 => (
                Problem::Refused,
                "The provider sends requests to another address. Check the base URL.",
            ),
            _ => (
                Problem::Refused,
                "The provider rejected the request. Check the model and supported inputs.",
            ),
        };
        Self {
            status: Some(status),
            ..Self::new(problem, format!("{message} (HTTP {status})"))
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderError {}
