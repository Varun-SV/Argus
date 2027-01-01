//! What a terminal sends when somebody presses a key.

use argus_core::actions::KeyChord;

/// The bytes for some keys. `None` if a terminal has none for them. `for_programs` means that a
/// program asked for other codes for the arrow keys.
pub(super) fn bytes(keys: &KeyChord, for_programs: bool) -> Option<Vec<u8>> {
    let (ctrl, alt, shift) = (keys.ctrl(), keys.alt(), keys.shift());
    let held = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let arrow = |letter: char| match (held, for_programs) {
        (1, true) => format!("\x1bO{letter}"),
        (1, false) => format!("\x1b[{letter}"),
        _ => format!("\x1b[1;{held}{letter}"),
    };
    let numbered = |number: u8| match held {
        1 => format!("\x1b[{number}~"),
        _ => format!("\x1b[{number};{held}~"),
    };
    let sequence = match keys.key() {
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "insert" => numbered(2),
        "delete" => numbered(3),
        "pageup" => numbered(5),
        "pagedown" => numbered(6),
        "tab" if shift => "\x1b[Z".to_owned(),
        key => match key.strip_prefix('f').and_then(|number| number.parse().ok()) {
            Some(number @ 1..=4_u8) => {
                let letter = char::from(b'O' + number);
                match held {
                    1 => format!("\x1bO{letter}"),
                    _ => format!("\x1b[1;{held}{letter}"),
                }
            }
            Some(number @ 5..=12) => {
                const NUMBERS: [u8; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
                numbered(NUMBERS[usize::from(number - 5)])
            }
            _ => String::new(),
        },
    };
    if !sequence.is_empty() {
        return Some(sequence.into_bytes());
    }
    let letter = letter(keys.key(), shift)?;
    let letter = match letter {
        b'\x7f' if ctrl => b'\x08',
        b' ' if ctrl => 0,
        b'/' if ctrl => 0x1f,
        b'a'..=b'z' | b'A'..=b'Z' | b'[' | b'\\' | b']' if ctrl => letter & 0x1f,
        b'\r' | b'\t' | b'\x1b' => letter,
        _ if ctrl => return None,
        _ => letter,
    };
    Some(if alt {
        vec![b'\x1b', letter]
    } else {
        vec![letter]
    })
}

/// The letter of a key, as on a keyboard of the United States.
fn letter(key: &str, shift: bool) -> Option<u8> {
    const DIGITS: [u8; 10] = *b")!@#$%^&*(";
    let (plain, shifted) = match key {
        "enter" => (b'\r', b'\r'),
        "tab" => (b'\t', b'\t'),
        "esc" => (b'\x1b', b'\x1b'),
        "space" => (b' ', b' '),
        "backspace" => (b'\x7f', b'\x7f'),
        "minus" => (b'-', b'_'),
        "equals" => (b'=', b'+'),
        "comma" => (b',', b'<'),
        "period" => (b'.', b'>'),
        "slash" => (b'/', b'?'),
        "semicolon" => (b';', b':'),
        "quote" => (b'\'', b'"'),
        "backquote" => (b'`', b'~'),
        "bracketleft" => (b'[', b'{'),
        "bracketright" => (b']', b'}'),
        "backslash" => (b'\\', b'|'),
        key => match key.as_bytes() {
            [digit @ b'0'..=b'9'] => (*digit, DIGITS[usize::from(digit - b'0')]),
            [letter] => (*letter, letter.to_ascii_uppercase()),
            _ => return None,
        },
    };
    Some(if shift { shifted } else { plain })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_what_a_terminal_sends() {
        for (keys, sent) in [
            ("enter", "\r"),
            ("a", "a"),
            ("shift+a", "A"),
            ("shift+1", "!"),
            ("minus", "-"),
            ("ctrl+c", "\x03"),
            ("ctrl+d", "\x04"),
            ("ctrl+z", "\x1a"),
            ("ctrl+bracketright", "\x1d"),
            ("ctrl+space", "\0"),
            ("alt+x", "\x1bx"),
            ("esc", "\x1b"),
            ("backspace", "\x7f"),
            ("shift+tab", "\x1b[Z"),
            ("up", "\x1b[A"),
            ("ctrl+right", "\x1b[1;5C"),
            ("delete", "\x1b[3~"),
            ("shift+f5", "\x1b[15;2~"),
            ("f1", "\x1bOP"),
            ("f12", "\x1b[24~"),
        ] {
            let found = bytes(&KeyChord::parse(keys).unwrap(), false);
            assert_eq!(found.as_deref(), Some(sent.as_bytes()), "{keys}");
        }
        let up = KeyChord::parse("up").unwrap();
        assert_eq!(bytes(&up, true).unwrap(), b"\x1bOA");
        assert_eq!(bytes(&KeyChord::parse("ctrl+1").unwrap(), false), None);
    }
}
