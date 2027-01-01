//! Recorded steps (`docs/recorded-steps.md`): what a model did in a step that was proven, so
//! that the next run can do the same without asking it.
//!
//! Each test has one file in `.argus/recordings/`. It is there to be read, reviewed and
//! committed, so nothing secret goes into it.

mod secret;
mod state;
mod target;

use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};

use argus_core::paths;
use argus_core::spec::{Step, TestSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::StepResult;
use argus_core::verdicts::Verdict;

pub(crate) use state::State;
pub(crate) use target::{Taken, Target};

/// The form of the file. Any change that an older Argus would misread gets a new number.
const FORMAT: u64 = 1;
/// No recording is larger.
const LARGEST: u64 = 16 * 1024 * 1024;

/// What a run does with the recordings of its test (REC-07).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Replay {
    /// Steps are done as recorded where that is possible. Otherwise the model is asked, and
    /// what it does is recorded if it is proven.
    #[default]
    Auto,
    /// No model is ever asked. A step that can't be done as recorded is an error.
    Only,
    /// The model is asked for every step, and nothing is recorded.
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Content {
    format: u64,
    /// The file of the test.
    test: String,
    adapter: String,
    /// What the test starts, as a digest, because a command can hold a password.
    target: String,
    steps: Vec<RecordedStep>,
}

/// What was done in one step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordedStep {
    kind: String,
    /// The sentence. A secret in it has a name in its place.
    text: String,
    actions: Vec<Recorded>,
}

/// One action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recorded {
    /// The action as a model writes it, without the number of an element.
    #[serde(rename = "do")]
    pub(crate) what: Map<String, Value>,
    /// The element, in words that are still right when its number has changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) on: Option<Target>,
    /// What it looked like before.
    pub(crate) from: State,
    /// The secrets in it. They are never written down.
    #[serde(skip)]
    pub(crate) secrets: Vec<String>,
}

/// The recording of a test while it runs.
#[derive(Debug)]
pub(crate) struct Tape {
    replay: Replay,
    path: PathBuf,
    content: Content,
    /// For each line of the test, its place in the file.
    places: Vec<Option<usize>>,
    /// What the model did in each line, or why that can't be recorded.
    learned: Vec<Option<Result<Vec<Recorded>, String>>>,
    /// The file is none that may be replaced.
    is_foreign: bool,
}

/// What the recordings did for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recordings {
    /// The file with the recording of the test.
    pub file: PathBuf,
    /// So many steps were done without a model.
    pub replayed: usize,
    /// So many steps are in the file for the first time.
    pub recorded: usize,
    /// The application has changed, and these steps were learned anew.
    pub healed: Vec<Healed>,
    /// Steps that were proven and can't be recorded, by their place in the test, and why.
    pub left_out: Vec<(usize, String)>,
}

/// A step that was learned anew.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Healed {
    /// Its place in the test, from 0.
    pub step: usize,
    /// The actions that are no longer done.
    pub before: Vec<String>,
    /// Those that are done in their place.
    pub after: Vec<String>,
}

impl Tape {
    /// Read the recording of a test. The text says why it isn't used, if it is there.
    pub(crate) fn open(
        project_dir: &Path,
        test: &TestSpec,
        adapter: &str,
        replay: Replay,
    ) -> (Self, Option<String>) {
        let path = project_dir
            .join(".argus/recordings")
            .join(name(project_dir, test));
        let empty = Content {
            format: FORMAT,
            test: test.file_name(),
            adapter: adapter.to_owned(),
            target: paths::short_digest(&test.launch),
            steps: Vec::new(),
        };
        let mut tape = Self {
            replay,
            path,
            content: empty,
            places: vec![None; test.steps.len()],
            learned: vec![None; test.steps.len()],
            is_foreign: false,
        };
        if replay == Replay::Off {
            return (tape, None);
        }
        let found = match read(project_dir, &tape.path) {
            Ok(None) => return (tape, None),
            Ok(Some(found)) => found,
            Err(problem) => {
                tape.is_foreign = true;
                let warning = format!(
                    "the recording {} isn't used: {problem}. Delete it to record the test anew",
                    tape.path.display()
                );
                return (tape, Some(warning));
            }
        };
        let bound = |content: &Content| {
            let Content {
                test,
                adapter,
                target,
                ..
            } = content;
            (test.clone(), adapter.clone(), target.clone())
        };
        // One of another test, or from before a change, says nothing about this one.
        if bound(&found) == bound(&tape.content) {
            tape.content = found;
        }
        let mut next = 0;
        for (place, step) in tape.places.iter_mut().zip(&test.steps) {
            let steps = tape.content.steps.iter().enumerate().skip(next);
            let fits = |(_, recorded): &(usize, &RecordedStep)| recorded.of(step).is_some();
            if let Some((at, _)) = steps.clone().find(fits) {
                (*place, next) = (Some(at), at + 1);
            }
        }
        (tape, None)
    }

    /// What was done in this line of the test the last time.
    pub(crate) fn actions(&self, index: usize, step: &Step) -> Option<Vec<Recorded>> {
        self.content.steps.get(self.places[index]?)?.of(step)
    }

    /// Whether the model is needed for certain.
    pub(crate) fn needs_model(&self, test: &TestSpec) -> bool {
        let mut steps = test.steps.iter().zip(&self.places);
        match self.replay {
            Replay::Off => test.requires_model(),
            Replay::Only => false,
            Replay::Auto => steps.any(|(step, place)| step.needs_model() && place.is_none()),
        }
    }

    /// What the model did in this line.
    pub(crate) fn learns(&mut self, index: usize, taken: Taken) {
        if self.replay == Replay::Auto {
            self.learned[index] = Some(taken.actions());
        }
    }

    /// Keep what was proven (REC-01). Everything else stays as it was.
    ///
    /// # Errors
    /// The project can't be written to.
    pub(crate) fn save(
        mut self,
        project_dir: &Path,
        test: &TestSpec,
        results: &[StepResult],
    ) -> io::Result<Option<Recordings>> {
        if self.replay == Replay::Off {
            return Ok(None);
        }
        let replayed = results.iter().filter(|step| step.is_replayed()).count();
        let mut report = Recordings {
            file: self.path.clone(),
            replayed,
            recorded: 0,
            healed: Vec::new(),
            left_out: Vec::new(),
        };
        let mut steps = Vec::new();
        for (index, step) in test.steps.iter().enumerate() {
            let old = self.places[index].and_then(|place| self.content.steps.get(place));
            let result = results.iter().find(|result| result.index == index);
            let is_proven = result.is_some_and(|step| step.verdict == Some(Verdict::Proven));
            let learned = self.learned[index].take().filter(|_| is_proven);
            let learned = learned.map(|taken| taken.and_then(|taken| secret::hide(step, taken)));
            match learned {
                None => steps.extend(old.cloned()),
                Some(Err(why)) => {
                    steps.extend(old.cloned());
                    report.left_out.push((index, why));
                }
                Some(Ok(new)) => {
                    match old {
                        Some(old) => report.healed.push(Healed::between(index, old, &new)),
                        None => report.recorded += 1,
                    }
                    steps.push(new);
                }
            }
        }
        let is_new = steps != self.content.steps;
        if is_new && self.replay == Replay::Auto && !self.is_foreign {
            self.content.steps = steps;
            write(project_dir, &self.path, &self.content)?;
        }
        Ok(Some(report))
    }
}

impl RecordedStep {
    /// The actions, if this is a recording of that line. Its secrets are filled in.
    fn of(&self, step: &Step) -> Option<Vec<Recorded>> {
        match step {
            Step::Sentence { text, .. } if step.needs_model() && step.kind() == self.kind => {
                secret::fill(&self.text, text, &self.actions)
            }
            _ => None,
        }
    }
}

impl Healed {
    fn between(step: usize, old: &RecordedStep, new: &RecordedStep) -> Self {
        let lines = |step: &RecordedStep| -> Vec<String> {
            step.actions.iter().map(Recorded::describe).collect()
        };
        let (mut before, mut after) = (lines(old), lines(new));
        let same = |(a, b): &(&String, &String)| a == b;
        let start = before.iter().zip(&after).take_while(same).count();
        before.drain(..start);
        after.drain(..start);
        let (a, b) = (before.iter().rev(), after.iter().rev());
        let end = a.zip(b).take_while(same).count();
        before.truncate(before.len() - end);
        after.truncate(after.len() - end);
        Self {
            step,
            before,
            after,
        }
    }
}

impl Recorded {
    /// It in a few words, for people.
    pub(crate) fn describe(&self) -> String {
        let word = |name: &str| self.what.get(name).and_then(Value::as_str);
        let action = word("action").unwrap_or_default();
        let on = self.on.as_ref().map(ToString::to_string);
        let on = on.unwrap_or_else(|| "the keyboard".to_owned());
        let whole = |name: &str| self.what.get(name).map(ToString::to_string);
        let whole = |name: &str| whole(name).unwrap_or_default();
        match action {
            "type" => format!("type {} into {on}", whole("text")),
            "key" => format!("press {}", word("keys").unwrap_or_default()),
            "navigate" => format!("open {}", word("url").unwrap_or_default()),
            "run" | "execute" => format!("run {}", word("command").unwrap_or_default()),
            "scroll" => format!("scroll {}", word("direction").unwrap_or_default()),
            "wait" => format!("wait {}s", whole("seconds")),
            "menu" => format!("choose {}", word("path").unwrap_or_default()),
            other => format!("{} {on}", other.replace('_', " ")),
        }
    }
}

/// The name of the file: that of the test, with another ending. No two tests share one.
fn name(project_dir: &Path, test: &TestSpec) -> String {
    let name = test.file_name();
    let safe = crate::result::file_name(&name);
    let stem = safe.strip_suffix(".yaml").unwrap_or(&safe);
    // The same on every PC, as the project can be in another folder there.
    let place = test
        .path
        .as_deref()
        .map_or(format!(".argus/{name}"), |path| {
            let whole = |path: &Path| paths::resolve(path).unwrap_or_else(|_| path.to_owned());
            let (path, project) = (whole(path), whole(project_dir));
            let parts = path.strip_prefix(project).unwrap_or(&path).iter();
            let parts: Vec<_> = parts.map(OsStr::to_string_lossy).collect();
            parts.join("/")
        });
    if place == format!(".argus/{safe}") {
        return format!("{stem}.json");
    }
    // The name isn't all there is to it: something in it can't be in the name of a file, or
    // the test is in another folder.
    format!("{stem}-{}.json", &paths::short_digest(&place)[..8])
}

/// `None` if there is no file yet.
fn read(project_dir: &Path, path: &Path) -> Result<Option<Content>, String> {
    let text = |error: io::Error| error.to_string();
    for folder in [".argus", ".argus/recordings"] {
        paths::refuse_link(&project_dir.join(folder)).map_err(text)?;
    }
    let file = match paths::open_own_file(path, OpenOptions::new().read(true)) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(LARGEST + 1)
        .read_to_end(&mut bytes)
        .map_err(text)?;
    if bytes.len() as u64 > LARGEST {
        return Err("it is too large".to_owned());
    }
    let document: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if document.get("format").and_then(Value::as_u64) != Some(FORMAT) {
        return Err("it is from another version of Argus".to_owned());
    }
    let content = serde_json::from_value(document).map_err(|error| error.to_string())?;
    Ok(Some(content))
}

/// Put the file in its place in one step, so that nobody ever finds half of it.
fn write(project_dir: &Path, path: &Path, content: &Content) -> io::Result<()> {
    let folder = paths::own_folder(project_dir, &[".argus", "recordings"])?;
    paths::refuse_link(path)?;
    let mut file = tempfile::Builder::new()
        .prefix(".new-")
        .tempfile_in(&folder)?;
    let mut text = serde_json::to_string_pretty(content)?;
    text.push('\n');
    file.write_all(text.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // Others who work on the project can read it, as they can read the test.
        let permissions = std::fs::Permissions::from_mode(0o644);
        file.as_file().set_permissions(permissions)?;
    }
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a broken fixture should stop the test
mod tests {
    use super::*;

    #[test]
    fn no_two_tests_share_a_file() {
        let project = tempfile::tempdir().unwrap();
        let text = "target: {adapter: cli, launch: tool}\nsteps: [Do it]\n";
        let name = |path: &str| {
            let test = TestSpec::parse(text, Some(&project.path().join(path))).unwrap();
            name(project.path(), &test)
        };
        assert_eq!(name(".argus/shop.test.yaml"), "shop.test.json");
        assert_eq!(name(".argus/../.argus/shop.test.yaml"), "shop.test.json");
        let all = [
            ".argus/shop.test.yaml",
            ".argus/shop.test.yml",
            ".argus/shop_a.test.yaml",
            ".argus/shop a.test.yaml",
            ".argus/shop+a.test.yaml",
            "tests/shop.test.yaml",
            "shop.test.yaml",
        ];
        let mut names: Vec<_> = all.into_iter().map(name).collect();
        assert!(names[3].starts_with("shop_a.test-"), "{names:?}");
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all.len(), "{names:?}");
    }
}
