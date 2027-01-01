//! One run of one test.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fmt, iter};

use argus_adapters::Adapter;
use argus_ates::{About, AttemptEnd, Recorder, RunId, RunStatus, SigningKey};
use argus_core::actions::{Commands, Scope};
use argus_core::history;
use argus_core::spec::{Step, TestSpec, unusable_checks};
use argus_core::stop::Stop;
use argus_core::tokens::Usage;
use argus_core::verdicts::{self, Counts, Policy, Verdict};

use crate::clock::Clock;
use crate::follow::{Begun, Ended, Follower};
use crate::model::Model;
use crate::recording::{Replay, Taken, Tape};
use crate::result::{HEALED, RunResult, Status, StepResult};
use crate::step::{self, Actor, Limit, Trouble, Watch};

/// Where the application of a run lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    /// Such as `local` or `capsule`.
    pub kind: String,
    /// Nothing outside of it can be touched.
    pub isolated: bool,
    /// Which computer it is.
    pub location: String,
}

/// Everything that a run needs.
pub struct Run<'a> {
    /// The test.
    pub test: &'a TestSpec,
    /// Folder of the project. The evidence goes there.
    pub project_dir: &'a Path,
    /// What starts the application and uses it.
    pub adapter: &'a mut dyn Adapter,
    /// Where the application lives.
    pub environment: Environment,
    /// Who carries out the sentences.
    pub model: &'a dyn Model,
    /// What the model may do.
    pub scope: &'a Scope,
    /// What unproven steps mean, if the project chose that.
    pub policy: Option<Policy>,
    /// What is done with the recordings of earlier runs.
    pub replay: Replay,
    /// Ends the run.
    pub stop: &'a Stop,
    /// Ends it too, when it has cost enough.
    pub limit: &'a dyn Limit,
    /// The time.
    pub clock: &'a dyn Clock,
    /// Signs the run, if there is such a key.
    pub signer: Option<&'a SigningKey>,
    /// Follows the run from elsewhere.
    pub follower: Option<&'a mut dyn Follower>,
    /// Hears of every line that has ended.
    pub on_step: &'a mut dyn FnMut(&StepResult),
    /// Hears of everything else that somebody should know.
    pub on_warning: &'a mut dyn FnMut(&str),
}

impl fmt::Debug for Run<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Run")
            .field("test", &self.test.name)
            .finish_non_exhaustive()
    }
}

/// What the steps left behind.
#[derive(Default)]
struct Course {
    failed: bool,
    /// A step has already closed the application.
    closed: bool,
    /// Something went wrong outside of a step.
    error: bool,
    /// Why a run that didn't fail still doesn't pass.
    unproven: Option<String>,
}

/// Where the evidence of a run is.
pub(crate) fn folder_of(project_dir: &Path, run: &RunId) -> PathBuf {
    project_dir.join(".argus/runs").join(run.folder_name())
}

/// Write the reports of a run that has ended, and sign it if there is a key. The answer is the
/// folder of the reports.
pub(crate) fn reports_of(
    project_dir: &Path,
    run: &RunId,
    signer: Option<&SigningKey>,
) -> Result<PathBuf, String> {
    let folder = folder_of(project_dir, run);
    let reports = argus_ates::complete(&folder)
        .map_err(|error| format!("the reports can't be written: {error}"))?;
    if let Some(signer) = signer {
        argus_ates::sign(&folder, signer)
            .map_err(|error| format!("the run can't be signed: {error}"))?;
    }
    Ok(reports)
}

/// Why the evidence of a run says `error` though nothing went wrong.
pub(crate) const REFUSED: &str = "the model wanted something that was refused, and the evidence \
                                  counts a run with such an action as an error";

impl<'a> Run<'a> {
    /// Run the test. Whatever goes wrong is part of the result.
    pub fn start(mut self) -> RunResult {
        let policy = self.policy;
        let mut result = RunResult {
            test_name: self.test.name.clone(),
            test_file: self.test.file_name(),
            adapter: self.test.adapter.clone(),
            provider: format!("{}:{}", self.model.service(), self.model.name()),
            environment: self.environment.clone(),
            status: Status::Error,
            started_at: self.clock.date(),
            duration_s: 0.0,
            steps: Vec::new(),
            usage: Usage::default(),
            error: None,
            out_of_scope: false,
            policy: policy.unwrap_or_else(|| Policy::unless_chosen(argus_core::PREVIEW_VERSION)),
            policy_is_chosen: policy.is_some(),
            run: None,
            finalization: None,
            reports: None,
            recordings: None,
            number: None,
        };
        // Without a place in the history, nobody would find the result later.
        match history::reserve(self.project_dir, None) {
            Ok(number) => result.number = Some(number),
            Err(error) => {
                let message = "Could not reserve this run's place in run history";
                result.add_error(&format!("{message} ({error}); the test was not run."));
                return result;
            }
        }
        // A check that can't tell right from wrong would only look like proof.
        let unusable = unusable_checks(&self.test.steps, self.adapter.name());
        if !unusable.is_empty() {
            let unusable = unusable.join("; ");
            result.add_error(&format!(
                "this test has a check that can't work: {unusable}"
            ));
            return result;
        }
        let (began, used) = (self.clock.now(), self.model.usage());
        self.record(&mut result);
        result.duration_s = (self.clock.now() - began).as_secs_f64();
        result.usage = self.model.usage().since(used);
        result
    }

    /// Run it with evidence.
    fn record(&mut self, result: &mut RunResult) {
        let about = About {
            argus: argus_core::EVIDENCE_VERSION,
            provider: self.model.service(),
            model: self.model.name(),
            adapter: self.adapter.name(),
            environment: &self.environment.kind,
            isolated: self.environment.isolated,
            any_command: self.scope.commands == Commands::Any,
            policy: self.policy,
        };
        let recorder = match Recorder::of_test(self.project_dir, self.test, &about) {
            Ok(recorder) => recorder,
            Err(error) => {
                result.add_error(&format!("the run can't be recorded: {error}"));
                return;
            }
        };
        result.run = Some(recorder.run().clone());
        let mut follower = self.follower.take();
        if let Some(follower) = &mut follower {
            let run = recorder.run();
            follower.begins(&Begun {
                run,
                folder: &folder_of(self.project_dir, run),
                kind: "scripted",
                name: &self.test.file_name(),
                adapter: self.adapter.name(),
                target: &self.test.launch,
                steps: self.test.steps.iter().map(ToString::to_string).collect(),
            });
        }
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
        let adapter = self.adapter.name();
        let (mut tape, warning) = Tape::open(self.project_dir, self.test, adapter, self.replay);
        watch.warnings.extend(warning);
        let reason = self.go(result, &mut watch, &mut tape);
        match tape.save(self.project_dir, self.test, &result.steps) {
            Ok(recordings) => result.recordings = recordings,
            Err(error) => {
                let warning = format!("the steps of this run can't be recorded: {error}");
                watch.warnings.push(warning);
            }
        }
        self.tell(&mut watch);
        result.out_of_scope = watch.is_out_of_scope;
        let follower = watch.follower.take();
        match watch.recorder.finish(reason, result.status.name()) {
            Ok(sealed) => {
                let is_error = sealed.outcome.status == RunStatus::Error;
                if is_error && result.status != Status::Error && watch.has_refused {
                    result.add_error(REFUSED);
                }
                result.status = match sealed.outcome.status {
                    RunStatus::Passed => Status::Pass,
                    RunStatus::Error => Status::Error,
                    _ => Status::Fail,
                };
                result.finalization = Some(sealed.outcome.id);
                self.write_reports(result, &sealed.outcome.run);
            }
            Err(error) => {
                result.status = Status::Error;
                result.add_error(&format!("the evidence can't be sealed: {error}"));
            }
        }
        if let Some(follower) = follower {
            follower.ends(&Ended {
                status: result.status.name(),
                error: result.error.as_deref(),
                steps: &result.steps,
            });
        }
    }

    /// Write the reports and the signature. Somebody may count on them, such as a build server
    /// on `junit.xml`, so without them the run is an error, as in the Python version. Its evidence stays.
    fn write_reports(&self, result: &mut RunResult, run: &RunId) {
        match reports_of(self.project_dir, run, self.signer) {
            Ok(reports) => result.reports = Some(reports),
            Err(problem) => {
                result.status = Status::Error;
                result.add_error(&problem);
            }
        }
    }

    /// Everything from the first question to the end of the application. The answer is a
    /// word for the evidence.
    fn go(
        &mut self,
        result: &mut RunResult,
        watch: &mut Watch<'a>,
        tape: &mut Tape,
    ) -> &'static str {
        if !self.test.staging.is_empty() || !self.test.collect.is_empty() {
            result.add_error("This test copies files into or out of a Capsule, and it has none.");
            return "runtime.transfer_prepare_failed";
        }
        let mut actor = Actor {
            model: self.model,
            scope: self.scope,
            sees: None,
        };
        // A model that can't be asked should stop a run before it changes anything.
        if tape.needs_model(self.test)
            && let Err(problem) = actor.meet_model(watch)
        {
            result.add_error(&problem);
            return "runtime.provider_check_failed";
        }
        self.tell(watch);
        if let Err(error) = self.adapter.launch(&self.test.launch, self.stop) {
            result.add_error(&format!("launch failed: {error}"));
            // Some of it may run.
            let _ = self.adapter.close();
            return "runtime.target_launch_failed";
        }
        let mut course = Course::default();
        let went = watch.recorder.launched().map_err(Trouble::from);
        let went = went.and_then(|()| self.steps(&mut actor, result, watch, tape, &mut course));
        if let Err(trouble) = went {
            course.failed = true;
            course.error = true;
            result.add_error(&format!("execution failed: {trouble}"));
            if watch.recorder.is_in_a_step() {
                // If this fails too, the end of the run says so.
                let _ = watch.recorder.end(AttemptEnd::Error);
            }
        }
        self.judge(result, &mut course);
        if let Err(error) = self.adapter.close()
            && !course.failed
        {
            course.failed = true;
            course.error = true;
            result.add_error(&format!("cleanup failed: {error}"));
        }
        if !course.closed {
            // As above.
            let _ = watch.recorder.closed();
        }
        if let Some(unproven) = course.unproven {
            let rest = result.error.take().map(|error| format!("; {error}"));
            result.error = Some(unproven + &rest.unwrap_or_default());
            course.error = true;
        }
        let has_error = |step: &StepResult| step.status == Status::Error;
        result.status = if course.error || result.steps.iter().any(has_error) {
            Status::Error
        } else if course.failed {
            Status::Fail
        } else {
            Status::Pass
        };
        "runtime.finalization_pending"
    }

    fn steps(
        &mut self,
        actor: &mut Actor<'_>,
        result: &mut RunResult,
        watch: &mut Watch<'a>,
        tape: &mut Tape,
        course: &mut Course,
    ) -> Result<(), Trouble> {
        let mut is_told = false;
        let steps = &self.test.steps;
        let lines = steps.iter().map(ToString::to_string);
        let given: Vec<String> = iter::once(self.test.launch.clone()).chain(lines).collect();
        let given = given.join("\n");
        for (index, step) in steps.iter().enumerate() {
            let began = self.clock.now();
            let is_teardown = step.kind() == "teardown";
            let skip =
                |why: &str| StepResult::new(index, step.kind(), step.to_string()).skipped(why);
            if course.failed && !self.test.continue_on_failure && !is_teardown {
                let why = "skipped after failure (continue_on_failure: false)";
                self.add(result, skip(why));
                continue;
            }
            // What came of a check is known if it has decided about the step before it.
            let is_decided = watch.decided.contains_key(&index) && !watch.stop.is_stopped();
            let over = watch.is_over().filter(|_| !is_decided);
            if let Some(reason) = over.as_ref().filter(|_| !is_teardown) {
                self.add(result, skip(&format!("skipped: {reason}")));
                (course.failed, is_told) = (true, true);
                continue;
            }
            let mut ended = match step {
                Step::Check(check) => step::check(check, index, self.adapter, watch)?,
                Step::Sentence { text, .. } if step.needs_model() => {
                    let checks = verdicts::checks_after(steps, index);
                    let checks = steps[checks].iter().filter_map(|step| match step {
                        Step::Check(check) => Some(check),
                        Step::Sentence { .. } => None,
                    });
                    let sentence = step::Sentence {
                        text,
                        kind: step.kind(),
                        index,
                        retries: self.test.retries,
                        recorded: tape.actions(index, step),
                        replay: self.replay,
                        checks: checks.collect(),
                        given: given.clone(),
                    };
                    let ended = step::sentence(&sentence, actor, self.adapter, watch)?;
                    if ended.status == Status::Pass && !ended.is_replayed() {
                        tape.learns(index, std::mem::take(&mut watch.taken));
                    }
                    self.tell(watch);
                    ended
                }
                Step::Sentence { .. } => {
                    watch.recorder.begin(index)?;
                    self.judge(result, course);
                    self.adapter.close()?;
                    watch.recorder.closed()?;
                    course.closed = true;
                    watch.recorder.end(AttemptEnd::Passed)?;
                    let mut closed = StepResult::new(index, "teardown", "close target".to_owned());
                    closed.status = Status::Pass;
                    closed
                }
            };
            if let Some(reason) = over.filter(|_| !is_told) {
                is_told = true;
                course.failed = true;
                let why = format!("run budget exhausted before teardown: {reason}");
                let note = ended.note.take().filter(|note| !note.is_empty());
                ended.note =
                    Some(note.map_or_else(|| why.clone(), |note| format!("{note}; {why}")));
            }
            ended.duration_s = (self.clock.now() - began).as_secs_f64();
            course.failed |= matches!(ended.status, Status::Fail | Status::Error);
            self.add(result, ended);
        }
        Ok(())
    }

    fn tell(&mut self, watch: &mut Watch<'_>) {
        for warning in watch.warnings.drain(..) {
            (self.on_warning)(&warning);
        }
    }

    fn add(&mut self, result: &mut RunResult, step: StepResult) {
        (self.on_step)(&step);
        result.steps.push(step);
    }

    /// Work out how far each sentence was confirmed, and what that means for the run.
    fn judge(&self, result: &mut RunResult, course: &mut Course) {
        let outcomes: Vec<_> = result.steps.iter().map(|step| step.status.into()).collect();
        let verdicts = verdicts::classify(&self.test.steps, &outcomes, self.adapter.name());
        for (step, verdict) in result.steps.iter_mut().zip(verdicts) {
            step.verdict = verdict;
            step.was_true &= verdict == Some(Verdict::Proven);
            if verdict == Some(Verdict::Proven) && step.unfit.is_some() {
                step.replay = Some(HEALED);
            }
        }
        course.unproven = None;
        if !course.failed && result.policy == Policy::Strict {
            let note = result.verdicts().and_then(Counts::unproven_note);
            course.unproven = note.map(|note| format!("unproven: {note}"));
        }
    }
}

impl From<Status> for verdicts::Outcome {
    fn from(status: Status) -> Self {
        match status {
            Status::Pass => Self::Pass,
            Status::Fail => Self::Fail,
            Status::Error => Self::Error,
            Status::Skipped => Self::Skipped,
        }
    }
}
