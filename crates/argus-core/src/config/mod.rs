//! Project settings: `.argus/config.yaml` and the `ARGUS_*` environment variables.
//!
//! The same file means the same as in the Python version (specification C-01), including
//! what an empty or odd value does. Only refusals that Python words as an internal error
//! have words of their own here.

mod capsule;
mod read;

use std::fmt;
use std::path::{Path, PathBuf};

pub use capsule::{CapsuleConfig, GUEST_TOKEN_ENV};
use read::Section;

use crate::paths;
use crate::python::universal_newlines;
use crate::secret::{self, Secret, SecretRef, SecretStore};
use crate::verdicts::Policy;
use crate::yaml::{self, Mapping, Value, YamlError};

/// Looks up an environment variable.
pub type Environment<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The environment of this process.
#[must_use]
pub fn process_environment(name: &str) -> Option<String> {
    std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
}

/// Settings that can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigError {
    /// The file can't be read.
    Unreadable(String),
    /// The file is not YAML.
    Yaml(YamlError),
    /// A setting has a value that it can't have.
    Invalid(String),
}

impl ConfigError {
    fn invalid(message: String) -> Self {
        Self::Invalid(message)
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(message) | Self::Invalid(message) => f.write_str(message),
            Self::Yaml(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Yaml(error) => Some(error),
            Self::Unreadable(_) | Self::Invalid(_) => None,
        }
    }
}

/// The model service that a project uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderConfig {
    /// `ollama`, `anthropic`, `openai`, `azure`, `gemini`, `litellm` or `chatgpt`. Another
    /// name is accepted here and refused when the service is used.
    pub name: String,
    /// Model name. Empty for `chatgpt` until one is chosen.
    pub model: String,
    /// Address, where it is not the service's usual one.
    pub base_url: Option<String>,
    /// Key from the environment, the secret store or the settings.
    pub api_key: Secret,
    /// Environment variable that the settings name for the key.
    pub key_variable: Option<String>,
    /// For `chatgpt`: the connection that the desktop app made for this project.
    pub binding: Option<String>,
}

/// What Argus remembers between runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeConfig {
    /// Whether it remembers anything.
    pub enabled: bool,
    /// `local`, `json`, `semantic`, `docker`, `qdrant` or `auto`.
    pub store: String,
    /// Vector store of a `local` memory.
    pub vector_backend: String,
    /// Address of a vector store that runs elsewhere.
    pub vector_url: Option<String>,
    /// Folder, where it is not the project's usual one.
    pub persist_dir: Option<String>,
    /// Model that turns text into vectors.
    pub embedding_model: String,
    /// What runs that model.
    pub embedding_backend: String,
    /// Address of Ollama, when it runs that model.
    pub embedding_url: String,
}

/// Where tests run.
#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionConfig {
    /// `local` or `capsule`.
    pub environment: String,
    /// Settings for `capsule`.
    pub capsule: CapsuleConfig,
}

/// How much a run may use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Seconds.
    pub max_seconds: Option<f64>,
    /// Tokens of the model service.
    pub max_tokens: Option<i64>,
}

/// The browser for websites. Only the Rust version reads these settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserConfig {
    /// The program, where it isn't one that is installed.
    pub path: Option<PathBuf>,
    /// Whether the browser walls its pages off from the computer. Evidence says when it
    /// doesn't.
    pub sandbox: bool,
}

/// The settings of a project.
#[derive(Clone, PartialEq)]
pub struct Config {
    /// Absolute folder of the project.
    pub project_dir: PathBuf,
    /// Model service.
    pub provider: ProviderConfig,
    /// Memory.
    pub knowledge: KnowledgeConfig,
    /// Place of execution.
    pub execution: ExecutionConfig,
    /// Time limit of a run. `None` means no limit.
    pub time_minutes: Option<f64>,
    /// Token limit of a run. `None` means no limit.
    pub max_tokens: Option<i64>,
    /// What an unproven step means. `None` if the project has not chosen.
    pub verdict_policy: Option<Policy>,
    /// The browser for websites.
    pub browser: BrowserConfig,
    /// The file as it is, with settings that Argus does not know. It can hold a key.
    pub raw: Mapping,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("project_dir", &self.project_dir)
            .field("provider", &self.provider)
            .field("knowledge", &self.knowledge)
            .field("execution", &self.execution)
            .field("time_minutes", &self.time_minutes)
            .field("max_tokens", &self.max_tokens)
            .field("verdict_policy", &self.verdict_policy)
            .field("browser", &self.browser)
            .finish_non_exhaustive()
    }
}

impl Config {
    /// Read the settings of a project. Without a file, the usual values apply.
    ///
    /// `session_provider` is the provider chosen in the desktop app for this session.
    ///
    /// # Errors
    /// The file can't be read, or holds a value that a setting can't have.
    pub fn load(
        project_dir: &Path,
        session_provider: Option<&str>,
        env: Environment<'_>,
    ) -> Result<Self, ConfigError> {
        let unreadable = |path: &Path, error: &dyn fmt::Display| {
            ConfigError::Unreadable(format!("{} can't be read: {error}", path.display()))
        };
        let project_dir =
            paths::resolve(project_dir).map_err(|error| unreadable(project_dir, &error))?;
        let file = project_dir.join(".argus").join("config.yaml");
        let raw = match std::fs::read(&file) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes)
                    .map_err(|_| unreadable(&file, &"it is not saved as UTF-8 text"))?;
                // It matters only for the columns in messages.
                let text = universal_newlines(&text);
                match yaml::from_str(&text).map_err(ConfigError::Yaml)? {
                    Value::Null => Mapping::default(),
                    Value::Map(settings) => settings.as_ref().clone(),
                    _ => {
                        return Err(ConfigError::invalid(
                            "Argus configuration must be a YAML mapping".to_owned(),
                        ));
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Mapping::default(),
            Err(error) => return Err(unreadable(&file, &error)),
        };
        Self::from_mapping(project_dir, raw, session_provider, env)
    }

    /// Read settings that are already in memory. `project_dir` has to be absolute.
    ///
    /// # Errors
    /// A setting has a value that it can't have.
    pub fn from_mapping(
        project_dir: PathBuf,
        raw: Mapping,
        session_provider: Option<&str>,
        env: Environment<'_>,
    ) -> Result<Self, ConfigError> {
        let root = Section::root(&raw);
        let provider = provider(&root, &project_dir, session_provider, env)?;
        let budgets = root.section("budgets")?;
        let verdict_policy = verdict_policy(&root)?;
        let browser = browser(&root, &project_dir)?;
        let knowledge = knowledge(&root.section("knowledge")?);
        let execution = root.section("execution")?;
        let execution = ExecutionConfig {
            environment: execution.text_or("environment", "local"),
            capsule: CapsuleConfig::read(&execution.section("capsule")?)?,
        };
        let time_minutes = match budgets.get("time_minutes") {
            None => Some(10.0),
            Some(value) if value.is_truthy() => Some(budgets.number("time_minutes", value)?),
            Some(_) => None,
        };
        let max_tokens = match budgets.given("max_tokens") {
            Some(value) => Some(budgets.whole("max_tokens", value)?),
            None => None,
        };
        Ok(Self {
            project_dir,
            provider,
            knowledge,
            execution,
            time_minutes,
            max_tokens,
            verdict_policy,
            browser,
            raw,
        })
    }

    /// The `.argus` folder.
    #[must_use]
    pub fn argus_dir(&self) -> PathBuf {
        self.project_dir.join(".argus")
    }

    /// The limits of a run, where a command line option wins over the settings. Ollama runs
    /// on the user's own computer, so its tokens are not limited.
    #[must_use]
    pub fn limits(&self, time_minutes: Option<f64>, max_tokens: Option<i64>) -> Limits {
        let minutes = time_minutes.or(self.time_minutes);
        Limits {
            max_seconds: minutes
                .filter(|minutes| *minutes != 0.0)
                .map(|minutes| minutes * 60.0),
            max_tokens: max_tokens
                .or(self.max_tokens)
                .filter(|_| self.provider.name != "ollama"),
        }
    }

    /// The folder set in `knowledge.persist_dir`. A relative one belongs to the project,
    /// wherever Argus was started.
    ///
    /// # Errors
    /// It begins with `~` and there is no such home folder.
    pub fn knowledge_dir(&self, env: Environment<'_>) -> Result<Option<PathBuf>, ConfigError> {
        let Some(setting) = &self.knowledge.persist_dir else {
            return Ok(None);
        };
        let path = paths::expand_home(setting, env).ok_or_else(|| {
            ConfigError::invalid(format!(
                "knowledge.persist_dir: no home folder found for {setting}"
            ))
        })?;
        Ok(Some(self.project_dir.join(path)))
    }
}

/// The active provider. `ARGUS_PROVIDER` wins over the session, and the session over the
/// file.
fn provider(
    root: &Section<'_>,
    project_dir: &Path,
    session: Option<&str>,
    env: Environment<'_>,
) -> Result<ProviderConfig, ConfigError> {
    let variable = |name: &str| env(name).filter(|value| !value.is_empty());
    let pinned = env("ARGUS_PROVIDER")
        .map(|name| crate::python::strip(&name).to_owned())
        .filter(|name| !name.is_empty());
    let in_file = root
        .given("provider")
        .cloned()
        .unwrap_or_else(|| Value::from("ollama"));
    // `ARGUS_MODEL` and the like may belong to the provider in the file. They don't follow
    // when the session uses another one.
    let other_session_provider =
        pinned.is_none() && session.is_some_and(|name| in_file != Value::from(name));
    let active = match pinned
        .as_deref()
        .or(session.filter(|name| !name.is_empty()))
    {
        Some(name) => Value::from(name),
        None => in_file,
    };
    if matches!(
        active,
        Value::Seq(_) | Value::Map(_) | Value::Set(_) | Value::Pairs(_)
    ) {
        return Err(ConfigError::invalid(
            "provider must be the name of a provider".to_owned(),
        ));
    }
    let name = active.to_text();
    let entry = root.section("providers")?.section_of(&active, &name)?;
    let override_from = |name: &str| (!other_session_provider).then(|| variable(name)).flatten();

    let model = override_from("ARGUS_MODEL")
        .or_else(|| entry.optional_text("model"))
        .unwrap_or_else(|| default_model(&name).to_owned());
    if name == "chatgpt" {
        // A project can't bring a key, another address or someone else's plan.
        return Ok(ProviderConfig {
            name,
            model,
            base_url: None,
            api_key: Secret::default(),
            key_variable: None,
            binding: entry.optional_text("binding"),
        });
    }
    let key_variable = entry.optional_text("api_key_env");
    let api_key = override_from("ARGUS_API_KEY")
        .map(Secret::from)
        .or_else(|| saved_key(entry.get("api_key_ref")?.as_str()?, project_dir, &name, env))
        .or_else(|| entry.optional_text("api_key").map(Secret::from))
        .or_else(|| env(key_variable.as_deref()?).map(Secret::from))
        .unwrap_or_default();
    Ok(ProviderConfig {
        name,
        model,
        base_url: override_from("ARGUS_BASE_URL").or_else(|| entry.optional_text("base_url")),
        api_key,
        key_variable,
        binding: None,
    })
}

/// The key that the desktop app saved on this computer for this project.
///
/// Settings files are shared, so a reference made in another folder or on another computer
/// is normal. It leads to nothing here, and the project's usual key applies.
fn saved_key(
    reference: &str,
    project_dir: &Path,
    provider: &str,
    env: Environment<'_>,
) -> Option<Secret> {
    let scope = format!("{}model/{provider}/", secret::desktop_scope(project_dir));
    if !reference.starts_with(&scope) {
        return None;
    }
    let name = SecretRef::parse(reference).ok()?;
    SecretStore::of_user(env).ok()?.get(&name).ok()?
}

fn default_model(provider: &str) -> &'static str {
    match provider {
        "chatgpt" => "",
        "anthropic" => "claude-sonnet-4-6",
        "openai" => "gpt-4o",
        "gemini" => "gemini-2.0-flash",
        _ => "gemma3:4b",
    }
}

fn browser(root: &Section<'_>, project_dir: &Path) -> Result<BrowserConfig, ConfigError> {
    let invalid = |message: &str| Err(ConfigError::invalid(message.to_owned()));
    let mut browser = BrowserConfig {
        path: None,
        sandbox: true,
    };
    let settings = match root.get("browser") {
        None | Some(Value::Null) => return Ok(browser),
        Some(Value::Map(settings)) => settings,
        Some(_) => return invalid("browser must be a mapping, for example browser: {path: ...}"),
    };
    for (name, value) in settings.iter() {
        match (name.as_str(), value) {
            (Some("path"), Value::Str(path)) if !path.is_empty() => {
                browser.path = Some(project_dir.join(&**path));
            }
            (Some("path"), Value::Null) => {}
            (Some("path"), _) => return invalid("browser.path must be the path of a browser"),
            (Some("sandbox"), Value::Bool(sandbox)) => browser.sandbox = *sandbox,
            (Some("sandbox"), _) => return invalid("browser.sandbox must be true or false"),
            // Older versions read no settings here, so a file may have any.
            _ => {}
        }
    }
    Ok(browser)
}

fn verdict_policy(root: &Section<'_>) -> Result<Option<Policy>, ConfigError> {
    let settings = match root.get("verdicts") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Map(settings)) => settings,
        Some(_) => {
            return Err(ConfigError::invalid(
                "verdicts must be a mapping, for example verdicts: {policy: strict}".to_owned(),
            ));
        }
    };
    let mut unknown: Vec<String> = settings
        .iter()
        .filter(|(key, _)| key.as_str() != Some("policy"))
        .map(|(key, _)| key.to_text())
        .collect();
    if !unknown.is_empty() {
        // A misspelled policy must not count as "not chosen".
        unknown.sort();
        return Err(ConfigError::invalid(format!(
            "verdicts has no setting {}; only policy is supported",
            unknown.join(", ")
        )));
    }
    settings
        .get("policy")
        .map(Policy::from_setting)
        .transpose()
        .map_err(ConfigError::invalid)
}

fn knowledge(section: &Section<'_>) -> KnowledgeConfig {
    // Without /proc, as on macOS, the local store can't keep its folder safe from swaps.
    let usual_store = if cfg!(windows) || Path::new("/proc/self/fd").is_dir() {
        "local"
    } else {
        "json"
    };
    KnowledgeConfig {
        enabled: section.get("enabled").is_none_or(Value::is_truthy),
        store: section.text_if_present("type", usual_store),
        vector_backend: section.text_if_present("vector_backend", "chroma"),
        vector_url: section.optional_text("vector_url"),
        persist_dir: section.optional_text("persist_dir"),
        embedding_model: section.text_if_present("embedding_model", "all-MiniLM-L6-v2"),
        embedding_backend: section.text_if_present("embedding_backend", "sentence-transformers"),
        embedding_url: section.text_if_present("embedding_url", "http://localhost:11434"),
    }
}
