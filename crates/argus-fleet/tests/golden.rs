//! Messages and keys of the Python version (`tests/golden/fleet`).

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::path::{Path, PathBuf};

use argus_ates::json::canonical;
use argus_core::python::parse_json;
use argus_fleet::messages::{
    ClockAnswer, ClockProbe, EnrollmentAcknowledgement, EnrollmentRequest, Heartbeat,
};
use argus_fleet::{NodeKey, fingerprint, signed_message};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn golden(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/fleet")
        .join(path)
}

fn expected(name: &str) -> Value {
    let text = fs::read_to_string(golden(&format!("expected/{name}.json"))).unwrap();
    parse_json(&text).unwrap()["value"].clone()
}

/// The key of the recorded PC. Nobody else on the computer may read such a file.
fn node_key(folder: &Path) -> NodeKey {
    let path = folder.join("node.key.json");
    fs::write(&path, fs::read(golden("keys/node.key.json")).unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(NodeKey::load(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    NodeKey::load(&path).unwrap()
}

/// The recorded messages of one kind, and what the verifier says about each of them and
/// about the changed ones.
fn check<T: DeserializeOwned>(
    kind: &str,
    verify: impl Fn(&T) -> Result<(), argus_fleet::messages::MessageError>,
) -> T {
    let messages = expected("messages");
    let recorded = messages
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["kind"] == kind);
    let recorded = recorded.unwrap();
    let read = |message: &Value| serde_json::from_value::<T>(message.clone()).unwrap();
    for changed in recorded["tampered"].as_array().unwrap() {
        let mut message = recorded["message"].clone();
        message[changed["field"].as_str().unwrap()] = changed["value"].clone();
        let error = verify(&read(&message)).unwrap_err().to_string();
        assert_eq!(
            error, changed["verify"]["error"]["message"],
            "{kind}: {changed}"
        );
    }
    let message = read(&recorded["message"]);
    verify(&message).unwrap();
    message
}

/// What was signed, as it was recorded.
fn signed(kind: &str) -> String {
    let messages = expected("messages");
    let mut messages = messages.as_array().unwrap().iter();
    let recorded = messages.find(|message| message["kind"] == kind).unwrap();
    recorded["canonical_message"].as_str().unwrap().to_owned()
}

#[test]
fn joining_is_signed_as_in_python() {
    let folder = tempfile::tempdir().unwrap();
    let key = node_key(folder.path());
    let recorded: EnrollmentRequest = check("node-enrollment", EnrollmentRequest::verify);
    let (id, center) = (&recorded.enrollment_request_id, &recorded.control_center_id);
    assert_eq!(EnrollmentRequest::new(id, center, &key).unwrap(), recorded);

    let recorded: EnrollmentAcknowledgement =
        check("node-enrollment-ack", EnrollmentAcknowledgement::verify);
    let node = &recorded.node_id;
    assert_eq!(
        EnrollmentAcknowledgement::new(id, node, center, &key),
        recorded
    );
}

#[test]
fn heartbeats_are_signed_as_in_python() {
    let folder = tempfile::tempdir().unwrap();
    let key = node_key(folder.path());
    let recorded: Heartbeat = check("node-heartbeat", Heartbeat::verify);
    let message = signed_message("node-heartbeat", &recorded.payload());
    assert_eq!(
        String::from_utf8(message).unwrap(),
        signed("node-heartbeat")
    );
    let flow = &expected("flow")["heartbeat"];
    assert_eq!(recorded.payload(), flow["payload"]);
    assert_eq!(recorded.request_digest(), flow["request_digest"]);
    assert!(!recorded.is_degraded());

    let unsigned = Heartbeat {
        public_key_b64: String::new(),
        proof_signature: String::new(),
        ..recorded.clone()
    };
    assert_eq!(unsigned.signed_by(&key).unwrap(), recorded);
}

#[test]
fn clocks_are_compared_as_in_python() {
    let folder = tempfile::tempdir().unwrap();
    let key = node_key(folder.path());
    let recorded: ClockAnswer = check("node-clock-probe", ClockAnswer::verify);
    let unsigned = ClockAnswer {
        public_key_b64: String::new(),
        proof_signature: String::new(),
        ..recorded.clone()
    };
    assert_eq!(unsigned.signed_by(&key).unwrap(), recorded);

    let flow = &expected("flow")["clock_probe"];
    let probe: ClockProbe = serde_json::from_value(flow["challenge"].clone()).unwrap();
    let assessment = &flow["assessment"]["value"];
    let received_at = assessment["measured_at"].as_f64().unwrap();
    let clock = recorded.assess(&probe, received_at).unwrap();
    for (found, name) in [
        (clock.offset_ms, "node_minus_control_offset_ms"),
        (clock.uncertainty_ms, "uncertainty_ms"),
        (clock.round_trip_ms, "round_trip_ms"),
    ] {
        assert_eq!(Value::from(found), assessment[name], "{name}");
    }
    // An answer before the question, and one that took longer than the whole exchange.
    assert!(
        recorded
            .assess(&probe, probe.control_sent_at - 1.0)
            .is_err()
    );
    assert!(
        recorded
            .assess(&probe, probe.control_sent_at + 0.001)
            .is_err()
    );
    // Clocks that say nothing, and an answer to another question.
    for odd in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(recorded.assess(&probe, odd).is_err(), "{odd}");
        let probe = ClockProbe {
            control_sent_at: odd,
            ..probe.clone()
        };
        assert!(recorded.assess(&probe, received_at).is_err(), "{odd}");
    }
    let other = ClockProbe {
        probe_id: format!("{}0", probe.probe_id),
        ..probe
    };
    assert!(recorded.assess(&other, received_at).is_err());
}

#[test]
fn a_key_file_is_the_same_in_both_versions() {
    let folder = tempfile::tempdir().unwrap();
    let key = node_key(folder.path());
    let public = parse_json(&fs::read_to_string(golden("keys/public.json")).unwrap()).unwrap();
    assert_eq!(key.public_key_b64(), public["node"]["public_key_b64"]);
    assert_eq!(key.fingerprint(), public["node"]["fingerprint"]);
    let other = public["control_center"]["public_key_b64"].as_str().unwrap();
    assert_eq!(
        fingerprint(other).unwrap(),
        public["control_center"]["fingerprint"]
    );

    let path = folder.path().join("new/node.key.json");
    for _ in 0..2 {
        key.save(&path).unwrap();
        let recorded = fs::read(golden("keys/node.key.json")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), recorded);
    }
    assert_eq!(
        NodeKey::load(&path).unwrap().public_key_b64(),
        key.public_key_b64()
    );

    let other = NodeKey::generate().unwrap();
    assert_ne!(other.public_key_b64(), key.public_key_b64());
    let text = fs::read_to_string(&path).unwrap();
    for (from, to) in [
        ("argus-fleet-node-key-v1", "argus-fleet-node-key-v2"),
        (key.fingerprint().as_str(), other.fingerprint().as_str()),
        ("\"private_key\":\"", "\"private_key\":\"AAAA"),
        ("{", "["),
    ] {
        fs::write(&path, text.replace(from, to)).unwrap();
        let error = NodeKey::load(&path).unwrap_err().to_string();
        let record: Value = serde_json::from_str(&text).unwrap();
        assert!(!error.contains(record["private_key"].as_str().unwrap()));
    }
    let shown = format!("{key:?}");
    assert!(shown.contains(&key.fingerprint()));
    assert!(!text.contains(&shown));
}

#[test]
fn odd_messages_are_refused() {
    let key = NodeKey::generate().unwrap();
    let good: Heartbeat = check("node-heartbeat", Heartbeat::verify);
    type Change = fn(&mut Heartbeat);
    let changes: [(&str, Change); 12] = [
        ("heartbeat id", |it| {
            it.heartbeat_id = "HEARTBEAT-1".to_owned();
        }),
        ("node id", |it| it.node_id = it.node_id.to_uppercase()),
        ("Node boot id", |it| it.boot_id.push('0')),
        ("must differ", |it| {
            it.previous_boot_id = Some(it.boot_id.clone());
        }),
        ("sequence", |it| it.sequence = 0),
        ("agent version", |it| it.agent_version = "x".repeat(129)),
        ("host os", |it| it.host_os = " linux".to_owned()),
        ("provider", |it| it.provider.clear()),
        ("wall time", |it| it.node_time = f64::NAN),
        ("monotonic time", |it| it.monotonic_seconds = -1.0),
        ("max_sessions", |it| it.capacity.active_sessions = 5),
        ("must not come twice", |it| {
            it.degraded_conditions = vec!["disk".to_owned(), "disk".to_owned()];
        }),
    ];
    for (message, change) in changes {
        let mut heartbeat = good.clone();
        change(&mut heartbeat);
        let error = heartbeat.signed_by(&key).unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
    }
    // Nothing that isn't signed gets through.
    let mut more = serde_json::to_value(&good).unwrap();
    more["note"] = "x".into();
    assert!(serde_json::from_value::<Heartbeat>(more).is_err());
    // A signature is for one kind of message and one key.
    let mut other = good.clone();
    other.public_key_b64 = key.public_key_b64();
    assert!(other.verify().is_err());
    other.proof_signature = key.sign(&signed_message("node-enrollment", &other.payload()));
    assert!(other.verify().is_err());
    other.proof_signature = key.sign(&signed_message("node-heartbeat", &other.payload()));
    other.verify().unwrap();
    assert!(!canonical(&other.payload()).is_empty());
}
