//! OpenAI, and every service that speaks as it does: Gemini, Azure, LiteLLM, vLLM, LM Studio
//! and more.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use argus_core::secret::Secret;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde_json::{Value, json};

use crate::error::ProviderError;
use crate::http::{Endpoint, header, tokens};
use crate::{Answer, LONGEST_TEXT, Question};

pub(crate) const OPENAI: &str = "https://api.openai.com/v1";
pub(crate) const GEMINI: &str = "https://generativelanguage.googleapis.com/v1beta/openai";

/// A service that speaks as OpenAI does, and a model of it.
#[derive(Debug)]
pub(crate) struct Compatible {
    endpoint: Endpoint,
    key: HeaderValue,
    model: String,
    /// Newer models of OpenAI know the longest answer by another name.
    newer_name: AtomicBool,
}

impl Compatible {
    pub(crate) fn new(
        name: &str,
        model: &str,
        key: &Secret,
        address: &str,
    ) -> Result<Self, ProviderError> {
        Ok(Self {
            endpoint: Endpoint::new(name, address)?,
            key: header("Bearer ", key)?,
            model: model.to_owned(),
            newer_name: AtomicBool::new(false),
        })
    }

    pub(crate) async fn chat(
        &self,
        question: &Question<'_>,
        time: Duration,
    ) -> Result<Answer, ProviderError> {
        let pictures = question.pictures.iter().map(|picture| {
            let picture = BASE64_STANDARD.encode(picture);
            let url = format!("data:image/png;base64,{picture}");
            json!({ "type": "image_url", "image_url": { "url": url } })
        });
        let content = if question.pictures.is_empty() {
            Value::from(question.user)
        } else {
            let text = json!({ "type": "text", "text": question.user });
            pictures.chain([text]).collect()
        };
        let messages = json!([
            { "role": "system", "content": question.system },
            { "role": "user", "content": content },
        ]);
        let answer = self.ask(&messages, time).await?;
        let usage = answer.get("usage");
        let counts = (
            tokens(usage, "prompt_tokens"),
            tokens(usage, "completion_tokens"),
        );
        let (Some(_), (Some(prompt_tokens), Some(completion_tokens))) =
            (answer.get("choices").and_then(Value::as_array), counts)
        else {
            let what = format!("is not one that {} gives", self.endpoint.name());
            return Err(self.endpoint.odd_answer(&what));
        };
        let text = answer.pointer("/choices/0/message/content");
        Ok(Answer {
            text: text.and_then(Value::as_str).unwrap_or_default().to_owned(),
            prompt_tokens,
            completion_tokens,
        })
    }

    async fn ask(&self, messages: &Value, time: Duration) -> Result<Value, ProviderError> {
        loop {
            let newer = self.newer_name.load(Ordering::Relaxed);
            let longest = if newer {
                "max_completion_tokens"
            } else {
                "max_tokens"
            };
            let body = json!({
                "model": self.model,
                "messages": messages,
                longest: LONGEST_TEXT,
            });
            let request = self
                .endpoint
                .post("/chat/completions", &body)
                .header(AUTHORIZATION, self.key.clone());
            let reply = self.endpoint.send(request, time).await?;
            match reply.status {
                200 => {
                    return reply.json().filter(Value::is_object).ok_or_else(|| {
                        let problem = self.endpoint.odd_answer("is no JSON");
                        ProviderError::new(
                            problem.problem,
                            format!("{problem} Check the base URL."),
                        )
                    });
                }
                400 if !newer && reply.names("max_completion_tokens") => {
                    self.newer_name.store(true, Ordering::Relaxed);
                }
                // Gemini doesn't use the usual status for a wrong key.
                400 if reply.names("API_KEY_INVALID") || reply.names("valid API key") => {
                    return Err(ProviderError::from_status(401));
                }
                status => return Err(ProviderError::from_status(status)),
            }
        }
    }

    /// Whether the model sees pictures. There is no list to look it up, so it gets one.
    ///
    /// # Errors
    /// It can't be found out. A refusal for another reason says nothing about pictures.
    pub(crate) async fn sees(&self, time: Duration) -> Result<(bool, Answer), ProviderError> {
        let picture = BASE64_STANDARD.decode(SAMPLE).unwrap_or_default();
        let question = Question {
            system: "Reply with the single word: ok",
            user: "ok?",
            pictures: &[picture],
        };
        match self.chat(&question, time).await {
            Ok(answer) => Ok((true, answer)),
            // These are about what was sent.
            Err(error) if matches!(error.status, Some(400 | 415 | 422)) => {
                Ok((false, Answer::default()))
            }
            Err(error) => Err(error),
        }
    }
}

/// A picture of 64 by 64 points that shows nothing of this computer.
const SAMPLE: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAUUlEQVR42u3PMQ0AMAgAMJgc\
                      NGISR1PBQdI6aFZPXPbiOAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB\
                      AQEBAQEBAYF9H+85AfcPca3aAAAAAElFTkSuQmCC";
