//! One line of `evidence.jsonl`.

use argus_core::python::repr_str;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};

use crate::{ATES_VERSION, EventId, EvidenceError, RunId, json};

macro_rules! kinds {
    ($($(#[$doc:meta])* $name:ident = $text:literal,)*) => {
        /// What happened.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum EventKind { $($(#[$doc])* $name,)* }

        impl EventKind {
            const ALL: &[Self] = &[$(Self::$name,)*];

            /// The name in the evidence.
            #[must_use]
            pub fn name(self) -> &'static str {
                match self { $(Self::$name => $text,)* }
            }

            /// The kind with this name.
            #[must_use]
            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|kind| kind.name() == name)
            }
        }
    };
}

kinds! {
    /// The first line of every run: what runs, where and with which model.
    RunStarted = "RUN_STARTED",
    /// The place where the app runs is ready.
    EnvironmentPrepared = "ENVIRONMENT_PREPARED",
    /// A Capsule was created.
    CapsuleCreated = "CAPSULE_CREATED",
    /// The app was started.
    TargetLaunched = "TARGET_LAUNCHED",
    /// A step began.
    StepAttemptStarted = "STEP_ATTEMPT_STARTED",
    /// Argus looked at the app.
    ObservationCaptured = "OBSERVATION_CAPTURED",
    /// The model wants to do something.
    ActionProposed = "ACTION_PROPOSED",
    /// The rules allow it.
    ActionPolicyValidated = "ACTION_POLICY_VALIDATED",
    /// It is about to be done.
    ActionDispatchCommitted = "ACTION_DISPATCH_COMMITTED",
    /// It was done.
    ActionExecuted = "ACTION_EXECUTED",
    /// Nobody knows whether it was done.
    ActionOutcomeUnknown = "ACTION_OUTCOME_UNKNOWN",
    /// A check has a result.
    AssertionEvaluated = "ASSERTION_EVALUATED",
    /// A step ended.
    StepAttemptCompleted = "STEP_ATTEMPT_COMPLETED",
    /// A step will be tried again.
    StepRetryScheduled = "STEP_RETRY_SCHEDULED",
    /// A state that was kept.
    CheckpointCaptured = "CHECKPOINT_CAPTURED",
    /// Something was not kept, for privacy.
    ArtifactSuppressed = "ARTIFACT_SUPPRESSED",
    /// Something about the app that looks wrong.
    FindingRecorded = "FINDING_RECORDED",
    /// A file was kept, such as a picture.
    ArtifactCollected = "ARTIFACT_COLLECTED",
    /// The app was closed.
    TargetClosed = "TARGET_CLOSED",
    /// A Capsule stays for a closer look.
    FailureCapsuleRetained = "FAILURE_CAPSULE_RETAINED",
    /// The place where the app ran was cleaned up.
    EnvironmentReleased = "ENVIRONMENT_RELEASED",
    /// The last line of every run that ended.
    RunCompleted = "RUN_COMPLETED",
    /// Not every step ran.
    RunMarkedIncomplete = "RUN_MARKED_INCOMPLETE",
    /// A number that no event got.
    SequenceTombstone = "SEQUENCE_TOMBSTONE",
}

/// One line of `evidence.jsonl`.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// The run that it belongs to.
    pub run: RunId,
    /// Its name.
    pub id: EventId,
    /// Its place in the run, from 1.
    pub sequence: u64,
    /// What happened.
    pub kind: EventKind,
    /// When.
    pub occurred_at: Timestamp,
    /// The details, which depend on the kind.
    pub payload: Map<String, Value>,
}

impl Event {
    /// The line in the evidence, with its end.
    pub(crate) fn line(&self) -> Vec<u8> {
        let mut line = json::canonical(&json!({
            "ates_version": ATES_VERSION,
            "run_id": self.run.as_str(),
            "event_id": self.id.as_str(),
            "sequence": self.sequence,
            "event_type": self.kind.name(),
            "occurred_at": write_time(self.occurred_at),
            "payload": &self.payload,
        }));
        line.push(b'\n');
        line
    }

    /// Read a line, without its end.
    ///
    /// # Errors
    /// It is not exactly what Argus would write.
    pub fn read(line: &[u8]) -> Result<Self, EvidenceError> {
        let wrong = |what: &str| EvidenceError::not_genuine(format!("canonical event {what}"));
        let Some(value) = json::read(line) else {
            return Err(wrong("line is not valid strict JSON"));
        };
        if json::canonical(&value) != line {
            return Err(wrong("is valid JSON but not canonical ATES JSONL bytes"));
        }
        let Value::Object(mut fields) = value else {
            return Err(wrong("line must contain a JSON object"));
        };
        let mut take = |name: &str| {
            let missing = || wrong(&format!("object has no {name}"));
            fields.remove(name).ok_or_else(missing)
        };
        let version = take("ates_version")?;
        let (run, id) = (take("run_id")?, take("event_id")?);
        let (sequence, kind) = (take("sequence")?, take("event_type")?);
        let (occurred_at, payload) = (take("occurred_at")?, take("payload")?);
        if let Some(name) = fields.keys().next() {
            return Err(wrong(&format!("object has an unexpected field {name}")));
        }
        if version != ATES_VERSION {
            let version = version
                .as_str()
                .map_or_else(|| version.to_string(), repr_str);
            let message = format!("unsupported ATES version: {version}");
            return Err(EvidenceError::NotGenuine(message));
        }
        let kind = kind.as_str().and_then(EventKind::from_name);
        Ok(Self {
            run: run
                .as_str()
                .and_then(|id| id.parse().ok())
                .ok_or_else(|| wrong("has no valid run_id"))?,
            id: id
                .as_str()
                .and_then(|id| id.parse().ok())
                .ok_or_else(|| wrong("has no valid event_id"))?,
            sequence: sequence
                .as_u64()
                .filter(|sequence| *sequence > 0)
                .ok_or_else(|| wrong("has no valid sequence"))?,
            kind: kind.ok_or_else(|| wrong("has an unknown event_type"))?,
            occurred_at: occurred_at
                .as_str()
                .and_then(read_time)
                .ok_or_else(|| wrong("has no valid occurred_at"))?,
            payload: match payload {
                Value::Object(payload) => payload,
                _ => return Err(wrong("payload must be a JSON object")),
            },
        })
    }
}

/// A time as evidence has it, such as `2026-01-01T00:00:00.007000+00:00`. Every time has
/// only one form.
pub(crate) fn read_time(text: &str) -> Option<Timestamp> {
    // Python has no year 0.
    let time: Timestamp = text.parse().ok().filter(|_| !text.starts_with("0000"))?;
    (write_time(time) == text).then_some(time)
}

pub(crate) fn write_time(time: Timestamp) -> String {
    // A time before 1970 counts backwards, but its fraction is written like any other.
    let time = TimeZone::UTC.to_datetime(time);
    let seconds = time.strftime("%Y-%m-%dT%H:%M:%S");
    match time.subsec_nanosecond() / 1000 {
        0 => format!("{seconds}+00:00"),
        fraction => format!("{seconds}.{fraction:06}+00:00"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Event, EventKind, read_time};
    use crate::json::canonical;

    fn document() -> Value {
        json!({
            "ates_version": "0.1",
            "run_id": "RUN-1",
            "event_id": "EVT-1",
            "sequence": 3,
            "event_type": "TARGET_CLOSED",
            "occurred_at": "2026-01-01T00:00:00.007000+00:00",
            "payload": { "x": 1.5 },
        })
    }

    #[test]
    fn a_line_is_read() {
        let event = Event::read(&canonical(&document())).unwrap();
        assert_eq!((event.sequence, event.kind), (3, EventKind::TargetClosed));
        assert_eq!(event.occurred_at.as_microsecond(), 1_767_225_600_007_000);
        assert_eq!(event.payload["x"], 1.5);
    }

    /// An application can show any number, and Python keeps it.
    #[test]
    fn a_line_with_a_large_number_is_read() {
        let line = String::from_utf8(canonical(&document())).unwrap();
        let line = line.replace("1.5", "18446744073709551617");
        let event = Event::read(line.as_bytes()).unwrap();
        assert_eq!(canonical(&event.payload["x"]), b"18446744073709551617");
    }

    #[test]
    fn anything_else_is_refused() {
        for (name, value, message) in [
            (
                "ates_version",
                json!("0.2"),
                "unsupported ATES version: '0.2'",
            ),
            ("ates_version", json!(1), "unsupported ATES version: 1"),
            ("run_id", json!("EVT-1"), "run_id"),
            ("event_id", json!(null), "event_id"),
            ("sequence", json!(0), "sequence"),
            ("sequence", json!(1.0), "sequence"),
            ("sequence", json!(true), "sequence"),
            ("event_type", json!("TARGET_CLOSEd"), "event_type"),
            ("occurred_at", json!("2026-01-01"), "occurred_at"),
            ("payload", json!([]), "payload"),
            ("more", json!(1), "unexpected field more"),
        ] {
            let mut document = document();
            document[name] = value;
            let error = Event::read(&canonical(&document)).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
        let mut without = document();
        without.as_object_mut().unwrap().remove("payload");
        assert!(Event::read(&canonical(&without)).is_err());
        // The same values in another form.
        let line = serde_json::to_vec_pretty(&document()).unwrap();
        let error = Event::read(&line).unwrap_err();
        assert!(error.to_string().contains("not canonical"), "{error}");
        for line in [&b""[..], b"[]", b"1", b"{\"a\":1,\"a\":1}"] {
            assert!(Event::read(line).is_err());
        }
    }

    #[test]
    fn a_time_has_one_form() {
        for good in [
            "2026-01-01T00:00:00+00:00",
            "2026-12-31T23:59:59.999999+00:00",
            "0001-01-01T00:00:00+00:00",
            // A clock that was never set can be wrong by years.
            "1969-12-31T23:59:59.500000+00:00",
            "1969-12-31T23:59:59.999999+00:00",
            "1900-02-28T12:00:00+00:00",
            "0001-01-01T00:00:00.000001+00:00",
        ] {
            assert!(read_time(good).is_some(), "{good}");
        }
        for bad in [
            "2026-01-01T00:00:00Z",
            "2026-01-01T00:00:00.000000+00:00",
            "2026-01-01T00:00:00.5+00:00",
            "2026-01-01T00:00:00.0000001+00:00",
            "2026-01-01 00:00:00+00:00",
            "2026-01-01T01:00:00+01:00",
            "2026-02-30T00:00:00+00:00",
            "0000-01-01T00:00:00+00:00",
            "2026-01-01T24:00:00+00:00",
            "2026-01-01T00:00:60+00:00",
            "",
        ] {
            assert!(read_time(bad).is_none(), "{bad}");
        }
    }
}
