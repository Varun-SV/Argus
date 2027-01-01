//! Checks that could never tell a right result from a wrong one.
//!
//! They are found before the target starts. The file still loads, so that a list of tests
//! can show it.

use super::{Assertion, Check, Step};
use crate::python::{Integer, strip};
use crate::yaml::Value;

/// The adapters, by the names that tests use for them. Any other name is not restricted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adapter {
    /// Programs without windows.
    CommandLine,
    /// Websites.
    Browser,
    /// Programs with windows. A test says so on every system.
    WindowsDesktop,
    /// Programs with windows, on Linux.
    LinuxDesktop,
}

impl Adapter {
    /// The one that a test means. `None` if there is none of this name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match strip(&name.to_lowercase()) {
            "cli" | "terminal" | "shell" => Self::CommandLine,
            "browser" | "web" | "playwright" => Self::Browser,
            "desktop-gui" | "desktop" | "gui" => Self::WindowsDesktop,
            "linux-gui" | "linux_gui" | "x11" => Self::LinuxDesktop,
            _ => return None,
        })
    }

    /// Why what this check looks at never appears with this adapter.
    fn never_shows(self, assertion: Assertion) -> Option<&'static str> {
        use Adapter::{Browser, CommandLine, LinuxDesktop, WindowsDesktop};
        match (assertion, self) {
            (
                Assertion::ElementExists
                | Assertion::ElementAbsent
                | Assertion::ElementState
                | Assertion::Count,
                CommandLine | LinuxDesktop,
            ) => Some("reads no interface elements"),
            (Assertion::DialogOpen, CommandLine | LinuxDesktop | Browser) => {
                Some("reads no dialogs")
            }
            (
                Assertion::StdoutContains
                | Assertion::StderrContains
                | Assertion::StdoutMatches
                | Assertion::StderrMatches,
                Browser | WindowsDesktop | LinuxDesktop,
            ) => Some("reads no program output"),
            (Assertion::ExitCodeIs, Browser | WindowsDesktop | LinuxDesktop) => {
                Some("reads no exit code")
            }
            (Assertion::UrlContains, CommandLine | WindowsDesktop | LinuxDesktop) => {
                Some("reads no web address")
            }
            _ => None,
        }
    }
}

impl Check {
    /// Whether the check says anything about what the target did when it holds.
    ///
    /// On the command line the title of the window is the command itself, and a command
    /// that ended normally still counts as running. Those checks hold whatever happened.
    #[must_use]
    pub fn can_prove(&self, adapter: &str) -> bool {
        Adapter::from_name(adapter) != Some(Adapter::CommandLine)
            || !matches!(
                self.assertion,
                Assertion::WindowTitleContains
                    | Assertion::PageTitleContains
                    | Assertion::ProcessRunning
            )
    }

    /// Why this could never be a real check with this adapter.
    #[must_use]
    pub fn unusable_reason(&self, adapter: &str) -> Option<String> {
        self.cannot_decide().or_else(|| {
            let reason = Adapter::from_name(adapter)?.never_shows(self.assertion)?;
            let name = adapter.to_lowercase();
            let name = strip(&name);
            let so = match self.assertion {
                // It would hold whatever happens.
                Assertion::ElementAbsent | Assertion::Count => "decide anything",
                _ => "hold",
            };
            Some(format!(
                "the {name} adapter {reason}, so this can never {so}"
            ))
        })
    }

    fn cannot_decide(&self) -> Option<String> {
        let expected = &self.expected;
        let reason = match self.assertion {
            Assertion::TextVisible
            | Assertion::WindowTitleContains
            | Assertion::DialogOpen
            | Assertion::StdoutContains
            | Assertion::StderrContains
            | Assertion::UrlContains
            | Assertion::PageTitleContains => match expected {
                Value::Map(_) | Value::Seq(_) | Value::Pairs(_) => "it needs one text to look for",
                Value::Null => NO_TEXT,
                _ if strip(&expected.to_text()).is_empty() => NO_TEXT,
                _ => return None,
            },
            Assertion::ElementExists => {
                let mut names_something = expected.as_map().is_none() && names(expected);
                if let Some(fields) = expected.as_map() {
                    let mut unknown: Vec<String> = fields
                        .iter()
                        .map(|(name, _)| name.to_text())
                        .filter(|name| !matches!(name.as_str(), "name" | "control_type"))
                        .collect();
                    if !unknown.is_empty() {
                        unknown.sort();
                        return Some(format!(
                            "it can't check {}; only name and control_type are supported",
                            unknown.join(", ")
                        ));
                    }
                    names_something = fields.iter().any(|(_, value)| names(value));
                }
                if names_something {
                    return None;
                }
                "it names no element, so any element would do"
            }
            Assertion::ProcessRunning => match expected {
                Value::Bool(_) => return None,
                _ => "it needs true or false, without quotes",
            },
            Assertion::ExitCodeIs => match expected {
                Value::Int(_) => return None,
                Value::Str(text) if Integer::from_python_str(text).is_ok() => return None,
                _ => "it needs a whole number",
            },
            Assertion::TextAbsent
            | Assertion::ElementAbsent
            | Assertion::ElementState
            | Assertion::Count
            | Assertion::TextMatches
            | Assertion::StdoutMatches
            | Assertion::StderrMatches
            | Assertion::FileExists
            | Assertion::FileContains => return self.condition().err(),
        };
        Some(reason.to_owned())
    }
}

const NO_TEXT: &str = "it has no text to look for, so it says nothing about the app";

fn names(value: &Value) -> bool {
    value.is_truthy() && !strip(&value.to_text()).is_empty()
}

/// One line for every check that could never be a real check with this adapter.
#[must_use]
pub fn unusable_checks(steps: &[Step], adapter: &str) -> Vec<String> {
    steps
        .iter()
        .enumerate()
        .filter_map(|(index, step)| match step {
            Step::Check(check) => {
                let reason = check.unusable_reason(adapter)?;
                Some(format!("step {} ({check}): {reason}", index + 1))
            }
            Step::Sentence { .. } => None,
        })
        .collect()
}
