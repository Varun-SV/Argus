//! `argus secrets`. Values never appear in arguments or output.

use std::fmt::Display;
use std::io::{self, IsTerminal as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use argus_core::config::process_environment;
use argus_core::python::universal_newlines;
use argus_core::secret::{Secret, SecretRef, SecretStore};
use clap::Subcommand;

use crate::output::{FAILED, styled};

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Create or replace a secret of the current user. Asks for its value unless --stdin or
    /// --file is given.
    Set {
        /// Its name, as secret://argus/NAME.
        #[arg(value_name = "REF")]
        name: String,
        /// Read the value from standard input.
        #[arg(long, conflicts_with = "file")]
        stdin: bool,
        /// Read the value from a local file.
        #[arg(long, value_parser = existing_file)]
        file: Option<PathBuf>,
    },
    /// List stored references, never their values.
    List,
    /// Remove one stored reference.
    Remove {
        /// Its name, as secret://argus/NAME.
        #[arg(value_name = "REF")]
        name: String,
    },
}

pub(crate) fn run(command: Command) -> ExitCode {
    let done = match command {
        Command::Set { name, stdin, file } => set(&name, stdin, file.as_deref()),
        Command::List => list(),
        Command::Remove { name } => remove(&name),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            anstream::eprintln!("{} {message}", styled(FAILED, "✗"));
            ExitCode::FAILURE
        }
    }
}

fn existing_file(path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    if path.is_file() {
        Ok(path)
    } else {
        Err("there is no such file".to_owned())
    }
}

fn said(error: impl Display) -> String {
    error.to_string()
}

fn set(name: &str, stdin: bool, file: Option<&Path>) -> Result<(), String> {
    let name = SecretRef::parse(name).map_err(said)?;
    let value = if stdin {
        let mut value = String::new();
        io::stdin()
            .read_to_string(&mut value)
            .map_err(|error| format!("the value can't be read: {error}"))?;
        universal_newlines(&value)
    } else if let Some(file) = file {
        let value = std::fs::read_to_string(file)
            .map_err(|error| format!("{} can't be read: {error}", file.display()))?;
        universal_newlines(&value)
    } else {
        ask_for_value()?
    };
    let store = SecretStore::of_user(&process_environment).map_err(said)?;
    store.set(&name, &Secret::from(value)).map_err(said)?;
    anstream::println!("Secret saved.");
    Ok(())
}

fn ask_for_value() -> Result<String, String> {
    if !io::stdin().is_terminal() {
        return Err("nobody can type the value here. Use --stdin or --file.".to_owned());
    }
    let ask = |question: &str| {
        rpassword::prompt_password(question)
            .map_err(|error| format!("the value can't be read: {error}"))
    };
    loop {
        let value = ask("Secret value: ")?;
        if value.is_empty() {
            continue;
        }
        if ask("Repeat for confirmation: ")? == value {
            return Ok(value);
        }
        anstream::eprintln!("The two values are not the same. Try again.");
    }
}

fn list() -> Result<(), String> {
    let store = SecretStore::of_user(&process_environment).map_err(said)?;
    for name in store.names().map_err(said)? {
        anstream::println!("{name}");
    }
    Ok(())
}

fn remove(name: &str) -> Result<(), String> {
    let name = SecretRef::parse(name).map_err(said)?;
    if !agrees(&format!("Remove {name}?"), &mut io::stdin().lock())? {
        return Ok(());
    }
    let store = SecretStore::of_user(&process_environment).map_err(said)?;
    let removed = store.remove(&name).map_err(said)?;
    anstream::println!(
        "{}",
        if removed {
            "Secret removed."
        } else {
            "Secret reference was not found."
        }
    );
    Ok(())
}

/// Ask a yes-or-no question until it is answered. Only Enter means no.
pub(crate) fn agrees(question: &str, answers: &mut dyn io::BufRead) -> Result<bool, String> {
    loop {
        anstream::print!("{question} [y/N]: ");
        io::stdout().flush().map_err(said)?;
        let mut answer = String::new();
        if answers.read_line(&mut answer).map_err(said)? == 0 {
            return Err("no answer, so nothing was done.".to_owned());
        }
        match answer.trim().to_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "" | "n" | "no" => return Ok(false),
            _ => anstream::println!("Answer y or n."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::agrees;

    #[test]
    fn only_a_clear_yes_removes() {
        for (typed, wanted) in [
            ("y\n", Ok(true)),
            (" YES \n", Ok(true)),
            ("maybe\nyes\n", Ok(true)),
            ("\n", Ok(false)),
            ("n\n", Ok(false)),
            ("No", Ok(false)),
        ] {
            assert_eq!(agrees("?", &mut typed.as_bytes()), wanted, "{typed:?}");
        }
        assert!(agrees("?", &mut "what\n".as_bytes()).is_err());
    }
}
