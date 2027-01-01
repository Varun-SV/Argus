//! Keys as a browser knows them, on a keyboard from the United States.

use argus_core::actions::KeyChord;
use serde_json::{Value, json};

const ALT: u8 = 1;
const CTRL: u8 = 2;
const SHIFT: u8 = 8;

/// One key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Key {
    /// What it means, such as `a` or `Enter`.
    name: String,
    /// Where it is, such as `KeyA`.
    code: String,
    /// Its number on Windows, which pages see too.
    number: u32,
    /// What it types.
    text: Option<String>,
}

/// Keys with a name of their own: in Argus, in a browser, and their number.
const NAMED: [(&str, &str, u32); 14] = [
    ("enter", "Enter", 13),
    ("tab", "Tab", 9),
    ("esc", "Escape", 27),
    ("backspace", "Backspace", 8),
    ("delete", "Delete", 46),
    ("up", "ArrowUp", 38),
    ("down", "ArrowDown", 40),
    ("left", "ArrowLeft", 37),
    ("right", "ArrowRight", 39),
    ("home", "Home", 36),
    ("end", "End", 35),
    ("pageup", "PageUp", 33),
    ("pagedown", "PageDown", 34),
    ("insert", "Insert", 45),
];

/// Keys that type a sign: their name in Argus, their place, their number, and what they type
/// without and with Shift.
const SIGNS: [(&str, &str, u32, char, char); 22] = [
    ("space", "Space", 32, ' ', ' '),
    ("minus", "Minus", 189, '-', '_'),
    ("equals", "Equal", 187, '=', '+'),
    ("comma", "Comma", 188, ',', '<'),
    ("period", "Period", 190, '.', '>'),
    ("slash", "Slash", 191, '/', '?'),
    ("semicolon", "Semicolon", 186, ';', ':'),
    ("quote", "Quote", 222, '\'', '"'),
    ("backquote", "Backquote", 192, '`', '~'),
    ("bracketleft", "BracketLeft", 219, '[', '{'),
    ("bracketright", "BracketRight", 221, ']', '}'),
    ("backslash", "Backslash", 220, '\\', '|'),
    ("0", "Digit0", 48, '0', ')'),
    ("1", "Digit1", 49, '1', '!'),
    ("2", "Digit2", 50, '2', '@'),
    ("3", "Digit3", 51, '3', '#'),
    ("4", "Digit4", 52, '4', '$'),
    ("5", "Digit5", 53, '5', '%'),
    ("6", "Digit6", 54, '6', '^'),
    ("7", "Digit7", 55, '7', '&'),
    ("8", "Digit8", 56, '8', '*'),
    ("9", "Digit9", 57, '9', '('),
];

impl Key {
    fn sign((_, code, number, plain, shifted): (&str, &str, u32, char, char), shift: bool) -> Self {
        let text = if shift { shifted } else { plain }.to_string();
        Self {
            name: text.clone(),
            code: code.to_owned(),
            number,
            text: Some(text),
        }
    }

    fn letter(letter: char, shift: bool) -> Self {
        let upper = letter.to_ascii_uppercase();
        let text = if shift { upper } else { letter }.to_string();
        Self {
            name: text.clone(),
            code: format!("Key{upper}"),
            number: u32::from(upper),
            text: Some(text),
        }
    }

    /// A key by its name in Argus.
    fn named(name: &str, shift: bool) -> Option<Self> {
        if let Some(sign) = SIGNS.into_iter().find(|sign| sign.0 == name) {
            return Some(Self::sign(sign, shift));
        }
        let other = |name: &str, number| Self {
            name: name.to_owned(),
            code: name.to_owned(),
            number,
            text: (name == "Enter").then(|| "\r".to_owned()),
        };
        if let Some((_, name, number)) = NAMED.into_iter().find(|key| key.0 == name) {
            return Some(other(name, number));
        }
        if let Some(number) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
            return Some(other(&format!("F{number}"), 111 + number));
        }
        let mut letters = name.chars();
        match (letters.next(), letters.next()) {
            (Some(letter), None) if letter.is_ascii_lowercase() => {
                Some(Self::letter(letter, shift))
            }
            _ => None,
        }
    }

    /// The key that types this, and whether Shift is held. `None` if no key does.
    fn of(ch: char) -> Option<(Self, bool)> {
        if matches!(ch, '\n' | '\r') {
            return Self::named("enter", false).map(|key| (key, false));
        }
        if ch.is_ascii_alphabetic() {
            let shift = ch.is_ascii_uppercase();
            return Some((Self::letter(ch.to_ascii_lowercase(), shift), shift));
        }
        let sign = |sign: &(&str, &str, u32, char, char)| sign.3 == ch || sign.4 == ch;
        let sign = SIGNS.into_iter().find(sign)?;
        let shift = sign.3 != ch;
        Some((Self::sign(sign, shift), shift))
    }

    /// The two events of it: down and up.
    fn events(&self, held: u8) -> [Value; 2] {
        // With Ctrl or Alt, a key is a command.
        let text = self.text.as_ref().filter(|_| held & (CTRL | ALT) == 0);
        let event = |kind: &str| {
            json!({
                "type": kind,
                "key": self.name,
                "code": self.code,
                "windowsVirtualKeyCode": self.number,
                "modifiers": held,
            })
        };
        let mut down = event(if text.is_some() {
            "keyDown"
        } else {
            "rawKeyDown"
        });
        if let Some(text) = text {
            down["text"] = text.as_str().into();
        }
        [down, event("keyUp")]
    }
}

/// What a chord does in a text field. On macOS a browser knows that only for the Cmd key, and
/// Argus has Ctrl on every system, so that a test means the same everywhere.
fn edit(chord: &KeyChord) -> Option<&'static str> {
    if !cfg!(target_os = "macos") || !chord.ctrl() || chord.alt() {
        return None;
    }
    Some(match (chord.key(), chord.shift()) {
        ("a", false) => "selectAll",
        ("c", false) => "copy",
        ("x", false) => "cut",
        ("v", false) => "paste",
        ("z", false) => "undo",
        ("z", true) | ("y", false) => "redo",
        _ => return None,
    })
}

/// Everything that happens on the keyboard for these keys.
pub(super) fn of_chord(chord: &KeyChord) -> Vec<Value> {
    let held: Vec<(u8, &str, u32)> = [
        (chord.ctrl(), (CTRL, "Control", 17)),
        (chord.alt(), (ALT, "Alt", 18)),
        (chord.shift(), (SHIFT, "Shift", 16)),
    ]
    .into_iter()
    .filter_map(|(is_held, key)| is_held.then_some(key))
    .collect();
    let Some(key) = Key::named(chord.key(), chord.shift()) else {
        return Vec::new();
    };
    let side = |kind: &str, name: &str, number: u32, modifiers: u8| {
        json!({
            "type": kind,
            "key": name,
            "code": format!("{name}Left"),
            "windowsVirtualKeyCode": number,
            "modifiers": modifiers,
        })
    };
    let mut modifiers = 0;
    let mut events = Vec::new();
    for (bit, name, number) in &held {
        modifiers |= bit;
        events.push(side("rawKeyDown", name, *number, modifiers));
    }
    let [mut down, up] = key.events(modifiers);
    if let Some(command) = edit(chord) {
        down["commands"] = json!([command]);
    }
    events.extend([down, up]);
    for (bit, name, number) in held.iter().rev() {
        modifiers &= !bit;
        events.push(side("keyUp", name, *number, modifiers));
    }
    events
}

/// The same for a sign that is typed. `None` if the keyboard has no key for it.
pub(super) fn of_sign(ch: char) -> Option<[Value; 2]> {
    let (key, shift) = Key::of(ch)?;
    Some(key.events(if shift { SHIFT } else { 0 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kind, the key, its place, its number and its text of each event.
    fn short(events: &[Value]) -> Vec<String> {
        let events = events.iter().map(|event| {
            let text = event["text"].as_str().unwrap_or("-");
            format!(
                "{} {} {} {} {} {text:?}",
                event["type"].as_str().unwrap(),
                event["key"].as_str().unwrap(),
                event["code"].as_str().unwrap(),
                event["windowsVirtualKeyCode"],
                event["modifiers"],
            )
        });
        events.collect()
    }

    #[test]
    fn a_chord_holds_its_keys_around_the_last_one() {
        let chord = |keys: &str| short(&of_chord(&KeyChord::parse(keys).unwrap()));
        assert_eq!(
            chord("ctrl+shift+s"),
            [
                "rawKeyDown Control ControlLeft 17 2 \"-\"",
                "rawKeyDown Shift ShiftLeft 16 10 \"-\"",
                "rawKeyDown S KeyS 83 10 \"-\"",
                "keyUp S KeyS 83 10 \"-\"",
                "keyUp Shift ShiftLeft 16 2 \"-\"",
                "keyUp Control ControlLeft 17 0 \"-\"",
            ]
        );
        assert_eq!(chord("enter")[0], "keyDown Enter Enter 13 0 \"\\r\"");
        assert_eq!(chord("shift+1")[1], "keyDown ! Digit1 49 8 \"!\"");
        assert_eq!(chord("f12")[0], "rawKeyDown F12 F12 123 0 \"-\"");
        assert_eq!(chord("f")[0], "keyDown f KeyF 70 0 \"f\"");
    }

    /// No key that an action can name is missing here.
    #[test]
    fn every_key_of_argus_is_known() {
        let letters = ('a'..='z').chain('0'..='9').map(String::from);
        let others = (1..=12).map(|number| format!("f{number}"));
        let named = NAMED.iter().map(|key| key.0);
        let signs = SIGNS.iter().map(|sign| sign.0);
        let names = named.chain(signs).map(str::to_owned);
        for name in letters.chain(others).chain(names) {
            let chord = KeyChord::parse(&name).unwrap();
            assert_eq!(of_chord(&chord).len(), 2, "{name}");
        }
    }

    #[test]
    fn signs_are_typed_with_their_keys() {
        for ch in ' '..='~' {
            let [down, _] = of_sign(ch).unwrap();
            assert_eq!(down["text"], ch.to_string());
        }
        assert_eq!(of_sign('\n').unwrap()[0]["text"], "\r");
        assert_eq!(of_sign('A').unwrap()[0]["modifiers"], 8);
        assert!(of_sign('é').is_none() && of_sign('\t').is_none());
    }
}
