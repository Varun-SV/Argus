//! Project settings against the recorded behaviour of the Python version
//! (`tests/golden/config`), and the parts that those files don't reach.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use argus_core::config::{Config, ConfigError};
use argus_core::yaml::{self, Mapping, Value};
use serde_json::{Map, Value as Json, json};

fn golden() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/config")
}

fn read_json(path: &Path) -> Json {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn nothing(_: &str) -> Option<String> {
    None
}

/// A value as `scripts/golden/export_config.py` writes it.
fn plain(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Int(number) => json!(number.as_i64().unwrap()),
        Value::Float(number) if number.is_nan() => json!({ "$float": "nan" }),
        Value::Float(number) if number.is_infinite() => {
            json!({ "$float": if *number > 0.0 { "inf" } else { "-inf" } })
        }
        Value::Float(number) => json!(number),
        Value::Str(text) => json!(&**text),
        Value::Date(date) => json!({ "$date": date.to_string() }),
        Value::Seq(items) => items.iter().map(plain).collect(),
        Value::Map(map) => plain_map(map),
        other => panic!("no golden file holds {other:?}"),
    }
}

fn plain_map(map: &Mapping) -> Json {
    if map.iter().all(|(key, _)| key.as_str().is_some()) {
        let entries = map
            .iter()
            .map(|(key, value)| (key.to_text(), plain(value)))
            .collect::<Map<_, _>>();
        return Json::Object(entries);
    }
    let entries: Vec<Json> = map
        .iter()
        .map(|(key, value)| json!([plain(key), plain(value)]))
        .collect();
    json!({ "$mapping": entries })
}

fn interpretation(config: &Config, home: &str) -> Json {
    let capsule = &config.execution.capsule;
    let knowledge = &config.knowledge;
    let provider = &config.provider;
    let limits = config.limits(None, None);
    let env = |name: &str| (name == "HOME" || name == "USERPROFILE").then(|| home.to_owned());
    let shown = |path: &Path| path.to_str().unwrap().replace('\\', "/");
    let mut value = json!({
        "argus_dir": shown(&config.argus_dir()),
        "project_dir": shown(&config.project_dir),
        "budgets": { "max_tokens": config.max_tokens, "time_minutes": config.time_minutes },
        "derived": {
            "budget": { "value": {
                "max_seconds": limits.max_seconds,
                "max_tokens": limits.max_tokens,
            } },
            "knowledge_persist_dir": {
                "value": config.knowledge_dir(&env).unwrap().as_deref().map(shown),
            },
        },
        "execution": {
            "environment": config.execution.environment,
            "capsule": {
                "agent_timeout_seconds": capsule.agent_timeout_seconds,
                "allow_dhcp": capsule.allow_dhcp,
                "allow_external_switch": capsule.allow_external_switch,
                "allow_insecure_http": capsule.allow_insecure_http,
                "allow_llm_mode_change": capsule.allow_llm_mode_change,
                "allowed_execution_modes": capsule.allowed_execution_modes,
                "boot_timeout_seconds": capsule.boot_timeout_seconds,
                "control_root": capsule.control_root,
                "cpu_count": capsule.cpu_count,
                "default_execution_mode": capsule.default_execution_mode,
                "disable_guest_file_copy": capsule.disable_guest_file_copy,
                "egress_allowlist": capsule.egress_allowlist,
                "environment_definition": capsule.environment_definition,
                "failure_allow_llm_reconnect": capsule.failure_allow_llm_reconnect,
                "failure_allow_reconnect": capsule.failure_allow_reconnect,
                "guest_address": capsule.guest_address,
                "guest_ca_cert": capsule.guest_ca_cert,
                "guest_input_mode": capsule.guest_input_mode,
                "guest_os": capsule.guest_os,
                "guest_port": capsule.guest_port,
                "guest_token_env": argus_core::config::GUEST_TOKEN_ENV,
                "guest_token_ref": capsule.guest_token_ref,
                "guest_transport": capsule.guest_transport,
                "image": capsule.image,
                "image_cache_root": capsule.image_cache_root,
                "image_format": capsule.image_format,
                "libvirt_arch": capsule.libvirt_arch,
            },
        },
        "knowledge": {
            "embedding_backend": knowledge.embedding_backend,
            "embedding_model": knowledge.embedding_model,
            "embedding_url": knowledge.embedding_url,
            "enabled": knowledge.enabled,
            "persist_dir": knowledge.persist_dir,
            "type": knowledge.store,
            "vector_backend": knowledge.vector_backend,
            "vector_url": knowledge.vector_url,
        },
        "provider": {
            "account": "",
            "api_key": provider.api_key.expose(),
            "base_url": provider.base_url,
            "model": provider.model,
            "type": provider.name,
        },
        "raw": plain_map(&config.raw),
    });
    let fields = value["execution"]["capsule"].as_object_mut().unwrap();
    for (name, text) in [
        ("libvirt_machine", &capsule.libvirt_machine),
        ("libvirt_network_cidr", &capsule.libvirt_network_cidr),
        ("libvirt_qemu_group", &capsule.libvirt_qemu_group),
        ("libvirt_uri", &capsule.libvirt_uri),
        ("network_mode", &capsule.network_mode),
        ("provider", &capsule.provider),
        (
            "provisioning_evidence_root",
            &capsule.provisioning_evidence_root,
        ),
        ("switch_name", &capsule.switch_name),
        ("vm_root", &capsule.vm_root),
    ] {
        fields.insert(name.to_owned(), json!(text));
    }
    fields.insert("memory_mb".to_owned(), json!(capsule.memory_mb));
    fields.insert(
        "retain_on_failure".to_owned(),
        json!(capsule.retain_on_failure),
    );
    fields.insert(
        "rotate_session_token".to_owned(),
        json!(capsule.rotate_session_token),
    );
    if let Some(policy) = config.verdict_policy {
        value["verdict_policy"] = json!(policy.name());
    }
    value
}

/// Name every place where two values differ.
fn differences(place: &str, wanted: &Json, found: &Json, wrong: &mut Vec<String>) {
    if let (Json::Object(a), Json::Object(b)) = (wanted, found) {
        for key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
            differences(&format!("{place}.{key}"), &wanted[key], &found[key], wrong);
        }
    } else if wanted != found {
        wrong.push(format!("{place}: {wanted} in Python, {found} here"));
    }
}

/// Refusals that Python words as an internal error. Argus names the setting instead.
const OWN_WORDS: &[(&str, &str)] = &[
    (
        "capsule-memory-not-a-number",
        "execution.capsule.memory_mb must be a whole number, got: 'lots'",
    ),
    ("wrong-type-budgets-string", "budgets must be a mapping"),
    (
        "wrong-type-capsule-string",
        "execution.capsule must be a mapping",
    ),
    ("wrong-type-execution-string", "execution must be a mapping"),
    ("wrong-type-knowledge-list", "knowledge must be a mapping"),
    (
        "wrong-type-max-tokens",
        "budgets.max_tokens must be a whole number, got: 'many'",
    ),
    (
        "wrong-type-provider-entry-string",
        "providers.ollama must be a mapping",
    ),
    ("wrong-type-providers-list", "providers must be a mapping"),
    (
        "wrong-type-time-minutes",
        "budgets.time_minutes must be a number, got: 'ten'",
    ),
];

#[test]
fn settings_mean_what_they_mean_in_python() {
    let own_words: BTreeMap<_, _> = OWN_WORDS.iter().copied().collect();
    let folder = tempfile::tempdir().unwrap();
    let mut wrong = Vec::new();
    let mut cases = 0;
    for file in fs::read_dir(golden().join("expected/config")).unwrap() {
        let file = file.unwrap().path();
        let expected = read_json(&file);
        let case = file.file_stem().unwrap().to_str().unwrap();
        cases += 1;

        let project = folder.path().join(case);
        fs::create_dir_all(project.join(".argus")).unwrap();
        let input = golden().join(format!("cases/config/{case}.yaml"));
        if input.exists() {
            fs::copy(input, project.join(".argus/config.yaml")).unwrap();
        }
        let variables = &expected["input"]["env"];
        let env = |name: &str| variables[name].as_str().map(str::to_owned);
        let session = expected["input"]["provider_argument"].as_str();

        let found = match Config::load(&project, session, &env) {
            Ok(config) => {
                let project = config.project_dir.to_str().unwrap().replace('\\', "/");
                let home = format!("{project}-home");
                let text = interpretation(&config, &home).to_string();
                let text = text.replace(&home, "<HOME>").replace(&project, "<PROJECT>");
                // On Windows a path without a drive is on the drive of the project.
                let drive = project.split('/').next().unwrap();
                let text = text.replace(&format!("{drive}/srv/"), "/srv/");
                serde_json::from_str(&text).unwrap()
            }
            Err(error) => json!({ "refused": error.to_string() }),
        };
        let wanted = if expected["outcome"] == "loaded" {
            let mut value = expected["value"].clone();
            value["derived"]
                .as_object_mut()
                .unwrap()
                .remove("secret_references");
            // A number as the provider's name is kept as text here.
            if let Some(name) = value["provider"]["type"].as_i64() {
                value["provider"]["type"] = json!(name.to_string());
            }
            if value["knowledge"]["type"] == "local" && !expected_store_is_local() {
                let chosen = expected["value"]["raw"]["knowledge"]["type"].is_string();
                value["knowledge"]["type"] = json!(if chosen { "local" } else { "json" });
            }
            value
        } else if let Some(words) = own_words.get(case) {
            json!({ "refused": words })
        } else {
            json!({ "refused": expected["error"]["message"] })
        };
        differences(case, &wanted, &found, &mut wrong);
    }
    assert!(cases > 70, "only {cases} cases found");
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The usual memory depends on the system. The files were written on Linux.
fn expected_store_is_local() -> bool {
    cfg!(windows) || Path::new("/proc/self/fd").is_dir()
}

fn settings(text: &str) -> Result<Config, ConfigError> {
    settings_with(text, None, &nothing)
}

fn settings_with(
    text: &str,
    session: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Config, ConfigError> {
    let Value::Map(raw) = yaml::from_str(text).unwrap() else {
        panic!("{text:?} is no mapping");
    };
    Config::from_mapping(std::env::temp_dir(), raw.as_ref().clone(), session, env)
}

#[test]
fn a_key_is_never_shown() {
    let config = settings("provider: openai\nproviders: {openai: {api_key: sk-hidden}}").unwrap();
    assert_eq!(config.provider.api_key.expose(), "sk-hidden");
    assert!(!format!("{config:?}").contains("sk-hidden"));

    // A key in the wrong place is refused without being repeated.
    let error = settings("provider: openai\nproviders: {openai: sk-hidden}").unwrap_err();
    assert_eq!(error.to_string(), "providers.openai must be a mapping");
}

#[test]
fn a_chatgpt_project_brings_no_key_or_address() {
    let text = "provider: chatgpt\nproviders:\n  chatgpt: {binding: abc, api_key: k, base_url: u}";
    let env = |name: &str| name.starts_with("ARGUS_").then(|| "from-env".to_owned());
    let env = |name: &str| env(name).filter(|_| name != "ARGUS_PROVIDER");
    let provider = settings_with(text, None, &env).unwrap().provider;
    assert!(provider.api_key.is_empty());
    assert_eq!(provider.base_url, None);
    assert_eq!(provider.binding.as_deref(), Some("abc"));
    assert_eq!(provider.model, "from-env");
    assert_eq!(settings(text).unwrap().provider.model, "");
}

#[test]
fn a_session_provider_does_not_inherit_the_environment() {
    let text = "provider: ollama\nproviders: {openai: {api_key_env: MY_KEY}}";
    let env = |name: &str| match name {
        "ARGUS_MODEL" | "ARGUS_BASE_URL" | "ARGUS_API_KEY" => Some("meant for ollama".to_owned()),
        "MY_KEY" => Some("mine".to_owned()),
        _ => None,
    };
    let provider = settings_with(text, Some("openai"), &env).unwrap().provider;
    assert_eq!(
        (provider.model.as_str(), provider.api_key.expose()),
        ("gpt-4o", "mine")
    );
    assert_eq!(provider.base_url, None);
    // The same provider as in the file is no other provider.
    let provider = settings_with(text, Some("ollama"), &env).unwrap().provider;
    assert_eq!(provider.model, "meant for ollama");
}

#[test]
fn options_of_a_command_win_over_the_settings() {
    let config = settings("provider: openai\nbudgets: {time_minutes: 2, max_tokens: 5}").unwrap();
    let limits = config.limits(Some(0.5), Some(7));
    assert_eq!(
        (limits.max_seconds, limits.max_tokens),
        (Some(30.0), Some(7))
    );
    assert_eq!(config.limits(Some(0.0), None).max_seconds, None);
}

#[test]
fn refusals_name_the_setting() {
    for (text, message) in [
        ("provider: [a]", "provider must be the name of a provider"),
        (
            "budgets: {max_tokens: [1]}",
            "budgets.max_tokens must be a whole number, got: [1]",
        ),
        (
            "budgets: {max_tokens: .inf}",
            "budgets.max_tokens must be a whole number, got: inf",
        ),
        (
            "budgets: {max_tokens: 99999999999999999999}",
            "budgets.max_tokens must be a whole number, got: 99999999999999999999",
        ),
        (
            "verdicts: {polcy: strict, 1: x}",
            "verdicts has no setting 1, polcy; only policy is supported",
        ),
        (
            "verdicts: {policy: null}",
            "verdicts.policy must be one of strict, report, got: None",
        ),
        (
            "execution: {capsule: {allowed_execution_modes: [[isolated]]}}",
            "execution.capsule.allowed_execution_modes must list supported modes",
        ),
    ] {
        assert_eq!(settings(text).unwrap_err().to_string(), message, "{text}");
    }
}

#[test]
fn a_file_that_is_not_utf_8_is_refused() {
    let project = tempfile::tempdir().unwrap();
    fs::create_dir(project.path().join(".argus")).unwrap();
    fs::write(
        project.path().join(".argus/config.yaml"),
        b"provider: caf\xe9",
    )
    .unwrap();
    let error = Config::load(project.path(), None, &nothing).unwrap_err();
    assert!(matches!(error, ConfigError::Unreadable(_)), "{error:?}");
    assert!(error.to_string().contains("config.yaml"), "{error}");
}

/// The text of a constant in `argus/config.py`.
fn python_text(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../argus/config.py");
    let source = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    let start = format!("{name} = \"\"\"\\\n");
    let text = source.split_once(&start).unwrap().1;
    text.split_once("\"\"\"").unwrap().0.replace("\\\\", "\\")
}

#[test]
fn a_new_project_gets_the_same_files_as_from_python() {
    let folder = tempfile::tempdir().unwrap();
    let project = folder.path().join("new");
    let argus_dir = argus_core::project::init(&project).unwrap();
    let read = |name: &str| fs::read_to_string(argus_dir.join(name)).unwrap();
    assert_eq!(read("config.yaml"), python_text("DEFAULT_CONFIG"));
    assert_eq!(read("notepad.test.yaml"), python_text("EXAMPLE_TEST"));
    assert!(argus_dir.join("runs").is_dir() && argus_dir.join("roam").is_dir());
    let config = Config::load(&project, None, &nothing).unwrap();
    assert_eq!(config.provider.model, "gemma3:4b");

    // Files that are there stay as they are.
    fs::write(argus_dir.join("config.yaml"), "provider: openai\n").unwrap();
    argus_core::project::init(&project).unwrap();
    assert_eq!(read("config.yaml"), "provider: openai\n");
}
