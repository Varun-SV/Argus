//! Where the program of a command is.

use std::ffi::OsString;
use std::path::Path;

/// The system looks for a program itself, in the folders of `PATH`.
#[cfg(not(windows))]
pub(super) fn find(name: &str, _: Option<&Path>) -> OsString {
    name.into()
}

/// On Windows, a program in the folder of the project comes first. One that is a script, as
/// `npm` is, has to be found here, because Windows looks only for `.exe` files.
#[cfg(windows)]
pub(super) fn find(name: &str, directory: Option<&Path>) -> OsString {
    use std::env;

    let as_given = Path::new(name);
    let here = directory.map_or_else(|| env::current_dir().unwrap_or_default(), Path::to_owned);
    let has_folder = name.contains(['\\', '/', ':']);
    let with_ending = |ending: &str| {
        let mut name = as_given.as_os_str().to_owned();
        name.push(ending);
        name
    };
    let path = env::var_os("PATH").unwrap_or_default();
    for ending in ["", ".exe", ".com", ".cmd", ".bat"] {
        if ending.is_empty() && as_given.extension().is_none() {
            continue;
        }
        let name = with_ending(ending);
        let folders = std::iter::once(here.clone()).chain(
            env::split_paths(&path)
                .take_while(|_| !has_folder)
                .filter(|folder| folder.is_absolute()),
        );
        for file in folders.map(|folder| folder.join(&name)) {
            if file.is_file() {
                return file.into();
            }
        }
    }
    // Windows also looks in its own folders, and says so if there is none.
    name.into()
}
