//! `argus-next`: the preview build of the Argus command line (spec §12).
//!
//! Commands arrive one by one, with exactly the names, options and exit codes listed in the
//! parity inventory (spec §5 C-07). None are invented here.

#![forbid(unsafe_code)]

mod fleet;
mod init;
mod output;
mod providers;
mod report;
mod run;
mod secrets;
mod table;
mod tokens;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Argus preview (Rust re-architecture). Not yet a replacement for the `argus` command.
#[derive(Debug, Parser)]
#[command(
    name = argus_core::PREVIEW_BINARY_NAME,
    version = argus_core::PREVIEW_VERSION,
    about = "Argus preview build (Rust re-architecture, phase P1)",
    long_about = "Argus preview build (Rust re-architecture, phase P1).\n\n\
                  It has only the commands below. Keep using the `argus` command from the \
                  argus-app-testing package; see docs/rearchitecture/specification.md.",
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create .argus/ with a starter config and example test.
    Init,
    /// Run one test file, or every .argus/*.test.yaml when TEST is omitted. So far only with
    /// --dry-run.
    Run {
        /// A test file, also by its name in .argus/.
        test: Option<String>,
        /// Time budget in minutes.
        #[arg(long)]
        minutes: Option<f64>,
        /// Token budget (ignored for ollama, which is local and free).
        #[arg(long)]
        max_tokens: Option<i64>,
        /// Show the steps without running them.
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage per-user Argus secrets without putting values in command arguments.
    #[command(subcommand)]
    Secrets(secrets::Command),
    /// Watch the tests on several PCs from one of them. Nobody can start, stop or change a
    /// test on another PC.
    #[command(subcommand)]
    Fleet(fleet::Command),
    /// Show the configured provider, and check the connection, the model and whether it sees
    /// pictures.
    Providers,
    /// Show cumulative token usage for this project.
    Tokens,
    /// Show recent run history.
    Report {
        /// How many recent runs to show.
        #[arg(long, default_value_t = 10)]
        limit: i64,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Init => init::run(),
        // The limits are for tests that really run.
        Command::Run {
            test,
            minutes: _,
            max_tokens: _,
            dry_run,
        } => run::run(test.as_deref(), dry_run),
        Command::Secrets(command) => secrets::run(command),
        Command::Fleet(command) => fleet::run(command),
        Command::Providers => providers::run(),
        Command::Tokens => tokens::run(),
        Command::Report { limit } => report::run(limit),
    }
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::{CommandFactory, Parser};

    #[test]
    fn clap_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_command_that_is_not_there_yet_is_refused() {
        let err = Cli::try_parse_from(["argus-next", "roam"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidSubcommand);
    }
}
