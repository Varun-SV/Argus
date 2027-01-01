use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use argus_core::config::ProviderConfig;
use argus_core::stop::Stop;
use argus_core::tokens::{Tracker, Usage};
use argus_providers::{Provider, ProviderError, Question};
use tokio::runtime::{Builder, Runtime};

/// A run that was stopped while the model was thinking.
pub(crate) const STOPPED: &str = "stopped by you";

/// What answers the questions of a run.
pub trait Model: fmt::Debug {
    /// Name of the service, such as `ollama`.
    fn service(&self) -> &str;

    /// Name of the model.
    fn name(&self) -> &str;

    /// Whether it sees pictures.
    ///
    /// # Errors
    /// Nobody can tell. The text says why.
    fn sees(&self, stop: &Stop) -> Result<bool, String>;

    /// Ask it.
    ///
    /// # Errors
    /// There is no usable answer. The text says why.
    fn ask(&self, question: &Question<'_>, stop: &Stop) -> Result<String, String>;

    /// What it has cost so far, also in other runs.
    fn usage(&self) -> Usage;
}

/// The model in the settings of a project.
#[derive(Debug)]
pub struct LiveModel {
    service: String,
    name: String,
    /// Settings that can't work are only in the way if the model is needed.
    provider: Result<Provider, ProviderError>,
    tracker: Arc<Tracker>,
    runtime: Runtime,
}

impl LiveModel {
    /// The model that the settings name. Nothing is sent yet.
    ///
    /// # Errors
    /// This computer can't make web requests.
    pub fn new(settings: &ProviderConfig, tracker: Arc<Tracker>) -> io::Result<Self> {
        Ok(Self {
            service: settings.name.trim().to_lowercase(),
            name: settings.model.clone(),
            provider: Provider::new(settings, Arc::clone(&tracker)),
            tracker,
            runtime: Builder::new_current_thread().enable_all().build()?,
        })
    }

    /// Wait for an answer, or until the run has to stop.
    fn wait<T>(
        &self,
        stop: &Stop,
        ask: impl AsyncFnOnce(&Provider) -> Result<T, ProviderError>,
    ) -> Result<T, String> {
        let provider = self.provider.as_ref().map_err(ToString::to_string)?;
        let stopped = async {
            while !stop.is_stopped() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        self.runtime.block_on(async {
            tokio::select! {
                answer = ask(provider) => answer.map_err(|error| error.to_string()),
                () = stopped => Err(STOPPED.to_owned()),
            }
        })
    }
}

impl Model for LiveModel {
    fn service(&self) -> &str {
        &self.service
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn sees(&self, stop: &Stop) -> Result<bool, String> {
        self.wait(stop, async |provider| provider.sees().await)
    }

    fn ask(&self, question: &Question<'_>, stop: &Stop) -> Result<String, String> {
        self.wait(stop, async |provider| {
            provider.chat(question).await.map(|answer| answer.text)
        })
    }

    fn usage(&self) -> Usage {
        self.tracker.usage()
    }
}
