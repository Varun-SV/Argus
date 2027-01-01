//! Commands and sessions with a real program (A06, A07).
#![allow(clippy::unwrap_used)] // a broken test should stop

use std::fs;
use std::path::Path;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use argus_adapters::cli::CommandLine;
use argus_adapters::{Ability, Adapter, AdapterError, End, Observation};
use argus_core::actions::Action;
use argus_core::stop::Stop;
use serde_json::{Value, json};

const PROGRAM: &str = env!("CARGO_BIN_EXE_test-program");

fn action(action: &Value) -> Action {
    Action::from_model(action).unwrap()
}

/// Do something, and look at what it did.
fn act(adapter: &mut CommandLine, what: &Value) -> (String, Observation) {
    let note = adapter.act(&action(what), &Stop::default());
    let note = note.unwrap_or_else(|error| panic!("{what}: {error}"));
    (note, adapter.observe(true).unwrap())
}

fn run(adapter: &mut CommandLine, arguments: &str) -> (String, Observation) {
    let command = format!("\"{PROGRAM}\" {arguments}");
    act(adapter, &json!({"action": "run", "command": command}))
}

fn launch(target: &str) -> CommandLine {
    let mut adapter = CommandLine::default();
    adapter.launch(target, &Stop::default()).unwrap();
    adapter
}

fn stdout(seen: &Observation) -> &str {
    seen.stdout.as_deref().unwrap()
}

/// Whether a program still writes into the file.
fn is_written(file: &Path) -> bool {
    let length = || fs::metadata(file).map_or(0, |data| data.len());
    let before = length();
    sleep(Duration::from_millis(600));
    length() != before
}

fn wait_for(file: &Path) {
    let began = Instant::now();
    while !file.exists() {
        assert!(began.elapsed() < Duration::from_secs(20), "nothing started");
        sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_command_says_what_it_did() {
    let mut adapter = CommandLine::default();
    let (note, seen) = run(&mut adapter, "say \"two words\" plain \"\"");
    assert_eq!(note, "exit 0 | '<two words>\\n<plain>\\n<>'");
    assert_eq!(stdout(&seen), "<two words>\n<plain>\n<>\n");
    assert_eq!((seen.exit_code, seen.end), (Some(0), Some(End::Exited(0))));
    assert!(seen.title.starts_with("cli: \"") && seen.picture.is_none());

    // A code other than zero is a result and no crash.
    let (note, seen) = run(&mut adapter, "fail 3");
    assert_eq!(note, "exit 3 | 'some output'");
    assert_eq!(seen.stderr.as_deref(), Some("some error\n"));
    assert_eq!((seen.end, seen.alive), (Some(End::Exited(3)), true));
    let (_, seen) = run(&mut adapter, "crash");
    assert!(matches!(seen.end, Some(End::Crashed(_))), "{seen:?}");

    let (_, seen) = run(&mut adapter, "raw");
    assert!(stdout(&seen).starts_with("caf") && stdout(&seen).ends_with("\nend"));
    let missing = json!({"action": "execute", "command": "argus-has-no-such-program --now"});
    let (note, seen) = act(&mut adapter, &missing);
    assert_eq!(note, "command not found: 'argus-has-no-such-program --now'");
    assert_eq!((seen.end, seen.exit_code), (Some(End::NotFound), Some(127)));
    assert!(!seen.alive);
}

#[test]
fn a_command_runs_in_the_folder_and_finds_no_input() {
    let folder = tempfile::tempdir().unwrap();
    let here = folder.path().canonicalize().unwrap();
    let mut adapter = CommandLine::new(Some(here.clone()));
    let (_, seen) = run(&mut adapter, "where");
    let (place, input) = stdout(&seen).trim_end().rsplit_once(' ').unwrap();
    assert_eq!(Path::new(place).canonicalize().unwrap(), here);
    assert_eq!(input, "\"\"");

    drop(folder);
    let command = action(&json!({"action": "run", "command": "anything"}));
    let error = adapter.act(&command, &Stop::default()).unwrap_err();
    assert!(error.to_string().contains("there is no folder"), "{error}");
}

#[test]
fn a_file_with_spaces_is_one_program() {
    let folder = tempfile::tempdir().unwrap();
    let ending = std::env::consts::EXE_SUFFIX;
    let file = folder.path().join(format!("my own program{ending}"));
    fs::copy(PROGRAM, &file).unwrap();
    let mut adapter = CommandLine::default();
    let stop = Stop::default();
    adapter.launch_file(file.to_str().unwrap(), &stop).unwrap();
    let seen = adapter.observe(false).unwrap();
    assert_eq!((stdout(&seen), seen.exit_code), ("> bye\n", Some(0)));
}

#[test]
fn a_flood_ends() {
    let (_, seen) = run(&mut CommandLine::default(), "flood 30000000");
    assert!(stdout(&seen).ends_with("x\nthe end\n"));
    assert!(
        seen.dropped[0] > 20_000_000 && seen.dropped[1] == 0 && stdout(&seen).len() > 8_000_000
    );
}

#[test]
fn a_command_that_hangs_is_stopped_with_all_it_started() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("beats");
    let hang = format!("hang \"{}\"", file.display());
    let mut adapter = CommandLine::default().with_timeout(Duration::from_secs(2));
    let (note, seen) = run(&mut adapter, &hang);
    assert_eq!(note, "timeout after 2s");
    assert_eq!(stdout(&seen), "began");
    assert_eq!(seen.stderr.as_deref(), Some("command timed out after 2s"));
    assert_eq!((seen.end, seen.alive), (Some(End::TimedOut), false));
    assert!(file.exists() && !is_written(&file));

    // The same when somebody stops the run. The command itself may have ended by then, and
    // only what it started is still there.
    for what in ["hang", "leave-a-loud-one"] {
        fs::remove_file(&file).unwrap();
        let command = format!("\"{PROGRAM}\" {what} \"{}\"", file.display());
        let command = action(&json!({"action": "run", "command": command}));
        let (stop, began) = (Stop::default(), Instant::now());
        let mut adapter = CommandLine::default();
        thread::scope(|scope| {
            let running = scope.spawn(|| adapter.act(&command, &stop));
            wait_for(&file);
            stop.stop();
            assert_eq!(
                running.join().unwrap(),
                Err(AdapterError::Stopped),
                "{what}"
            );
        });
        assert!(began.elapsed() < Duration::from_secs(30));
        assert_eq!(adapter.observe(false).unwrap().end, Some(End::Stopped));
        assert!(!is_written(&file), "{what}");
    }
}

/// A server that a command starts can be tested with the next one.
#[test]
fn what_a_command_leaves_behind_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("beats");
    let began = Instant::now();
    let mut adapter = CommandLine::default();
    let (note, _) = run(&mut adapter, &format!("leave \"{}\"", file.display()));
    assert_eq!(note, "exit 0 | 'left'");
    assert!(began.elapsed() < Duration::from_secs(20));
    wait_for(&file);
    adapter.close().unwrap();
    drop(adapter);
    assert!(is_written(&file));
    // It ends with its folder, because it can't write any more.
    drop(folder);
}

#[test]
fn a_program_without_arguments_is_a_session() {
    let mut adapter = launch(PROGRAM);
    let seen = adapter.observe(true).unwrap();
    assert_eq!(
        (stdout(&seen), seen.exit_code, seen.end),
        ("> ", None, None)
    );
    assert!(seen.title.starts_with("cli session: "));
    let abilities = adapter.abilities().actions;
    assert!(abilities.contains(&Ability::Wait { for_text: true }));

    // Nothing in the text is for a shell.
    let typed = json!({"action": "type", "text": "a; exit & echo $HOME | é"});
    let (note, seen) = act(&mut adapter, &typed);
    assert_eq!(
        note,
        "typed 25 chars | 'you said \"a; exit & echo $HOME | é\" >'"
    );
    assert!(stdout(&seen).ends_with("\n> "));
    let (note, _) = act(
        &mut adapter,
        &json!({"action": "type", "text": "b", "enter": false}),
    );
    assert_eq!(note, "typed 1 chars | ''");
    let (note, _) = act(&mut adapter, &json!({"action": "key", "keys": "Enter"}));
    assert_eq!(note, "pressed enter | 'you said \"b\" >'");

    let (note, _) = act(&mut adapter, &json!({"action": "type", "text": "work"}));
    assert_eq!(note, "typed 5 chars | ''");
    let until = json!({"action": "wait", "seconds": 20, "until": "worked"});
    assert_eq!(act(&mut adapter, &until).0, "saw 'worked'");
    let until = json!({"action": "wait", "seconds": 0.1, "until": "you said"});
    assert_eq!(
        act(&mut adapter, &until).0,
        "did not see 'you said' within 0.1s"
    );

    // A command beside it changes what is seen, until somebody types again.
    assert_eq!(stdout(&run(&mut adapter, "say beside").1), "<beside>\n");
    let (note, seen) = act(&mut adapter, &json!({"action": "type", "text": "quit 7"}));
    assert_eq!(note, "typed 7 chars | ''");
    assert!(seen.title.ends_with(" (exited 7)"), "{}", seen.title);
    assert_eq!((seen.end, seen.alive), (Some(End::Exited(7)), true));
    let typed = adapter.act(&action(&typed), &Stop::default()).unwrap_err();
    assert_eq!(
        typed.to_string(),
        "action blocked: adapter 'cli' does not declare capability 'type'"
    );
}

#[test]
fn a_session_ends_in_different_ways() {
    let key = |key: &str| json!({"action": "key", "keys": key});
    let typed = |text: &str| json!({"action": "type", "text": text});
    let mut adapter = launch(PROGRAM);
    let (note, seen) = act(&mut adapter, &key("ctrl+d"));
    assert_eq!(note, "sent end of input | 'bye'");
    assert_eq!(seen.end, Some(End::Exited(0)));

    let begin = json!({"action": "run", "interactive": true, "command": format!("\"{PROGRAM}\"")});
    let (note, _) = act(&mut adapter, &begin);
    assert_eq!(note, "interactive session started | '>'");
    act(&mut adapter, &typed("sleep"));
    let (note, seen) = act(&mut adapter, &key("ctrl+c"));
    assert_eq!(note, "sent interrupt | ''");
    assert!(matches!(seen.end, Some(End::Interrupted(_))), "{seen:?}");
    assert!(seen.alive && seen.error.is_none());

    act(&mut adapter, &begin);
    let (_, seen) = act(&mut adapter, &typed("crash"));
    assert!(matches!(seen.end, Some(End::Crashed(_))), "{seen:?}");
    assert!(
        !seen.alive
            && seen
                .error
                .unwrap()
                .starts_with("interactive session crashed")
    );

    // A command that only looked like a session is the command that it was.
    let words = format!("\"{PROGRAM}\" say hello");
    let begin = json!({"action": "run", "interactive": true, "command": words});
    let (note, seen) = act(&mut adapter, &begin);
    assert_eq!(note, "interactive session started | '<hello>'");
    assert_eq!(seen.end, Some(End::Exited(0)));
}

#[test]
fn a_session_is_closed_with_all_it_started() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("beats");
    let mut adapter = launch(PROGRAM);
    let text = format!("start {}", file.display());
    act(&mut adapter, &json!({"action": "type", "text": text}));
    wait_for(&file);
    act(&mut adapter, &json!({"action": "type", "text": "sleep"}));
    assert!(is_written(&file));
    let began = Instant::now();
    adapter.close().unwrap();
    adapter.close().unwrap();
    assert!(began.elapsed() < Duration::from_secs(10));
    assert!(!is_written(&file));
}

#[test]
fn a_program_that_does_not_read_holds_nobody_up() {
    let mut adapter = launch(PROGRAM);
    act(&mut adapter, &json!({"action": "type", "text": "sleep"}));
    let much = action(&json!({"action": "type", "text": "y".repeat(3_000_000)}));
    let began = Instant::now();
    let error = adapter.act(&much, &Stop::default()).unwrap_err();
    assert!(error.to_string().contains("did not accept 3000001 bytes"));
    let error = adapter.act(&much, &Stop::default()).unwrap_err();
    assert!(error.to_string().contains("earlier input is still waiting"));
    adapter.close().unwrap();
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[test]
fn wrong_options_are_refused() {
    let mut adapter = launch(PROGRAM);
    for (what, answer) in [
        (
            json!({"action": "key", "keys": "f5"}),
            "key 'f5' is not supported",
        ),
        (
            json!({"action": "type", "text": "a", "enter": "no"}),
            "type.enter must be true or false",
        ),
        (
            json!({"action": "run", "command": "a", "interactive": 1}),
            "run.interactive must be true or false",
        ),
        (
            json!({"action": "wait", "until": ""}),
            "wait.until must be non-empty text",
        ),
        (
            json!({"action": "type", "text": "a", "element_id": 1}),
            "forbids element_id for 'type'",
        ),
        (
            json!({"action": "run", "command": "\"open"}),
            "cannot parse command: No closing quotation",
        ),
    ] {
        let what = action(&what);
        let error = adapter.check(&what).unwrap_err();
        assert_eq!(adapter.act(&what, &Stop::default()), Err(error.clone()));
        assert!(matches!(error, AdapterError::Refused(_)), "{error:?}");
        assert!(error.to_string().contains(answer), "{error}");
    }
    let until = action(&json!({"action": "wait", "until": "a"}));
    let mut adapter = CommandLine::default();
    let error = adapter.check(&until).unwrap_err().to_string();
    assert!(error.ends_with("wait.until needs an interactive session"));
}

/// The first programs that a session has to work with (CLI-03).
#[test]
fn python_and_a_shell_answer() {
    let typed = |text: &str| json!({"action": "type", "text": text});
    let mut shell = launch(if cfg!(windows) { "cmd.exe" } else { "sh" });
    let (note, _) = act(&mut shell, &typed("echo argus-%OS%-$((6*7))"));
    let answer = if cfg!(windows) {
        "argus-Windows_NT"
    } else {
        "argus-%OS%-42"
    };
    assert!(note.contains(answer), "{note}");

    let mut python = launch(if cfg!(windows) { "python" } else { "python3" });
    if python.observe(false).unwrap().end == Some(End::NotFound) {
        return; // It isn't part of every computer.
    }
    // On a slow computer it is quiet for a while between its first lines and this.
    let began = Instant::now();
    while !python.observe(false).unwrap().has_text(">>>") {
        assert!(began.elapsed() < Duration::from_secs(20), "no prompt");
        sleep(Duration::from_millis(50));
    }
    act(&mut python, &typed("number = 6 * 7"));
    let (note, seen) = act(&mut python, &typed("print('it is', number, 'café')"));
    assert!(
        note.starts_with("typed 31 chars | 'it is 42 café"),
        "{note}"
    );
    assert_eq!(seen.end, None);
    let (_, seen) = act(&mut python, &typed("exit(4)"));
    assert_eq!(seen.end, Some(End::Exited(4)));
}

/// A07 and CLI-04: a program gets a real terminal, and its screen can be read.
#[test]
fn a_program_can_have_a_terminal() {
    let mut adapter = CommandLine::default();
    let command = format!("\"{PROGRAM}\" terminal");
    let start = json!({"action": "run", "command": command, "terminal": true});
    let (note, seen) = act(&mut adapter, &start);
    assert!(note.starts_with("interactive session started"), "{note}");
    assert_eq!(stdout(&seen), "Menu:\n\n    First\n    Second", "{seen:?}");
    assert!(seen.title.ends_with("· My menu"), "{}", seen.title);
    assert!(seen.alive && seen.stderr.is_none() && seen.exit_code.is_none());

    let (note, seen) = act(&mut adapter, &json!({"action": "type", "text": "2"}));
    assert!(note.contains("chosen:"), "{note}");
    let shown = stdout(&seen);
    assert!(
        shown.starts_with("terminals: [true, true, true]\n"),
        "{shown}"
    );
    assert!(
        shown.contains("chosen: \"2") && !shown.contains("First"),
        "{shown}"
    );

    for key in ["h", "i", "x", "backspace", "enter"] {
        act(&mut adapter, &json!({"action": "key", "keys": key}));
    }
    let wait = json!({"action": "wait", "seconds": 10, "until": "more: \"hi\""});
    let (note, _) = act(&mut adapter, &wait);
    assert!(note.starts_with("saw"), "{note}");

    // The program ends where its input does, or when somebody interrupts it.
    let (_, seen) = act(&mut adapter, &json!({"action": "key", "keys": "ctrl+c"}));
    assert!(matches!(seen.end, Some(End::Interrupted(_))), "{seen:?}");
    let again = adapter.check(&action(&json!({"action": "type", "text": "x"})));
    assert!(again.is_err());
}

/// A shell gives each of its commands a group of its own, and all of them end with it.
#[test]
fn a_terminal_is_closed_with_all_that_runs_in_it() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("beats");
    let mut adapter = CommandLine::default();
    let shell = if cfg!(windows) { "cmd.exe" } else { "sh -i" };
    let start = json!({"action": "run", "command": shell, "terminal": true});
    act(&mut adapter, &start);
    let (beat, wait) = (file.display(), json!({"action": "wait", "seconds": 0.2}));
    let command = if cfg!(windows) {
        format!("start /b \"\" \"{PROGRAM}\" beat \"{beat}\"")
    } else {
        format!("trap '' HUP; \"{PROGRAM}\" beat \"{beat}\" &")
    };
    act(&mut adapter, &json!({"action": "type", "text": command}));
    wait_for(&file);
    act(&mut adapter, &wait);
    assert!(is_written(&file));
    adapter.close().unwrap();
    assert!(!is_written(&file));
}

/// A program that asks for a password takes the terminal for it, and shows nothing.
#[test]
#[cfg(unix)]
fn a_password_goes_into_a_terminal() {
    let mut adapter = CommandLine::default();
    let ask =
        r#"sh -c 'printf "Password: "; stty -echo; read word; stty echo; echo; echo ${#word}'"#;
    let start = json!({"action": "run", "command": ask, "terminal": true});
    let (_, seen) = act(&mut adapter, &start);
    assert_eq!(stdout(&seen), "Password:");
    let (_, seen) = act(&mut adapter, &json!({"action": "type", "text": "hunter2"}));
    assert_eq!(stdout(&seen), "Password:\n7");
    assert_eq!(seen.end, Some(End::Exited(0)));
}
