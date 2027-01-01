//! What people see of the PCs and their tests.
//!
//! Who looks can't change anything: the database is opened for reading only, and nothing here
//! can write.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use argus_ates::{Event, EvidenceError, EvidenceReader, RunId};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, Row, params};
use serde::Serialize;
use serde_json::Value;

use crate::center::folder_of;
use crate::files;
use crate::member::Membership;
use crate::messages::Capacity;
use crate::progress::{LastAction, Progress, State};
use crate::refusal::Refusal;
use crate::runs::{Details, Note, Picture, Profile, copy_folder, picture_file};
use crate::store::now;

/// A PC that said nothing for so long, in seconds, is offline.
const OFFLINE_AFTER: f64 = 35.0;
/// A clock that is further off, in milliseconds, is worth saying.
const CLOCK_OFF: f64 = 5000.0;
const MOST_RUNS: u32 = 100;
const MOST_EVENTS: usize = 200;

/// Whether a PC is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    /// It is, and all is well.
    Online,
    /// It is, and something there needs a look.
    Attention,
    /// It said nothing for a while.
    Offline,
}

/// The clock of a PC against that of this one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ClockView {
    /// How far it is ahead.
    pub offset_ms: f64,
    /// How wrong that can be.
    pub uncertainty_ms: f64,
    /// When it was measured.
    pub measured_at: f64,
}

/// A PC that has joined. Times are in seconds since 1970.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pc {
    /// Its identifier.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its system.
    pub os: String,
    /// Whether it is this PC.
    pub here: bool,
    /// Its version of Argus.
    pub argus_version: String,
    /// Whether it shares texts and pictures.
    pub shares_details: bool,
    /// Whether it is there.
    pub state: Presence,
    /// What needs a look there.
    pub conditions: Vec<String>,
    /// When it last said something.
    pub last_seen: Option<f64>,
    /// When it joined.
    pub joined_at: Option<f64>,
    /// What it has left.
    pub capacity: Option<Capacity>,
    /// Its tests that go on.
    pub running: Vec<String>,
    /// Its clock.
    pub clock: Option<ClockView>,
}

/// A test run in a list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunSummary {
    /// Its identifier.
    pub id: String,
    /// The PC where it runs.
    pub pc: String,
    /// The name of that PC.
    pub pc_name: String,
    /// The name of the test.
    pub name: String,
    /// What kind of run it is.
    pub kind: String,
    /// What it tests: a browser, a desktop app or a command.
    pub adapter: String,
    /// Where: on the PC itself or in a Capsule.
    pub environment: String,
    /// How it stands.
    pub state: State,
    /// Whether it is over.
    pub ended: bool,
    /// Its steps.
    pub steps_total: usize,
    /// Those that are over.
    pub steps_done: usize,
    /// Those that failed.
    pub steps_failed: usize,
    /// What it found.
    pub findings: u64,
    /// What it did in the app.
    pub actions: u64,
    /// When this PC heard of it.
    pub first_seen: f64,
    /// When this PC last heard of it.
    pub last_report: f64,
    /// How long it goes on or went on, in seconds.
    pub elapsed: f64,
    /// Whether there is a picture.
    pub has_picture: bool,
}

/// Every PC, and the newest runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Overview {
    /// The name of the PC that watches.
    pub name: String,
    /// When this was true.
    pub at: f64,
    /// The PCs, in the order in which they joined.
    pub pcs: Vec<Pc>,
    /// The runs: those that go on, then the others, each newest first.
    pub runs: Vec<RunSummary>,
}

/// A step of a run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StepView {
    /// `step` or `assert`.
    pub kind: String,
    /// How it stands.
    pub state: State,
    /// How often it was tried.
    pub attempt: u64,
    /// How long it took.
    pub seconds: Option<f64>,
    /// What it says, if the PC shares that.
    pub text: String,
    /// What it found.
    pub note: Option<Note>,
}

/// The newest picture of a run, or why there is none.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PictureView {
    /// Whether there is one.
    pub available: bool,
    /// Another one for each picture.
    pub stamp: String,
    /// When it was taken.
    pub captured_at: Option<f64>,
    /// Its name in the evidence.
    pub observation_id: String,
    /// Why there is none.
    pub reason: &'static str,
}

/// A finding of a run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FindingView {
    /// How bad it is.
    pub severity: String,
    /// What it is, if the PC shares that.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The same in full.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// One run in full.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunView {
    /// What the list shows too.
    #[serde(flatten)]
    pub summary: RunSummary,
    /// Its steps.
    pub steps: Vec<StepView>,
    /// The last thing that the model did.
    last_action: Option<LastAction>,
    /// Whether it can't reach the PC where it runs.
    pub isolated: bool,
    /// The version of Argus that runs it.
    pub argus_version: String,
    /// What it found.
    pub findings_list: Vec<FindingView>,
    /// Whether the PC shares texts of it.
    pub details: bool,
    /// What is tested.
    pub target: String,
    /// Why it couldn't be done.
    pub error: String,
    /// Its newest picture.
    pub picture: PictureView,
}

/// An event of a run, without its content.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EventView {
    /// Its number.
    pub sequence: u64,
    /// What happened.
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// When, by the clock of its PC.
    pub occurred_at: String,
    /// When this PC got it.
    pub received_at: Option<f64>,
}

/// Looks at what a Control Center has.
#[derive(Debug, Clone)]
pub struct Observer {
    root: PathBuf,
    /// Where the events end that were asked for last. Whoever follows a run asks for the next
    /// ones.
    place: Arc<Mutex<Option<Place>>>,
}

/// The end of an event in the copy of a run. The default is the start of the file.
#[derive(Debug, Clone, Default)]
struct Place {
    folder: PathBuf,
    sequence: u64,
    position: u64,
}

impl Place {
    /// Read on from here. Returns events after the one with this number.
    fn read_on(&mut self, run: &RunId, after: u64) -> Result<Vec<Event>, EvidenceError> {
        let mut reader =
            EvidenceReader::open_after(&self.folder, run.clone(), self.sequence, self.position)?;
        let mut found = Vec::new();
        while found.len() < MOST_EVENTS {
            let lines = reader.read_new_lines()?;
            if lines.is_empty() {
                break;
            }
            for (event, line) in lines {
                if found.len() == MOST_EVENTS {
                    break;
                }
                self.sequence = event.sequence;
                self.position += line.len() as u64 + 1;
                if event.sequence > after {
                    found.push(event);
                }
            }
        }
        Ok(found)
    }
}

/// A run as the database has it.
struct Found {
    id: String,
    pc: String,
    name: String,
    state: State,
    first_seen: f64,
    last_report: f64,
    ended_at: Option<f64>,
    progress: Progress,
    details: Option<Details>,
    picture: Option<Picture>,
}

const RUN: &str = "SELECT run_id, node_id, name, state, first_seen_at, last_event_at, ended_at, \
                   projection_json, details_json, frame_json FROM fleet_observed_runs";
const PC: &str = "SELECT n.node_id, n.acknowledged_at, p.profile_json FROM nodes n \
                  LEFT JOIN fleet_node_profiles p ON p.node_id = n.node_id \
                  WHERE n.state = 'active'";

impl Found {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let json = |column| row.get::<_, Option<String>>(column);
        let state: String = row.get(3)?;
        Ok(Self {
            id: row.get(0)?,
            pc: row.get(1)?,
            name: row.get(2)?,
            state: State::from_name(&state).unwrap_or(State::Error),
            first_seen: row.get(4)?,
            last_report: row.get(5)?,
            ended_at: row.get(6)?,
            progress: json(7)?
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default(),
            details: json(8)?.and_then(|text| serde_json::from_str(&text).ok()),
            picture: json(9)?.and_then(|text| serde_json::from_str(&text).ok()),
        })
    }
}

impl Observer {
    /// Look at the Control Center below the folder of a Fleet.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            place: Arc::default(),
        }
    }

    fn folder(&self) -> PathBuf {
        folder_of(&self.root)
    }

    /// `None` if this PC has never watched others.
    fn open(&self) -> Result<Option<Connection>, Refusal> {
        let file = self.folder().join("fleet.db");
        if !file.is_file() {
            return Ok(None);
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let database = Connection::open_with_flags(file, flags)?;
        database.busy_timeout(Duration::from_secs(5))?;
        database.pragma_update(None, "query_only", true)?;
        Ok(Some(database))
    }

    /// Every PC that has joined, and the newest runs of all of them.
    ///
    /// # Errors
    /// The database can't be read.
    pub fn overview(&self) -> Result<Overview, Refusal> {
        let at = now();
        let settings = files::read_json::<Value>(&self.folder().join("settings.json"));
        let name = settings.ok().flatten().unwrap_or_default();
        let name = name["name"].as_str().unwrap_or_default().to_owned();
        let mut overview = Overview {
            name,
            at,
            pcs: Vec::new(),
            runs: Vec::new(),
        };
        let Some(mut database) = self.open()? else {
            return Ok(overview);
        };
        // So that the PCs and the runs are from the same moment.
        let database = database.transaction()?;
        let mut pcs = database.prepare(&format!("{PC} ORDER BY n.created_at"))?;
        let mut rows = pcs.query([])?;
        while let Some(row) = rows.next()? {
            overview.pcs.push(self.pc(&database, row, at)?);
        }
        let mut runs = database.prepare(&format!(
            "{RUN} ORDER BY ended_at IS NOT NULL, first_seen_at DESC LIMIT {MOST_RUNS}"
        ))?;
        for run in runs.query_map([], Found::read)? {
            let run = run?;
            if let Some(pc) = overview.pcs.iter_mut().find(|pc| pc.id == run.pc) {
                let summary = summary(&run, pc, at);
                if !summary.ended {
                    pc.running.push(summary.id.clone());
                }
                overview.runs.push(summary);
            }
        }
        Ok(overview)
    }

    fn pc(&self, database: &Connection, row: &Row<'_>, now: f64) -> Result<Pc, Refusal> {
        let (id, profile): (String, Option<String>) = (row.get(0)?, row.get(2)?);
        let profile = profile.and_then(|text| serde_json::from_str(&text).ok());
        // It has joined, and then it was gone before it could say what it is.
        let profile = profile.unwrap_or_else(|| Profile {
            name: "New PC".to_owned(),
            ..Profile::default()
        });
        let heartbeat = database
            .query_row(
                "SELECT h.received_at, h.payload_json FROM fleet_node_latest_heartbeat l \
                 JOIN fleet_heartbeats h ON h.heartbeat_id = l.heartbeat_id \
                 WHERE l.node_id = ?1",
                [&id],
                |row| Ok((row.get::<_, f64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let clock = database
            .query_row(
                "SELECT a.node_minus_control_offset_ms, a.uncertainty_ms, a.measured_at \
                 FROM fleet_node_latest_clock l \
                 JOIN fleet_clock_assessments a ON a.probe_id = l.probe_id \
                 WHERE l.node_id = ?1",
                [&id],
                |row| {
                    Ok(ClockView {
                        offset_ms: row.get(0)?,
                        uncertainty_ms: row.get(1)?,
                        measured_at: row.get(2)?,
                    })
                },
            )
            .optional()?;
        let last_seen = heartbeat.as_ref().map(|(at, _)| *at);
        let told = heartbeat.and_then(|(_, text)| serde_json::from_str::<Value>(&text).ok());
        let told = told.unwrap_or_default();
        let is_there = last_seen.is_some_and(|seen| now - seen <= OFFLINE_AFTER);
        let mut conditions: Vec<String> =
            serde_json::from_value(told["degraded_conditions"].clone()).unwrap_or_default();
        if let Some(clock) = clock
            && clock.offset_ms.abs() - clock.uncertainty_ms > CLOCK_OFF
        {
            let seconds = clock.offset_ms.abs() / 1000.0;
            let way = if clock.offset_ms > 0.0 {
                "ahead"
            } else {
                "behind"
            };
            conditions.push(format!("its clock is {seconds:.0} s {way}"));
        }
        if !is_there {
            conditions.clear();
        }
        let here = Membership::load(&self.root).is_some_and(|member| member.node_id() == id);
        Ok(Pc {
            id,
            name: profile.name,
            os: profile.os,
            here,
            argus_version: profile.argus_version,
            shares_details: profile.shares_details,
            state: match (is_there, conditions.is_empty()) {
                (false, _) => Presence::Offline,
                (true, true) => Presence::Online,
                (true, false) => Presence::Attention,
            },
            conditions,
            last_seen,
            joined_at: row.get(1)?,
            capacity: serde_json::from_value(told["capacity"].clone()).ok(),
            running: Vec::new(),
            clock,
        })
    }

    /// Find a run and its PC. `None` if they aren't there, or not any more.
    fn find(&self, run: &str, now: f64) -> Result<Option<(Found, Pc)>, Refusal> {
        let Some(mut database) = self.open()? else {
            return Ok(None);
        };
        let database = database.transaction()?;
        let run = database
            .query_row(&format!("{RUN} WHERE run_id = ?1"), [run], Found::read)
            .optional()?;
        let Some(run) = run else {
            return Ok(None);
        };
        let mut pc = database.prepare(&format!("{PC} AND n.node_id = ?1"))?;
        let mut pc = pc.query([&run.pc])?;
        let pc = pc.next()?.map(|row| self.pc(&database, row, now));
        Ok(pc.transpose()?.map(|pc| (run, pc)))
    }

    /// One run in full. `None` if it isn't there, or not any more.
    ///
    /// # Errors
    /// The database can't be read.
    pub fn run(&self, run: &str) -> Result<Option<RunView>, Refusal> {
        let now = now();
        let Some((run, pc)) = self.find(run, now)? else {
            return Ok(None);
        };
        let summary = summary(&run, &pc, now);
        let picture = picture(&run, &pc);
        let shares = run.details.is_some();
        let mut details = run.details.unwrap_or_default();
        let mut texts = std::mem::take(&mut details.steps).into_iter();
        let steps = run.progress.steps.into_iter().enumerate();
        let steps = steps.map(|(index, step)| StepView {
            kind: step.kind,
            state: if summary.ended && step.state == State::Pending {
                State::Skipped
            } else {
                step.state
            },
            attempt: step.attempt,
            seconds: step
                .started_at
                .zip(step.ended_at)
                .map(|(began, ended)| (ended - began).max(0.0)),
            text: texts.next().unwrap_or_default(),
            note: details.notes.remove(&index.to_string()),
        });
        let steps = steps.collect();
        let findings = run.progress.findings.into_iter().map(|finding| {
            let text = details.findings.remove(&finding.id).unwrap_or_default();
            FindingView {
                severity: finding.severity,
                title: text.title,
                description: text.description,
            }
        });
        Ok(Some(RunView {
            summary,
            steps,
            last_action: run.progress.last_action,
            isolated: run.progress.isolated,
            argus_version: run.progress.argus_version,
            findings_list: findings.collect(),
            details: shares,
            target: details.target,
            error: details.error,
            picture,
        }))
    }

    /// The newest picture of a run, as a JPEG file. `None` if there is none.
    ///
    /// # Errors
    /// The database can't be read.
    pub fn picture(&self, run: &str) -> Result<Option<Vec<u8>>, Refusal> {
        let found = self.find(run, now())?;
        let found = found.filter(|(run, _)| run.picture.is_some());
        let id = found.and_then(|(run, _)| run.id.parse::<RunId>().ok());
        // It goes away when the run ends, which may have happened just now.
        Ok(id.and_then(|id| fs::read(picture_file(&self.folder(), &id)).ok()))
    }

    /// Events of a run in their order, after the one with this number, each with the time
    /// when it came. `None` if the run isn't there.
    ///
    /// # Errors
    /// The database or the copy of the evidence can't be read.
    pub fn events(&self, run: &str, after: u64) -> Result<Option<Vec<EventView>>, Refusal> {
        let Some((run, _)) = self.find(run, now())? else {
            return Ok(None);
        };
        let Some(database) = self.open()? else {
            return Ok(None);
        };
        let after_row = i64::try_from(after).unwrap_or(i64::MAX);
        let mut receipts = database.prepare(
            "SELECT sequence, received_at FROM fleet_observed_receipts \
             WHERE run_id = ?1 AND sequence > ?2 ORDER BY sequence LIMIT ?3",
        )?;
        let limit = i64::try_from(MOST_EVENTS).unwrap_or(i64::MAX);
        let receipts = receipts.query_map(params![run.id, after_row, limit], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?))
        })?;
        let receipts: HashMap<i64, f64> = receipts.collect::<Result<_, _>>()?;
        if receipts.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let id = run.id.parse::<RunId>();
        let id = id.map_err(|_| Refusal::rejected("invalid run id"))?;
        let folder = copy_folder(&self.folder(), &run.pc, &id);
        let known = || self.place.lock().unwrap_or_else(PoisonError::into_inner);
        let last = known().take();
        let last = last.filter(|place| place.folder == folder && place.sequence <= after);
        let mut place = last.unwrap_or_default();
        place.folder = folder;
        let events = match place.read_on(&id, after) {
            // The copy may have been made anew since then.
            Err(_) if place.position > 0 => {
                let folder = std::mem::take(&mut place.folder);
                place = Place {
                    folder,
                    ..Place::default()
                };
                place.read_on(&id, after)?
            }
            events => events?,
        };
        *known() = Some(place);
        let events = events.into_iter().map(|event| {
            let receipt = i64::try_from(event.sequence).ok();
            EventView {
                sequence: event.sequence,
                kind: event.kind.name(),
                occurred_at: event.occurred_at.to_string(),
                received_at: receipt.and_then(|sequence| receipts.get(&sequence).copied()),
            }
        });
        Ok(Some(events.collect()))
    }
}

/// How long the run goes on. Both ends are from the same clock, or the measured difference of
/// the two clocks is between them. The times when messages came would count the delay too.
fn elapsed(run: &Found, pc: &Pc, now: f64) -> f64 {
    let elapsed = match run.progress.started_at {
        None => run.ended_at.unwrap_or(now) - run.first_seen,
        Some(started) if run.state.is_over() => {
            run.progress.last_occurred_at.unwrap_or(started) - started
        }
        Some(started) => match pc.clock {
            Some(clock) => now + clock.offset_ms / 1000.0 - started,
            None => now - run.first_seen,
        },
    };
    elapsed.max(0.0)
}

fn summary(run: &Found, pc: &Pc, now: f64) -> RunSummary {
    let (progress, ended) = (&run.progress, run.state.is_over());
    let count = |which: fn(State) -> bool| {
        let states = progress.steps.iter().map(|step| step.state);
        states.filter(|state| which(*state)).count()
    };
    RunSummary {
        id: run.id.clone(),
        pc: run.pc.clone(),
        pc_name: pc.name.clone(),
        name: run.name.clone(),
        kind: progress.kind.clone(),
        adapter: progress.adapter.clone(),
        environment: progress.environment.clone(),
        // A test on a PC that doesn't answer may still go on, or not.
        state: if ended || pc.state != Presence::Offline {
            run.state
        } else {
            State::Unknown
        },
        ended,
        steps_total: progress.steps.len(),
        steps_done: count(|state| !matches!(state, State::Pending | State::Running)),
        steps_failed: count(|state| matches!(state, State::Failed | State::Error)),
        findings: progress.finding_count,
        actions: progress.actions,
        first_seen: run.first_seen,
        last_report: run.last_report,
        elapsed: elapsed(run, pc, now),
        has_picture: run.picture.is_some(),
    }
}

fn picture(run: &Found, pc: &Pc) -> PictureView {
    if let Some(picture) = &run.picture {
        return PictureView {
            available: true,
            stamp: picture.sha256.chars().take(16).collect(),
            captured_at: Some(picture.captured_at),
            observation_id: picture.observation_id.clone(),
            reason: "",
        };
    }
    let (adapter, environment) = (&*run.progress.adapter, &*run.progress.environment);
    let reason = if environment != "capsule" && adapter == "cli" {
        "This test runs commands, so there is no screen to show."
    } else if environment != "capsule" && adapter != "browser" {
        "This test uses that PC's own desktop, which Argus never shows. Run it in a Capsule to \
         watch its screen."
    } else if run.state.is_over() {
        "Live pictures are removed when a test ends."
    } else if !pc.shares_details {
        "That PC shares progress only."
    } else {
        "Waiting for the first picture."
    };
    PictureView {
        available: false,
        stamp: String::new(),
        captured_at: None,
        observation_id: String::new(),
        reason,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Observer, Presence, copy_folder, folder_of};
    use crate::registry::tests::{CENTER, NOW, node};
    use crate::runs::tests::{RUN, events, told};
    use crate::store::Store;

    /// The owner can take it out again, even if it never reports.
    #[test]
    fn a_pc_is_there_as_soon_as_it_has_joined() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&folder_of(root.path()), CENTER).unwrap();
        let (_, id) = node(&store, CENTER);
        let pcs = Observer::new(root.path()).overview().unwrap().pcs;
        let [pc] = &pcs[..] else {
            panic!("{pcs:?}");
        };
        assert_eq!((pc.id.as_str(), pc.name.as_str()), (&*id, "New PC"));
        assert_eq!(pc.state, Presence::Offline);
    }

    /// An open log asks every two seconds, and a run can have very many events.
    #[test]
    fn what_was_read_is_not_read_again() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&folder_of(root.path()), CENTER).unwrap();
        let (_, pc) = node(&store, CENTER);
        store.announce(&pc, RUN, told(false, ""), NOW).unwrap();
        let observer = Observer::new(root.path());
        let numbers = |observer: &Observer, after| {
            let events = observer
                .events(RUN, after)
                .map_err(|error| error.message().to_owned())?;
            let events = events.unwrap().into_iter();
            Ok::<Vec<u64>, String>(events.map(|event| event.sequence).collect())
        };
        assert_eq!(numbers(&observer, 0).unwrap(), [0_u64; 0]);
        store.add_events(&pc, RUN, &events()[..4], NOW).unwrap();
        assert_eq!(numbers(&observer, 2).unwrap(), [3, 4]);
        assert_eq!(numbers(&observer, 0).unwrap(), [1, 2, 3, 4]);

        // Only those who read it again find out that the start of the file is damaged.
        let run = RUN.parse().unwrap();
        let copy = copy_folder(&folder_of(root.path()), &pc, &run).join("evidence.jsonl");
        let whole = fs::read(&copy).unwrap();
        let damaged = [&b"x"[..], &whole[1..]].concat();
        fs::write(&copy, damaged).unwrap();
        assert_eq!(numbers(&observer, 4).unwrap(), [0_u64; 0]);
        store.add_events(&pc, RUN, &events()[4..6], NOW).unwrap();
        assert_eq!(numbers(&observer, 4).unwrap(), [5, 6]);
        assert!(numbers(&Observer::new(root.path()), 4).is_err());

        // The copy may be another one than before. Then the place is a wrong one.
        let now = fs::read(&copy).unwrap();
        fs::write(&copy, [&whole, &now[whole.len()..]].concat()).unwrap();
        let mut place = observer.place.lock().unwrap().take().unwrap();
        (place.sequence, place.position) = (3, 7);
        *observer.place.lock().unwrap() = Some(place);
        assert_eq!(numbers(&observer, 4).unwrap(), [5, 6]);
    }
}
