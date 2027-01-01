//! What a test may touch (UNT-02 in `docs/trusted-verdicts.md`).
//!
//! What an application shows can persuade a model to do something else than the test asks
//! for. So every action stays inside limits that come from the test or from the person who
//! runs it, and never from the model. Without any, a test reaches the site or the command
//! that it starts, and nothing else.
//!
//! The windows of other programs are kept out by the adapters, which know them.

use std::fmt;

use url::Url;

use super::{Action, ActionError, Kind};
use crate::python::{repr_str, strip};
use crate::spec::{Adapter, TestSpec};

/// A web site, or a folder with pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin(Place);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// Scheme, host and port, as in `https://example.test:8443`.
    Site(String),
    /// The address of a folder, with a `/` at the end.
    Folder(String),
}

impl Origin {
    /// Where an address leads. `None` if it is no address of a page, such as `javascript:`.
    #[must_use]
    pub fn of(address: &str) -> Option<Self> {
        let address = Url::parse(strip(address)).ok()?;
        Some(Self(match address.scheme() {
            "http" | "https" => Place::Site(address.origin().ascii_serialization()),
            "file" => Place::Folder(file_address(&address)?.join(".").ok()?.to_string()),
            _ => return None,
        }))
    }

    /// Whether a page at this address belongs to it.
    fn has(&self, address: &str) -> bool {
        match (&self.0, Url::parse(strip(address))) {
            (Place::Site(_), Ok(_)) => Self::of(address).as_ref() == Some(self),
            (Place::Folder(folder), Ok(address)) if address.scheme() == "file" => {
                file_address(&address).is_some_and(|file| file.as_str().starts_with(folder))
            }
            _ => false,
        }
    }
}

/// An address of a file. `None` if a `/` or `\` is hidden in the name of a folder, because
/// programs don't agree on where such an address leads.
fn file_address(address: &Url) -> Option<&Url> {
    let path = address.path().to_ascii_lowercase();
    (!path.contains("%2f") && !path.contains("%5c")).then_some(address)
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Place::Site(place) | Place::Folder(place)) = &self.0;
        f.write_str(place)
    }
}

/// A command that a test may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRule {
    command: String,
    with_more: bool,
}

impl CommandRule {
    /// The command as it is written. With ` *` at the end, arguments may follow it, as in
    /// `npm run *`. `None` if there is no command.
    #[must_use]
    pub fn parse(rule: &str) -> Option<Self> {
        let rule = strip(rule);
        let (command, with_more) = match rule.strip_suffix(" *") {
            Some(command) => (strip(command), true),
            None => (rule, false),
        };
        (!command.is_empty() && command != "*").then(|| Self {
            command: command.to_owned(),
            with_more,
        })
    }

    fn allows(&self, command: &str) -> bool {
        // With these characters alone, no shell sees a second command in the arguments.
        let plain = |ch: char| ch.is_alphanumeric() || " -_./\\:=,+@'\"".contains(ch);
        match strip(command).strip_prefix(&self.command) {
            Some("") => true,
            Some(more) => self.with_more && more.starts_with(' ') && more.chars().all(plain),
            None => false,
        }
    }
}

impl fmt::Display for CommandRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.command)?;
        f.write_str(if self.with_more { " *" } else { "" })
    }
}

/// Which commands a test may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Commands {
    /// Only these.
    Listed(Vec<CommandRule>),
    /// Whatever the model wants. That needs a Capsule, or the word of the person who starts
    /// the run (UNT-04).
    Any,
}

/// The limits of a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// Where its pages may be.
    pub origins: Vec<Origin>,
    /// What it may run.
    pub commands: Commands,
}

impl Scope {
    /// The limits of a test that declares none: the site or the command that it starts.
    #[must_use]
    pub fn of_target(adapter: &str, launch: &str) -> Self {
        let adapter = Adapter::from_name(adapter);
        let origin = (adapter == Some(Adapter::Browser)).then(|| Origin::of(launch));
        let command = (adapter == Some(Adapter::CommandLine)).then(|| CommandRule {
            command: strip(launch).to_owned(),
            with_more: false,
        });
        Self {
            origins: origin.flatten().into_iter().collect(),
            commands: Commands::Listed(command.into_iter().collect()),
        }
    }

    /// The limits of a test: what it starts, and what its file allows beyond that.
    #[must_use]
    pub fn of_test(test: &TestSpec) -> Self {
        let mut scope = Self::of_target(&test.adapter, &test.launch);
        scope.origins.extend(test.allow.origins.iter().cloned());
        if let Commands::Listed(commands) = &mut scope.commands {
            commands.extend(test.allow.commands.iter().cloned());
        }
        scope
    }

    /// Where pages may be, in words for a model. It then need not find out by trying.
    #[must_use]
    pub fn about_pages(&self) -> String {
        format!("This test may only open pages of: {}.", list(&self.origins))
    }

    /// What may be run, in words for a model. `None` without a limit.
    #[must_use]
    pub fn about_commands(&self) -> Option<String> {
        let Commands::Listed(rules) = &self.commands else {
            return None;
        };
        let more = if rules.iter().any(|rule| rule.with_more) {
            " Where * stands, arguments can follow."
        } else {
            ""
        };
        let rules = list(rules);
        Some(format!(
            "This test may only run these commands: {rules}.{more}"
        ))
    }

    /// Whether the test may open a page, and do something there.
    ///
    /// # Errors
    /// The page is somewhere else.
    pub fn check_address(&self, address: &str) -> Result<(), ActionError> {
        if self.origins.iter().any(|origin| origin.has(address)) {
            return Ok(());
        }
        // The rest of an address can hold something private.
        let place = Origin::of(address)
            .map_or_else(|| "this address".to_owned(), |origin| origin.to_string());
        Err(ActionError::OutOfScope(format!(
            "{place} is outside of what this test may open ({})",
            list(&self.origins)
        )))
    }

    /// Whether the test may do this with the page that is open now. Wherever a link has led,
    /// the page can be looked at, and the test can leave it.
    ///
    /// # Errors
    /// The page is somewhere else, and the action would change something there.
    pub fn check_on_page(&self, action: &Action, address: &str) -> Result<(), ActionError> {
        match action.kind() {
            // An empty page is nowhere.
            Kind::Click(..)
            | Kind::Type { .. }
            | Kind::Key(_)
            | Kind::Scroll { .. }
            | Kind::Menu(_)
                if address != "about:blank" =>
            {
                self.check_address(address)
            }
            _ => Ok(()),
        }
    }

    /// Whether the test may do this.
    ///
    /// # Errors
    /// It is outside of the limits.
    pub fn check(&self, action: &Action) -> Result<(), ActionError> {
        match action.kind() {
            Kind::Navigate(address) => self.check_address(address),
            Kind::Run(command) => match &self.commands {
                Commands::Listed(rules) if !rules.iter().any(|rule| rule.allows(command)) => {
                    Err(ActionError::OutOfScope(format!(
                        "{} is not a command that this test may run ({})",
                        repr_str(command),
                        list(rules)
                    )))
                }
                _ => Ok(()),
            },
            Kind::Click(..)
            | Kind::Type { .. }
            | Kind::Key(_)
            | Kind::Scroll { .. }
            | Kind::Menu(_)
            | Kind::Wait { .. }
            | Kind::Done { .. }
            | Kind::ReportBug => Ok(()),
        }
    }
}

fn list(allowed: &[impl ToString]) -> String {
    if allowed.is_empty() {
        return "nothing".to_owned();
    }
    let allowed: Vec<String> = allowed.iter().map(ToString::to_string).collect();
    allowed.join(", ")
}
