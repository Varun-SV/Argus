//! Character access with line and column tracking (`yaml/reader.py`).

use super::error::{Mark, Problem, YamlErrorKind};

pub(crate) const LINE_BREAKS: [char; 5] = ['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'];

#[derive(Debug)]
pub(crate) struct Reader {
    /// The text, ended by NUL. YAML refuses NUL inside the text, so it marks the end.
    buffer: Vec<char>,
    index: usize,
    line: usize,
    column: usize,
}

impl Reader {
    pub(crate) fn new(text: &str) -> Result<Self, Box<Problem>> {
        if let Some((position, ch)) = text.chars().enumerate().find(|(_, ch)| !is_printable(*ch)) {
            return Err(Problem::new(
                YamlErrorKind::Reader,
                format!(
                    "unacceptable character #x{:04x}: special characters are not allowed\n  \
                     in \"<unicode string>\", position {position}",
                    u32::from(ch)
                ),
                None,
            ));
        }
        Ok(Self {
            buffer: text.chars().chain(std::iter::once('\0')).collect(),
            index: 0,
            line: 0,
            column: 0,
        })
    }

    pub(crate) fn buffer(&self) -> &[char] {
        &self.buffer
    }

    pub(crate) fn index(&self) -> usize {
        self.index
    }

    pub(crate) fn line(&self) -> usize {
        self.line
    }

    pub(crate) fn column(&self) -> usize {
        self.column
    }

    /// The character `ahead` places further on; NUL at and after the end.
    pub(crate) fn peek(&self, ahead: usize) -> char {
        self.buffer.get(self.index + ahead).copied().unwrap_or('\0')
    }

    pub(crate) fn prefix(&self, length: usize) -> String {
        let end = (self.index + length).min(self.buffer.len());
        self.buffer[self.index..end].iter().collect()
    }

    /// Whether the next characters are `text`.
    pub(crate) fn starts_with(&self, text: &str) -> bool {
        text.chars()
            .enumerate()
            .all(|(ahead, ch)| self.peek(ahead) == ch)
    }

    pub(crate) fn forward(&mut self, length: usize) {
        for _ in 0..length {
            let ch = self.peek(0);
            self.index += 1;
            if matches!(ch, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
                || (ch == '\r' && self.peek(0) != '\n')
            {
                self.line += 1;
                self.column = 0;
            } else if ch != '\u{feff}' {
                self.column += 1;
            }
        }
    }

    pub(crate) fn mark(&self) -> Mark {
        Mark {
            index: self.index,
            line: self.line,
            column: self.column,
        }
    }
}

fn is_printable(ch: char) -> bool {
    matches!(ch,
        '\t' | '\n' | '\r' | ' '..='~' | '\u{85}' | '\u{a0}'..='\u{d7ff}'
        | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')
}
