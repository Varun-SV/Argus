//! Writing the evidence of a run while it happens, and sealing it at the end.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use argus_core::paths;
use aws_lc_rs::{digest, hmac};
use jiff::Timestamp;
use serde_json::{Map, Value, json};

use crate::history::status_from;
use crate::identity::key_at;
use crate::reader::{EVIDENCE, Lines};
use crate::sealed::{self, Outcome, Sealed, hex};
use crate::{Event, EventId, EventKind, EvidenceError, FinalizationId, RunId};

const WRITER: &str = ".ates-writer.lock";

/// Writes what happens in a run, one line for each event.
///
/// Only one program can write a run. A line is on the drive when [`append`](Self::append)
/// returns, so that nothing gets lost if the computer stops. The Python version writes the
/// same bytes and respects the same locks.
#[derive(Debug)]
pub struct EvidenceWriter {
    run: RunId,
    folder: PathBuf,
    file: File,
    events: Vec<Event>,
    /// How long the file is.
    length: u64,
    /// A line may have been written in part. Nothing can come after it.
    broken: bool,
    /// The run has its result, or an earlier program has begun to seal it. More events would
    /// not belong to that.
    is_over: bool,
    /// Kept open, because that holds the locks.
    _locks: Vec<File>,
}

impl EvidenceWriter {
    /// Begin to write a run of the project, or go on with one that was left before its end.
    /// A line that was left half written goes away.
    ///
    /// # Errors
    /// Another program writes the run, the folder can't be used or leads out of the project,
    /// or what is there is not genuine.
    pub fn open(project_dir: &Path, run: RunId) -> Result<Self, EvidenceError> {
        let unwritable = |error| EvidenceError::unwritable(EVIDENCE, error);
        let (folder, locks) = lock(project_dir, &run)?;
        let path = folder.join(EVIDENCE);
        let file = open_private(&path).map_err(unwritable)?;
        let mut writer = Self {
            run,
            folder,
            file,
            events: Vec::new(),
            length: 0,
            broken: false,
            is_over: false,
            _locks: locks,
        };
        writer.read_back()?;
        // Whoever looks at the manifest later says what is wrong with it.
        let manifest = fs::symlink_metadata(writer.folder.join(sealed::MANIFEST));
        writer.is_over = manifest.is_ok() || writer.events.last().is_some_and(is_completed);
        // What an earlier program left may not be on the drive yet, nor the names of files and
        // folders: the run, `runs`, `.argus`, and their place in the project.
        writer.file.sync_all().map_err(unwritable)?;
        for folder in writer.folder.ancestors().take(4) {
            sync_folder(folder).map_err(unwritable)?;
        }
        Ok(writer)
    }

    fn read_back(&mut self) -> Result<(), EvidenceError> {
        let unwritable = |error| EvidenceError::unwritable(EVIDENCE, error);
        let mut bytes = Vec::new();
        self.file
            .read_to_end(&mut bytes)
            .map_err(|error| EvidenceError::unreadable(EVIDENCE, error))?;
        let whole = bytes.iter().rposition(|byte| *byte == b'\n');
        let whole = whole.map_or(0, |end| end + 1);
        let mut lines = Lines::new(self.run.clone());
        for line in bytes[..whole].split_inclusive(|byte| *byte == b'\n') {
            self.events.push(lines.read(line)?);
        }
        if whole < bytes.len() {
            self.file.set_len(whole as u64).map_err(unwritable)?;
        }
        self.length = whole as u64;
        Ok(())
    }

    /// The run.
    #[must_use]
    pub fn run(&self) -> &RunId {
        &self.run
    }

    /// The folder of the run.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Everything that was written so far.
    #[must_use]
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Write what has just happened.
    ///
    /// # Errors
    /// It can't be written. Nothing more can be written then. Whether the line is in the file
    /// shows when the run is opened again. A run that has its result takes no more events; it
    /// can only be [finished](Self::finish).
    pub fn append(
        &mut self,
        kind: EventKind,
        payload: Map<String, Value>,
    ) -> Result<&Event, EvidenceError> {
        if self.is_over {
            let error = io::Error::other("the run has its result already");
            return Err(EvidenceError::unwritable(EVIDENCE, error));
        }
        self.add(Event {
            run: self.run.clone(),
            id: EventId::random()?,
            sequence: self.events.len() as u64 + 1,
            kind,
            occurred_at: now(),
            payload,
        })
    }

    fn add(&mut self, event: Event) -> Result<&Event, EvidenceError> {
        self.write(&event.line())
            .map_err(|error| EvidenceError::unwritable(EVIDENCE, error))?;
        self.events.push(event);
        Ok(&self.events[self.events.len() - 1])
    }

    fn write(&mut self, line: &[u8]) -> io::Result<()> {
        if self.broken {
            return Err(io::Error::other("an earlier line may be incomplete"));
        }
        self.broken = true;
        let end = self.file.seek(SeekFrom::End(0))?;
        if end != self.length {
            return Err(io::Error::other("another program has changed it"));
        }
        self.file.write_all(line)?;
        self.file.sync_data()?;
        // A file with this name that is another one now would hold nothing of this.
        paths::expect_own_file(&self.file, &self.folder.join(EVIDENCE))?;
        self.length += line.len() as u64;
        self.broken = false;
        Ok(())
    }

    /// Keep a picture with the run. The answer is what an event says about it: where it is,
    /// how large, and a number that only this picture has.
    ///
    /// # Errors
    /// It can't be written.
    pub(crate) fn keep_picture(&self, id: &str, picture: &[u8]) -> Result<Value, EvidenceError> {
        let unwritable = |error| EvidenceError::unwritable(sealed::KEPT_FILE, error);
        let mut folder = self.folder.clone();
        for name in ["artifacts", "protected", "screenshot"] {
            folder.push(name);
            create_private_folder(&folder).map_err(unwritable)?;
        }
        let name = format!("{id}.png");
        put(&folder, &name, picture).map_err(unwritable)?;
        let key = key_at(&self.folder.join(sealed::KEPT_FILE_KEY)).map_err(unwritable)?;
        let digest = digest::digest(&digest::SHA256, picture);
        Ok(json!({
            "path": format!("artifacts/protected/screenshot/{name}"),
            "size_bytes": picture.len(),
            "content_digest": {
                "method": "hmac-sha256",
                "value": format!("hmac:{}", hex(hmac::sign(&key, digest.as_ref()).as_ref())),
                "canonicalization_profile": "ates-artifact-sha256-hmac-v1",
                "verification_ref": "secret://ates/run-artifact-hmac-key",
            },
        }))
    }

    /// End the run: work out its result, and seal everything that belongs to it.
    ///
    /// The last event has to be [`EventKind::RunMarkedIncomplete`], which says what the run
    /// found and that everything was cleaned up.
    ///
    /// # Errors
    /// The events don't fit together, a file that the run kept is not the one that it was, or
    /// something can't be written. A run without its seal can be opened again and finished.
    pub fn finish(self) -> Result<Sealed, EvidenceError> {
        let events = self.before_the_end();
        let status = status_from(events)?;
        // Who was stopped here has already said how the run ended and when. That stays.
        let begun = match self.events.last().filter(|last| is_completed(last)) {
            Some(last) => Some((sealed::outcome_of(&self.events)?, last.id.clone())),
            None => sealed::begun(&self.folder, &self.run, events.len() as u64 + 1)?,
        };
        let (outcome, id) = match begun {
            Some((outcome, _)) if outcome.status != status => {
                return Err(EvidenceError::not_genuine(
                    "recovery outcome differs from canonical derivation",
                ));
            }
            Some(begun) => begun,
            None => {
                let outcome = Outcome {
                    id: FinalizationId::random()?,
                    run: self.run.clone(),
                    status,
                    finalized_at: now(),
                };
                (outcome, EventId::random()?)
            }
        };
        self.seal(&outcome, id)
    }

    /// Everything that happened before the result.
    fn before_the_end(&self) -> &[Event] {
        match self.events.split_last() {
            Some((last, events)) if is_completed(last) => events,
            _ => &self.events,
        }
    }

    fn seal(mut self, outcome: &Outcome, id: EventId) -> Result<Sealed, EvidenceError> {
        let events = self.before_the_end();
        let last = Event {
            run: self.run.clone(),
            id,
            sequence: events.len() as u64 + 1,
            kind: EventKind::RunCompleted,
            occurred_at: outcome.finalized_at,
            payload: sealed::payload(outcome),
        };
        let mut evidence: Vec<u8> = events.iter().flat_map(Event::line).collect();
        evidence.extend(last.line());
        let kept = sealed::kept_files(&self.folder, events)?;
        let documents = sealed::Documents::new(&last, outcome, &evidence, &kept);

        // The manifests come first. With them, a program that goes on after a stop knows
        // which result belongs to the run.
        create_private_folder(&self.folder.join("manifests"))
            .map_err(|error| EvidenceError::unwritable(sealed::MANIFEST, error))?;
        self.publish(sealed::MANIFEST, &documents.manifest)?;
        self.publish(sealed::PACKAGE, &documents.package)?;
        if !self.events.last().is_some_and(is_completed) {
            self.add(last)?;
        }
        self.publish(sealed::BINDING, &documents.binding)?;
        sealed::verify(&self.folder)
    }

    /// Put a file in place that nobody sees half written. One that is there has to be the
    /// same.
    fn publish(&self, name: &'static str, bytes: &[u8]) -> Result<(), EvidenceError> {
        match put(&self.folder, name, bytes) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                return Err(EvidenceError::unwritable(name, error));
            }
            _ => {}
        }
        let path = self.folder.join(name);
        let found = sealed::read_file(&path, bytes.len() as u64)
            .map_err(|error| EvidenceError::unreadable(name, error))?;
        if found == bytes {
            return Ok(());
        }
        Err(EvidenceError::NotGenuine(format!(
            "{name} belongs to another result"
        )))
    }
}

/// Write a file that gets its name when it is complete.
fn put(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let path = folder.join(name);
    let folder = path.parent().unwrap_or(folder);
    let mut file = tempfile::Builder::new()
        .prefix(".unfinished-")
        .tempfile_in(folder)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(&path).map_err(|error| error.error)?;
    sync_folder(folder)
}

fn is_completed(event: &Event) -> bool {
    event.kind == EventKind::RunCompleted
}

/// The time as evidence has it, to the millionth of a second.
fn now() -> Timestamp {
    let now = Timestamp::now();
    Timestamp::from_microsecond(now.as_microsecond()).unwrap_or(now)
}

/// Take the locks of a run. The answer is its folder, and the files that hold the locks.
pub(crate) fn lock(project_dir: &Path, run: &RunId) -> Result<(PathBuf, Vec<File>), EvidenceError> {
    let unwritable = |error| EvidenceError::unwritable(WRITER, error);
    let name = run.folder_name();
    let runs = paths::own_folder(project_dir, &[".argus", "runs"]).map_err(unwritable)?;
    let folder = runs.join(&name);
    let mut files = Vec::new();
    if cfg!(unix) {
        // One beside the folder, in case somebody moves the folder away.
        let beside = runs.join(format!(".ates-authority-{name}.lock"));
        files.push(lock_file(&beside)?);
    }
    create_private_folder(&folder).map_err(unwritable)?;
    files.extend(lock_folder(&folder)?);
    Ok((folder, files))
}

/// Take the locks of a folder.
pub(crate) fn lock_folder(folder: &Path) -> Result<Vec<File>, EvidenceError> {
    let mut files = Vec::new();
    if cfg!(unix) {
        let file = File::open(folder).map_err(|error| EvidenceError::unwritable(WRITER, error))?;
        take(&file)?;
        files.push(file);
    }
    files.push(lock_file(&folder.join(WRITER))?);
    Ok(files)
}

fn lock_file(path: &Path) -> Result<File, EvidenceError> {
    let unwritable = |error| EvidenceError::unwritable(WRITER, error);
    let mut file = open_private(path).map_err(unwritable)?;
    take(&file)?;
    // Python locks the first byte, so there is one.
    if file.metadata().map_err(unwritable)?.len() == 0 {
        file.write_all(b"\0")
            .and_then(|()| file.sync_all())
            .map_err(unwritable)?;
    }
    Ok(file)
}

fn take(file: &File) -> Result<(), EvidenceError> {
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => Err(EvidenceError::Busy),
        Err(TryLockError::Error(error)) => Err(EvidenceError::unwritable(WRITER, error)),
    }
}

/// Open a file for reading and writing. A new one can only be read by this user.
pub(crate) fn open_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // Others can read and write, but not remove or replace it.
        options.share_mode(3);
    }
    paths::open_own_file(path, &mut options)
}

pub(crate) fn create_private_folder(path: &Path) -> io::Result<()> {
    paths::refuse_link(path)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => path.parent().map_or(Ok(()), sync_folder)?,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    paths::refuse_link(path)?;
    if path.is_dir() {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::NotADirectory,
        format!("{} is not a folder", path.display()),
    ))
}

/// Make sure that the names in a folder are on the drive. Windows does that by itself.
pub(crate) fn sync_folder(folder: &Path) -> io::Result<()> {
    if cfg!(unix) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use aws_lc_rs::digest::{SHA256, digest};
    use aws_lc_rs::hmac;
    use serde_json::{Value, json};
    use tempfile::TempDir;

    use super::{EVIDENCE, EvidenceWriter, now};
    use crate::sealed::{BINDING, MANIFEST, PACKAGE, hex, verify};
    use crate::{
        EventId, EventKind, EvidenceError, EvidenceReader, FinalizationId, Outcome, RunId,
        RunStatus, json,
    };

    const KEY: [u8; 32] = [7; 32];

    fn run() -> RunId {
        "RUN-1".parse().unwrap()
    }

    fn open(project: &Path) -> EvidenceWriter {
        EvidenceWriter::open(project, run()).unwrap()
    }

    /// Write one of the runs in `tests/golden/histories`, with its pictures, up to its end.
    fn write(project: &Path, name: &str) -> EvidenceWriter {
        let runs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/histories");
        let runs = json::read(&fs::read(runs.join("runs.json")).unwrap()).unwrap();
        let mut writer = open(project);
        let folder = writer.folder().to_owned();
        fs::write(folder.join(".ates-artifact-hmac-key"), KEY).unwrap();
        for event in runs[name].as_array().unwrap() {
            let mut payload = event[1].as_object().unwrap().clone();
            if let Some(artifact) = payload.get_mut("artifact") {
                keep(&folder, artifact);
            }
            let name = event[0].as_str().unwrap();
            writer
                .append(EventKind::from_name(name).unwrap(), payload)
                .unwrap();
        }
        writer
    }

    /// Write a file that an event names, and give the event its digest.
    fn keep(folder: &Path, artifact: &mut Value) {
        let path = artifact["path"].as_str().unwrap().to_owned();
        fs::create_dir_all(folder.join(&path).parent().unwrap()).unwrap();
        fs::write(folder.join(&path), &path).unwrap();
        let found = digest(&SHA256, path.as_bytes());
        artifact["size_bytes"] = path.len().into();
        artifact["content_digest"]["value"] = if artifact["protection_state"] == "protected_ref" {
            let key = hmac::Key::new(hmac::HMAC_SHA256, &KEY);
            format!("hmac:{}", hex(hmac::sign(&key, found.as_ref()).as_ref())).into()
        } else {
            format!("sha256:{}", hex(found.as_ref())).into()
        };
    }

    fn sealed(name: &str) -> (TempDir, PathBuf) {
        let project = tempfile::tempdir().unwrap();
        let writer = write(project.path(), name);
        let folder = writer.folder().to_owned();
        writer.finish().unwrap();
        (project, folder)
    }

    #[test]
    fn a_run_is_written_and_sealed() {
        for (name, status) in [
            ("script", RunStatus::Passed),
            ("unsure", RunStatus::Error),
            ("roam", RunStatus::Passed),
            ("capsule", RunStatus::Failed),
            ("image", RunStatus::Passed),
        ] {
            let (_project, folder) = sealed(name);
            let found = verify(&folder).unwrap();
            assert_eq!(found.outcome.status, status, "{name}");
            let mut reader = EvidenceReader::open(&folder, run()).unwrap();
            assert_eq!(reader.read_new().unwrap(), found.events);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode(&folder), 0o700);
                for name in [EVIDENCE, MANIFEST, BINDING] {
                    assert_eq!(mode(&folder.join(name)), 0o600, "{name}");
                }
            }
        }
    }

    #[test]
    fn what_a_run_kept_belongs_to_it() {
        let (_project, folder) = sealed("script");
        for name in ["seen.png", "found.png", "files/log.txt"] {
            let path = folder.join("artifacts").join(name);
            let before = fs::read(&path).unwrap();
            let mut other = before.clone();
            other[0] ^= 1;
            fs::write(&path, other).unwrap();
            assert!(verify(&folder).is_err(), "{name}");
            fs::remove_file(&path).unwrap();
            assert!(verify(&folder).is_err(), "{name}");
            fs::write(&path, before).unwrap();
        }
        assert!(verify(&folder).is_ok());
    }

    #[test]
    fn a_result_has_to_follow_from_the_events() {
        let project = tempfile::tempdir().unwrap();
        let outcome = Outcome {
            id: FinalizationId::random().unwrap(),
            run: run(),
            status: RunStatus::Failed,
            finalized_at: now(),
        };
        let writer = write(project.path(), "script");
        let error = writer.seal(&outcome, EventId::random().unwrap());
        let error = error.unwrap_err().to_string();
        assert!(error.contains("canonical derivation"), "{error}");
    }

    /// Argus can be stopped at any moment. The result that it had begun to write stays.
    #[test]
    fn a_seal_that_was_begun_is_finished() {
        let (project, folder) = sealed("script");
        let first = verify(&folder).unwrap();
        let evidence = fs::read(folder.join(EVIDENCE)).unwrap();
        let end = evidence.len() - first.events.last().unwrap().line().len();
        for (missing, length) in [
            (&[][..], evidence.len()),
            (&[BINDING][..], evidence.len()),
            (&[BINDING][..], end + 10),
            (&[BINDING][..], end),
            (&[BINDING, PACKAGE][..], end),
        ] {
            fs::write(folder.join(EVIDENCE), &evidence[..length]).unwrap();
            for name in missing {
                fs::remove_file(folder.join(name)).unwrap();
            }
            let mut writer = open(project.path());
            let note = json!({ "reason": "a" }).as_object().unwrap().clone();
            let refused = writer.append(EventKind::SequenceTombstone, note);
            let refused = refused.unwrap_err().to_string();
            assert!(refused.contains("has its result already"), "{refused}");
            let again = writer.finish().unwrap();
            assert_eq!(again.outcome, first.outcome);
            assert_eq!(fs::read(folder.join(EVIDENCE)).unwrap(), evidence);
        }
        // Without the manifests nothing says what the result was, so there is a new one.
        for name in [BINDING, PACKAGE, MANIFEST] {
            fs::remove_file(folder.join(name)).unwrap();
        }
        fs::write(folder.join(EVIDENCE), &evidence[..end]).unwrap();
        let again = open(project.path()).finish().unwrap();
        assert_ne!(again.outcome.id, first.outcome.id);
        assert_eq!(again.outcome.status, first.outcome.status);
        // Another result than the one in the evidence.
        fs::write(folder.join(EVIDENCE), &evidence).unwrap();
        fs::remove_file(folder.join(BINDING)).unwrap();
        assert!(open(project.path()).finish().is_err());
    }

    #[test]
    fn a_run_goes_on_after_a_stop() {
        let project = tempfile::tempdir().unwrap();
        let mut writer = open(project.path());
        let note = || json!({ "reason": "a" }).as_object().unwrap().clone();
        writer.append(EventKind::SequenceTombstone, note()).unwrap();
        let path = writer.folder().join(EVIDENCE);
        drop(writer);
        let whole = fs::read(&path).unwrap();
        fs::write(&path, [&whole[..], b"{\"ates_ver"].concat()).unwrap();
        let mut writer = open(project.path());
        assert_eq!(fs::read(&path).unwrap(), whole);
        let second = writer.append(EventKind::SequenceTombstone, note());
        assert_eq!(second.unwrap().sequence, 2);
        assert_eq!(writer.events().len(), 2);

        // Somebody else has written to it. What comes next could end up in the middle.
        let mut other = fs::read(&path).unwrap();
        other.push(b'\n');
        fs::write(&path, other).unwrap();
        for _ in 0..2 {
            let refused = writer.append(EventKind::SequenceTombstone, note());
            assert!(matches!(refused, Err(EvidenceError::Unwritable { .. })));
        }
        assert!(writer.finish().is_err());
        assert!(EvidenceWriter::open(project.path(), run()).is_err());
    }

    #[test]
    fn only_one_program_writes_a_run() {
        let project = tempfile::tempdir().unwrap();
        let first = open(project.path());
        let second = EvidenceWriter::open(project.path(), run());
        assert!(matches!(second, Err(EvidenceError::Busy)));
        let other = EvidenceWriter::open(project.path(), "RUN-2".parse().unwrap());
        assert!(other.is_ok());
        drop(first);
        open(project.path());
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_written_through_a_link() {
        use std::os::unix::fs::symlink;
        let elsewhere = tempfile::tempdir().unwrap();
        for link in [".argus", ".argus/runs", ".argus/runs/RUN-1"] {
            let project = tempfile::tempdir().unwrap();
            let link = project.path().join(link);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(elsewhere.path(), &link).unwrap();
            assert!(EvidenceWriter::open(project.path(), run()).is_err());
        }
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);

        // A run folder that was replaced is not the one that is being written.
        let project = tempfile::tempdir().unwrap();
        let mut writer = open(project.path());
        fs::rename(writer.folder(), project.path().join("moved")).unwrap();
        fs::create_dir(writer.folder()).unwrap();
        let note = json!({ "reason": "a" }).as_object().unwrap().clone();
        assert!(writer.append(EventKind::SequenceTombstone, note).is_err());
    }
}
