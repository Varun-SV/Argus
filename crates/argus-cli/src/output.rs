//! What commands print. Colors are left out where the output is no terminal or `NO_COLOR`
//! is set.

use std::fmt::Display;
use std::process::ExitCode;

use anstyle::{AnsiColor, Style};

pub(crate) const OK: Style = AnsiColor::Green.on_default();
pub(crate) const PATH: Style = AnsiColor::Cyan.on_default();
pub(crate) const STRONG: Style = Style::new().bold();

/// Text in a style.
pub(crate) fn styled(style: Style, text: impl Display) -> String {
    format!("{style}{text}{style:#}")
}

/// Say why a command could not do its work, and give its exit code.
pub(crate) fn failed(message: impl Display) -> ExitCode {
    let error = styled(AnsiColor::Red.on_default().bold(), "error:");
    anstream::eprintln!("{error} {message}");
    ExitCode::from(2)
}
