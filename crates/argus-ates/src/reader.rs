//! Following the evidence of a run.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::Path;

use argus_core::paths;

use crate::{Event, EventId, EvidenceError, RunId};

pub(crate) const EVIDENCE: &str = "evidence.jsonl";
/// How much is read at once. A longer line is read whole.
const PORTION: u64 = 1024 * 1024;
/// Nothing that Argus writes comes near this.
const LONGEST_LINE: u64 = 64 * 1024 * 1024;

/// Reads what a run has written so far, and later what came after it.
///
/// Every line is checked when it is read: it has the exact form, belongs to this run and has
/// the next number. The end of the file may be a line that is still being written. It is
/// left for the next time.
///
/// Reading needs no lock, so a running test never waits for it.
#[derive(Debug)]
pub struct EvidenceReader {
    file: File,
    /// Behind the last whole line that was read.
    position: u64,
    lines: Lines,
}

/// Checks that the lines of a run come one after the other.
#[derive(Debug)]
pub(crate) struct Lines {
    run: RunId,
    last_sequence: u64,
    seen: HashSet<EventId>,
}

impl Lines {
    pub(crate) fn new(run: RunId) -> Self {
        Self {
            run,
            last_sequence: 0,
            seen: HashSet::new(),
        }
    }

    /// Read the next line, with its end.
    pub(crate) fn read(&mut self, line: &[u8]) -> Result<Event, EvidenceError> {
        let number = self.last_sequence + 1;
        let wrong = |what: String| EvidenceError::NotGenuine(format!("record {number}: {what}"));
        let Some(line) = line.strip_suffix(b"\n") else {
            return Err(wrong("unterminated canonical event line".to_owned()));
        };
        let event = Event::read(line).map_err(|error| wrong(error.to_string()))?;
        if event.run != self.run {
            return Err(wrong(format!(
                "belongs to {}, expected {}",
                event.run, self.run
            )));
        }
        if event.sequence != number {
            let found = event.sequence;
            return Err(wrong(format!(
                "canonical sequence gap, found sequence {found}"
            )));
        }
        if !self.seen.insert(event.id.clone()) {
            return Err(wrong(format!("duplicate event_id {}", event.id)));
        }
        self.last_sequence = number;
        Ok(event)
    }
}

impl EvidenceReader {
    /// Open the evidence in the folder of a run.
    ///
    /// # Errors
    /// The file can't be read, or is a link to somewhere else. A run that has just begun may
    /// have none yet.
    pub fn open(run_dir: &Path, run: RunId) -> Result<Self, EvidenceError> {
        let open = || {
            paths::refuse_link(run_dir)?;
            paths::open_own_file(&run_dir.join(EVIDENCE), OpenOptions::new().read(true))
        };
        Ok(Self {
            file: open().map_err(|error| EvidenceError::unreadable(EVIDENCE, error))?,
            position: 0,
            lines: Lines::new(run),
        })
    }

    /// Go on behind an event that another reader has read: its number, and the
    /// [`Self::position`] behind it. What comes before isn't read again.
    ///
    /// # Errors
    /// As for [`Self::open`].
    pub fn open_after(
        run_dir: &Path,
        run: RunId,
        last_sequence: u64,
        position: u64,
    ) -> Result<Self, EvidenceError> {
        let mut reader = Self::open(run_dir, run)?;
        reader.lines.last_sequence = last_sequence;
        reader.position = position;
        Ok(reader)
    }

    /// The events that came since the last call, or a part of them if there are many. Empty
    /// if there are none.
    ///
    /// # Errors
    /// The file can't be read, or a line is not genuine. Nothing after such a line can be
    /// trusted, and each further call finds it again.
    pub fn read_new(&mut self) -> Result<Vec<Event>, EvidenceError> {
        let lines = self.read_new_lines()?;
        Ok(lines.into_iter().map(|(event, _)| event).collect())
    }

    /// As [`Self::read_new`], with the line of each event, without its end.
    ///
    /// # Errors
    /// As there.
    pub fn read_new_lines(&mut self) -> Result<Vec<(Event, Vec<u8>)>, EvidenceError> {
        let bytes = self
            .whole_lines()
            .map_err(|error| EvidenceError::unreadable(EVIDENCE, error))?;
        let mut events = Vec::new();
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            match self.lines.read(line) {
                Ok(event) => events.push((event, line[..line.len() - 1].to_vec())),
                // What came before it is genuine. The next call finds it again.
                Err(_) if !events.is_empty() => break,
                Err(error) => return Err(error),
            }
            self.position += line.len() as u64;
        }
        Ok(events)
    }

    /// What is behind `position`, up to the last end of a line.
    fn whole_lines(&mut self) -> io::Result<Vec<u8>> {
        let length = self.file.metadata()?.len();
        if length < self.position {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "it is shorter than before",
            ));
        }
        let mut portion = PORTION;
        loop {
            self.file.seek(SeekFrom::Start(self.position))?;
            let mut bytes = Vec::new();
            (&self.file).take(portion).read_to_end(&mut bytes)?;
            if let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') {
                bytes.truncate(end + 1);
                return Ok(bytes);
            }
            if (bytes.len() as u64) < portion {
                return Ok(Vec::new());
            }
            if portion >= LONGEST_LINE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a line is too long",
                ));
            }
            portion *= 4;
        }
    }

    /// The number of the last event that was read. 0 before the first one.
    #[must_use]
    pub fn last_sequence(&self) -> u64 {
        self.lines.last_sequence
    }

    /// Where the last whole line that was read ends in the file.
    #[must_use]
    pub fn position(&self) -> u64 {
        self.position
    }

    /// Whether everything in the file was read.
    ///
    /// # Errors
    /// The file can't be looked at.
    pub fn is_at_the_end(&self) -> Result<bool, EvidenceError> {
        let length = self.file.metadata().map(|found| found.len());
        let length = length.map_err(|error| EvidenceError::unreadable(EVIDENCE, error))?;
        Ok(length == self.position)
    }
}
