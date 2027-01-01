//! Events to nodes, with aliases and types resolved (`yaml/composer.py`, `yaml/resolver.py`).

use std::collections::HashMap;

use super::error::{Mark, Problem, YamlErrorKind};
use super::parser::{EventKind, Parser, Properties};
use super::resolve::{Tag, resolve_plain};
use crate::python::repr_str;

/// Deepest nesting accepted. PyYAML gives up at about 490 levels, which would need more
/// stack than the main thread has on Windows.
pub(crate) const MAX_DEPTH: usize = 200;

/// Index of a node in [`Document::nodes`]. An alias is the index of its anchor's node.
pub(crate) type NodeId = usize;

#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) tag: Tag,
    pub(crate) start: Mark,
    pub(crate) content: Content,
}

#[derive(Debug)]
pub(crate) enum Content {
    Scalar(String),
    Sequence(Vec<NodeId>),
    Mapping(Vec<(NodeId, NodeId)>),
}

impl Content {
    /// The name in error messages (`Node.id`).
    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::Scalar(_) => "scalar",
            Self::Sequence(_) => "sequence",
            Self::Mapping(_) => "mapping",
        }
    }
}

/// The nodes of one document and its root.
#[derive(Debug)]
pub(crate) struct Document {
    pub(crate) nodes: Vec<Node>,
    pub(crate) root: NodeId,
}

fn error(problem: impl Into<String>, mark: Mark) -> Box<Problem> {
    Problem::new(YamlErrorKind::Composer, problem, mark)
}

/// Read the only document of the stream; `None` when the stream is empty.
pub(crate) fn compose(parser: &mut Parser) -> Result<Option<Document>, Box<Problem>> {
    parser.next()?; // stream start
    let mut document = None;
    if !matches!(parser.peek()?.kind, EventKind::StreamEnd) {
        parser.next()?; // document start
        let mut composer = Composer {
            parser,
            nodes: Vec::new(),
            anchors: HashMap::new(),
        };
        let root = composer.node(0)?;
        let nodes = composer.nodes;
        parser.next()?; // document end
        document = Some(Document { nodes, root });
    }
    let event = parser.peek()?;
    if !matches!(event.kind, EventKind::StreamEnd) {
        let second = event.start;
        let first = document
            .as_ref()
            .map(|document| document.nodes[document.root].start);
        return Err(error("but found another document", second)
            .within("expected a single document in the stream", first));
    }
    Ok(document)
}

#[derive(Debug)]
struct Composer<'a> {
    parser: &'a mut Parser,
    nodes: Vec<Node>,
    anchors: HashMap<String, NodeId>,
}

impl Composer<'_> {
    fn node(&mut self, depth: usize) -> Result<NodeId, Box<Problem>> {
        let event = self.parser.next()?;
        let opens = matches!(
            event.kind,
            EventKind::SequenceStart(_) | EventKind::MappingStart(_)
        );
        if opens && depth >= MAX_DEPTH {
            return Err(Problem::new(
                YamlErrorKind::Limit,
                format!("values are nested deeper than {MAX_DEPTH} levels"),
                event.start,
            ));
        }
        match event.kind {
            EventKind::Alias(name) => self.anchors.get(&name).copied().ok_or_else(|| {
                error(
                    format!("found undefined alias {}", repr_str(&name)),
                    event.start,
                )
            }),
            EventKind::Scalar {
                properties,
                value,
                plain,
            } => {
                let tag = match given_tag(properties.tag.as_deref()) {
                    Some(tag) => tag,
                    None if plain => resolve_plain(&value),
                    None => Tag::Str,
                };
                self.add(properties.anchor, tag, event.start, Content::Scalar(value))
            }
            EventKind::SequenceStart(Properties { anchor, tag }) => {
                let tag = given_tag(tag.as_deref()).unwrap_or(Tag::Seq);
                let id = self.add(anchor, tag, event.start, Content::Sequence(Vec::new()))?;
                while !matches!(self.parser.peek()?.kind, EventKind::SequenceEnd) {
                    let item = self.node(depth + 1)?;
                    if let Content::Sequence(items) = &mut self.nodes[id].content {
                        items.push(item);
                    }
                }
                self.parser.next()?;
                Ok(id)
            }
            EventKind::MappingStart(Properties { anchor, tag }) => {
                let tag = given_tag(tag.as_deref()).unwrap_or(Tag::Map);
                let id = self.add(anchor, tag, event.start, Content::Mapping(Vec::new()))?;
                while !matches!(self.parser.peek()?.kind, EventKind::MappingEnd) {
                    let key = self.node(depth + 1)?;
                    let value = self.node(depth + 1)?;
                    if let Content::Mapping(entries) = &mut self.nodes[id].content {
                        entries.push((key, value));
                    }
                }
                self.parser.next()?;
                Ok(id)
            }
            // The parser gives a node wherever one is asked for.
            EventKind::StreamStart
            | EventKind::StreamEnd
            | EventKind::DocumentStart
            | EventKind::DocumentEnd
            | EventKind::SequenceEnd
            | EventKind::MappingEnd => Err(error("expected a value", event.start)),
        }
    }

    fn add(
        &mut self,
        anchor: Option<String>,
        tag: Tag,
        start: Mark,
        content: Content,
    ) -> Result<NodeId, Box<Problem>> {
        let id = self.nodes.len();
        if let Some(anchor) = anchor {
            if let Some(first) = self.anchors.get(&anchor) {
                return Err(error("second occurrence", start).within(
                    format!(
                        "found duplicate anchor {}; first occurrence",
                        repr_str(&anchor)
                    ),
                    self.nodes[*first].start,
                ));
            }
            self.anchors.insert(anchor, id);
        }
        self.nodes.push(Node {
            tag,
            start,
            content,
        });
        Ok(id)
    }
}

/// The tag in the file, unless it is missing or the `!` that asks for the usual type.
fn given_tag(tag: Option<&str>) -> Option<Tag> {
    tag.filter(|tag| *tag != "!").map(Tag::from_uri)
}
