//! Tokens to events (`yaml/parser.py`).

use std::collections::HashMap;

use super::error::{Mark, Problem, YamlErrorKind};
use super::scanner::{Directive, RawTag, Scanner, Token, TokenKind};
use crate::python::repr_str;

type Parse<T> = Result<T, Box<Problem>>;

/// One piece of structure, with the place where it starts.
#[derive(Debug, Clone)]
pub(crate) struct Event {
    pub(crate) kind: EventKind,
    pub(crate) start: Mark,
}

#[derive(Debug, Clone)]
pub(crate) enum EventKind {
    StreamStart,
    StreamEnd,
    DocumentStart,
    DocumentEnd,
    Alias(String),
    Scalar {
        properties: Properties,
        value: String,
        /// Written without quotes, so that it may be a number, a date and so on.
        plain: bool,
    },
    SequenceStart(Properties),
    SequenceEnd,
    MappingStart(Properties),
    MappingEnd,
}

/// Anchor and resolved tag in front of a node.
#[derive(Debug, Clone, Default)]
pub(crate) struct Properties {
    pub(crate) anchor: Option<String>,
    pub(crate) tag: Option<String>,
}

/// What the parser expects next. The names are those of PyYAML's `parse_*` methods.
#[derive(Debug, Clone, Copy)]
enum State {
    StreamStart,
    ImplicitDocumentStart,
    DocumentStart,
    DocumentEnd,
    DocumentContent,
    BlockNode,
    BlockSequenceEntry { first: bool },
    IndentlessSequenceEntry,
    BlockMappingKey { first: bool },
    BlockMappingValue,
    FlowSequenceEntry { first: bool },
    FlowSequenceEntryMappingKey,
    FlowSequenceEntryMappingValue,
    FlowSequenceEntryMappingEnd,
    FlowMappingKey { first: bool },
    FlowMappingValue,
    FlowMappingEmptyValue,
    End,
}

/// Where a node stands, which decides what it may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Flow,
    Block,
    /// A mapping key or value, where a list may stand without further indentation.
    BlockOrIndentless,
}

const YAML_TAGS: &str = "tag:yaml.org,2002:";

#[derive(Debug)]
pub(crate) struct Parser {
    scanner: Scanner,
    current: Option<Event>,
    state: State,
    states: Vec<State>,
    marks: Vec<Mark>,
    tag_handles: HashMap<String, String>,
}

fn error(problem: impl Into<String>, mark: Mark) -> Box<Problem> {
    Problem::new(YamlErrorKind::Parser, problem, mark)
}

fn empty_scalar(mark: Mark) -> Event {
    Event {
        kind: EventKind::Scalar {
            properties: Properties::default(),
            value: String::new(),
            plain: true,
        },
        start: mark,
    }
}

impl Parser {
    pub(crate) fn new(scanner: Scanner) -> Self {
        Self {
            scanner,
            current: None,
            state: State::StreamStart,
            states: Vec::new(),
            marks: Vec::new(),
            tag_handles: HashMap::new(),
        }
    }

    pub(crate) fn buffer(&self) -> &[char] {
        self.scanner.buffer()
    }

    pub(crate) fn peek(&mut self) -> Parse<&Event> {
        let event = match self.current.take() {
            Some(event) => event,
            None => self.step()?,
        };
        Ok(self.current.insert(event))
    }

    pub(crate) fn next(&mut self) -> Parse<Event> {
        match self.current.take() {
            Some(event) => Ok(event),
            None => self.step(),
        }
    }

    fn step(&mut self) -> Parse<Event> {
        match self.state {
            State::StreamStart => {
                let token = self.scanner.next()?;
                self.state = State::ImplicitDocumentStart;
                Ok(event(EventKind::StreamStart, token.start))
            }
            State::ImplicitDocumentStart => self.implicit_document_start(),
            State::DocumentStart => self.document_start(),
            State::DocumentEnd => self.document_end(),
            State::DocumentContent => self.document_content(),
            State::BlockNode => self.node(Place::Block),
            State::BlockSequenceEntry { first } => self.block_sequence_entry(first),
            State::IndentlessSequenceEntry => self.indentless_sequence_entry(),
            State::BlockMappingKey { first } => self.block_mapping_key(first),
            State::BlockMappingValue => self.block_mapping_value(),
            State::FlowSequenceEntry { first } => self.flow_sequence_entry(first),
            State::FlowSequenceEntryMappingKey => {
                let token = self.scanner.next()?;
                self.flow_node_or_empty(
                    token.end,
                    |kind| {
                        matches!(
                            kind,
                            TokenKind::Value | TokenKind::FlowEntry | TokenKind::FlowSequenceEnd
                        )
                    },
                    State::FlowSequenceEntryMappingValue,
                )
            }
            State::FlowSequenceEntryMappingValue => self.flow_value(
                |kind| matches!(kind, TokenKind::FlowEntry | TokenKind::FlowSequenceEnd),
                State::FlowSequenceEntryMappingEnd,
            ),
            State::FlowSequenceEntryMappingEnd => {
                self.state = State::FlowSequenceEntry { first: false };
                Ok(event(EventKind::MappingEnd, self.scanner.peek()?.start))
            }
            State::FlowMappingKey { first } => self.flow_mapping_key(first),
            State::FlowMappingValue => self.flow_value(
                |kind| matches!(kind, TokenKind::FlowEntry | TokenKind::FlowMappingEnd),
                State::FlowMappingKey { first: false },
            ),
            State::FlowMappingEmptyValue => {
                self.state = State::FlowMappingKey { first: false };
                Ok(empty_scalar(self.scanner.peek()?.start))
            }
            State::End => Ok(event(EventKind::StreamEnd, self.scanner.peek()?.start)),
        }
    }

    fn next_is(&mut self, wanted: impl Fn(&TokenKind) -> bool) -> Parse<bool> {
        Ok(wanted(&self.scanner.peek()?.kind))
    }

    fn pop_state(&mut self) {
        self.state = self.states.pop().unwrap_or(State::End);
    }

    fn end_collection(&mut self, kind: EventKind) -> Parse<Event> {
        let token = self.scanner.next()?;
        self.pop_state();
        self.marks.pop();
        Ok(event(kind, token.start))
    }

    /// The error that the innermost collection cannot go on with the next token.
    fn unexpected(&mut self, context: &str, wanted: &str) -> Parse<Box<Problem>> {
        let opened = self.marks.last().copied();
        let token = self.scanner.peek()?;
        Ok(error(format!("{wanted} {}", token.kind.id()), token.start).within(context, opened))
    }

    // ---- documents ------------------------------------------------------

    fn implicit_document_start(&mut self) -> Parse<Event> {
        if self.next_is(|kind| {
            matches!(
                kind,
                TokenKind::Directive(_) | TokenKind::DocumentStart | TokenKind::StreamEnd
            )
        })? {
            return self.document_start();
        }
        self.tag_handles = default_tag_handles();
        self.states.push(State::DocumentEnd);
        self.state = State::BlockNode;
        Ok(event(EventKind::DocumentStart, self.scanner.peek()?.start))
    }

    fn document_start(&mut self) -> Parse<Event> {
        while self.next_is(|kind| *kind == TokenKind::DocumentEnd)? {
            self.scanner.next()?;
        }
        let start = self.scanner.peek()?.start;
        if self.next_is(|kind| *kind == TokenKind::StreamEnd)? {
            self.scanner.next()?;
            self.state = State::End;
            return Ok(event(EventKind::StreamEnd, start));
        }
        self.process_directives()?;
        let token = self.scanner.peek()?;
        if token.kind != TokenKind::DocumentStart {
            return Err(error(
                format!("expected '<document start>', but found {}", token.kind.id()),
                token.start,
            ));
        }
        self.scanner.next()?;
        self.states.push(State::DocumentEnd);
        self.state = State::DocumentContent;
        Ok(event(EventKind::DocumentStart, start))
    }

    fn document_end(&mut self) -> Parse<Event> {
        let start = self.scanner.peek()?.start;
        if self.next_is(|kind| *kind == TokenKind::DocumentEnd)? {
            self.scanner.next()?;
        }
        self.state = State::DocumentStart;
        Ok(event(EventKind::DocumentEnd, start))
    }

    fn document_content(&mut self) -> Parse<Event> {
        if self.next_is(|kind| {
            matches!(
                kind,
                TokenKind::Directive(_)
                    | TokenKind::DocumentStart
                    | TokenKind::DocumentEnd
                    | TokenKind::StreamEnd
            )
        })? {
            self.pop_state();
            return Ok(empty_scalar(self.scanner.peek()?.start));
        }
        self.node(Place::Block)
    }

    fn process_directives(&mut self) -> Parse<()> {
        let mut version_seen = false;
        self.tag_handles.clear();
        while self.next_is(|kind| matches!(kind, TokenKind::Directive(_)))? {
            let token = self.scanner.next()?;
            match token.kind {
                TokenKind::Directive(Directive::Yaml(major)) => {
                    if version_seen {
                        return Err(error("found duplicate YAML directive", token.start));
                    }
                    if major.trim_start_matches('0') != "1" {
                        return Err(error(
                            "found incompatible YAML document (version 1.* is required)",
                            token.start,
                        ));
                    }
                    version_seen = true;
                }
                TokenKind::Directive(Directive::Tag(handle, prefix)) => {
                    if self.tag_handles.contains_key(&handle) {
                        return Err(error(
                            format!("duplicate tag handle {}", repr_str(&handle)),
                            token.start,
                        ));
                    }
                    self.tag_handles.insert(handle, prefix);
                }
                _ => {}
            }
        }
        for (handle, prefix) in default_tag_handles() {
            self.tag_handles.entry(handle).or_insert(prefix);
        }
        Ok(())
    }

    // ---- nodes ----------------------------------------------------------

    fn node(&mut self, place: Place) -> Parse<Event> {
        if self.next_is(|kind| matches!(kind, TokenKind::Alias(_)))? {
            let token = self.scanner.next()?;
            self.pop_state();
            let TokenKind::Alias(name) = token.kind else {
                return Ok(empty_scalar(token.start)); // not reached: checked above
            };
            return Ok(event(EventKind::Alias(name), token.start));
        }

        let (properties, start) = self.properties()?;
        let has_properties = properties.anchor.is_some() || properties.tag.is_some();
        let token = self.scanner.peek()?;
        let start = start.unwrap_or(token.start);
        let block = place != Place::Flow;
        let kind = match &token.kind {
            TokenKind::BlockEntry if place == Place::BlockOrIndentless => {
                self.state = State::IndentlessSequenceEntry;
                EventKind::SequenceStart(properties)
            }
            TokenKind::Scalar { .. } => {
                let token = self.scanner.next()?;
                self.pop_state();
                let TokenKind::Scalar { value, plain } = token.kind else {
                    return Ok(empty_scalar(token.start)); // not reached: checked above
                };
                // A lone `!` asks for the type that the text itself suggests.
                let plain =
                    (plain && properties.tag.is_none()) || properties.tag.as_deref() == Some("!");
                EventKind::Scalar {
                    properties,
                    value,
                    plain,
                }
            }
            TokenKind::FlowSequenceStart => {
                self.state = State::FlowSequenceEntry { first: true };
                EventKind::SequenceStart(properties)
            }
            TokenKind::FlowMappingStart => {
                self.state = State::FlowMappingKey { first: true };
                EventKind::MappingStart(properties)
            }
            TokenKind::BlockSequenceStart if block => {
                self.state = State::BlockSequenceEntry { first: true };
                EventKind::SequenceStart(properties)
            }
            TokenKind::BlockMappingStart if block => {
                self.state = State::BlockMappingKey { first: true };
                EventKind::MappingStart(properties)
            }
            _ if has_properties => {
                // A tag or an anchor alone stands for an empty value.
                self.pop_state();
                let plain = properties.tag.as_deref().is_none_or(|tag| tag == "!");
                EventKind::Scalar {
                    properties,
                    value: String::new(),
                    plain,
                }
            }
            other => {
                let node = if block { "block" } else { "flow" };
                return Err(error(
                    format!("expected the node content, but found {}", other.id()),
                    token.start,
                )
                .within(format!("while parsing a {node} node"), start));
            }
        };
        Ok(event(kind, start))
    }

    /// An anchor and a tag in either order, and where the first of them is.
    fn properties(&mut self) -> Parse<(Properties, Option<Mark>)> {
        let mut anchor = None;
        let mut tag: Option<(RawTag, Mark)> = None;
        let mut start = None;
        // Once both are found, nothing more is read: the next mistake comes after theirs.
        while anchor.is_none() || tag.is_none() {
            match &self.scanner.peek()?.kind {
                TokenKind::Anchor(_) if anchor.is_none() => {}
                TokenKind::Tag(_) if tag.is_none() => {}
                _ => break,
            }
            let Token {
                kind, start: mark, ..
            } = self.scanner.next()?;
            start.get_or_insert(mark);
            match kind {
                TokenKind::Anchor(name) => anchor = Some(name),
                TokenKind::Tag(raw) => tag = Some((raw, mark)),
                _ => {}
            }
        }
        let tag = match tag {
            None => None,
            Some(((None, suffix), _)) => Some(suffix),
            Some(((Some(handle), suffix), mark)) => {
                let Some(prefix) = self.tag_handles.get(&handle) else {
                    return Err(error(
                        format!("found undefined tag handle {}", repr_str(&handle)),
                        mark,
                    )
                    .within("while parsing a node", start));
                };
                Some(format!("{prefix}{suffix}"))
            }
        };
        Ok((Properties { anchor, tag }, start))
    }

    /// A node, unless the next token shows that it was left out.
    fn block_node_or_empty(
        &mut self,
        place: Place,
        empty_at: Mark,
        left_out: impl Fn(&TokenKind) -> bool,
        then: State,
    ) -> Parse<Event> {
        if self.next_is(left_out)? {
            self.state = then;
            Ok(empty_scalar(empty_at))
        } else {
            self.states.push(then);
            self.node(place)
        }
    }

    fn flow_node_or_empty(
        &mut self,
        empty_at: Mark,
        left_out: impl Fn(&TokenKind) -> bool,
        then: State,
    ) -> Parse<Event> {
        self.block_node_or_empty(Place::Flow, empty_at, left_out, then)
    }

    // ---- block collections ----------------------------------------------

    fn open_collection(&mut self, first: bool) -> Parse<()> {
        if first {
            let token = self.scanner.next()?;
            self.marks.push(token.start);
        }
        Ok(())
    }

    fn block_sequence_entry(&mut self, first: bool) -> Parse<Event> {
        self.open_collection(first)?;
        if self.next_is(|kind| *kind == TokenKind::BlockEntry)? {
            let token = self.scanner.next()?;
            return self.block_node_or_empty(
                Place::Block,
                token.end,
                |kind| matches!(kind, TokenKind::BlockEntry | TokenKind::BlockEnd),
                State::BlockSequenceEntry { first: false },
            );
        }
        if !self.next_is(|kind| *kind == TokenKind::BlockEnd)? {
            return Err(self.unexpected(
                "while parsing a block collection",
                "expected <block end>, but found",
            )?);
        }
        self.end_collection(EventKind::SequenceEnd)
    }

    fn indentless_sequence_entry(&mut self) -> Parse<Event> {
        if self.next_is(|kind| *kind == TokenKind::BlockEntry)? {
            let token = self.scanner.next()?;
            return self.block_node_or_empty(
                Place::Block,
                token.end,
                |kind| {
                    matches!(
                        kind,
                        TokenKind::BlockEntry
                            | TokenKind::Key
                            | TokenKind::Value
                            | TokenKind::BlockEnd
                    )
                },
                State::IndentlessSequenceEntry,
            );
        }
        self.pop_state();
        Ok(event(EventKind::SequenceEnd, self.scanner.peek()?.start))
    }

    fn block_mapping_key(&mut self, first: bool) -> Parse<Event> {
        self.open_collection(first)?;
        if self.next_is(|kind| *kind == TokenKind::Key)? {
            let token = self.scanner.next()?;
            return self.block_node_or_empty(
                Place::BlockOrIndentless,
                token.end,
                is_key_value_or_end,
                State::BlockMappingValue,
            );
        }
        if !self.next_is(|kind| *kind == TokenKind::BlockEnd)? {
            return Err(self.unexpected(
                "while parsing a block mapping",
                "expected <block end>, but found",
            )?);
        }
        self.end_collection(EventKind::MappingEnd)
    }

    fn block_mapping_value(&mut self) -> Parse<Event> {
        const THEN: State = State::BlockMappingKey { first: false };
        if self.next_is(|kind| *kind == TokenKind::Value)? {
            let token = self.scanner.next()?;
            return self.block_node_or_empty(
                Place::BlockOrIndentless,
                token.end,
                is_key_value_or_end,
                THEN,
            );
        }
        self.state = THEN;
        Ok(empty_scalar(self.scanner.peek()?.start))
    }

    // ---- flow collections -----------------------------------------------

    fn flow_sequence_entry(&mut self, first: bool) -> Parse<Event> {
        self.open_collection(first)?;
        let at_end = |kind: &TokenKind| *kind == TokenKind::FlowSequenceEnd;
        if !self.next_is(at_end)? {
            if !first {
                self.flow_separator("while parsing a flow sequence", ']')?;
            }
            if self.next_is(|kind| *kind == TokenKind::Key)? {
                // `[key: value]` is a list with a mapping in it.
                self.state = State::FlowSequenceEntryMappingKey;
                let start = self.scanner.peek()?.start;
                return Ok(event(EventKind::MappingStart(Properties::default()), start));
            }
            if !self.next_is(at_end)? {
                self.states.push(State::FlowSequenceEntry { first: false });
                return self.node(Place::Flow);
            }
        }
        self.end_collection(EventKind::SequenceEnd)
    }

    fn flow_mapping_key(&mut self, first: bool) -> Parse<Event> {
        self.open_collection(first)?;
        let at_end = |kind: &TokenKind| *kind == TokenKind::FlowMappingEnd;
        if !self.next_is(at_end)? {
            if !first {
                self.flow_separator("while parsing a flow mapping", '}')?;
            }
            if self.next_is(|kind| *kind == TokenKind::Key)? {
                let token = self.scanner.next()?;
                return self.flow_node_or_empty(
                    token.end,
                    |kind| {
                        matches!(
                            kind,
                            TokenKind::Value | TokenKind::FlowEntry | TokenKind::FlowMappingEnd
                        )
                    },
                    State::FlowMappingValue,
                );
            }
            if !self.next_is(at_end)? {
                self.states.push(State::FlowMappingEmptyValue);
                return self.node(Place::Flow);
            }
        }
        self.end_collection(EventKind::MappingEnd)
    }

    fn flow_separator(&mut self, context: &str, close: char) -> Parse<()> {
        if self.next_is(|kind| *kind == TokenKind::FlowEntry)? {
            self.scanner.next()?;
            return Ok(());
        }
        Err(self.unexpected(context, &format!("expected ',' or '{close}', but got"))?)
    }

    fn flow_value(&mut self, left_out: impl Fn(&TokenKind) -> bool, then: State) -> Parse<Event> {
        if self.next_is(|kind| *kind == TokenKind::Value)? {
            let token = self.scanner.next()?;
            return self.flow_node_or_empty(token.end, left_out, then);
        }
        self.state = then;
        Ok(empty_scalar(self.scanner.peek()?.start))
    }
}

fn event(kind: EventKind, start: Mark) -> Event {
    Event { kind, start }
}

fn is_key_value_or_end(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Key | TokenKind::Value | TokenKind::BlockEnd
    )
}

fn default_tag_handles() -> HashMap<String, String> {
    HashMap::from([
        ("!".to_owned(), "!".to_owned()),
        ("!!".to_owned(), YAML_TAGS.to_owned()),
    ])
}
