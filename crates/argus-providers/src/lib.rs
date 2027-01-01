//! Model services: one way to ask any of them, and whether they are ready.
//!
//! A [`Provider`] asks a model that chats, with or without pictures. [`Embeddings`] is a
//! model of another kind, which turns texts into numbers that can be compared. The two are
//! never taken for each other (CFG-04).

#![forbid(unsafe_code)]

mod anthropic;
mod compatible;
mod embeddings;
mod error;
mod http;
mod ollama;
mod readiness;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use argus_core::config::ProviderConfig;
use argus_core::tokens::Tracker;
use tokio::sync::OnceCell;

use anthropic::Anthropic;
use compatible::Compatible;
pub use embeddings::Embeddings;
pub use error::{Problem, ProviderError};
use ollama::Ollama;
pub use readiness::{Pictures, Readiness, State, check};

/// The names of all services, as settings use them.
pub const SERVICES: [&str; 7] = [
    "ollama",
    "chatgpt",
    "anthropic",
    "openai",
    "azure",
    "gemini",
    "litellm",
];

/// The longest text that a model is asked for, in tokens.
const LONGEST_TEXT: u32 = 2048;
/// A model on a slow computer takes minutes for a long question.
const LONGEST_WAIT: Duration = Duration::from_secs(300);

/// What a model is asked.
#[derive(Debug, Clone, Copy)]
pub struct Question<'a> {
    /// What it is to do in general.
    pub system: &'a str,
    /// What it is to do now.
    pub user: &'a str,
    /// Pictures (PNG).
    pub pictures: &'a [Vec<u8>],
}

/// What a model answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    /// Its words.
    pub text: String,
    /// Tokens of the question.
    pub prompt_tokens: u64,
    /// Tokens of the answer.
    pub completion_tokens: u64,
}

/// A model that chats.
#[derive(Debug)]
pub struct Provider {
    name: String,
    model: String,
    service: Service,
    tracker: Arc<Tracker>,
    sees: OnceCell<bool>,
}

#[derive(Debug)]
enum Service {
    Ollama(Ollama),
    Anthropic(Anthropic),
    Compatible(Compatible),
}

impl Provider {
    /// The model that the settings name. Nothing is sent yet.
    ///
    /// # Errors
    /// The settings name no service that Argus knows, or something that it needs is missing.
    pub fn new(settings: &ProviderConfig, tracker: Arc<Tracker>) -> Result<Self, ProviderError> {
        let name = settings.name.trim().to_lowercase();
        let (model, address) = (settings.model.as_str(), settings.base_url.as_deref());
        let wrong = |message: String| Err(ProviderError::new(Problem::Settings, message));
        let compatible = |address: &str| {
            let key = &settings.api_key;
            Compatible::new(&name, model, key, address).map(Service::Compatible)
        };
        let needs_key = matches!(
            name.as_str(),
            "anthropic" | "openai" | "azure" | "gemini" | "litellm"
        );
        if needs_key && settings.api_key.expose().trim().is_empty() {
            return Err(no_key(&name, settings.key_variable.as_deref()));
        }
        let service = match name.as_str() {
            "ollama" => Service::Ollama(Ollama::new(model, address)?),
            "anthropic" => Service::Anthropic(Anthropic::new(
                model,
                &settings.api_key,
                anthropic::ADDRESS,
            )?),
            "openai" => compatible(address.unwrap_or(compatible::OPENAI))?,
            "gemini" => compatible(address.unwrap_or(compatible::GEMINI))?,
            "azure" | "litellm" => match address {
                Some(address) => compatible(address)?,
                None => {
                    return wrong(format!(
                        "provider '{name}' needs a base_url in .argus/config.yaml (your Azure \
                         deployment / LiteLLM proxy endpoint)"
                    ));
                }
            },
            "chatgpt" => {
                return wrong(
                    "This preview can't use a ChatGPT plan yet. The desktop app can.".to_owned(),
                );
            }
            _ => {
                return wrong(format!(
                    "unknown provider '{name}' — expected one of: {}",
                    SERVICES.join(", ")
                ));
            }
        };
        Ok(Self {
            name,
            model: model.to_owned(),
            service,
            tracker,
            sees: OnceCell::new(),
        })
    }

    /// Service and model, such as `ollama:gemma3:4b`.
    #[must_use]
    pub fn describe(&self) -> String {
        format!("{}:{}", self.name, self.model)
    }

    /// Ask the model. What it costs is counted, also when the answer is of no use.
    ///
    /// Dropping the future ends the request.
    ///
    /// # Errors
    /// There is no usable answer.
    pub async fn chat(&self, question: &Question<'_>) -> Result<Answer, ProviderError> {
        if !question.pictures.is_empty() && self.sees.get() == Some(&false) {
            return Err(ProviderError::new(
                Problem::WrongModel,
                format!("The model {} can't see pictures.", self.model),
            ));
        }
        let answer = self.ask(question, LONGEST_WAIT).await?;
        if answer.text.trim().is_empty() {
            return Err(self.no_text());
        }
        Ok(answer)
    }

    fn no_text(&self) -> ProviderError {
        ProviderError::new(
            Problem::OddAnswer,
            format!(
                "The model {} answered without any text. Try again, or choose another model.",
                self.model
            ),
        )
    }

    async fn ask(&self, question: &Question<'_>, time: Duration) -> Result<Answer, ProviderError> {
        let answer = match &self.service {
            Service::Ollama(service) => service.chat(question, time).await,
            Service::Anthropic(service) => service.chat(question, time).await,
            Service::Compatible(service) => service.chat(question, time).await,
        }?;
        self.count(&answer);
        Ok(answer)
    }

    fn count(&self, answer: &Answer) {
        self.tracker
            .add_call(answer.prompt_tokens, answer.completion_tokens);
    }

    /// Whether the model sees pictures. It is found out once.
    ///
    /// # Errors
    /// It can't be found out. That is no proof that the model sees none.
    pub async fn sees(&self) -> Result<bool, ProviderError> {
        let find_out = || async {
            match &self.service {
                Service::Ollama(service) => service.sees().await,
                Service::Anthropic(_) => Ok(true),
                Service::Compatible(service) => {
                    let (sees, answer) = service.sees(LONGEST_WAIT).await?;
                    if sees {
                        self.count(&answer);
                    }
                    Ok(sees)
                }
            }
        };
        self.sees.get_or_try_init(find_out).await.copied()
    }
}

fn no_key(name: &str, variable: Option<&str>) -> ProviderError {
    let places = match variable {
        Some(variable) => format!("{variable} or ARGUS_API_KEY"),
        None => "ARGUS_API_KEY".to_owned(),
    };
    ProviderError::new(
        Problem::NoKey,
        format!(
            "{name} needs an API key, and this program has none. Set {places}. A terminal or \
             app that is already open has to be started again to see it."
        ),
    )
}
