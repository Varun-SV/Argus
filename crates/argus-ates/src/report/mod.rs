//! Reports of finished runs: the evidence in a form for people, and for build servers.
//!
//! A report adds nothing to the evidence and proves nothing by itself. Whoever wants to know
//! whether one is right makes it again from the evidence and compares every byte, and that is
//! what [`verify_reports`] does. So the words of each format never change (RPT-04), and both
//! versions of Argus write the same bytes.

mod model;
mod render;
mod verdicts;

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use argus_core::paths;
use serde_json::{Value, json};

use crate::ledger;
use crate::sealed::{LARGEST_DOCUMENT, MANIFEST, Sealed, read_file, sha256, verify};
use crate::writer::{create_private_folder, lock, lock_folder, sync_folder};
use crate::{EventKind, EvidenceError, json as form};
use model::Model;
pub(crate) use verdicts::RULES;
use verdicts::Verdicts;

const FOLDER: &str = "reports";
const REPORT: &str = "a report";
const REPORT_MANIFEST: &str = "report-manifest-0001.json";
/// The largest report that is read. Each event is in it several times.
const LARGEST_REPORT: u64 = 1024 * 1024 * 1024;
/// How long another program may look at the run or make its reports.
const WAITS: Duration = Duration::from_secs(5);

/// How a report is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Up to version 0.1.12 of Argus.
    V1,
    /// With the plain-language steps that a check confirmed, or did not.
    V2,
}

impl Format {
    fn version(self) -> &'static str {
        match self {
            Self::V1 => "ates-report-v1",
            Self::V2 => "ates-report-v2",
        }
    }

    fn renderer(self) -> &'static str {
        match self {
            Self::V1 => "argus-ates-stdlib-renderer-v1",
            Self::V2 => "argus-ates-stdlib-renderer-v2",
        }
    }

    /// The format of the reports that a run has.
    fn of(manifest: &[u8]) -> Option<Self> {
        let manifest = form::read(manifest)?;
        let id = manifest.pointer("/renderer/id")?;
        let all = [Self::V1, Self::V2];
        all.into_iter().find(|format| *id == format.renderer())
    }
}

/// Complete a finished run: write down that it ended, and make its reports. Doing it again
/// changes nothing. The answer is the folder of the reports.
///
/// # Errors
/// The run isn't genuine, or something can't be written. The evidence stays as it is.
pub fn complete(run_dir: &Path) -> Result<PathBuf, EvidenceError> {
    let sealed = verify(run_dir)?;
    // A relative path may say nothing about the project.
    let whole = std::path::absolute(run_dir);
    let whole = whole.map_err(|error| EvidenceError::unreadable(REPORT, error))?;
    let project_dir = whole.ancestors().nth(3).unwrap_or(&whole);
    let run = &sealed.outcome.run;
    // A copy can lie somewhere else, and there may be another run where this one would belong.
    let its_place = project_dir.join(".argus/runs").join(run.folder_name());
    let is_the_same = |place: &Path| {
        let (place, given) = (place.canonicalize()?, run_dir.canonicalize()?);
        Ok::<_, io::Error>(place == given)
    };
    if !is_the_same(&its_place).unwrap_or(false) {
        return Err(EvidenceError::unwritable(
            REPORT,
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "{} isn't a run in the .argus folder of a project",
                    run_dir.display()
                ),
            ),
        ));
    }
    let (folder, _run) = patiently(|| lock(project_dir, run))?;
    // Nobody else changes it from here on.
    let sealed = verify(&folder)?;
    let manifest = model::digest_of_manifest(&folder)?;
    ledger::add_result(&folder, &sealed.outcome, &manifest)?;
    write(&folder, &sealed)
}

fn write(run_dir: &Path, sealed: &Sealed) -> Result<PathBuf, EvidenceError> {
    let folder = run_dir.join(FOLDER);
    let unwritable = |error| EvidenceError::unwritable(REPORT, error);
    create_private_folder(&folder).map_err(unwritable)?;
    let _reports = patiently(|| lock_folder(&folder))?;
    // Somebody may count on the format that a run has.
    let stored = read_file(&folder.join(REPORT_MANIFEST), LARGEST_DOCUMENT).unwrap_or_default();
    let format = Format::of(&stored).unwrap_or(Format::V2);
    for (name, bytes) in files(run_dir, sealed, format)? {
        put(&folder.join(name), &bytes).map_err(unwritable)?;
    }
    sync_folder(&folder).map_err(unwritable)?;
    verify_reports(run_dir)?;
    Ok(folder)
}

/// Check that the reports of a finished run say exactly what its evidence says.
///
/// # Errors
/// The run isn't genuine, a report is missing, or one says something else.
pub fn verify_reports(run_dir: &Path) -> Result<Format, EvidenceError> {
    let sealed = verify(run_dir)?;
    let folder = run_dir.join(FOLDER);
    let unreadable = |error| EvidenceError::unreadable(REPORT, error);
    paths::refuse_link(&folder).map_err(unreadable)?;
    let read = |name: &str| read_file(&folder.join(name), LARGEST_REPORT).map_err(unreadable);
    let format = Format::of(&read(REPORT_MANIFEST)?)
        .ok_or_else(|| EvidenceError::not_genuine("unsupported report renderer identity"))?;
    for (name, bytes) in files(run_dir, &sealed, format)? {
        if read(name)? != bytes {
            return Err(EvidenceError::NotGenuine(format!(
                "{name} isn't what the evidence says"
            )));
        }
    }
    Ok(format)
}

/// All files of the reports. The manifest comes last, because it names the others.
fn files(
    run_dir: &Path,
    sealed: &Sealed,
    format: Format,
) -> Result<Vec<(&'static str, Vec<u8>)>, EvidenceError> {
    let model = Model::new(run_dir, sealed, format)?;
    let mut files = Vec::from(render::files(&model));
    let members: Vec<Value> = files
        .iter()
        .map(|(name, bytes)| {
            json!({
                "path": format!("{FOLDER}/{name}"),
                "size_bytes": bytes.len(),
                "sha256": sha256(bytes),
            })
        })
        .collect();
    let mut manifest = form::canonical(&json!({
        "detached_ledger_snapshot": model::lists(run_dir)?,
        "report_manifest_version": "ates-report-manifest-v1",
        "renderer": {"id": format.renderer()},
        "members": members,
        "trust_note": "Local report hashes are not an independent trust boundary unless the \
            report-manifest digest is verified externally.",
        "source_evidence_manifest": {
            "path": MANIFEST,
            "sha256": model::digest_of_manifest(run_dir)?,
        },
        "source_evidence": null,
    }));
    manifest.push(b'\n');
    files.push((REPORT_MANIFEST, manifest));
    Ok(files)
}

/// How the plain-language steps of a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepCounts {
    /// How many a check confirmed (`proven`), and how many ended in each other way.
    pub counts: Vec<(&'static str, usize)>,
    /// The checks of the version that made the run said something about the application.
    /// Those of Argus 0.1.8 and earlier could hold whatever it did.
    pub is_reliable: bool,
}

/// Count the plain-language steps of a run by how they ended.
#[must_use]
pub fn step_counts(sealed: &Sealed) -> StepCounts {
    let start = sealed.events.iter();
    let start = start.filter(|event| event.kind == EventKind::RunStarted);
    let start = start.map(|event| &event.payload).next();
    let part = |name: &str| start.and_then(|payload| payload.get(name));
    let run = part("run").and_then(Value::as_object);
    let steps = part("steps").and_then(Value::as_array);
    let run = run.cloned().unwrap_or_default();
    let verdicts = Verdicts::new(&run, steps.map_or(&[], Vec::as_slice), &sealed.events);
    StepCounts {
        counts: verdicts.counts().collect(),
        is_reliable: verdicts::has_reliable_checks(run.get("argus_version")),
    }
}

/// Write a file that nobody sees half written.
pub(crate) fn put(path: &Path, bytes: &[u8]) -> io::Result<()> {
    paths::refuse_link(path)?;
    match fs::symlink_metadata(path) {
        Ok(found) if !found.is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} isn't a file", path.display()),
            ));
        }
        Ok(_) if read_file(path, LARGEST_REPORT).is_ok_and(|found| found == bytes) => {
            return Ok(());
        }
        _ => {}
    }
    let folder = path.parent().unwrap_or(path);
    let mut file = tempfile::Builder::new()
        .prefix(".unfinished-")
        .tempfile_in(folder)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Another program may hold a lock for a moment.
fn patiently<T>(mut take: impl FnMut() -> Result<T, EvidenceError>) -> Result<T, EvidenceError> {
    let began = Instant::now();
    loop {
        match take() {
            Err(EvidenceError::Busy) if began.elapsed() < WAITS => {
                thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}
