//! What Nodes say and sign.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::identity::{
    IdentityError, NodeKey, fingerprint, random, sha256, signed_message, verify_signature,
};

/// A message that can't be accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageError(String);

impl MessageError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for MessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MessageError {}

/// Whether the text is a name of this kind, such as `NODE-` and 32 digits.
pub(crate) fn is_id(text: &str, prefix: &str) -> bool {
    let digits = text
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('-'));
    digits.is_some_and(|digits| {
        digits.len() == 32
            && digits
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// A name that nothing else has.
pub(crate) fn new_id(prefix: &str) -> Result<String, IdentityError> {
    let number = u128::from_be_bytes(random()?);
    Ok(format!("{prefix}-{number:032x}"))
}

fn expect_id(text: &str, prefix: &str, what: &str) -> Result<(), MessageError> {
    if is_id(text, prefix) {
        Ok(())
    } else {
        Err(MessageError::new(format!("invalid {what}")))
    }
}

/// Text with something in it, no space around it, and not too long.
fn expect_text(text: &str, longest: usize, what: &str) -> Result<(), MessageError> {
    if !text.is_empty()
        && argus_core::python::strip(text) == text
        && text.chars().count() <= longest
    {
        Ok(())
    } else {
        Err(MessageError::new(format!(
            "{what} must be canonical and non-empty"
        )))
    }
}

fn expect_time(time: f64, what: &str) -> Result<(), MessageError> {
    if time.is_finite() && time >= 0.0 {
        Ok(())
    } else {
        Err(MessageError::new(format!(
            "{what} must be finite and non-negative"
        )))
    }
}

/// A Node asks to join.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrollmentRequest {
    /// Name of this request. Asking again with the same one gets the same answer.
    pub enrollment_request_id: String,
    /// Whom it asks.
    pub control_center_id: String,
    /// Public half of its key.
    pub public_key_b64: String,
    /// Fingerprint of it.
    pub public_key_fingerprint: String,
    /// Proof that the other half is there.
    pub proof_signature: String,
}

impl EnrollmentRequest {
    /// Ask to join.
    ///
    /// # Errors
    /// A name has the wrong form.
    pub fn new(
        enrollment_request_id: &str,
        control_center_id: &str,
        key: &NodeKey,
    ) -> Result<Self, MessageError> {
        let mut request = Self {
            enrollment_request_id: enrollment_request_id.to_owned(),
            control_center_id: control_center_id.to_owned(),
            public_key_b64: key.public_key_b64(),
            public_key_fingerprint: key.fingerprint(),
            proof_signature: String::new(),
        };
        request.check()?;
        request.proof_signature = key.sign(&request.signed());
        Ok(request)
    }

    fn check(&self) -> Result<(), MessageError> {
        expect_id(
            &self.enrollment_request_id,
            "ENROLL",
            "enrollment request id",
        )?;
        expect_text(&self.control_center_id, 255, "control center id")
    }

    fn signed(&self) -> Vec<u8> {
        let payload = json!({
            "control_center_id": self.control_center_id,
            "enrollment_request_id": self.enrollment_request_id,
            "public_key_b64": self.public_key_b64,
            "public_key_fingerprint": self.public_key_fingerprint,
        });
        signed_message("node-enrollment", &payload)
    }

    /// Check the form and the proof.
    ///
    /// # Errors
    /// One of them is wrong.
    pub fn verify(&self) -> Result<(), MessageError> {
        self.check()?;
        if fingerprint(&self.public_key_b64).ok().as_ref() != Some(&self.public_key_fingerprint) {
            return Err(MessageError::new(
                "Node public-key fingerprint does not match",
            ));
        }
        verify_signature(&self.public_key_b64, &self.signed(), &self.proof_signature)
            .map_err(|_| MessageError::new("Node enrollment proof-of-possession failed"))
    }
}

/// A Node confirms that it got its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrollmentAcknowledgement {
    /// The request that was answered.
    pub enrollment_request_id: String,
    /// The name that it got.
    pub node_id: String,
    /// From whom.
    pub control_center_id: String,
    /// Public half of its key.
    pub public_key_b64: String,
    /// Proof that the other half is there.
    pub proof_signature: String,
}

impl EnrollmentAcknowledgement {
    /// Confirm a name.
    #[must_use]
    pub fn new(
        enrollment_request_id: &str,
        node_id: &str,
        control_center_id: &str,
        key: &NodeKey,
    ) -> Self {
        let mut acknowledgement = Self {
            enrollment_request_id: enrollment_request_id.to_owned(),
            node_id: node_id.to_owned(),
            control_center_id: control_center_id.to_owned(),
            public_key_b64: key.public_key_b64(),
            proof_signature: String::new(),
        };
        acknowledgement.proof_signature = key.sign(&acknowledgement.signed(&key.fingerprint()));
        acknowledgement
    }

    fn signed(&self, fingerprint: &str) -> Vec<u8> {
        let payload = json!({
            "control_center_id": self.control_center_id,
            "enrollment_request_id": self.enrollment_request_id,
            "node_id": self.node_id,
            "public_key_fingerprint": fingerprint,
        });
        signed_message("node-enrollment-ack", &payload)
    }

    /// Check the form and the proof. That the names belong together is for the Control Center
    /// to check.
    ///
    /// # Errors
    /// One of them is wrong.
    pub fn verify(&self) -> Result<(), MessageError> {
        expect_id(
            &self.enrollment_request_id,
            "ENROLL",
            "enrollment request id",
        )?;
        expect_id(&self.node_id, "NODE", "node id")?;
        let wrong = |error: crate::IdentityError| MessageError::new(error.to_string());
        let fingerprint = fingerprint(&self.public_key_b64).map_err(wrong)?;
        let message = self.signed(&fingerprint);
        verify_signature(&self.public_key_b64, &message, &self.proof_signature).map_err(wrong)
    }
}

/// What a Node could take on. Nobody uses it while runs are only watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capacity {
    /// Most runs at once.
    pub max_sessions: u64,
    /// Runs now.
    pub active_sessions: u64,
    /// Memory.
    pub memory_mb: u64,
    /// Memory that is free.
    pub available_memory_mb: u64,
    /// Space on the disk that is free.
    pub disk_free_mb: u64,
}

impl Capacity {
    fn check(self) -> Result<(), MessageError> {
        let message = if self.max_sessions < 1 {
            "capacity max_sessions must be at least one"
        } else if self.active_sessions > self.max_sessions {
            "active_sessions cannot exceed max_sessions"
        } else if self.available_memory_mb > self.memory_mb {
            "available_memory_mb cannot exceed memory_mb"
        } else {
            return Ok(());
        };
        Err(MessageError::new(message))
    }
}

/// A Capsule image that a Node has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    /// Its name on that PC.
    pub alias: String,
    /// Its name everywhere.
    pub image_id: String,
    /// `sha256:` and the digest of its content.
    pub digest: String,
    /// The system in it.
    pub guest_os: String,
}

impl Image {
    fn check(&self) -> Result<(), MessageError> {
        expect_text(&self.alias, 255, "image alias")?;
        expect_text(&self.image_id, 255, "image id")?;
        expect_text(&self.guest_os, 64, "image guest os")?;
        let digits = self.digest.strip_prefix("sha256:").unwrap_or_default();
        if digits.len() == 64
            && digits
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Ok(());
        }
        Err(MessageError::new(
            "image digest must be a lowercase sha256:<64-hex> immutable identity",
        ))
    }
}

/// How well a PC keeps its clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncStatus {
    /// It is set by a time server.
    Healthy,
    /// The PC doesn't say.
    Unknown,
    /// It is set now and then.
    Degraded,
    /// Nothing sets it.
    Unsynchronized,
}

/// A Node is there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Heartbeat {
    /// Name of this message. Sending it again changes nothing.
    pub heartbeat_id: String,
    /// The Node.
    pub node_id: String,
    /// Name of this start of the Node. Another one begins with every start.
    pub boot_id: String,
    /// Number since the start, from 1.
    pub sequence: u64,
    /// Whom it tells.
    pub control_center_id: String,
    /// Version of Argus.
    pub agent_version: String,
    /// `windows`, `linux` or `macos`.
    pub host_os: String,
    /// What runs Capsules there.
    pub provider: String,
    /// What it could take on.
    pub capacity: Capacity,
    /// Images that it has.
    pub images: Vec<Image>,
    /// Runs that go on.
    pub active_session_ids: Vec<String>,
    /// What doesn't work as it should.
    pub degraded_conditions: Vec<String>,
    /// How well it keeps its clock.
    pub sync_status: SyncStatus,
    /// Its clock, in seconds since 1970.
    pub node_time: f64,
    /// A clock of it that nobody sets.
    pub monotonic_seconds: f64,
    /// Public half of its key.
    pub public_key_b64: String,
    /// Proof that the other half is there.
    pub proof_signature: String,
    /// The start before this one, in the first message after a start. It proves that the
    /// Node knew that one.
    pub previous_boot_id: Option<String>,
}

impl Heartbeat {
    /// Fill in the key and sign.
    ///
    /// # Errors
    /// A part has the wrong form.
    pub fn signed_by(mut self, key: &NodeKey) -> Result<Self, MessageError> {
        self.public_key_b64 = key.public_key_b64();
        self.check()?;
        self.proof_signature = key.sign(&signed_message("node-heartbeat", &self.payload()));
        Ok(self)
    }

    fn check(&self) -> Result<(), MessageError> {
        expect_id(&self.heartbeat_id, "HEARTBEAT", "heartbeat id")?;
        expect_id(&self.node_id, "NODE", "node id")?;
        expect_id(&self.boot_id, "BOOTID", "Node boot id")?;
        if let Some(previous) = &self.previous_boot_id {
            expect_id(previous, "BOOTID", "previous Node boot id")?;
            if *previous == self.boot_id {
                return Err(MessageError::new(
                    "previous Node boot id must differ from current boot id",
                ));
            }
        }
        if self.sequence < 1 {
            return Err(MessageError::new(
                "heartbeat sequence must be a positive integer",
            ));
        }
        expect_text(&self.control_center_id, 255, "control center id")?;
        expect_text(&self.agent_version, 128, "agent version")?;
        expect_text(&self.host_os, 64, "host os")?;
        expect_text(&self.provider, 64, "provider")?;
        expect_time(self.node_time, "Node wall time")?;
        expect_time(self.monotonic_seconds, "Node monotonic time")?;
        self.capacity.check()?;
        if self.images.len() > 4096 {
            return Err(MessageError::new(
                "heartbeat image inventory is unreasonably large",
            ));
        }
        self.images.iter().try_for_each(Image::check)?;
        for (texts, longest, what) in [
            (&self.active_session_ids, 128, "active session id"),
            (&self.degraded_conditions, 256, "degraded condition"),
        ] {
            texts
                .iter()
                .try_for_each(|text| expect_text(text, longest, what))?;
            expect_unique(texts.iter(), what)?;
        }
        expect_unique(self.images.iter().map(|image| &image.alias), "image alias")
    }

    /// What is signed.
    #[must_use]
    pub fn payload(&self) -> Value {
        let mut payload = serde_json::to_value(self).unwrap_or_default();
        if let Some(payload) = payload.as_object_mut() {
            payload.remove("proof_signature");
            payload.insert(
                "heartbeat_version".to_owned(),
                "argus-fleet-heartbeat-v1".into(),
            );
        }
        payload
    }

    /// The message as it is sent.
    pub(crate) fn on_the_wire(&self) -> Value {
        let mut message = self.payload();
        if let Some(message) = message.as_object_mut() {
            let proof = self.proof_signature.clone();
            message.insert("proof_signature".to_owned(), proof.into());
        }
        message
    }

    /// Digest of what is signed. Two messages with the same name must have the same.
    #[must_use]
    pub fn request_digest(&self) -> String {
        sha256(&argus_ates::json::canonical(&self.payload()))
    }

    /// Check the form and the proof.
    ///
    /// # Errors
    /// One of them is wrong.
    pub fn verify(&self) -> Result<(), MessageError> {
        self.check()?;
        let message = signed_message("node-heartbeat", &self.payload());
        verify_signature(&self.public_key_b64, &message, &self.proof_signature)
            .map_err(|_| MessageError::new("Node heartbeat signature is invalid"))
    }

    /// Whether the PC reports a problem of its own.
    #[must_use]
    pub fn is_degraded(&self) -> bool {
        !self.degraded_conditions.is_empty()
            || matches!(
                self.sync_status,
                SyncStatus::Degraded | SyncStatus::Unsynchronized
            )
    }
}

fn expect_unique<'a>(
    texts: impl Iterator<Item = &'a String>,
    what: &str,
) -> Result<(), MessageError> {
    let mut seen = HashSet::new();
    for text in texts {
        if !seen.insert(text) {
            return Err(MessageError::new(format!("{what} must not come twice")));
        }
    }
    Ok(())
}

/// The Control Center asks a Node for its time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockProbe {
    /// Name of the question.
    pub probe_id: String,
    /// The Node.
    pub node_id: String,
    /// Who asks.
    pub control_center_id: String,
    /// When, by the clock of the Control Center.
    pub control_sent_at: f64,
}

/// What a Node answers about its time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockAnswer {
    /// Name of the question.
    pub probe_id: String,
    /// The Node.
    pub node_id: String,
    /// Who asked.
    pub control_center_id: String,
    /// Name of this start of the Node.
    pub boot_id: String,
    /// When the question came, by the clock of the Node.
    pub node_received_at: f64,
    /// When the answer left.
    pub node_sent_at: f64,
    /// A clock of it that nobody sets.
    pub node_monotonic_seconds: f64,
    /// Public half of its key.
    pub public_key_b64: String,
    /// Proof that the other half is there.
    pub proof_signature: String,
}

impl ClockAnswer {
    /// Fill in the key and sign.
    ///
    /// # Errors
    /// A part has the wrong form.
    pub fn signed_by(mut self, key: &NodeKey) -> Result<Self, MessageError> {
        self.public_key_b64 = key.public_key_b64();
        self.check()?;
        self.proof_signature = key.sign(&signed_message("node-clock-probe", &self.payload()));
        Ok(self)
    }

    fn check(&self) -> Result<(), MessageError> {
        expect_id(&self.probe_id, "CLOCKPROBE", "clock probe id")?;
        expect_id(&self.node_id, "NODE", "node id")?;
        expect_id(&self.boot_id, "BOOTID", "Node boot id")?;
        expect_text(&self.control_center_id, 255, "control center id")?;
        expect_time(self.node_received_at, "Node probe receive time")?;
        expect_time(self.node_sent_at, "Node probe send time")?;
        expect_time(self.node_monotonic_seconds, "Node probe monotonic time")?;
        if self.node_sent_at < self.node_received_at {
            return Err(MessageError::new(
                "Node clock probe send time precedes receive time",
            ));
        }
        Ok(())
    }

    fn payload(&self) -> Value {
        let mut payload = serde_json::to_value(self).unwrap_or_default();
        if let Some(payload) = payload.as_object_mut() {
            payload.remove("proof_signature");
            payload.insert(
                "clock_assessment_version".to_owned(),
                "argus-fleet-clock-assessment-v1".into(),
            );
        }
        payload
    }

    /// Digest of what is signed.
    pub(crate) fn request_digest(&self) -> String {
        sha256(&argus_ates::json::canonical(&self.payload()))
    }

    /// Check the form and the proof.
    ///
    /// # Errors
    /// One of them is wrong.
    pub fn verify(&self) -> Result<(), MessageError> {
        self.check()?;
        let message = signed_message("node-clock-probe", &self.payload());
        verify_signature(&self.public_key_b64, &message, &self.proof_signature)
            .map_err(|_| MessageError::new("Node clock probe signature is invalid"))
    }

    /// How far the Node's clock is ahead, and how exact that is.
    ///
    /// # Errors
    /// The times can't be true, or it answers another question.
    pub fn assess(&self, probe: &ClockProbe, received_at: f64) -> Result<Clock, MessageError> {
        let asked = (&probe.probe_id, &probe.node_id, &probe.control_center_id);
        if asked != (&self.probe_id, &self.node_id, &self.control_center_id) {
            return Err(MessageError::new("clock probe answer is for another probe"));
        }
        expect_time(probe.control_sent_at, "Control Center probe send time")?;
        expect_time(received_at, "Control Center probe receive time")?;
        let observed = received_at - probe.control_sent_at;
        if observed < 0.0 {
            return Err(MessageError::new(
                "Control Center probe receive time precedes send time",
            ));
        }
        let on_the_way = observed - (self.node_sent_at - self.node_received_at);
        if on_the_way < -1e-6 {
            return Err(MessageError::new(
                "clock probe timing is inconsistent with the observed round trip",
            ));
        }
        let round_trip_ms = on_the_way.max(0.0) * 1000.0;
        let there = self.node_received_at - probe.control_sent_at;
        let back = self.node_sent_at - received_at;
        Ok(Clock {
            offset_ms: f64::midpoint(there, back) * 1000.0,
            uncertainty_ms: round_trip_ms / 2.0,
            round_trip_ms,
        })
    }
}

/// The clock of a Node against that of the Control Center.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clock {
    /// How far the Node is ahead.
    pub offset_ms: f64,
    /// How wrong that can be.
    pub uncertainty_ms: f64,
    /// How long question and answer were on the way.
    pub round_trip_ms: f64,
}
