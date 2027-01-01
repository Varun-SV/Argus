//! `argus-next`: the preview build of the Argus command line (spec §12).
//!
//! Commands arrive one by one, with exactly the names, options and exit codes listed in the
//! parity inventory (spec §5 C-07). None are invented here.

#![forbid(unsafe_code)]

mod fleet;
mod follow;
mod init;
mod keys;
mod output;
mod providers;
mod report;
mod roam;
mod run;
mod secrets;
mod table;
mod tokens;
mod verify;
mod watch;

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
    /// Run one test file, or every .argus/*.test.yaml when TEST is omitted. So far only tests
    /// of websites (adapter: browser) and of the command line (adapter: cli).
    Run(run::Options),
    /// Run tests again whenever somebody has changed them. At first all of them are run, or only
    /// TEST, and then each one that was changed.
    Watch(watch::Options),
    /// Explore TARGET without a test, look for bugs and write a report. TARGET is the address
    /// of a website, or a command (with --adapter cli).
    Roam(roam::Options),
    /// Manage per-user Argus secrets without putting values in command arguments.
    #[command(subcommand)]
    Secrets(secrets::Command),
    /// Manage the key that signs your results, so that others can tell that they are yours.
    #[command(subcommand)]
    Keys(keys::Command),
    /// Check a result that you or somebody else has: whether anything was changed, who signed
    /// it, and how sure it is. It works without a network and without the project. The exit code
    /// is 0 if nothing was changed and the key is trusted, also for a test that failed.
    Verify(verify::Options),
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
        Command::Run(options) => run::run(&options),
        Command::Watch(options) => watch::run(&options),
        Command::Roam(options) => roam::run(&options),
        Command::Secrets(command) => secrets::run(command),
        Command::Keys(command) => keys::run(command),
        Command::Verify(options) => verify::run(&options),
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
        let err = Cli::try_parse_from(["argus-next", "serve"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidSubcommand);
    }
}
