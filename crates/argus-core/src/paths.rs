//! Paths as the Python version writes and compares them.

use std::path::{Component, Path, PathBuf};

/// `Path.resolve()`: absolute, without `..`, and with links followed as far as the path
/// exists.
///
/// # Errors
/// The current directory of a relative path is not available.
pub fn resolve(path: &Path) -> std::io::Result<PathBuf> {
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
pub fn is_link(entry: &std::fs::Metadata) -> bool {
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

/// A folder in a project, created where it is missing. A link in place of one of the `names`
/// would send files out of the project.
pub(crate) fn own_folder(project_dir: &Path, names: &[&str]) -> std::io::Result<PathBuf> {
    use std::io::{Error, ErrorKind};
    let mut folder = std::fs::canonicalize(project_dir).and_then(|_| resolve(project_dir))?;
    for name in names {
        folder.push(name);
        refuse_link(&folder)?;
        match std::fs::create_dir(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        refuse_link(&folder)?;
        if !folder.is_dir() {
            return Err(Error::new(
                ErrorKind::NotADirectory,
                format!("{} is not a folder", folder.display()),
            ));
        }
    }
    Ok(folder)
}

/// # Errors
/// There is a link, or it can't be looked at.
pub(crate) fn refuse_link(path: &Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    match std::fs::symlink_metadata(path) {
        Ok(found) if is_link(&found) => Err(Error::new(
            ErrorKind::InvalidInput,
            format!("{} cannot be a link to somewhere else", path.display()),
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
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
pub fn expand_home(path: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let Some(rest) = path.strip_prefix('~') else {
        return Some(PathBuf::from(path));
    };
    let separator = |ch: char| ch == '/' || (cfg!(windows) && ch == '\\');
    if !rest.is_empty() && !rest.starts_with(separator) {
        return None;
    }
    let home =
        env(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|home| !home.is_empty())?;
    let rest = rest.trim_start_matches(separator);
    Some(if rest.is_empty() {
        PathBuf::from(home)
    } else {
        Path::new(&home).join(rest)
    })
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
