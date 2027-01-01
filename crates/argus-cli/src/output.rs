//! What commands print. Colors are left out where the output is no terminal or `NO_COLOR`
//! is set.

use std::fmt::Display;
use std::path::Path;
use std::process::ExitCode;

use anstyle::{Ansi256Color, AnsiColor, Style};
use argus_core::config::{Config, process_environment};

pub(crate) const OK: Style = AnsiColor::Green.on_default();
pub(crate) const PATH: Style = AnsiColor::Cyan.on_default();
pub(crate) const STRONG: Style = Style::new().bold();
pub(crate) const QUIET: Style = Style::new().dimmed();
pub(crate) const WARNING: Style = AnsiColor::Yellow.on_default();
pub(crate) const FAILED: Style = AnsiColor::Red.on_default();
pub(crate) const ERROR: Style = Ansi256Color(172).on_default(); // orange

/// Text in a style.
pub(crate) fn styled(style: Style, text: impl Display) -> String {
    format!("{style}{text}{style:#}")
}

/// Say why a command could not do its work, and give its exit code.
pub(crate) fn failed(message: impl Display) -> ExitCode {
    anstream::eprintln!("{} {message}", styled(FAILED, "✗"));
    ExitCode::from(2)
}

/// The settings of the project in the current folder. A setting that can't be used ends the
/// command.
pub(crate) fn project_config() -> Result<Config, ExitCode> {
    Config::load(Path::new("."), None, &process_environment).map_err(failed)
}
