//! What the newer kinds of checks look for (CHK-02 in `docs/trusted-verdicts.md`).
//!
//! The Python version doesn't know these kinds. Each is read into a form of its own before
//! anything starts, so that one that could never decide anything is refused.

use regex::Regex;
use regex_syntax::hir::{Class, ClassUnicode, ClassUnicodeRange, Hir, HirKind, Look};

use super::{Assertion, Check, GuestPath};
use crate::python::strip;
use crate::yaml::{Mapping, Value};

/// What a check of a newer kind looks for.
///
/// Upper and lower case count as the same, and so do all kinds of spaces. Only a pattern and
/// the value of a field are exact.
#[derive(Debug, Clone)]
pub enum Condition {
    /// This text is nowhere.
    NoText(String),
    /// Something is true of the elements with a name or a type.
    Elements(Which, Wanted),
    /// This pattern is found in a text.
    Pattern(Regex),
    /// A file of the project is there, and holds a text if there is one.
    File(GuestPath, Option<String>),
}

/// Which elements a check means. It has a name, a type, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Which {
    /// What they say or what describes them, or nothing.
    pub name: String,
    /// The name is all that they say. Otherwise it is a part of that.
    pub is_whole: bool,
    /// What they are, such as `Button`, or nothing.
    pub kind: String,
}

/// What should be true of the elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    /// There are so many, from the first number to the second.
    Count(u64, Option<u64>),
    /// There is one, and every one is so.
    State {
        /// It can be used.
        enabled: Option<bool>,
        /// It is ticked or switched on.
        checked: Option<bool>,
        /// It holds exactly this.
        value: Option<String>,
    },
}

impl Condition {
    /// Whether the condition says that something isn't there, or is there no more often than
    /// so. A single look can't show that, because more may be on its way (CHK-01).
    #[must_use]
    pub fn must_last(&self) -> bool {
        match self {
            Self::NoText(_) | Self::Elements(_, Wanted::Count(_, Some(_))) => true,
            Self::Elements(..) | Self::Pattern(_) | Self::File(..) => false,
        }
    }

    /// Whether the condition says that something isn't there at all.
    #[must_use]
    pub fn is_absence(&self) -> bool {
        matches!(
            self,
            Self::NoText(_) | Self::Elements(_, Wanted::Count(_, Some(0)))
        )
    }
}

const NO_TEXT: &str = "it has no text to look for, so it says nothing about the app";

impl Check {
    /// What the check looks for, if it is of a newer kind.
    ///
    /// # Errors
    /// Why it can't decide anything.
    pub fn condition(&self) -> Result<Option<Condition>, String> {
        let expected = &self.expected;
        Ok(Some(match self.assertion {
            Assertion::TextVisible
            | Assertion::WindowTitleContains
            | Assertion::ElementExists
            | Assertion::ProcessRunning
            | Assertion::DialogOpen
            | Assertion::StdoutContains
            | Assertion::StderrContains
            | Assertion::ExitCodeIs
            | Assertion::UrlContains
            | Assertion::PageTitleContains => return Ok(None),
            Assertion::TextAbsent => Condition::NoText(text_of(expected)?),
            Assertion::ElementAbsent => {
                let which = match expected {
                    Value::Map(fields) => {
                        only(fields, &["name", "name_is", "control_type"])?;
                        which(fields)?
                    }
                    name => Which {
                        name: text_of(name)?,
                        is_whole: false,
                        kind: String::new(),
                    },
                };
                Condition::Elements(which, Wanted::Count(0, Some(0)))
            }
            Assertion::ElementState => {
                let fields = fields(expected, "{name: I agree, checked: true}")?;
                let states = ["enabled", "checked", "value"];
                only(
                    fields,
                    &[&["name", "name_is", "control_type"], &states[..]].concat(),
                )?;
                Condition::Elements(which(fields)?, state(fields)?)
            }
            Assertion::Count => {
                let fields = fields(expected, "{name: Delete, is: 3}")?;
                let counts = ["is", "at_least", "at_most"];
                only(
                    fields,
                    &[&["name", "name_is", "control_type"], &counts[..]].concat(),
                )?;
                Condition::Elements(which(fields)?, count(fields)?)
            }
            Assertion::TextMatches | Assertion::StdoutMatches | Assertion::StderrMatches => {
                Condition::Pattern(pattern(&text_of(expected)?)?)
            }
            Assertion::FileExists => Condition::File(path(expected)?, None),
            Assertion::FileContains => {
                let fields = fields(expected, "{path: out/report.txt, text: Done}")?;
                only(fields, &["path", "text"])?;
                let given = |name: &str| fields.get(name).unwrap_or(&Value::Null);
                Condition::File(path(given("path"))?, Some(text_of(given("text"))?))
            }
        }))
    }
}

/// One text that isn't empty.
fn text_of(value: &Value) -> Result<String, String> {
    match value {
        Value::Map(_) | Value::Seq(_) | Value::Pairs(_) | Value::Set(_) => {
            Err("it needs one text to look for".to_owned())
        }
        Value::Null => Err(NO_TEXT.to_owned()),
        value => {
            let text = value.to_text();
            if strip(&text).is_empty() {
                return Err(NO_TEXT.to_owned());
            }
            Ok(text)
        }
    }
}

fn fields<'a>(expected: &'a Value, example: &str) -> Result<&'a Mapping, String> {
    let fields = expected.as_map();
    fields.ok_or_else(|| format!("it must be written like {example}"))
}

/// A field that Argus doesn't know would otherwise be a wish that nobody checks.
fn only(fields: &Mapping, known: &[&str]) -> Result<(), String> {
    let names = fields.iter().map(|(name, _)| name.to_text());
    let mut unknown: Vec<String> = names.filter(|name| !known.contains(&&**name)).collect();
    if unknown.is_empty() {
        return Ok(());
    }
    unknown.sort();
    let (last, first) = known.split_last().unwrap_or((&"", &[]));
    Err(format!(
        "it can't check {}; only {} and {last} are supported",
        unknown.join(", "),
        first.join(", ")
    ))
}

fn which(fields: &Mapping) -> Result<Which, String> {
    let part = |name: &str| match fields.get(name) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::Map(_) | Value::Seq(_) | Value::Pairs(_) | Value::Set(_)) => {
            Err(format!("{name} must be one text"))
        }
        Some(part) => Ok(strip(&part.to_text()).to_owned()),
    };
    let (name, whole) = (part("name")?, part("name_is")?);
    if !name.is_empty() && !whole.is_empty() {
        return Err("it needs name or name_is, not both".to_owned());
    }
    let which = Which {
        is_whole: !whole.is_empty(),
        name: if whole.is_empty() { name } else { whole },
        kind: part("control_type")?,
    };
    if which.name.is_empty() && which.kind.is_empty() {
        return Err("it names no element, so any element would do".to_owned());
    }
    Ok(which)
}

fn state(fields: &Mapping) -> Result<Wanted, String> {
    let is = |name: &str| match fields.get(name) {
        None => Ok(None),
        Some(Value::Bool(is)) => Ok(Some(*is)),
        Some(_) => Err(format!("{name} must be true or false, without quotes")),
    };
    let (enabled, checked) = (is("enabled")?, is("checked")?);
    let value = match fields.get("value") {
        None => None,
        Some(
            Value::Null
            | Value::Bool(_)
            | Value::Map(_)
            | Value::Seq(_)
            | Value::Pairs(_)
            | Value::Set(_),
        ) => return Err("value must be a text, and \"\" is an empty field".to_owned()),
        Some(value) => Some(value.to_text()),
    };
    if enabled.is_none() && checked.is_none() && value.is_none() {
        return Err("it needs enabled, checked or value".to_owned());
    }
    Ok(Wanted::State {
        enabled,
        checked,
        value,
    })
}

fn count(fields: &Mapping) -> Result<Wanted, String> {
    let number = |name: &str| -> Result<Option<u64>, String> {
        let Some(value) = fields.get(name) else {
            return Ok(None);
        };
        let number = match value {
            Value::Int(_) => value.to_i64(),
            _ => None,
        };
        let number = number.and_then(|number| u64::try_from(number).ok());
        let number = number.ok_or_else(|| format!("{name} must be a whole number from 0 on"))?;
        Ok(Some(number))
    };
    let (is, least, most) = (number("is")?, number("at_least")?, number("at_most")?);
    match (is, least, most) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
            Err("is can't be together with at_least or at_most".to_owned())
        }
        (Some(is), None, None) => Ok(Wanted::Count(is, Some(is))),
        (None, None, None) => Err("it needs is, at_least or at_most".to_owned()),
        (None, Some(0), None) => {
            Err("there are always at least 0, so it says nothing about the app".to_owned())
        }
        (None, least, Some(most)) if least.unwrap_or(0) > most => {
            Err("at_least is more than at_most, so it can never hold".to_owned())
        }
        (None, least, most) => Ok(Wanted::Count(least.unwrap_or(0), most)),
    }
}

fn pattern(text: &str) -> Result<Regex, String> {
    let pattern = Regex::new(text).map_err(|error| {
        // The last line says what is wrong. Those before it show where.
        let error = error.to_string();
        let last = error.lines().last().unwrap_or_default();
        let last = last.strip_prefix("error: ").unwrap_or(last);
        format!("it is no pattern that Argus understands: {last}")
    })?;
    if regex_syntax::parse(text).is_ok_and(|parsed| fits_any_text(&parsed)) {
        return Err("the pattern fits any text, so it says nothing about the app".to_owned());
    }
    Ok(pattern)
}

/// Whether a pattern is found in every text there could be. It is only said of those where that
/// is certain: `^$` and `^.{0,9}$` may be found in no text, but do say something.
fn fits_any_text(pattern: &Hir) -> bool {
    let parts = match pattern.kind() {
        HirKind::Capture(inner) => return fits_any_text(&inner.sub),
        HirKind::Alternation(ways) => return ways.iter().any(fits_any_text),
        HirKind::Concat(parts) => parts.as_slice(),
        _ => std::slice::from_ref(pattern),
    };
    let edge = |part: &Hir| match part.kind() {
        HirKind::Look(look) => Some(*look),
        _ => None,
    };
    let begins = |part: &&Hir| matches!(edge(part), Some(Look::Start | Look::StartLF));
    let ends = |part: &&Hir| matches!(edge(part), Some(Look::End | Look::EndLF));
    let before = parts.iter().take_while(begins).count();
    let after = parts[before..].iter().rev().take_while(ends).count();
    let (before, rest) = parts.split_at(before);
    let (middle, after) = rest.split_at(rest.len() - after);
    let can_be_nothing = |part: &Hir| {
        let about = part.properties();
        about.minimum_len() == Some(0) && about.look_set().is_empty()
    };
    // Nothing is found where a text begins, and where it ends. From one to the other it takes
    // something that goes on over the whole text, or over its first line.
    let is_line = |part: &Hir| matches!(edge(part), Some(Look::StartLF | Look::EndLF));
    let is_one_line = before.iter().chain(after).all(is_line);
    middle.iter().all(can_be_nothing)
        && (before.is_empty()
            || after.is_empty()
            || middle.iter().any(|part| goes_on(part, is_one_line)))
}

/// Whether this fits whatever comes, for as long as it comes. In one line there is no end of a
/// line.
fn goes_on(part: &Hir, is_one_line: bool) -> bool {
    let often = match part.kind() {
        HirKind::Capture(inner) => return goes_on(&inner.sub, is_one_line),
        HirKind::Repetition(often) if often.min == 0 && often.max.is_none() => often,
        _ => return false,
    };
    let mut missing = letters(&often.sub);
    missing.negate();
    let is_end_of_line = |range: &ClassUnicodeRange| (range.start(), range.end()) == ('\n', '\n');
    missing
        .iter()
        .all(|range| is_one_line && is_end_of_line(range))
}

/// The letters that this fits one by one.
fn letters(part: &Hir) -> ClassUnicode {
    let mut all = ClassUnicode::empty();
    match part.kind() {
        HirKind::Capture(inner) => all = letters(&inner.sub),
        HirKind::Class(Class::Unicode(class)) => all = class.clone(),
        HirKind::Alternation(ways) => ways.iter().for_each(|way| all.union(&letters(way))),
        HirKind::Literal(literal) => {
            let text = std::str::from_utf8(&literal.0).unwrap_or_default();
            let mut text = text.chars();
            if let (Some(letter), None) = (text.next(), text.next()) {
                all.push(ClassUnicodeRange::new(letter, letter));
            }
        }
        _ => (),
    }
    all
}

fn path(value: &Value) -> Result<GuestPath, String> {
    let path = value.as_str().and_then(|path| GuestPath::parse(path).ok());
    path.ok_or_else(|| {
        "it needs a path inside the project, such as out/report.txt, without .. in it".to_owned()
    })
}
