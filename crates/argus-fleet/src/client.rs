//! How a PC talks to the Control Center that it joined.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, HeaderValue};
use reqwest::{Client as Requests, Method, redirect};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::certificate;
use crate::error::{FleetError, Trouble};
use crate::feed::Taken;
use crate::gateway::{CALLS, CAPTURED_AT, LONGEST, OBSERVATION};

/// A connection to one Control Center, at whichever of its addresses answers.
///
/// It knows the Control Center by its certificate alone, so an address need not be trusted.
/// Every call may be sent twice without harm.
pub(crate) struct Client {
    requests: Requests,
    /// The one that answered last comes first.
    pub(crate) addresses: Vec<String>,
    port: u16,
    pub(crate) token: Option<String>,
    /// Somebody with another certificate answered.
    saw_other: Arc<AtomicBool>,
}

/// What goes with a call.
#[derive(Clone, Copy)]
enum Body<'a> {
    Json(&'a [u8]),
    Picture(&'a [u8], &'a Taken),
}

impl Client {
    pub(crate) fn new(
        addresses: &[String],
        port: u16,
        certificate: [u8; 32],
    ) -> Result<Self, FleetError> {
        let unusable = || FleetError::here("This computer can't make encrypted connections.");
        let saw_other = Arc::new(AtomicBool::new(false));
        let tls = certificate::client(certificate, Arc::clone(&saw_other));
        let requests = Requests::builder()
            .tls_backend_preconfigured(tls.map_err(|_| unusable())?)
            .https_only(true)
            // Another PC at home is not behind a proxy, and never sends this one elsewhere.
            .no_proxy()
            .redirect(redirect::Policy::none())
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(20))
            .pool_idle_timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| unusable())?;
        Ok(Self {
            requests,
            addresses: addresses.to_vec(),
            port,
            token: None,
            saw_other,
        })
    }

    /// Ask something.
    pub(crate) async fn get<T: DeserializeOwned>(&mut self, call: &str) -> Result<T, FleetError> {
        understand(self.send(Method::GET, call, None).await?)
    }

    /// Say something.
    pub(crate) async fn post<T: DeserializeOwned>(
        &mut self,
        call: &str,
        what: &impl Serialize,
    ) -> Result<T, FleetError> {
        let body = serde_json::to_vec(what);
        let body = body.map_err(|_| FleetError::here("a message can't be written"))?;
        self.post_text(call, body).await
    }

    /// As [`Self::post`], for JSON that is already written.
    pub(crate) async fn post_text<T: DeserializeOwned>(
        &mut self,
        call: &str,
        body: Vec<u8>,
    ) -> Result<T, FleetError> {
        understand(
            self.send(Method::POST, call, Some(Body::Json(&body)))
                .await?,
        )
    }

    /// Show the newest picture of a run.
    pub(crate) async fn post_picture(
        &mut self,
        call: &str,
        jpeg: &[u8],
        taken: &Taken,
    ) -> Result<(), FleetError> {
        let body = Body::Picture(jpeg, taken);
        self.send(Method::POST, call, Some(body)).await.map(drop)
    }

    async fn send(
        &mut self,
        method: Method,
        call: &str,
        body: Option<Body<'_>>,
    ) -> Result<Value, FleetError> {
        self.saw_other.store(false, Ordering::Relaxed);
        for place in 0..self.addresses.len() {
            let address = &self.addresses[place];
            let request = self.request(&method, address, call, body);
            let answer = match request.send().await {
                Ok(answer) => answer,
                // Such as an address of the other PC in another network.
                Err(error) if error.is_connect() || error.is_builder() => continue,
                Err(_) => return Err(silent()),
            };
            let address = self.addresses.remove(place);
            self.addresses.insert(0, address);
            return read(answer).await;
        }
        if self.saw_other.load(Ordering::Relaxed) {
            return Err(FleetError::new(
                Trouble::Impostor,
                "A PC answered, but it isn't the Argus this PC joined. Nothing was sent.",
            ));
        }
        let names = self.addresses.join(", ");
        let names = if names.is_empty() {
            "the other PC"
        } else {
            &names
        };
        Err(FleetError::new(
            Trouble::Unreachable,
            format!("No answer from {names} on port {}.", self.port),
        ))
    }

    fn request(
        &self,
        method: &Method,
        address: &str,
        call: &str,
        body: Option<Body<'_>>,
    ) -> reqwest::RequestBuilder {
        let address = format!("https://{address}:{}{CALLS}{call}", self.port);
        let mut request = self.requests.request(method.clone(), address);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        match body {
            None => request,
            Some(Body::Json(text)) => request
                .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
                .body(text.to_vec()),
            Some(Body::Picture(jpeg, taken)) => request
                .header(CONTENT_TYPE, HeaderValue::from_static("image/jpeg"))
                .header(CAPTURED_AT, taken.captured_at.to_string())
                .header(OBSERVATION, &taken.observation_id)
                .body(jpeg.to_vec()),
        }
    }
}

fn silent() -> FleetError {
    FleetError::new(
        Trouble::Unreachable,
        "The Control Center stopped answering.",
    )
}

async fn read(mut answer: reqwest::Response) -> Result<Value, FleetError> {
    let is_good = answer.status() == 200;
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|_| silent())? {
        if body.len() + part.len() > LONGEST {
            return Err(unreadable());
        }
        body.extend_from_slice(&part);
    }
    let value = argus_ates::json::read(&body).filter(Value::is_object);
    let value = value.ok_or_else(unreadable)?;
    if is_good {
        return Ok(value);
    }
    let text = |name: &str| {
        value[name]
            .as_str()
            .map(|text| crate::files::clean(text, 300))
    };
    let code = text("code").unwrap_or_else(|| "refused".to_owned());
    let message = text("error").unwrap_or_else(|| "The Control Center refused.".to_owned());
    let mut error = FleetError::refused(&code, message);
    error.committed_sequence = value["committed_sequence"].as_u64();
    Err(error)
}

fn understand<T: DeserializeOwned>(value: Value) -> Result<T, FleetError> {
    serde_json::from_value(value).map_err(|_| unreadable())
}

fn unreadable() -> FleetError {
    FleetError::new(
        Trouble::Unreachable,
        "The Control Center sent an unreadable answer.",
    )
}
