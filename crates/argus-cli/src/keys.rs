//! `argus keys`: the key that signs the runs of this user (SIG-01).
//!
//! It is kept encrypted like the secrets, but in a folder of its own. A project can name any
//! secret in its settings, for example as the key of a model service, and a foreign project
//! must not get hold of this one.

use std::io;
use std::process::ExitCode;

use argus_ates::SigningKey;
use argus_core::config::process_environment;
use argus_core::secret::{SecretError, SecretRef, SecretStore, keys_dir};
use clap::Subcommand;

use crate::output::{STRONG, failed, styled};
use crate::secrets::agrees;

const NAME: &str = "secret://argus/signing-key";

#[derive(Debug, Clone, Copy, Subcommand)]
pub(crate) enum Command {
    /// Make a key. From then on, every test and every roam on this computer is signed with it.
    Create,
    /// Show the public half, for those who check your results.
    Show,
    /// Remove the key. Results that were signed with it stay valid.
    Remove,
}

pub(crate) fn run(command: Command) -> ExitCode {
    let done = match command {
        Command::Create => create(),
        Command::Show => show(),
        Command::Remove => remove(),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => failed(message),
    }
}

fn with_store<T>(
    act: impl FnOnce(&SecretStore<'static>, &SecretRef) -> Result<T, SecretError>,
) -> Result<T, String> {
    let act = || {
        let folder = keys_dir(&process_environment)?;
        let store = SecretStore::in_folder(folder, &process_environment)?;
        act(&store, &SecretRef::parse(NAME)?)
    };
    act().map_err(|error| format!("the signing key can't be used: {error}"))
}

/// The key of this user, or `None` if runs aren't signed here.
pub(crate) fn signing_key() -> Result<Option<SigningKey>, String> {
    let Some(secret) = with_store(SecretStore::get)? else {
        return Ok(None);
    };
    let key = SigningKey::from_secret(&secret);
    key.map(Some)
        .ok_or_else(|| "the signing key is damaged. `argus-next keys remove` removes it.".into())
}

fn create() -> Result<(), String> {
    if let Some(key) = signing_key()? {
        return Err(format!(
            "there is a key already: {}\nRemove it first if you want another one.",
            key.public()
        ));
    }
    let key = SigningKey::generate();
    let key = key.ok_or_else(|| "this computer gives no random numbers".to_owned())?;
    with_store(|store, name| store.set(name, key.secret()))?;
    anstream::println!(
        "Every test and every roam of argus-next on this computer is signed from now on. Your key:"
    );
    anstream::println!("\n  {}\n", styled(STRONG, key.public()));
    anstream::println!(
        "Give it to whoever checks your results, but not together with a result: a forger would \
         send their own key along. They check the folder of a run with"
    );
    anstream::println!("\n  argus-next verify FOLDER --key KEY");
    Ok(())
}

fn show() -> Result<(), String> {
    let key = signing_key()?;
    let key = key.ok_or("there is no key yet. `argus-next keys create` makes one.")?;
    anstream::println!("{}", key.public());
    Ok(())
}

fn remove() -> Result<(), String> {
    let question = "Remove the signing key? It can't be brought back. New runs won't be signed.";
    if !agrees(question, &mut io::stdin().lock())? {
        return Ok(());
    }
    let removed = with_store(SecretStore::remove)?;
    anstream::println!(
        "{}",
        if removed {
            "Key removed."
        } else {
            "There was no key."
        }
    );
    Ok(())
}
