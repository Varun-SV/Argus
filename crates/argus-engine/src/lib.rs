//! Runs tests, and explores applications without one.
//!
//! A test has sentences and checks. For a sentence, a model is asked what to do, one action at
//! a time, until it says that the step is finished. A check is evaluated by Argus itself, and
//! no model has a say in it. What happens is recorded as evidence, and the result goes into
//! the history of the project.
//!
//! A run works on one thread and waits there. [`Stop`](argus_core::stop::Stop) ends it.

#![forbid(unsafe_code)]

mod checks;
mod clock;
mod follow;
mod model;
mod prompt;
mod recording;
mod replay;
mod reply;
mod report;
mod result;
mod roam;
mod run;
mod step;

pub use clock::{Clock, RealClock};
pub use follow::{Begun, Ended, Follower};
pub use model::{LiveModel, Model};
pub use recording::{Healed, Recordings, Replay};
pub use result::{RunResult, Status, StepResult};
pub use roam::{Ending, Exploration, Finding, Roam, Tried, explored};
pub use run::{Environment, Run};
pub use step::{BudgetLimit, Limit};
