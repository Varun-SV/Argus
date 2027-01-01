//! Starting a project: the `.argus` folder with settings and an example test.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use crate::paths;

/// The settings that a new project gets.
pub const STARTER_CONFIG: &str = include_str!("config.yaml");

/// The example test that a new project gets.
pub const EXAMPLE_TEST: &str = include_str!("notepad.test.yaml");

/// Create `.argus` in the project, with settings, an example test and the folders for
/// results. Files that are there already stay as they are. Returns the `.argus` folder.
///
/// # Errors
/// A folder or file can't be created.
pub fn init(project_dir: &Path) -> io::Result<PathBuf> {
    let argus_dir = paths::resolve(project_dir)?.join(".argus");
    for folder in ["runs", "roam"].map(|name| argus_dir.join(name)) {
        fs::create_dir_all(&folder).map_err(|error| at(&folder, &error))?;
    }
    write_new(&argus_dir.join("config.yaml"), STARTER_CONFIG)?;
    write_new(&argus_dir.join("notepad.test.yaml"), EXAMPLE_TEST)?;
    Ok(argus_dir)
}

/// Write a file unless one is there. Two programs that do this at once don't overwrite
/// each other.
fn write_new(path: &Path, text: &str) -> io::Result<()> {
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => file.write_all(text.as_bytes()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => Err(error),
    }
    .map_err(|error| at(path, &error))
}

/// Name the file or folder in an error.
fn at(path: &Path, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}
