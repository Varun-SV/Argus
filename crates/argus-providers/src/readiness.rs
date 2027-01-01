//! Whether the chosen model can be used, one question after the other (CFG-01).
//!
//! Settings that can be read are no proof that a test can run. So every answer stands for
//! itself, and a question that was never asked is not answered.

use std::sync::Arc;
use std::time::Duration;

use argus_core::config::ProviderConfig;
use argus_core::tokens::Tracker;

use crate::error::{Problem, ProviderError};
use crate::{Provider, Question, Service};

/// A model that starts first takes its time. Without an answer by then, something is wrong.
const LONGEST_CHECK: Duration = Duration::from_secs(90);

/// The answer to one question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Yes.
    Yes,
    /// No.
    No,
    /// Nobody asked, because something before it is missing.
    NotChecked,
}

/// Whether the model sees pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pictures {
    /// It does.
    Seen,
    /// It doesn't. Argus then describes windows in words.
    NotSeen,
    /// It could not be found out.
    NotKnown,
}

/// How far the way to the model is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readiness {
    /// The settings name a service that Argus knows, and everything that it needs.
    pub settings: State,
    /// This program has a key, and the service takes it. `None` if it needs none.
    pub key: Option<State>,
    /// The service answers.
    pub reachable: State,
    /// The service has the model, and the model chats.
    pub model: State,
    /// Whether the model sees pictures.
    pub pictures: Pictures,
    /// What is in the way.
    pub problem: Option<ProviderError>,
}

impl Readiness {
    /// Whether the model can be used.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.model == State::Yes
    }
}

/// Find out whether the model in the settings can be used. Services without a list of their
/// models get a short question, which costs a few tokens.
pub async fn check(settings: &ProviderConfig, tracker: Arc<Tracker>) -> Readiness {
    match Provider::new(settings, tracker) {
        Ok(provider) => provider.readiness().await,
        Err(error) => {
            let mut found = Readiness::nothing_known();
            if error.problem == Problem::NoKey {
                found.settings = State::Yes;
                found.key = Some(State::No);
            } else {
                found.settings = State::No;
            }
            found.problem = Some(error);
            found
        }
    }
}

impl Provider {
    /// Find out whether the model can be used.
    pub(crate) async fn readiness(&self) -> Readiness {
        let mut found = Readiness::nothing_known();
        found.settings = State::Yes;
        let has_model = match &self.service {
            Service::Ollama(service) => service.lists_model().await,
            Service::Anthropic(_) | Service::Compatible(_) => {
                found.key = Some(State::NotChecked);
                let question = Question {
                    system: "Reply with the single word: ok",
                    user: "ping",
                    pictures: &[],
                };
                match self.ask(&question, LONGEST_CHECK).await {
                    // The service works, and a test would get nothing from this model either.
                    Ok(answer) if answer.text.trim().is_empty() => {
                        found.reachable = State::Yes;
                        found.key = Some(State::Yes);
                        found.model = State::No;
                        found.problem = Some(self.no_text());
                        return found;
                    }
                    answer => answer.map(|_| true),
                }
            }
        };
        let has_model = match has_model {
            Ok(has_model) => has_model,
            Err(error) => return found.stopped_by(error),
        };
        found.reachable = State::Yes;
        found.key = found.key.map(|_| State::Yes);
        match self.sees().await {
            Ok(sees) => {
                found.model = State::Yes;
                found.pictures = if sees {
                    Pictures::Seen
                } else {
                    Pictures::NotSeen
                };
            }
            // Ollama says by this what is wrong with the model.
            Err(error) if matches!(error.problem, Problem::NoSuchModel | Problem::WrongModel) => {
                return found.stopped_by(error);
            }
            Err(error) => {
                if has_model {
                    found.model = State::Yes;
                }
                found.problem = Some(error);
            }
        }
        found
    }
}

impl Readiness {
    fn nothing_known() -> Self {
        Self {
            settings: State::NotChecked,
            key: None,
            reachable: State::NotChecked,
            model: State::NotChecked,
            pictures: Pictures::NotKnown,
            problem: None,
        }
    }

    /// What is known after a request that didn't work.
    fn stopped_by(mut self, error: ProviderError) -> Self {
        self.reachable = match error.problem {
            Problem::Unreachable
            | Problem::TimedOut
            | Problem::ServiceDown
            | Problem::OddAnswer => State::No,
            _ => State::Yes,
        };
        match error.problem {
            Problem::KeyRefused => self.key = self.key.map(|_| State::No),
            Problem::NoSuchModel | Problem::WrongModel => {
                self.key = self.key.map(|_| State::Yes);
                self.model = State::No;
            }
            _ => {}
        }
        self.problem = Some(error);
        self
    }
}
