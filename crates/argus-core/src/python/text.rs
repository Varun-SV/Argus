/// Whether `str.isspace()` holds for the character.
#[must_use]
pub fn is_space(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}')
}

/// `str.strip()`.
#[must_use]
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// Every line break as `\n`, as Python reads a text file.
#[must_use]
pub fn universal_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// `repr()` of a one-character string.
#[must_use]
pub fn repr_char(ch: char) -> String {
    repr_str(ch.encode_utf8(&mut [0; 4]))
}

/// `repr()` of a string: single quotes unless only those occur in it.
#[must_use]
pub fn repr_str(text: &str) -> String {
    use std::fmt::Write as _;

    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if ch == quote => {
                out.push('\\');
                out.push(ch);
            }
            _ if is_printable(ch) => out.push(ch),
            _ => {
                let code = u32::from(ch);
                // Writing to a String cannot fail.
                let _ = match code {
                    0..=0xff => write!(out, "\\x{code:02x}"),
                    0x100..=0xffff => write!(out, "\\u{code:04x}"),
                    _ => write!(out, "\\U{code:08x}"),
                };
            }
        }
    }
    out.push(quote);
    out
}

/// `str.isprintable()` for one character: everything but control and format characters,
/// spaces other than the usual one, and private use. Python also escapes characters that
/// Unicode has not assigned yet, which depends on the version of Python.
fn is_printable(ch: char) -> bool {
    !matches!(ch,
        '\0'..='\u{1f}' | '\u{7f}'..='\u{a0}' | '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}'
        | '\u{6dd}' | '\u{70f}' | '\u{890}' | '\u{891}' | '\u{8e2}' | '\u{1680}' | '\u{180e}'
        | '\u{2000}'..='\u{200f}' | '\u{2028}'..='\u{202f}' | '\u{205f}'..='\u{2064}'
        | '\u{2066}'..='\u{206f}' | '\u{3000}' | '\u{e000}'..='\u{f8ff}'
        | '\u{fdd0}'..='\u{fdef}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
        | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{40000}'..='\u{e00ff}' | '\u{e01f0}'..='\u{10ffff}')
        // The last two places of every plane never hold a character.
        && u32::from(ch) & 0xfffe != 0xfffe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_quoted_like_python() {
        for (text, expected) in [
            ("plain", "'plain'"),
            ("it's", "\"it's\""),
            ("both ' and \"", "'both \\' and \"'"),
            ("tab\tand\\", "'tab\\tand\\\\'"),
            ("\u{0}\u{7f}\u{a0}", "'\\x00\\x7f\\xa0'"),
            ("\u{200b}\u{2028}", "'\\u200b\\u2028'"),
            ("é漢字😀", "'é漢字😀'"),
            ("\u{301}e\u{301}", "'\u{301}e\u{301}'"),
            ("\u{e000}\u{1ffff}", "'\\ue000\\U0001ffff'"),
        ] {
            assert_eq!(repr_str(text), expected);
        }
    }

    #[test]
    fn strip_covers_pythons_separators() {
        assert_eq!(strip("\u{1c} \u{3000}x y\u{a0}\n"), "x y");
    }
}
