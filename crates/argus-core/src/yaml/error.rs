//! Errors of the YAML reader, worded like PyYAML's (`yaml/error.py`).

use std::fmt;

use super::reader::LINE_BREAKS;

/// A position in the source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    /// Offset in characters, also the position in the reader's buffer.
    pub(crate) index: usize,
    /// Zero-based line.
    pub(crate) line: usize,
    /// Zero-based column in characters.
    pub(crate) column: usize,
}

/// The stage that refused the document. Names match PyYAML's exception classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum YamlErrorKind {
    /// A character that YAML does not allow (`ReaderError`).
    Reader,
    /// The text cannot be split into tokens (`ScannerError`).
    Scanner,
    /// The tokens do not form a document (`ParserError`).
    Parser,
    /// Aliases, anchors or the number of documents are wrong (`ComposerError`).
    Composer,
    /// A node cannot become a value (`ConstructorError`).
    Constructor,
    /// A scalar looks like a number or date but is not one (Python `ValueError`).
    Value,
    /// Nesting, repetition or a cycle goes beyond what Argus accepts.
    Limit,
}

/// Why a YAML text was refused.
///
/// The text form is the one PyYAML prints: what was being read, where it began, what is
/// wrong and where, each position with the line of the file and a caret below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YamlError {
    kind: YamlErrorKind,
    message: String,
    line: Option<usize>,
    column: Option<usize>,
}

impl YamlError {
    /// The stage that refused the document.
    #[must_use]
    pub fn kind(&self) -> YamlErrorKind {
        self.kind
    }

    /// One-based line of the problem, where it is known.
    #[must_use]
    pub fn line(&self) -> Option<usize> {
        self.line
    }

    /// One-based column of the problem, where it is known.
    #[must_use]
    pub fn column(&self) -> Option<usize> {
        self.column
    }

    /// Whether PyYAML reports this as one of its own errors (`yaml.YAMLError`).
    ///
    /// The Python loaders wrap those in their own message and let any other pass, so a
    /// caller that has to refuse a file in the same way needs the difference.
    #[must_use]
    pub fn is_yaml_error(&self) -> bool {
        !matches!(self.kind, YamlErrorKind::Value | YamlErrorKind::Limit)
    }
}

impl fmt::Display for YamlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for YamlError {}

/// An error before its positions are turned into text.
#[derive(Debug, Clone)]
pub(crate) struct Problem {
    pub(crate) kind: YamlErrorKind,
    pub(crate) context: Option<String>,
    pub(crate) context_mark: Option<Mark>,
    pub(crate) problem: String,
    pub(crate) problem_mark: Option<Mark>,
}

impl Problem {
    pub(crate) fn new(
        kind: YamlErrorKind,
        problem: impl Into<String>,
        mark: impl Into<Option<Mark>>,
    ) -> Box<Self> {
        Box::new(Self {
            kind,
            context: None,
            context_mark: None,
            problem: problem.into(),
            problem_mark: mark.into(),
        })
    }

    pub(crate) fn within(
        mut self: Box<Self>,
        context: impl Into<String>,
        mark: impl Into<Option<Mark>>,
    ) -> Box<Self> {
        self.context = Some(context.into());
        self.context_mark = mark.into();
        self
    }

    /// Render with the source text, as `MarkedYAMLError.__str__` does.
    pub(crate) fn render(self, buffer: &[char]) -> YamlError {
        let mut lines = Vec::new();
        lines.extend(self.context);
        if let Some(mark) = self.context_mark {
            let same_place = self
                .problem_mark
                .is_some_and(|other| (other.line, other.column) == (mark.line, mark.column));
            if !same_place {
                lines.push(describe(mark, buffer));
            }
        }
        lines.push(self.problem);
        lines.extend(self.problem_mark.map(|mark| describe(mark, buffer)));
        let place = self.problem_mark.or(self.context_mark);
        YamlError {
            kind: self.kind,
            message: lines.join("\n"),
            line: place.map(|mark| mark.line + 1),
            column: place.map(|mark| mark.column + 1),
        }
    }
}

/// Most characters shown before and after the place of a mistake. PyYAML cuts where the
/// distance exceeds 75 / 2 - 1 (`Mark.get_snippet`).
const SNIPPET_HALF: usize = 36;

fn describe(mark: Mark, buffer: &[char]) -> String {
    let stops = |ch: char| ch == '\0' || LINE_BREAKS.contains(&ch);
    let (mut head, mut tail) = ("", "");
    let mut start = mark.index;
    while start > 0 && !stops(buffer[start - 1]) {
        start -= 1;
        if mark.index - start > SNIPPET_HALF {
            head = " ... ";
            start += 5;
            break;
        }
    }
    let mut end = mark.index;
    while end < buffer.len() && !stops(buffer[end]) {
        end += 1;
        if end - mark.index > SNIPPET_HALF {
            tail = " ... ";
            end -= 5;
            break;
        }
    }
    let snippet: String = buffer[start..end].iter().collect();
    format!(
        "  in \"<unicode string>\", line {}, column {}:\n    {head}{snippet}{tail}\n{:pad$}^",
        mark.line + 1,
        mark.column + 1,
        "",
        pad = 4 + mark.index - start + head.len(),
    )
}
