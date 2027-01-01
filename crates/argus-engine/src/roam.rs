//! Argus explores an application by itself, without a test.
//!
//! A model is shown the application and pokes at it until the time or the tokens are used up.
//! Argus itself notices crashes, error dialogs and an application that doesn't answer. What
//! the model takes for a bug is a finding too, but only the word of the model.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use argus_adapters::{Ability, Adapter, AdapterError, End, Observation};
use argus_ates::{About, AttemptEnd, Recorder, RunId, RunStatus, Shows, SigningKey};
use argus_core::actions::{Commands, Scope};
use argus_core::stop::Stop;
use argus_core::tokens::Usage;
use argus_core::{paths, yaml};
use argus_providers::Question;
use serde::{Serialize, Serializer};
use serde_json::{Value, json};

use crate::clock::Clock;
use crate::follow::{Begun, Ended, Follower};
use crate::model::{Model, STOPPED};
use crate::recording::Taken;
use crate::run::{REFUSED, folder_of, reports_of};
use crate::step::{Actor, Done, Limit, REACTS, Trouble, Watch, why};
use crate::{Environment, prompt, reply};

/// How a model explores.
const SYSTEM: &str = include_str!("roam.txt");
const GOAL: &str = "Free-roam exploration. Explore the application, try edge cases, and report \
                    anything broken. Vary your actions; avoid repeating the same action twice in \
                    a row.";
const REPORT_BUG: &str = r#"  {"action":"report_bug","title":"...","severity":"low|medium|high","expected":"...","actual":"...","why":"..."}"#;

/// After so many looks in a row that went wrong, the application seems to hang.
const HANGS: u32 = 3;
/// After so many, nothing more will come.
const GONE: u32 = 6;
/// After so many actions or answers in a row that led to nothing, the model is lost.
const LOST: u32 = 5;
/// So much of what earlier roams did is shown.
const SHOWN: usize = 20;
/// So much of it is kept.
const KEPT: usize = 200;
/// After so many questions, the tokens are told.
const TELLS: u64 = 10;

/// Explores an application.
pub struct Roam<'a> {
    /// What to start: an address, or a command.
    pub target: &'a str,
    /// The folder of the project.
    pub project_dir: &'a Path,
    /// What starts and controls it.
    pub adapter: &'a mut dyn Adapter,
    /// Where it runs.
    pub environment: Environment,
    /// Who explores.
    pub model: &'a dyn Model,
    /// What it may do.
    pub scope: &'a Scope,
    /// Ends it at once.
    pub stop: &'a Stop,
    /// Ends it after a while.
    pub limit: &'a dyn Limit,
    /// The time.
    pub clock: &'a dyn Clock,
    /// What earlier roams did, so that this one does something else. See [`explored`].
    pub explored: Vec<String>,
    /// Signs what it found, if there is such a key.
    pub signer: Option<&'a SigningKey>,
    /// Follows the roam from elsewhere.
    pub follower: Option<&'a mut dyn Follower>,
    /// Is told everything that happens, line by line.
    pub on_event: &'a mut dyn FnMut(&str),
}

impl fmt::Debug for Roam<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Roam")
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

/// How a roam ended. It says nothing about the findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// The time or the tokens were used up.
    Passed,
    /// The application crashed or didn't answer, or the model got nowhere.
    Failed,
    /// Something else went wrong.
    Error,
    /// Somebody stopped it.
    Cancelled,
    /// An action went wrong, and nobody knows what it changed.
    Unknown,
}

impl Ending {
    /// Its name in files.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Passed => "pass",
            Self::Failed => "fail",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
            Self::Unknown => "outcome_unknown",
        }
    }

    fn as_end(self) -> AttemptEnd {
        match self {
            Self::Passed => AttemptEnd::Passed,
            Self::Failed => AttemptEnd::Failed,
            Self::Error => AttemptEnd::Error,
            Self::Cancelled => AttemptEnd::Cancelled,
            Self::Unknown => AttemptEnd::Unknown,
        }
    }
}

impl Serialize for Ending {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

/// Something that looks wrong in the application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// In a few words.
    pub title: String,
    /// `low`, `medium` or `high`.
    pub severity: String,
    /// What should have happened.
    pub expected: String,
    /// What happened.
    pub actual: String,
    /// Anything else.
    pub detail: String,
    /// After so many actions.
    pub at_action: usize,
    /// The file of its picture. Pictures are only in the evidence, so there is none.
    pub screenshot: Option<String>,
    /// What noticed it: `model`, `crash`, `dialog` or `hang`.
    pub source: &'static str,
}

/// Something that the model wanted to do.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tried {
    /// What it said.
    pub action: Value,
    /// What happened, if it was done.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why not, if it wasn't.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Nothing happened, because what it names couldn't be reached.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

/// What came of a roam.
#[derive(Debug, Clone)]
pub struct Exploration {
    /// What was explored.
    pub target: String,
    /// The adapter.
    pub adapter: &'static str,
    /// Service and model, such as `ollama:gemma3:4b`.
    pub provider: String,
    /// How it ended.
    pub ending: Ending,
    /// Why it ended, in words.
    pub stopped_because: String,
    /// When it began, in seconds since 1970.
    pub started_at: f64,
    /// How long it took.
    pub duration_s: f64,
    /// Everything that the model wanted to do.
    pub actions: Vec<Tried>,
    /// What looks wrong.
    pub findings: Vec<Finding>,
    /// Everything that happened, line by line.
    pub journal: Vec<String>,
    /// What the model cost.
    pub usage: Usage,
    /// The model wanted to do something that it may not do.
    pub out_of_scope: bool,
    /// Its evidence, if there is any.
    pub run: Option<RunId>,
    /// The folder of the reports that were made from the evidence.
    pub reports: Option<PathBuf>,
}

impl Roam<'_> {
    /// Explore until somebody stops it or the limit is reached.
    pub fn start(mut self) -> Exploration {
        let mut found = Exploration {
            target: self.target.to_owned(),
            adapter: self.adapter.name(),
            provider: format!("{}:{}", self.model.service(), self.model.name()),
            ending: Ending::Error,
            stopped_because: String::new(),
            started_at: self.clock.date(),
            duration_s: 0.0,
            actions: Vec::new(),
            findings: Vec::new(),
            journal: Vec::new(),
            usage: Usage::default(),
            out_of_scope: false,
            run: None,
            reports: None,
        };
        let about = About {
            argus: argus_core::EVIDENCE_VERSION,
            provider: self.model.service(),
            model: self.model.name(),
            adapter: self.adapter.name(),
            environment: &self.environment.kind,
            isolated: self.environment.isolated,
            any_command: self.scope.commands == Commands::Any,
            policy: None,
        };
        let recorder = Recorder::of_roam(self.project_dir, self.target, &about);
        let recorder = recorder.and_then(|mut recorder| {
            recorder.begin(0)?;
            Ok(recorder)
        });
        let recorder = match recorder {
            Ok(recorder) => recorder,
            Err(error) => {
                found.stopped_because = format!("nothing can be recorded: {error}");
                return found;
            }
        };
        found.run = Some(recorder.run().clone());
        let mut follower = self.follower.take();
        if let Some(follower) = &mut follower {
            let run = recorder.run();
            follower.begins(&Begun {
                run,
                folder: &folder_of(self.project_dir, run),
                kind: "roam",
                name: "Free roam",
                adapter: self.adapter.name(),
                target: self.target,
                steps: Vec::new(),
            });
        }
        // Evidence and result find each other by this time too.
        found.started_at = self.clock.date();
        let mut watch = Watch {
            project: self.project_dir,
            clock: self.clock,
            stop: self.stop,
            limit: self.limit,
            recorder,
            is_uncertain: false,
            is_out_of_scope: false,
            has_refused: false,
            follower,
            newer: None,
            awaited: None,
            was_true: false,
            taken: Taken::default(),
            decided: BTreeMap::new(),
            warnings: Vec::new(),
        };
        let (began, used) = (self.clock.now(), self.model.usage());
        found.ending = self.go(&mut found, &mut watch, began);
        found.duration_s = (self.clock.now() - began).as_secs_f64();
        found.usage = self.model.usage().since(used);
        found.out_of_scope = watch.is_out_of_scope;
        let line = format!(
            "roam finished: {} · {} actions · {} skipped · {} findings · {} tokens",
            found.stopped_because,
            found.done(),
            found.skipped(),
            found.findings.len(),
            found.usage.total_tokens()
        );
        self.say(&mut found, began, line);
        let follower = watch.follower.take();
        self.seal(&mut found, watch);
        if let Some(follower) = follower {
            let is_error = found.ending == Ending::Error;
            follower.ends(&Ended {
                status: found.ending.name(),
                error: is_error.then_some(&found.stopped_because),
                steps: &[],
            });
        }
        found
    }

    fn say(&mut self, found: &mut Exploration, began: Duration, line: String) {
        let passed = (self.clock.now() - began).as_secs();
        (self.on_event)(&line);
        let (minutes, seconds) = (passed / 60, passed % 60);
        found
            .journal
            .push(format!("[{minutes}:{seconds:02}] {line}"));
    }

    /// End the evidence. What it says about the end counts.
    fn seal(&self, found: &mut Exploration, mut watch: Watch<'_>) {
        let add = |found: &mut Exploration, problem: &str| {
            found.ending = Ending::Error;
            found.stopped_because += &format!("; {problem}");
        };
        let ended = watch.recorder.end(found.ending.as_end());
        let reason = "runtime.finalization_pending";
        let sealed = ended.and_then(|_| watch.recorder.finish(reason, found.ending.name()));
        let sealed = match sealed {
            Ok(sealed) => sealed,
            Err(error) => {
                add(found, &format!("the evidence can't be sealed: {error}"));
                return;
            }
        };
        let was_error = matches!(found.ending, Ending::Error | Ending::Unknown);
        found.ending = match sealed.outcome.status {
            RunStatus::Passed => Ending::Passed,
            RunStatus::Failed => Ending::Failed,
            RunStatus::Cancelled => Ending::Cancelled,
            RunStatus::Error => Ending::Error,
        };
        if found.ending == Ending::Error && !was_error && watch.has_refused {
            add(found, REFUSED);
        }
        match reports_of(self.project_dir, &sealed.outcome.run, self.signer) {
            Ok(reports) => found.reports = Some(reports),
            Err(problem) => add(found, &problem),
        }
    }

    /// Start the application, explore it and close it.
    fn go(&mut self, found: &mut Exploration, watch: &mut Watch<'_>, began: Duration) -> Ending {
        let sees = match self.model.sees(self.stop) {
            Ok(sees) => sees,
            Err(problem) => {
                found.stopped_because = format!("provider check failed: {problem}");
                return Ending::Error;
            }
        };
        if !sees {
            let line = format!(
                "model '{}' is not multimodal \u{2014} roaming on the accessibility tree only \
                 (no vision).",
                self.model.name()
            );
            self.say(found, began, line);
        }
        self.say(found, began, format!("launching target: {}", self.target));
        if let Err(error) = self.adapter.launch(self.target, self.stop) {
            found.stopped_because = format!("launch failed: {error}");
            // Some of it may run.
            let _ = self.adapter.close();
            return match error {
                AdapterError::Stopped => Ending::Cancelled,
                _ => Ending::Error,
            };
        }
        let limit = format!("roaming with budget: {}", self.limit.describe());
        self.say(found, began, limit);
        let went = watch.recorder.launched().map_err(Trouble::from);
        let went = went.and_then(|()| self.explore(found, watch, began, sees));
        let mut ending = went.unwrap_or_else(|trouble| {
            let (reason, ending) = match &trouble {
                Trouble::Adapter(AdapterError::Stopped) => (STOPPED.to_owned(), Ending::Cancelled),
                Trouble::Uncertain => (trouble.to_string(), Ending::Unknown),
                _ => (trouble.to_string(), Ending::Error),
            };
            self.say(found, began, reason.clone());
            found.stopped_because = reason;
            ending
        });
        if let Err(error) = self.adapter.close() {
            self.say(found, began, format!("cleanup failed: {error}"));
            if ending == Ending::Passed {
                found.stopped_because += &format!("; cleanup failed: {error}");
                ending = Ending::Error;
            }
        }
        // If this fails, the end of the evidence says so.
        let _ = watch.recorder.closed();
        ending
    }

    fn explore(
        &mut self,
        found: &mut Exploration,
        watch: &mut Watch<'_>,
        began: Duration,
        sees: bool,
    ) -> Result<Ending, Trouble> {
        let actor = Actor {
            model: self.model,
            scope: self.scope,
            sees: Some(sees),
        };
        let goal = self.goal();
        let mut history: Vec<String> = Vec::new();
        let (mut unseen, mut useless, mut unusable) = (0, 0, 0);
        loop {
            if self.stop.is_stopped() {
                STOPPED.clone_into(&mut found.stopped_because);
                return Ok(Ending::Cancelled);
            }
            if let Some(reason) = self.limit.reason() {
                found.stopped_because = reason;
                // The last command may have used up the time and crashed.
                let last = self.adapter.observe(false);
                let has_crashed =
                    |seen: &Observation| !seen.alive || matches!(seen.end, Some(End::Crashed(_)));
                if !last.is_ok_and(|seen| has_crashed(&seen)) {
                    return Ok(Ending::Passed);
                }
                let last = history.last().map_or("launch", String::as_str);
                let seen = watch.look(self.adapter, sees)?;
                let ending = self.look_for_crash(found, watch, began, &seen, last)?;
                return Ok(ending.unwrap_or(Ending::Passed));
            }
            // A picture for a bug is from before this look.
            watch.newer = None;
            let seen = match watch.look(self.adapter, sees) {
                Ok(seen) => Some(seen),
                Err(Trouble::Adapter(AdapterError::Stopped)) => continue,
                Err(Trouble::Adapter(error)) => {
                    if self.hangs(found, watch, began, &mut unseen, &error.to_string(), None)? {
                        return Ok(Ending::Failed);
                    }
                    None
                }
                Err(trouble) => return Err(trouble),
            };
            let Some(seen) = seen else {
                watch.pause(Duration::from_secs(1));
                continue;
            };
            let last = history.last().map_or("launch", String::as_str).to_owned();
            if let Some(ending) = self.look_for_crash(found, watch, began, &seen, &last)? {
                return Ok(ending);
            }
            self.look_for_dialogs(found, watch, began, &seen, &last)?;
            let problem = seen.error.as_deref().filter(|error| !error.is_empty());
            match problem {
                None => unseen = 0,
                Some(problem) => {
                    let picture = seen.picture.as_deref();
                    if self.hangs(found, watch, began, &mut unseen, problem, picture)? {
                        return Ok(Ending::Failed);
                    }
                }
            }

            // A picture for a finding was taken just now, and the numbers of the elements are
            // those of that look.
            let seen = match watch.newer.take() {
                Some(newer) if !newer.alive => continue,
                Some(newer) => newer,
                None => seen,
            };

            let mut abilities = actor.abilities(self.adapter, seen.address.as_deref());
            abilities
                .actions
                .retain(|ability| *ability != Ability::Done);
            abilities.notes.insert(0, REPORT_BUG.to_owned());
            let user = prompt::question(&goal, &history, &seen, &abilities);
            let pictures: Vec<Vec<u8>> = seen.picture.into_iter().filter(|_| sees).collect();
            let question = Question {
                system: SYSTEM,
                user: &user,
                pictures: &pictures,
            };
            let answer = match self.model.ask(&question, self.stop) {
                Ok(answer) => answer,
                Err(_) if self.stop.is_stopped() => continue,
                Err(problem) => {
                    found.stopped_because = format!("provider error: {problem}");
                    self.say(found, began, found.stopped_because.clone());
                    return Ok(Ending::Error);
                }
            };
            let action = match reply::action_in(&answer) {
                Ok(action) => action,
                Err(problem) => {
                    let line =
                        format!("unparseable model reply ({problem}) \u{2014} skipping turn");
                    self.say(found, began, line);
                    history.push("(model reply was not a valid action)".to_owned());
                    unusable += 1;
                    if unusable == LOST {
                        found.stopped_because =
                            format!("stopped after {LOST} answers in a row that can't be used");
                        return Ok(Ending::Error);
                    }
                    continue;
                }
            };
            unusable = 0;
            let kind = text(&action, "action");
            match kind.as_str() {
                "report_bug" => {
                    let bug = found.bug(&action);
                    if found.findings.iter().any(|known| known.title == bug.title) {
                        history.push(format!("(already reported: {})", bug.title));
                    } else {
                        history.push(format!("reported bug: {}", bug.title));
                        let picture = pictures.first().map(Vec::as_slice);
                        self.add(found, watch, began, bug, picture)?;
                    }
                }
                "done" => {
                    history.push("(model tried to stop \u{2014} roaming continues)".to_owned());
                }
                // The time was up while the model was thinking.
                _ if self.limit.reason().is_some() => {}
                _ => {
                    let done = actor.act(&action, self.adapter, watch)?;
                    useless = if matches!(done, Done::Well(_)) {
                        0
                    } else {
                        useless + 1
                    };
                    self.tried(found, &mut history, began, (&kind, action), done)?;
                }
            }
            if useless == LOST {
                found.stopped_because = format!("stopped after {LOST} consecutive action failures");
                self.say(found, began, found.stopped_because.clone());
                return Ok(Ending::Failed);
            }
            let usage = self.model.usage();
            if usage.calls.is_multiple_of(TELLS) {
                let (tokens, calls) = (usage.total_tokens(), usage.calls);
                (self.on_event)(&format!("tokens so far: {tokens} ({calls} calls)"));
            }
            watch.pause(REACTS);
        }
    }

    fn goal(&self) -> String {
        if self.explored.is_empty() {
            return GOAL.to_owned();
        }
        let last = self.explored.len().saturating_sub(SHOWN);
        let explored: Vec<String> = self.explored[last..]
            .iter()
            .map(|note| format!("- {note}"))
            .collect();
        let explored = explored.join("\n");
        format!("{GOAL}\n\nPreviously explored paths (avoid duplicating these):\n{explored}")
    }

    /// Write down what came of an action.
    fn tried(
        &mut self,
        found: &mut Exploration,
        history: &mut Vec<String>,
        began: Duration,
        (kind, action): (&str, Value),
        done: Done,
    ) -> Result<(), Trouble> {
        let number = found.actions.len() + 1;
        let why = why(&action);
        let mut tried = Tried {
            action,
            note: None,
            error: None,
            skipped: false,
        };
        let (line, next, goes_on) = match done {
            Done::Well(mut note) => {
                // What a command printed doesn't say which one it was.
                let command = tried.action["command"].as_str().map(str::trim);
                if let Some(command) = command.filter(|command| !note.contains(command)) {
                    note = format!("ran '{command}': {note}");
                }
                tried.note = Some(note.clone());
                (format!("{note}{why}"), note, Ok(()))
            }
            Done::Missed(error) => {
                tried.skipped = true;
                tried.error = Some(error.to_string());
                let line = format!("{kind} skipped: {error}");
                (line.clone(), line, Ok(()))
            }
            Done::Refused(error) | Done::Failed(error) => {
                let refused = matches!(error, AdapterError::Refused(_));
                tried.error = Some(error.to_string());
                let (line, next) = (
                    format!("action failed: {error}"),
                    format!("{kind} FAILED: {error}"),
                );
                let goes_on = match error {
                    AdapterError::Stopped => Err(AdapterError::Stopped.into()),
                    _ if refused => Ok(()),
                    _ => Err(Trouble::Uncertain),
                };
                (line, next, goes_on)
            }
        };
        found.actions.push(tried);
        history.push(next);
        self.say(found, began, format!("#{number} {line}"));
        goes_on
    }

    /// The application is gone, which ends the roam, or a command crashed. Others can still be
    /// tried after that.
    fn look_for_crash(
        &mut self,
        found: &mut Exploration,
        watch: &mut Watch<'_>,
        began: Duration,
        seen: &Observation,
        last: &str,
    ) -> Result<Option<Ending>, Trouble> {
        if seen.end == Some(End::NotFound) {
            // Nothing was started, so nothing has crashed. Only where the model may run other
            // commands is there something left to do.
            if !found.actions.is_empty() && self.scope.commands == Commands::Any {
                return Ok(None);
            }
            let problem = seen.stderr.as_deref().map(str::trim);
            let problem = problem.filter(|problem| !problem.is_empty());
            problem
                .unwrap_or("command not found")
                .clone_into(&mut found.stopped_because);
            self.say(found, began, found.stopped_because.clone());
            return Ok(Some(Ending::Error));
        }
        let after = format!("after action #{}: {last}", found.actions.len());
        if !seen.alive {
            let problem = seen.error.as_deref().unwrap_or("process exited");
            let crash = Finding {
                title: "Application crashed / exited unexpectedly".to_owned(),
                severity: "high".to_owned(),
                expected: "application keeps running during normal interaction".to_owned(),
                actual: problem.to_owned(),
                detail: after,
                ..found.finding("crash")
            };
            self.add(found, watch, began, crash, None)?;
            "target crashed".clone_into(&mut found.stopped_because);
            return Ok(Some(Ending::Failed));
        }
        let Some(End::Crashed(code)) = seen.end else {
            return Ok(None);
        };
        let title = format!("Program crashed with exit code {code}");
        if found.knows(&title) {
            return Ok(None);
        }
        let finding = Finding {
            title,
            severity: "high".to_owned(),
            expected: "the program ends by itself, also when something is wrong".to_owned(),
            actual: format!("it ended with exit code {code}, as programs do that crash"),
            detail: after,
            ..found.finding("crash")
        };
        self.add(found, watch, began, finding, seen.picture.as_deref())?;
        Ok(None)
    }

    fn look_for_dialogs(
        &mut self,
        found: &mut Exploration,
        watch: &mut Watch<'_>,
        began: Duration,
        seen: &Observation,
        last: &str,
    ) -> Result<(), Trouble> {
        for dialog in &seen.dialogs {
            if looks_like_an_error(dialog) && !found.knows(dialog) {
                let finding = Finding {
                    title: format!("Error dialog appeared: “{}”", in_one_line(dialog)),
                    expected: "no error dialogs during normal interaction".to_owned(),
                    actual: format!("dialog “{dialog}” opened"),
                    detail: format!("after: {last}"),
                    ..found.finding("dialog")
                };
                self.add(found, watch, began, finding, seen.picture.as_deref())?;
            }
        }
        Ok(())
    }

    /// The application couldn't be seen. Returns whether that is the end.
    fn hangs(
        &mut self,
        found: &mut Exploration,
        watch: &mut Watch<'_>,
        began: Duration,
        unseen: &mut u32,
        problem: &str,
        picture: Option<&[u8]>,
    ) -> Result<bool, Trouble> {
        *unseen += 1;
        if *unseen == HANGS && !found.knows("unresponsive") {
            let finding = Finding {
                title: "Application appears unresponsive".to_owned(),
                severity: "high".to_owned(),
                expected: "UI stays observable".to_owned(),
                actual: problem.to_owned(),
                detail: format!(
                    "{HANGS} consecutive observation failures at action #{}",
                    found.actions.len()
                ),
                ..found.finding("hang")
            };
            self.add(found, watch, began, finding, picture)?;
        }
        if *unseen < GONE {
            return Ok(false);
        }
        found.stopped_because = "application unresponsive \u{2014} stopping".to_owned();
        self.say(found, began, found.stopped_because.clone());
        Ok(true)
    }

    fn add(
        &mut self,
        found: &mut Exploration,
        watch: &mut Watch<'_>,
        began: Duration,
        finding: Finding,
        picture: Option<&[u8]>,
    ) -> Result<(), Trouble> {
        let line = format!("FINDING [{}] {}", finding.severity, finding.title);
        self.say(found, began, line);
        let id = watch.recorder.finding(finding.source, &finding.severity)?;
        if let Some(follower) = &mut watch.follower {
            follower.finds(&id, &finding);
        }
        found.findings.push(finding);
        // The model may see no pictures, but a person does.
        let more = match picture {
            Some(_) => None,
            None => {
                watch.newer = self.adapter.observe(true).ok();
                watch.newer.as_ref().and_then(|seen| seen.picture.clone())
            }
        };
        watch.keep(picture.or(more.as_deref()), Shows::Finding(&id))
    }
}

/// A part of an answer as a text. Nothing is an empty one.
fn text(answer: &Value, name: &str) -> String {
    let value = answer.get(name).filter(|value| !value.is_null());
    value.map_or_else(String::new, |value| yaml::Value::from(value).to_text())
}

fn in_one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn looks_like_an_error(title: &str) -> bool {
    let title = title.to_lowercase();
    let words = ["error", "exception", "crash", "fail", "warning", "problem"];
    words.iter().any(|word| title.contains(word))
}

impl Exploration {
    /// How many actions were carried out.
    #[must_use]
    pub fn done(&self) -> usize {
        let actions = self.actions.iter();
        actions.filter(|tried| tried.error.is_none()).count()
    }

    /// How many couldn't reach what they name.
    #[must_use]
    pub fn skipped(&self) -> usize {
        self.actions.iter().filter(|tried| tried.skipped).count()
    }

    /// 0 if it ended as planned and nothing looks wrong, and 1 otherwise.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        u8::from(self.ending != Ending::Passed || !self.findings.is_empty())
    }

    /// An empty finding of now.
    fn finding(&self, source: &'static str) -> Finding {
        Finding {
            title: String::new(),
            severity: "medium".to_owned(),
            expected: String::new(),
            actual: String::new(),
            detail: String::new(),
            at_action: self.actions.len(),
            screenshot: None,
            source,
        }
    }

    /// What the model takes for a bug.
    fn bug(&self, answer: &Value) -> Finding {
        let or = |name: &str, other: &str| {
            let text = in_one_line(&text(answer, name));
            if text.is_empty() {
                other.to_owned()
            } else {
                text
            }
        };
        let severity = or("severity", "medium").to_lowercase();
        let is_known = ["low", "medium", "high", "critical"].contains(&severity.as_str());
        Finding {
            title: or("title", "Untitled finding"),
            severity: if is_known {
                severity
            } else {
                "medium".to_owned()
            },
            expected: text(answer, "expected"),
            actual: text(answer, "actual"),
            detail: text(answer, "why"),
            ..self.finding("model")
        }
    }

    /// Whether a finding says that already.
    fn knows(&self, what: &str) -> bool {
        let what = what.to_lowercase();
        self.findings.iter().any(|finding| {
            finding.title.to_lowercase().contains(&what)
                || finding.actual.to_lowercase().contains(&what)
        })
    }

    /// The result as it is saved. The Python version reads and writes the same.
    #[must_use]
    pub fn document(&self) -> Value {
        json!({
            "ates_run_id": self.run.as_ref().map(RunId::as_str),
            "execution_status": self.ending,
            "adapter": self.adapter,
            "target": self.target,
            "provider": self.provider,
            "started_at": self.started_at,
            "duration_s": self.duration_s,
            "actions": self.actions,
            "findings": self.findings,
            "tokens": {
                "prompt_tokens": self.usage.prompt_tokens,
                "completion_tokens": self.usage.completion_tokens,
                "total_tokens": self.usage.total_tokens(),
                "calls": self.usage.calls,
            },
            "stopped_reason": self.stopped_because,
        })
    }

    /// Save the result, with a report to read. With `drafts`, every finding gets a draft of a
    /// test that somebody can complete. The answer is the folder.
    ///
    /// # Errors
    /// The project can't be written to.
    pub fn save(&self, project_dir: &Path, drafts: bool) -> io::Result<PathBuf> {
        let roams = paths::own_folder(project_dir, &[".argus", "roam"])?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a date is far from the limits"
        )]
        let stamp = jiff::Timestamp::from_second(self.started_at as i64);
        let stamp = stamp.map_err(io::Error::other)?.strftime("%Y%m%d-%H%M%S");
        let unique = RunId::random().map_err(io::Error::other)?;
        let unique = &unique.as_str()[4..12];
        let folder = roams.join(format!("{stamp}-{unique}"));
        fs::create_dir(&folder)?;
        if drafts {
            for (number, finding) in self.findings.iter().enumerate() {
                let (name, draft) = self.draft(number + 1, finding);
                write_new(&folder.join(name), &draft)?;
            }
        }
        write_new(&folder.join("report.md"), &self.report())?;
        // This one comes last, because it says that the others are there.
        let text = serde_json::to_string_pretty(&self.document())?;
        write_new(&folder.join("session.json"), &text)?;
        Ok(folder)
    }

    /// A test for a finding, as far as it can be known. What a person has to add stands in
    /// square brackets, and a test with that isn't run.
    fn draft(&self, number: usize, finding: &Finding) -> (String, String) {
        let name = slug(&finding.title, 40).unwrap_or_else(|| format!("finding-{number}"));
        // A test says `desktop-gui` on every system.
        let adapter = if self.adapter == "linux-gui" {
            "desktop-gui"
        } else {
            self.adapter
        };
        // JSON is YAML too, and it can hold every text.
        let quoted = |text: &str| Value::from(text).to_string();
        let mut lines = vec![
            format!(
                "name: {}",
                quoted(&format!("Regression: {}", finding.title))
            ),
            "target:".to_owned(),
            format!("  adapter: {adapter}"),
            format!("  launch: {}", quoted(&self.target)),
            "steps:".to_owned(),
        ];
        let before = finding.at_action.min(self.actions.len());
        let before = self.actions[..before].iter();
        let before: Vec<&str> = before.filter_map(|tried| tried.note.as_deref()).collect();
        let last = before.len().saturating_sub(10);
        if !before.is_empty() {
            lines.push("  # Before this was found, Argus did:".to_owned());
            let notes = before[last..].iter();
            lines.extend(notes.map(|note| format!("  #   {}", in_one_line(note))));
        }
        lines.push(r#"  - "[TODO: describe the steps that reproduce this finding]""#.to_owned());
        if !["cli", "browser"].contains(&adapter) {
            lines.push("  - assert: {process_running: true}".to_owned());
        }
        let check = if adapter == "cli" {
            "stdout_contains"
        } else {
            "text_visible"
        };
        lines.push(format!(
            r#"  - assert: {{{check}: "[EXPECTED result after the fix]"}}"#
        ));
        lines.push(String::new());
        let name = format!("regression-{number:02}-{name}.test.yaml");
        (name, lines.join("\n"))
    }

    fn report(&self) -> String {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a date is far from the limits"
        )]
        let started = jiff::Timestamp::from_second(self.started_at as i64);
        let started = started.map_or_else(
            |_| String::new(),
            |time| time.strftime("%Y-%m-%d %H:%M:%S UTC").to_string(),
        );
        let mut lines = vec![
            "# Argus free-roam report".to_owned(),
            String::new(),
            format!("- **Target:** `{}`", self.target),
            format!("- **Provider:** `{}`", self.provider),
            format!("- **Started:** {started}"),
            format!("- **Duration:** {:.0}s", self.duration_s),
            format!("- **Actions taken:** {}", self.done()),
            format!("- **Skipped requests:** {}", self.skipped()),
            format!("- **Findings:** {}", self.findings.len()),
            format!(
                "- **Tokens used:** {} ({} LLM calls)",
                self.usage.total_tokens(),
                self.usage.calls
            ),
            format!("- **Stopped because:** {}", self.stopped_because),
            String::new(),
            "## Findings".to_owned(),
            String::new(),
        ];
        if self.findings.is_empty() {
            let text = "No bugs detected in this session. That doesn't show that everything works.";
            lines.extend([text.to_owned(), String::new()]);
        }
        for (index, finding) in self.findings.iter().enumerate() {
            let or_none = |text: &str| {
                if text.is_empty() {
                    "\u{2014}".to_owned()
                } else {
                    in_one_line(text)
                }
            };
            lines.extend([
                format!("### {}. {}", index + 1, finding.title),
                String::new(),
                format!("- **Severity:** {}", finding.severity),
                format!("- **Detected by:** {}", finding.source),
                format!("- **At action #:** {}", finding.at_action),
                format!("- **Expected:** {}", or_none(&finding.expected)),
                format!("- **Actual:** {}", or_none(&finding.actual)),
            ]);
            if !finding.detail.is_empty() {
                lines.push(format!("- **Detail:** {}", in_one_line(&finding.detail)));
            }
            lines.push(String::new());
        }
        lines.extend(["## Session journal", "", "```"].map(str::to_owned));
        let journal = self.journal.iter();
        // Nothing in it can end the block.
        lines.extend(journal.map(|line| in_one_line(line).replace("```", "'''")));
        lines.extend(["```".to_owned(), String::new()]);
        lines.join("\n")
    }

    /// Remember what was done here, so that the next roam does something else.
    ///
    /// # Errors
    /// The project can't be written to.
    pub fn remember(&self, project_dir: &Path) -> io::Result<()> {
        if self.done() == 0 {
            return Ok(());
        }
        let mut known = explored(project_dir, &self.target);
        for note in self.actions.iter().filter_map(|tried| tried.note.as_ref()) {
            if !known.contains(note) {
                known.push(note.clone());
            }
        }
        let first = known.len().saturating_sub(KEPT);
        let text = json!({"target": self.target, "explored": known[first..]});
        let text = serde_json::to_string_pretty(&text)?;
        let folder = paths::own_folder(project_dir, &[".argus", "roam", "memory"])?;
        let mut file = tempfile::NamedTempFile::new_in(&folder)?;
        file.write_all(text.as_bytes())?;
        file.persist(memory_of(&folder, &self.target))?;
        Ok(())
    }
}

/// What earlier roams did with this target.
#[must_use]
pub fn explored(project_dir: &Path, target: &str) -> Vec<String> {
    let read = || {
        let folder = project_dir.join(".argus/roam/memory");
        paths::refuse_link(&folder).ok()?;
        let mut options = OpenOptions::new();
        let path = memory_of(&folder, target);
        let file = paths::open_own_file(&path, options.read(true)).ok()?;
        let known: Value = serde_json::from_str(&io::read_to_string(file).ok()?).ok()?;
        let notes = known["explored"].as_array()?.iter();
        Some(notes.filter_map(Value::as_str).map(in_one_line).collect())
    };
    // Without it, this roam only does some things again.
    read().unwrap_or_default()
}

/// The file for what is known about a target. The Python version gives `/a/b` and `/a-b` the
/// same one. Whoever comes second gets another name here.
fn memory_of(folder: &Path, target: &str) -> PathBuf {
    let name = slug(target, 60).unwrap_or_else(|| "target".to_owned());
    let usual = folder.join(format!("{name}.memory.json"));
    let about = || {
        let mut options = OpenOptions::new();
        let file = paths::open_own_file(&usual, options.read(true)).ok()?;
        let known: Value = serde_json::from_str(&io::read_to_string(file).ok()?).ok()?;
        Some(known["target"].as_str()?.to_owned())
    };
    if about().is_none_or(|other| other == target) {
        return usual;
    }
    folder.join(format!(
        "{name}-{}.memory.json",
        paths::short_digest(target)
    ))
}

/// The letters and digits of a text, for the name of a file. `None` if it has none.
fn slug(text: &str, longest: usize) -> Option<String> {
    let text = text.to_lowercase();
    let words = text.split(|ch: char| !ch.is_ascii_lowercase() && !ch.is_ascii_digit());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let slug: String = words.join("-").chars().take(longest).collect();
    (!slug.is_empty()).then_some(slug)
}

fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    let mut file = options.write(true).create_new(true).open(path)?;
    file.write_all(text.as_bytes())
}
