//! `argus-next run` and `argus-next roam` with real programs, and a small web server in place of Ollama.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};

use serde_json::{Value, json};
use tempfile::TempDir;

/// The program that these tests start: Argus itself, because it is there on every system.
fn program(arguments: &str) -> String {
    format!("\"{}\" {arguments}", env!("CARGO_BIN_EXE_argus-next"))
}

/// A project with one test, and where its model is.
fn project(model: &str, test: &Value) -> TempDir {
    let project = tempfile::tempdir().unwrap();
    let argus = project.path().join(".argus");
    fs::create_dir(&argus).unwrap();
    // JSON is YAML too.
    let config = json!({
        "provider": "ollama",
        "providers": {"ollama": {"model": "model-1", "base_url": model}},
    });
    fs::write(argus.join("config.yaml"), config.to_string()).unwrap();
    fs::write(argus.join("one.test.yaml"), test.to_string()).unwrap();
    project
}

fn argus_next(project: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_argus-next"));
    command.current_dir(project);
    command.env_remove("ARGUS_EXECUTION_ENVIRONMENT");
    command
}

/// Exit code and everything that was printed.
fn run(project: &Path, arguments: &[&str]) -> (i32, String) {
    let output = argus_next(project).args(arguments).output().unwrap();
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.code().unwrap(),
        String::from_utf8(text).unwrap(),
    )
}

/// The saved results, in the order of the runs.
fn results(project: &Path) -> Vec<Value> {
    let files = fs::read_dir(project.join(".argus/runs")).unwrap();
    let files = files.map(|entry| entry.unwrap().path());
    let mut files: Vec<_> = files
        .filter(|path| path.extension().is_some_and(|name| name == "json"))
        .collect();
    files.sort();
    let results = files.iter().map(|path| fs::read_to_string(path).unwrap());
    results
        .map(|text| serde_json::from_str(&text).unwrap())
        .collect()
}

/// An Ollama that says this, one after the other, and then nothing that can be used. Each question comes back on the channel.
fn ollama(answers: Vec<Value>) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (told, questions) = channel();
    std::thread::spawn(move || {
        let mut answers = answers.into_iter();
        for stream in listener.incoming() {
            let (path, body, mut stream) = request(stream.unwrap());
            let answer = if path == "/api/chat" {
                let question = body.pointer("/messages/1/content").unwrap();
                let _ = told.send(question.as_str().unwrap().to_owned());
                let text = answers.next().unwrap_or_else(|| json!("?")).to_string();
                json!({
                    "message": {"role": "assistant", "content": text},
                    "prompt_eval_count": 100,
                    "eval_count": 10,
                })
            } else {
                json!({"capabilities": ["completion"]})
            };
            let answer = answer.to_string();
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                answer.len()
            );
            stream.write_all((head + &answer).as_bytes()).unwrap();
        }
    });
    (address, questions)
}

fn request(stream: TcpStream) -> (String, Value, TcpStream) {
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        match line.trim().split_once(':') {
            Some((name, value)) if name.eq_ignore_ascii_case("content-length") => {
                length = value.trim().parse().unwrap();
            }
            Some(_) => {}
            None => break,
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let path = first.split(' ').nth(1).unwrap().to_owned();
    (
        path,
        serde_json::from_slice(&body).unwrap(),
        reader.into_inner(),
    )
}

const NOBODY: &str = "http://127.0.0.1:9";

#[test]
fn checks_alone_need_no_model() {
    let test = |expected: &str| {
        json!({
            "target": {"adapter": "cli", "launch": program("--version")},
            "steps": [
                {"assert": {"exit_code_is": 0}},
                {"assert": {"stdout_contains": expected, "within": 0}},
            ],
        })
    };
    let here = project(NOBODY, &test("argus-next"));
    fs::write(
        here.path().join(".argus/two.test.yaml"),
        test("something else").to_string(),
    )
    .unwrap();
    let (code, text) = run(here.path(), &["run"]);
    assert_eq!(code, 1, "{text}");
    for part in [
        "Running one.test.yaml",
        "2 passed · 0 failed · 0 skipped",
        "1 passed · 1 failed · 0 skipped",
        "act  stdout: 'argus-next ",
        "· 0 tokens · exit 1",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    let results = results(here.path());
    let statuses: Vec<_> = results.iter().map(|result| &result["status"]).collect();
    assert_eq!(statuses, ["pass", "fail"]);
    assert_eq!(results[0]["location"], "host");

    for (result, failures) in results.iter().zip(["0", "1"]) {
        let run = result["ates_run_id"].as_str().unwrap();
        let named = |line: &&str| line.starts_with("report: ") && line.contains(&run[4..]);
        let report = text.lines().find(named).expect("no report of this run");
        let report = here.path().join(report.trim_start_matches("report: "));
        let report = fs::read_to_string(report.with_file_name("junit.xml")).unwrap();
        assert!(
            report.contains(&format!("failures=\"{failures}\"")),
            "{report}"
        );
    }

    let (code, text) = run(here.path(), &["report"]);
    assert!(code == 0 && text.contains("two.test.yaml"), "{text}");
}

/// A build server that waits for the reports has to learn that there are none.
#[cfg(unix)]
#[test]
fn a_run_without_its_reports_is_an_error() {
    let in_the_way = "sh -c 'for run in .argus/runs/*/; do echo > $run/reports; done'";
    let test = json!({
        "target": {"adapter": "cli", "launch": in_the_way},
        "steps": [{"assert": {"exit_code_is": 0}}],
    });
    let here = project(NOBODY, &test);
    let (code, text) = run(here.path(), &["run"]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("✗ the reports can't be written: "), "{text}");
    assert!(!text.contains("report: "), "{text}");
    let result = &results(here.path())[0];
    assert_eq!(result["status"], "error");
    assert_eq!(result["steps"][0]["status"], "pass");
}

/// What the model wants counts only within the limits of the test (UNT-02, UNT-04).
#[test]
fn a_model_runs_what_the_test_allows() {
    let wants = |command: &str| json!({"action": "run", "command": command});
    let done = || json!({"action": "done", "success": true, "note": "I saw it"});
    let test = json!({
        "target": {"adapter": "cli", "launch": program("--version")},
        "allow": {"commands": [program("--help")]},
        "steps": ["Find the command tokens in the help", {"assert": {"stdout_contains": "tokens"}}],
    });
    for (may_do_all, calls) in [(false, 3), (true, 3)] {
        let answers = vec![wants(&program("tokens")), wants(&program("--help")), done()];
        let (address, questions) = ollama(answers);
        let here = project(&address, &test);
        let option: &[&str] = if may_do_all {
            &["--allow-any-command"]
        } else {
            &[]
        };
        let (code, text) = run(here.path(), &[&["run", "one.test.yaml"], option].concat());
        assert_eq!(code, if may_do_all { 0 } else { 2 }, "{text}");
        let hint = text.contains("the model wanted to do something that this test doesn't allow");
        assert_eq!(hint, !may_do_all, "{text}");

        let questions: Vec<String> = questions.try_iter().collect();
        assert_eq!(questions.len(), calls);
        let limit = questions[0].contains("This test may only run these commands: ");
        assert_eq!(limit, !may_do_all, "{}", questions[0]);
        // Whether the command ran shows in what the model sees next.
        assert_eq!(questions[1].contains("prompt tokens"), may_do_all);
        assert_eq!(questions[1].contains("FAILED: action blocked"), !may_do_all);
        assert!(questions[2].contains("Usage: argus-next"));

        let usage = fs::read_to_string(here.path().join(".argus/usage.json")).unwrap();
        let usage: Value = serde_json::from_str(&usage).unwrap();
        assert_eq!(usage["calls"], calls);
        assert_eq!(usage["total_tokens"], 330);
    }
}

/// Pages that are the same for every address.
fn site(page: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n",
        page.len()
    );
    let answer = head + &page;
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let answer = answer.clone();
            // A browser may open a connection that it doesn't use yet. The others can't wait
            // for it.
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|length| length > 2) {
                    line.clear();
                }
                let _ = reader.into_inner().write_all(answer.as_bytes());
            });
        }
    });
    address
}

/// The settings of the browser for this test, as in the tests of `argus-adapters`. `None` if
/// there is no browser.
fn browser() -> Option<Value> {
    // Root has no walls in Linux, so the browser can't build any.
    if cfg!(target_os = "linux") && fs::read("/etc/shadow").is_ok() {
        eprintln!("not tested: this needs an ordinary user");
        return None;
    }
    match std::env::var("ARGUS_TEST_BROWSER")
        .unwrap_or_default()
        .as_str()
    {
        name @ ("" | "installed") => {
            let found = argus_adapters::browser::Browser::installed();
            assert!(
                found.is_some() || name.is_empty(),
                "no browser is installed"
            );
            found.map(|_| json!({}))
        }
        path => Some(json!({"path": path})),
    }
}

/// A link can lead to any page. The test may look at it, but do nothing there (UNT-02).
#[test]
fn a_website_is_tested_within_its_limits() {
    let Some(browser) = browser() else { return };
    let other = "<title>Help</title><input aria-label='Ask us'>\
                 <button style='margin-top:3000px'>Send</button>\
                 <script>onscroll = () => document.title = 'Scrolled'</script>";
    let other = site(other.to_owned());
    let page = format!(
        "<title>Shop</title><input aria-label='Name'><button onclick='hello.textContent = \
         `Hello ${{document.querySelector(\"input\").value}}`'>Sign in</button>\
         <a href='{other}/help'>Help</a><p id='hello'></p>"
    );
    let shop = site(page);
    let act = |action: &str, element: i64| json!({"action": action, "element_id": element});
    let typed =
        |element: i64, text: &str| json!({"action": "type", "element_id": element, "text": text});
    let done = json!({"action": "done", "success": true, "note": "done"});
    for (may_ask, code) in [(true, 0), (false, 2)] {
        let allowed = if may_ask { vec![other.clone()] } else { vec![] };
        let test = json!({
            "target": {"adapter": "browser", "launch": shop},
            "allow": {"origins": allowed},
            "steps": [
                "Sign in as Ada",
                {"assert": {"text_visible": "Hello Ada"}},
                "Open the help",
                {"assert": {"url_contains": "/help"}},
                "Ask for a refund",
            ],
        });
        let answers = vec![
            typed(0, "Ada"),
            act("click", 1),
            done.clone(),
            act("click", 2),
            done.clone(),
            typed(0, "a refund"),
            act("click", 1),
            done.clone(),
        ];
        let (model, questions) = ollama(answers);
        let here = project(&model, &test);
        let settings = here.path().join(".argus/config.yaml");
        let mut config: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        config["browser"] = browser.clone();
        fs::write(settings, config.to_string()).unwrap();
        let (exit_code, text) = run(here.path(), &["run"]);
        assert_eq!(exit_code, code, "{text}");
        let hint = text.contains("the model wanted to do something that this test doesn't allow");
        assert_eq!(hint, !may_ask, "{text}");
        let questions: Vec<String> = questions.try_iter().collect();
        assert!(
            questions[0].contains("[1] button \"Sign in\""),
            "{}",
            questions[0]
        );
        assert!(questions[0].contains("This test may only open pages of: http://127.0.0.1:"));
        let note = questions[5].contains("This page is somewhere else.");
        assert_eq!(note, !may_ask, "{}", questions[5]);
        let refused = questions[6].contains("type FAILED: action blocked: http://127.0.0.1:");
        assert_eq!(refused, !may_ask, "{}", questions[6]);
        assert_eq!(questions[6].contains("\"Ask us\" (filled)"), may_ask);
        // A page that isn't allowed doesn't even notice that somebody wanted to click.
        assert_eq!(
            questions[7].contains("Scrolled"),
            may_ask,
            "{}",
            questions[7]
        );
    }
}

/// A page can show one of somebody else inside of it. The limits hold there too (UNT-02).
#[test]
fn a_frame_of_somebody_else_is_out_of_bounds() {
    let Some(browser) = browser() else { return };
    let other = site("<button onclick='parent.postMessage(1, \"*\")'>Pay</button>".to_owned());
    let shop = site(format!(
        "<title>Shop</title><iframe style='border:0;display:block' src='{other}/pay'></iframe>\
         <script>onmessage = () => document.title = 'Paid'</script>"
    ));
    let pay = json!({"action": "click", "x": 20, "y": 20});
    let done = json!({"action": "done", "success": true, "note": "done"});
    for (may_pay, code) in [(true, 0), (false, 2)] {
        let allowed = if may_pay { vec![other.clone()] } else { vec![] };
        let test = json!({
            "target": {"adapter": "browser", "launch": shop},
            "allow": {"origins": allowed},
            "steps": [
                "Pay",
                {"assert": {"page_title_contains": if may_pay { "Paid" } else { "Shop" }}},
            ],
        });
        // The frame may need a moment to be there, and then another one for its button.
        let wait = json!({"action": "wait", "seconds": 1});
        let (pay, done) = (pay.clone(), done.clone());
        let (model, _) = ollama(vec![wait.clone(), pay.clone(), wait, pay, done]);
        let here = project(&model, &test);
        let settings = here.path().join(".argus/config.yaml");
        let mut config: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        config["browser"] = browser.clone();
        fs::write(settings, config.to_string()).unwrap();
        let (exit_code, text) = run(here.path(), &["run"]);
        assert_eq!(exit_code, code, "{text}");
        let hint = text.contains("the model wanted to do something that this test doesn't allow");
        assert_eq!(hint, !may_pay, "{text}");
    }
}

#[test]
fn a_model_that_is_away_is_no_failure_of_the_test() {
    let test = json!({
        "target": {"adapter": "cli", "launch": program("--version")},
        "steps": ["Read it"],
    });
    let here = project(NOBODY, &test);
    let (code, text) = run(here.path(), &["run"]);
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains("provider check failed: Could not reach Ollama"),
        "{text}"
    );
    assert_eq!(results(here.path())[0]["status"], "error");
    assert!(!here.path().join(".argus/usage.json").exists());
}

/// A test that belongs somewhere else must not run here.
#[test]
fn what_this_preview_cannot_do_is_refused() {
    let test = json!({
        "target": {"adapter": "cli", "launch": program("--version")},
        "steps": [{"assert": {"exit_code_is": 0}}],
    });
    let here = project(NOBODY, &test);
    for (place, answer) in [
        ("capsule", "in a Capsule, and this preview has none yet"),
        ("moon", "unknown execution environment 'moon'"),
    ] {
        let mut command = argus_next(here.path());
        command.arg("run").env("ARGUS_EXECUTION_ENVIRONMENT", place);
        let output = command.output().unwrap();
        let text = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(text.contains(answer), "{text}");
    }
    let mut desktop = test.clone();
    desktop["target"] = json!({"adapter": "desktop", "launch": "calc"});
    let window = project(NOBODY, &desktop);
    let (code, text) = run(window.path(), &["run"]);
    assert!(code == 2 && text.contains("not 'desktop'"), "{text}");
    // Evidence can't say yet that a browser ran like this (specification C-03).
    let mut website = test.clone();
    website["target"] = json!({"adapter": "browser", "launch": NOBODY});
    let website = project(NOBODY, &website);
    let settings = json!({"browser": {"sandbox": false}}).to_string();
    fs::write(website.path().join(".argus/config.yaml"), settings).unwrap();
    let (code, text) = run(website.path(), &["run"]);
    assert!(code == 2 && text.contains("without its sandbox"), "{text}");
    for project in [here, window, website] {
        assert!(!project.path().join(".argus/runs").exists());
    }
}

/// A program is explored with any arguments, and no other one is started. The next roam goes on
/// from there, and the draft of a test for a finding can't run yet (DRF-01).
#[test]
fn a_program_is_explored() {
    let target = program("tokens");
    let wants = |command: &str| json!({"action": "run", "command": command});
    let bug =
        json!({"action": "report_bug", "title": "It counts\u{1b}[31m wrong", "severity": "High"});
    let answers = vec![
        wants(&program("tokens --help")),
        wants(&program("--help")),
        bug,
    ];
    let (address, questions) = ollama(answers);
    let here = project(&address, &json!({}));
    fs::remove_file(here.path().join(".argus/one.test.yaml")).unwrap();
    let roam = ["roam", &target, "--adapter", "cli"];
    let (code, text) = run(here.path(), &roam);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("1 finding\n  high    It counts"), "{text}");
    assert!(text.contains("run only the given command"), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
    let questions: Vec<String> = questions.try_iter().collect();
    assert!(
        questions[1].contains("Show cumulative token usage"),
        "{}",
        questions[1]
    );
    assert!(!questions[2].contains("Explore TARGET"), "{}", questions[2]);

    let folders = fs::read_dir(here.path().join(".argus/roam")).unwrap();
    let mut folders = folders.map(|entry| entry.unwrap().path());
    let folder = folders.find(|folder| !folder.ends_with("memory")).unwrap();
    let report = fs::read_to_string(folder.join("report.md")).unwrap();
    assert!(text.contains(&format!("{}", Path::new("report.md").display())));
    assert!(report.contains("It counts"), "{report}");
    let draft = folder.join("regression-01-it-counts-31m-wrong.test.yaml");
    let (code, text) = run(here.path(), &["run", draft.to_str().unwrap()]);
    assert!(
        code == 2 && text.contains("this is a draft. Put what you mean"),
        "{text}"
    );
    assert!(results(here.path()).is_empty());

    let (address, questions) = ollama(Vec::new());
    let config = json!({
        "provider": "ollama",
        "providers": {"ollama": {"model": "model-1", "base_url": address}},
    });
    fs::write(here.path().join(".argus/config.yaml"), config.to_string()).unwrap();
    for (option, knows) in [(&["--memory"], true), (&["--no-memory"], false)] {
        let (code, text) = run(here.path(), &[&roam[..], option].concat());
        assert!(code == 1 && text.contains("5 answers in a row"), "{text}");
        let asked: Vec<String> = questions.try_iter().collect();
        assert_eq!(asked[0].contains("tokens --help"), knows, "{}", asked[0]);
    }
}

/// An address alone says that it is a website. What links to another one can be looked at only.
#[test]
fn a_website_is_explored() {
    let Some(browser) = browser() else { return };
    let other = site("<title>Help</title><input aria-label='Ask us'>".to_owned());
    let shop = site(format!(
        "<title>Shop</title><button>Buy</button><a href='{other}'>Help</a>"
    ));
    let act = |element: i64| json!({"action": "click", "element_id": element});
    let typed = json!({"action": "type", "element_id": 0, "text": "one"});
    let (address, questions) = ollama(vec![typed, act(0)]);
    let here = project(&address, &json!({}));
    let config = json!({
        "provider": "ollama",
        "providers": {"ollama": {"model": "model-1", "base_url": address}},
        "browser": browser,
    });
    fs::write(here.path().join(".argus/config.yaml"), config.to_string()).unwrap();
    let (code, text) = run(here.path(), &["roam", &shop]);
    assert!(code == 1 && text.contains("clicked element 0"), "{text}");
    // A plan that doesn't fit is no failed action.
    assert!(
        text.contains("type skipped: element 0 (button) is not editable"),
        "{text}"
    );
    assert!(!text.contains("something that was refused"), "{text}");
    let questions: Vec<String> = questions.try_iter().collect();
    assert!(
        questions[0].contains("Buy") && questions.len() == 7,
        "{questions:?}"
    );
}

/// Ctrl+C ends the test, and what it found until then is kept.
#[cfg(unix)]
#[test]
fn an_interrupted_test_is_kept() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let test = json!({
        "target": {"adapter": "cli", "launch": "sh -c 'echo started; echo $$ > id; exec sleep 600'"},
        "steps": ["Wait for it"],
    });
    let here = project(NOBODY, &test);
    // The launch itself takes as long as the command, so the model is asked first.
    let (address, _questions) = ollama(Vec::new());
    let config = json!({
        "provider": "ollama",
        "providers": {"ollama": {"model": "model-1", "base_url": address}},
    });
    fs::write(here.path().join(".argus/config.yaml"), config.to_string()).unwrap();
    let mut argus = argus_next(here.path());
    let argus = argus
        .arg("run")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let argus = argus.spawn().unwrap();
    let began = Instant::now();
    let id = loop {
        assert!(
            began.elapsed() < Duration::from_secs(30),
            "the command never ran"
        );
        std::thread::sleep(Duration::from_millis(20));
        let id = fs::read_to_string(here.path().join("id")).unwrap_or_default();
        if id.ends_with('\n') {
            break id.trim().to_owned();
        }
    };
    let kill = |signal: &str, id: &str| {
        let mut kill = Command::new("kill");
        kill.args([signal, id]).stderr(Stdio::null());
        kill.status().unwrap().success()
    };
    assert!(kill("-INT", &argus.id().to_string()));
    let output = argus.wait_with_output().unwrap();
    assert!(began.elapsed() < Duration::from_secs(50));
    assert_eq!(output.status.code(), Some(2));
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("Stopping the test."), "{text}");
    assert_eq!(results(here.path())[0]["status"], "error");
    // The command doesn't go on without Argus.
    assert!(!kill("-0", &id));
}
