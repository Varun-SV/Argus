//! The runs that Nodes report.
//!
//! A run was started on its own PC by whoever uses that PC. The Control Center only keeps a
//! copy of its evidence, byte for byte. What people look at is made from that copy. When an
//! event came, and how the clocks stood, is kept beside it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use argus_ates::{Event, EvidenceReader, RunId, json};
use argus_core::paths;
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::files::{self, clean};
use crate::identity::sha256;
use crate::progress::{MOST_FINDINGS, MOST_STEPS, Progress, State};
use crate::refusal::{Refusal, RefusalKind};
use crate::registry::clock_of;
use crate::store::Store;

/// Events in one message.
pub(crate) const MOST_EVENTS: usize = 256;
/// Size of a live picture.
pub(crate) const LARGEST_PICTURE: usize = 512 * 1024;
/// Finished runs of a PC that are kept, and as many that aren't finished.
const KEPT: u32 = 200;
/// Copies that stay open.
const OPEN: usize = 32;

/// What a PC says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct Profile {
    /// Its name, as the person there gave it.
    pub name: String,
    /// Its system, such as `Windows 11`.
    pub os: String,
    /// Its version of Argus.
    pub argus_version: String,
    /// Whether it shares texts and pictures, or only how far its runs are.
    pub shares_details: bool,
}

/// What a PC says about one of its runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Announcement {
    /// The name of its test file.
    pub name: String,
    /// Texts of it, if the PC shares them.
    pub details: Option<Value>,
    /// Whether it is over.
    pub ended: bool,
    /// How it ended, as its PC saw it.
    pub outcome: Option<String>,
}

/// Texts of a run.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Details {
    /// What is tested, such as an address.
    pub target: String,
    /// Why it couldn't be done.
    pub error: String,
    /// What each step says.
    pub steps: Vec<String>,
    /// What each finding says, by its name in the evidence.
    pub findings: BTreeMap<String, FindingText>,
    /// What a step found, by its number.
    pub notes: BTreeMap<String, Note>,
}

/// What a finding says.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct FindingText {
    /// In a few words.
    pub title: String,
    /// In full.
    pub description: String,
}

/// What a step found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    /// What should be there.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub expected: String,
    /// What was there.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub actual: String,
    /// Anything else.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl Details {
    /// Only what is readable and not too long.
    fn cleaned(value: Value) -> Option<Self> {
        let found: Self = serde_json::from_value(value).ok()?;
        let findings = found.findings.into_iter().take(MOST_FINDINGS);
        let notes = found.notes.into_iter().take(MOST_STEPS);
        Some(Self {
            target: clean(&found.target, 300),
            error: clean(&found.error, 1000),
            steps: found
                .steps
                .iter()
                .take(MOST_STEPS)
                .map(|text| clean(text, 500))
                .collect(),
            findings: findings
                .map(|(id, text)| {
                    let text = FindingText {
                        title: clean(&text.title, 300),
                        description: clean(&text.description, 1000),
                    };
                    (clean(&id, 128), text)
                })
                .collect(),
            notes: notes
                .map(|(step, note)| {
                    let note = Note {
                        expected: clean(&note.expected, 500),
                        actual: clean(&note.actual, 500),
                        note: clean(&note.note, 500),
                    };
                    (clean(&step, 8), note)
                })
                .collect(),
        })
    }
}

/// The newest picture of a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Picture {
    pub(crate) captured_at: f64,
    pub(crate) received_at: f64,
    pub(crate) observation_id: String,
    pub(crate) sha256: String,
}

/// The copies of the evidence, and the pictures.
pub(crate) struct Runs {
    copies: PathBuf,
    pictures: PathBuf,
    open: HashMap<RunId, Copy>,
}

/// The copy of a run's evidence.
struct Copy {
    /// Takes the events that came so far, and checks the next one.
    reader: EvidenceReader,
    file: File,
    progress: Progress,
    /// How it ended, if only its PC said so and not the evidence.
    end: Option<State>,
    /// Counts up, to find out which one was used last.
    used: u64,
}

impl Copy {
    fn open(folder: &Path, run: &RunId) -> Result<Self, Refusal> {
        files::private_folder(folder)?;
        let path = folder.join("evidence.jsonl");
        let mut options = OpenOptions::new();
        // Windows flushes a file only for someone who may write anywhere in it, so it can't
        // be opened just for more at its end.
        options.write(true).create(true).truncate(false);
        let file = paths::open_own_file(&path, &mut options)?;
        let mut reader = EvidenceReader::open(folder, run.clone())?;
        let mut progress = Progress::default();
        loop {
            let events = reader.read_new()?;
            if events.is_empty() {
                break;
            }
            events.iter().for_each(|event| progress.add(event));
        }
        // The program was stopped in the middle of a line. The Node sends it again.
        if !reader.is_at_the_end()? {
            file.set_len(reader.position())?;
        }
        Ok(Self {
            reader,
            file,
            progress,
            end: None,
            used: 0,
        })
    }

    /// Where the run stands. What the evidence says counts first.
    fn state(&self) -> State {
        let end = self.end.filter(|_| !self.progress.state.is_over());
        end.unwrap_or(self.progress.state)
    }

    fn add(&mut self, lines: &[u8]) -> Result<(), Refusal> {
        // It was only quiet for a while, and goes on.
        self.end = None;
        self.file.seek(SeekFrom::Start(self.reader.position()))?;
        self.file.write_all(lines)?;
        self.file.sync_data()?;
        // What is shown is made from what was written.
        loop {
            let events = self.reader.read_new()?;
            if events.is_empty() {
                return Ok(());
            }
            events.iter().for_each(|event| self.progress.add(event));
        }
    }
}

/// Where the copy of a run's evidence is. The folders are as in a project.
pub(crate) fn copy_folder(center: &Path, node: &str, run: &RunId) -> PathBuf {
    let node = files::in_folder(&center.join("observed"), node);
    node.join(".argus/runs").join(run.folder_name())
}

/// Where the newest picture of a run is.
pub(crate) fn picture_file(center: &Path, run: &RunId) -> PathBuf {
    files::in_folder(
        &center.join("frames"),
        &format!("{}.jpg", run.folder_name()),
    )
}

fn run_id(text: &str) -> Result<RunId, Refusal> {
    text.parse()
        .map_err(|_| Refusal::rejected("invalid run id"))
}

impl Runs {
    pub(crate) fn in_folder(center: &Path) -> io::Result<Self> {
        let (copies, pictures) = (center.join("observed"), center.join("frames"));
        files::private_folder(&copies)?;
        files::private_folder(&pictures)?;
        Ok(Self {
            copies,
            pictures,
            open: HashMap::new(),
        })
    }

    fn center(&self) -> &Path {
        self.copies.parent().unwrap_or(Path::new("."))
    }

    /// The copy of a run, opened if it isn't.
    fn copy(
        &mut self,
        database: &Connection,
        node: &str,
        run: &RunId,
    ) -> Result<&mut Copy, Refusal> {
        let newest = self.open.values().map(|copy| copy.used).max();
        let used = newest.unwrap_or_default() + 1;
        if !self.open.contains_key(run) {
            if self.open.len() >= OPEN {
                let oldest = self.open.iter().min_by_key(|(_, copy)| copy.used);
                if let Some(oldest) = oldest.map(|(run, _)| run.clone()) {
                    self.open.remove(&oldest);
                }
            }
            let mut copy = Copy::open(&copy_folder(self.center(), node, run), run)?;
            // An end that isn't in the evidence is only here.
            let state: Option<String> = database
                .query_row(
                    "SELECT state FROM fleet_observed_runs WHERE run_id = ?1",
                    [run.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            let state = state.and_then(|name| State::from_name(&name));
            copy.end = state.filter(|state| state.is_over());
            self.open.insert(run.clone(), copy);
        }
        let copy = self.open.get_mut(run);
        let copy = copy.ok_or_else(|| Refusal::rejected("invalid run id"))?;
        copy.used = used;
        Ok(copy)
    }

    /// Write down how far a run is.
    fn save(&mut self, database: &Connection, run: &RunId, now: f64) -> Result<(), Refusal> {
        let Some(copy) = self.open.get(run) else {
            return Ok(());
        };
        let (state, progress) = (copy.state(), &copy.progress);
        database.execute(
            "UPDATE fleet_observed_runs SET state = ?1, projection_json = ?2, \
             last_event_at = MAX(last_event_at, ?3), \
             ended_at = CASE WHEN ?4 THEN COALESCE(ended_at, ?3) END, \
             frame_json = CASE WHEN ?4 THEN NULL ELSE frame_json END WHERE run_id = ?5",
            params![
                name_of(state),
                serde_json::to_string(progress).unwrap_or_default(),
                now,
                state.is_over(),
                run.as_str()
            ],
        )?;
        if state.is_over() {
            self.open.remove(run);
            self.remove_picture(run);
        }
        Ok(())
    }

    fn remove_picture(&self, run: &RunId) {
        // Windows keeps a file that somebody has open. Nothing refers to it any more, and the
        // next start of the program removes it.
        let _ = files::remove(&picture_file(self.center(), run));
    }

    /// Drop everything from a PC. Its own files stay with it.
    pub(crate) fn forget_node(&mut self, database: &Connection, node: &str) -> Result<(), Refusal> {
        for run in runs_of(database, node, "")? {
            self.forget(database, node, &run)?;
        }
        database.execute("DELETE FROM fleet_node_profiles WHERE node_id = ?1", [node])?;
        remove_folder(&files::in_folder(&self.copies, node));
        Ok(())
    }

    fn forget(&mut self, database: &Connection, node: &str, run: &RunId) -> Result<(), Refusal> {
        self.open.remove(run);
        remove_folder(&copy_folder(self.center(), node, run));
        self.remove_picture(run);
        for table in ["fleet_observed_receipts", "fleet_observed_runs"] {
            database.execute(
                &format!("DELETE FROM {table} WHERE run_id = ?1"),
                [run.as_str()],
            )?;
        }
        Ok(())
    }

    /// Remove files that nothing refers to. Somebody had them open when they should have gone.
    pub(crate) fn clean_up(&self, database: &Connection) -> Result<(), Refusal> {
        let mut query = database
            .prepare("SELECT run_id, node_id, frame_json IS NOT NULL FROM fleet_observed_runs")?;
        let runs = query.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get::<_, bool>(2)?))
        })?;
        let (mut nodes, mut copies, mut pictures) =
            (HashSet::new(), HashSet::new(), HashSet::new());
        for run in runs {
            let (run, node, has_picture): (String, String, bool) = run?;
            let run = run_id(&run)?;
            if has_picture {
                pictures.insert(picture_file(self.center(), &run));
            }
            copies.insert(copy_folder(self.center(), &node, &run));
            nodes.insert(files::in_folder(&self.copies, &node));
        }
        for picture in entries(&self.pictures)? {
            if !pictures.contains(&picture) {
                files::remove(&picture)?;
            }
        }
        for node in entries(&self.copies)? {
            if !nodes.contains(&node) {
                remove_folder(&node);
                continue;
            }
            for copy in entries(&node.join(".argus/runs"))? {
                if !copies.contains(&copy) {
                    remove_folder(&copy);
                }
            }
        }
        Ok(())
    }
}

fn entries(folder: &Path) -> io::Result<Vec<PathBuf>> {
    fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect()
}

/// Windows keeps a file that somebody has open. Then it goes away with the next start of the
/// program, because nothing refers to it any more.
fn remove_folder(folder: &Path) {
    let _ = fs::remove_dir_all(folder);
}

fn name_of(state: State) -> String {
    let name = serde_json::to_value(state).unwrap_or_default();
    name.as_str().unwrap_or_default().to_owned()
}

/// Runs of a node, chosen by the end of a query.
fn runs_of(database: &Connection, node: &str, which: &str) -> Result<Vec<RunId>, Refusal> {
    let query = format!("SELECT run_id FROM fleet_observed_runs WHERE node_id = ?1 {which}");
    let mut query = database.prepare(&query)?;
    let found = query.query_map([node], |row| row.get::<_, String>(0))?;
    found.map(|run| run_id(&run?)).collect()
}

/// Whether the run is there. It must belong to the node that asks.
fn is_known(database: &Connection, node: &str, run: &RunId) -> Result<bool, Refusal> {
    let owner = database
        .query_row(
            "SELECT node_id FROM fleet_observed_runs WHERE run_id = ?1",
            [run.as_str()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    match owner {
        Some(owner) if owner != node => Err(Refusal::conflict("this run belongs to another PC")),
        owner => Ok(owner.is_some()),
    }
}

impl Store {
    /// A PC says what it is, and whether it shares details.
    pub(crate) fn put_profile(&self, node: &str, told: &Profile, now: f64) -> Result<(), Refusal> {
        let name = Some(clean(&told.name, 64)).filter(|name| !name.is_empty());
        let profile = Profile {
            name: name.unwrap_or_else(|| "Unnamed PC".to_owned()),
            os: clean(&told.os, 64),
            argus_version: clean(&told.argus_version, 64),
            shares_details: told.shares_details,
        };
        self.with_runs_of(node, |database, runs| {
            database.execute(
                "INSERT INTO fleet_node_profiles VALUES(?1, ?2, ?3) \
                 ON CONFLICT(node_id) DO UPDATE SET profile_json = excluded.profile_json, \
                 updated_at = excluded.updated_at",
                params![
                    node,
                    serde_json::to_string(&profile).unwrap_or_default(),
                    now
                ],
            )?;
            if profile.shares_details {
                return Ok(());
            }
            // Somebody there has turned it off. What came before goes away too.
            for run in runs_of(database, node, "AND frame_json IS NOT NULL")? {
                runs.remove_picture(&run);
            }
            database.execute(
                "UPDATE fleet_observed_runs SET details_json = NULL, frame_json = NULL \
                 WHERE node_id = ?1",
                [node],
            )?;
            Ok(())
        })
    }

    /// A PC says that it has a run, or something new about it. Returns the number of the last
    /// event that is here.
    pub(crate) fn announce(
        &self,
        node: &str,
        run: &str,
        told: Announcement,
        now: f64,
    ) -> Result<u64, Refusal> {
        let run = run_id(run)?;
        let name = Some(clean(&told.name, 200)).filter(|name| !name.is_empty());
        let name = name.unwrap_or_else(|| "Test run".to_owned());
        self.with_runs_of(node, |database, runs| {
            if !is_known(database, node, &run)? {
                database.execute(
                    "INSERT INTO fleet_observed_runs(run_id, node_id, origin, name, state, \
                     first_seen_at, last_event_at, projection_json) \
                     VALUES(?1, ?2, 'node-local', ?3, 'running', ?4, ?4, ?5)",
                    params![
                        run.as_str(),
                        node,
                        name,
                        now,
                        serde_json::to_string(&Progress::default()).unwrap_or_default()
                    ],
                )?;
                // A PC that never ends its runs must not fill this one.
                for which in ["ended_at IS NOT NULL", "ended_at IS NULL"] {
                    let old =
                        format!("AND {which} ORDER BY first_seen_at DESC LIMIT -1 OFFSET {KEPT}");
                    for run in runs_of(database, node, &old)? {
                        runs.forget(database, node, &run)?;
                    }
                }
            }
            // A PC that stopped sharing may still have a message on the way.
            let details = told.details.and_then(Details::cleaned);
            let details = match details {
                Some(details) if shares_details(database, node)? => {
                    Some(serde_json::to_string(&details).unwrap_or_default())
                }
                _ => None,
            };
            database.execute(
                "UPDATE fleet_observed_runs SET name = ?1, details_json = ?2 WHERE run_id = ?3",
                params![name, details, run.as_str()],
            )?;
            let copy = runs.copy(database, node, &run)?;
            if told.ended && !copy.state().is_over() {
                // The evidence doesn't say how it ended. So nobody can prove that it passed.
                copy.end = Some(match told.outcome.as_deref() {
                    Some("pass" | "error") => State::Error,
                    Some("fail") => State::Failed,
                    Some("cancelled") => State::Cancelled,
                    _ => State::Interrupted,
                });
            }
            let last = copy.progress.last_sequence;
            runs.save(database, &run, now)?;
            Ok(last)
        })
    }

    /// Take events of a run. They must come one after the other; those that are already here
    /// must be the same. Returns the number of the last event that is here now.
    pub(crate) fn add_events(
        &self,
        node: &str,
        run: &str,
        events: &[Value],
        now: f64,
    ) -> Result<u64, Refusal> {
        let run = run_id(run)?;
        if events.len() > MOST_EVENTS {
            return Err(Refusal::rejected(format!(
                "events must be a list of at most {MOST_EVENTS}"
            )));
        }
        let mut lines = Vec::new();
        for event in events {
            let line = json::canonical(event);
            let event = Event::read(&line)?;
            if event.run != run {
                return Err(Refusal::rejected("an event belongs to another run"));
            }
            let last = lines.last().map(|(last, _): &(Event, _)| last.sequence);
            if last.is_some_and(|last| event.sequence != last + 1) {
                return Err(Refusal::rejected(
                    "events in a batch must follow each other",
                ));
            }
            lines.push((event, line));
        }
        // Receipt times go first. If the program stops before the events are written, they
        // come again, and the first times stand.
        let last = self.with_runs_of(node, |database, runs| {
            if !is_known(database, node, &run)? {
                return Err(Refusal::rejected(
                    "announce the run before sending its events",
                ));
            }
            let last = runs.copy(database, node, &run)?.progress.last_sequence;
            if lines
                .first()
                .is_some_and(|(event, _)| event.sequence > last + 1)
            {
                return Err(Refusal::new(
                    RefusalKind::Gap(last),
                    format!("expected the events after {last}"),
                ));
            }
            let clock = clock_of(database, node, now)?;
            for (event, line) in &lines {
                let digest = sha256(&[line, &b"\n"[..]].concat());
                let run = run.as_str();
                let sequence = i64::try_from(event.sequence)
                    .map_err(|_| Refusal::rejected("too many events"))?;
                database.execute(
                    "INSERT INTO fleet_observed_receipts VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
                     ON CONFLICT(run_id, sequence) DO NOTHING",
                    params![
                        run,
                        sequence,
                        event.id.as_str(),
                        digest,
                        now,
                        clock.map(|clock| clock.offset_ms),
                        clock.map(|clock| clock.uncertainty_ms),
                        clock.map(|clock| clock.age_ms)
                    ],
                )?;
                let known: String = database.query_row(
                    "SELECT event_digest FROM fleet_observed_receipts \
                     WHERE run_id = ?1 AND sequence = ?2",
                    params![run, sequence],
                    |row| row.get(0),
                )?;
                if known != digest {
                    return Err(Refusal::conflict(
                        "this event differs from the one first received",
                    ));
                }
            }
            Ok(last)
        })?;
        let new = lines.iter().filter(|(event, _)| event.sequence > last);
        let new: Vec<u8> = new
            .flat_map(|(_, line)| line.iter().chain(b"\n"))
            .copied()
            .collect();
        if new.is_empty() {
            return Ok(last);
        }
        self.with_runs_of(node, |database, runs| {
            let copy = runs.copy(database, node, &run)?;
            if copy.progress.last_sequence != last {
                return Err(Refusal::conflict("two reports of this run came at once"));
            }
            if let Err(error) = copy.add(&new) {
                // What is in the file is uncertain. It is read again the next time.
                runs.open.remove(&run);
                return Err(error);
            }
            let last = copy.progress.last_sequence;
            runs.save(database, &run, now)?;
            Ok(last)
        })
    }

    /// Keep the newest picture of a run that goes on.
    pub(crate) fn put_picture(
        &self,
        node: &str,
        run: &str,
        jpeg: &[u8],
        captured_at: f64,
        observation_id: &str,
        now: f64,
    ) -> Result<(), Refusal> {
        let run = run_id(run)?;
        if !jpeg.starts_with(b"\xff\xd8\xff") || jpeg.len() > LARGEST_PICTURE {
            return Err(Refusal::rejected("live pictures must be small JPEG files"));
        }
        if !(0.0..1e11).contains(&captured_at) {
            return Err(Refusal::rejected("a live picture needs its capture time"));
        }
        self.with_runs_of(node, |database, runs| {
            if !is_known(database, node, &run)? || !shares_details(database, node)? {
                return Err(Refusal::rejected("this PC doesn't share live pictures"));
            }
            let is_over: bool = database.query_row(
                "SELECT ended_at IS NOT NULL FROM fleet_observed_runs WHERE run_id = ?1",
                [run.as_str()],
                |row| row.get(0),
            )?;
            if is_over {
                return Ok(());
            }
            files::write(&picture_file(runs.center(), &run), jpeg)?;
            let picture = Picture {
                captured_at,
                received_at: now,
                observation_id: clean(observation_id, 128),
                sha256: sha256(jpeg).trim_start_matches("sha256:").to_owned(),
            };
            database.execute(
                "UPDATE fleet_observed_runs SET frame_json = ?1 WHERE run_id = ?2",
                params![
                    serde_json::to_string(&picture).unwrap_or_default(),
                    run.as_str()
                ],
            )?;
            Ok(())
        })
    }
}

fn shares_details(database: &Connection, node: &str) -> Result<bool, Refusal> {
    let profile = database
        .query_row(
            "SELECT profile_json FROM fleet_node_profiles WHERE node_id = ?1",
            [node],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let profile = profile.and_then(|text| serde_json::from_str::<Profile>(&text).ok());
    Ok(profile.is_some_and(|profile| profile.shares_details))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;

    use argus_ates::json::canonical;
    use serde_json::{Value, json};

    use super::{Announcement, Profile, copy_folder, picture_file};
    use crate::progress::{Progress, State};
    use crate::refusal::{Refusal, RefusalKind};
    use crate::registry::tests::{CENTER, NOW, node, store};
    use crate::store::Store;

    pub(crate) const RUN: &str = "RUN-1";
    const JPEG: &[u8] = b"\xff\xd8\xff picture";

    fn event(sequence: u64, kind: &str, payload: Value) -> Value {
        json!({
            "ates_version": "0.1",
            "run_id": RUN,
            "event_id": format!("EVT-{sequence}"),
            "sequence": sequence,
            "event_type": kind,
            "occurred_at": format!("2026-01-01T00:00:{sequence:02}+00:00"),
            "payload": payload,
        })
    }

    pub(crate) fn events() -> Vec<Value> {
        let attempt =
            |status| json!({ "attempt": { "step_id": "S1", "attempt": 1, "status": status } });
        vec![
            event(
                1,
                "RUN_STARTED",
                json!({
                    "run": {
                        "execution_kind": "scripted",
                        "adapter_type": "browser",
                        "environment_type": "capsule",
                        "argus_version": "0.1.13",
                    },
                    "steps": [
                        { "step_id": "S1", "kind": "step" },
                        "not a step",
                        { "step_id": "S2\u{1b}[31m", "kind": "assert" },
                    ],
                }),
            ),
            event(2, "ENVIRONMENT_PREPARED", json!({ "isolated": true })),
            event(3, "STEP_ATTEMPT_STARTED", attempt("running")),
            event(4, "OBSERVATION_CAPTURED", json!({})),
            event(
                5,
                "ACTION_PROPOSED",
                json!({ "action": { "action_type": "click" } }),
            ),
            event(6, "ACTION_EXECUTED", json!({})),
            event(
                7,
                "FINDING_RECORDED",
                json!({ "finding": { "finding_id": "F1", "classification": "high" } }),
            ),
            event(8, "STEP_ATTEMPT_COMPLETED", attempt("passed")),
            event(9, "RUN_MARKED_INCOMPLETE", json!({})),
            event(10, "RUN_COMPLETED", json!({ "effective_status": "passed" })),
        ]
    }

    pub(crate) fn told(ended: bool, outcome: &str) -> Announcement {
        Announcement {
            name: " login\ntest ".to_owned(),
            details: Some(json!({ "target": "https://example.com", "steps": ["Sign in"] })),
            ended,
            outcome: Some(outcome.to_owned()),
        }
    }

    fn share(store: &Store, node: &str, shares_details: bool) {
        let profile = Profile {
            name: "lab-1".to_owned(),
            shares_details,
            ..Profile::default()
        };
        store.put_profile(node, &profile, NOW).unwrap();
    }

    /// A value of the run in the database.
    fn value(store: &Store, column: &str) -> Option<String> {
        store
            .with(|database| {
                let query = format!("SELECT {column} FROM fleet_observed_runs");
                Ok(database.query_row(&query, [], |row| row.get(0))?)
            })
            .unwrap()
    }

    fn progress(store: &Store) -> Progress {
        serde_json::from_str(&value(store, "projection_json").unwrap()).unwrap()
    }

    fn kind<T>(result: Result<T, Refusal>) -> Option<RefusalKind> {
        result.err().map(|error| error.kind)
    }

    #[test]
    fn a_run_is_copied_and_followed() {
        let (folder, store) = store();
        let (_, node) = node(&store, CENTER);
        let (events, folder) = (events(), folder.path());
        let send =
            |from: usize, to: usize| store.add_events(&node, RUN, &events[from..to], NOW + 1.0);
        assert_eq!(kind(send(0, 1)), Some(RefusalKind::Rejected));
        assert_eq!(store.announce(&node, RUN, told(false, ""), NOW).unwrap(), 0);
        assert_eq!(value(&store, "name").as_deref(), Some("login test"));
        assert_eq!(send(0, 3).unwrap(), 3);
        assert_eq!(kind(send(4, 6)), Some(RefusalKind::Gap(3)));
        // The answer got lost, so some come again.
        assert_eq!(send(1, 7).unwrap(), 7);
        let now = progress(&store);
        assert_eq!((now.state, now.kind.as_str()), (State::Running, "scripted"));
        assert!(now.isolated);
        assert_eq!(
            (now.observations, now.actions, now.finding_count),
            (1, 1, 1)
        );
        assert_eq!(now.last_action.unwrap().state, "done");
        let steps: Vec<_> = now
            .steps
            .iter()
            .map(|step| (step.id.as_str(), step.state))
            .collect();
        assert_eq!(steps, [("S1", State::Running), ("S2[31m", State::Pending)]);

        // Another program goes on where this one stopped, in the middle of a line.
        let copy = copy_folder(folder, &node, &RUN.parse().unwrap()).join("evidence.jsonl");
        let whole = fs::read(&copy).unwrap();
        fs::write(&copy, [&whole, &b"{\"ates_ver"[..]].concat()).unwrap();
        let other = Store::open(folder, CENTER).unwrap();
        assert_eq!(other.announce(&node, RUN, told(false, ""), NOW).unwrap(), 7);
        assert_eq!(other.add_events(&node, RUN, &events[7..], NOW).unwrap(), 10);
        assert_eq!(progress(&other).state, State::Passed);
        let lines: Vec<u8> = events
            .iter()
            .flat_map(|event| [canonical(event), b"\n".to_vec()].concat())
            .collect();
        assert_eq!(fs::read(&copy).unwrap(), lines);
        // What the PC says later doesn't change the result.
        other.announce(&node, RUN, told(true, "fail"), NOW).unwrap();
        assert_eq!(value(&other, "state").as_deref(), Some("passed"));
    }

    #[test]
    fn other_events_are_refused() {
        let (_folder, store) = store();
        let (_, first) = node(&store, CENTER);
        let (_, second) = node(&store, CENTER);
        store.announce(&first, RUN, told(false, ""), NOW).unwrap();
        let mut events = events();
        store.add_events(&first, RUN, &events[..2], NOW).unwrap();
        // Another PC can't write into this run.
        for result in [
            store.announce(&second, RUN, told(false, ""), NOW),
            store.add_events(&second, RUN, &events[2..3], NOW),
        ] {
            assert_eq!(kind(result), Some(RefusalKind::Conflict));
        }
        let add = |events: &[Value]| kind(store.add_events(&first, RUN, events, NOW));
        assert_eq!(
            add(&[events[2].clone(), events[4].clone()]),
            Some(RefusalKind::Rejected)
        );
        assert_eq!(add(&[json!({})]), Some(RefusalKind::Rejected));
        events[1]["payload"]["isolated"] = false.into();
        assert_eq!(add(&events[1..3]), Some(RefusalKind::Conflict));
        events[2]["run_id"] = "RUN-2".into();
        assert_eq!(add(&events[2..3]), Some(RefusalKind::Rejected));
        assert_eq!(
            kind(store.add_events(&first, "../x", &[], NOW)),
            Some(RefusalKind::Rejected)
        );
        assert_eq!(progress(&store).last_sequence, 2);
    }

    #[test]
    fn a_run_without_an_end_never_passed() {
        for (outcome, state) in [
            ("pass", "error"),
            ("fail", "failed"),
            ("error", "error"),
            ("cancelled", "cancelled"),
            ("", "interrupted"),
        ] {
            let (_folder, store) = store();
            let (_, node) = node(&store, CENTER);
            store.announce(&node, RUN, told(false, ""), NOW).unwrap();
            store.add_events(&node, RUN, &events()[..8], NOW).unwrap();
            store
                .announce(&node, RUN, told(true, outcome), NOW)
                .unwrap();
            assert_eq!(value(&store, "state").as_deref(), Some(state));
            // Asking again doesn't change it.
            store.announce(&node, RUN, told(false, ""), NOW).unwrap();
            assert_eq!(value(&store, "state").as_deref(), Some(state));
            // It was only quiet, and goes on.
            store.add_events(&node, RUN, &events()[8..9], NOW).unwrap();
            assert_eq!(value(&store, "state").as_deref(), Some("finishing"));
            assert_eq!(value(&store, "ended_at"), None);
            store.add_events(&node, RUN, &events()[9..], NOW).unwrap();
            assert_eq!(value(&store, "state").as_deref(), Some("passed"));
        }
    }

    #[test]
    fn details_are_kept_only_while_they_are_shared() {
        let (folder, store) = store();
        let (_, node) = node(&store, CENTER);
        let picture = || {
            let result = store.put_picture(&node, RUN, JPEG, NOW, "OBS-1", NOW);
            (kind(result), value(&store, "frame_json").is_some())
        };
        let file = picture_file(folder.path(), &RUN.parse().unwrap());
        store.announce(&node, RUN, told(false, ""), NOW).unwrap();
        assert_eq!(value(&store, "details_json"), None);
        assert_eq!(picture(), (Some(RefusalKind::Rejected), false));

        share(&store, &node, true);
        store.announce(&node, RUN, told(false, ""), NOW).unwrap();
        assert!(value(&store, "details_json").unwrap().contains("Sign in"));
        assert_eq!(picture(), (None, true));
        assert_eq!(fs::read(&file).unwrap(), JPEG);

        share(&store, &node, false);
        assert_eq!(value(&store, "details_json"), None);
        assert_eq!(value(&store, "frame_json"), None);
        assert!(!file.exists());
        assert_eq!(picture(), (Some(RefusalKind::Rejected), false));
    }

    #[test]
    fn a_picture_goes_away_with_the_end() {
        let (folder, store) = store();
        let (_, node) = node(&store, CENTER);
        share(&store, &node, true);
        store.announce(&node, RUN, told(false, ""), NOW).unwrap();
        store
            .put_picture(&node, RUN, JPEG, NOW, "OBS-1", NOW)
            .unwrap();
        for (jpeg, captured_at) in [(&b"GIF89a"[..], NOW), (JPEG, -1.0), (JPEG, f64::NAN)] {
            let result = store.put_picture(&node, RUN, jpeg, captured_at, "", NOW);
            assert_eq!(kind(result), Some(RefusalKind::Rejected));
        }
        let file = picture_file(folder.path(), &RUN.parse().unwrap());
        assert!(file.exists());
        store.announce(&node, RUN, told(true, ""), NOW).unwrap();
        assert!(!file.exists());
        // One that was on the way is not kept.
        store
            .put_picture(&node, RUN, JPEG, NOW, "OBS-1", NOW)
            .unwrap();
        assert!(!file.exists() && value(&store, "frame_json").is_none());
        // One that Windows kept goes away later.
        fs::write(&file, JPEG).unwrap();
        store
            .with_runs(|database, runs| runs.clean_up(database))
            .unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn removing_a_pc_removes_its_copies() {
        let (folder, store) = store();
        let (_, node) = node(&store, CENTER);
        store.announce(&node, RUN, told(false, ""), NOW).unwrap();
        store.add_events(&node, RUN, &events()[..2], NOW).unwrap();
        store.remove_node(&node, "a test", NOW).unwrap();
        // What was on its way comes too late.
        let profile = Profile::default();
        for result in [
            store.announce(&node, RUN, told(false, ""), NOW).map(drop),
            store.add_events(&node, RUN, &events()[2..3], NOW).map(drop),
            store.put_picture(&node, RUN, JPEG, NOW, "", NOW),
            store.put_profile(&node, &profile, NOW),
        ] {
            assert_eq!(kind(result), Some(RefusalKind::Removed));
        }
        assert!(!folder.path().join("observed").join(&node).exists());
        let left: i64 = store
            .with(|database| {
                let count = "SELECT (SELECT count(*) FROM fleet_observed_runs) \
                             + (SELECT count(*) FROM fleet_observed_receipts) \
                             + (SELECT count(*) FROM fleet_node_profiles)";
                Ok(database.query_row(count, [], |row| row.get(0))?)
            })
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn old_runs_go_away() {
        let (folder, store) = store();
        let (_, node) = node(&store, CENTER);
        for number in 0..205 {
            let now = NOW + f64::from(number);
            for (kind, ended) in [("a", true), ("b", false)] {
                let run = format!("RUN-{kind}{number}");
                store.announce(&node, &run, told(ended, ""), now).unwrap();
            }
        }
        let runs = folder
            .path()
            .join("observed")
            .join(&node)
            .join(".argus/runs");
        let left = fs::read_dir(runs).unwrap().count();
        assert!((400..=401).contains(&left), "{left}");
    }

    /// Windows doesn't remove a file that somebody reads. The rest of the work goes on, and
    /// the file goes away later.
    #[test]
    fn what_was_left_behind_goes_away() {
        let (folder, store) = store();
        let (_, node) = node(&store, CENTER);
        store.announce(&node, RUN, told(false, ""), NOW).unwrap();
        let observed = folder.path().join("observed");
        let own = observed.join(&node).join(".argus/runs");
        for left in [own.join("RUN-9"), observed.join("NODE-9/.argus/runs/RUN-9")] {
            fs::create_dir_all(&left).unwrap();
        }
        store
            .with_runs(|database, runs| runs.clean_up(database))
            .unwrap();
        assert!(!observed.join("NODE-9").exists() && !own.join("RUN-9").exists());
        assert!(own.join(RUN).exists());
    }
}
