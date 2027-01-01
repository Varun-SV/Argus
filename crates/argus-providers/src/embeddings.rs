//! Models that turn texts into numbers, so that similar ones can be found.

use std::time::Duration;

use reqwest::Url;
use serde_json::{Value, json};

use crate::error::{Problem, ProviderError};
use crate::http::Endpoint;

const USUAL_ADDRESS: &str = "http://localhost:11434";

/// A model for embeddings in Ollama on this computer. What Argus remembers about an app
/// doesn't leave it.
#[derive(Debug, Clone)]
pub struct Embeddings {
    endpoint: Endpoint,
    model: String,
}

impl Embeddings {
    /// The model that the settings name. Nothing is sent yet.
    ///
    /// # Errors
    /// There is no name, or the address is not one of this computer.
    pub fn in_ollama(model: &str, address: Option<&str>) -> Result<Self, ProviderError> {
        let wrong = |message: &str| Err(ProviderError::new(Problem::Settings, message));
        let model = model.trim();
        if model.is_empty() {
            return wrong("Name a model for embeddings.");
        }
        let address = address.map(str::trim).filter(|address| !address.is_empty());
        let address = address.unwrap_or(USUAL_ADDRESS);
        let is_local = Url::parse(address).is_ok_and(|url| {
            matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
                && url.path() == "/"
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        });
        if !is_local || address.contains('\\') {
            return wrong("Use a local Ollama address without credentials or a path.");
        }
        Ok(Self {
            endpoint: Endpoint::new("Ollama", address)?,
            model: model.to_owned(),
        })
    }

    /// The numbers of each text, as many for each.
    ///
    /// # Errors
    /// There is no usable answer.
    pub async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, ProviderError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({ "model": self.model, "input": texts });
        let request = self.endpoint.post("/api/embed", &body);
        let reply = self.endpoint.send(request, Duration::from_secs(12)).await?;
        if reply.status != 200 {
            return Err(ProviderError::from_status(reply.status));
        }
        let vectors = reply.json().and_then(|answer| {
            let vectors = answer.get("embeddings")?.as_array()?.iter();
            vectors.map(vector).collect::<Option<Vec<_>>>()
        });
        vectors
            .filter(|vectors| {
                vectors.len() == texts.len()
                    && vectors
                        .iter()
                        .all(|vector| vector.len() == vectors[0].len())
            })
            .ok_or_else(|| self.endpoint.odd_answer("has no usable embeddings"))
    }
}

/// Between 1 and 65,536 numbers, of which at least one is not 0.
fn vector(value: &Value) -> Option<Vec<f64>> {
    let numbers: Option<Vec<f64>> = value.as_array()?.iter().map(Value::as_f64).collect();
    numbers.filter(|numbers| {
        (1..=65_536).contains(&numbers.len())
            && numbers.iter().all(|number| number.abs() < 1e30)
            && numbers.iter().any(|number| *number != 0.0)
    })
}
