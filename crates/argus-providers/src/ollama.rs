//! Ollama: models on this computer or on another one in the network.

use std::time::Duration;

use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde_json::{Value, json};

use crate::error::{Problem, ProviderError};
use crate::http::{Endpoint, Reply, tokens};
use crate::{Answer, Question};

const USUAL_ADDRESS: &str = "http://localhost:11434";
/// Kinds of models that see pictures. Older versions of Ollama name only the kind.
const SEEING: [&str; 7] = [
    "clip",
    "mllama",
    "llava",
    "qwen2vl",
    "gemma3",
    "minicpmv",
    "moondream",
];

/// Ollama, and a model in it.
#[derive(Debug, Clone)]
pub(crate) struct Ollama {
    endpoint: Endpoint,
    model: String,
}

impl Ollama {
    pub(crate) fn new(model: &str, address: Option<&str>) -> Result<Self, ProviderError> {
        Ok(Self {
            endpoint: Endpoint::new("Ollama", address.unwrap_or(USUAL_ADDRESS))?,
            model: model.to_owned(),
        })
    }

    pub(crate) async fn chat(
        &self,
        question: &Question<'_>,
        time: Duration,
    ) -> Result<Answer, ProviderError> {
        let mut message = json!({ "role": "user", "content": question.user });
        if !question.pictures.is_empty() {
            let pictures = question.pictures.iter();
            message["images"] = pictures
                .map(|picture| BASE64_STANDARD.encode(picture))
                .collect();
        }
        let body = json!({
            "model": self.model,
            "messages": [{ "role": "system", "content": question.system }, message],
            "stream": false,
        });
        let answer = self.ask("/api/chat", &body, time).await?;
        let counts = (
            tokens(Some(&answer), "prompt_eval_count"),
            tokens(Some(&answer), "eval_count"),
        );
        let (Some(prompt_tokens), Some(completion_tokens)) = counts else {
            return Err(self.endpoint.odd_answer("has no usable number of tokens"));
        };
        let text = answer.pointer("/message/content").and_then(Value::as_str);
        Ok(Answer {
            text: text.unwrap_or_default().to_owned(),
            prompt_tokens,
            completion_tokens,
        })
    }

    /// Whether the model sees pictures.
    ///
    /// # Errors
    /// It can't be found out, Ollama doesn't have the model, or the model can't chat.
    pub(crate) async fn sees(&self) -> Result<bool, ProviderError> {
        let body = json!({ "model": self.model });
        let model = self
            .ask("/api/show", &body, Duration::from_secs(30))
            .await?;
        let odd = || {
            self.endpoint
                .odd_answer("doesn't say what the model can do")
        };
        let words = |value: Option<&Value>| match value {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(words)) => words
                .iter()
                .map(|word| word.as_str().map(str::to_lowercase).ok_or_else(odd))
                .collect(),
            Some(_) => Err(odd()),
        };
        let abilities = words(model.get("capabilities"))?;
        if !abilities.is_empty() {
            let has = |ability: &str| abilities.iter().any(|word| word == ability);
            if has("embedding") && !has("completion") {
                return Err(self.cannot_chat());
            }
            return Ok(has("vision"));
        }
        // An older Ollama only describes the model. Without that, nothing is known about it.
        let part = |name: &str| match model.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Object(part)) => Ok(Some(part).filter(|part| !part.is_empty())),
            Some(_) => Err(odd()),
        };
        let (about, details) = (part("details")?, part("model_info")?);
        let eyes = part("projector_info")?;
        if about.is_none() && details.is_none() && eyes.is_none() {
            return Err(odd());
        }
        let kinds = words(about.and_then(|about| about.get("families")))?;
        Ok(kinds.iter().any(|kind| SEEING.contains(&kind.as_str()))
            || details.is_some_and(|details| {
                details
                    .keys()
                    .any(|name| name.to_lowercase().contains("vision"))
            })
            || eyes.is_some())
    }

    /// Whether the model is in the list of Ollama.
    ///
    /// # Errors
    /// Ollama gives no list, or has no model at all.
    pub(crate) async fn lists_model(&self) -> Result<bool, ProviderError> {
        let request = self.endpoint.get("/api/tags");
        let reply = self.endpoint.send(request, Duration::from_secs(10)).await?;
        let list = self.usable(&reply)?;
        let models = list.get("models").and_then(Value::as_array);
        let names: Option<Vec<&str>> = models.and_then(|models| {
            let names = models.iter().map(|model| model.get("name")?.as_str());
            names.collect()
        });
        let Some(names) = names else {
            return Err(self.endpoint.odd_answer("is no list of models"));
        };
        if names.is_empty() {
            return Err(ProviderError::new(
                Problem::NoSuchModel,
                format!(
                    "Ollama has no model yet. Install one with `ollama pull {}`.",
                    self.model
                ),
            ));
        }
        // Without a version, Ollama takes the one that is called so.
        let latest = format!("{}:latest", self.model);
        Ok(names.iter().any(|name| {
            name.eq_ignore_ascii_case(&self.model) || name.eq_ignore_ascii_case(&latest)
        }))
    }

    async fn ask(&self, path: &str, body: &Value, time: Duration) -> Result<Value, ProviderError> {
        let reply = self
            .endpoint
            .send(self.endpoint.post(path, body), time)
            .await?;
        if reply.status == 404 {
            return Err(self.missing());
        }
        // A model can say the same words, or have them in its description.
        let error = reply.error().unwrap_or_default();
        if error.contains("does not support chat") || error.contains("does not support generate") {
            return Err(self.cannot_chat());
        }
        self.usable(&reply)
    }

    fn usable(&self, reply: &Reply) -> Result<Value, ProviderError> {
        if reply.status != 200 {
            return Err(ProviderError::from_status(reply.status));
        }
        reply
            .json()
            .filter(|answer| answer.is_object() && answer.get("error").is_none())
            .ok_or_else(|| {
                let problem = self.endpoint.odd_answer("is not one that Ollama gives");
                ProviderError::new(problem.problem, format!("{problem} Check its address."))
            })
    }

    fn missing(&self) -> ProviderError {
        ProviderError::new(
            Problem::NoSuchModel,
            format!(
                "Ollama doesn't have the model {0}. Install it with `ollama pull {0}`, or name \
                 another one in .argus/config.yaml.",
                self.model
            ),
        )
    }

    fn cannot_chat(&self) -> ProviderError {
        ProviderError::new(
            Problem::WrongModel,
            format!(
                "The model {} can't chat. Name a chat model in .argus/config.yaml, such as \
                 gemma3:4b.",
                self.model
            ),
        )
    }
}
