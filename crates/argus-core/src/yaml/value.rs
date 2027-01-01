//! What a YAML document holds once it is read.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use crate::python::{Integer, float_from_str, repr_float, repr_str};

/// A value from a YAML file, with the types that PyYAML's safe loader produces.
///
/// Collections are shared, because an alias in the file refers to the same value and a
/// short file could otherwise grow to any size.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Value {
    /// `null`, `~` or nothing.
    Null,
    /// `true`, `yes`, `on` and their opposites.
    Bool(bool),
    /// A whole number.
    Int(Integer),
    /// A number with a fraction, or `.inf` or `.nan`.
    Float(f64),
    /// Text.
    Str(Arc<str>),
    /// `!!binary`.
    Bytes(Arc<[u8]>),
    /// A date without a time.
    Date(Date),
    /// A date with a time.
    DateTime(DateTime),
    /// A list.
    Seq(Arc<[Value]>),
    /// A mapping in the order of the file.
    Map(Arc<Mapping>),
    /// `!!set`, in the order of the file.
    Set(Arc<[Value]>),
    /// `!!omap` and `!!pairs`: a list of keys with their values.
    Pairs(Arc<[(Value, Value)]>),
}

/// A calendar date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Date {
    /// 1 to 9999.
    pub year: u16,
    /// 1 to 12.
    pub month: u8,
    /// 1 to the length of the month.
    pub day: u8,
}

/// A date and time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DateTime {
    /// The date.
    pub date: Date,
    /// 0 to 23.
    pub hour: u8,
    /// 0 to 59.
    pub minute: u8,
    /// 0 to 59.
    pub second: u8,
    /// 0 to 999,999.
    pub microsecond: u32,
    /// The distance from UTC, if the file gives one.
    pub offset: Option<Offset>,
}

/// A distance from UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Offset {
    /// Minutes east of UTC.
    pub minutes: i32,
}

impl Value {
    /// Text, if this is text.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// The mapping, if this is one.
    #[must_use]
    pub fn as_map(&self) -> Option<&Mapping> {
        match self {
            Self::Map(map) => Some(map),
            _ => None,
        }
    }

    /// Whether Python treats the value as true: not empty, not zero and not null.
    #[must_use]
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(value) => *value,
            Self::Int(value) => !value.is_zero(),
            Self::Float(value) => *value != 0.0,
            Self::Str(text) => !text.is_empty(),
            Self::Bytes(bytes) => !bytes.is_empty(),
            Self::Date(_) | Self::DateTime(_) => true,
            Self::Seq(items) | Self::Set(items) => !items.is_empty(),
            Self::Map(map) => !map.is_empty(),
            Self::Pairs(pairs) => !pairs.is_empty(),
        }
    }

    /// Name of the Python type, for messages about a value of the wrong type.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "NoneType",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Str(_) => "str",
            Self::Bytes(_) => "bytes",
            Self::Date(_) => "datetime.date",
            Self::DateTime(_) => "datetime.datetime",
            Self::Seq(_) | Self::Pairs(_) => "list",
            Self::Map(_) => "dict",
            Self::Set(_) => "set",
        }
    }

    /// `int(value)`, if that is possible.
    #[must_use]
    pub fn to_integer(&self) -> Option<Integer> {
        match self {
            Self::Bool(value) => Some(Integer::from(i64::from(*value))),
            Self::Int(value) => Some(value.clone()),
            Self::Float(value) => Integer::from_float(*value).ok(),
            Self::Str(text) => Integer::from_python_str(text).ok(),
            _ => None,
        }
    }

    /// `int(value)`, if that is possible and the result is not too large.
    #[must_use]
    pub fn to_i64(&self) -> Option<i64> {
        self.to_integer()?.as_i64()
    }

    /// `float(value)`, if that is possible.
    #[must_use]
    pub fn to_f64(&self) -> Option<f64> {
        match self {
            Self::Bool(value) => Some(f64::from(u8::from(*value))),
            Self::Int(value) => Some(value.as_f64()).filter(|value| value.is_finite()),
            Self::Float(value) => Some(*value),
            Self::Str(text) => float_from_str(text).ok(),
            _ => None,
        }
    }

    /// `str(value)`: text stays as it is, anything else is written as Python writes it.
    ///
    /// Settings such as `name: 123` or `name: 2026-01-01` are read this way.
    #[must_use]
    pub fn to_text(&self) -> String {
        match self {
            Self::Str(text) => text.to_string(),
            Self::Date(date) => date.to_string(),
            Self::DateTime(time) => time.to_string(),
            _ => self.repr(),
        }
    }

    /// `repr(value)`, as Argus's messages quote it.
    #[must_use]
    pub fn repr(&self) -> String {
        let mut out = String::new();
        self.write_repr(&mut out);
        out
    }

    fn write_repr(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("None"),
            Self::Bool(value) => out.push_str(if *value { "True" } else { "False" }),
            Self::Int(value) => out.push_str(&value.to_string()),
            Self::Float(value) => out.push_str(&repr_float(*value)),
            Self::Str(text) => out.push_str(&repr_str(text)),
            Self::Bytes(bytes) => write_bytes(bytes, out),
            Self::Date(date) => {
                let Date { year, month, day } = date;
                let _ = write!(out, "datetime.date({year}, {month}, {day})");
            }
            Self::DateTime(time) => time.write_repr(out),
            Self::Seq(items) => write_list(out, '[', items.iter(), ']', Self::write_repr),
            Self::Set(items) if items.is_empty() => out.push_str("set()"),
            Self::Set(items) => write_list(out, '{', items.iter(), '}', Self::write_repr),
            Self::Map(map) => write_list(out, '{', map.iter(), '}', |(key, value), out| {
                key.write_repr(out);
                out.push_str(": ");
                value.write_repr(out);
            }),
            Self::Pairs(pairs) => write_list(out, '[', pairs.iter(), ']', |(key, value), out| {
                out.push('(');
                key.write_repr(out);
                out.push_str(", ");
                value.write_repr(out);
                out.push(')');
            }),
        }
    }
}

/// What Python makes of a JSON document.
impl From<&serde_json::Value> for Value {
    fn from(value: &serde_json::Value) -> Self {
        match value {
            serde_json::Value::Null => Self::Null,
            serde_json::Value::Bool(value) => Self::Bool(*value),
            serde_json::Value::Number(number) => {
                if let Some(whole) = number.as_i64() {
                    Self::Int(whole.into())
                } else if let Some(whole) = number.as_u64() {
                    Self::Int(whole.into())
                } else {
                    number.as_f64().map_or(Self::Null, Self::Float)
                }
            }
            serde_json::Value::String(text) => Self::from(text.as_str()),
            serde_json::Value::Array(items) => Self::Seq(items.iter().map(Self::from).collect()),
            serde_json::Value::Object(fields) => {
                let fields = fields.iter();
                let fields = fields.map(|(name, value)| (Self::from(name.as_str()), value.into()));
                Self::Map(Arc::new(fields.collect()))
            }
        }
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Str(text.into())
    }
}

fn write_list<T>(
    out: &mut String,
    open: char,
    items: impl Iterator<Item = T>,
    close: char,
    write: impl Fn(T, &mut String),
) {
    out.push(open);
    for (index, item) in items.enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        write(item, out);
    }
    out.push(close);
}

fn write_bytes(bytes: &[u8], out: &mut String) {
    let quote = if bytes.contains(&b'\'') && !bytes.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    out.push('b');
    out.push(quote);
    for byte in bytes {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            _ if char::from(*byte) == quote => {
                out.push('\\');
                out.push(quote);
            }
            b' '..=b'~' => out.push(char::from(*byte)),
            _ => {
                let _ = write!(out, "\\x{byte:02x}");
            }
        }
    }
    out.push(quote);
}

impl std::fmt::Display for Date {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl std::fmt::Display for DateTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {:02}:{:02}:{:02}",
            self.date, self.hour, self.minute, self.second
        )?;
        if self.microsecond > 0 {
            write!(f, ".{:06}", self.microsecond)?;
        }
        if let Some(Offset { minutes }) = self.offset {
            let sign = if minutes < 0 { '-' } else { '+' };
            let minutes = minutes.abs();
            write!(f, "{sign}{:02}:{:02}", minutes / 60, minutes % 60)?;
        }
        Ok(())
    }
}

impl DateTime {
    fn write_repr(&self, out: &mut String) {
        let Date { year, month, day } = self.date;
        let _ = write!(
            out,
            "datetime.datetime({year}, {month}, {day}, {}, {}",
            self.hour, self.minute
        );
        if self.second > 0 || self.microsecond > 0 {
            let _ = write!(out, ", {}", self.second);
        }
        if self.microsecond > 0 {
            let _ = write!(out, ", {}", self.microsecond);
        }
        match self.offset {
            None => {}
            Some(Offset { minutes: 0 }) => out.push_str(", tzinfo=datetime.timezone.utc"),
            Some(Offset { minutes }) => {
                let seconds = minutes * 60;
                let delta = match (seconds.div_euclid(86_400), seconds.rem_euclid(86_400)) {
                    (0, rest) => format!("seconds={rest}"),
                    (days, rest) => format!("days={days}, seconds={rest}"),
                };
                let _ = write!(
                    out,
                    ", tzinfo=datetime.timezone(datetime.timedelta({delta}))"
                );
            }
        }
        out.push(')');
    }
}

/// A mapping that keeps the order of the file and treats keys as Python does.
///
/// A repeated key keeps its first place and its last value, and `1`, `1.0` and `true` are
/// the same key.
#[derive(Debug, Clone, Default)]
pub struct Mapping {
    entries: Vec<(Value, Value)>,
    places: HashMap<Key, usize>,
}

/// What decides whether two keys are the same.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Null,
    Whole(Integer),
    Fraction(u64),
    Str(Arc<str>),
    Bytes(Arc<[u8]>),
    Date(Date),
    DateTime(DateTime),
}

impl Key {
    /// `None` for lists and mappings, which can't be keys in Python.
    fn of(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Null => Self::Null,
            Value::Bool(value) => Self::Whole(Integer::from(i64::from(*value))),
            Value::Int(value) => Self::Whole(value.clone()),
            Value::Float(value) if value.is_nan() => Self::Fraction(value.to_bits()),
            Value::Float(value) => match Integer::from_float(*value) {
                Ok(whole) if value.fract() == 0.0 => Self::Whole(whole),
                _ => Self::Fraction(value.to_bits()),
            },
            Value::Str(text) => Self::Str(text.clone()),
            Value::Bytes(bytes) => Self::Bytes(bytes.clone()),
            Value::Date(date) => Self::Date(*date),
            Value::DateTime(time) => Self::DateTime(time.in_utc()),
            Value::Seq(_) | Value::Map(_) | Value::Set(_) | Value::Pairs(_) => return None,
        })
    }
}

impl DateTime {
    /// The same moment in UTC, so that two ways of writing it are one key. A time near
    /// the first or last year stays as written.
    fn in_utc(self) -> Self {
        let Some(Offset { minutes }) = self.offset else {
            return self;
        };
        let clock = i32::from(self.hour) * 60 + i32::from(self.minute) - minutes;
        let date = match clock.div_euclid(1440) {
            0 => Some(self.date),
            days if days < 0 => self.date.previous(),
            _ => self.date.next(),
        };
        let (Some(date), Ok(hour), Ok(minute)) = (
            date,
            u8::try_from(clock.rem_euclid(1440) / 60),
            u8::try_from(clock.rem_euclid(60)),
        ) else {
            return self;
        };
        Self {
            date,
            hour,
            minute,
            offset: Some(Offset { minutes: 0 }),
            ..self
        }
    }
}

impl Date {
    /// A date that exists, or what Python says about one that does not.
    pub(crate) fn new(year: u16, month: u8, day: u8) -> Result<Self, &'static str> {
        if year == 0 {
            Err("year 0 is out of range")
        } else if !(1..=12).contains(&month) {
            Err("month must be in 1..12")
        } else if day == 0 || day > days_in_month(year, month) {
            Err("day is out of range for month")
        } else {
            Ok(Self { year, month, day })
        }
    }

    fn previous(self) -> Option<Self> {
        let Self { year, month, day } = self;
        if day > 1 {
            Some(Self {
                day: day - 1,
                ..self
            })
        } else if month > 1 {
            Self::new(year, month - 1, days_in_month(year, month - 1)).ok()
        } else {
            Self::new(year - 1, 12, 31).ok()
        }
    }

    fn next(self) -> Option<Self> {
        let Self { year, month, day } = self;
        if day < days_in_month(year, month) {
            Some(Self {
                day: day + 1,
                ..self
            })
        } else if month < 12 {
            Self::new(year, month + 1, 1).ok()
        } else {
            (year < 9999).then_some(Self {
                year: year + 1,
                month: 1,
                day: 1,
            })
        }
    }
}

fn days_in_month(year: u16, month: u8) -> u8 {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 31,
    }
}

impl Mapping {
    /// The value of a text key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.get_value(&Value::from(key))
    }

    /// The value of a key of any type.
    #[must_use]
    pub fn get_value(&self, key: &Value) -> Option<&Value> {
        let place = self.places.get(&Key::of(key)?)?;
        Some(&self.entries[*place].1)
    }

    /// Whether the text key occurs, whatever its value is.
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Keys with their values, in the order of the file.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Value, &Value)> {
        self.entries.iter().map(|(key, value)| (key, value))
    }

    /// Number of different keys.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are no keys.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn insert(&mut self, key: Value, value: Value) {
        let Some(identity) = Key::of(&key) else {
            self.entries.push((key, value));
            return;
        };
        let next = self.entries.len();
        let place = *self.places.entry(identity).or_insert(next);
        if place == next {
            self.entries.push((key, value));
        } else {
            self.entries[place].1 = value;
        }
    }
}

impl PartialEq for Mapping {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl FromIterator<(Value, Value)> for Mapping {
    fn from_iter<T: IntoIterator<Item = (Value, Value)>>(entries: T) -> Self {
        let mut map = Self::default();
        for (key, value) in entries {
            map.insert(key, value);
        }
        map
    }
}
