//! How a command becomes a program and its arguments, as in the Python version (C-01).

use std::fmt;

use argus_core::python::is_space;

/// A command that isn't complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitError {
    /// A quote has no end.
    OpenQuote,
    /// A backslash stands at the end.
    OpenEscape,
}

impl fmt::Display for SplitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OpenQuote => "No closing quotation",
            Self::OpenEscape => "No escaped character",
        })
    }
}

impl std::error::Error for SplitError {}

/// Split a command that runs to its end.
///
/// # Errors
/// It isn't complete.
pub fn command(text: &str, windows: bool) -> Result<Vec<String>, SplitError> {
    if windows {
        on_windows(text)
    } else {
        in_a_shell(text)
    }
}

/// Split a command that starts a session.
///
/// On Windows, a command that begins with `'` was quoted for another system. The program
/// itself wouldn't know these quotes, so they are read as in [`command`].
///
/// # Errors
/// It isn't complete.
pub fn session(text: &str, windows: bool) -> Result<Vec<String>, SplitError> {
    if windows && !text.trim_start_matches(is_space).starts_with('\'') {
        return Ok(as_windows_programs(text));
    }
    command(text, windows)
}

/// The rules of a shell on Linux and macOS, with nothing but words, quotes and backslashes.
fn in_a_shell(text: &str) -> Result<Vec<String>, SplitError> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            ' ' | '\t' | '\r' | '\n' => words.extend(word.take()),
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or(SplitError::OpenQuote)? {
                        '\'' => break,
                        ch => word.push(ch),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or(SplitError::OpenQuote)? {
                        '"' => break,
                        '\\' => match chars.next().ok_or(SplitError::OpenEscape)? {
                            ch @ ('"' | '\\') => word.push(ch),
                            ch => word.extend(['\\', ch]),
                        },
                        ch => word.push(ch),
                    }
                }
            }
            '\\' => {
                let ch = chars.next().ok_or(SplitError::OpenEscape)?;
                word.get_or_insert_default().push(ch);
            }
            ch => word.get_or_insert_default().push(ch),
        }
    }
    words.extend(word);
    Ok(words)
}

/// The same for Windows, where a backslash belongs to a path unless a `"` follows. A `'`
/// quotes only at the beginning of a word, because names can have one.
fn on_windows(text: &str) -> Result<Vec<String>, SplitError> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut at = 0;
    while let Some(&ch) = chars.get(at) {
        let after_quote = at > 0 && matches!(chars[at - 1], '"' | '\'');
        if quote.is_none() && is_space(ch) {
            words.extend(word.take());
        } else if quote != Some('\'') && (ch == '"' || ch == '\\') {
            let backslashes = count(&chars[at..], '\\');
            let into = word.get_or_insert_default();
            if chars.get(at + backslashes) == Some(&'"') {
                into.extend(std::iter::repeat_n('\\', backslashes / 2));
                if backslashes % 2 == 1 {
                    into.push('"');
                } else {
                    quote = if quote.is_none() { Some('"') } else { None };
                }
                at += 1;
            } else {
                into.extend(std::iter::repeat_n('\\', backslashes));
            }
            at += backslashes;
            continue;
        } else if quote == Some('\'') && ch == '\'' {
            quote = None;
        } else if quote.is_none() && ch == '\'' && (word.is_none() || after_quote) {
            word.get_or_insert_default();
            quote = Some('\'');
        } else {
            word.get_or_insert_default().push(ch);
        }
        at += 1;
    }
    if quote.is_some() {
        return Err(SplitError::OpenQuote);
    }
    words.extend(word);
    Ok(words)
}

/// What a Windows program makes of its command line (the rules of the Microsoft C runtime).
fn as_windows_programs(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let is_blank = |ch: char| ch == ' ' || ch == '\t';
    let mut words = Vec::new();
    let mut at = 0;
    loop {
        at += chars[at..].iter().take_while(|ch| is_blank(**ch)).count();
        if at >= chars.len() {
            return words;
        }
        // The program comes first, and no backslash means anything in its name.
        let is_program = words.is_empty();
        let mut word = String::new();
        let mut quoted = false;
        while let Some(&ch) = chars.get(at).filter(|ch| quoted || !is_blank(**ch)) {
            if ch == '\\' && !is_program {
                let backslashes = count(&chars[at..], '\\');
                at += backslashes;
                if chars.get(at) == Some(&'"') {
                    word.extend(std::iter::repeat_n('\\', backslashes / 2));
                    if backslashes % 2 == 1 {
                        word.push('"');
                        at += 1;
                    }
                } else {
                    word.extend(std::iter::repeat_n('\\', backslashes));
                }
                continue;
            }
            at += 1;
            if ch != '"' {
                word.push(ch);
            } else if quoted && !is_program && chars.get(at) == Some(&'"') {
                word.push('"');
                at += 1;
            } else {
                quoted = !quoted;
            }
        }
        words.push(word);
    }
}

fn count(chars: &[char], what: char) -> usize {
    chars.iter().take_while(|ch| **ch == what).count()
}
