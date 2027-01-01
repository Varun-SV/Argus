//! The secret store of a user (specification C-06).
//!
//! It is an SQLite file in the user's application folder, shared with the Python version.
//! Values are encrypted before SQLite sees them. Windows does it for the signed-in user
//! (DPAPI). Elsewhere it is AES-GCM with a key in a file beside it that only the user can
//! read, which protects copies of the database.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::{Connection, MAIN_DB, OpenFlags, OptionalExtension as _};

use super::Secret;
use crate::config::Environment;
use crate::paths;

const PREFIX: &str = "secret://argus/";
const DATABASE: &str = "secrets.sqlite3";
/// Windows keeps the key itself.
#[cfg(unix)]
const KEY: &str = "secrets.key";

/// Why a secret can't be saved or read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretError(String);

impl SecretError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// The message with its cause, which never holds a value.
    fn caused(message: &str, cause: impl fmt::Display) -> Self {
        Self(format!("{message}: {cause}"))
    }
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SecretError {}

/// Name of a secret: `secret://argus/NAME`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRef(String);

impl SecretRef {
    /// Check a name. `SECRET://ARGUS/` in capitals is the same place, and everything after
    /// it is taken as written.
    ///
    /// # Errors
    /// It is no such name.
    pub fn parse(text: &str) -> Result<Self, SecretError> {
        let name = text
            .split_at_checked(PREFIX.len())
            .filter(|(prefix, _)| prefix.eq_ignore_ascii_case(PREFIX))
            .map(|(_, name)| name)
            .filter(|name| {
                name.len() <= 128
                    && name.starts_with(|ch: char| ch.is_ascii_alphanumeric())
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._/-".contains(&byte))
                    && name.split('/').all(|part| part != "..")
            });
        name.map(|name| Self(format!("{PREFIX}{name}")))
            .ok_or_else(|| SecretError::new("secret reference must be a secret://argus/ name"))
    }

    /// The whole reference.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SecretRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where the store of this user is.
///
/// # Errors
/// The system doesn't say where the user's application folder is.
pub fn default_dir(env: Environment<'_>) -> Result<PathBuf, SecretError> {
    let named = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let home = || {
        paths::home_folder(env)
            .ok_or_else(|| SecretError::new("the Argus secret store needs a home folder"))
    };
    if cfg!(windows) {
        return named("APPDATA")
            .map(|folder| folder.join("Argus").join("Secrets"))
            .ok_or_else(|| SecretError::new("APPDATA is required for the Argus secret store"));
    }
    if cfg!(target_os = "macos") {
        return Ok(home()?.join("Library/Application Support/Argus/Secrets"));
    }
    let data = match named("XDG_DATA_HOME") {
        Some(folder) if !folder.is_absolute() => {
            return Err(SecretError::new("XDG_DATA_HOME must be absolute"));
        }
        Some(folder) => folder,
        None => home()?.join(".local/share"),
    };
    Ok(data.join("argus").join("secrets"))
}

/// Where the keys of this user are that no project may use. A project can name every secret of
/// the store in its settings.
///
/// # Errors
/// As above.
pub fn keys_dir(env: Environment<'_>) -> Result<PathBuf, SecretError> {
    let name = if cfg!(any(windows, target_os = "macos")) {
        "Keys"
    } else {
        "keys"
    };
    Ok(default_dir(env)?.with_file_name(name))
}

/// A secret store in a folder. The folder appears when the first secret is saved.
pub struct SecretStore<'a> {
    root: PathBuf,
    env: Environment<'a>,
}

impl fmt::Debug for SecretStore<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretStore")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl<'a> SecretStore<'a> {
    /// The store of this user.
    ///
    /// # Errors
    /// See [`default_dir`].
    pub fn of_user(env: Environment<'a>) -> Result<Self, SecretError> {
        Self::in_folder(default_dir(env)?, env)
    }

    /// The store in this folder.
    ///
    /// # Errors
    /// The path is relative.
    pub fn in_folder(root: PathBuf, env: Environment<'a>) -> Result<Self, SecretError> {
        if !root.is_absolute() {
            return Err(SecretError::new("secret store path must be absolute"));
        }
        Ok(Self { root, env })
    }

    /// Save a secret, also over an earlier one of that name.
    ///
    /// # Errors
    /// The value is empty, or the store can't be used.
    pub fn set(&self, name: &SecretRef, value: &Secret) -> Result<(), SecretError> {
        if value.is_empty() {
            return Err(SecretError::new("secret value must be nonempty text"));
        }
        self.create_folder()?;
        let hidden = self.hide(name, value)?;
        let database = self.create_database()?;
        let now = format!("{:.6}", jiff::Timestamp::now());
        database
            .execute(
                "INSERT INTO secrets(ref, protected, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(ref) DO UPDATE SET protected=excluded.protected, \
                 updated_at=excluded.updated_at",
                (name.as_str(), hidden, now),
            )
            .map(drop)
            .map_err(|error| SecretError::caused("cannot save Argus secret", error))
    }

    /// Read a secret. `None` if there is none of that name.
    ///
    /// # Errors
    /// The store can't be used, or the value was changed or belongs to another user.
    pub fn get(&self, name: &SecretRef) -> Result<Option<Secret>, SecretError> {
        let Some(database) = self.open_database()? else {
            return Ok(None);
        };
        let hidden: Option<Vec<u8>> = database
            .query_row(
                "SELECT protected FROM secrets WHERE ref=?1",
                [name.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| SecretError::caused("cannot resolve Argus secret", error))?;
        hidden.map(|hidden| self.show(name, &hidden)).transpose()
    }

    /// The names of all secrets, sorted.
    ///
    /// # Errors
    /// The store can't be used.
    pub fn names(&self) -> Result<Vec<String>, SecretError> {
        let Some(database) = self.open_database()? else {
            return Ok(Vec::new());
        };
        let read = || -> rusqlite::Result<Vec<String>> {
            database
                .prepare("SELECT ref FROM secrets ORDER BY ref")?
                .query_map((), |row| row.get(0))?
                .collect()
        };
        read().map_err(|error| SecretError::caused("cannot list Argus secret references", error))
    }

    /// Remove a secret. `false` if there was none of that name.
    ///
    /// # Errors
    /// The store can't be used.
    pub fn remove(&self, name: &SecretRef) -> Result<bool, SecretError> {
        let Some(database) = self.open_database()? else {
            return Ok(false);
        };
        database
            .execute("DELETE FROM secrets WHERE ref=?1", [name.as_str()])
            .map(|count| count != 0)
            .map_err(|error| SecretError::caused("cannot delete Argus secret", error))
    }

    // ------------------------------------------------------------ files ----

    fn refuse_links(&self) -> Result<(), SecretError> {
        match paths::link_on_the_way(&self.root, self.env) {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(SecretError::new(
                "secret store directory must not be a symlink or reparse point",
            )),
            Err(error) => Err(cannot_prepare(&error)),
        }
    }

    fn create_folder(&self) -> Result<(), SecretError> {
        self.refuse_links()?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder
            .create(&self.root)
            .map_err(|error| cannot_prepare(&error))?;
        self.refuse_links()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&self.root, fs::Permissions::from_mode(0o700))
                .map_err(|error| cannot_prepare(&error))?;
        }
        Ok(())
    }

    /// A file of the store, or `None` if it is missing. Nobody else may read it, and it has
    /// to be a file of its own.
    fn private_file(&self, name: &str) -> Result<Option<PathBuf>, SecretError> {
        let path = self.root.join(name);
        let found = paths::look_at(&path).map_err(|error| {
            SecretError::caused("Argus secret store file is unavailable", error)
        })?;
        let Some(found) = found else {
            return Ok(None);
        };
        if paths::is_link(&found) {
            return Err(SecretError::new(
                "Argus secret store file must not be a symlink or reparse point",
            ));
        }
        #[cfg(unix)]
        let open_to_others = {
            use std::os::unix::fs::PermissionsExt as _;
            found.permissions().mode() & 0o077 != 0
        };
        #[cfg(windows)]
        let open_to_others = false;
        if !found.is_file() || open_to_others {
            return Err(SecretError::new(
                "Argus secret store file has unsafe permissions or type",
            ));
        }
        Ok(Some(path))
    }

    /// Create a file with this content, unless another Argus was faster. It is never seen
    /// half written.
    fn create_file(&self, name: &str, content: &[u8]) -> io::Result<()> {
        use io::Write as _;
        let mut file = tempfile::Builder::new()
            .prefix(".unfinished-")
            .tempfile_in(&self.root)?;
        file.write_all(content)?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(self.root.join(name)) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error),
        }
    }

    fn open_database(&self) -> Result<Option<Connection>, SecretError> {
        self.refuse_links()?;
        let Some(path) = self.private_file(DATABASE)? else {
            return Ok(None);
        };
        let database = connect(&path).map_err(|error| cannot_open(&error))?;
        // An Argus that stopped while it made the store leaves one without a table.
        let is_ready = database.table_exists(None, "secrets");
        match is_ready {
            Ok(true) => Ok(Some(database)),
            Ok(false) => Ok(None),
            Err(error) => Err(cannot_open(&error)),
        }
    }

    fn create_database(&self) -> Result<Connection, SecretError> {
        let missing = || SecretError::new("cannot create Argus secret store file");
        if self.private_file(DATABASE)?.is_none() {
            self.create_file(DATABASE, b"").map_err(|error| {
                SecretError::caused("cannot create Argus secret store file", error)
            })?;
        }
        let path = self.private_file(DATABASE)?.ok_or_else(missing)?;
        connect(&path)
            .and_then(|database| {
                database.execute_batch(
                    "CREATE TABLE IF NOT EXISTS secrets (\
                     ref TEXT PRIMARY KEY, protected BLOB NOT NULL, updated_at TEXT NOT NULL)",
                )?;
                Ok(database)
            })
            .map_err(|error| cannot_open(&error))
    }
}

fn cannot_prepare(error: &io::Error) -> SecretError {
    SecretError::caused("cannot prepare Argus secret store", error)
}

fn cannot_open(error: &rusqlite::Error) -> SecretError {
    SecretError::caused("cannot open Argus secret store", error)
}

fn cannot_resolve() -> SecretError {
    SecretError::new("Argus secret cannot be resolved")
}

/// Open the database for reading and writing.
fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let started = Instant::now();
    let database = loop {
        let opened = Connection::open_with_flags(path, flags)
            .and_then(|database| Ok((database.is_readonly(MAIN_DB)?, database)));
        // On Windows, someone else may have the file for a moment, such as the Argus that has
        // just made it or a virus scanner. SQLite then opens it only for reading, or not.
        let is_worth_a_wait = cfg!(windows) && started.elapsed() < Duration::from_secs(2);
        if !is_worth_a_wait || matches!(opened, Ok((false, _))) {
            break opened?.1;
        }
        drop(opened);
        thread::sleep(Duration::from_millis(20));
    };
    database.busy_timeout(Duration::from_secs(30))?;
    // What is removed or replaced is overwritten in the file.
    database.pragma_update_and_check(None, "secure_delete", "ON", |_| Ok(()))?;
    Ok(database)
}

fn text(bytes: Vec<u8>) -> Result<Secret, SecretError> {
    String::from_utf8(bytes)
        .map(Secret::from)
        .map_err(|_| cannot_resolve())
}

// -------------------------------------------------------------- encryption ----

#[cfg(windows)]
impl SecretStore<'_> {
    fn hide(&self, _: &SecretRef, value: &Secret) -> Result<Vec<u8>, SecretError> {
        let mut hidden = argus_platform::protect::protect(value.expose().as_bytes())
            .map_err(|error| SecretError::caused("Windows could not protect a secret", error))?;
        hidden.insert(0, b'D');
        Ok(hidden)
    }

    fn show(&self, _: &SecretRef, hidden: &[u8]) -> Result<Secret, SecretError> {
        let [b'D', hidden @ ..] = hidden else {
            return Err(SecretError::new("Argus secret format is unsupported"));
        };
        text(argus_platform::protect::unprotect(hidden).map_err(|_| cannot_resolve())?)
    }
}

#[cfg(unix)]
impl SecretStore<'_> {
    /// `A`, a number that is used once, and the encrypted text with its seal. The name is
    /// part of the seal, so that a value can't be moved to another name.
    fn hide(&self, name: &SecretRef, value: &Secret) -> Result<Vec<u8>, SecretError> {
        use aws_lc_rs::aead::{Aad, NONCE_LEN, Nonce};

        let failed = |_| SecretError::new("cannot encrypt Argus secret");
        if self.private_file(KEY)?.is_none() {
            self.create_file(KEY, &random::<32>()?)
                .map_err(|error| SecretError::caused("cannot create Argus secret key", error))?;
        }
        let key = self.key()?.ok_or_else(cannot_resolve)?;
        let nonce = random::<NONCE_LEN>()?;
        let mut sealed = value.expose().as_bytes().to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(name.as_str()),
            &mut sealed,
        )
        .map_err(failed)?;
        Ok([&b"A"[..], &nonce, &sealed].concat())
    }

    fn show(&self, name: &SecretRef, hidden: &[u8]) -> Result<Secret, SecretError> {
        use aws_lc_rs::aead::{Aad, NONCE_LEN, Nonce};

        let parts = hidden
            .strip_prefix(b"A")
            .and_then(|rest| rest.split_first_chunk::<NONCE_LEN>());
        let Some((nonce, sealed)) = parts else {
            return Err(SecretError::new("Argus secret format is unsupported"));
        };
        let key = self.key()?.ok_or_else(cannot_resolve)?;
        let mut sealed = sealed.to_vec();
        let opened = key
            .open_in_place(
                Nonce::assume_unique_for_key(*nonce),
                Aad::from(name.as_str()),
                &mut sealed,
            )
            .map_err(|_| cannot_resolve())?;
        text(opened.to_vec())
    }

    fn key(&self) -> Result<Option<aws_lc_rs::aead::LessSafeKey>, SecretError> {
        use aws_lc_rs::aead::{AES_256_GCM, LessSafeKey, UnboundKey};

        let Some(path) = self.private_file(KEY)? else {
            return Ok(None);
        };
        let bytes = fs::read(path)
            .map_err(|error| SecretError::caused("cannot access Argus secret key", error))?;
        UnboundKey::new(&AES_256_GCM, &bytes)
            .map(|key| Some(LessSafeKey::new(key)))
            .map_err(|_| SecretError::new("Argus secret key is invalid"))
    }
}

#[cfg(unix)]
fn random<const N: usize>() -> Result<[u8; N], SecretError> {
    use aws_lc_rs::rand::{SecureRandom as _, SystemRandom};
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| SecretError::new("this computer gives no random numbers"))?;
    Ok(bytes)
}
