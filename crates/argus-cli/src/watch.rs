//! `argus watch`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use argus_core::stop::Stop;

use crate::output::{QUIET, failed, project_config, styled};
use crate::run::{How, Runner, print_provider, shown, stop_on_interrupt, test_files, warn};

/// How often Argus looks at the files.
const LOOKS: Duration = Duration::from_millis(500);

/// What `argus watch` can be told.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// A test file, also by its name in .argus/. Otherwise every .argus/*.test.yaml.
    test: Option<String>,
    #[command(flatten)]
    how: How,
}

pub(crate) fn run(options: &Options) -> ExitCode {
    let project = match project_config() {
        Ok(config) => config.project_dir,
        Err(code) => return code,
    };
    let test = options.test.as_deref();
    let mut paths = match test_files(test, &project) {
        Ok(paths) => paths,
        Err(message) => return failed(message),
    };
    // A file that is named stays that one, whichever others there are.
    let named = test.and(paths.first().cloned());
    let mut files = Files::new(|| match &named {
        Some(path) => vec![path.clone()],
        None => argus_core::spec::discover(&project),
    });
    let stop = Stop::default();
    stop_on_interrupt(&stop, "Argus");
    loop {
        // The settings can have been changed too.
        if let Ok(config) = project_config() {
            print_provider(&config);
            match Runner::new(&options.how, &config, &stop) {
                Ok(runner) => {
                    runner.run_all(&paths);
                }
                Err(message) => {
                    let _ = failed(message);
                }
            }
        }
        if !stop.is_stopped() {
            let waits = "Waiting for changed tests. Ctrl+C ends this.";
            anstream::println!("\n{}", styled(QUIET, waits));
        }
        let Some(changed) = files.changed(&stop) else {
            return ExitCode::SUCCESS;
        };
        anstream::println!();
        for path in &changed {
            warn(&format!("{} was changed", name(path)));
        }
        paths = changed;
    }
}

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    shown(&name.to_string_lossy())
}

/// When a file was last written, and how long it is.
type Version = (Option<SystemTime>, u64);

/// Some files, and how they were when they were last run.
struct Files<F> {
    list: F,
    known: BTreeMap<PathBuf, Version>,
}

impl<F: Fn() -> Vec<PathBuf>> Files<F> {
    fn new(list: F) -> Self {
        let known = versions(list());
        Self { list, known }
    }

    /// Wait until some are new or were written again, and nobody is writing any more. `None` if
    /// somebody has stopped it. A file that is gone is nothing to run.
    fn changed(&mut self, stop: &Stop) -> Option<Vec<PathBuf>> {
        let mut before = versions((self.list)());
        loop {
            if stop.sleep(LOOKS) {
                return None;
            }
            let now = versions((self.list)());
            if now == before {
                let is_new = |(path, version): &(&PathBuf, &Version)| {
                    self.known.get(*path) != Some(*version)
                };
                let new = now.iter().filter(is_new).map(|(path, _)| path.clone());
                let new: Vec<_> = new.collect();
                self.known.clone_from(&now);
                if !new.is_empty() {
                    return Some(new);
                }
            }
            before = now;
        }
    }
}

fn versions(files: Vec<PathBuf>) -> BTreeMap<PathBuf, Version> {
    let about = |path: PathBuf| {
        let about = path.metadata().ok()?;
        Some((path, (about.modified().ok(), about.len())))
    };
    files.into_iter().filter_map(about).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::mpsc::channel;
    use std::thread;

    use super::*;

    #[test]
    fn only_what_was_written_is_run_again() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(format!("{name}.test.yaml"));
        for name in ["a", "b", "gone"] {
            fs::write(path(name), "1").unwrap();
        }
        let list = || {
            let files = fs::read_dir(folder.path()).unwrap();
            files.map(|file| file.unwrap().path()).collect()
        };
        let mut files = Files::new(list);
        // While the tests ran.
        fs::write(path("b"), "12").unwrap();
        fs::remove_file(path("gone")).unwrap();
        fs::write(path("new"), "1").unwrap();
        let stop = Stop::default();
        assert_eq!(files.changed(&stop), Some(vec![path("b"), path("new")]));

        thread::scope(|scope| {
            let (sender, receiver) = channel();
            let (files, stop) = (&mut files, &stop);
            scope.spawn(move || {
                sender.send(files.changed(stop)).unwrap();
                sender.send(files.changed(stop)).unwrap();
            });
            // An editor can write a file in parts.
            for text in ["1", "12", "123", "1234"] {
                assert!(receiver.recv_timeout(LOOKS / 2).is_err());
                fs::write(path("a"), text.repeat(2)).unwrap();
            }
            assert_eq!(receiver.recv().unwrap(), Some(vec![path("a")]));
            assert!(receiver.recv_timeout(LOOKS * 3).is_err());
            stop.stop();
            assert_eq!(receiver.recv().unwrap(), None);
        });
    }
}
