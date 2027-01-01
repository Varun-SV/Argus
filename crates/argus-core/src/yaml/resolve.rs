//! Which type an unquoted scalar has (`yaml/resolver.py`).
//!
//! These are the rules of YAML 1.1. `yes` and `off` are truth values, `012` is octal and
//! `1:30` is ninety. YAML 1.2 readers see text there, which is why Argus cannot use one.

const YAML_TAGS: &str = "tag:yaml.org,2002:";

/// The type of a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Tag {
    Null,
    Bool,
    Int,
    Float,
    Binary,
    Timestamp,
    Omap,
    Pairs,
    Set,
    Str,
    Seq,
    Map,
    /// `<<`, which takes in the keys of another mapping.
    Merge,
    /// `=`, the default value of a mapping.
    Value,
    /// A type that Argus does not read. It is refused when the value is built.
    Unknown(String),
}

impl Tag {
    pub(crate) fn from_uri(uri: &str) -> Self {
        match uri.strip_prefix(YAML_TAGS) {
            Some("null") => Self::Null,
            Some("bool") => Self::Bool,
            Some("int") => Self::Int,
            Some("float") => Self::Float,
            Some("binary") => Self::Binary,
            Some("timestamp") => Self::Timestamp,
            Some("omap") => Self::Omap,
            Some("pairs") => Self::Pairs,
            Some("set") => Self::Set,
            Some("str") => Self::Str,
            Some("seq") => Self::Seq,
            Some("map") => Self::Map,
            Some("merge") => Self::Merge,
            Some("value") => Self::Value,
            _ => Self::Unknown(uri.to_owned()),
        }
    }

    /// The full name, for the types that no value is built from.
    pub(crate) fn uri(&self) -> String {
        match self {
            Self::Merge => format!("{YAML_TAGS}merge"),
            Self::Value => format!("{YAML_TAGS}value"),
            Self::Unknown(uri) => uri.clone(),
            _ => String::new(),
        }
    }
}

/// The type of a scalar without quotes and without a tag, or with the tag `!`.
pub(crate) fn resolve_plain(text: &str) -> Tag {
    // PyYAML's patterns end in `$`, which also matches before a final line break. A block
    // scalar with the tag `!` can have one.
    let text = match text.strip_suffix('\n') {
        Some("") | None => text,
        Some(line) => line,
    };
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Tag::Null,
        "yes" | "Yes" | "YES" | "no" | "No" | "NO" | "true" | "True" | "TRUE" | "false"
        | "False" | "FALSE" | "on" | "On" | "ON" | "off" | "Off" | "OFF" => return Tag::Bool,
        "<<" => return Tag::Merge,
        "=" => return Tag::Value,
        _ => {}
    }
    if is_float(text) {
        Tag::Float
    } else if is_int(text) {
        Tag::Int
    } else if Timestamp::parse(text).is_some_and(|time| time.is_plain_form()) {
        Tag::Timestamp
    } else {
        Tag::Str
    }
}

fn unsigned(text: &str) -> &str {
    text.strip_prefix(['-', '+']).unwrap_or(text)
}

/// The text after a leading run of the given characters.
fn after(text: &str, wanted: impl Fn(char) -> bool) -> &str {
    text.trim_start_matches(wanted)
}

fn digit_or_underscore(ch: char) -> bool {
    ch.is_ascii_digit() || ch == '_'
}

fn starts_with_digit(text: &str) -> bool {
    text.starts_with(|ch: char| ch.is_ascii_digit())
}

/// `(?::[0-5]?[0-9])+`: the text after at least one group of sixtieths.
///
/// A group takes two digits if it can. Giving one back never helps, because a colon, a
/// point or the end has to follow.
fn after_sixtieths(mut text: &str) -> Option<&str> {
    let mut found = false;
    while let Some(rest) = text.strip_prefix(':') {
        let digits = rest.len() - after(rest, |ch| ch.is_ascii_digit()).len();
        let fits = digits == 1 || (digits == 2 && rest.as_bytes()[0] < b'6');
        if !fits {
            return None;
        }
        text = &rest[digits..];
        found = true;
    }
    found.then_some(text)
}

fn is_float(text: &str) -> bool {
    // `[-+]?\.(inf|Inf|INF)` and `\.(nan|NaN|NAN)`, the second without a sign
    if matches!(text, ".nan" | ".NaN" | ".NAN")
        || matches!(unsigned(text), ".inf" | ".Inf" | ".INF")
    {
        return true;
    }
    // `\.[0-9][0-9_]*` with an exponent, also without a sign in front
    if let Some(fraction) = text.strip_prefix('.') {
        return starts_with_digit(fraction)
            && is_exponent_or_end(after(fraction, digit_or_underscore));
    }
    let number = unsigned(text);
    if !starts_with_digit(number) {
        return false;
    }
    let rest = after(number, digit_or_underscore);
    if let Some(fraction) = rest.strip_prefix('.') {
        return is_exponent_or_end(after(fraction, digit_or_underscore));
    }
    after_sixtieths(rest)
        .and_then(|rest| rest.strip_prefix('.'))
        .is_some_and(|fraction| after(fraction, digit_or_underscore).is_empty())
}

/// `([eE][-+][0-9]+)?` and the end. YAML 1.1 wants a sign, so `1.0e3` is text.
fn is_exponent_or_end(text: &str) -> bool {
    text.is_empty()
        || text
            .strip_prefix(['e', 'E'])
            .and_then(|rest| rest.strip_prefix(['-', '+']))
            .is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
            })
}

fn is_int(text: &str) -> bool {
    let number = unsigned(text);
    let all =
        |digits: &str, wanted: fn(char) -> bool| !digits.is_empty() && digits.chars().all(wanted);
    if number == "0" {
        return true;
    }
    if let Some(rest) = number.strip_prefix('0') {
        return rest
            .strip_prefix('b')
            .is_some_and(|digits| all(digits, |ch| matches!(ch, '0' | '1' | '_')))
            || rest
                .strip_prefix('x')
                .is_some_and(|digits| all(digits, |ch| ch.is_ascii_hexdigit() || ch == '_'))
            || all(rest, |ch| matches!(ch, '0'..='7' | '_'));
    }
    if !starts_with_digit(number) {
        return false;
    }
    let rest = after(number, digit_or_underscore);
    rest.is_empty() || after_sixtieths(rest) == Some("")
}

/// The parts of a date or a date with a time, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Timestamp<'a> {
    pub(crate) year: &'a str,
    pub(crate) month: &'a str,
    pub(crate) day: &'a str,
    pub(crate) time: Option<Time<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Time<'a> {
    pub(crate) hour: &'a str,
    pub(crate) minute: &'a str,
    pub(crate) second: &'a str,
    pub(crate) fraction: &'a str,
    pub(crate) zone: Option<Zone<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Zone<'a> {
    Utc,
    Offset {
        west: bool,
        hours: &'a str,
        minutes: &'a str,
    },
}

/// Split off between `least` and `most` digits.
fn digits(text: &str, least: usize, most: usize) -> Option<(&str, &str)> {
    let count = text
        .bytes()
        .take(most)
        .take_while(u8::is_ascii_digit)
        .count();
    (count >= least).then(|| text.split_at(count))
}

impl<'a> Timestamp<'a> {
    /// Accept what PyYAML's constructor accepts, which is a little more than the plain
    /// form: `2026-1-2` needs a tag to be a date.
    pub(crate) fn parse(text: &'a str) -> Option<Self> {
        // A block scalar ends in a line break, which `$` in PyYAML's pattern allows.
        let text = text.strip_suffix('\n').unwrap_or(text);
        let (year, rest) = digits(text, 4, 4)?;
        let (month, rest) = digits(rest.strip_prefix('-')?, 1, 2)?;
        let (day, rest) = digits(rest.strip_prefix('-')?, 1, 2)?;
        let date = Self {
            year,
            month,
            day,
            time: None,
        };
        if rest.is_empty() {
            return Some(date);
        }
        let blank = |ch| matches!(ch, ' ' | '\t');
        let rest = match rest.strip_prefix(['T', 't']) {
            Some(rest) => rest,
            None if rest.starts_with(blank) => rest.trim_start_matches(blank),
            None => return None,
        };
        let (hour, rest) = digits(rest, 1, 2)?;
        let (minute, rest) = digits(rest.strip_prefix(':')?, 2, 2)?;
        let (second, rest) = digits(rest.strip_prefix(':')?, 2, 2)?;
        let (fraction, rest) = match rest.strip_prefix('.') {
            Some(rest) => digits(rest, 0, usize::MAX)?,
            None => ("", rest),
        };
        let zone = match rest {
            "" => None,
            _ => Some(Zone::parse(rest.trim_start_matches(blank))?),
        };
        Some(Self {
            time: Some(Time {
                hour,
                minute,
                second,
                fraction,
                zone,
            }),
            ..date
        })
    }

    /// Whether the text is a date without being told so: with a time, the month and the
    /// day may have one digit.
    fn is_plain_form(&self) -> bool {
        self.time.is_some() || (self.month.len() == 2 && self.day.len() == 2)
    }
}

impl<'a> Zone<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        if text == "Z" {
            return Some(Self::Utc);
        }
        let west = text.starts_with('-');
        let (hours, rest) = digits(text.strip_prefix(['-', '+'])?, 1, 2)?;
        let minutes = match rest.strip_prefix(':') {
            None if rest.is_empty() => "0",
            None => return None,
            Some(rest) => digits(rest, 2, 2).filter(|(_, rest)| rest.is_empty())?.0,
        };
        Some(Self::Offset {
            west,
            hours,
            minutes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_scalars_follow_yaml_1_1() {
        for (texts, tag) in [
            (&["", "~", "null", "NULL"][..], Tag::Null),
            (&["yes", "No", "ON", "off", "True", "FALSE"], Tag::Bool),
            (
                &[
                    "0", "-1", "+12", "1_000", "012", "0b101", "0xFf", "-0x1f", "1:30", "1:5:59",
                    "0_", "0b_",
                ],
                Tag::Int,
            ),
            (
                &[
                    "1.", "1.5", "-1_0.5_", ".5", "1.5e+3", "1.5E-3", ".inf", "-.INF", ".NaN",
                    "1:30.5", "08.5",
                ],
                Tag::Float,
            ),
            (
                &[
                    "2026-01-02",
                    "2026-1-2 3:04:05",
                    "2026-01-02T03:04:05.123Z",
                    "2026-01-02 03:04:05 +5:30",
                ],
                Tag::Timestamp,
            ),
            (&["<<"], Tag::Merge),
            (&["="], Tag::Value),
            (
                &[
                    "Y",
                    "nO",
                    "nil",
                    "none",
                    "08",
                    "0o7",
                    "0x",
                    "1e3",
                    "1.5e3",
                    "-.5x",
                    "-.nan",
                    "1:60",
                    "1:5:",
                    "1:123",
                    "0:30",
                    "2026-1-2",
                    "2026-01-02T3",
                    "--1",
                    ".",
                    "-",
                    "1,000",
                    "2026-01-02 03:04:05 5",
                ],
                Tag::Str,
            ),
        ] {
            for text in texts {
                assert_eq!(resolve_plain(text), tag, "{text:?}");
            }
        }
    }
}
