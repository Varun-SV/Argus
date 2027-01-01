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
pub(crate) fn find(name: &str, directory: Option<&Path>) -> OsString {
    use std::env;

    let here = directory.map_or_else(|| env::current_dir().unwrap_or_default(), Path::to_owned);
    let path = env::var_os("PATH").unwrap_or_default();
    // Windows also looks in its own folders, and says so if there is none.
    search(name, &here, &path).unwrap_or_else(|| name.into())
}

/// The first folder that has it counts, whatever its ending is there. So a script of the
/// project isn't hidden by a program that is installed.
#[cfg(any(windows, test))]
fn search(name: &str, here: &Path, path: &std::ffi::OsStr) -> Option<OsString> {
    let has_folder = name.contains(['\\', '/', ':']);
    let has_ending = Path::new(name).extension().is_some();
    let endings = ["", ".exe", ".com", ".cmd", ".bat"];
    let installed =
        std::env::split_paths(path).filter(|folder| !has_folder && folder.is_absolute());
    std::iter::once(here.to_owned())
        .chain(installed)
        .find_map(|folder| {
            let endings = endings.iter().skip(usize::from(!has_ending));
            let mut files = endings.map(|ending| folder.join(format!("{name}{ending}")));
            files.find(|file| file.is_file()).map(Into::into)
        })
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;

    use super::search;

    #[test]
    fn the_first_folder_counts() {
        let root = tempfile::tempdir().unwrap();
        let [here, first, second] = ["here", "first", "second"].map(|name| root.path().join(name));
        for (folder, files) in [
            (&here, &["tool.cmd", "data.txt", "data.txt.exe"][..]),
            (&first, &["tool.exe", "npm", "npm.cmd", "node.bat"]),
            (&second, &["npm.exe", "node.exe", "python3.12.exe"]),
        ] {
            fs::create_dir(folder).unwrap();
            for file in files {
                fs::write(folder.join(file), "").unwrap();
            }
        }
        let path = env::join_paths(["relative".as_ref(), first.as_path(), &second]).unwrap();
        let found = |name: &str| search(name, &here, &path);
        for (name, file) in [
            ("tool", here.join("tool.cmd")),
            ("tool.exe", first.join("tool.exe")),
            // One without an ending is no program in Windows.
            ("npm", first.join("npm.cmd")),
            ("node", first.join("node.bat")),
            ("data.txt", here.join("data.txt")),
            ("python3.12", second.join("python3.12.exe")),
        ] {
            assert_eq!(found(name), Some(file.into()), "{name}");
        }
        assert_eq!(found("nothing"), None);
        // With a folder, it is only looked for there.
        assert_eq!(found("./tool.exe"), None);
        assert_eq!(found("./tool"), Some(here.join("./tool.cmd").into()));
    }
}
