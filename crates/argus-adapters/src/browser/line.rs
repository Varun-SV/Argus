//! The line to a browser: JSON texts over two pipes, each with a zero byte at its end.
//!
//! The browser listens nowhere else, so no other program can control it.

use std::collections::VecDeque;
use std::io::{self, BufRead as _, BufReader, PipeReader, PipeWriter, Read as _, Write as _};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use argus_core::stop::Stop;
use serde_json::{Value, json};

/// A picture is the longest thing that a browser says. This is far more.
const LONGEST: u64 = 256 * 1024 * 1024;

/// Why the browser gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Trouble {
    /// It says why it doesn't do that.
    Refused(String),
    /// It took too long.
    TimedOut,
    /// It is gone.
    Gone,
    /// Somebody stopped the run.
    Stopped,
}

/// What the browser said and nobody has read yet.
#[derive(Debug, Default)]
struct Inbox {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct State {
    messages: VecDeque<Value>,
    closed: bool,
}

#[derive(Debug)]
pub(super) struct Line {
    out: PipeWriter,
    inbox: Arc<Inbox>,
    last: u64,
}

impl Line {
    pub(super) fn new(out: PipeWriter, incoming: PipeReader) -> io::Result<Self> {
        let inbox = Arc::<Inbox>::default();
        let filled = Arc::clone(&inbox);
        let reader = thread::Builder::new().name("argus-browser".to_owned());
        reader.spawn(move || {
            let mut incoming = BufReader::new(incoming);
            while let Some(message) = read(&mut incoming) {
                filled.change(|state| state.messages.push_back(message));
            }
            filled.change(|state| state.closed = true);
        })?;
        Ok(Self {
            out,
            inbox,
            last: 0,
        })
    }

    /// Ask for something. The answer comes later, with this number.
    pub(super) fn send(
        &mut self,
        session: Option<&str>,
        method: &str,
        parameters: Value,
    ) -> Result<u64, Trouble> {
        self.last += 1;
        let mut message = json!({"id": self.last, "method": method, "params": parameters});
        if let Some(session) = session {
            message["sessionId"] = session.into();
        }
        let mut text = message.to_string().into_bytes();
        text.push(0);
        self.out.write_all(&text).map_err(|_| Trouble::Gone)?;
        Ok(self.last)
    }

    /// The next thing that the browser says.
    pub(super) fn next(&self, until: Instant, stop: &Stop) -> Result<Value, Trouble> {
        /// So often it is asked whether the run has to stop.
        const LOOK: Duration = Duration::from_millis(50);
        let state = self.inbox.state.lock();
        let mut state = state.unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(message) = state.messages.pop_front() {
                return Ok(message);
            }
            if state.closed {
                return Err(Trouble::Gone);
            }
            if stop.is_stopped() {
                return Err(Trouble::Stopped);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Trouble::TimedOut);
            }
            let waited = self.inbox.changed.wait_timeout(state, left.min(LOOK));
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// What it has said already.
    pub(super) fn ready(&self) -> Option<Value> {
        let state = self.inbox.state.lock();
        let mut state = state.unwrap_or_else(PoisonError::into_inner);
        state.messages.pop_front()
    }

    pub(super) fn is_closed(&self) -> bool {
        let state = self.inbox.state.lock();
        let state = state.unwrap_or_else(PoisonError::into_inner);
        state.closed && state.messages.is_empty()
    }
}

impl Inbox {
    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner));
        self.changed.notify_all();
    }
}

/// `None` at the end, or after something that isn't a message.
fn read(incoming: &mut BufReader<PipeReader>) -> Option<Value> {
    let mut text = Vec::new();
    let length = incoming.take(LONGEST).read_until(0, &mut text).ok()?;
    if length == 0 || text.pop() != Some(0) {
        return None;
    }
    serde_json::from_slice(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(20)
    }

    #[test]
    fn messages_go_both_ways() {
        let (mut asked, out) = io::pipe().unwrap();
        let (incoming, mut browser) = io::pipe().unwrap();
        let mut line = Line::new(out, incoming).unwrap();
        let stop = Stop::default();
        assert_eq!(line.send(None, "A.b", json!({})), Ok(1));
        assert_eq!(line.send(Some("S"), "C.d", json!({"e": 1})), Ok(2));
        let expected = concat!(
            r#"{"id":1,"method":"A.b","params":{}}"#,
            "\0",
            r#"{"id":2,"method":"C.d","params":{"e":1},"sessionId":"S"}"#,
            "\0"
        );
        let mut text = vec![0; expected.len()];
        asked.read_exact(&mut text).unwrap();
        assert_eq!(String::from_utf8(text).unwrap(), expected);

        browser.write_all(b"{\"id\":1}\0{\"id\"").unwrap();
        assert_eq!(line.next(soon(), &stop), Ok(json!({"id": 1})));
        assert_eq!(line.next(Instant::now(), &stop), Err(Trouble::TimedOut));
        browser.write_all(b":2}\0").unwrap();
        assert_eq!(line.next(soon(), &stop), Ok(json!({"id": 2})));
        assert!(!line.is_closed() && line.ready().is_none());

        // The rest of a message that never came isn't one.
        browser.write_all(b"{}").unwrap();
        drop(browser);
        assert_eq!(line.next(soon(), &stop), Err(Trouble::Gone));
        assert!(line.is_closed());
        drop(asked);
        assert_eq!(line.send(None, "A.b", json!({})), Err(Trouble::Gone));
    }

    #[test]
    fn a_stopped_run_waits_for_nothing() {
        let (_asked, out) = io::pipe().unwrap();
        let (incoming, _browser) = io::pipe().unwrap();
        let line = Line::new(out, incoming).unwrap();
        let stop = Stop::default();
        stop.stop();
        assert_eq!(line.next(soon(), &stop), Err(Trouble::Stopped));
    }

    #[test]
    fn what_is_no_message_ends_the_line() {
        let (_asked, out) = io::pipe().unwrap();
        let (incoming, mut browser) = io::pipe().unwrap();
        let line = Line::new(out, incoming).unwrap();
        browser.write_all(b"hello\0{}\0").unwrap();
        assert_eq!(line.next(soon(), &Stop::default()), Err(Trouble::Gone));
    }
}
