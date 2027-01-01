//! Requests to a model service.

use std::time::Duration;

use argus_core::secret::Secret;
use reqwest::header::HeaderValue;
use reqwest::{Client, RequestBuilder, Url, redirect};
use serde_json::Value;

use crate::error::{Problem, ProviderError};

/// No answer of a model is longer. More would only fill the memory.
const LONGEST_ANSWER: usize = 32 * 1024 * 1024;

/// A model service at an address.
#[derive(Debug, Clone)]
pub(crate) struct Endpoint {
    client: Client,
    /// Without a `/` at the end.
    address: String,
    /// Name for messages, such as `Ollama`.
    name: String,
}

/// What a service answered.
pub(crate) struct Reply {
    pub(crate) status: u16,
    body: Vec<u8>,
}

impl Reply {
    /// The answer, if it is JSON.
    pub(crate) fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }

    /// What the answer says under `error`, if it is JSON that reports one.
    pub(crate) fn error(&self) -> Option<String> {
        Some(self.json()?.get("error")?.as_str()?.to_owned())
    }

    /// Whether the answer names this, such as a code for a kind of error.
    pub(crate) fn names(&self, code: &str) -> bool {
        self.body
            .windows(code.len())
            .any(|part| part == code.as_bytes())
    }
}

impl Endpoint {
    /// # Errors
    /// The address is no web address.
    pub(crate) fn new(name: &str, address: &str) -> Result<Self, ProviderError> {
        let address = address.trim().trim_end_matches('/');
        let url = Url::parse(address).ok().filter(|url| {
            matches!(url.scheme(), "http" | "https") && url.query().is_none() && url.has_host()
        });
        let Some(url) = url else {
            return Err(ProviderError::new(
                Problem::Settings,
                format!(
                    "The base_url of {name} is no address that starts with http:// or https://."
                ),
            ));
        };
        Ok(Self {
            client: client(&url).ok_or_else(|| {
                ProviderError::new(Problem::Settings, "This computer can't make web requests.")
            })?,
            address: address.to_owned(),
            name: name.to_owned(),
        })
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn get(&self, path: &str) -> RequestBuilder {
        self.client.get(format!("{}{path}", self.address))
    }

    pub(crate) fn post(&self, path: &str, body: &Value) -> RequestBuilder {
        self.client
            .post(format!("{}{path}", self.address))
            .json(body)
    }

    /// Send a request and read the whole answer, both within the time.
    ///
    /// # Errors
    /// There was no answer. An answer that reports a problem is none.
    pub(crate) async fn send(
        &self,
        request: RequestBuilder,
        time: Duration,
    ) -> Result<Reply, ProviderError> {
        match tokio::time::timeout(time, read(request)).await {
            Ok(Ok(Some(reply))) => Ok(reply),
            Ok(Ok(None)) => Err(self.odd_answer("is too long")),
            Ok(Err(error)) if !error.is_timeout() => Err(ProviderError::new(
                Problem::Unreachable,
                format!(
                    "Could not reach {}. Check that it is running, its address and your \
                     connection.",
                    self.name
                ),
            )),
            _ => Err(ProviderError::new(
                Problem::TimedOut,
                format!(
                    "{} gave no answer within {} seconds.",
                    self.name,
                    time.as_secs()
                ),
            )),
        }
    }

    /// The answer `what`, as in "has no text".
    pub(crate) fn odd_answer(&self, what: &str) -> ProviderError {
        ProviderError::new(
            Problem::OddAnswer,
            format!("The answer of {} {what}.", self.name),
        )
    }
}

async fn read(request: RequestBuilder) -> reqwest::Result<Option<Reply>> {
    let mut response = request.send().await?;
    let status = response.status().as_u16();
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await? {
        if body.len() + part.len() > LONGEST_ANSWER {
            return Ok(None);
        }
        body.extend_from_slice(&part);
    }
    Ok(Some(Reply { status, body }))
}

fn client(address: &Url) -> Option<Client> {
    // The package that encrypts has to be named once per program.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut builder = Client::builder()
        .user_agent(concat!("argus/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        // A request holds the key and what is on the screen. Neither goes to an address that
        // isn't in the settings.
        .redirect(redirect::Policy::none());
    if is_this_computer(address) {
        // A proxy can't reach this computer.
        builder = builder.no_proxy();
    }
    builder.build().ok()
}

fn is_this_computer(address: &Url) -> bool {
    let host = address.host_str().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// A key for a header. It is left out of everything that is printed.
///
/// # Errors
/// It has a character that no key has.
pub(crate) fn header(start: &str, key: &Secret) -> Result<HeaderValue, ProviderError> {
    // A key that was copied or piped often ends in a line break.
    let mut value =
        HeaderValue::from_str(&format!("{start}{}", key.expose().trim())).map_err(|_| {
            ProviderError::new(
                Problem::Settings,
                "The API key has a character that no key has. Copy it again.",
            )
        })?;
    value.set_sensitive(true);
    Ok(value)
}

/// A number of tokens. Services leave it out now and then. `None` if something else stands
/// there.
pub(crate) fn tokens(usage: Option<&Value>, name: &str) -> Option<u64> {
    match usage.and_then(|usage| usage.get(name)) {
        None | Some(Value::Null) => Some(0),
        Some(count) => {
            let count = argus_core::yaml::Value::from(count).to_i64()?;
            Some(count.max(0).unsigned_abs())
        }
    }
}
