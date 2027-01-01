//! A program that runs, its output and its input.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use argus_core::actions::KeyChord;
use argus_core::stop::Stop;
use argus_platform::process::{self, Console, Size};

use super::find::find;
use super::keys;
use super::output::{Output, encode};
use super::screen::Screen;
use crate::Shown;

/// How long output has to be quiet before the program counts as done with printing.
const QUIET: Duration = Duration::from_millis(500);
/// Something in the background can print on and on. Nobody waits longer for it.
const LONGEST_END: Duration = Duration::from_secs(2);
/// The terminal that a program gets, as large as a new window of Windows.
pub(super) const SIZE: Size = Size {
    columns: 120,
    rows: 30,
};
/// How long a program may take to read what is typed.
const TAKES_INPUT: Duration = Duration::from_secs(5);

/// A place in both streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Place(u64, u64);

/// A program with its streams. When it is dropped, it is stopped.
#[derive(Debug)]
pub(super) struct Program {
    process: process::Program,
    stdout: Output,
    stderr: Output,
    input: Option<Input>,
    ended: Option<i64>,
}

/// What can be typed into.
#[derive(Debug)]
struct Input {
    texts: Sender<Vec<u8>>,
    state: Arc<(AtomicU8, Mutex<String>)>,
}

const READY: u8 = 0;
const WRITES: u8 = 1;
const BROKEN: u8 = 2;

impl Input {
    /// A program that doesn't read can hold up whoever writes, so a thread does that.
    fn write(mut stream: impl io::Write + Send + 'static) -> io::Result<Self> {
        let (texts, waiting) = mpsc::channel::<Vec<u8>>();
        let state = Arc::new((AtomicU8::new(READY), Mutex::default()));
        let told = Arc::clone(&state);
        let writer = thread::Builder::new().name("argus-input".to_owned());
        writer.spawn(move || {
            for text in waiting {
                let written = stream.write_all(&text).and_then(|()| stream.flush());
                if let Err(error) = written {
                    *told.1.lock().unwrap_or_else(PoisonError::into_inner) = error.to_string();
                    told.0.store(BROKEN, Ordering::Release);
                    return;
                }
                told.0.store(READY, Ordering::Release);
            }
        })?;
        Ok(Self { texts, state })
    }

    fn state(&self) -> u8 {
        self.state.0.load(Ordering::Acquire)
    }

    fn problem(&self) -> String {
        let problem = self.state.1.lock();
        problem.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Program {
    /// Start a program. Without input it finds none, and never waits for any.
    pub(super) fn start(
        words: &[String],
        directory: Option<&Path>,
        with_input: bool,
    ) -> io::Result<Self> {
        let (name, arguments) = words.split_first().ok_or(io::ErrorKind::NotFound)?;
        let mut command = Command::new(find(name, directory));
        command.args(arguments);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command.stdin(if with_input {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        if let Some(directory) = directory {
            command.current_dir(directory);
        }
        let console = if with_input {
            // Python keeps its output back when nobody seems to look at it.
            if std::env::var_os("PYTHONUNBUFFERED").is_none() {
                command.env("PYTHONUNBUFFERED", "1");
            }
            Console::Shared
        } else {
            Console::Hidden
        };
        let mut process = process::Program::start(command, console)?;
        let (stdin, stdout, stderr) = process.pipes();
        let no_pipe = || io::Error::other("the program has no output");
        Ok(Self {
            stdout: Output::read(stdout.ok_or_else(no_pipe)?)?,
            stderr: Output::read(stderr.ok_or_else(no_pipe)?)?,
            input: stdin.map(Input::write).transpose()?,
            process,
            ended: None,
        })
    }

    /// Start a program in a terminal of its own.
    pub(super) fn start_in_terminal(
        words: &[String],
        directory: Option<&Path>,
    ) -> io::Result<Self> {
        let (name, arguments) = words.split_first().ok_or(io::ErrorKind::NotFound)?;
        let mut command = Command::new(find(name, directory));
        command.args(arguments);
        if let Some(directory) = directory {
            command.current_dir(directory);
        }
        if !cfg!(windows) {
            command.env("TERM", "xterm-256color");
        }
        // The size of the terminal that Argus itself runs in says nothing about this one.
        for name in ["COLUMNS", "LINES"] {
            command.env_remove(OsStr::new(name));
        }
        let (process, input, output) = process::Program::start_in_terminal(command, SIZE)?;
        let input = Input::write(input)?;
        let screen = Screen::new(SIZE.columns, SIZE.rows);
        Ok(Self {
            stdout: Output::of_terminal(screen, output, input.texts.clone())?,
            stderr: Output::none(),
            input: Some(input),
            process,
            ended: None,
        })
    }

    /// What its terminal shows now, if it has one.
    pub(super) fn shown(&self) -> Option<Shown> {
        self.stdout.on_screen(Screen::shown)
    }

    /// Whether it has a terminal.
    pub(super) fn has_terminal(&self) -> bool {
        self.stdout.on_screen(|_| ()).is_some()
    }

    /// The title that it gave to its terminal.
    pub(super) fn title(&self) -> String {
        let title = self.stdout.on_screen(|screen| screen.title().to_owned());
        title.unwrap_or_default()
    }

    /// The code that it ended with, or `None` while it runs.
    pub(super) fn exit_code(&mut self) -> Option<i64> {
        if self.ended.is_none() {
            self.ended = self.process.exit_code().ok().flatten();
        }
        self.ended
    }

    /// Everything that it printed, as output and as errors, and how many bytes of each are
    /// missing.
    pub(super) fn output(&self) -> (String, String, [u64; 2]) {
        let ((stdout, lost), (stderr, more)) = (self.stdout.since(0), self.stderr.since(0));
        (stdout, stderr, [lost, more])
    }

    /// Where its output is now.
    pub(super) fn place(&self) -> Place {
        Place(self.stdout.total(), self.stderr.total())
    }

    /// What it has printed since then, first the output and then the errors.
    pub(super) fn since(&self, place: Place) -> String {
        self.stdout.since(place.0).0 + &self.stderr.since(place.1).0
    }

    fn is_silent(&self) -> bool {
        self.stdout.has_ended() && self.stderr.has_ended()
    }

    /// It has ended, and all that it printed is here.
    fn is_over(&mut self) -> bool {
        self.exit_code().is_some() && self.is_silent()
    }

    /// Look again and again until something is so. The answer is no when the time is up, or
    /// when the run has to stop.
    fn wait(
        &mut self,
        time: Duration,
        stop: &Stop,
        mut is_so: impl FnMut(&mut Self) -> bool,
    ) -> bool {
        let began = Instant::now();
        let mut pause = Duration::from_millis(1);
        loop {
            if is_so(self) {
                return true;
            }
            let left = time.saturating_sub(began.elapsed());
            if left.is_zero() || stop.sleep(pause.min(left)) {
                return false;
            }
            pause = (pause * 2).min(Duration::from_millis(20));
        }
    }

    /// Wait until it has ended. If somebody stops the run meanwhile, what it started in the
    /// background must not go on, so then it counts as one that runs.
    pub(super) fn wait_for_end(&mut self, time: Duration, stop: &Stop) -> Option<i64> {
        self.wait(time, stop, |program| program.exit_code().is_some());
        let code = self.exit_code()?;
        self.wait_for_rest(stop);
        (!stop.is_stopped()).then_some(code)
    }

    /// It has ended. What it started in the background may keep its output open.
    fn wait_for_rest(&mut self, stop: &Stop) {
        let (mut last, mut since) = (self.place(), Instant::now());
        self.wait(LONGEST_END, stop, |program| {
            let now = program.place();
            if now != last {
                (last, since) = (now, Instant::now());
            }
            program.is_silent() || since.elapsed() >= QUIET
        });
    }

    /// Wait until it has printed nothing for a while. If it hasn't printed anything since it
    /// began, that can also mean that it still works, so then it gets all the time.
    pub(super) fn settle(&mut self, quiet: Duration, time: Duration, first: bool, stop: &Stop) {
        let (mut last, mut since) = (self.place(), Instant::now());
        self.wait(time, stop, |program| {
            let now = program.place();
            if now != last {
                (last, since) = (now, Instant::now());
            }
            // A terminal can say something before the program does.
            let may_work = first
                && (last == Place::default()
                    || (program.has_terminal() && program.since(Place::default()).is_empty()));
            program.exit_code().is_some() || (!may_work && since.elapsed() >= quiet)
        });
        if self.exit_code().is_some() {
            self.wait_for_rest(stop);
        }
    }

    /// Wait for a text after some place.
    pub(super) fn wait_for_text(
        &mut self,
        text: &str,
        after: Place,
        time: Duration,
        stop: &Stop,
    ) -> bool {
        // Nobody sees spaces at the end of a line on a screen.
        let text = if self.has_terminal() {
            text.trim_end()
        } else {
            text
        };
        let (mut seen, mut found) = (None, false);
        self.wait(time, stop, |program| {
            let over = program.is_over();
            let now = program.place();
            if seen != Some(now) {
                seen = Some(now);
                found = program.stdout.since(after.0).0.contains(text)
                    || program.stderr.since(after.1).0.contains(text);
            }
            found || over
        });
        found
    }

    /// Type a text.
    pub(super) fn send(&mut self, text: &str, stop: &Stop) -> Result<(), String> {
        let text = if self.has_terminal() {
            // The key for a new line.
            text.replace("\r\n", "\n").replace('\n', "\r").into_bytes()
        } else {
            encode(text)
        };
        self.write(text, stop)
    }

    /// Press some keys in the terminal.
    pub(super) fn press(&mut self, chord: &KeyChord, stop: &Stop) -> Result<(), String> {
        let for_programs = self.stdout.on_screen(Screen::keys_for_programs);
        let text = keys::bytes(chord, for_programs.unwrap_or_default());
        self.write(text.ok_or("no terminal knows these keys")?, stop)
    }

    fn write(&mut self, text: Vec<u8>, stop: &Stop) -> Result<(), String> {
        let code = self.exit_code();
        let Some(input) = &self.input else {
            return Err("session input is closed (end of input was sent)".to_owned());
        };
        if let Some(code) = code {
            return Err(format!("session has exited with code {code}"));
        }
        let broken = |input: &Input| {
            let problem = input.problem();
            Err(format!("session stopped accepting input: {problem}"))
        };
        match input.state() {
            READY => {}
            WRITES => {
                return Err(
                    "the program is not reading its input; earlier input is still waiting"
                        .to_owned(),
                );
            }
            _ => return broken(input),
        }
        let length = text.len();
        let state = Arc::clone(&input.state);
        state.0.store(WRITES, Ordering::Release);
        if input.texts.send(text).is_err() {
            return broken(input);
        }
        self.wait(TAKES_INPUT, stop, |_| {
            state.0.load(Ordering::Acquire) != WRITES
        });
        match self.input.as_ref() {
            Some(input) if input.state() == BROKEN => broken(input),
            Some(input) if input.state() == WRITES => Err(format!(
                "the program did not accept {length} bytes of input within {}s; it may not be \
                 reading its input",
                TAKES_INPUT.as_secs()
            )),
            _ => Ok(()),
        }
    }

    /// Say that no more input comes. The thread that writes closes the pipe then.
    pub(super) fn end_input(&mut self) {
        self.input = None;
    }

    /// Interrupt it, as Ctrl+C does.
    pub(super) fn interrupt(&mut self) -> Result<(), String> {
        if let Some(code) = self.exit_code() {
            return Err(format!("session has exited with code {code}"));
        }
        self.process.interrupt().map_err(|error| error.to_string())
    }

    /// Stop it and everything that it started. It gets this much time to end by itself.
    pub(super) fn stop(&mut self, grace: Duration) {
        self.end_input();
        self.process.stop(grace);
    }

    /// Forget a program that has ended. What it started in the background goes on.
    pub(super) fn let_go(self) {
        self.process.let_go();
    }
}
