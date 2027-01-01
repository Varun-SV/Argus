//! Doing a step again as it was recorded, without a model (REC-02, REC-08).

use std::time::Duration;

use argus_adapters::{Adapter, Observation};
use argus_core::actions::Action;
use serde_json::Value;

use crate::checks::pause_after;
use crate::recording::{Recorded, State};
use crate::result::StepResult;
use crate::step::{Actor, Done, REACTS, Trouble, Watch};

/// An application that doesn't look as it did gets so long to get there. Without a model the
/// next action would otherwise come too soon.
const WAITS: Duration = Duration::from_secs(5);
/// After this time, a page with other headings is the right one all the same, if its address
/// and the element are.
const SETTLES: Duration = Duration::from_secs(2);

/// What came of it.
#[derive(Debug)]
pub(crate) enum Replayed {
    /// Every action was done.
    Well,
    /// The application has changed, so the rest was not done.
    Unfit(String),
    /// The run has to end.
    Over(String),
}

/// Do what was done in this step before. What is done here goes through the same rules and into
/// the same evidence as what a model wants.
pub(crate) fn replay(
    actions: &[Recorded],
    has_limit: bool,
    result: &mut StepResult,
    actor: &Actor<'_>,
    adapter: &mut dyn Adapter,
    watch: &mut Watch<'_>,
) -> Result<Replayed, Trouble> {
    if actions.is_empty() && watch.awaits() {
        let seen = watch.look(adapter, false)?;
        watch.look_ahead(&seen, adapter.name());
    }
    for (number, action) in actions.iter().enumerate() {
        if number > 0 {
            watch.pause(REACTS);
        }
        let had_element = number > 0 && actions[number - 1].on.is_some();
        let needs_looks = action.needs_looks(had_element);
        let began = watch.clock.now();
        let mut looks = 0;
        let note = loop {
            let reason = watch.is_over();
            if let Some(reason) = reason.filter(|_| has_limit || watch.stop.is_stopped()) {
                return Ok(Replayed::Over(reason));
            }
            let seen = watch.look(adapter, false)?;
            watch.look_ahead(&seen, adapter.name());
            if !seen.alive {
                let problem = seen.error;
                let problem = problem.unwrap_or_else(|| "target process exited".to_owned());
                return Ok(Replayed::Unfit(problem));
            }
            let waited = watch.clock.now() - began;
            let is_patient = waited < SETTLES || needs_looks;
            let why_not = match action.fits(&seen, is_patient) {
                Err(why) => why,
                Ok(answer) => match can_work(&answer, adapter) {
                    Err(why) => why,
                    Ok(()) => match actor.act(&answer, adapter, watch)? {
                        Done::Well(note) => break note,
                        Done::Missed(error) => error.to_string(),
                        Done::Refused(error) => return Ok(Replayed::Unfit(error.to_string())),
                        Done::Failed(_) if watch.stop.is_stopped() => {
                            return Ok(Replayed::Over(crate::model::STOPPED.to_owned()));
                        }
                        Done::Failed(_) => return Err(Trouble::Uncertain),
                    },
                },
            };
            if waited >= WAITS {
                return Ok(Replayed::Unfit(why_not));
            }
            watch.pause(pause_after(looks, waited).min(WAITS - waited));
            looks += 1;
        };
        result.actions.push(note);
        watch.taken.again(action);
    }
    watch.pause(REACTS);
    Ok(Replayed::Well)
}

/// Whether the application can do that now, such as type into a program that is still running.
fn can_work(answer: &Value, adapter: &mut dyn Adapter) -> Result<(), String> {
    // What a model may never do is refused later, with a place in the evidence.
    let Ok(action) = Action::from_model(answer) else {
        return Ok(());
    };
    adapter.check(&action).map_err(|error| error.to_string())
}

impl Recorded {
    /// Whether only the looks of the application say that this is the right moment.
    fn needs_looks(&self, had_element: bool) -> bool {
        if self.from.page.is_none() {
            return true;
        }
        let writes = matches!(
            self.what.get("action").and_then(Value::as_str),
            Some("type" | "key")
        );
        writes && self.on.is_none() && !had_element
    }

    /// The action for the application as it is now.
    ///
    /// # Errors
    /// It doesn't look as it did. While one is patient, that goes for its headings too.
    fn fits(&self, seen: &Observation, is_patient: bool) -> Result<Value, String> {
        let now = State::of(seen);
        if now.page != self.from.page {
            let page = |page: &Option<String>| page.clone().unwrap_or_else(|| "none".to_owned());
            return Err(format!(
                "the page is {}, and was {}",
                page(&now.page),
                page(&self.from.page)
            ));
        }
        let mut answer = self.what.clone();
        if let Some(on) = &self.on {
            answer.insert("element_id".to_owned(), on.find(seen)?.id.into());
        }
        if is_patient && now.looks != self.from.looks {
            return Err("the application shows something else than it did".to_owned());
        }
        Ok(Value::Object(answer))
    }
}
