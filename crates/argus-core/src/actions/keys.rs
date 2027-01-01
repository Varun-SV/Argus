//! Keys as Argus writes them: `ctrl+shift+s`.
//!
//! A model never names a key in the way of a program that presses it, such as `{VK_LWIN}`
//! or `Super_L`. Those names reach further than an application.

use std::fmt;

use super::{ActionError, invalid};
use crate::python::{repr_str, strip};

/// Keys that can be held down, in the order in which they are written.
const HELD: [&str; 3] = ["ctrl", "alt", "shift"];

const NAMED: [&str; 26] = [
    "enter",
    "tab",
    "esc",
    "space",
    "backspace",
    "delete",
    "up",
    "down",
    "left",
    "right",
    "home",
    "end",
    "pageup",
    "pagedown",
    "insert",
    "minus",
    "equals",
    "comma",
    "period",
    "slash",
    "semicolon",
    "quote",
    "backquote",
    "bracketleft",
    "bracketright",
    "backslash",
];

/// They switch to another window, close one, or reach the system itself.
const NEVER: [&[&str]; 6] = [
    &["alt", "tab"],
    &["alt", "esc"],
    &["alt", "f4"],
    &["ctrl", "esc"],
    &["ctrl", "shift", "esc"],
    &["ctrl", "alt", "delete"],
];

/// A key, and the keys held down with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyChord {
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: String,
}

impl KeyChord {
    /// Read keys joined by `+`, in any order and case.
    ///
    /// # Errors
    /// It is not one known key with up to three others held down.
    pub fn parse(keys: &str) -> Result<Self, ActionError> {
        if strip(keys).is_empty() {
            return Err(invalid("key requires a non-empty keys string"));
        }
        let parts: Vec<String> = keys
            .split('+')
            .map(|part| strip(part).to_lowercase())
            .collect();
        if parts.iter().any(String::is_empty) {
            return Err(invalid("key chord contains an empty token"));
        }
        if parts.len() > HELD.len() + 1 {
            return Err(invalid(
                "key chord may contain at most three modifiers and one key",
            ));
        }
        let plain = |ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit();
        if let Some(part) = parts.iter().find(|part| !part.chars().all(plain)) {
            return Err(invalid(format!(
                "key token {} uses unsupported/raw backend syntax",
                repr_str(part)
            )));
        }
        let parts: Vec<&str> = parts.iter().map(|part| usual_name(part)).collect();
        if (1..parts.len()).any(|index| parts[..index].contains(&parts[index])) {
            return Err(invalid("key chord contains duplicate tokens"));
        }
        let mut pressed = parts.iter().filter(|part| !HELD.contains(part));
        let (Some(key), None) = (pressed.next(), pressed.next()) else {
            return Err(invalid(
                "key chord must contain exactly one non-modifier key",
            ));
        };
        if !is_key(key) {
            return Err(invalid(format!("unsupported key token {}", repr_str(key))));
        }
        let held = |name: &str| parts.contains(&name);
        Ok(Self {
            ctrl: held("ctrl"),
            alt: held("alt"),
            shift: held("shift"),
            key: (*key).to_owned(),
        })
    }

    /// The key that is pressed: a letter, a digit or a name such as `enter`.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Whether Ctrl is held down.
    #[must_use]
    pub fn ctrl(&self) -> bool {
        self.ctrl
    }

    /// Whether Alt is held down.
    #[must_use]
    pub fn alt(&self) -> bool {
        self.alt
    }

    /// Whether Shift is held down.
    #[must_use]
    pub fn shift(&self) -> bool {
        self.shift
    }

    /// Whether the keys write a letter or a sign, as `a` and `minus` do. Ctrl and Alt together
    /// are the key for a third sign on many keyboards.
    #[must_use]
    pub fn writes(&self) -> bool {
        const SIGNS: [&str; 12] = [
            "space",
            "minus",
            "equals",
            "comma",
            "period",
            "slash",
            "semicolon",
            "quote",
            "backquote",
            "bracketleft",
            "bracketright",
            "backslash",
        ];
        self.ctrl == self.alt && (self.key.len() == 1 || SIGNS.contains(&self.key.as_str()))
    }

    fn holds(&self, name: &str) -> bool {
        match name {
            "ctrl" => self.ctrl,
            "alt" => self.alt,
            "shift" => self.shift,
            key => self.key == key,
        }
    }

    /// Whether the keys do something outside of the application. Argus never presses them.
    pub(super) fn leaves_the_application(&self) -> bool {
        NEVER
            .iter()
            .any(|keys| keys.iter().all(|key| self.holds(key)))
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for name in HELD.iter().filter(|name| self.holds(name)) {
            write!(f, "{name}+")?;
        }
        f.write_str(&self.key)
    }
}

fn usual_name(part: &str) -> &str {
    match part {
        "control" => "ctrl",
        "return" => "enter",
        "escape" => "esc",
        "pgup" => "pageup",
        "pgdn" => "pagedown",
        _ => part,
    }
}

fn is_key(name: &str) -> bool {
    let is_function = || {
        let number = name.strip_prefix('f').and_then(|rest| rest.parse().ok());
        number.is_some_and(|number: u8| (1..=12).contains(&number) && name == format!("f{number}"))
    };
    name.len() == 1 || NAMED.contains(&name) || is_function()
}
