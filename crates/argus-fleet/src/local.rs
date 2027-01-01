//! The tests that run on this PC.
//!
//! Those of this version tell about themselves. The Python version writes no more than its
//! evidence. So this looks into the project folders that somebody has chosen on this PC too,
//! and nowhere else. It only reads there.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use argus_ates::{EventKind, EvidenceError, EvidenceReader, RunId};
use argus_core::{history, paths};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::feed::Told;
use crate::files::{self, clean};
use crate::store::now;

/// A run that writes nothing for so long has probably ended without saying so.
const QUIET: f64 = 15.0 * 60.0;
/// The run history has the name of a test, and comes a little after the evidence.
const WAIT_FOR_NAME: Duration = Duration::from_secs(10);
/// The time of a change can lie a little before the clock. Some drives note only every second
/// one.
const TIME_OF_CHANGE: f64 = 2.0;
/// So many events are read before they are sent.
const AHEAD: usize = 512;
/// Runs that were reported in full, so that nobody reads them again.
const REMEMBERED: usize = 2000;

/// The project folders whose tests are reported.
#[derive(Debug, Clone)]
pub struct Projects {
    file: PathBuf,
}

/// A project folder whose tests are reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// The folder.
    pub path: PathBuf,
    /// Since when, in seconds since 1970. Older runs stay here.
    pub since: f64,
}

impl Projects {
    /// Those of this PC. `root` is the folder of the Fleet.
    #[must_use]
    pub fn of(root: &Path) -> Self {
        Self::in_folder(&root.join("node"))
    }

    pub(crate) fn in_folder(node: &Path) -> Self {
        Self {
            file: node.join("projects.json"),
        }
    }

    /// Which folders they are.
    ///
    /// # Errors
    /// The list can't be read.
    pub fn list(&self) -> io::Result<Vec<Project>> {
        Ok(files::read_json(&self.file)?.unwrap_or_default())
    }

    /// Report the tests that run in a folder from now on.
    ///
    /// # Errors
    /// It is no folder, or the list can't be changed.
    pub fn add(&self, folder: &Path) -> io::Result<()> {
        let path = paths::resolve(folder)?;
        if !path.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let mut list = self.list()?;
        if list.iter().all(|project| project.path != path) {
            list.push(Project { path, since: now() });
            files::private_folder(self.file.parent().unwrap_or(Path::new(".")))?;
            files::write_json(&self.file, &list)?;
        }
        Ok(())
    }

    /// Don't report the tests in a folder any more. Returns whether they were.
    ///
    /// # Errors
    /// The list can't be changed.
    pub fn remove(&self, folder: &Path) -> io::Result<bool> {
        // A folder that is gone can be removed too.
        let path = paths::resolve(folder).unwrap_or_else(|_| folder.to_owned());
        let mut list = self.list()?;
        let before = list.len();
        list.retain(|project| project.path != path && project.path != folder);
        files::write_json(&self.file, &list)?;
        Ok(list.len() < before)
    }
}

/// A run on this PC, as far as it was read.
pub(crate) struct LocalRun {
    pub(crate) id: RunId,
    project: PathBuf,
    /// What the run says about itself. The Python version says nothing.
    pub(crate) told: Option<Told>,
    /// The texts that the other PC has.
    pub(crate) sent_details: Option<Value>,
    /// The digest of the picture that it has.
    pub(crate) sent_picture: String,
    folder: PathBuf,
    reader: EvidenceReader,
    /// What was read and not yet sent: the number of the event, and its line.
    pub(crate) pending: Vec<(u64, Vec<u8>)>,
    /// The last event that the other PC has. `None` if it has to be asked.
    pub(crate) committed: Option<u64>,
    /// When the last event was written.
    changed: f64,
    /// When the evidence came to its end.
    ended: Option<Instant>,
    /// Whether the other PC knows that nothing comes any more.
    pub(crate) is_closed: bool,
    pub(crate) failures: u32,
}

impl LocalRun {
    fn open(id: RunId, project: &Path, folder: PathBuf) -> Result<Self, EvidenceError> {
        Ok(Self {
            reader: EvidenceReader::open(&folder, id.clone())?,
            id,
            project: project.to_owned(),
            told: None,
            sent_details: None,
            sent_picture: String::new(),
            folder,
            pending: Vec::new(),
            committed: None,
            changed: now(),
            ended: None,
            is_closed: false,
            failures: 0,
        })
    }

    /// Read what is new.
    pub(crate) fn read(&mut self) -> Result<(), EvidenceError> {
        if self.pending.len() >= AHEAD {
            return Ok(());
        }
        let lines = self.reader.read_new_lines()?;
        if lines.is_empty() {
            return Ok(());
        }
        self.changed = changed_at(&self.folder).unwrap_or_else(|_| now());
        self.is_closed = false;
        if lines
            .last()
            .is_some_and(|(event, _)| event.kind == EventKind::RunCompleted)
        {
            self.ended = Some(Instant::now());
        }
        let committed = self.committed.unwrap_or_default();
        let lines = lines
            .into_iter()
            .map(|(event, line)| (event.sequence, line));
        self.pending
            .extend(lines.filter(|(sequence, _)| *sequence > committed));
        Ok(())
    }

    /// The other PC has the events up to this one. Go on from there.
    pub(crate) fn go_on_after(&mut self, committed: u64) -> Result<(), EvidenceError> {
        let first = self.pending.first().map(|(sequence, _)| *sequence);
        let next = first.unwrap_or(self.reader.last_sequence() + 1);
        if committed + 1 < next {
            self.reader = EvidenceReader::open(&self.folder, self.id.clone())?;
            self.pending.clear();
        }
        self.pending.retain(|(sequence, _)| *sequence > committed);
        self.committed = Some(committed);
        Ok(())
    }

    /// Whether nothing more will come, and whether that is for sure.
    pub(crate) fn end(&self) -> Option<End> {
        if !self.pending.is_empty() {
            return None;
        }
        match self.ended {
            Some(_) => Some(End::Certain),
            None if now() - self.changed > QUIET => Some(End::Likely),
            None => None,
        }
    }

    /// The name of the test, from the run history. The evidence doesn't have it. `None` if
    /// it may still come.
    pub(crate) fn name(&self) -> Option<String> {
        let runs = history::load(&self.project, 50);
        let run = runs
            .iter()
            .find(|run| run.document.get("ates_run_id") == Some(&self.id.as_str().into()));
        let name = run.map(|run| {
            let name = Path::new(run.test_file()).file_name();
            let name = name.unwrap_or_default().to_string_lossy();
            let name = name.strip_suffix(".yaml").unwrap_or(&name);
            clean(name.strip_suffix(".test").unwrap_or(name), 200)
        });
        match (name, self.ended) {
            (Some(name), _) if !name.is_empty() => Some(name),
            (_, Some(ended)) if ended.elapsed() < WAIT_FOR_NAME => None,
            _ => Some(String::new()),
        }
    }
}

/// How sure it is that a run is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// Its evidence says so.
    Certain,
    /// It has written nothing for a long time.
    Likely,
}

fn changed_at(run: &Path) -> io::Result<f64> {
    let changed = fs::metadata(run.join("evidence.jsonl"))?.modified()?;
    let since = changed.duration_since(UNIX_EPOCH);
    Ok(since.unwrap_or_default().as_secs_f64())
}

/// Finds the runs on this PC.
pub(crate) struct LocalRuns {
    node: PathBuf,
    projects: Projects,
    /// Runs that need no second look.
    seen: HashSet<PathBuf>,
    reported: Vec<RunId>,
    file: PathBuf,
    pub(crate) runs: HashMap<RunId, LocalRun>,
}

impl LocalRuns {
    pub(crate) fn new(node: &Path) -> Self {
        let file = node.join("reported.json");
        // Without the list, the other PC says again what it has.
        let names: Vec<String> = files::read_json(&file).ok().flatten().unwrap_or_default();
        Self {
            node: node.to_owned(),
            projects: Projects::in_folder(node),
            seen: HashSet::new(),
            reported: names.iter().filter_map(|name| name.parse().ok()).collect(),
            file,
            runs: HashMap::new(),
        }
    }

    /// Look for new runs, and let go of those in folders that aren't chosen any more.
    pub(crate) fn look(&mut self) {
        self.runs
            .retain(|_, run| run.told.as_ref().is_none_or(Told::is_there));
        for told in Told::all(&self.node) {
            let known = self.runs.get(&told.run);
            if known.is_some_and(|run| run.told.is_some()) {
                continue;
            }
            if self.reported.contains(&told.run) {
                if !told.is_alive() {
                    told.remove();
                }
                continue;
            }
            // This takes the place of what was found in a project folder.
            let evidence = told.evidence.clone();
            if let Ok(mut run) = LocalRun::open(told.run.clone(), Path::new(""), evidence) {
                run.told = Some(told);
                self.runs.insert(run.id.clone(), run);
            }
        }
        self.look_into_projects();
    }

    fn look_into_projects(&mut self) {
        let Ok(projects) = self.projects.list() else {
            return;
        };
        let is_chosen = |folder: &Path| {
            let mut projects = projects.iter();
            projects.any(|project| folder.starts_with(&project.path))
        };
        self.runs
            .retain(|_, run| run.told.is_some() || is_chosen(&run.project));
        // If somebody chooses the folder again, a test that still runs there is found again.
        self.seen.retain(|folder| is_chosen(folder));
        for Project { path, since } in projects {
            // A project without runs has no such folder. One with a link there isn't read.
            let own = path.join(".argus");
            let runs = own.join("runs");
            if [&own, &runs]
                .iter()
                .any(|folder| paths::refuse_link(folder).is_err())
            {
                continue;
            }
            for entry in fs::read_dir(runs).into_iter().flatten().flatten() {
                let folder = entry.path();
                if self.seen.contains(&folder) {
                    continue;
                }
                let id = entry.file_name();
                let id = id.to_str().and_then(RunId::from_folder_name);
                let Some(id) = id.filter(|id| !self.reported.contains(id)) else {
                    self.seen.insert(folder);
                    continue;
                };
                if self.runs.contains_key(&id) {
                    continue;
                }
                // A run that has just begun may have no evidence yet.
                let Ok(changed) = changed_at(&folder) else {
                    continue;
                };
                if changed + TIME_OF_CHANGE < since {
                    // One that goes on now is shown from its next event.
                    let is_over = now() - changed > QUIET || folder.join("run.json").exists();
                    if is_over {
                        self.seen.insert(folder);
                    }
                    continue;
                }
                if let Ok(mut run) = LocalRun::open(id.clone(), &path, folder.clone()) {
                    run.changed = changed;
                    self.runs.insert(id, run);
                }
                self.seen.insert(folder);
            }
        }
    }

    /// A run was reported in full.
    pub(crate) fn finish(&mut self, id: &RunId) {
        if let Some(told) = self.runs.remove(id).and_then(|run| run.told) {
            told.remove();
        }
        self.reported.push(id.clone());
        let old = self.reported.len().saturating_sub(REMEMBERED);
        self.reported.drain(..old);
        let names: Vec<_> = self.reported.iter().map(RunId::as_str).collect();
        // Without the list, the other PC says again what it has.
        let _ = files::write_json(&self.file, &names);
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    use super::{LocalRuns, Projects};

    /// Somebody chooses a folder while tests run in it, or after they have run.
    #[test]
    fn what_happens_after_the_choice_is_shown() {
        let (node, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let chosen = SystemTime::now();
        let touch = |run: &str, seconds: f64| {
            let folder = project.path().join(".argus/runs").join(run);
            fs::create_dir_all(&folder).unwrap();
            let file = File::create(folder.join("evidence.jsonl")).unwrap();
            let ago = Duration::from_secs_f64(seconds);
            file.set_modified(chosen - ago).unwrap();
        };
        // The clock of the drive lies behind by this much.
        touch("RUN-1", 0.01);
        touch("RUN-2", 60.0);
        touch("RUN-3", 60.0);
        touch("RUN-4", 3600.0);
        fs::write(project.path().join(".argus/runs/RUN-3/run.json"), "").unwrap();
        Projects::in_folder(node.path())
            .add(project.path())
            .unwrap();

        let mut runs = LocalRuns::new(node.path());
        let shown = |runs: &mut LocalRuns| {
            runs.look();
            let mut names: Vec<_> = runs.runs.keys().map(|id| id.as_str().to_owned()).collect();
            names.sort();
            names
        };
        assert_eq!(shown(&mut runs), ["RUN-1"]);
        let is_open = |name: &str| !runs.seen.iter().any(|seen| Path::new(seen).ends_with(name));
        assert!(is_open("RUN-2") && !is_open("RUN-3") && !is_open("RUN-4"));
        touch("RUN-2", 0.0);
        assert_eq!(shown(&mut runs), ["RUN-1", "RUN-2"]);

        // Somebody takes the folder out, and chooses it again while a test still runs there.
        let projects = Projects::in_folder(node.path());
        assert!(projects.remove(project.path()).unwrap());
        assert!(shown(&mut runs).is_empty());
        projects.add(project.path()).unwrap();
        fs::write(project.path().join(".argus/runs/RUN-1/run.json"), "").unwrap();
        touch("RUN-1", 60.0);
        touch("RUN-2", 0.0);
        assert_eq!(shown(&mut runs), ["RUN-2"]);
    }
}
