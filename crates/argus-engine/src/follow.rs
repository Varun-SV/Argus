//! People who follow a run while it goes on, such as from another PC.

use std::path::Path;

use argus_ates::RunId;

use crate::{Finding, StepResult};

/// Hears what happens in a run while it goes on. Nothing of that changes the run.
pub trait Follower {
    /// The run begins.
    fn begins(&mut self, run: &Begun<'_>);

    /// Whether it is time for a new picture of the application.
    fn wants_picture(&mut self) -> bool;

    /// What the application shows now (JPEG). `observation` is the newest one in the evidence.
    fn sees(&mut self, picture: &[u8], observation: &str);

    /// Something looks wrong. `name` is the one that the evidence has for it.
    fn finds(&mut self, name: &str, finding: &Finding);

    /// The run is over, and its evidence is sealed.
    fn ends(&mut self, run: &Ended<'_>);
}

/// What begins.
#[derive(Debug, Clone)]
pub struct Begun<'a> {
    /// Its name in the evidence.
    pub run: &'a RunId,
    /// The folder with its evidence.
    pub folder: &'a Path,
    /// `scripted`, or `roam`.
    pub kind: &'static str,
    /// The file of the test, or what else people call it.
    pub name: &'a str,
    /// The adapter.
    pub adapter: &'a str,
    /// What is tested, such as an address.
    pub target: &'a str,
    /// What each line of the test says.
    pub steps: Vec<String>,
}

/// How a run ended.
#[derive(Debug, Clone)]
pub struct Ended<'a> {
    /// `pass`, `fail`, `error` or `cancelled`.
    pub status: &'static str,
    /// Why, if it went wrong outside of a step.
    pub error: Option<&'a str>,
    /// What came of each line.
    pub steps: &'a [StepResult],
}
