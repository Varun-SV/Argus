//! Nodes to values (`yaml/constructor.py`, the safe loader).
//!
//! Only plain data comes out of this. A tag that names anything else is refused, so a
//! project file cannot make Argus create objects or run code.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::compose::{Content, Document, MAX_DEPTH, Node, NodeId};
use super::error::{Mark, Problem, YamlErrorKind};
use super::resolve::{Tag, Time, Timestamp, Zone};
use super::value::{Date, DateTime, Mapping, Offset, Value};
use crate::python::{Integer, float_from_str, repr_str};

type Build<T> = Result<T, Box<Problem>>;

/// Most keys that the `<<` of one document may copy. A chain of merges copies every key
/// again at every step.
const MAX_MERGED_KEYS: usize = 1_000_000;

/// Most places of a whole number in base 60.
const MAX_BASE_60_PLACES: usize = 1000;

/// Index of a value that is being built.
type ValueId = usize;

/// Entries that `<<` brings in, each key of the file once.
#[derive(Debug, Default)]
struct Merge {
    entries: Vec<(NodeId, NodeId)>,
    keys: HashSet<NodeId>,
}

/// A value whose parts are still references to other values.
#[derive(Debug)]
enum Draft {
    Done(Value),
    Sequence(Vec<ValueId>),
    Mapping(Vec<(ValueId, ValueId)>),
    Set(Vec<ValueId>),
    Pairs(Vec<(ValueId, ValueId)>),
}

fn error(problem: impl Into<String>, mark: Mark) -> Box<Problem> {
    Problem::new(YamlErrorKind::Constructor, problem, mark)
}

fn wrong_value(problem: impl Into<String>, mark: Mark) -> Box<Problem> {
    Problem::new(YamlErrorKind::Value, problem, mark)
}

pub(crate) fn construct(document: Document) -> Build<Value> {
    let root = document.root;
    let mut builder = Builder {
        flattened: vec![false; document.nodes.len()],
        nodes: document.nodes,
        drafts: Vec::new(),
        built: HashMap::new(),
        waiting: Vec::new(),
        merged: 0,
    };
    let root = builder.object(root)?;
    // PyYAML fills collections level by level. With several mistakes in one file, this
    // order decides which one is reported.
    while !builder.waiting.is_empty() {
        for (node, draft) in std::mem::take(&mut builder.waiting) {
            builder.fill(node, draft)?;
        }
    }
    builder.finish(root)
}

#[derive(Debug)]
struct Builder {
    nodes: Vec<Node>,
    /// Mappings whose `<<` entries are resolved.
    flattened: Vec<bool>,
    drafts: Vec<Draft>,
    built: HashMap<NodeId, ValueId>,
    /// Collections that exist but have no content yet.
    waiting: Vec<(NodeId, ValueId)>,
    merged: usize,
}

impl Builder {
    fn object(&mut self, id: NodeId) -> Build<ValueId> {
        if let Some(value) = self.built.get(&id) {
            return Ok(*value);
        }
        let draft = match &self.nodes[id].tag {
            Tag::Omap | Tag::Pairs => Draft::Pairs(Vec::new()),
            Tag::Set => Draft::Set(Vec::new()),
            Tag::Seq => Draft::Sequence(Vec::new()),
            Tag::Map => Draft::Mapping(Vec::new()),
            _ => Draft::Done(self.scalar(id)?),
        };
        let value = self.drafts.len();
        if !matches!(draft, Draft::Done(_)) {
            self.waiting.push((id, value));
        }
        self.drafts.push(draft);
        self.built.insert(id, value);
        Ok(value)
    }

    fn scalar(&self, id: NodeId) -> Build<Value> {
        let Node { tag, start, .. } = &self.nodes[id];
        if matches!(tag, Tag::Merge | Tag::Value | Tag::Unknown(_)) {
            return Err(error(
                format!(
                    "could not determine a constructor for the tag {}",
                    repr_str(&tag.uri())
                ),
                *start,
            ));
        }
        let text = self.scalar_text(id)?;
        let wrong = |problem: String| wrong_value(problem, *start);
        Ok(match tag {
            Tag::Null => Value::Null,
            Tag::Bool => match text.to_lowercase().as_str() {
                "yes" | "true" | "on" => Value::Bool(true),
                "no" | "false" | "off" => Value::Bool(false),
                _ => return Err(wrong(format!("{} is not true or false", repr_str(text)))),
            },
            Tag::Int => {
                // Every place multiplies the whole number so far.
                let octal = text.trim_start_matches(['-', '+', '_']).starts_with('0');
                if !octal && text.matches(':').count() >= MAX_BASE_60_PLACES {
                    return Err(Problem::new(
                        YamlErrorKind::Constructor,
                        format!("exceeded maximum ({MAX_BASE_60_PLACES}) places"),
                        None,
                    )
                    .within("while constructing a sexagesimal int", *start));
                }
                Value::Int(int(text).map_err(wrong)?)
            }
            Tag::Float => {
                let value = float(text).map_err(wrong)?;
                // Python finds a NaN among the keys of a mapping only if it is the same
                // object. PyYAML has one for `.nan`; `!!float nan` makes a new one. Here
                // the bits that a NaN has to spare tell them apart.
                let made_anew = value.is_nan() && !text.to_lowercase().ends_with(".nan");
                let mark = u64::try_from(id + 1).unwrap_or(0);
                Value::Float(if made_anew {
                    f64::from_bits(f64::NAN.to_bits() | mark)
                } else {
                    value
                })
            }
            Tag::Binary => Value::Bytes(
                binary(text)
                    .map_err(|problem| error(problem, *start))?
                    .into(),
            ),
            Tag::Timestamp => timestamp(text).map_err(wrong)?,
            _ => Value::Str(text.into()),
        })
    }

    /// The text of a scalar, or of the `=` entry that stands for a whole mapping.
    fn scalar_text(&self, mut id: NodeId) -> Build<&str> {
        // A mapping that is its own default value would go round for ever.
        for _ in 0..=self.nodes.len() {
            let Node { start, content, .. } = &self.nodes[id];
            let default = match content {
                Content::Scalar(text) => return Ok(text),
                Content::Sequence(_) => None,
                Content::Mapping(entries) => entries
                    .iter()
                    .find(|(key, _)| self.nodes[*key].tag == Tag::Value),
            };
            let Some((_, value)) = default else {
                return Err(error(
                    format!("expected a scalar node, but found {}", content.id()),
                    *start,
                ));
            };
            id = *value;
        }
        Err(self.circular(id))
    }

    fn circular(&self, id: NodeId) -> Box<Problem> {
        Problem::new(
            YamlErrorKind::Limit,
            "a value contains itself",
            self.nodes[id].start,
        )
    }

    fn fill(&mut self, id: NodeId, value: ValueId) -> Build<()> {
        let draft = match &self.drafts[value] {
            Draft::Done(_) => return Ok(()),
            Draft::Sequence(_) => {
                let Content::Sequence(items) = &self.nodes[id].content else {
                    return Err(self.expected("sequence", id));
                };
                let items = items.clone();
                Draft::Sequence(
                    items
                        .into_iter()
                        .map(|item| self.object(item))
                        .collect::<Build<_>>()?,
                )
            }
            Draft::Mapping(_) => Draft::Mapping(self.mapping(id)?),
            Draft::Set(_) => {
                let entries = self.mapping(id)?;
                Draft::Set(entries.into_iter().map(|(key, _)| key).collect())
            }
            Draft::Pairs(_) => Draft::Pairs(self.pairs(id)?),
        };
        self.drafts[value] = draft;
        Ok(())
    }

    fn expected(&self, wanted: &str, id: NodeId) -> Box<Problem> {
        let Node { start, content, .. } = &self.nodes[id];
        error(
            format!("expected a {wanted} node, but found {}", content.id()),
            *start,
        )
    }

    fn mapping(&mut self, id: NodeId) -> Build<Vec<(ValueId, ValueId)>> {
        self.flatten(id, 0)?;
        let Content::Mapping(entries) = &self.nodes[id].content else {
            return Err(self.expected("mapping", id));
        };
        let mut pairs = Vec::with_capacity(entries.len());
        for (key_node, value_node) in entries.clone() {
            let key = self.object(key_node)?;
            if !matches!(self.drafts[key], Draft::Done(_)) {
                return Err(error("found unhashable key", self.nodes[key_node].start)
                    .within("while constructing a mapping", self.nodes[id].start));
            }
            pairs.push((key, self.object(value_node)?));
        }
        Ok(pairs)
    }

    /// Replace `<<` entries by the keys that they bring in. Keys of the mapping itself
    /// come last and therefore win. Of two `<<` in one mapping, the second counts.
    fn flatten(&mut self, id: NodeId, depth: usize) -> Build<()> {
        if self.flattened[id] {
            return Ok(());
        }
        let Content::Mapping(entries) = &self.nodes[id].content else {
            return Ok(());
        };
        if depth > MAX_DEPTH {
            return Err(Problem::new(
                YamlErrorKind::Limit,
                format!("merge keys follow each other for more than {MAX_DEPTH} levels"),
                self.nodes[id].start,
            ));
        }
        let entries = entries.clone();
        let mut own = Vec::with_capacity(entries.len());
        let mut sources: Vec<(String, NodeId)> = Vec::new();
        for (key, value) in entries {
            match self.nodes[key].tag {
                Tag::Merge => {
                    let Content::Scalar(name) = &self.nodes[key].content else {
                        return Err(wrong_value(
                            "a merge key must be text",
                            self.nodes[key].start,
                        ));
                    };
                    match sources.iter_mut().find(|(other, _)| other == name) {
                        Some(source) => source.1 = value,
                        None => sources.push((name.clone(), value)),
                    }
                }
                Tag::Value => {
                    self.nodes[key].tag = Tag::Str;
                    own.push((key, value));
                }
                _ => own.push((key, value)),
            }
        }
        if !sources.is_empty() {
            // A mapping that merges itself finds its own keys here, without the `<<`.
            self.nodes[id].content = Content::Mapping(own.clone());
            let mut merge = Merge::default();
            for (_, source) in sources {
                self.merge_from(id, source, depth, &mut merge)?;
            }
            merge.entries.append(&mut own);
            self.nodes[id].content = Content::Mapping(merge.entries);
        }
        self.flattened[id] = true;
        Ok(())
    }

    fn merge_from(
        &mut self,
        id: NodeId,
        source: NodeId,
        depth: usize,
        merge: &mut Merge,
    ) -> Build<()> {
        let refuse = |builder: &Self, wanted: &str, found: NodeId| {
            error(
                format!(
                    "expected a {wanted} for merging, but found {}",
                    builder.nodes[found].content.id()
                ),
                builder.nodes[found].start,
            )
            .within("while constructing a mapping", builder.nodes[id].start)
        };
        let sources = match &self.nodes[source].content {
            Content::Mapping(_) => vec![source],
            // The first mapping of the list wins, so it goes last.
            Content::Sequence(items) => items.iter().rev().copied().collect(),
            Content::Scalar(_) => return Err(refuse(self, "mapping or list of mappings", source)),
        };
        for source in sources {
            if !matches!(self.nodes[source].content, Content::Mapping(_)) {
                return Err(refuse(self, "mapping", source));
            }
            self.flatten(source, depth + 1)?;
            let Content::Mapping(entries) = &self.nodes[source].content else {
                continue;
            };
            self.merged += entries.len();
            if self.merged > MAX_MERGED_KEYS {
                return Err(Problem::new(
                    YamlErrorKind::Limit,
                    format!("merge keys add up to more than {MAX_MERGED_KEYS} entries"),
                    self.nodes[id].start,
                ));
            }
            for entry in entries {
                if merge.keys.insert(entry.0) {
                    merge.entries.push(*entry);
                }
            }
        }
        Ok(())
    }

    /// `!!omap` and `!!pairs`: a list of mappings with one entry each.
    fn pairs(&mut self, id: NodeId) -> Build<Vec<(ValueId, ValueId)>> {
        let Node {
            tag,
            start,
            content,
        } = &self.nodes[id];
        let (context, start) = (
            if *tag == Tag::Omap {
                "while constructing an ordered map"
            } else {
                "while constructing pairs"
            },
            *start,
        );
        let Content::Sequence(items) = content else {
            return Err(error(
                format!("expected a sequence, but found {}", content.id()),
                start,
            )
            .within(context, start));
        };
        let mut pairs = Vec::with_capacity(items.len());
        for item in items.clone() {
            let Node {
                start: item_start,
                content,
                ..
            } = &self.nodes[item];
            let problem = match content {
                Content::Mapping(entries) => {
                    if let [(key, value)] = entries[..] {
                        let key = self.object(key)?;
                        pairs.push((key, self.object(value)?));
                        continue;
                    }
                    format!(
                        "expected a single mapping item, but found {} items",
                        entries.len()
                    )
                }
                other => format!("expected a mapping of length 1, but found {}", other.id()),
            };
            return Err(error(problem, *item_start).within(context, start));
        }
        Ok(pairs)
    }

    /// Put the finished parts together, innermost first.
    fn finish(self, root: ValueId) -> Build<Value> {
        let starts: HashMap<ValueId, NodeId> = self
            .built
            .iter()
            .map(|(node, value)| (*value, *node))
            .collect();
        let mut done: Vec<Option<Value>> = vec![None; self.drafts.len()];
        let mut depth = vec![0; self.drafts.len()];
        let mut open = vec![false; self.drafts.len()];
        let mut stack = vec![root];
        while let Some(&id) = stack.last() {
            if done[id].is_some() {
                stack.pop();
                continue;
            }
            let parts = self.drafts[id].parts();
            if open[id] {
                // Every part is finished, unless one of them contains this value.
                let Some(value) = self.drafts[id].assemble(&done) else {
                    return Err(self.circular(starts[&id]));
                };
                done[id] = Some(value);
                if !matches!(self.drafts[id], Draft::Done(_)) {
                    // Aliases can nest values that lie side by side in the file.
                    depth[id] = 1 + parts.iter().map(|part| depth[*part]).max().unwrap_or(0);
                    if depth[id] > MAX_DEPTH {
                        return Err(Problem::new(
                            YamlErrorKind::Limit,
                            format!("values are nested deeper than {MAX_DEPTH} levels"),
                            self.nodes[starts[&id]].start,
                        ));
                    }
                }
                stack.pop();
                continue;
            }
            open[id] = true;
            for part in parts {
                if done[part].is_none() {
                    if open[part] {
                        return Err(self.circular(starts[&part]));
                    }
                    stack.push(part);
                }
            }
        }
        done.swap_remove(root)
            .ok_or_else(|| self.circular(starts[&root]))
    }
}

impl Draft {
    fn parts(&self) -> Vec<ValueId> {
        match self {
            Self::Done(_) => Vec::new(),
            Self::Sequence(items) | Self::Set(items) => items.clone(),
            Self::Mapping(pairs) | Self::Pairs(pairs) => pairs
                .iter()
                .flat_map(|(key, value)| [*key, *value])
                .collect(),
        }
    }

    fn assemble(&self, done: &[Option<Value>]) -> Option<Value> {
        let all = |items: &[ValueId]| -> Option<Arc<[Value]>> {
            items.iter().map(|item| done[*item].clone()).collect()
        };
        let pair =
            |(key, value): &(ValueId, ValueId)| Some((done[*key].clone()?, done[*value].clone()?));
        Some(match self {
            Self::Done(value) => value.clone(),
            Self::Sequence(items) => Value::Seq(all(items)?),
            Self::Mapping(pairs) => Value::Map(Arc::new(
                pairs.iter().map(pair).collect::<Option<Mapping>>()?,
            )),
            Self::Set(items) => {
                let keys: Mapping = items
                    .iter()
                    .map(|item| Some((done[*item].clone()?, Value::Null)))
                    .collect::<Option<_>>()?;
                Value::Set(keys.iter().map(|(key, _)| key.clone()).collect())
            }
            Self::Pairs(pairs) => Value::Pairs(pairs.iter().map(pair).collect::<Option<_>>()?),
        })
    }
}

// ---- scalars -----------------------------------------------------------------

fn int(text: &str) -> Result<Integer, String> {
    let text = text.replace('_', "");
    let (negative, number) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(&text)),
    };
    let value = if let Some(digits) = number.strip_prefix("0b") {
        Integer::from_python_str_radix(digits, 2)
    } else if let Some(digits) = number.strip_prefix("0x") {
        Integer::from_python_str_radix(digits, 16)
    } else if number.starts_with('0') {
        Integer::from_python_str_radix(number, 8)
    } else if number.contains(':') {
        return sexagesimal(number).map(|value| if negative { value.negated() } else { value });
    } else {
        Integer::from_python_str(number)
    }
    .map_err(|problem| problem.to_string())?;
    Ok(if negative { value.negated() } else { value })
}

/// Hours, minutes and seconds, or any other number of places in base 60.
fn sexagesimal(text: &str) -> Result<Integer, String> {
    let parts = text
        .split(':')
        .map(Integer::from_python_str)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|problem| problem.to_string())?;
    let small = parts.iter().try_fold(0_i128, |total, part| {
        total.checked_mul(60)?.checked_add(part.as_i64()?.into())
    });
    if let Some(total) = small {
        return Integer::from_python_str(&total.to_string()).map_err(|problem| problem.to_string());
    }
    let mut total = Integer::default();
    for (index, part) in parts.into_iter().enumerate() {
        match part.as_i64().and_then(|part| u32::try_from(part).ok()) {
            _ if index == 0 => total = part,
            Some(part) => total.multiply_add(60, part),
            // Only `!!int` can lead here, with a sign inside the number.
            None => return Err(format!("{} is too large", repr_str(text))),
        }
    }
    Ok(total)
}

fn float(text: &str) -> Result<f64, String> {
    let text = text.replace('_', "").to_lowercase();
    let (sign, number) = match text.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, text.strip_prefix('+').unwrap_or(&text)),
    };
    let parse = |text: &str| float_from_str(text).map_err(|problem| problem.to_string());
    let value = match number {
        ".inf" => f64::INFINITY,
        ".nan" => return Ok(f64::NAN),
        _ if number.contains(':') => {
            // Added from the smallest part on, as Python does, so that rounding agrees.
            let mut total = 0.0;
            let mut base = 1.0;
            for part in number.rsplit(':') {
                total += parse(part)? * base;
                base *= 60.0;
            }
            total
        }
        _ => parse(number)?,
    };
    Ok(sign * value)
}

fn timestamp(text: &str) -> Result<Value, String> {
    // A block scalar ends in a line break, which `$` in PyYAML's pattern allows.
    let Some(parts) = Timestamp::parse(text.strip_suffix('\n').unwrap_or(text)) else {
        return Err(format!("{} is not a date", repr_str(text)));
    };
    let number = |digits: &str| digits.parse::<u16>().unwrap_or(u16::MAX);
    let small = |digits: &str| digits.parse::<u8>().unwrap_or(u8::MAX);
    let date = Date::new(number(parts.year), small(parts.month), small(parts.day))?;
    let Some(Time {
        hour,
        minute,
        second,
        fraction,
        zone,
    }) = parts.time
    else {
        return Ok(Value::Date(date));
    };
    let offset = match zone {
        None => None,
        Some(Zone::Utc) => Some(Offset { minutes: 0 }),
        Some(Zone::Offset {
            west,
            hours,
            minutes,
        }) => {
            let minutes = i32::from(small(hours)) * 60 + i32::from(small(minutes));
            if minutes >= 24 * 60 {
                return Err("the distance from UTC must be less than 24 hours".to_owned());
            }
            Some(Offset {
                minutes: if west { -minutes } else { minutes },
            })
        }
    };
    let limited = |digits: &str, name: &str, most: u8| {
        let value = small(digits);
        if value > most {
            Err(format!("{name} must be in 0..{most}"))
        } else {
            Ok(value)
        }
    };
    let microsecond = format!("{fraction:0<6.6}");
    Ok(Value::DateTime(DateTime {
        date,
        hour: limited(hour, "hour", 23)?,
        minute: limited(minute, "minute", 59)?,
        second: limited(second, "second", 59)?,
        microsecond: microsecond.parse().unwrap_or(0),
        offset,
    }))
}

/// Base64 as Python's `base64.decodebytes` reads it: characters that don't belong there are
/// skipped, and padding counts only at the end (older Pythons stop at the first padding).
fn binary(text: &str) -> Result<Vec<u8>, String> {
    if let Some(start) = text.chars().position(|ch| !ch.is_ascii()) {
        let foreign: Vec<char> = text
            .chars()
            .skip(start)
            .take_while(|ch| !ch.is_ascii())
            .collect();
        let which = match foreign[..] {
            [ch] => {
                let code = u32::from(ch);
                let escape = match code {
                    0..=0xff => format!("\\x{code:02x}"),
                    0x100..=0xffff => format!("\\u{code:04x}"),
                    _ => format!("\\U{code:08x}"),
                };
                format!("character '{escape}' in position {start}")
            }
            _ => format!(
                "characters in position {start}-{}",
                start + foreign.len() - 1
            ),
        };
        return Err(format!(
            "failed to convert base64 data into ascii: 'ascii' codec can't encode {which}: \
             ordinal not in range(128)"
        ));
    }
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut digits, mut padding, mut rest) = (0_usize, 0_usize, 0_u8);
    for byte in text.bytes() {
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += usize::from(digits % 4 >= 2);
                continue;
            }
            _ => continue,
        };
        padding = 0;
        match digits % 4 {
            0 => {}
            1 => bytes.push(rest << 2 | digit >> 4),
            2 => bytes.push(rest << 4 | digit >> 2),
            _ => bytes.push(rest << 6 | digit),
        }
        rest = digit;
        digits += 1;
    }
    match digits % 4 {
        0 => Ok(bytes),
        1 => Err(format!(
            "failed to decode base64 data: Invalid base64-encoded string: number of data \
             characters ({digits}) cannot be 1 more than a multiple of 4"
        )),
        quad if quad + padding >= 4 => Ok(bytes),
        _ => Err("failed to decode base64 data: Incorrect padding".to_owned()),
    }
}
