//! Checks, which Argus evaluates itself.
//!
//! A check waits: it is evaluated again and again until it holds or its time is up.

use std::time::Duration;

use argus_adapters::{Adapter, Observation};
use argus_core::python::{repr_str, strip};
use argus_core::spec::{Assertion, Check};
use argus_core::yaml::Value;

use crate::step::{Trouble, Watch};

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

/// What came of a check.
#[derive(Debug)]
pub(crate) struct Outcome {
    pub(crate) holds: bool,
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
pub(crate) fn wait_for(
    check: &Check,
    adapter: &mut dyn Adapter,
    watch: &mut Watch<'_>,
) -> Result<Outcome, Trouble> {
    let limit = Duration::from_secs_f64(check.limit_s());
    let began = watch.clock.now();
    let mut before: Option<Observation> = None;
    let mut looks = 0;
    loop {
        let is_first = before.is_none();
        let mut interrupted = watch.is_over().filter(|_| !is_first);
        let is_last = interrupted.is_some() || watch.clock.now() - began >= limit;
        let mut seen = watch.look(adapter, is_first || is_last)?;
        let (holds, mut actual) = evaluate(check, &seen, adapter.name());
        let waited = watch.clock.now() - began;
        if !is_first && interrupted.is_none() {
            // The time may have run out during the look.
            interrupted = watch.is_over();
            if interrupted.is_some()
                && !is_last
                && let Ok(last) = watch.look(adapter, true)
            {
                actual = evaluate(check, &last, adapter.name()).1;
                seen = last;
            }
        }
        let is_settled = holds || is_last || before.as_ref().is_some_and(|old| stays(old, &seen));
        if interrupted.is_some() || is_settled {
            return Ok(Outcome {
                holds: holds && interrupted.is_none(),
                actual,
                picture: seen.picture,
                waited,
                interrupted,
            });
        }
        before = Some(seen);
        let pause = PAUSES[looks.min(PAUSES.len() - 1)];
        looks += 1;
        let pause = pause.max(waited.mul_f64(SHARE)).min(LONGEST_PAUSE);
        watch.pause(pause.min(limit.saturating_sub(waited)));
    }
}

/// A command that has ended and printed nothing new stays as it is.
fn stays(before: &Observation, now: &Observation) -> bool {
    now.exit_code.is_some()
        && (before.exit_code, &before.stdout, &before.stderr)
            == (now.exit_code, &now.stdout, &now.stderr)
}

/// Whether a check holds, and what is there.
fn evaluate(check: &Check, seen: &Observation, adapter: &str) -> (bool, String) {
    let text = check.expected.to_text().to_lowercase();
    let has = |place: &Option<String>| {
        let place = place.as_deref().unwrap_or_default();
        place.to_lowercase().contains(&text)
    };
    let printed = |name: &str, output: &Option<String>| {
        let output = strip(output.as_deref().unwrap_or_default());
        let begin: String = output.chars().take(120).collect();
        let missing = match seen.dropped {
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
        Assertion::StdoutContains => (has(&seen.stdout), printed("stdout", &seen.stdout)),
        Assertion::StderrContains => (has(&seen.stderr), printed("stderr", &seen.stderr)),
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
    }
}
