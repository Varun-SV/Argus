//! Where the browsers of this computer are.

use std::ffi::OsString;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// The browsers that Argus can use, the preferred one first: Chrome, then other Chromiums,
/// then Edge (specification 6.2 and Linux platform 4).
pub(super) fn installed(variable: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let places: Vec<PathBuf> = if cfg!(windows) {
        let below = |folders: [&str; 3], path: &str| {
            let folders = folders.into_iter().filter_map(&variable);
            let places = folders.map(|folder| Path::new(&folder).join(path));
            places.collect::<Vec<_>>()
        };
        let folders = ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"];
        [
            below(folders, r"Google\Chrome\Application\chrome.exe"),
            below(folders, r"Microsoft\Edge\Application\msedge.exe"),
        ]
        .concat()
    } else if cfg!(target_os = "macos") {
        let home = variable("HOME").map(|home| Path::new(&home).join("Applications"));
        let folders = [Some(PathBuf::from("/Applications")), home];
        let names = ["Google Chrome", "Chromium", "Microsoft Edge"];
        let places = names.into_iter().flat_map(|name| {
            let program = format!("{name}.app/Contents/MacOS/{name}");
            let folders = folders.iter().flatten();
            folders.map(move |folder| folder.join(&program))
        });
        places.collect()
    } else {
        let names = [
            "google-chrome-stable",
            "google-chrome",
            "chromium",
            "chromium-browser",
            "microsoft-edge-stable",
        ];
        let path = variable("PATH").unwrap_or_default();
        let folders = std::env::split_paths(&path).filter(|folder| folder.is_absolute());
        let folders: Vec<PathBuf> = folders.collect();
        let places = names.iter().filter_map(|name| {
            folders
                .iter()
                .map(|folder| folder.join(name))
                .find(|p| p.is_file())
        });
        places.collect()
    };
    places.into_iter().filter(|place| place.is_file()).collect()
}

/// Whether a browser on Linux is shut off from the files and the pipes that Argus gives it.
/// Ubuntu's own Chromium is, because it comes as a Snap.
pub(super) fn is_confined(program: &Path) -> bool {
    /// The start of a program that only leads to the real one is enough.
    const START: u64 = 4096;
    let real = program.canonicalize();
    let real = real.as_deref().unwrap_or(program);
    let leads_to_snap = |text: &str| text.contains("/snap/") || text.contains("flatpak run");
    if program.starts_with("/snap")
        || real.ends_with("snap")
        || real.starts_with("/var/lib/flatpak")
    {
        return true;
    }
    let mut start = Vec::new();
    // A program that can't be read is none that leads to another one.
    let _ = File::open(real).and_then(|file| file.take(START).read_to_end(&mut start));
    start.starts_with(b"#!") && leads_to_snap(&String::from_utf8_lossy(&start))
}
