//! Paths as the Python version writes and compares them.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::config::Environment;

/// `Path.resolve()`: absolute, without `..`, and with links followed as far as the path
/// exists.
///
/// # Errors
/// The current directory of a relative path is not available.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    // The longest part that exists can be followed. The rest is taken as written.
    let mut rest = Vec::new();
    let mut existing = absolute.as_path();
    loop {
        if let Ok(found) = existing.canonicalize() {
            let mut resolved = without_verbatim_prefix(found);
            for part in rest.iter().rev() {
                match part {
                    Component::ParentDir => {
                        resolved.pop();
                    }
                    other => resolved.push(other),
                }
            }
            return Ok(resolved);
        }
        let (Some(parent), Some(last)) = (existing.parent(), existing.components().next_back())
        else {
            return Ok(absolute);
        };
        rest.push(last);
        existing = parent;
    }
}

/// Whether the entry itself is a link, or on Windows a junction or another reparse point.
#[must_use]
pub fn is_link(entry: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if entry.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    entry.file_type().is_symlink()
}

/// A link on the way to a place where Argus keeps something of the user's, or the place
/// itself. It could send the files somewhere else.
///
/// Links that belong to the system don't count: `/tmp`, `/var` and `/etc`, and those that
/// lead to the user's own folders, such as a home folder on another disk or an application
/// folder that the company keeps elsewhere (specification, PTH-02). Every link below those
/// folders counts.
///
/// # Errors
/// A part of the path can't be looked at.
pub fn link_on_the_way(path: &Path, env: Environment<'_>) -> io::Result<Option<PathBuf>> {
    let folders = user_folders(env);
    for part in path.ancestors() {
        let of_the_system = cfg!(unix)
            && ["/tmp", "/var", "/etc"]
                .iter()
                .any(|link| part == Path::new(link));
        if of_the_system {
            continue;
        }
        let Some(found) = look_at(part)? else {
            continue;
        };
        if is_link(&found) && !(is_trusted(&found) && leads_to(part, &folders)) {
            return Ok(Some(part.to_owned()));
        }
    }
    Ok(None)
}

/// The entry itself, without following it. `None` if there is none, or if what stands there
/// can't be reached by this path.
pub(crate) fn look_at(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found)),
        Err(error) if is_missing(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn is_missing(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) {
        return true;
    }
    #[cfg(unix)]
    let codes = [rustix::io::Errno::LOOP.raw_os_error()];
    // The drive is not ready, the name can't exist, or the link leads nowhere.
    #[cfg(windows)]
    let codes = [21, 123, 1921];
    error
        .raw_os_error()
        .is_some_and(|code| codes.contains(&code))
}

/// The folders that the system gives this user.
fn user_folders(env: Environment<'_>) -> Vec<PathBuf> {
    let named = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let home = home_folder(env);
    let in_home = |path: &str| home.as_ref().map(|home| home.join(path));
    let mut folders = if cfg!(windows) {
        vec![
            named("APPDATA"),
            named("LOCALAPPDATA"),
            in_home("AppData\\Local"),
        ]
    } else if cfg!(target_os = "macos") {
        vec![in_home("Library/Application Support")]
    } else {
        vec![
            named("XDG_DATA_HOME").or_else(|| in_home(".local/share")),
            named("XDG_STATE_HOME").or_else(|| in_home(".local/state")),
        ]
    };
    // This one names Argus's own folder, so only the folders above it are given.
    let state = env("ARGUS_GUI_STATE_DIR").and_then(|path| expand_home(&path, env));
    folders.push(state.and_then(|path| path.parent().map(Path::to_owned)));
    folders.push(home);
    let folders = folders.into_iter().flatten();
    folders.filter(|folder| folder.is_absolute()).collect()
}

/// On Linux and macOS a link must belong to the administrator or to this user, so that
/// nobody else can place one in a shared folder.
#[cfg(unix)]
fn is_trusted(link: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    link.uid() == 0 || link.uid() == rustix::process::getuid().as_raw()
}

#[cfg(windows)]
fn is_trusted(_: &Metadata) -> bool {
    true
}

fn leads_to(link: &Path, folders: &[PathBuf]) -> bool {
    let link = PathBuf::from(compared(link));
    folders
        .iter()
        .any(|folder| Path::new(&compared(folder)).starts_with(&link))
}

/// `os.path.normcase()`: a path as the system compares it.
pub(crate) fn compared(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('/', "\\").to_lowercase()
    } else {
        text.into_owned()
    }
}

/// Argus names what belongs to a project, but is kept outside of it, by the start of the
/// SHA-256 of the project's path.
#[must_use]
pub fn short_digest(path: &str) -> String {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, path.as_bytes());
    let start = digest.as_ref().iter().take(12);
    start.map(|byte| format!("{byte:02x}")).collect()
}

/// A folder in a project, created where it is missing. A link in place of one of the `names`
/// would send files out of the project.
///
/// # Errors
/// There is such a link, or a folder can't be created.
pub fn own_folder(project_dir: &Path, names: &[&str]) -> io::Result<PathBuf> {
    let mut folder = fs::canonicalize(project_dir).and_then(|_| resolve(project_dir))?;
    for name in names {
        folder.push(name);
        refuse_link(&folder)?;
        match fs::create_dir(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        refuse_link(&folder)?;
        if !folder.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("{} is not a folder", folder.display()),
            ));
        }
    }
    Ok(folder)
}

/// # Errors
/// There is a link, or it can't be looked at.
pub fn refuse_link(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(found) if is_link(&found) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} cannot be a link to somewhere else", path.display()),
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Open a file that belongs to the place where it is: no link, and no second name for a file
/// somewhere else. A new one is readable only for this user.
///
/// # Errors
/// It can't be opened, or it is something else.
pub fn open_own_file(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    refuse_link(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        options.mode(0o600).custom_flags(flags.bits().cast_signed());
    }
    let file = options.open(path)?;
    expect_own_file(&file, path)?;
    Ok(file)
}

/// Check that an open file is still the one with this name, and has no other.
///
/// # Errors
/// It isn't, or it can't be looked at.
pub fn expect_own_file(file: &File, path: &Path) -> io::Result<()> {
    let opened = file.metadata()?;
    let named = fs::symlink_metadata(path)?;
    if opened.is_file() && !is_link(&named) && is_the_only_name(file, &opened, path, &named)? {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{} must be a file of its own", path.display()),
    ))
}

#[cfg(unix)]
fn is_the_only_name(_: &File, opened: &Metadata, _: &Path, named: &Metadata) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    Ok(opened.nlink() == 1 && (opened.dev(), opened.ino()) == (named.dev(), named.ino()))
}

#[cfg(windows)]
fn is_the_only_name(file: &File, _: &Metadata, path: &Path, _: &Metadata) -> io::Result<bool> {
    use winapi_util::{Handle, file::information};
    let opened = information(file)?;
    let named = information(Handle::from_path_any(path)?)?;
    let identity =
        |found: &winapi_util::file::Information| (found.volume_serial_number(), found.file_index());
    Ok(opened.number_of_links() == 1 && identity(&opened) == identity(&named))
}

/// Windows answers with `\\?\C:\...`, which other programs and Python do not use.
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    let Some(text) = path.to_str() else {
        return path;
    };
    match text.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => PathBuf::from(format!(r"\\{share}")),
            None if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
            None => path,
        },
        None => path,
    }
}

/// `Path.expanduser()`: a leading `~` is the user's home folder. `None` if the path names
/// another user's home or if there is no home folder.
#[must_use]
pub fn expand_home(path: &str, env: Environment<'_>) -> Option<PathBuf> {
    let Some(rest) = path.strip_prefix('~') else {
        return Some(PathBuf::from(path));
    };
    let separator = |ch: char| ch == '/' || (cfg!(windows) && ch == '\\');
    if !rest.is_empty() && !rest.starts_with(separator) {
        return None;
    }
    let home = home_folder(env)?;
    let rest = rest.trim_start_matches(separator);
    Some(if rest.is_empty() {
        home
    } else {
        home.join(rest)
    })
}

/// The user's home folder.
pub(crate) fn home_folder(env: Environment<'_>) -> Option<PathBuf> {
    env(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_is_expanded_only_at_the_start() {
        let env = |name: &str| (name != "HOME_IS_MISSING").then(|| "/home/me".to_owned());
        let expand = |path: &str| expand_home(path, &env).map(|path| path.display().to_string());
        assert_eq!(expand("~").as_deref(), Some("/home/me"));
        assert_eq!(expand("a/~/b").as_deref(), Some("a/~/b"));
        assert_eq!(expand("~someone/x"), None);
        assert_eq!(expand_home("~/x", &|_| None), None);
        assert_eq!(
            expand_home("~//x", &env),
            Some(Path::new("/home/me").join("x"))
        );
    }

    #[test]
    fn a_path_that_does_not_exist_yet_is_resolved_as_far_as_it_does() {
        let here = resolve(Path::new(".")).unwrap();
        assert!(here.is_absolute());
        assert!(!here.display().to_string().starts_with(r"\\?\"));
        assert_eq!(
            resolve(Path::new("./not/there/../yet")).unwrap(),
            here.join("not").join("yet")
        );
    }
}
