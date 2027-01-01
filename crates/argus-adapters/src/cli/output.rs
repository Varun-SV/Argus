//! What a program prints, kept up to a limit.

use std::io::{ErrorKind, Read};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use argus_core::python::universal_newlines;

use super::screen::Screen;

/// So many bytes of each stream are kept, from its end (CLI-01).
const KEPT: usize = 8 * 1024 * 1024;

/// One stream. A thread reads it all the time, so that the program never waits for Argus.
#[derive(Debug, Clone, Default)]
pub(super) struct Output(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    bytes: Vec<u8>,
    dropped: u64,
    ended: bool,
    /// What a terminal makes of it. Then nothing else is kept.
    screen: Option<Screen>,
}

impl State {
    fn total(&self) -> u64 {
        match &self.screen {
            Some(screen) => screen.total(),
            None => self.dropped + self.bytes.len() as u64,
        }
    }

    fn add(&mut self, bytes: &[u8]) {
        if let Some(screen) = &mut self.screen {
            return screen.add(bytes);
        }
        self.bytes.extend_from_slice(bytes);
        // Moving the rest is work, so it is done now and then.
        if self.bytes.len() > KEPT + KEPT / 4 {
            self.cut();
        }
    }

    fn cut(&mut self) {
        let old = self.bytes.len().saturating_sub(KEPT);
        self.bytes.drain(..old);
        self.dropped += old as u64;
    }
}

impl Output {
    /// Read a stream until it ends.
    pub(super) fn read(stream: impl Read + Send + 'static) -> std::io::Result<Self> {
        Self::read_into(None, stream, |_| {})
    }

    /// Read what a program sends to its terminal. The answers of that go back to it.
    pub(super) fn of_terminal(
        screen: Screen,
        stream: impl Read + Send + 'static,
        answers: Sender<Vec<u8>>,
    ) -> std::io::Result<Self> {
        Self::read_into(Some(screen), stream, move |state| {
            let answer = state.screen.as_mut().map(Screen::take_answers);
            if let Some(answer) = answer.filter(|answer| !answer.is_empty()) {
                // If nobody writes any more, nobody waits for it either.
                let _ = answers.send(answer);
            }
        })
    }

    /// One that says nothing.
    pub(super) fn none() -> Self {
        let output = Self::default();
        output.state().ended = true;
        output
    }

    fn read_into(
        screen: Option<Screen>,
        mut stream: impl Read + Send + 'static,
        then: impl Fn(&mut State) + Send + 'static,
    ) -> std::io::Result<Self> {
        let output = Self::default();
        output.state().screen = screen;
        let into = output.clone();
        let reader = thread::Builder::new().name("argus-output".to_owned());
        reader.spawn(move || {
            let mut chunk = vec![0; 64 * 1024];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(length) => {
                        let mut state = into.state();
                        state.add(&chunk[..length]);
                        then(&mut state);
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            into.state().ended = true;
        })?;
        Ok(output)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nothing more will come.
    pub(super) fn has_ended(&self) -> bool {
        self.state().ended
    }

    /// Ask the terminal something, if it is one.
    pub(super) fn on_screen<T>(&self, ask: impl FnOnce(&Screen) -> T) -> Option<T> {
        self.state().screen.as_ref().map(ask)
    }

    /// How much has come so far. It is a place to read on from, too.
    pub(super) fn total(&self) -> u64 {
        self.state().total()
    }

    /// Whether a text has come since this place. On a screen only some of its lines have to be new.
    pub(super) fn has_new(&self, text: &str, place: u64) -> bool {
        let on_screen = self.on_screen(|screen| screen.has_new(text, place));
        on_screen.unwrap_or_else(|| self.since(place).0.contains(text))
    }

    /// The text from a place on, and how many bytes are missing before it.
    pub(super) fn since(&self, place: u64) -> (String, u64) {
        let mut state = self.state();
        if let Some(screen) = &state.screen {
            return screen.since(place);
        }
        state.cut();
        let missing = state.dropped.saturating_sub(place);
        let start = usize::try_from(place.saturating_sub(state.dropped)).unwrap_or(usize::MAX);
        let mut bytes = state.bytes.get(start..).unwrap_or_default();
        if missing > 0 {
            // The first character may have lost its beginning.
            let rest = bytes
                .iter()
                .take(3)
                .take_while(|byte| **byte & 0xC0 == 0x80);
            bytes = &bytes[rest.count()..];
        }
        (universal_newlines(&decode(bytes, state.ended)), missing)
    }
}

/// Programs print UTF-8. On Windows, many use the older encoding of the system instead.
fn decode(bytes: &[u8], ended: bool) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // The rest of the last character is still to come.
        Err(error) if !ended && error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(_) => decode_other(bytes),
    }
}

#[cfg(windows)]
fn decode_other(bytes: &[u8]) -> String {
    argus_platform::code_page::decode(bytes)
}

#[cfg(not(windows))]
fn decode_other(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Text as a program reads it from its input. Most programs on Windows expect the encoding of
/// the system there.
pub(super) fn encode(text: &str) -> Vec<u8> {
    #[cfg(windows)]
    return argus_platform::code_page::encode(text);
    #[cfg(not(windows))]
    text.as_bytes().to_vec()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn read(bytes: Vec<u8>) -> Output {
        let output = Output::read(std::io::Cursor::new(bytes)).unwrap();
        while !output.has_ended() {
            thread::sleep(Duration::from_millis(1));
        }
        output
    }

    #[test]
    fn the_end_of_a_flood_is_kept() {
        let output = read("é".repeat(KEPT).into_bytes());
        let (text, missing) = output.since(0);
        assert_eq!((text.len(), missing), (KEPT, KEPT as u64));
        assert!(text.chars().all(|ch| ch == 'é'));
        assert_eq!(output.total(), 2 * KEPT as u64);
        // From the middle of a character on.
        let (text, missing) = output.since(KEPT as u64 - 1);
        assert_eq!((text.len(), missing), (KEPT, 1));
        assert_eq!(output.since(output.total()), (String::new(), 0));
        assert_eq!(output.since(u64::MAX), (String::new(), 0));
    }

    #[test]
    fn text_is_read_as_it_was_meant() {
        assert_eq!(read(b"a\r\nb\rc\n".to_vec()).since(0).0, "a\nb\nc\n");
        assert_eq!(decode(b"caf\xc3\xa9 \xe6\x97", false), "café ");
        assert_ne!(decode(b"caf\xc3\xa9 \xe6\x97", true), "café ");
        // Windows-1252, which is what an English Windows uses.
        let text = decode(b"caf\xe9!", true);
        assert!(text.starts_with("caf") && text.ends_with('!') && text.chars().count() == 5);
    }
}
