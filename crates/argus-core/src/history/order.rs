//! Numbers for new runs.
//!
//! The list of runs is sorted by number, so a later run has to get a higher one: also when
//! the clock is set back, and when several programs, Python's among them, start runs in the
//! same project at once. `.argus/runs/.storage-order` holds the last number and is locked
//! while it changes.

use std::collections::HashMap;
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::run_number;
use crate::paths;

const COUNTER: &str = ".storage-order";
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// What this program knows of the numbers.
struct Known {
    /// Highest number that it took, in any project.
    last: u128,
    /// For each folder of runs, what the counter held when it was last written here, and the
    /// highest number of any other program.
    folders: Option<HashMap<PathBuf, (Option<u128>, u128)>>,
}

static KNOWN: Mutex<Known> = Mutex::new(Known {
    last: 0,
    folders: None,
});

/// Take the next number of a project, creating its `.argus/runs` folder where it is
/// missing.
///
/// `keep` is a number that this program took before it knew the project. It stays if no
/// other program has gone past it.
///
/// # Errors
/// The folder or the counter can't be used, leads out of the project, or is locked by
/// another program for more than 30 seconds.
pub fn reserve(project_dir: &Path, keep: Option<u128>) -> io::Result<u128> {
    let runs_dir = runs_dir(project_dir)?;
    let path = runs_dir.join(COUNTER);
    refuse_link(&path)?;
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    only_for_this_user(&mut options);
    let mut file = options.open(&path)?;
    require_own_file(&file, &path)?;
    lock(&file)?;
    // Closing the file releases the lock, also after an error.
    advance(&mut file, runs_dir, keep, &mut known)
}

fn advance(
    file: &mut File,
    runs_dir: PathBuf,
    keep: Option<u128>,
    known: &mut Known,
) -> io::Result<u128> {
    let mut text = String::new();
    // A damaged counter counts as zero. The names of the runs still hold their numbers.
    let counter: u128 = match (&*file).take(32).read_to_string(&mut text) {
        Ok(_) => text.trim().parse().unwrap_or(0),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => 0,
        Err(error) => return Err(error),
    };
    let (ours, others) = known
        .folders
        .get_or_insert_default()
        .get(&runs_dir)
        .copied()
        .unwrap_or_default();
    let others = if ours == Some(counter) {
        others
    } else {
        others.max(counter).max(highest_in(&runs_dir)?)
    };
    let number = match keep {
        Some(number) if number > others => number,
        _ => nanoseconds_now()
            .max(others + 1)
            .max(counter + 1)
            .max(known.last + 1),
    };
    let written = counter.max(number);
    file.rewind()?;
    file.set_len(0)?;
    file.write_all(written.to_string().as_bytes())?;
    file.sync_all()?;
    known
        .folders
        .get_or_insert_default()
        .insert(runs_dir, (Some(written), others));
    known.last = known.last.max(number);
    Ok(number)
}

fn nanoseconds_now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos())
}

fn highest_in(runs_dir: &Path) -> io::Result<u128> {
    let mut highest = 0;
    for entry in fs::read_dir(runs_dir)? {
        let name = entry?.file_name();
        let number = name.to_str().and_then(run_number);
        highest = highest.max(number.and_then(|number| number.parse().ok()).unwrap_or(0));
    }
    Ok(highest)
}

fn lock(file: &File) -> io::Result<()> {
    let deadline = Instant::now() + LONGEST_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::Error(error)) => return Err(error),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Timed out waiting for the run history lock",
                ));
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// `.argus/runs`, created where it is missing. A link in place of one of the two folders
/// would send results out of the project.
fn runs_dir(project_dir: &Path) -> io::Result<PathBuf> {
    let project = fs::canonicalize(project_dir).and_then(|_| paths::resolve(project_dir))?;
    let mut folder = project;
    for name in [".argus", "runs"] {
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

fn refuse_link(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(found) if paths::is_link(&found) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} cannot be a link to somewhere else", path.display()),
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// The counter is written again at every run. If its name led to another file, or that file
/// had a second name, a run would overwrite it.
fn require_own_file(file: &File, path: &Path) -> io::Result<()> {
    let opened = file.metadata()?;
    let named = fs::symlink_metadata(path)?;
    if opened.is_file() && !paths::is_link(&named) && is_the_only_name(file, &opened, path, &named)?
    {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "{} must be a file of its own in the project",
            path.display()
        ),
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

#[cfg(unix)]
fn only_for_this_user(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt as _;
    let no_links = rustix::fs::OFlags::NOFOLLOW.bits().cast_signed();
    options.mode(0o600).custom_flags(no_links);
}

#[cfg(windows)]
fn only_for_this_user(_: &mut OpenOptions) {}
