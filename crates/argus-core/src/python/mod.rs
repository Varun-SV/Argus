//! The parts of Python's number and text rules that existing project files depend on.
//!
//! Settings and test files were written for a program that reads them with `int()`,
//! `float()`, `str()` and `repr()`. They have to keep their meaning (specification C-01),
//! and Argus's own messages quote values the way Python shows them. This module holds
//! those rules in one place; nothing here runs Python.

mod json;
mod number;
mod text;

pub use json::{json_text, parse_json};
pub use number::{Integer, NumberError, float_from_str, format_g, repr_float};
pub use text::{is_space, repr_char, repr_str, strip, universal_newlines};
