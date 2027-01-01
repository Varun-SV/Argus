//! Checks, which Argus evaluates itself.
//!
//! A check waits: it is evaluated again and again until it holds or its time is up.

mod conditions;

use std::path::Path;
use std::time::Duration;

use argus_adapters::{Adapter, Observation};
use argus_core::python::{repr_str, strip};
use argus_core::spec::{Assertion, Check, Condition};
use argus_core::yaml::Value;

use crate::step::{Trouble, Watch};
use conditions::Place;

/// Pauses between the first looks. Most applications are nearly ready.
const PAUSES: [Duration; 4] = [
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(300),
    Duration::from_millis(500),
];
/// Whoever waits long looks less often, because every look goes into the evidence. This is
/// the share of the time so far.
const SHARE: f64 = 0.05;
const LONGEST_PAUSE: Duration = Duration::from_secs(2);

/// What isn't there has to stay away for so long. Otherwise a message that comes a moment
/// later would be missed.
const SETTLES: Duration = Duration::from_millis(500);

/// What a look says about a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Holds,
    Fails,
    /// Argus doesn't see enough to say so.
    CannotTell,
}

impl From<bool> for Answer {
    fn from(holds: bool) -> Self {
        if holds { Self::Holds } else { Self::Fails }
    }
}

/// What came of a check.
#[derive(Debug)]
pub(crate) struct Outcome {
    pub(crate) answer: Answer,
    /// What was there.
    pub(crate) actual: String,
    /// What it looked like then.
    pub(crate) picture: Option<Vec<u8>>,
    pub(crate) waited: Duration,
    /// Why nobody waited until its time was up.
    pub(crate) interrupted: Option<String>,
}

/// Look until the check holds, its time is up, or nothing can change any more.
///
/// The first and the last look take a picture. After the first one, a look counts only while
/// the run may go on. Otherwise a run that was stopped could pass because something came true
/// a moment later.
///
/// What a check says isn't there has to stay away for a moment (CHK-01). If it was there at
/// first, Argus waits until it is gone. If it wasn't, it must not come. A check that looks
/// only once has no time for that.
pub(crate) fn wait_for(
    check: &Check,
    adapter: &mut dyn Adapter,
    watch: &mut Watch<'_>,
) -> Result<Outcome, Trouble> {
    let limit = Duration::from_secs_f64(check.limit_s());
    let question = Question::new(check, adapter.name(), watch.project);
    let settles = question.must_last() && !limit.is_zero();
    let began = watch.clock.now();
    let mut before: Option<Observation> = None;
    let mut holds_since: Option<Duration> = None;
    let mut held_at_first = false;
    let mut looks = 0;
    loop {
        let is_first = before.is_none();
        let mut interrupted = watch.is_over().filter(|_| !is_first);
        let is_late = watch.clock.now() - began >= limit;
        // Whatever comes now may be gone at the next look.
        let with_picture = is_first || is_late || interrupted.is_some() || holds_since.is_some();
        let mut seen = watch.look(adapter, with_picture)?;
        let (mut answer, mut actual) = question.answer(&seen);
        let waited = watch.clock.now() - began;
        if !is_first && interrupted.is_none() {
            // The time may have run out during the look.
            interrupted = watch.is_over();
            if interrupted.is_some()
                && !with_picture
                && let Ok(last) = watch.look(adapter, true)
            {
                actual = question.answer(&last).1;
                seen = last;
            }
        }
        held_at_first |= is_first && answer == Answer::Holds;
        let stays = before.as_ref().is_some_and(|old| stays(old, &seen));
        let is_settled = if answer == Answer::Holds {
            let since = *holds_since.get_or_insert(waited);
            !settles || stays || waited - since >= SETTLES
        } else {
            holds_since = None;
            let came = settles && held_at_first && question.is_absence();
            is_late || came || (stays && !question.is_about_files())
        };
        if interrupted.is_some() || is_settled {
            if interrupted.is_some() && answer == Answer::Holds {
                answer = Answer::Fails;
            }
            return Ok(Outcome {
                answer,
                actual,
                picture: seen.picture,
                waited,
                interrupted,
            });
        }
        before = Some(seen);
        let pause = pause_after(looks, waited);
        looks += 1;
        let until = holds_since.map_or(limit, |since| since + SETTLES);
        watch.pause(pause.min(until.saturating_sub(waited)));
    }
}

/// How long to wait for the next look.
pub(crate) fn pause_after(looks: usize, waited: Duration) -> Duration {
    let pause = PAUSES[looks.min(PAUSES.len() - 1)];
    pause.max(waited.mul_f64(SHARE)).min(LONGEST_PAUSE)
}

/// Whether all of these checks hold on a look that is there already. If there are none, nothing
/// does.
pub(crate) fn hold_on(
    checks: &[&Check],
    seen: &Observation,
    adapter: &str,
    project: &Path,
) -> bool {
    let holds =
        |check: &&Check| Question::new(check, adapter, project).answer(seen).0 == Answer::Holds;
    !checks.is_empty() && checks.iter().all(holds)
}

/// Wait until each of these checks holds once. The text says which one doesn't.
///
/// This is no result of a check. It only tells whether what was done so far was enough.
pub(crate) fn come_true(
    checks: &[&Check],
    adapter: &mut dyn Adapter,
    watch: &mut Watch<'_>,
) -> Result<Result<(), String>, Trouble> {
    for check in checks {
        let question = Question::new(check, adapter.name(), watch.project);
        let limit = Duration::from_secs_f64(check.limit_s());
        let began = watch.clock.now();
        let mut looks = 0;
        loop {
            let (answer, actual) = question.answer(&watch.look(adapter, false)?);
            let waited = watch.clock.now() - began;
            if answer == Answer::Holds {
                break;
            }
            if waited >= limit || watch.is_over().is_some() {
                return Ok(Err(format!("{check}: {actual}")));
            }
            watch.pause(pause_after(looks, waited).min(limit - waited));
            looks += 1;
        }
    }
    Ok(Ok(()))
}

/// A command that has ended and printed nothing new stays as it is.
fn stays(before: &Observation, now: &Observation) -> bool {
    now.exit_code.is_some()
        && (before.exit_code, &before.stdout, &before.stderr)
            == (now.exit_code, &now.stdout, &now.stderr)
}

/// A check, ready to be asked.
struct Question<'a> {
    check: &'a Check,
    adapter: &'a str,
    project: &'a Path,
    /// For the newer kinds.
    condition: Result<Option<Condition>, String>,
}

impl<'a> Question<'a> {
    fn new(check: &'a Check, adapter: &'a str, project: &'a Path) -> Self {
        Self {
            check,
            adapter,
            project,
            condition: check.condition(),
        }
    }

    fn is(&self, what: impl Fn(&Condition) -> bool) -> bool {
        self.condition
            .as_ref()
            .is_ok_and(|condition| condition.as_ref().is_some_and(what))
    }

    fn must_last(&self) -> bool {
        self.is(Condition::must_last)
    }

    fn is_absence(&self) -> bool {
        self.is(Condition::is_absence)
    }

    /// Files can change when the command that prints has long ended.
    fn is_about_files(&self) -> bool {
        self.is(|condition| matches!(condition, Condition::File(..)))
    }

    /// Whether the check holds, and what is there.
    fn answer(&self, seen: &Observation) -> (Answer, String) {
        match &self.condition {
            Ok(None) => {
                let (holds, actual) = evaluate(self.check, seen, self.adapter);
                (holds.into(), actual)
            }
            Ok(Some(condition)) => {
                let place = Place {
                    seen,
                    assertion: self.check.assertion,
                    is_cli: self.adapter == "cli",
                    project: self.project,
                };
                conditions::evaluate(condition, &place)
            }
            // Such a check is refused before the start.
            Err(reason) => (Answer::CannotTell, reason.clone()),
        }
    }
}

/// Whether a check of an older kind holds, and what is there.
fn evaluate(check: &Check, seen: &Observation, adapter: &str) -> (bool, String) {
    let text = check.expected.to_text().to_lowercase();
    let has = |place: &Option<String>| {
        let place = place.as_deref().unwrap_or_default();
        place.to_lowercase().contains(&text)
    };
    let printed = |name: &str, output: &Option<String>, dropped: u64| {
        let output = strip(output.as_deref().unwrap_or_default());
        let begin: String = output.chars().take(120).collect();
        let missing = match dropped {
            0 => String::new(),
            bytes => format!(" (the program printed {bytes} bytes more than Argus keeps)"),
        };
        format!("{name}: {}{missing}", repr_str(&begin))
    };
    if adapter == "cli" {
        let reads_output = matches!(
            check.assertion,
            Assertion::TextVisible | Assertion::StdoutContains | Assertion::StderrContains
        );
        // Otherwise the message of Argus would count as the text of the program.
        if !seen.alive && reads_output {
            let problem = seen.error.as_deref().or(seen.stderr.as_deref());
            let problem = strip(problem.unwrap_or_default());
            let begin: String = problem.chars().take(120).collect();
            return (false, format!("the command did not finish: {begin}"));
        }
        // The title repeats the command, so it isn't what the program said.
        if check.assertion == Assertion::TextVisible {
            return if has(&seen.stdout) || has(&seen.stderr) {
                (true, "text found".to_owned())
            } else {
                (false, "text not found in the program output".to_owned())
            };
        }
    }
    match check.assertion {
        Assertion::TextVisible => {
            if seen.has_text(&check.expected.to_text()) {
                (true, "text found".to_owned())
            } else {
                let problem = format!("text not found in window \"{}\"", seen.title);
                (false, problem)
            }
        }
        Assertion::WindowTitleContains => (
            seen.title.to_lowercase().contains(&text),
            format!("window title is \"{}\"", seen.title),
        ),
        Assertion::PageTitleContains => (
            seen.title.to_lowercase().contains(&text),
            format!("page title: \"{}\"", seen.title),
        ),
        Assertion::ElementExists => {
            let part = |name: &str| match &check.expected {
                Value::Map(wanted) => {
                    let part = wanted.get(name).filter(|part| part.is_truthy());
                    part.map(Value::to_text).unwrap_or_default().to_lowercase()
                }
                wanted if name == "name" && wanted.is_truthy() => wanted.to_text().to_lowercase(),
                _ => String::new(),
            };
            let (name, kind) = (part("name"), part("control_type"));
            let is_there = seen.elements.iter().any(|element| {
                element.name.to_lowercase().contains(&name)
                    && (kind.is_empty() || element.kind.to_lowercase() == kind)
            });
            let actual = if is_there {
                "element found"
            } else {
                "no matching element in UI tree"
            };
            (is_there, actual.to_owned())
        }
        Assertion::ProcessRunning => {
            let problem = seen.error.as_deref().unwrap_or("process exited");
            let actual = if seen.alive { "process alive" } else { problem };
            (seen.alive == check.expected.is_truthy(), actual.to_owned())
        }
        Assertion::DialogOpen => {
            let is_open = |title: &String| title.to_lowercase().contains(&text);
            let titles = match seen.dialogs.as_slice() {
                [] => "none".to_owned(),
                titles => titles.join(", "),
            };
            (
                seen.dialogs.iter().any(is_open),
                format!("open dialogs: {titles}"),
            )
        }
        Assertion::StdoutContains => {
            let printed = printed("stdout", &seen.stdout, seen.dropped[0]);
            (has(&seen.stdout), printed)
        }
        Assertion::StderrContains => {
            let printed = printed("stderr", &seen.stderr, seen.dropped[1]);
            (has(&seen.stderr), printed)
        }
        Assertion::ExitCodeIs => {
            let wanted = check.expected.to_i64();
            let code = seen
                .exit_code
                .map_or("None".to_owned(), |code| code.to_string());
            (
                wanted.is_some() && seen.exit_code == wanted,
                format!("exit code: {code}"),
            )
        }
        Assertion::UrlContains => {
            let address = seen.address.as_deref().map_or("None".to_owned(), repr_str);
            (has(&seen.address), format!("url: {address}"))
        }
        Assertion::TextAbsent
        | Assertion::ElementAbsent
        | Assertion::ElementState
        | Assertion::Count
        | Assertion::TextMatches
        | Assertion::StdoutMatches
        | Assertion::StderrMatches
        | Assertion::FileExists
        | Assertion::FileContains => (false, "this kind has an answer of its own".to_owned()),
    }
}
