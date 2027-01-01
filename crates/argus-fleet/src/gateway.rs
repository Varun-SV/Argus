//! What other PCs may say to a Control Center.
//!
//! There are three kinds of calls: a new PC joins with a code, a PC that belongs here signs
//! in with its key, and it reports. Nothing here lets the Control Center start, stop or
//! change something on another PC, and no PC can reach the runs of another.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::center::ControlCenter;
use crate::identity::{encode, random, sha256, signed_message, verify_signature};
use crate::messages::{ClockAnswer, EnrollmentAcknowledgement, EnrollmentRequest, Heartbeat};
use crate::refusal::{Refusal, RefusalKind};
use crate::runs::{Announcement, LARGEST_PICTURE, Profile};
use crate::store::now;

pub(crate) const MONITOR_VERSION: &str = "argus-fleet-monitor-v1";
pub(crate) const CALLS: &str = "/fleet/v1/";
pub(crate) const CAPTURED_AT: &str = "x-argus-captured-at";
pub(crate) const OBSERVATION: &str = "x-argus-observation";
/// The longest text of a request or an answer.
pub(crate) const LONGEST: usize = 4 * 1024 * 1024;

const CHALLENGE_TIME: Duration = Duration::from_secs(60);
const SESSION_TIME: Duration = Duration::from_secs(12 * 3600);
const MOST_CHALLENGES: usize = 1024;

/// What a PC signs to open a session.
///
/// The certificate that it sees is part of it. So nobody who stands between the two can use
/// the answer.
pub(crate) fn session_payload(
    center: &str,
    node: &str,
    boot: &str,
    challenge: &str,
    certificate: &[u8; 32],
) -> Value {
    json!({
        "monitor_version": MONITOR_VERSION,
        "control_center_id": center,
        "node_id": node,
        "boot_id": boot,
        "challenge": challenge,
        "tls_certificate_sha256": sha256_text(certificate),
    })
}

/// A digest in digits.
pub(crate) fn sha256_text(digest: &[u8; 32]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Who a Control Center is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Hello {
    pub(crate) monitor_version: String,
    pub(crate) control_center_id: String,
    pub(crate) name: String,
    pub(crate) argus_version: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Enroll {
    pub(crate) request: EnrollmentRequest,
    pub(crate) bootstrap: Bootstrap,
}

/// The secret of a join code.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bootstrap {
    pub(crate) credential_id: String,
    pub(crate) secret: String,
}

impl std::fmt::Debug for Bootstrap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Bootstrap")
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AskChallenge {
    pub(crate) node_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OpenSession {
    pub(crate) node_id: String,
    pub(crate) boot_id: String,
    pub(crate) challenge: String,
    pub(crate) proof_signature: String,
}

#[derive(Deserialize)]
struct Events {
    events: Vec<Value>,
}

/// A PC that has signed in.
#[derive(Debug, Clone)]
pub(crate) struct Session {
    node: String,
    boot: String,
    until: Instant,
}

/// A call that may go on.
#[derive(Debug)]
pub(crate) struct Call {
    path: String,
    session: Option<Session>,
    /// How long the request may be.
    pub(crate) limit: usize,
}

/// What belongs to a live picture.
#[derive(Debug, Default)]
pub(crate) struct PictureNote {
    pub(crate) captured_at: Option<f64>,
    pub(crate) observation_id: String,
}

/// Who waits to sign in, and who has.
#[derive(Default)]
pub(crate) struct Gateway {
    /// By challenge.
    challenges: Mutex<HashMap<String, (String, Instant)>>,
    /// By the digest of the token. The token itself is only on the other side.
    sessions: Mutex<HashMap<String, Session>>,
}

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, Refusal> {
    let value = argus_ates::json::read(body)
        .ok_or_else(|| Refusal::new(RefusalKind::Malformed, "The request is not valid JSON."))?;
    serde_json::from_value(value).map_err(|_| {
        let message = "The request has unexpected or missing fields.";
        Refusal::new(RefusalKind::Malformed, message)
    })
}

fn unknown() -> Refusal {
    Refusal::new(RefusalKind::Unknown, "Unknown address.")
}

/// An answer. Only numbers that are not finite can't be written, and there are none.
fn write(answer: &impl Serialize) -> Value {
    serde_json::to_value(answer).unwrap_or_default()
}

impl Gateway {
    /// Look at a request before its content is read. Who hasn't signed in can't send much.
    pub(crate) fn enter(
        &self,
        center: &ControlCenter,
        path: &str,
        authorization: Option<&str>,
    ) -> Result<Call, Refusal> {
        let path = path.strip_prefix(CALLS).ok_or_else(unknown)?;
        let open = [
            "enroll",
            "enroll/acknowledge",
            "session/challenge",
            "session",
        ];
        let (session, limit) = if open.contains(&path) {
            (None, 64 * 1024)
        } else {
            let limit = match path.split('/').collect::<Vec<_>>()[..] {
                ["heartbeat" | "profile" | "leave"] | ["clock", "probe" | "answer"] => 256 * 1024,
                ["runs", _] | ["runs", _, "events"] => LONGEST,
                ["runs", _, "frame"] => LARGEST_PICTURE,
                _ => return Err(unknown()),
            };
            (Some(self.session(center, authorization)?), limit)
        };
        Ok(Call {
            path: path.to_owned(),
            session,
            limit,
        })
    }

    /// Answer a request.
    pub(crate) fn answer(
        &self,
        center: &ControlCenter,
        call: &Call,
        picture: &PictureNote,
        body: &[u8],
    ) -> Result<Value, Refusal> {
        let Some(session) = &call.session else {
            return self.answer_stranger(center, &call.path, body);
        };
        let (store, node) = (&center.store, session.node.as_str());
        let identity = |what: &str| {
            let message = format!("That {what} belongs to another session.");
            Refusal::new(RefusalKind::Identity, message)
        };
        match call.path.split('/').collect::<Vec<_>>()[..] {
            ["heartbeat"] => {
                let heartbeat = read_heartbeat(body)?;
                if (&*heartbeat.node_id, &heartbeat.boot_id) != (node, &session.boot) {
                    return Err(identity("heartbeat"));
                }
                let now = now();
                store.heartbeat(&heartbeat, now)?;
                let health = if heartbeat.is_degraded() {
                    "degraded"
                } else {
                    "healthy"
                };
                Ok(json!({ "received_at": now, "health_state": health }))
            }
            ["clock", "probe"] => {
                let probe = store.new_clock_probe(node, now())?;
                Ok(json!({
                    "probe_id": probe.probe_id,
                    "control_sent_at": probe.control_sent_at,
                }))
            }
            ["clock", "answer"] => {
                let received_at = now();
                let answer: ClockAnswer = read(body)?;
                if (&*answer.node_id, &answer.boot_id) != (node, &session.boot) {
                    return Err(identity("clock sample"));
                }
                let clock = store.clock_answer(&answer, received_at)?;
                Ok(json!({
                    "offset_ms": clock.offset_ms,
                    "uncertainty_ms": clock.uncertainty_ms,
                }))
            }
            ["profile"] => {
                let profile: Profile = read(body)?;
                store.put_profile(node, &profile, now())?;
                Ok(json!({}))
            }
            ["leave"] => {
                store.remove_node(node, "the PC left", now())?;
                locked(&self.sessions).retain(|_, known| known.node != node);
                Ok(json!({}))
            }
            ["runs", run] => {
                let told: Announcement = read(body)?;
                let last = store.announce(node, run, told, now())?;
                Ok(json!({ "committed_sequence": last }))
            }
            ["runs", run, "events"] => {
                let events: Events = read(body)?;
                let last = store.add_events(node, run, &events.events, now())?;
                Ok(json!({ "committed_sequence": last }))
            }
            ["runs", run, "frame"] => {
                let captured_at = picture.captured_at.unwrap_or(-1.0);
                let observation = &picture.observation_id;
                store.put_picture(node, run, body, captured_at, observation, now())?;
                Ok(json!({}))
            }
            _ => Err(unknown()),
        }
    }

    fn answer_stranger(
        &self,
        center: &ControlCenter,
        path: &str,
        body: &[u8],
    ) -> Result<Value, Refusal> {
        match path {
            "enroll" => {
                let Enroll { request, bootstrap } = read(body)?;
                let (id, secret) = (&bootstrap.credential_id, &bootstrap.secret);
                let answer = center.store.enroll(&request, id, secret, now())?;
                Ok(write(&answer))
            }
            "enroll/acknowledge" => {
                let message: EnrollmentAcknowledgement = read(body)?;
                let answer = center.store.acknowledge(&message, now())?;
                Ok(json!({ "node_id": answer.node_id, "state": answer.state }))
            }
            "session/challenge" => {
                let AskChallenge { node_id } = read(body)?;
                let challenge = encode(&random::<32>()?);
                let mut waiting = locked(&self.challenges);
                waiting.retain(|_, (_, until)| *until > Instant::now());
                if waiting.len() >= MOST_CHALLENGES {
                    return Err(Refusal::new(
                        RefusalKind::Busy,
                        "Too many PCs are connecting at once. Try again shortly.",
                    ));
                }
                let until = Instant::now() + CHALLENGE_TIME;
                waiting.insert(challenge.clone(), (node_id, until));
                Ok(json!({ "challenge": challenge }))
            }
            "session" => self.open_session(center, &read(body)?),
            _ => Err(unknown()),
        }
    }

    fn open_session(&self, center: &ControlCenter, asked: &OpenSession) -> Result<Value, Refusal> {
        // It is gone after the first try, whether that works or not.
        let waiting = locked(&self.challenges).remove(&asked.challenge);
        if waiting.is_none_or(|(node, until)| node != asked.node_id || until < Instant::now()) {
            return Err(Refusal::new(
                RefusalKind::Challenge,
                "That sign-in took too long. Connect again.",
            ));
        }
        let (key, current) = center.store.active_node(&asked.node_id)?;
        let signed = session_payload(
            center.id(),
            &asked.node_id,
            &asked.boot_id,
            &asked.challenge,
            &center.certificate.digest(),
        );
        let signed = signed_message("node-session", &signed);
        verify_signature(&key, &signed, &asked.proof_signature).map_err(|_| {
            Refusal::new(
                RefusalKind::Identity,
                "This PC could not prove its identity.",
            )
        })?;
        let token = encode(&random::<32>()?);
        let session = Session {
            node: asked.node_id.clone(),
            boot: asked.boot_id.clone(),
            until: Instant::now() + SESSION_TIME,
        };
        let mut sessions = locked(&self.sessions);
        // A PC has one. The newer one takes the place of the other.
        sessions.retain(|_, known| known.node != session.node && known.until > Instant::now());
        sessions.insert(sha256(token.as_bytes()), session);
        Ok(json!({ "session_token": token, "current_boot_id": current }))
    }

    fn session(
        &self,
        center: &ControlCenter,
        authorization: Option<&str>,
    ) -> Result<Session, Refusal> {
        let token = authorization.and_then(|text| text.strip_prefix("Bearer "));
        let session = token.and_then(|token| {
            let sessions = locked(&self.sessions);
            sessions.get(&sha256(token.as_bytes())).cloned()
        });
        let session = session
            .filter(|session| session.until > Instant::now())
            .ok_or_else(|| Refusal::new(RefusalKind::Session, "Connect again."))?;
        // It may have been taken out since it signed in.
        center.store.active_node(&session.node)?;
        Ok(session)
    }

    /// Who the Control Center is. Everybody may ask.
    pub(crate) fn hello(center: &ControlCenter) -> Value {
        write(&Hello {
            monitor_version: MONITOR_VERSION.to_owned(),
            control_center_id: center.id().to_owned(),
            name: center.name().to_owned(),
            argus_version: env!("CARGO_PKG_VERSION").to_owned(),
        })
    }
}

/// On the wire a heartbeat has its version beside the other parts.
fn read_heartbeat(body: &[u8]) -> Result<Heartbeat, Refusal> {
    let mut value: Value = read(body)?;
    let version = value
        .as_object_mut()
        .and_then(|parts| parts.remove("heartbeat_version"));
    if version != Some("argus-fleet-heartbeat-v1".into()) {
        return Err(Refusal::new(
            RefusalKind::Malformed,
            "Unsupported heartbeat version.",
        ));
    }
    serde_json::from_value(value).map_err(|_| {
        let message = "The request has unexpected or missing fields.";
        Refusal::new(RefusalKind::Malformed, message)
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Gateway, PictureNote, session_payload};
    use crate::center::ControlCenter;
    use crate::identity::{NodeKey, signed_message};
    use crate::refusal::{Refusal, RefusalKind};
    use crate::registry::tests::node;

    /// Made by the Python model of pull request 45, with a key that protects nothing.
    #[test]
    fn a_session_is_signed_as_in_python() {
        let key = NodeKey::from_seed(&[1; 32]).unwrap();
        let id = |prefix: &str, digit: &str| format!("{prefix}-{}", digit.repeat(32));
        let payload = session_payload(
            &id("CC", "0"),
            &id("NODE", "1"),
            &id("BOOTID", "2"),
            &"C".repeat(43),
            &[0xab; 32],
        );
        assert_eq!(
            key.sign(&signed_message("node-session", &payload)),
            "sghMyUUc14srevjykUKEN8HGeINJOl6d_ERELWLDvQvRaA8j7n96lFHK1Rz0l1f2T5uRukHKLgq55rti_Fa6DQ"
        );
    }

    fn kind<T>(result: Result<T, Refusal>) -> Option<RefusalKind> {
        result.err().map(|error| error.kind)
    }

    struct Side {
        _root: tempfile::TempDir,
        center: ControlCenter,
        gateway: Gateway,
    }

    impl Side {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            Self {
                center: ControlCenter::open(root.path()).unwrap(),
                _root: root,
                gateway: Gateway::default(),
            }
        }

        fn say(
            &self,
            token: Option<&str>,
            call: &str,
            what: &serde_json::Value,
        ) -> Result<serde_json::Value, Refusal> {
            let path = format!("/fleet/v1/{call}");
            let token = token.map(|token| format!("Bearer {token}"));
            let call = self.gateway.enter(&self.center, &path, token.as_deref())?;
            let body = serde_json::to_vec(what).unwrap();
            let picture = PictureNote::default();
            self.gateway.answer(&self.center, &call, &picture, &body)
        }

        /// Sign in with a key, for a PC.
        fn open(&self, key: &NodeKey, node: &str, boot: &str) -> Result<String, Refusal> {
            let ask = json!({ "node_id": node });
            let challenge = self.say(None, "session/challenge", &ask)?["challenge"].clone();
            let (center, certificate) = (self.center.id(), self.center.certificate.digest());
            let text = challenge.as_str().unwrap();
            let signed = session_payload(center, node, boot, text, &certificate);
            let proof = json!({
                "node_id": node,
                "boot_id": boot,
                "challenge": challenge,
                "proof_signature": key.sign(&signed_message("node-session", &signed)),
            });
            let answer = self.say(None, "session", &proof)?;
            // The proof is for one time.
            let again = self.say(None, "session", &proof);
            assert_eq!(kind(again), Some(RefusalKind::Challenge));
            Ok(answer["session_token"].as_str().unwrap().to_owned())
        }
    }

    #[test]
    fn only_the_owner_of_a_key_signs_in() {
        let side = Side::new();
        let (key, id) = node(&side.center.store, side.center.id());
        let (other, _) = node(&side.center.store, side.center.id());
        let profile = json!({
            "name": "lab-1",
            "os": "",
            "argus_version": "",
            "shares_details": false,
        });
        for token in [None, Some("x")] {
            let result = side.say(token, "profile", &profile);
            assert_eq!(kind(result), Some(RefusalKind::Session));
        }
        let wrong = side.open(&other, &id, "BOOTID-1");
        assert_eq!(kind(wrong), Some(RefusalKind::Identity));
        let unknown = side.open(&key, "NODE-1", "BOOTID-1");
        assert_eq!(kind(unknown), Some(RefusalKind::Removed));
        let first = side.open(&key, &id, "BOOTID-1").unwrap();
        side.say(Some(&first), "profile", &profile).unwrap();
        // A newer session takes the place of the older one.
        let second = side.open(&key, &id, "BOOTID-2").unwrap();
        let old = side.say(Some(&first), "profile", &profile);
        assert_eq!(kind(old), Some(RefusalKind::Session));
        side.say(Some(&second), "profile", &profile).unwrap();
        for (call, what, expected) in [
            ("profile", json!({ "name": 1 }), RefusalKind::Malformed),
            ("nothing", json!({}), RefusalKind::Unknown),
            ("runs/RUN-1/stop", json!({}), RefusalKind::Unknown),
            ("heartbeat", json!({}), RefusalKind::Malformed),
        ] {
            let result = side.say(Some(&second), call, &what);
            assert_eq!(kind(result), Some(expected), "{call}");
        }
        side.center.remove(&id).unwrap();
        let gone = side.say(Some(&second), "profile", &profile);
        assert_eq!(kind(gone), Some(RefusalKind::Removed));
    }
}
