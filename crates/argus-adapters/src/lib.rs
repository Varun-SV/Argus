//! How Argus starts an application, looks at it and uses it.
//!
//! Each kind of application has an [`Adapter`]. Whoever runs a test asks it what it sees, and
//! gives it actions. An adapter says which actions it knows, and refuses one that can't work
//! before anything happens.
//!
//! Calls wait until they are done. A run has a thread of its own, and [`Stop`] ends every wait.

#![forbid(unsafe_code)]

mod abilities;
pub mod browser;
pub mod cli;
#[cfg(windows)]
pub mod desktop;
mod observation;

use std::fmt;

use argus_core::actions::Action;
use argus_core::stop::Stop;

pub use abilities::{Abilities, Ability, Elements};
pub use observation::{Element, End, Observation};

/// Why an application can't be started, seen or used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterError {
    /// It can't work, and nothing was done.
    Refused(String),
    /// It was tried. What it changed isn't certain.
    Failed(String),
    /// Somebody stopped the run meanwhile.
    Stopped,
}

impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(message) | Self::Failed(message) => f.write_str(message),
            Self::Stopped => f.write_str("the run was stopped"),
        }
    }
}

impl std::error::Error for AdapterError {}

/// One kind of application. When it is dropped, what it started is stopped.
pub trait Adapter: fmt::Debug + Send {
    /// Its name in evidence.
    fn name(&self) -> &'static str;

    /// Start the application.
    ///
    /// # Errors
    /// It can't be started.
    fn launch(&mut self, target: &str, stop: &Stop) -> Result<(), AdapterError>;

    /// Look at the application.
    ///
    /// # Errors
    /// It can't be seen.
    fn observe(&mut self, with_picture: bool) -> Result<Observation, AdapterError>;

    /// A small picture (JPEG) of the application as it is now, for people who follow the run
    /// from elsewhere. `None` if there is none to show. It must never show anything else of
    /// this computer, such as its desktop.
    fn live_picture(&mut self) -> Option<Vec<u8>> {
        None
    }

    /// The address of the page that is open now. `None` if the application has no pages.
    ///
    /// # Errors
    /// Nobody can tell.
    fn address(&mut self) -> Result<Option<String>, AdapterError> {
        Ok(None)
    }

    /// What can be done with it now.
    fn abilities(&mut self) -> Abilities;

    /// Whether an action can work, as far as that can be told without trying.
    ///
    /// # Errors
    /// It can't. The error is [`AdapterError::Refused`].
    fn check(&mut self, action: &Action) -> Result<(), AdapterError> {
        self.abilities().allow(self.name(), action)
    }

    /// Whether the action can reach what it names, as the application is now. If it can't, the
    /// one who asked for it has to look again. That is no fault of the application.
    ///
    /// # Errors
    /// It can't. Nothing was changed.
    fn reach(&mut self, _: &Action) -> Result<(), AdapterError> {
        Ok(())
    }

    /// The addresses of the frames in the page, if this action gets to one of them. A frame
    /// shows a page of its own, and that can be anybody's. Call it after [`reach`](Self::reach).
    ///
    /// # Errors
    /// Nobody can tell.
    fn frames(&mut self, _: &Action) -> Result<Vec<String>, AdapterError> {
        Ok(Vec::new())
    }

    /// Carry out an action. The answer is a short note for the model on what happened.
    ///
    /// # Errors
    /// The action can't work, or went wrong.
    fn act(&mut self, action: &Action, stop: &Stop) -> Result<String, AdapterError>;

    /// Stop the application, with everything that it started. Doing it twice is fine.
    ///
    /// # Errors
    /// Something of it may still run.
    fn close(&mut self) -> Result<(), AdapterError>;
}
