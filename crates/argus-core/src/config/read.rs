//! Reading typed settings, with the conversions of the Python version.

use super::ConfigError;
use crate::python::{Integer, float_from_str};
use crate::yaml::{Mapping, Value};

type Read<T> = Result<T, ConfigError>;

/// One mapping of the settings file, with the name that messages use for it.
#[derive(Debug, Clone)]
pub(super) struct Section<'a> {
    name: String,
    entries: Option<&'a Mapping>,
}

impl<'a> Section<'a> {
    pub(super) fn root(entries: &'a Mapping) -> Self {
        Self {
            name: String::new(),
            entries: Some(entries),
        }
    }

    /// `section.get(key) or {}`: anything empty counts as an empty mapping.
    pub(super) fn section(&self, key: &str) -> Read<Self> {
        self.section_of(&Value::from(key), key)
    }

    pub(super) fn section_of(&self, key: &Value, name: &str) -> Read<Self> {
        let name = self.path(name);
        let entries = match self.entries.and_then(|entries| entries.get_value(key)) {
            Some(Value::Map(entries)) => Some(entries.as_ref()),
            Some(value) if value.is_truthy() => {
                // The value stays out of the message: it can be a key in the wrong place.
                return Err(ConfigError::invalid(format!("{name} must be a mapping")));
            }
            _ => None,
        };
        Ok(Self { name, entries })
    }

    fn path(&self, key: &str) -> String {
        if self.name.is_empty() {
            key.to_owned()
        } else {
            format!("{}.{key}", self.name)
        }
    }

    pub(super) fn get(&self, key: &str) -> Option<&'a Value> {
        self.entries?.get(key)
    }

    /// The value, unless it is missing or empty.
    pub(super) fn given(&self, key: &str) -> Option<&'a Value> {
        self.get(key).filter(|value| value.is_truthy())
    }

    fn wrong(&self, key: &str, wanted: &str, value: &Value) -> ConfigError {
        ConfigError::invalid(format!(
            "{} must be {wanted}, got: {}",
            self.path(key),
            value.repr()
        ))
    }

    /// `str(section.get(key) or default)`.
    pub(super) fn text_or(&self, key: &str, default: &str) -> String {
        self.optional_text(key)
            .unwrap_or_else(|| default.to_owned())
    }

    /// `section.get(key) or None`, as text.
    pub(super) fn optional_text(&self, key: &str) -> Option<String> {
        self.given(key).map(Value::to_text)
    }

    /// `str(section.get(key, default))`: an empty text stays empty, and `null` becomes the
    /// text `None`.
    pub(super) fn text_if_present(&self, key: &str, default: &str) -> String {
        self.get(key)
            .map_or_else(|| default.to_owned(), Value::to_text)
    }

    /// `int(value)`.
    pub(super) fn whole(&self, key: &str, value: &Value) -> Read<i64> {
        let wrong = || self.wrong(key, "a whole number", value);
        match value {
            Value::Bool(value) => Some(i64::from(*value)),
            Value::Int(value) => value.as_i64(),
            Value::Float(value) => Integer::from_float(*value)
                .ok()
                .and_then(|value| value.as_i64()),
            Value::Str(text) => Integer::from_python_str(text)
                .ok()
                .and_then(|value| value.as_i64()),
            _ => None,
        }
        .ok_or_else(wrong)
    }

    /// `float(value)`.
    pub(super) fn number(&self, key: &str, value: &Value) -> Read<f64> {
        match value {
            Value::Bool(value) => Some(f64::from(u8::from(*value))),
            Value::Int(value) => Some(value.as_f64()).filter(|value| value.is_finite()),
            Value::Float(value) => Some(*value),
            Value::Str(text) => float_from_str(text).ok(),
            _ => None,
        }
        .ok_or_else(|| self.wrong(key, "a number", value))
    }

    /// `int(section.get(key) or default)`.
    pub(super) fn whole_or(&self, key: &str, default: i64) -> Read<i64> {
        self.given(key)
            .map_or(Ok(default), |value| self.whole(key, value))
    }

    /// `float(section.get(key) or default)`.
    pub(super) fn number_or(&self, key: &str, default: f64) -> Read<f64> {
        self.given(key)
            .map_or(Ok(default), |value| self.number(key, value))
    }

    /// A whole number, where `null` means that it is not set.
    pub(super) fn optional_whole(&self, key: &str) -> Read<Option<i64>> {
        match self.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => self.whole(key, value).map(Some),
        }
    }

    /// True or false, also as text. Anything else is refused, because these settings
    /// decide what a Capsule may do.
    pub(super) fn flag(&self, key: &str, default: bool) -> Read<bool> {
        let Some(value) = self.get(key) else {
            return Ok(default);
        };
        let text = match value {
            Value::Bool(value) => return Ok(*value),
            Value::Str(text) => crate::python::strip(text).to_lowercase(),
            _ => String::new(),
        };
        match text.as_str() {
            "1" | "true" | "yes" | "on" => Ok(true),
            "0" | "false" | "no" | "off" => Ok(false),
            _ => Err(ConfigError::invalid(format!(
                "{} must be a boolean (true/false)",
                self.path(key)
            ))),
        }
    }
}
