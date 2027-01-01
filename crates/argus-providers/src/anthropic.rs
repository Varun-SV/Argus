//! Anthropic.

use std::time::Duration;

use argus_core::secret::Secret;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use reqwest::header::HeaderValue;
use serde_json::{Value, json};

use crate::error::ProviderError;
use crate::http::{Endpoint, header, tokens};
use crate::{Answer, LONGEST_TEXT, Question};

pub(crate) const ADDRESS: &str = "https://api.anthropic.com";
const VERSION: &str = "2023-06-01";

/// Anthropic's service, and a model of it. All of its models see pictures.
#[derive(Debug, Clone)]
pub(crate) struct Anthropic {
    endpoint: Endpoint,
    key: HeaderValue,
    model: String,
}

impl Anthropic {
    pub(crate) fn new(model: &str, key: &Secret, address: &str) -> Result<Self, ProviderError> {
        Ok(Self {
            endpoint: Endpoint::new("Anthropic", address)?,
            key: header("", key)?,
            model: model.to_owned(),
        })
    }

    pub(crate) async fn chat(
        &self,
        question: &Question<'_>,
        time: Duration,
    ) -> Result<Answer, ProviderError> {
        let pictures = question.pictures.iter().map(|picture| {
            json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": "image/png",
                    "data": BASE64_STANDARD.encode(picture),
                },
            })
        });
        let text = json!({ "type": "text", "text": question.user });
        let content: Vec<Value> = pictures.chain([text]).collect();
        let body = json!({
            "model": self.model,
            "max_tokens": LONGEST_TEXT,
            "system": question.system,
            "messages": [{ "role": "user", "content": content }],
        });
        let request = self
            .endpoint
            .post("/v1/messages", &body)
            .header("x-api-key", self.key.clone())
            .header("anthropic-version", VERSION);
        let reply = self.endpoint.send(request, time).await?;
        if reply.status != 200 {
            return Err(ProviderError::from_status(reply.status));
        }
        let answer = reply.json();
        let usage = answer.as_ref().and_then(|answer| answer.get("usage"));
        let counts = (
            tokens(usage, "input_tokens"),
            tokens(usage, "output_tokens"),
        );
        let parts = answer
            .as_ref()
            .and_then(|answer| answer.get("content")?.as_array());
        let (Some(parts), (Some(prompt_tokens), Some(completion_tokens))) = (parts, counts) else {
            return Err(self.endpoint.odd_answer("is not one that Anthropic gives"));
        };
        let texts = parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text")?.as_str());
        Ok(Answer {
            text: texts.collect(),
            prompt_tokens,
            completion_tokens,
        })
    }
}
