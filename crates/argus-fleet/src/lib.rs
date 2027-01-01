//! Several PCs in one Argus.
//!
//! One PC watches: it is the Control Center. The others are its Nodes. Each has a key of its
//! own and signs what it says, so nobody can speak for another PC. The messages are those of
//! the Python version, byte for byte (specification C-04).

#![forbid(unsafe_code)]

mod agent;
mod center;
mod certificate;
mod client;
mod code;
mod error;
mod feed;
mod files;
mod gateway;
mod identity;
mod local;
mod member;
pub mod messages;
mod page;
mod pc;
mod progress;
mod refusal;
mod registry;
mod runs;
mod server;
mod store;
mod view;

pub use agent::Agent;
pub use center::{ControlCenter, PORT};
pub use code::{CodeError, JoinCode};
pub use error::{FleetError, Trouble};
pub use feed::{Feed, NewRun};
pub use identity::{IdentityError, NodeKey, fingerprint, signed_message, verify_signature};
pub use local::{Project, Projects};
pub use member::{AgentStatus, Membership, join, leave};
pub use page::Page;
pub use progress::State;
pub use refusal::{Refusal, RefusalKind};
pub use runs::Note;
pub use server::Watching;
pub use view::{
    ClockView, EventView, FindingView, Observer, Overview, Pc, PictureView, Presence, RunSummary,
    RunView, StepView,
};
