//! Text to tokens (`yaml/scanner.py`).
//!
//! The functions keep the names and the order of PyYAML's, because their side effects on
//! `allow_simple_key` and the indentation decide which files load.

use std::collections::{BTreeMap, VecDeque};

use super::error::{Mark, Problem, YamlErrorKind};
use super::reader::Reader;
use crate::python::{repr_char, repr_str};

type Scan<T> = Result<T, Box<Problem>>;

/// A tag as written: its handle, if any, and the rest.
pub(crate) type RawTag = (Option<String>, String);

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TokenKind {
    StreamStart,
    StreamEnd,
    Directive(Directive),
    DocumentStart,
    DocumentEnd,
    BlockSequenceStart,
    BlockMappingStart,
    BlockEnd,
    FlowSequenceStart,
    FlowSequenceEnd,
    FlowMappingStart,
    FlowMappingEnd,
    Key,
    Value,
    BlockEntry,
    FlowEntry,
    Alias(String),
    Anchor(String),
    Tag(RawTag),
    Scalar { value: String, plain: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Directive {
    /// `%YAML`, with the major version as written.
    Yaml(String),
    /// `%TAG` with its handle and prefix.
    Tag(String, String),
    /// Anything else. YAML says to ignore it.
    Other,
}

impl TokenKind {
    /// The name used in error messages (`Token.id`), quoted as Python shows it.
    pub(crate) fn id(&self) -> String {
        repr_str(match self {
            Self::StreamStart => "<stream start>",
            Self::StreamEnd => "<stream end>",
            Self::Directive(_) => "<directive>",
            Self::DocumentStart => "<document start>",
            Self::DocumentEnd => "<document end>",
            Self::BlockSequenceStart => "<block sequence start>",
            Self::BlockMappingStart => "<block mapping start>",
            Self::BlockEnd => "<block end>",
            Self::FlowSequenceStart => "[",
            Self::FlowSequenceEnd => "]",
            Self::FlowMappingStart => "{",
            Self::FlowMappingEnd => "}",
            Self::Key => "?",
            Self::Value => ":",
            Self::BlockEntry => "-",
            Self::FlowEntry => ",",
            Self::Alias(_) => "<alias>",
            Self::Anchor(_) => "<anchor>",
            Self::Tag(_) => "<tag>",
            Self::Scalar { .. } => "<scalar>",
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) start: Mark,
    pub(crate) end: Mark,
}

/// A place where a key without `?` may have started.
#[derive(Debug)]
struct SimpleKey {
    token_number: usize,
    required: bool,
    mark: Mark,
}

/// NUL, blanks and line breaks: what ends a word.
fn is_space_or_end(ch: char) -> bool {
    matches!(ch, '\0' | ' ' | '\t') || is_break(ch)
}

/// The same without the tab, where PyYAML does not expect one.
fn is_blank_or_end(ch: char) -> bool {
    matches!(ch, '\0' | ' ') || is_break(ch)
}

fn is_break(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn is_break_or_end(ch: char) -> bool {
    ch == '\0' || is_break(ch)
}

fn is_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_')
}

fn error(problem: impl Into<String>, mark: Mark) -> Box<Problem> {
    Problem::new(YamlErrorKind::Scanner, problem, mark)
}

#[derive(Debug)]
pub(crate) struct Scanner {
    reader: Reader,
    done: bool,
    flow_level: usize,
    tokens: VecDeque<Token>,
    tokens_taken: usize,
    /// Indentation of the open block collection, `None` outside any (-1 in PyYAML).
    indent: Option<usize>,
    indents: Vec<Option<usize>>,
    allow_simple_key: bool,
    possible_simple_keys: BTreeMap<usize, SimpleKey>,
}

impl Scanner {
    pub(crate) fn new(reader: Reader) -> Self {
        let mark = reader.mark();
        Self {
            reader,
            done: false,
            flow_level: 0,
            tokens: VecDeque::from([Token {
                kind: TokenKind::StreamStart,
                start: mark,
                end: mark,
            }]),
            tokens_taken: 0,
            indent: None,
            indents: Vec::new(),
            allow_simple_key: true,
            possible_simple_keys: BTreeMap::new(),
        }
    }

    pub(crate) fn buffer(&self) -> &[char] {
        self.reader.buffer()
    }

    /// The next token. After the last one this stays at the end of the stream.
    pub(crate) fn peek(&mut self) -> Scan<&Token> {
        while self.need_more_tokens()? {
            self.fetch_more_tokens()?;
        }
        if self.tokens.is_empty() {
            let mark = self.reader.mark();
            self.push(TokenKind::StreamEnd, mark, mark);
        }
        Ok(&self.tokens[0])
    }

    pub(crate) fn next(&mut self) -> Scan<Token> {
        let token = self.peek()?.clone();
        self.tokens.pop_front();
        self.tokens_taken += 1;
        Ok(token)
    }

    fn push(&mut self, kind: TokenKind, start: Mark, end: Mark) {
        self.tokens.push_back(Token { kind, start, end });
    }

    fn need_more_tokens(&mut self) -> Scan<bool> {
        if self.done {
            return Ok(false);
        }
        if self.tokens.is_empty() {
            return Ok(true);
        }
        // The current token may turn out to be a key, so look further.
        self.stale_possible_simple_keys()?;
        let nearest = self
            .possible_simple_keys
            .values()
            .map(|key| key.token_number)
            .min();
        Ok(nearest == Some(self.tokens_taken))
    }

    fn fetch_more_tokens(&mut self) -> Scan<()> {
        self.scan_to_next_token();
        self.stale_possible_simple_keys()?;
        self.unwind_indent(Some(self.reader.column()));

        let ch = self.reader.peek(0);
        let flow = self.flow_level > 0;
        match ch {
            '\0' => self.fetch_stream_end(),
            '%' if self.reader.column() == 0 => self.fetch_directive(),
            '-' if self.at_document_marker("---") => {
                self.fetch_document_indicator(TokenKind::DocumentStart)
            }
            '.' if self.at_document_marker("...") => {
                self.fetch_document_indicator(TokenKind::DocumentEnd)
            }
            '[' => self.fetch_flow_collection_start(TokenKind::FlowSequenceStart),
            '{' => self.fetch_flow_collection_start(TokenKind::FlowMappingStart),
            ']' => self.fetch_flow_collection_end(TokenKind::FlowSequenceEnd),
            '}' => self.fetch_flow_collection_end(TokenKind::FlowMappingEnd),
            ',' => self.fetch_flow_entry(),
            '-' if is_space_or_end(self.reader.peek(1)) => self.fetch_block_entry(),
            '?' if flow || is_space_or_end(self.reader.peek(1)) => self.fetch_key(),
            ':' if flow || is_space_or_end(self.reader.peek(1)) => self.fetch_value(),
            '*' | '&' => {
                self.save_possible_simple_key()?;
                self.allow_simple_key = false;
                let token = self.scan_anchor()?;
                self.tokens.push_back(token);
                Ok(())
            }
            '!' => {
                self.save_possible_simple_key()?;
                self.allow_simple_key = false;
                let token = self.scan_tag()?;
                self.tokens.push_back(token);
                Ok(())
            }
            '|' | '>' if !flow => {
                // A key may follow a block scalar.
                self.allow_simple_key = true;
                self.remove_possible_simple_key()?;
                let token = self.scan_block_scalar(ch == '>')?;
                self.tokens.push_back(token);
                Ok(())
            }
            '\'' | '"' => {
                self.save_possible_simple_key()?;
                self.allow_simple_key = false;
                let token = self.scan_flow_scalar(ch)?;
                self.tokens.push_back(token);
                Ok(())
            }
            _ if self.check_plain() => {
                self.save_possible_simple_key()?;
                // `scan_plain` sets this again when it stops at the start of a line.
                self.allow_simple_key = false;
                let token = self.scan_plain();
                self.tokens.push_back(token);
                Ok(())
            }
            _ => Err(error(
                format!(
                    "found character {} that cannot start any token",
                    repr_char(ch)
                ),
                self.reader.mark(),
            )
            .within("while scanning for the next token", None)),
        }
    }

    // ---- simple keys ----------------------------------------------------

    /// Drop places that can no longer be keys: a key stays on one line and below 1024
    /// characters.
    fn stale_possible_simple_keys(&mut self) -> Scan<()> {
        let (line, index) = (self.reader.line(), self.reader.index());
        let stale = |key: &SimpleKey| key.mark.line != line || index - key.mark.index > 1024;
        if let Some(key) = self
            .possible_simple_keys
            .values()
            .find(|key| key.required && stale(key))
        {
            return Err(self.missing_colon(key));
        }
        self.possible_simple_keys.retain(|_, key| !stale(key));
        Ok(())
    }

    fn save_possible_simple_key(&mut self) -> Scan<()> {
        let required = self.flow_level == 0 && self.indent == Some(self.reader.column());
        if self.allow_simple_key {
            self.remove_possible_simple_key()?;
            self.possible_simple_keys.insert(
                self.flow_level,
                SimpleKey {
                    token_number: self.tokens_taken + self.tokens.len(),
                    required,
                    mark: self.reader.mark(),
                },
            );
        }
        Ok(())
    }

    fn remove_possible_simple_key(&mut self) -> Scan<()> {
        if let Some(key) = self.possible_simple_keys.remove(&self.flow_level) {
            if key.required {
                return Err(self.missing_colon(&key));
            }
        }
        Ok(())
    }

    fn missing_colon(&self, key: &SimpleKey) -> Box<Problem> {
        error("could not find expected ':'", self.reader.mark())
            .within("while scanning a simple key", key.mark)
    }

    // ---- indentation ----------------------------------------------------

    fn unwind_indent(&mut self, column: Option<usize>) {
        // Indentation does not matter inside brackets.
        if self.flow_level > 0 {
            return;
        }
        // `None` is below every column, like -1.
        while self.indent > column {
            let mark = self.reader.mark();
            self.indent = self.indents.pop().flatten();
            self.push(TokenKind::BlockEnd, mark, mark);
        }
    }

    fn add_indent(&mut self, column: usize) -> bool {
        if self.indent < Some(column) {
            self.indents.push(self.indent);
            self.indent = Some(column);
            return true;
        }
        false
    }

    // ---- fetchers -------------------------------------------------------

    fn fetch_stream_end(&mut self) -> Scan<()> {
        self.unwind_indent(None);
        self.remove_possible_simple_key()?;
        self.allow_simple_key = false;
        self.possible_simple_keys.clear();
        let mark = self.reader.mark();
        self.push(TokenKind::StreamEnd, mark, mark);
        self.done = true;
        Ok(())
    }

    fn fetch_directive(&mut self) -> Scan<()> {
        self.unwind_indent(None);
        self.remove_possible_simple_key()?;
        self.allow_simple_key = false;
        let token = self.scan_directive()?;
        self.tokens.push_back(token);
        Ok(())
    }

    fn fetch_document_indicator(&mut self, kind: TokenKind) -> Scan<()> {
        self.unwind_indent(None);
        // No block collection can start on the line of a document marker.
        self.remove_possible_simple_key()?;
        self.allow_simple_key = false;
        self.push_indicator(kind, 3);
        Ok(())
    }

    fn push_indicator(&mut self, kind: TokenKind, length: usize) {
        let start = self.reader.mark();
        self.reader.forward(length);
        let end = self.reader.mark();
        self.push(kind, start, end);
    }

    fn fetch_flow_collection_start(&mut self, kind: TokenKind) -> Scan<()> {
        self.save_possible_simple_key()?;
        self.flow_level += 1;
        self.allow_simple_key = true;
        self.push_indicator(kind, 1);
        Ok(())
    }

    fn fetch_flow_collection_end(&mut self, kind: TokenKind) -> Scan<()> {
        self.remove_possible_simple_key()?;
        // PyYAML counts below zero for a stray bracket, and its parser then refuses the
        // token. The parser here refuses it too, before the level is used again.
        self.flow_level = self.flow_level.saturating_sub(1);
        self.allow_simple_key = false;
        self.push_indicator(kind, 1);
        Ok(())
    }

    fn fetch_flow_entry(&mut self) -> Scan<()> {
        self.allow_simple_key = true;
        self.remove_possible_simple_key()?;
        self.push_indicator(TokenKind::FlowEntry, 1);
        Ok(())
    }

    fn fetch_block_entry(&mut self) -> Scan<()> {
        if self.flow_level == 0 {
            if !self.allow_simple_key {
                return Err(error(
                    "sequence entries are not allowed here",
                    self.reader.mark(),
                ));
            }
            self.start_block(TokenKind::BlockSequenceStart);
        }
        // Inside brackets this is an error that the parser reports.
        self.allow_simple_key = true;
        self.remove_possible_simple_key()?;
        self.push_indicator(TokenKind::BlockEntry, 1);
        Ok(())
    }

    fn fetch_key(&mut self) -> Scan<()> {
        if self.flow_level == 0 {
            if !self.allow_simple_key {
                return Err(error(
                    "mapping keys are not allowed here",
                    self.reader.mark(),
                ));
            }
            self.start_block(TokenKind::BlockMappingStart);
        }
        self.allow_simple_key = self.flow_level == 0;
        self.remove_possible_simple_key()?;
        self.push_indicator(TokenKind::Key, 1);
        Ok(())
    }

    fn start_block(&mut self, kind: TokenKind) {
        if self.add_indent(self.reader.column()) {
            let mark = self.reader.mark();
            self.push(kind, mark, mark);
        }
    }

    fn fetch_value(&mut self) -> Scan<()> {
        if let Some(key) = self.possible_simple_keys.remove(&self.flow_level) {
            let position = key.token_number - self.tokens_taken;
            let at_key = |kind| Token {
                kind,
                start: key.mark,
                end: key.mark,
            };
            self.tokens.insert(position, at_key(TokenKind::Key));
            // The key may also be the first one of a new block mapping.
            if self.flow_level == 0 && self.add_indent(key.mark.column) {
                self.tokens
                    .insert(position, at_key(TokenKind::BlockMappingStart));
            }
            // Two keys cannot follow each other.
            self.allow_simple_key = false;
        } else {
            if self.flow_level == 0 {
                if !self.allow_simple_key {
                    return Err(error(
                        "mapping values are not allowed here",
                        self.reader.mark(),
                    ));
                }
                self.start_block(TokenKind::BlockMappingStart);
            }
            self.allow_simple_key = self.flow_level == 0;
            self.remove_possible_simple_key()?;
        }
        self.push_indicator(TokenKind::Value, 1);
        Ok(())
    }

    // ---- checks ---------------------------------------------------------

    fn at_document_marker(&self, marker: &str) -> bool {
        self.reader.column() == 0 && self.document_marker_follows(marker)
    }

    fn document_marker_follows(&self, marker: &str) -> bool {
        self.reader.starts_with(marker) && is_space_or_end(self.reader.peek(3))
    }

    fn document_separator_follows(&self) -> bool {
        self.document_marker_follows("---") || self.document_marker_follows("...")
    }

    fn check_plain(&self) -> bool {
        let ch = self.reader.peek(0);
        let indicator = "-?:,[]{}#&*!|>'\"%@`".contains(ch);
        if !is_space_or_end(ch) && !indicator {
            return true;
        }
        !is_space_or_end(self.reader.peek(1))
            && (ch == '-' || (self.flow_level == 0 && matches!(ch, '?' | ':')))
    }

    // ---- scanners -------------------------------------------------------

    fn skip_spaces(&mut self) {
        while self.reader.peek(0) == ' ' {
            self.reader.forward(1);
        }
    }

    fn skip_comment(&mut self) {
        if self.reader.peek(0) == '#' {
            self.skip_line();
        }
    }

    fn skip_line(&mut self) {
        while !is_break_or_end(self.reader.peek(0)) {
            self.reader.forward(1);
        }
    }

    fn take(&mut self, length: usize) -> String {
        let text = self.reader.prefix(length);
        self.reader.forward(length);
        text
    }

    /// How many of the next characters satisfy `wanted`.
    fn count(&self, wanted: impl Fn(char) -> bool) -> usize {
        let mut length = 0;
        while wanted(self.reader.peek(length)) {
            length += 1;
        }
        length
    }

    fn scan_to_next_token(&mut self) {
        if self.reader.index() == 0 && self.reader.peek(0) == '\u{feff}' {
            self.reader.forward(1);
        }
        loop {
            self.skip_spaces();
            self.skip_comment();
            if self.scan_line_break().is_none() {
                return;
            }
            if self.flow_level == 0 {
                self.allow_simple_key = true;
            }
        }
    }

    fn scan_directive(&mut self) -> Scan<Token> {
        const CONTEXT: &str = "while scanning a directive";
        let start = self.reader.mark();
        self.reader.forward(1);
        let name = self.scan_word(CONTEXT, start, is_blank_or_end)?;
        let directive = match name.as_str() {
            "YAML" => {
                self.skip_spaces();
                let major = self.scan_yaml_directive_number(start)?;
                self.expect(CONTEXT, start, "a digit or '.'", |ch| ch == '.')?;
                self.reader.forward(1);
                self.scan_yaml_directive_number(start)?;
                self.expect(CONTEXT, start, "a digit or ' '", is_blank_or_end)?;
                Directive::Yaml(major)
            }
            "TAG" => {
                self.skip_spaces();
                let handle = self.scan_tag_handle("directive", start)?;
                self.expect(CONTEXT, start, "' '", |ch| ch == ' ')?;
                self.skip_spaces();
                let prefix = self.scan_tag_uri("directive", start)?;
                self.expect(CONTEXT, start, "' '", is_blank_or_end)?;
                Directive::Tag(handle, prefix)
            }
            _ => Directive::Other,
        };
        let end = self.reader.mark();
        if directive == Directive::Other {
            self.skip_line();
        }
        self.scan_rest_of_line(CONTEXT, start)?;
        Ok(Token {
            kind: TokenKind::Directive(directive),
            start,
            end,
        })
    }

    /// Letters, digits, `-` and `_`, followed by something that may end the word.
    fn scan_word(
        &mut self,
        context: &str,
        start: Mark,
        may_follow: impl Fn(char) -> bool,
    ) -> Scan<String> {
        const WANTED: &str = "alphabetic or numeric character";
        let length = self.count(is_word);
        if length == 0 {
            return Err(self.unexpected(context, start, WANTED, 0));
        }
        let word = self.take(length);
        self.expect(context, start, WANTED, may_follow)?;
        Ok(word)
    }

    fn unexpected(&self, context: &str, start: Mark, wanted: &str, ahead: usize) -> Box<Problem> {
        error(
            format!(
                "expected {wanted}, but found {}",
                repr_char(self.reader.peek(ahead))
            ),
            self.reader.mark(),
        )
        .within(context, start)
    }

    /// Refuse the next character unless it is acceptable. It is not consumed.
    fn expect(
        &self,
        context: &str,
        start: Mark,
        wanted: &str,
        acceptable: impl Fn(char) -> bool,
    ) -> Scan<()> {
        if acceptable(self.reader.peek(0)) {
            Ok(())
        } else {
            Err(self.unexpected(context, start, wanted, 0))
        }
    }

    fn scan_yaml_directive_number(&mut self, start: Mark) -> Scan<String> {
        let length = self.count(|ch| ch.is_ascii_digit());
        if length == 0 {
            return Err(self.unexpected("while scanning a directive", start, "a digit", 0));
        }
        Ok(self.take(length))
    }

    /// Spaces, a comment and the line break after a directive or a block scalar header.
    fn scan_rest_of_line(&mut self, context: &str, start: Mark) -> Scan<()> {
        self.skip_spaces();
        self.skip_comment();
        self.expect(context, start, "a comment or a line break", is_break_or_end)?;
        self.scan_line_break();
        Ok(())
    }

    fn scan_anchor(&mut self) -> Scan<Token> {
        let start = self.reader.mark();
        let alias = self.reader.peek(0) == '*';
        let context = if alias {
            "while scanning an alias"
        } else {
            "while scanning an anchor"
        };
        self.reader.forward(1);
        let name = self.scan_word(context, start, |ch| {
            is_space_or_end(ch) || "?:,]}%@`".contains(ch)
        })?;
        Ok(Token {
            kind: if alias {
                TokenKind::Alias(name)
            } else {
                TokenKind::Anchor(name)
            },
            start,
            end: self.reader.mark(),
        })
    }

    fn scan_tag(&mut self) -> Scan<Token> {
        let start = self.reader.mark();
        let next = self.reader.peek(1);
        let tag = if next == '<' {
            self.reader.forward(2);
            let suffix = self.scan_tag_uri("tag", start)?;
            self.expect("while parsing a tag", start, "'>'", |ch| ch == '>')?;
            self.reader.forward(1);
            (None, suffix)
        } else if is_space_or_end(next) {
            self.reader.forward(1);
            (None, "!".to_owned())
        } else {
            let mut ahead = 1;
            while !is_blank_or_end(self.reader.peek(ahead)) && self.reader.peek(ahead) != '!' {
                ahead += 1;
            }
            let handle = if self.reader.peek(ahead) == '!' {
                self.scan_tag_handle("tag", start)?
            } else {
                self.reader.forward(1);
                "!".to_owned()
            };
            (Some(handle), self.scan_tag_uri("tag", start)?)
        };
        self.expect("while scanning a tag", start, "' '", is_blank_or_end)?;
        Ok(Token {
            kind: TokenKind::Tag(tag),
            start,
            end: self.reader.mark(),
        })
    }

    fn scan_tag_handle(&mut self, name: &str, start: Mark) -> Scan<String> {
        let context = format!("while scanning a {name}");
        self.expect(&context, start, "'!'", |ch| ch == '!')?;
        let mut length = 1;
        if self.reader.peek(length) != ' ' {
            while is_word(self.reader.peek(length)) {
                length += 1;
            }
            if self.reader.peek(length) != '!' {
                self.reader.forward(length);
                return Err(self.unexpected(&context, start, "'!'", 0));
            }
            length += 1;
        }
        Ok(self.take(length))
    }

    fn scan_tag_uri(&mut self, name: &str, start: Mark) -> Scan<String> {
        let mut uri = String::new();
        let mut empty = true;
        loop {
            let length =
                self.count(|ch| is_word(ch) || (ch != '%' && ";/?:@&=+$,.!~*'()[]".contains(ch)));
            empty &= length == 0;
            uri.push_str(&self.take(length));
            if self.reader.peek(0) != '%' {
                break;
            }
            empty = false;
            uri.push_str(&self.scan_uri_escapes(name, start)?);
        }
        if empty {
            return Err(self.unexpected(&format!("while parsing a {name}"), start, "URI", 0));
        }
        Ok(uri)
    }

    fn scan_uri_escapes(&mut self, name: &str, start: Mark) -> Scan<String> {
        let context = format!("while scanning a {name}");
        let mark = self.reader.mark();
        let mut bytes = Vec::new();
        while self.reader.peek(0) == '%' {
            self.reader.forward(1);
            let mut byte = 0;
            for ahead in 0..2 {
                let Some(digit) = hex_digit(self.reader.peek(ahead)) else {
                    return Err(self.unexpected(
                        &context,
                        start,
                        "URI escape sequence of 2 hexadecimal numbers",
                        ahead,
                    ));
                };
                byte = byte << 4 | digit;
            }
            bytes.push(byte);
            self.reader.forward(2);
        }
        String::from_utf8(bytes)
            .map_err(|problem| error(describe_utf8_error(&problem), mark).within(context, start))
    }

    fn scan_block_scalar(&mut self, folded: bool) -> Scan<Token> {
        const CONTEXT: &str = "while scanning a block scalar";
        let start = self.reader.mark();
        self.reader.forward(1);
        let (chomping, increment) = self.scan_block_scalar_indicators(start)?;
        self.scan_rest_of_line(CONTEXT, start)?;

        let min_indent = self.indent.map_or(1, |indent| indent + 1);
        let (indent, mut breaks, mut end);
        if let Some(increment) = increment {
            indent = min_indent + increment - 1;
            (breaks, end) = self.scan_block_scalar_breaks(indent);
        } else {
            let max_indent;
            (breaks, max_indent, end) = self.scan_block_scalar_indentation();
            indent = min_indent.max(max_indent);
        }

        let mut value = String::new();
        let mut line_break = None;
        while self.reader.column() == indent && self.reader.peek(0) != '\0' {
            value.push_str(&breaks);
            let starts_with_text = !matches!(self.reader.peek(0), ' ' | '\t');
            let length = self.count(|ch| !is_break_or_end(ch));
            value.push_str(&self.take(length));
            line_break = self.scan_line_break();
            (breaks, end) = self.scan_block_scalar_breaks(indent);
            if self.reader.column() != indent || self.reader.peek(0) == '\0' {
                break;
            }
            // Folding joins lines of text, and keeps the breaks around indented lines.
            if folded
                && line_break == Some('\n')
                && starts_with_text
                && !matches!(self.reader.peek(0), ' ' | '\t')
            {
                if breaks.is_empty() {
                    value.push(' ');
                }
            } else {
                value.extend(line_break);
            }
        }
        if chomping != Some(Chomping::Strip) {
            value.extend(line_break);
        }
        if chomping == Some(Chomping::Keep) {
            value.push_str(&breaks);
        }
        Ok(Token {
            kind: TokenKind::Scalar {
                value,
                plain: false,
            },
            start,
            end,
        })
    }

    fn scan_block_scalar_indicators(
        &mut self,
        start: Mark,
    ) -> Scan<(Option<Chomping>, Option<usize>)> {
        const CONTEXT: &str = "while scanning a block scalar";
        let mut chomping = self.scan_chomping();
        let mut increment = None;
        if let Some(digit) = self.reader.peek(0).to_digit(10) {
            if digit == 0 {
                return Err(error(
                    "expected indentation indicator in the range 1-9, but found 0",
                    self.reader.mark(),
                )
                .within(CONTEXT, start));
            }
            increment = Some(digit as usize);
            self.reader.forward(1);
            if chomping.is_none() {
                chomping = self.scan_chomping();
            }
        }
        self.expect(
            CONTEXT,
            start,
            "chomping or indentation indicators",
            is_blank_or_end,
        )?;
        Ok((chomping, increment))
    }

    fn scan_chomping(&mut self) -> Option<Chomping> {
        let chomping = match self.reader.peek(0) {
            '+' => Chomping::Keep,
            '-' => Chomping::Strip,
            _ => return None,
        };
        self.reader.forward(1);
        Some(chomping)
    }

    /// Blank lines before the first line of text, and the deepest indentation seen.
    fn scan_block_scalar_indentation(&mut self) -> (String, usize, Mark) {
        let mut breaks = String::new();
        let mut max_indent = 0;
        let mut end = self.reader.mark();
        loop {
            if let Some(line_break) = self.scan_line_break() {
                breaks.push(line_break);
                end = self.reader.mark();
            } else if self.reader.peek(0) == ' ' {
                self.reader.forward(1);
                max_indent = max_indent.max(self.reader.column());
            } else {
                return (breaks, max_indent, end);
            }
        }
    }

    fn scan_block_scalar_breaks(&mut self, indent: usize) -> (String, Mark) {
        let mut breaks = String::new();
        let mut end = self.reader.mark();
        loop {
            while self.reader.column() < indent && self.reader.peek(0) == ' ' {
                self.reader.forward(1);
            }
            let Some(line_break) = self.scan_line_break() else {
                return (breaks, end);
            };
            breaks.push(line_break);
            end = self.reader.mark();
        }
    }

    fn scan_flow_scalar(&mut self, quote: char) -> Scan<Token> {
        let double = quote == '"';
        let start = self.reader.mark();
        self.reader.forward(1);
        let mut value = String::new();
        self.scan_flow_scalar_non_spaces(double, start, &mut value)?;
        while self.reader.peek(0) != quote {
            self.scan_flow_scalar_spaces(start, &mut value)?;
            self.scan_flow_scalar_non_spaces(double, start, &mut value)?;
        }
        self.reader.forward(1);
        Ok(Token {
            kind: TokenKind::Scalar {
                value,
                plain: false,
            },
            start,
            end: self.reader.mark(),
        })
    }

    fn scan_flow_scalar_non_spaces(
        &mut self,
        double: bool,
        start: Mark,
        value: &mut String,
    ) -> Scan<()> {
        loop {
            let length = self.count(|ch| !is_space_or_end(ch) && !matches!(ch, '\'' | '"' | '\\'));
            value.push_str(&self.take(length));
            match self.reader.peek(0) {
                '\'' if !double && self.reader.peek(1) == '\'' => {
                    value.push('\'');
                    self.reader.forward(2);
                }
                '\\' if double => {
                    self.reader.forward(1);
                    self.scan_escape(start, value)?;
                }
                ch @ '\'' if double => {
                    value.push(ch);
                    self.reader.forward(1);
                }
                ch @ ('"' | '\\') if !double => {
                    value.push(ch);
                    self.reader.forward(1);
                }
                _ => return Ok(()),
            }
        }
    }

    /// What follows a backslash in a double-quoted scalar.
    fn scan_escape(&mut self, start: Mark, value: &mut String) -> Scan<()> {
        const CONTEXT: &str = "while scanning a double-quoted scalar";
        let ch = self.reader.peek(0);
        let digits = match ch {
            'x' => 2,
            'u' => 4,
            'U' => 8,
            _ if is_break(ch) => {
                self.scan_line_break();
                value.push_str(&self.scan_flow_scalar_breaks(start)?);
                return Ok(());
            }
            _ => {
                let Some(replacement) = escape_replacement(ch) else {
                    return Err(error(
                        format!("found unknown escape character {}", repr_char(ch)),
                        self.reader.mark(),
                    )
                    .within(CONTEXT, start));
                };
                value.push(replacement);
                self.reader.forward(1);
                return Ok(());
            }
        };
        self.reader.forward(1);
        let mut code = 0_u32;
        for ahead in 0..digits {
            let Some(digit) = hex_digit(self.reader.peek(ahead)) else {
                let wanted = format!("escape sequence of {digits} hexadecimal numbers");
                return Err(self.unexpected(CONTEXT, start, &wanted, ahead));
            };
            code = code << 4 | u32::from(digit);
        }
        // Python would keep half of a surrogate pair as a character. Such a text cannot be
        // written to a file or sent to a program, so it is refused here.
        let Some(character) = char::from_u32(code) else {
            return Err(Problem::new(
                YamlErrorKind::Value,
                format!("the escape sequence for #x{code:x} is not a character"),
                self.reader.mark(),
            )
            .within(CONTEXT, start));
        };
        value.push(character);
        self.reader.forward(digits);
        Ok(())
    }

    fn scan_flow_scalar_spaces(&mut self, start: Mark, value: &mut String) -> Scan<()> {
        let length = self.count(|ch| matches!(ch, ' ' | '\t'));
        let spaces = self.take(length);
        if self.reader.peek(0) == '\0' {
            return Err(error("found unexpected end of stream", self.reader.mark())
                .within("while scanning a quoted scalar", start));
        }
        if let Some(line_break) = self.scan_line_break() {
            let breaks = self.scan_flow_scalar_breaks(start)?;
            fold(line_break, &breaks, value);
        } else {
            value.push_str(&spaces);
        }
        Ok(())
    }

    fn scan_flow_scalar_breaks(&mut self, start: Mark) -> Scan<String> {
        let mut breaks = String::new();
        loop {
            if self.document_separator_follows() {
                return Err(
                    error("found unexpected document separator", self.reader.mark())
                        .within("while scanning a quoted scalar", start),
                );
            }
            while matches!(self.reader.peek(0), ' ' | '\t') {
                self.reader.forward(1);
            }
            match self.scan_line_break() {
                Some(line_break) => breaks.push(line_break),
                None => return Ok(breaks),
            }
        }
    }

    fn scan_plain(&mut self) -> Token {
        let start = self.reader.mark();
        let mut end = start;
        let indent = self.indent.map_or(0, |indent| indent + 1);
        let flow = self.flow_level > 0;
        let mut value = String::new();
        let mut spaces = String::new();
        while self.reader.peek(0) != '#' {
            let mut length = 0;
            loop {
                let ch = self.reader.peek(length);
                let next = self.reader.peek(length + 1);
                if is_space_or_end(ch)
                    || (ch == ':' && (is_space_or_end(next) || (flow && ",[]{}".contains(next))))
                    || (flow && ",?[]{}".contains(ch))
                {
                    break;
                }
                length += 1;
            }
            if length == 0 {
                break;
            }
            self.allow_simple_key = false;
            value.push_str(&spaces);
            value.push_str(&self.take(length));
            end = self.reader.mark();
            spaces = self.scan_plain_spaces();
            if spaces.is_empty()
                || self.reader.peek(0) == '#'
                || (!flow && self.reader.column() < indent)
            {
                break;
            }
        }
        Token {
            kind: TokenKind::Scalar { value, plain: true },
            start,
            end,
        }
    }

    /// White space inside a plain scalar; empty when the scalar ends here.
    fn scan_plain_spaces(&mut self) -> String {
        let length = self.count(|ch| ch == ' ');
        let spaces = self.take(length);
        let Some(line_break) = self.scan_line_break() else {
            return spaces;
        };
        self.allow_simple_key = true;
        if self.document_separator_follows() {
            return String::new();
        }
        let mut breaks = String::new();
        loop {
            if self.reader.peek(0) == ' ' {
                self.reader.forward(1);
            } else if let Some(line_break) = self.scan_line_break() {
                breaks.push(line_break);
                if self.document_separator_follows() {
                    return String::new();
                }
            } else {
                break;
            }
        }
        let mut folded = String::new();
        fold(line_break, &breaks, &mut folded);
        folded
    }

    /// Consume one line break. All kinds become `\n`, except the two Unicode separators.
    fn scan_line_break(&mut self) -> Option<char> {
        let ch = self.reader.peek(0);
        if !is_break(ch) {
            return None;
        }
        let pair = self.reader.starts_with("\r\n");
        self.reader.forward(if pair { 2 } else { 1 });
        Some(match ch {
            '\u{2028}' | '\u{2029}' => ch,
            _ => '\n',
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chomping {
    Keep,
    Strip,
}

/// One line break becomes a space, and further ones stay.
fn fold(line_break: char, breaks: &str, value: &mut String) {
    if line_break != '\n' {
        value.push(line_break);
    } else if breaks.is_empty() {
        value.push(' ');
    }
    value.push_str(breaks);
}

fn hex_digit(ch: char) -> Option<u8> {
    ch.to_digit(16).and_then(|digit| u8::try_from(digit).ok())
}

fn escape_replacement(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '\0',
        'a' => '\u{7}',
        'b' => '\u{8}',
        't' | '\t' => '\t',
        'n' => '\n',
        'v' => '\u{b}',
        'f' => '\u{c}',
        'r' => '\r',
        'e' => '\u{1b}',
        ' ' => ' ',
        '"' => '"',
        '\\' => '\\',
        '/' => '/',
        'N' => '\u{85}',
        '_' => '\u{a0}',
        'L' => '\u{2028}',
        'P' => '\u{2029}',
        _ => return None,
    })
}

/// The reason in the words of Python's decoder.
fn describe_utf8_error(problem: &std::string::FromUtf8Error) -> String {
    let (at, bytes) = (problem.utf8_error().valid_up_to(), problem.as_bytes());
    let Some(length) = problem.utf8_error().error_len() else {
        let last = bytes.len() - 1;
        return if at == last {
            format!(
                "'utf-8' codec can't decode byte 0x{:02x} in position {at}: unexpected end of data",
                bytes[at]
            )
        } else {
            format!(
                "'utf-8' codec can't decode bytes in position {at}-{last}: unexpected end of data"
            )
        };
    };
    let reason = if matches!(bytes[at], 0xc2..=0xf4) {
        "invalid continuation byte"
    } else {
        "invalid start byte"
    };
    if length == 1 {
        format!(
            "'utf-8' codec can't decode byte 0x{:02x} in position {at}: {reason}",
            bytes[at]
        )
    } else {
        format!(
            "'utf-8' codec can't decode bytes in position {at}-{}: {reason}",
            at + length - 1
        )
    }
}
