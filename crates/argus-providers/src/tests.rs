//! Requests to a stand-in for the services, on this computer.

mod stand_in;

use std::sync::Arc;
use std::time::Duration;

use argus_core::config::ProviderConfig;
use argus_core::secret::Secret;
use argus_core::tokens::Tracker;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde_json::{Value, json};

use crate::anthropic::Anthropic;
use crate::{Embeddings, Pictures, Problem, Provider, Question, Readiness, Service, State, check};
use stand_in::{Request, StandIn};

const KEY: &str = "key-that-nobody-may-see";
const WORDS: Question<'_> = Question {
    system: "You test apps.",
    user: "What now?",
    pictures: &[],
};

fn settings(name: &str, address: Option<&str>) -> ProviderConfig {
    ProviderConfig {
        name: name.to_owned(),
        model: "model-1".to_owned(),
        base_url: address.map(str::to_owned),
        api_key: Secret::from(KEY.to_owned()),
        key_variable: Some("SOME_KEY".to_owned()),
        binding: None,
    }
}

/// A service that is really the stand-in.
fn provider(name: &str, server: &StandIn) -> Provider {
    let settings = settings(name, Some(&server.address));
    let mut provider = Provider::new(&settings, Arc::new(Tracker::default())).unwrap();
    if name == "anthropic" {
        // Settings can't send its key to another address.
        let service = Anthropic::new("model-1", &settings.api_key, &server.address);
        provider.service = Service::Anthropic(service.unwrap());
    }
    provider
}

/// What each service answers to a question.
fn answer(name: &str, text: &str) -> Value {
    match name {
        "ollama" => json!({
            "message": { "role": "assistant", "content": text },
            "prompt_eval_count": 7, "eval_count": 3,
        }),
        "anthropic" => json!({
            "content": [{ "type": "thinking", "thinking": "hm" }, { "type": "text", "text": text }],
            "usage": { "input_tokens": 7, "output_tokens": 3 },
        }),
        _ => json!({
            "choices": [{ "message": { "content": text } }],
            "usage": { "prompt_tokens": 7, "completion_tokens": 3 },
        }),
    }
}

/// Nothing that is printed may hold the key, the address or words of the service.
fn holds_no_secret(text: &str, server: &StandIn) {
    for secret in [KEY, &server.address, "words of the service"] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[tokio::test]
async fn every_service_is_asked_in_its_own_way() {
    let picture = b"a picture".to_vec();
    let encoded = BASE64_STANDARD.encode(&picture);
    let system = json!({ "role": "system", "content": "You test apps." });
    for (name, path, header, body) in [
        (
            "ollama",
            "/api/chat",
            None,
            json!({
                "model": "model-1",
                "messages": [
                    system,
                    { "role": "user", "content": "What now?", "images": [encoded] },
                ],
                "stream": false,
            }),
        ),
        (
            "anthropic",
            "/v1/messages",
            Some(("x-api-key", KEY.to_owned())),
            json!({
                "model": "model-1",
                "max_tokens": 2048,
                "system": "You test apps.",
                "messages": [{ "role": "user", "content": [
                    { "type": "image", "source": {
                        "type": "base64", "media_type": "image/png", "data": encoded,
                    } },
                    { "type": "text", "text": "What now?" },
                ] }],
            }),
        ),
        (
            "litellm",
            "/chat/completions",
            Some(("authorization", format!("Bearer {KEY}"))),
            json!({
                "model": "model-1",
                "messages": [
                    system,
                    { "role": "user", "content": [
                        { "type": "image_url", "image_url": {
                            "url": format!("data:image/png;base64,{encoded}"),
                        } },
                        { "type": "text", "text": "What now?" },
                    ] },
                ],
                "max_tokens": 2048,
            }),
        ),
    ] {
        let server = StandIn::start(move |_| (200, answer(name, "Press OK."))).await;
        let provider = provider(name, &server);
        let question = Question {
            pictures: std::slice::from_ref(&picture),
            ..WORDS
        };
        let got = provider.chat(&question).await.unwrap();
        assert_eq!(
            (got.text.as_str(), got.prompt_tokens, got.completion_tokens),
            ("Press OK.", 7, 3)
        );
        assert_eq!(provider.tracker.usage().total_tokens(), 10);
        let [request] = &server.requests()[..] else {
            panic!("{name}: more than one request");
        };
        assert_eq!(
            (request.method.as_str(), request.path.as_str()),
            ("POST", path)
        );
        assert_eq!(request.json(), body, "{name}");
        match header {
            Some((header, value)) => assert_eq!(request.header(header), Some(value.as_str())),
            // Ollama needs no key. It may be on another computer, which has no use for one.
            None => assert!(!request.head.contains(KEY)),
        }
        assert_eq!(provider.describe(), format!("{name}:model-1"));
        holds_no_secret(
            &format!("{provider:?}").replace(&server.address, ""),
            &server,
        );
    }
}

#[tokio::test]
async fn each_problem_has_its_kind_and_no_secret() {
    for name in ["ollama", "anthropic", "litellm"] {
        for (status, problem) in [
            (307, Problem::Refused),
            (400, Problem::Refused),
            (401, Problem::KeyRefused),
            (403, Problem::KeyRefused),
            (404, Problem::NoSuchModel),
            (408, Problem::TimedOut),
            (413, Problem::Refused),
            (429, Problem::LimitReached),
            (500, Problem::ServiceDown),
            (503, Problem::ServiceDown),
            (504, Problem::TimedOut),
            (529, Problem::ServiceDown),
        ] {
            let server = StandIn::start(move |request| {
                let words = format!("words of the service about {}", request.head);
                (status, json!({ "error": { "message": words } }))
            })
            .await;
            let provider = provider(name, &server);
            let error = provider.chat(&WORDS).await.unwrap_err();
            assert_eq!(error.problem, problem, "{name} {status}");
            holds_no_secret(&format!("{error} {error:?}"), &server);
            // Nothing is asked again, and no other address gets the key.
            assert_eq!(server.requests().len(), 1);
            assert_eq!(provider.tracker.usage().calls, 0);
        }
    }
}

#[tokio::test]
async fn answers_that_are_none_are_problems() {
    for name in ["ollama", "anthropic", "litellm"] {
        let mut odd = vec![
            json!([]),
            json!("words of the service"),
            json!(null),
            json!({ "error": "words of the service" }),
        ];
        // Negative and broken counts must not get into the sums.
        let mut counts = answer(name, "ok");
        *counts
            .pointer_mut(match name {
                "ollama" => "/eval_count",
                "anthropic" => "/usage/output_tokens",
                _ => "/usage/completion_tokens",
            })
            .unwrap() = json!("many");
        odd.push(counts);
        for odd in odd {
            let text = odd.to_string();
            let server = StandIn::start(move |_| (200, odd.clone())).await;
            let error = provider(name, &server).chat(&WORDS).await.unwrap_err();
            assert_eq!(error.problem, Problem::OddAnswer, "{name} {text}");
            holds_no_secret(&error.to_string(), &server);
        }
        // An answer without words is none either, but it was paid for.
        let server = StandIn::start(move |_| (200, answer(name, " \n"))).await;
        let provider = provider(name, &server);
        let error = provider.chat(&WORDS).await.unwrap_err();
        assert_eq!(error.problem, Problem::OddAnswer);
        assert_eq!(provider.tracker.usage().total_tokens(), 10);
    }
    let server = StandIn::start(|_| (200, Value::from("x".repeat(33 * 1024 * 1024)))).await;
    let error = provider("ollama", &server).chat(&WORDS).await.unwrap_err();
    assert!(error.to_string().contains("too long"), "{error}");
}

#[tokio::test]
async fn silence_and_closed_doors_end_soon() {
    let server = StandIn::silent().await;
    let silent = provider("litellm", &server);
    let error = silent
        .ask(&WORDS, Duration::from_millis(80))
        .await
        .unwrap_err();
    assert_eq!(error.problem, Problem::TimedOut);

    let server = StandIn::closed().await;
    for name in ["ollama", "anthropic", "litellm"] {
        let error = provider(name, &server).chat(&WORDS).await.unwrap_err();
        assert_eq!(error.problem, Problem::Unreachable, "{name}");
        holds_no_secret(&format!("{error} {error:?}"), &server);
    }
}

#[test]
fn settings_that_cannot_work_send_nothing() {
    let new = |settings: &ProviderConfig| {
        let error = Provider::new(settings, Arc::new(Tracker::default())).unwrap_err();
        (error.problem, error.to_string())
    };
    for name in ["anthropic", "openai", "azure", "gemini", "litellm"] {
        let mut without_key = settings(name, None);
        without_key.api_key = Secret::from(" \n".to_owned());
        let (problem, message) = new(&without_key);
        assert_eq!(problem, Problem::NoKey);
        for part in [name, "SOME_KEY", "ARGUS_API_KEY", "started again"] {
            assert!(message.contains(part), "{message}");
        }
        let mut odd_key = settings(name, Some("http://localhost"));
        odd_key.api_key = Secret::from(format!("{KEY}\u{0}"));
        let (problem, message) = new(&odd_key);
        assert_eq!(problem, Problem::Settings);
        assert!(!message.contains(KEY), "{message}");
    }
    for (name, address, part) in [
        ("azure", None, "base_url"),
        ("litellm", None, "base_url"),
        ("nobody", None, "ollama, chatgpt, anthropic"),
        ("chatgpt", None, "ChatGPT"),
        ("ollama", Some("localhost:11434"), "http://"),
        ("ollama", Some("file:///etc/passwd"), "http://"),
        (
            "openai",
            Some("http://name:password@host/?key=1"),
            "http://",
        ),
    ] {
        let (problem, message) = new(&settings(name, address));
        assert_eq!(problem, Problem::Settings);
        assert!(message.contains(part), "{message}");
        assert!(!message.contains("password"), "{message}");
    }
}

/// What Ollama says about a model, and whether it then sees pictures.
#[tokio::test]
async fn ollama_says_whether_a_model_sees() {
    for (model, sees) in [
        (
            json!({ "capabilities": ["completion", "vision"] }),
            Ok(true),
        ),
        (
            json!({ "capabilities": ["Completion", "Vision"] }),
            Ok(true),
        ),
        (
            json!({ "capabilities": ["completion", "tools"] }),
            Ok(false),
        ),
        // This is about the list alone, which newer versions have.
        (
            json!({ "capabilities": ["completion"], "projector_info": {} }),
            Ok(false),
        ),
        (
            json!({ "capabilities": ["embedding"] }),
            Err(Problem::WrongModel),
        ),
        (
            json!({ "details": { "families": ["llama", "clip"] } }),
            Ok(true),
        ),
        (json!({ "details": { "families": ["llama"] } }), Ok(false)),
        (json!({ "details": { "families": null } }), Ok(false)),
        (
            json!({ "model_info": { "x.vision.block_count": 1 } }),
            Ok(true),
        ),
        (
            json!({ "projector_info": { "x.block_count": 1 } }),
            Ok(true),
        ),
        // Nothing is known about a model that isn't described.
        (json!({}), Err(Problem::OddAnswer)),
        (json!({ "license": "MIT" }), Err(Problem::OddAnswer)),
        (json!({ "capabilities": [] }), Err(Problem::OddAnswer)),
        (
            json!({ "details": {}, "model_info": null, "projector_info": {} }),
            Err(Problem::OddAnswer),
        ),
        (json!({ "details": "llama" }), Err(Problem::OddAnswer)),
        (
            json!({ "details": { "families": ["llama"] }, "model_info": [] }),
            Err(Problem::OddAnswer),
        ),
        (json!({ "capabilities": "vision" }), Err(Problem::OddAnswer)),
        (json!({ "capabilities": [1] }), Err(Problem::OddAnswer)),
    ] {
        let text = model.to_string();
        let server = StandIn::start(move |_| (200, model.clone())).await;
        let provider = provider("ollama", &server);
        for _ in 0..2 {
            let got = provider.sees().await.map_err(|error| error.problem);
            assert_eq!(got, sees, "{text}");
        }
        // Only an answer is remembered.
        assert_eq!(server.requests().len(), if sees.is_ok() { 1 } else { 2 });
        assert_eq!(server.requests()[0].json(), json!({ "model": "model-1" }));
    }
}

#[tokio::test]
async fn other_services_are_shown_a_picture() {
    for (status, sees) in [
        (200, Ok(true)),
        (400, Ok(false)),
        (415, Ok(false)),
        (422, Ok(false)),
        // ARG-30: these say nothing about pictures.
        (401, Err(Problem::KeyRefused)),
        (404, Err(Problem::NoSuchModel)),
        (413, Err(Problem::Refused)),
        (429, Err(Problem::LimitReached)),
        (500, Err(Problem::ServiceDown)),
    ] {
        let server = StandIn::start(move |_| (status, answer("litellm", ""))).await;
        let provider = provider("litellm", &server);
        for _ in 0..2 {
            let got = provider.sees().await.map_err(|error| error.problem);
            assert_eq!(got, sees, "{status}");
        }
        assert_eq!(server.requests().len(), if sees.is_ok() { 1 } else { 2 });
        let sent = server.requests()[0].json();
        let url = sent.pointer("/messages/1/content/0/image_url/url").unwrap();
        let picture = url.as_str().unwrap().strip_prefix("data:image/png;base64,");
        let picture = BASE64_STANDARD.decode(picture.unwrap()).unwrap();
        assert!(picture.starts_with(b"\x89PNG\r\n\x1a\n") && picture.ends_with(b"IEND\xaeB`\x82"));
        let question = Question {
            pictures: std::slice::from_ref(&picture),
            ..WORDS
        };
        if sees == Ok(false) {
            let error = provider.chat(&question).await.unwrap_err();
            assert_eq!(error.problem, Problem::WrongModel);
            assert_eq!(server.requests().len(), 1);
        }
    }
    let server = StandIn::closed().await;
    assert_eq!(provider("anthropic", &server).sees().await, Ok(true));
}

#[tokio::test]
async fn newer_models_get_the_limit_by_its_newer_name() {
    let server = StandIn::start(|request| {
        if request.json().get("max_tokens").is_some() {
            let words = "Unsupported parameter: 'max_tokens'. Use 'max_completion_tokens' instead.";
            (400, json!({ "error": { "message": words } }))
        } else {
            (200, answer("openai", "ok"))
        }
    })
    .await;
    let provider = provider("openai", &server);
    for _ in 0..2 {
        assert_eq!(provider.chat(&WORDS).await.unwrap().text, "ok");
    }
    let limits: Vec<_> = server
        .requests()
        .iter()
        .map(|request| request.json().get("max_completion_tokens").is_some())
        .collect();
    assert_eq!(limits, [false, true, true]);
}

#[tokio::test]
async fn gemini_reports_a_wrong_key_as_a_wrong_request() {
    for (words, problem) in [
        (
            json!({ "message": "Please pass a valid API key" }),
            Problem::KeyRefused,
        ),
        (
            json!({ "details": [{ "reason": "API_KEY_INVALID" }] }),
            Problem::KeyRefused,
        ),
        (json!({ "message": "Unknown field" }), Problem::Refused),
    ] {
        let server = StandIn::start(move |_| (400, json!([{ "error": words }]))).await;
        let gemini = provider("gemini", &server);
        assert_eq!(gemini.chat(&WORDS).await.unwrap_err().problem, problem);
        let sees = gemini.sees().await.map_err(|error| error.problem);
        assert_eq!(sees.is_err(), problem == Problem::KeyRefused);
    }
}

/// Settings, key, connection, model and pictures.
/// A model that can't chat is reported as an error. The same words elsewhere mean nothing.
#[tokio::test]
async fn only_an_error_says_that_a_model_cannot_chat() {
    let words = "\"model-1\" does not support chat";
    for status in [200, 400] {
        let server = StandIn::start(move |_| (status, json!({ "error": words }))).await;
        let provider = provider("ollama", &server);
        let error = provider.chat(&WORDS).await.unwrap_err();
        assert_eq!(error.problem, Problem::WrongModel, "{status}");
        let error = provider.sees().await.unwrap_err();
        assert_eq!(error.problem, Problem::WrongModel, "{status}");
    }
    let server = StandIn::start(move |_| (200, answer("ollama", words))).await;
    let said = provider("ollama", &server).chat(&WORDS).await.unwrap();
    assert_eq!(said.text, words);
    let described = json!({ "capabilities": ["completion", "vision"], "template": words });
    let server = StandIn::start(move |_| (200, described.clone())).await;
    assert!(provider("ollama", &server).sees().await.unwrap());
}

fn states(found: &Readiness) -> (State, Option<State>, State, State, Pictures) {
    (
        found.settings,
        found.key,
        found.reachable,
        found.model,
        found.pictures,
    )
}

fn ollama_with(
    models: &'static [&'static str],
    status: u16,
    model: &'static str,
) -> impl Fn(&Request) -> (u16, Value) + Send + 'static {
    move |request| match request.path.as_str() {
        "/api/tags" => {
            let models: Vec<Value> = models.iter().map(|name| json!({ "name": name })).collect();
            (200, json!({ "models": models }))
        }
        _ if model == "nothing" => (status, json!({})),
        _ => (status, json!({ "capabilities": [model] })),
    }
}

#[tokio::test]
async fn readiness_of_ollama() {
    use State::{No, NotChecked, Yes};
    for (models, status, kind, expected, problem) in [
        (
            &["a:1", "model-1:latest"][..],
            200,
            "vision",
            (Yes, Yes, Pictures::Seen),
            None,
        ),
        (
            &["Model-1"],
            200,
            "completion",
            (Yes, Yes, Pictures::NotSeen),
            None,
        ),
        (
            &["model-1"],
            500,
            "",
            (Yes, Yes, Pictures::NotKnown),
            Some(Problem::ServiceDown),
        ),
        // Ollama knows models by more names than the one in its list.
        (&["other"], 200, "vision", (Yes, Yes, Pictures::Seen), None),
        (
            &["model-1:4b"],
            404,
            "",
            (Yes, No, Pictures::NotKnown),
            Some(Problem::NoSuchModel),
        ),
        // An answer that says nothing doesn't show that the model is there.
        (
            &["other"],
            200,
            "nothing",
            (Yes, NotChecked, Pictures::NotKnown),
            Some(Problem::OddAnswer),
        ),
        (
            &["other"],
            500,
            "",
            (Yes, NotChecked, Pictures::NotKnown),
            Some(Problem::ServiceDown),
        ),
        (
            &[],
            200,
            "",
            (Yes, No, Pictures::NotKnown),
            Some(Problem::NoSuchModel),
        ),
        (
            &["model-1"],
            200,
            "embedding",
            (Yes, No, Pictures::NotKnown),
            Some(Problem::WrongModel),
        ),
    ] {
        let server = StandIn::start(ollama_with(models, status, kind)).await;
        let settings = settings("ollama", Some(&server.address));
        let found = check(&settings, Arc::new(Tracker::default())).await;
        let (reachable, model, pictures) = expected;
        assert_eq!(
            states(&found),
            (Yes, None, reachable, model, pictures),
            "{models:?}"
        );
        assert_eq!(found.problem.as_ref().map(|error| error.problem), problem);
        assert_eq!(found.is_ready(), model == Yes);
    }
    let server = StandIn::closed().await;
    let found = provider("ollama", &server).readiness().await;
    assert_eq!(
        states(&found),
        (Yes, None, No, NotChecked, Pictures::NotKnown)
    );
}

#[tokio::test]
async fn readiness_of_services_with_a_key() {
    use State::{No, NotChecked, Yes};
    let unknown = Pictures::NotKnown;
    for (status, expected) in [
        (200, (Yes, Some(Yes), Yes, Yes, Pictures::Seen)),
        (401, (Yes, Some(No), Yes, NotChecked, unknown)),
        (404, (Yes, Some(Yes), Yes, No, unknown)),
        (429, (Yes, Some(NotChecked), Yes, NotChecked, unknown)),
        (400, (Yes, Some(NotChecked), Yes, NotChecked, unknown)),
        (502, (Yes, Some(NotChecked), No, NotChecked, unknown)),
    ] {
        for name in ["anthropic", "litellm"] {
            let server = StandIn::start(move |_| (status, answer(name, "ok"))).await;
            let found = provider(name, &server).readiness().await;
            assert_eq!(states(&found), expected, "{name} {status}");
            assert_eq!(found.problem.is_none(), status == 200);

            // A model that says nothing is of no use, whatever the status is.
            let server = StandIn::start(move |_| (200, answer(name, " "))).await;
            let found = provider(name, &server).readiness().await;
            assert_eq!(states(&found), (Yes, Some(Yes), Yes, No, unknown), "{name}");
            assert_eq!(found.problem.unwrap().problem, Problem::OddAnswer);
        }
    }
    // The model works, and only the question about pictures meets a limit.
    let server = StandIn::start(|request| {
        if request.json().to_string().contains("image_url") {
            (429, json!({}))
        } else {
            (200, answer("litellm", "ok"))
        }
    })
    .await;
    let found = provider("litellm", &server).readiness().await;
    assert!(found.is_ready());
    assert_eq!(found.pictures, Pictures::NotKnown);
    assert_eq!(found.problem.unwrap().problem, Problem::LimitReached);

    let mut without_key = settings("openai", None);
    without_key.api_key = Secret::default();
    let found = check(&without_key, Arc::new(Tracker::default())).await;
    assert_eq!(
        states(&found),
        (Yes, Some(No), NotChecked, NotChecked, unknown)
    );
    let found = check(&settings("nobody", None), Arc::new(Tracker::default())).await;
    assert_eq!(states(&found), (No, None, NotChecked, NotChecked, unknown));
}

#[tokio::test]
async fn embeddings_are_checked() {
    let texts = ["one".to_owned(), "two".to_owned()];
    let good = json!([[0.5, -1], [0, 2]]);
    for (vectors, is_good) in [
        (good, true),
        (json!([[0.5, 1]]), false),
        (json!([[0.5, 1], [1]]), false),
        (json!([[0, 0], [1, 2]]), false),
        (json!([[], []]), false),
        (json!([["1", 1], [1, 2]]), false),
        (json!([[1e40, 1], [1, 2]]), false),
        (json!({}), false),
    ] {
        let text = vectors.to_string();
        let server = StandIn::start(move |_| (200, json!({ "embeddings": vectors }))).await;
        let model = Embeddings::in_ollama(" embed-1 ", Some(&server.address)).unwrap();
        let got = model.embed(&texts).await;
        if is_good {
            assert_eq!(got.unwrap(), [[0.5, -1.0], [0.0, 2.0]]);
            let request = &server.requests()[0];
            assert_eq!(request.path, "/api/embed");
            assert_eq!(
                request.json(),
                json!({ "model": "embed-1", "input": texts })
            );
        } else {
            assert_eq!(got.unwrap_err().problem, Problem::OddAnswer, "{text}");
        }
        assert!(model.embed(&[]).await.unwrap().is_empty());
        assert_eq!(server.requests().len(), 1);
    }
    for address in [
        "http://192.168.0.2:11434",
        "https://ollama.example",
        "http://localhost.example",
        "http://name:word@localhost",
        "http://localhost/path",
        "http://localhost/?query",
        "http://localhost\\@example.com",
        "localhost",
    ] {
        let error = Embeddings::in_ollama("embed-1", Some(address)).unwrap_err();
        assert_eq!(error.problem, Problem::Settings, "{address}");
    }
    for address in [
        None,
        Some(""),
        Some("http://[::1]:11434/"),
        Some("http://127.0.0.1"),
    ] {
        assert!(
            Embeddings::in_ollama("embed-1", address).is_ok(),
            "{address:?}"
        );
    }
    assert!(Embeddings::in_ollama(" ", None).is_err());
}
