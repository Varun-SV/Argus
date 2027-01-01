//! The command line: commands that run to their end, and sessions that somebody types into
//! (ARG-04, ARG-05).
//!
//! A session goes through pipes, as in the Python version, or through a terminal of its own if
//! somebody asks for one. A terminal also shows what is typed, so a check could find that
//! instead of an answer. Text for a session is only ever its input. No shell reads it (CLI-02).

mod find;
mod keys;
mod output;
mod program;
mod screen;
pub mod split;

use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

use argus_core::actions::{Action, Kind};
use argus_core::python::{format_g, repr_str, strip};
use argus_core::stop::Stop;
use serde_json::Value;

use crate::{Abilities, Ability, Adapter, AdapterError, Elements, End, Observation};
use program::{Place, Program, SIZE};

/// The keys that a session knows.
const KEYS: [&str; 3] = ["enter", "ctrl+c", "ctrl+d"];
/// How long a program without arguments may take to show that it waits for input.
const BEGINS: Duration = Duration::from_secs(3);
/// How long an answer to some input may take to begin.
const ANSWERS: Duration = Duration::from_secs(3);
/// Output is complete when nothing has come for so long.
const QUIET: Duration = Duration::from_millis(400);
/// How long a session may take to end by itself.
const ENDS: Duration = Duration::from_secs(1);

/// Runs commands and sessions. It sees what they print, and no picture.
#[derive(Debug)]
pub struct CommandLine {
    directory: Option<PathBuf>,
    timeout: Duration,
    session: Option<Session>,
    /// What the last command did. `None` while the session counts.
    last: Option<Observation>,
}

/// Where a program gets its input from.
#[derive(Debug, Clone, Copy)]
enum Input {
    /// There is none.
    None,
    Pipe,
    Terminal,
}

/// A program that somebody can type into.
#[derive(Debug)]
struct Session {
    program: Program,
    command: String,
    /// Where the answer to the last input begins.
    answer: Place,
    interrupted: bool,
}

fn refused(message: impl std::fmt::Display) -> AdapterError {
    AdapterError::Refused(format!("CLI adapter: {message}"))
}

fn failed(message: impl std::fmt::Display) -> AdapterError {
    AdapterError::Failed(format!("CLI session: {message}"))
}

impl Default for CommandLine {
    fn default() -> Self {
        Self::new(None)
    }
}

impl CommandLine {
    /// Commands run in this folder, or in that of Argus.
    #[must_use]
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self {
            directory,
            timeout: Duration::from_secs(60),
            session: None,
            last: None,
        }
    }

    /// Change how long a command may run. Otherwise it is a minute.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Run one program without arguments. Its name is taken as it is, with every space.
    ///
    /// # Errors
    /// It can't be started.
    pub fn launch_file(&mut self, file: &str, stop: &Stop) -> Result<(), AdapterError> {
        self.run(file, &[file.to_owned()], stop)?;
        Ok(())
    }

    fn start(&self, words: &[String], input: Input) -> Result<Option<Program>, AdapterError> {
        // A missing folder would otherwise look like a missing program.
        if let Some(directory) = self.directory.as_ref().filter(|folder| !folder.is_dir()) {
            let message = format!("there is no folder {}", directory.display());
            return Err(refused(message));
        }
        let directory = self.directory.as_deref();
        let started = match input {
            Input::None => Program::start(words, directory, false),
            Input::Pipe => Program::start(&for_session(words), directory, true),
            Input::Terminal => Program::start_in_terminal(words, directory),
        };
        match started {
            Ok(program) => Ok(Some(program)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(refused(format!("the command can't be started: {error}"))),
        }
    }

    /// There is no such program. That is a result, which a test can expect.
    fn not_found(&mut self, command: &str, name: &str) -> String {
        self.last = Some(Observation {
            stderr: Some(format!("command not found: {name}")),
            exit_code: Some(127),
            end: Some(End::NotFound),
            alive: false,
            ..Observation::new(title("cli", command))
        });
        format!("command not found: {}", repr_str(command))
    }

    fn run(
        &mut self,
        command: &str,
        words: &[String],
        stop: &Stop,
    ) -> Result<String, AdapterError> {
        let Some(mut program) = self.start(words, Input::None)? else {
            let first = command.split_whitespace().next().unwrap_or("(empty)");
            return Ok(self.not_found(command, first));
        };
        let code = program.wait_for_end(self.timeout, stop);
        let mut seen = Observation::new(title("cli", command));
        let Some(code) = code else {
            let stopped = stop.is_stopped();
            program.stop(Duration::ZERO);
            (seen.stdout, seen.stderr, seen.dropped) = some(program.output());
            (seen.alive, seen.exit_code) = (false, Some(-1));
            seen.end = Some(if stopped { End::Stopped } else { End::TimedOut });
            let seconds = self.timeout.as_secs();
            let message = format!("command timed out after {seconds}s");
            if !stopped {
                // What it printed until then stays, because it can show why.
                let stderr = seen.stderr.get_or_insert_default();
                if !stderr.is_empty() && !stderr.ends_with('\n') {
                    stderr.push('\n');
                }
                stderr.push_str(&message);
                seen.error = Some(message);
            }
            self.last = Some(seen);
            return if stopped {
                Err(AdapterError::Stopped)
            } else {
                Ok(format!("timeout after {seconds}s"))
            };
        };
        let note = self.ended(program, seen, code);
        Ok(note)
    }

    /// Keep what a command did that has ended.
    fn ended(&mut self, program: Program, mut seen: Observation, code: i64) -> String {
        let (stdout, stderr, dropped) = program.output();
        let begin = |text: &str| strip(&text.chars().take(80).collect::<String>()).to_owned();
        let preview = Some(begin(&stdout)).filter(|text| !text.is_empty());
        let preview = preview.unwrap_or_else(|| begin(&stderr));
        (seen.stdout, seen.stderr, seen.dropped) = some((stdout, stderr, dropped));
        seen.exit_code = Some(code);
        seen.end = Some(if is_crash(code) {
            End::Crashed(code)
        } else {
            End::Exited(code)
        });
        self.last = Some(seen);
        program.let_go();
        format!("exit {code} | {}", repr_str(&preview))
    }

    /// Start a program that somebody types into. One that a test starts without arguments may
    /// be a command after all, and then it ends by itself.
    fn begin(
        &mut self,
        command: &str,
        words: &[String],
        may_end: bool,
        in_terminal: bool,
        stop: &Stop,
    ) -> Result<String, AdapterError> {
        self.end_session();
        let input = if in_terminal {
            Input::Terminal
        } else {
            Input::Pipe
        };
        let Some(mut program) = self.start(words, input)? else {
            let name = words.first().map_or("(empty)", String::as_str);
            return Ok(self.not_found(command, name));
        };
        program.settle(QUIET, BEGINS, true, stop);
        if stop.is_stopped() {
            return Err(AdapterError::Stopped);
        }
        if let Some(code) = program.exit_code().filter(|_| may_end) {
            let seen = Observation::new(title("cli", command));
            return Ok(self.ended(program, seen, code));
        }
        let preview = preview(&program.since(Place::default()));
        self.last = None;
        self.session = Some(Session {
            program,
            command: command.to_owned(),
            answer: Place::default(),
            interrupted: false,
        });
        Ok(format!("interactive session started | {preview}"))
    }

    fn end_session(&mut self) {
        if let Some(mut session) = self.session.take() {
            session.program.stop(ENDS);
        }
    }

    /// Do something with the session, and wait for the answer.
    fn enter(
        &mut self,
        note: &str,
        stop: &Stop,
        what: impl FnOnce(&mut Session) -> Result<(), String>,
    ) -> Result<String, AdapterError> {
        let session = self.session.as_mut();
        let session = session.ok_or_else(|| refused("no interactive session is running"))?;
        if session.program.exit_code().is_some() {
            return Err(refused("no interactive session is running"));
        }
        let before = session.program.place();
        what(session).map_err(|error| match stop.is_stopped() {
            true => AdapterError::Stopped,
            false => failed(error),
        })?;
        session.answer = before;
        session.program.settle(QUIET, ANSWERS, false, stop);
        let answer = preview(&session.program.since(before));
        self.last = None;
        if stop.is_stopped() {
            return Err(AdapterError::Stopped);
        }
        Ok(format!("{note} | {answer}"))
    }

    fn type_text(&mut self, text: &str, note: &str, stop: &Stop) -> Result<String, AdapterError> {
        self.enter(note, stop, |session| {
            session.program.send(text, stop)?;
            // It read something new, so an earlier interrupt didn't end it.
            session.interrupted = false;
            Ok(())
        })
    }

    fn has_terminal(&self) -> bool {
        let session = self.session.as_ref();
        session.is_some_and(|session| session.program.has_terminal())
    }

    fn is_open(&mut self) -> bool {
        let session = self.session.as_mut();
        session.is_some_and(|session| session.program.exit_code().is_none())
    }
}

impl Adapter for CommandLine {
    fn name(&self) -> &'static str {
        "cli"
    }

    fn launch(&mut self, target: &str, stop: &Stop) -> Result<(), AdapterError> {
        match split::session(target, cfg!(windows)) {
            Ok(words) if words.len() == 1 => self.begin(target, &words, true, false, stop)?,
            _ => self.run(target, &words(target, false)?, stop)?,
        };
        Ok(())
    }

    fn observe(&mut self, _: bool) -> Result<Observation, AdapterError> {
        if let Some(last) = &self.last {
            return Ok(last.clone());
        }
        let Some(session) = &mut self.session else {
            return Ok(Observation::new(""));
        };
        Ok(session.observe())
    }

    fn abilities(&mut self) -> Abilities {
        let session = "Use run/execute with an explicit command; there is no GUI input.";
        let start = "Add \"interactive\": true to run/execute to start a persistent session \
                     (a REPL or shell) that you can then type into.";
        let terminal = "Add \"terminal\": true as well for a program that draws on the whole \
                        screen or asks for a password.";
        if !self.is_open() {
            return Abilities {
                actions: vec![
                    Ability::Run,
                    Ability::Wait { for_text: false },
                    Ability::Done,
                ],
                notes: vec![session.to_owned(), format!("{start} {terminal}")],
            };
        }
        if self.has_terminal() {
            return Abilities {
                actions: vec![
                    Ability::Type(Elements::Never),
                    Ability::Key(&["enter", "tab", "down", "ctrl+c"]),
                    Ability::Wait { for_text: true },
                    Ability::Run,
                    Ability::Done,
                ],
                notes: vec![
                    format!(
                        "A program is running in a terminal with {} columns and {} lines. Its \
                         output is what the screen shows, with what was typed. type sends a text \
                         and Enter (set \"enter\": false to send text without it).",
                        SIZE.columns, SIZE.rows
                    ),
                    "key presses any key, such as tab, esc, f10, pagedown or ctrl+x.".to_owned(),
                    "wait accepts \"until\":\"text\" to wait for a prompt or expected output."
                        .to_owned(),
                    "Use type and key for the current program. Run and execute start other \
                     commands."
                        .to_owned(),
                    format!("{start} {terminal}"),
                ],
            };
        }
        let mut keys =
            "key supports only enter, ctrl+c (interrupt) and ctrl+d (end of input).".to_owned();
        if cfg!(windows) {
            keys += " On Windows ctrl+c sends Ctrl+Break, which usually ends the program.";
        }
        Abilities {
            actions: vec![
                Ability::Type(Elements::Never),
                Ability::Key(&KEYS),
                Ability::Wait { for_text: true },
                Ability::Run,
                Ability::Done,
            ],
            notes: vec![
                "An interactive session is running: type sends one line to its input (Enter is \
                 added; set \"enter\": false to send text without it)."
                    .to_owned(),
                keys,
                "wait accepts \"until\":\"text\" to wait for a prompt or expected output."
                    .to_owned(),
                "Use type for input to the current program. Run and execute start other commands."
                    .to_owned(),
                format!("{start} {terminal}"),
            ],
        }
    }

    fn check(&mut self, action: &Action) -> Result<(), AdapterError> {
        self.abilities().allow(self.name(), action)?;
        let options = Options::read(action)?;
        if let Kind::Key(key) = action.kind() {
            let key = key.to_string();
            if !self.has_terminal() && !KEYS.contains(&key.as_str()) {
                return Err(refused(format!(
                    "key '{key}' is not supported in a session (supported: {})",
                    KEYS.join(", ")
                )));
            }
        }
        if options.until.is_some() && self.session.is_none() {
            return Err(refused("wait.until needs an interactive session"));
        }
        if let Kind::Run(command) = action.kind() {
            words(command, options.interactive)?;
        }
        Ok(())
    }

    fn act(&mut self, action: &Action, stop: &Stop) -> Result<String, AdapterError> {
        self.check(action)?;
        let options = Options::read(action)?;
        match action.kind() {
            Kind::Run(command) if options.interactive => {
                let words = words(command, true)?;
                self.begin(command, &words, false, options.terminal, stop)
            }
            Kind::Run(command) => self.run(command, &words(command, false)?, stop),
            Kind::Type { text, .. } => {
                let mut text = text.clone();
                if options.enter && !text.ends_with('\n') {
                    text.push('\n');
                }
                let note = format!("typed {} chars", text.chars().count());
                self.type_text(&text, &note, stop)
            }
            Kind::Key(key) if self.has_terminal() => {
                self.enter(&format!("pressed {key}"), stop, |session| {
                    session.program.press(key, stop)?;
                    session.interrupted = key.to_string() == "ctrl+c";
                    Ok(())
                })
            }
            Kind::Key(key) => match key.to_string().as_str() {
                "enter" => self.type_text("\n", "pressed enter", stop),
                "ctrl+d" => self.enter("sent end of input", stop, |session| {
                    session.program.end_input();
                    Ok(())
                }),
                _ => self.enter("sent interrupt", stop, |session| {
                    session.program.interrupt()?;
                    session.interrupted = true;
                    Ok(())
                }),
            },
            Kind::Wait { seconds } => {
                let time = Duration::try_from_secs_f64(*seconds).unwrap_or_default();
                let note = match (&options.until, &mut self.session) {
                    (Some(text), Some(session)) => {
                        self.last = None;
                        let found = session
                            .program
                            .wait_for_text(text, session.answer, time, stop);
                        let text = repr_str(text);
                        if found {
                            format!("saw {text}")
                        } else {
                            format!("did not see {text} within {}s", format_g(*seconds))
                        }
                    }
                    _ => {
                        let _ = stop.sleep(time);
                        "waited".to_owned()
                    }
                };
                if stop.is_stopped() {
                    return Err(AdapterError::Stopped);
                }
                Ok(note)
            }
            Kind::Done { .. } => Ok("done".to_owned()),
            _ => Err(refused("unknown action")),
        }
    }

    fn close(&mut self) -> Result<(), AdapterError> {
        self.end_session();
        Ok(())
    }
}

/// The program that a command names, and its arguments.
fn words(command: &str, interactive: bool) -> Result<Vec<String>, AdapterError> {
    let split = if interactive {
        split::session
    } else {
        split::command
    };
    let words = split(command, cfg!(windows));
    let words = words.map_err(|error| refused(format!("cannot parse command: {error}")))?;
    if words.is_empty() {
        return Err(refused("there is no command"));
    }
    Ok(words)
}

impl Session {
    fn observe(&mut self) -> Observation {
        let code = self.program.exit_code();
        let mut seen = Observation::new(title("cli session", &self.command));
        (seen.stdout, seen.stderr, seen.dropped) = some(self.program.output());
        seen.terminal = self.program.shown();
        if seen.terminal.is_some() {
            // A screen shows both in one place.
            seen.stderr = None;
            let title = self.program.title();
            if !title.trim().is_empty() {
                seen.title += &format!(" · {}", title.trim());
            }
        }
        let Some(code) = code else {
            return seen;
        };
        seen.title += &format!(" (exited {code})");
        seen.exit_code = Some(code);
        // Any other end is a result, and a test says what it means (CLI-07).
        seen.end = Some(if self.interrupted && is_interrupt(code) {
            End::Interrupted(code)
        } else if is_crash(code) {
            seen.alive = false;
            seen.error = Some(format!("interactive session crashed with exit code {code}"));
            End::Crashed(code)
        } else {
            End::Exited(code)
        });
        seen
    }
}

/// What an action says beside what every action has.
struct Options {
    enter: bool,
    interactive: bool,
    terminal: bool,
    until: Option<String>,
}

impl Options {
    fn read(action: &Action) -> Result<Self, AdapterError> {
        let document = action.document();
        let kind = document.get("action").and_then(Value::as_str);
        let kind = kind.unwrap_or_default();
        let yes_or_no = |name: &str, usual: bool| match document.get(name) {
            None => Ok(usual),
            Some(Value::Bool(value)) => Ok(*value),
            Some(_) => Err(refused(format!("{kind}.{name} must be true or false"))),
        };
        let mut options = Self {
            enter: true,
            interactive: false,
            terminal: false,
            until: None,
        };
        match action.kind() {
            Kind::Type { .. } => options.enter = yes_or_no("enter", true)?,
            Kind::Run(_) => {
                options.terminal = yes_or_no("terminal", false)?;
                // Nobody needs a terminal to look at a command that ends by itself.
                options.interactive = yes_or_no("interactive", options.terminal)?;
                if options.terminal && !options.interactive {
                    return Err(refused(format!(
                        "{kind}.terminal needs \"interactive\": true"
                    )));
                }
            }
            Kind::Wait { .. } => {
                options.until = match document.get("until") {
                    None => None,
                    Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
                    Some(_) => return Err(refused("wait.until must be non-empty text")),
                }
            }
            _ => {}
        }
        Ok(options)
    }
}

/// Python and Node read a script from a pipe, unless they are asked for a session.
fn for_session(words: &[String]) -> Vec<String> {
    let mut words = words.to_vec();
    if let [program] = words.as_slice() {
        let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
        let name = name.to_ascii_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        let version = name.strip_prefix("python").unwrap_or("-");
        let numbers = |version: &str| {
            version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        };
        if matches!(name, "py" | "node" | "python") || numbers(version) {
            words.push("-i".to_owned());
        }
    }
    words
}

fn title(kind: &str, command: &str) -> String {
    format!("{kind}: {}", command.chars().take(60).collect::<String>())
}

fn some(output: (String, String, [u64; 2])) -> (Option<String>, Option<String>, [u64; 2]) {
    (Some(output.0), Some(output.1), output.2)
}

/// The beginning of some output in one line.
fn preview(text: &str) -> String {
    let words: Vec<&str> = text
        .split(argus_core::python::is_space)
        .filter(|word| !word.is_empty())
        .collect();
    repr_str(&words.join(" ").chars().take(80).collect::<String>())
}

/// Whether a code means that the program died. On Linux and macOS that is a signal. On
/// Windows it is an error of the system, such as 0xC0000005 for a wrong memory access.
fn is_crash(code: i64) -> bool {
    if cfg!(windows) {
        (0xC000_0000..0xD000_0000).contains(&code)
    } else {
        code < 0
    }
}

fn is_interrupt(code: i64) -> bool {
    code == if cfg!(windows) { 0xC000_013A } else { -2 }
}
