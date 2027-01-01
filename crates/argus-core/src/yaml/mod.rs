//! Reading `.argus/config.yaml` and `*.test.yaml` exactly as the Python version does.
//!
//! Those files are YAML 1.1, read by PyYAML's safe loader. The maintained Rust readers
//! follow YAML 1.2, where `off` is text and `012` is twelve, so a project could change its
//! meaning without notice (specification C-01). This is a translation of that loader
//! (PyYAML 6.0.5, Copyright (c) 2017-2021 Ingy döt Net and 2006-2016 Kirill Simonov, MIT
//! license, see `LICENSE-PyYAML`). Its messages are kept as well, because users see them.
//!
//! What differs, on purpose:
//!
//! - a value that contains itself is refused instead of becoming an endless one;
//! - values may be nested 200 levels deep, also by aliases, and not about 490; merge keys may follow each
//!   other 200 times and copy a million keys;
//! - a number of more than 4300 digits is refused in every base, not only in base ten;
//! - half of a surrogate pair (`"\ud800"`) is refused: no file or program could take it;
//! - where PyYAML fails with an internal error (`!!bool maybe`), the message says what is
//!   wrong with the value.

mod compose;
mod construct;
mod error;
mod parser;
mod reader;
mod resolve;
mod scanner;
mod value;

pub use error::{YamlError, YamlErrorKind};
pub use value::{Date, DateTime, Mapping, Offset, Value};

/// Read a text that holds one document. An empty text is [`Value::Null`].
///
/// # Errors
/// The text is not YAML, holds several documents, or holds a value that does not exist,
/// such as February 30.
pub fn from_str(text: &str) -> Result<Value, YamlError> {
    let reader = reader::Reader::new(text).map_err(|problem| problem.render(&[]))?;
    let mut parser = parser::Parser::new(scanner::Scanner::new(reader));
    let result = compose::compose(&mut parser)
        .and_then(|document| document.map_or(Ok(Value::Null), construct::construct));
    result.map_err(|problem| problem.render(parser.buffer()))
}
