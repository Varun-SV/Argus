//! Files that only this user can read, and that nobody sees half written.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use argus_core::paths;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// A folder that only this user can open. It is created where it is missing.
pub(crate) fn private_folder(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    paths::refuse_link(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// Put the whole content in place at once.
pub(crate) fn write(path: &Path, content: &[u8]) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    let mut tries = 0;
    loop {
        match file.persist(path) {
            Ok(_) => return Ok(()),
            // Windows doesn't replace a file while somebody reads it.
            Err(error)
                if cfg!(windows)
                    && error.error.kind() == io::ErrorKind::PermissionDenied
                    && tries < 20 =>
            {
                tries += 1;
                file = error.file;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error.error),
        }
    }
}

/// Write a value as JSON.
pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write(path, &serde_json::to_vec(value)?)
}

/// Read a value from JSON. `None` if the file is missing.
///
/// # Errors
/// It can't be read, or holds something else.
pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match read(path, 1024 * 1024) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = paths::open_own_file(path, OpenOptions::new().read(true))?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// One thing that only one program does at a time. It ends with the program, however that
/// ends.
#[derive(Debug)]
pub(crate) struct Lease {
    _file: File,
}

impl Lease {
    /// `None` if another program has it for longer than `wait`.
    pub(crate) fn take(path: &Path, wait: Duration) -> io::Result<Option<Self>> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file = paths::open_own_file(path, &mut options)?;
        let until = Instant::now() + wait;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(Self { _file: file })),
                Err(TryLockError::Error(error)) => return Err(error),
                Err(TryLockError::WouldBlock) if Instant::now() >= until => return Ok(None),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// Whether a program has it now.
    pub(crate) fn is_taken(path: &Path) -> bool {
        // A shared lock is enough to find out, and two that look don't see each other.
        let file = paths::open_own_file(path, OpenOptions::new().read(true));
        file.is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
    }
}

/// Remove a file. One that is missing is fine.
pub(crate) fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// `name` in a folder, for a name that came from elsewhere and was checked.
pub(crate) fn in_folder(folder: &Path, name: &str) -> PathBuf {
    debug_assert!(!name.contains(['/', '\\', ':']) && !name.starts_with('.'));
    folder.join(name)
}

/// One line of readable text from another PC. What can't be printed goes away.
pub(crate) fn clean(text: &str, longest: usize) -> String {
    let odd = |ch: &char| {
        ch.is_control()
            // Characters that turn the direction of text or can't be seen.
            || matches!(ch, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
                | '\u{e000}'..='\u{f8ff}' | '\u{e0000}'..='\u{10ffff}')
    };
    let spaced = text
        .chars()
        .take(longest * 4)
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch });
    let kept: String = spaced.filter(|ch| !odd(ch)).collect();
    let line = kept.split(' ').filter(|word| !word.is_empty());
    let line = line.collect::<Vec<_>>().join(" ");
    if line.chars().count() <= longest {
        return line;
    }
    let start: String = line.chars().take(longest - 1).collect();
    format!("{}…", start.trim_end())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Lease, clean, private_folder, read_json, write_json};

    #[test]
    fn text_from_elsewhere_is_one_readable_line() {
        for (text, line) in [
            ("  PC\n\tin  lab ", "PC in lab"),
            ("\u{1b}[31mred\u{202e}der\u{200b}", "[31mredder"),
            ("ログイン", "ログイン"),
            ("", ""),
            ("abcdefghijk", "abcdefghi…"),
            ("abcdefgh ijk", "abcdefgh…"),
        ] {
            assert_eq!(clean(text, 10), line, "{text:?}");
        }
    }

    #[test]
    fn a_lease_is_for_one() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("lock");
        assert!(!Lease::is_taken(&path));
        let lease = Lease::take(&path, Duration::ZERO).unwrap().unwrap();
        assert!(Lease::is_taken(&path) && Lease::is_taken(&path));
        assert!(Lease::take(&path, Duration::ZERO).unwrap().is_none());
        drop(lease);
        assert!(!Lease::is_taken(&path));
        assert!(Lease::take(&path, Duration::ZERO).unwrap().is_some());
    }

    #[test]
    fn files_are_private() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("a/b");
        private_folder(&folder).unwrap();
        let path = folder.join("x.json");
        assert_eq!(read_json::<Vec<u8>>(&path).unwrap(), None);
        for value in [vec![1], vec![2, 3]] {
            write_json(&path, &value).unwrap();
            assert_eq!(read_json(&path).unwrap(), Some(value));
        }
        assert!(read_json::<String>(&path).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&folder), mode(&path)), (0o700, 0o600));
        }
    }
}
