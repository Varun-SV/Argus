//! What a run tells the Node Agent on the same PC (`argus-run-feed-v1`).
//!
//! A run never talks to the network. If this PC belongs to a Fleet, each run has a folder of
//! its own there: where its evidence is, a lock that is held as long as the run lives, and how
//! it ended. Texts and pictures are only there while the PC shares them, and they never get
//! into the evidence. The Agent reads all that and does the sending.
//!
//! Nothing here changes how a run goes. If something can't be written, the other PC sees less
//! of the run, and that is all.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use argus_ates::RunId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::files::{self, Lease, clean};
use crate::identity::{encode, random, sha256};
use crate::member::Membership;
use crate::progress::{MOST_FINDINGS, MOST_STEPS};
use crate::runs::{Details, FindingText, LARGEST_PICTURE, Note};
use crate::store::now;

const VERSION: &str = "argus-run-feed-v1";
const ALIVE: &str = "alive.lock";
const RUN: &str = "run.json";
const OUTCOME: &str = "outcome.json";
const DETAILS: &str = "details.json";
/// In the folder of the PC: a no that the other PC hasn't heard yet.
const TAKEN_BACK: &str = "taken-back.json";
const PICTURE: &str = "frame.jpg";
const PICTURE_NOTE: &str = "frame.json";
/// So often there is a new picture.
const PAUSE: Duration = Duration::from_secs(1);
/// Runs that an Agent, if there is none, leaves behind at most.
const KEPT: usize = 200;
/// The texts of a run may take so many bytes in its file, which is less than
/// [`files::read_json`] reads. Steps get at most two fifths, and with the findings at most four.
const MOST_TEXT: usize = 1_000_000;
const KEPT_FOR: Duration = Duration::from_secs(14 * 24 * 3600);

/// A run that begins on this PC.
#[derive(Debug, Clone)]
pub struct NewRun<'a> {
    /// Its name in the evidence.
    pub run: &'a RunId,
    /// The folder with its evidence.
    pub folder: &'a Path,
    /// `scripted`, or `roam`.
    pub kind: &'a str,
    /// The file of the test, or what else people call it.
    pub name: &'a str,
    /// What is tested, such as an address.
    pub target: &'a str,
    /// What each step says.
    pub steps: &'a [String],
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    feed_version: String,
    run_id: String,
    evidence_path: PathBuf,
    kind: String,
    name: String,
    started_at: f64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Outcome {
    status: String,
    ended_at: f64,
}

/// What belongs to a picture.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Taken {
    pub(crate) captured_at: f64,
    pub(crate) observation_id: String,
    /// Of the picture. The two files aren't replaced at the same moment.
    pub(crate) sha256: String,
}

/// The place of a run that goes on.
#[derive(Debug)]
pub struct Feed {
    node: PathBuf,
    folder: PathBuf,
    /// Held until the run is over, however it ends.
    _alive: Lease,
    /// `None` if this PC shares only how far its runs are.
    details: Option<Details>,
    /// Somebody said yes to these details, and that counts until they say no. A later yes is
    /// for later runs.
    yes: Option<Value>,
    last_picture: Option<Instant>,
}

impl Feed {
    /// Begin to tell about a run. `root` is the folder of the Fleet. `None` if this PC belongs
    /// to none. Then nothing at all is written.
    #[must_use]
    pub fn begin(root: &Path, run: &NewRun<'_>) -> Option<Self> {
        let member = Membership::load(root).filter(Membership::is_active)?;
        let feeds = feeds(&member.folder);
        files::private_folder(&feeds).ok()?;
        forget_old(&feeds);
        let folder = files::in_folder(&feeds, &run.run.folder_name());
        files::private_folder(&folder).ok()?;
        let alive = Lease::take(&folder.join(ALIVE), Duration::ZERO).ok()??;
        let yes = consent(&member.folder);
        let details = yes.is_some().then(|| Details {
            target: clean(run.target, 300),
            steps: run
                .steps
                .iter()
                .take(MOST_STEPS)
                .map(|step| clean(step, 500))
                .scan(MOST_TEXT / 5 * 2, |left, step| {
                    *left = left.checked_sub(size(&step))?;
                    Some(step)
                })
                .collect(),
            ..Details::default()
        });
        let feed = Self {
            node: member.folder,
            folder,
            _alive: alive,
            details,
            yes,
            last_picture: None,
        };
        feed.save_details();
        // The Agent looks for this file, so it comes last.
        let entry = Entry {
            feed_version: VERSION.to_owned(),
            run_id: run.run.as_str().to_owned(),
            evidence_path: run.folder.join("evidence.jsonl"),
            kind: run.kind.to_owned(),
            name: clean(run.name, 200),
            started_at: now(),
        };
        files::write_json(&feed.folder.join(RUN), &entry).ok()?;
        Some(feed)
    }

    /// Whether somebody wants to see a new picture now.
    #[must_use]
    pub fn wants_picture(&self) -> bool {
        self.details.is_some()
            && self.last_picture.is_none_or(|last| last.elapsed() >= PAUSE)
            && self.is_allowed()
    }

    fn is_allowed(&self) -> bool {
        self.yes.is_some() && consent(&self.node) == self.yes
    }

    /// Show a picture (JPEG) of the application. `observation` is the newest one in the
    /// evidence.
    pub fn picture(&mut self, jpeg: &[u8], observation: &str) {
        if !self.wants_picture() || jpeg.len() > LARGEST_PICTURE {
            return;
        }
        self.last_picture = Some(Instant::now());
        let note = Taken {
            captured_at: now(),
            observation_id: observation.to_owned(),
            sha256: digest(jpeg),
        };
        if files::write(&self.folder.join(PICTURE), jpeg).is_ok() {
            let _ = files::write_json(&self.folder.join(PICTURE_NOTE), &note);
        }
        self.keep_what_is_shared();
    }

    /// Say what a finding is about. `name` is the one that the evidence has for it.
    pub fn finding(&mut self, name: &str, title: &str, description: &str) {
        let Some(details) = &mut self.details else {
            return;
        };
        if details.findings.len() < MOST_FINDINGS {
            let text = FindingText {
                title: clean(title, 300),
                description: clean(description, 1000),
            };
            details.findings.insert(name.to_owned(), text);
            // Too many of them, and nobody could read any.
            if size(details) > MOST_TEXT / 5 * 4 {
                details.findings.remove(name);
            }
            self.save_details();
        }
    }

    /// The run is over, and its evidence is sealed. `status` is `pass`, `fail`, `error` or
    /// `cancelled`. `notes` are of steps that went wrong, by their number from 0.
    pub fn end(mut self, status: &str, error: &str, notes: BTreeMap<usize, Note>) {
        if let Some(details) = &mut self.details {
            details.error = clean(error, 1000);
            let short = |text: &str| clean(text, 500);
            let notes = notes.into_iter().take(MOST_STEPS).map(|(step, note)| {
                let note = Note {
                    expected: short(&note.expected),
                    actual: short(&note.actual),
                    note: short(&note.note),
                };
                (step.to_string(), note)
            });
            let left = MOST_TEXT.saturating_sub(size(details));
            let notes = notes.scan(left, |left, note| {
                *left = left.checked_sub(size(&note))?;
                Some(note)
            });
            details.notes = notes.collect();
            self.save_details();
        }
        let outcome = Outcome {
            status: status.to_owned(),
            ended_at: now(),
        };
        let _ = files::write_json(&self.folder.join(OUTCOME), &outcome);
    }

    fn save_details(&self) {
        if let Some(details) = &self.details
            && self.is_allowed()
        {
            let _ = files::write_json(&self.folder.join(DETAILS), details);
            self.keep_what_is_shared();
        }
    }

    /// Somebody may have turned the sharing off in the same moment.
    fn keep_what_is_shared(&self) {
        if !self.is_allowed() {
            forget_details(&self.folder);
        }
    }
}

/// How many bytes something takes in a file, and a few for what goes around it.
fn size(part: &impl Serialize) -> usize {
    serde_json::to_vec(part).map_or(MOST_TEXT, |bytes| bytes.len() + 4)
}

fn digest(bytes: &[u8]) -> String {
    sha256(bytes).trim_start_matches("sha256:").to_owned()
}

fn feeds(node: &Path) -> PathBuf {
    node.join("feed")
}

fn sharing(node: &Path) -> PathBuf {
    node.join("sharing.json")
}

/// Whether this PC shares texts and pictures of its runs. If in doubt, it doesn't.
pub(crate) fn shares_details(node: &Path) -> bool {
    consent(node).is_some()
}

/// The yes that counts now. Each has a number of its own.
fn consent(node: &Path) -> Option<Value> {
    let sharing: Option<Value> = files::read_json(&sharing(node)).ok()?;
    sharing.filter(|sharing| sharing["details"] == true)
}

/// Share texts and pictures of runs that begin from now on, or not any more (FMN-12).
pub(crate) fn share_details(node: &Path, shares: bool) -> io::Result<()> {
    if shares && shares_details(node) {
        return Ok(());
    }
    let number = random::<16>().map_err(io::Error::other)?;
    let choice = serde_json::json!({ "details": shares, "number": encode(&number) });
    if !shares {
        files::write_json(&node.join(TAKEN_BACK), &choice)?;
    }
    files::write_json(&sharing(node), &choice)?;
    if !shares {
        for folder in folders(&feeds(node)) {
            forget_details(&folder);
        }
    }
    Ok(())
}

/// Somebody took a yes back, and the other PC hasn't heard of it. It has to delete what it has,
/// also if there is a new yes by now.
pub(crate) fn taken_back(node: &Path) -> Option<Value> {
    files::read_json(&node.join(TAKEN_BACK)).ok()?
}

/// The other PC has heard of this one.
pub(crate) fn was_heard(node: &Path, no: &Value) {
    if taken_back(node).as_ref() == Some(no) {
        let _ = files::remove(&node.join(TAKEN_BACK));
    }
}

/// This PC belongs to no Fleet any more.
pub(crate) fn forget(node: &Path) -> io::Result<()> {
    files::remove(&sharing(node))?;
    files::remove(&node.join(TAKEN_BACK))?;
    match fs::remove_dir_all(feeds(node)) {
        // A run that goes on may hold its lock. It writes nothing more.
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            for folder in folders(&feeds(node)) {
                forget_details(&folder);
                let _ = files::remove(&folder.join(RUN));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn forget_details(folder: &Path) {
    for name in [DETAILS, PICTURE_NOTE, PICTURE] {
        let _ = files::remove(&folder.join(name));
    }
}

fn folders(feeds: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(feeds).into_iter().flatten().flatten();
    let entries = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    entries.map(|entry| entry.path()).collect()
}

/// If nobody reports, the runs must not fill the disk.
fn forget_old(feeds: &Path) {
    let mut runs: Vec<(SystemTime, PathBuf)> = folders(feeds)
        .into_iter()
        .filter_map(|folder| Some((fs::metadata(&folder).ok()?.modified().ok()?, folder)))
        .collect();
    runs.sort_by_key(|(changed, _)| std::cmp::Reverse(*changed));
    for (place, (changed, folder)) in runs.iter().enumerate() {
        let is_old = changed.elapsed().is_ok_and(|age| age > KEPT_FOR);
        if (place >= KEPT || is_old) && !Lease::is_taken(&folder.join(ALIVE)) {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// A run that tells about itself, as the Agent sees it.
#[derive(Debug)]
pub(crate) struct Told {
    pub(crate) run: RunId,
    pub(crate) name: String,
    /// The folder with its evidence.
    pub(crate) evidence: PathBuf,
    folder: PathBuf,
}

impl Told {
    /// Every run that tells about itself on this PC.
    pub(crate) fn all(node: &Path) -> Vec<Self> {
        let folders = folders(&feeds(node)).into_iter();
        folders.filter_map(Self::read).collect()
    }

    fn read(folder: PathBuf) -> Option<Self> {
        let run = RunId::from_folder_name(folder.file_name().and_then(OsStr::to_str)?)?;
        let entry: Entry = files::read_json(&folder.join(RUN)).ok()??;
        (entry.feed_version == VERSION && entry.run_id == run.as_str()).then(|| Self {
            run,
            name: entry.name,
            evidence: entry
                .evidence_path
                .parent()
                .map(Path::to_owned)
                .unwrap_or_default(),
            folder,
        })
    }

    /// Whether the run goes on. Look at this before its files. If it is over, all that it
    /// wrote is there (FMN-08).
    pub(crate) fn is_alive(&self) -> bool {
        Lease::is_taken(&self.folder.join(ALIVE))
    }

    /// Whether its folder is still there.
    pub(crate) fn is_there(&self) -> bool {
        self.folder.join(RUN).is_file()
    }

    /// Texts of the run, if there are some.
    pub(crate) fn details(&self) -> Option<Value> {
        files::read_json(&self.folder.join(DETAILS)).ok()?
    }

    /// How it ended, if it said so.
    pub(crate) fn outcome(&self) -> Option<String> {
        let outcome: Outcome = files::read_json(&self.folder.join(OUTCOME)).ok()??;
        Some(outcome.status)
    }

    /// The newest picture, unless it is the one with this digest.
    pub(crate) fn picture(&self, sent: &str) -> Option<(Vec<u8>, Taken)> {
        let note: Taken = files::read_json(&self.folder.join(PICTURE_NOTE)).ok()??;
        if note.sha256 == sent {
            return None;
        }
        let limit = LARGEST_PICTURE as u64;
        let picture = files::read(&self.folder.join(PICTURE), limit).ok()?;
        // Otherwise one of the two files is newer. The next look finds both (FMN-11).
        (digest(&picture) == note.sha256).then_some((picture, note))
    }

    /// It was reported in full.
    pub(crate) fn remove(&self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs::{self, File};
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    use serde_json::{Value, json};

    use super::{Feed, KEPT_FOR, NewRun, Told, share_details};
    use crate::files;
    use crate::progress::{MOST_FINDINGS, MOST_STEPS};
    use crate::runs::Note;

    const JPEG: &[u8] = b"\xff\xd8\xff picture";

    /// A PC that belongs to a Fleet, as far as its runs know.
    fn joined() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let node = root.path().join("node");
        fs::create_dir(&node).unwrap();
        let record = json!({
            "state": "active", "enrollment_request_id": "E", "control_center_id": "C",
            "addresses": [], "port": 1, "certificate_sha256": "", "name": "lab-1",
        });
        files::write_json(&node.join("membership.json"), &record).unwrap();
        fs::write(node.join("identity.key"), "").unwrap();
        root
    }

    fn begin(root: &Path, run: &str) -> Option<Feed> {
        let steps = ["Sign in\u{1b}[31m".to_owned()];
        let new = NewRun {
            run: &run.parse().unwrap(),
            folder: Path::new("runs"),
            kind: "scripted",
            name: "login.test.yaml",
            target: "https://example.com",
            steps: &steps,
        };
        Feed::begin(root, &new)
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<String> = names.collect();
        names.sort();
        names
    }

    fn told(root: &Path) -> Told {
        Told::all(&root.join("node")).pop().unwrap()
    }

    /// A PC that belongs to no Fleet must not change in any way (FMN-07).
    #[test]
    fn without_a_fleet_nothing_is_written() {
        let root = tempfile::tempdir().unwrap();
        assert!(begin(root.path(), "RUN-1").is_none());
        assert!(begin(&root.path().join("missing"), "RUN-1").is_none());
        assert_eq!(names(root.path()), [""; 0]);
    }

    #[test]
    fn texts_and_pictures_need_a_yes() {
        let root = joined();
        let node = root.path().join("node");
        let mut feed = begin(root.path(), "RUN-1").unwrap();
        assert!(!feed.wants_picture());
        feed.picture(JPEG, "OBS-1");
        feed.finding("FINDING-1", "It crashes", "");
        let run = told(root.path());
        assert!(run.is_alive() && run.details().is_none());
        assert_eq!((&*run.name, run.run.as_str()), ("login.test.yaml", "RUN-1"));
        assert_eq!(run.evidence, Path::new("runs"));
        assert_eq!(names(&run.folder), ["alive.lock", "run.json"]);
        feed.end("pass", "", BTreeMap::new());
        assert!(!run.is_alive());
        assert_eq!(run.outcome().as_deref(), Some("pass"));
        run.remove();
        assert!(!run.is_there());

        // It counts for what begins after it.
        let late = begin(root.path(), "RUN-2").unwrap();
        share_details(&node, true).unwrap();
        assert!(!late.wants_picture());
        drop(late);
        told(root.path()).remove();

        let mut feed = begin(root.path(), "RUN-3").unwrap();
        let run = told(root.path());
        assert!(feed.wants_picture() && run.picture("").is_none());
        feed.picture(JPEG, "OBS-1");
        // There is at most one each second.
        assert!(!feed.wants_picture());
        let (picture, taken) = run.picture("").unwrap();
        assert_eq!((&*picture, &*taken.observation_id), (JPEG, "OBS-1"));
        assert!(run.picture(&taken.sha256).is_none());
        fs::write(run.folder.join("frame.jpg"), b"half a picture").unwrap();
        assert!(run.picture("").is_none());
        feed.finding("FINDING-1", "It\ncrashes", "Got: nothing");
        let details = run.details().unwrap();
        assert_eq!(details["target"], "https://example.com");
        assert_eq!(details["steps"], json!(["Sign in[31m"]));
        let finding = json!({"title": "It crashes", "description": "Got: nothing"});
        assert_eq!(details["findings"]["FINDING-1"], finding);

        // Somebody turns it off while the test runs (FMN-12).
        share_details(&node, false).unwrap();
        assert_eq!(names(&run.folder), ["alive.lock", "run.json"]);
        feed.last_picture = None;
        feed.picture(JPEG, "OBS-2");
        // Turned on again, it is for later tests. What this one said before stays deleted.
        share_details(&node, true).unwrap();
        assert!(!feed.wants_picture());
        feed.finding("FINDING-2", "It crashes again", "");
        let note = Note {
            actual: "a secret".to_owned(),
            ..Note::default()
        };
        feed.end("fail", "why", BTreeMap::from([(0, note)]));
        assert_eq!(
            names(&run.folder),
            ["alive.lock", "outcome.json", "run.json"]
        );
    }

    #[test]
    fn a_step_that_failed_says_why() {
        let root = joined();
        share_details(&root.path().join("node"), true).unwrap();
        let feed = begin(root.path(), "RUN-1").unwrap();
        let note = Note {
            actual: "exit code 1".to_owned(),
            ..Note::default()
        };
        feed.end("fail", "", BTreeMap::from([(3, note)]));
        let details = told(root.path()).details().unwrap();
        assert_eq!(details["notes"], json!({"3": {"actual": "exit code 1"}}));
        assert_eq!(details["error"], Value::from(""));
    }

    #[test]
    fn a_long_story_can_still_be_read() {
        let root = joined();
        share_details(&root.path().join("node"), true).unwrap();
        let long = "\u{9577}".repeat(1000);
        let run = NewRun {
            run: &"RUN-1".parse().unwrap(),
            folder: Path::new("runs"),
            kind: "scripted",
            name: "long",
            target: &long,
            steps: &vec![long.clone(); MOST_STEPS],
        };
        let mut feed = Feed::begin(root.path(), &run).unwrap();
        for number in 0..MOST_FINDINGS {
            feed.finding(&format!("FINDING-{number}"), &long, &long);
        }
        let note = Note {
            expected: long.clone(),
            actual: long.clone(),
            note: long.clone(),
        };
        feed.end(
            "fail",
            &long,
            (0..MOST_STEPS).map(|step| (step, note.clone())).collect(),
        );
        let details = told(root.path()).details().unwrap();
        for (part, least) in [("steps", 200), ("findings", 90), ("notes", 40)] {
            let part = &details[part];
            let count = part.as_array().map(Vec::len);
            let count = count.or(part.as_object().map(serde_json::Map::len));
            assert!(count.unwrap() > least, "{part:#}");
        }
    }

    /// Nobody may ever report here.
    #[test]
    fn old_runs_go_away() {
        let root = joined();
        let feeds = root.path().join("node/feed");
        let old = begin(root.path(), "RUN-1").unwrap();
        drop(begin(root.path(), "RUN-2"));
        for run in ["RUN-1", "RUN-2"] {
            let folder: PathBuf = feeds.join(run);
            let long_ago = SystemTime::now() - 2 * KEPT_FOR;
            let folder = File::open(folder);
            // Windows opens no folders like that.
            if let Ok(folder) = folder {
                folder.set_modified(long_ago).unwrap();
            } else {
                return;
            }
        }
        drop(begin(root.path(), "RUN-3"));
        // One that goes on stays.
        assert_eq!(names(&feeds), ["RUN-1", "RUN-3"]);
        drop(old);
    }
}
