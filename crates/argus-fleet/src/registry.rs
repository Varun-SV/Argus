//! Who belongs to a Control Center, and who is there now.

use argus_core::secret::Secret;
use aws_lc_rs::constant_time::verify_slices_are_equal;
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use crate::identity::{encode, random, sha256};
use crate::messages::{
    Clock, ClockAnswer, ClockProbe, EnrollmentAcknowledgement, EnrollmentRequest, Heartbeat, new_id,
};
use crate::refusal::Refusal;
use crate::store::{Node, Store, node};

/// How many heartbeats and clock probes of a Node are kept.
const KEPT: u32 = 500;
/// Older ones are removed after this many heartbeats.
const CLEAN_EVERY: u64 = 200;

/// A secret that lets one PC join.
pub(crate) struct Credential {
    pub(crate) id: String,
    pub(crate) secret: Secret,
    /// When it stops working, in seconds since 1970.
    pub(crate) expires_at: f64,
}

/// What a PC gets when it joins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Enrollment {
    /// Its name from now on.
    pub node_id: String,
    /// The request that this answers.
    pub enrollment_request_id: String,
    /// Who answers.
    pub control_center_id: String,
    /// `pending_ack` until the PC has said that it got this, then `active`.
    pub state: String,
    /// Fingerprint of its key.
    pub public_key_fingerprint: String,
    /// When it joined, in seconds since 1970.
    pub created_at: f64,
}

/// The newest measurement of a Node's clock.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ClockNow {
    pub(crate) offset_ms: f64,
    pub(crate) uncertainty_ms: f64,
    /// How old the measurement is.
    pub(crate) age_ms: f64,
}

fn digest_of_secret(center: &str, secret: &str) -> String {
    let parts = [
        b"argus-fleet-bootstrap-v1",
        center.as_bytes(),
        secret.as_bytes(),
    ];
    let digest = sha256(&parts.join(&0));
    digest.trim_start_matches("sha256:").to_owned()
}

/// A Node that belongs to the Fleet.
pub(crate) fn active(database: &Connection, id: &str) -> Result<Node, Refusal> {
    let node = node(database, id)?;
    node.filter(|node| node.state == "active")
        .ok_or_else(Refusal::removed)
}

impl Store {
    /// A secret for one more PC.
    pub(crate) fn new_credential(&self, seconds: f64, now: f64) -> Result<Credential, Refusal> {
        let (id, secret) = (new_id("BOOT")?, encode(&random::<32>()?));
        let (expires_at, digest) = (now + seconds, digest_of_secret(&self.center, &secret));
        self.with(|database| {
            // Nobody asks about those any more.
            database.execute(
                "DELETE FROM bootstrap_credentials WHERE consumed_at IS NULL AND expires_at < ?1",
                [now - 86400.0],
            )?;
            database.execute(
                "INSERT INTO bootstrap_credentials(credential_id, control_center_id, \
                 secret_digest, expires_at, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
                params![id, self.center, digest, expires_at, now],
            )?;
            Ok(())
        })?;
        Ok(Credential {
            id,
            secret: Secret::from(secret),
            expires_at,
        })
    }

    /// Let a PC join. The same request again gets the same answer, so an answer that got lost
    /// costs nothing.
    pub(crate) fn enroll(
        &self,
        request: &EnrollmentRequest,
        credential_id: &str,
        secret: &str,
        now: f64,
    ) -> Result<Enrollment, Refusal> {
        request.verify()?;
        if request.control_center_id != self.center {
            return Err(Refusal::rejected(
                "enrollment request targets a different Control Center",
            ));
        }
        self.with(|database| {
            if let Some(known) = enrollment(database, &request.enrollment_request_id)? {
                known.check(&request.public_key_b64)?;
                return Ok(known.answer);
            }
            self.check_credential(database, credential_id, secret, now)?;
            let taken = database
                .query_row(
                    "SELECT 1 FROM nodes WHERE public_key_fingerprint = ?1",
                    [&request.public_key_fingerprint],
                    |_| Ok(()),
                )
                .optional()?;
            if taken.is_some() {
                return Err(Refusal::rejected(
                    "Node public key is already bound to another enrollment identity",
                ));
            }
            let answer = Enrollment {
                node_id: new_id("NODE")?,
                enrollment_request_id: request.enrollment_request_id.clone(),
                control_center_id: self.center.clone(),
                state: "pending_ack".to_owned(),
                public_key_fingerprint: request.public_key_fingerprint.clone(),
                created_at: now,
            };
            database.execute(
                "INSERT INTO nodes(node_id, control_center_id, public_key_b64, \
                 public_key_fingerprint, state, created_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    answer.node_id,
                    self.center,
                    request.public_key_b64,
                    answer.public_key_fingerprint,
                    answer.state,
                    now
                ],
            )?;
            database.execute(
                "INSERT INTO enrollments(enrollment_request_id, control_center_id, node_id, \
                 public_key_fingerprint, state, bootstrap_credential_id, created_at) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    answer.enrollment_request_id,
                    self.center,
                    answer.node_id,
                    answer.public_key_fingerprint,
                    answer.state,
                    credential_id,
                    now
                ],
            )?;
            database.execute(
                "UPDATE bootstrap_credentials SET consumed_at = ?1, \
                 consumed_by_enrollment_request_id = ?2 WHERE credential_id = ?3",
                params![now, answer.enrollment_request_id, credential_id],
            )?;
            Ok(answer)
        })
    }

    fn check_credential(
        &self,
        database: &Connection,
        id: &str,
        secret: &str,
        now: f64,
    ) -> Result<(), Refusal> {
        let found = database
            .query_row(
                "SELECT secret_digest, expires_at, consumed_at IS NOT NULL \
                 FROM bootstrap_credentials WHERE credential_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (digest, expires_at, is_used): (String, f64, bool) =
            found.ok_or_else(|| Refusal::rejected("bootstrap credential is unknown"))?;
        // The secret comes first. Who doesn't have it learns nothing about it.
        let given = digest_of_secret(&self.center, secret);
        if verify_slices_are_equal(given.as_bytes(), digest.as_bytes()).is_err() {
            return Err(Refusal::rejected("bootstrap credential is invalid"));
        }
        // The Node looks for the words "consumed" and "expired".
        if is_used {
            return Err(Refusal::rejected(
                "bootstrap credential has already been consumed",
            ));
        }
        if now > expires_at {
            return Err(Refusal::rejected("bootstrap credential has expired"));
        }
        Ok(())
    }

    /// The PC got its answer. From now on it belongs to this Control Center.
    pub(crate) fn acknowledge(
        &self,
        message: &EnrollmentAcknowledgement,
        now: f64,
    ) -> Result<Enrollment, Refusal> {
        message.verify()?;
        if message.control_center_id != self.center {
            return Err(Refusal::rejected(
                "enrollment acknowledgement audience mismatch",
            ));
        }
        self.with(|database| {
            let known = enrollment(database, &message.enrollment_request_id)?
                .ok_or_else(|| Refusal::rejected("enrollment request is unknown"))?;
            if known.answer.node_id != message.node_id {
                return Err(Refusal::rejected("acknowledgement names a different Node"));
            }
            known.check(&message.public_key_b64)?;
            for table in ["enrollments", "nodes"] {
                database.execute(
                    &format!(
                        "UPDATE {table} SET state = 'active', acknowledged_at = ?1 \
                         WHERE node_id = ?2 AND acknowledged_at IS NULL"
                    ),
                    params![now, message.node_id],
                )?;
            }
            Ok(Enrollment {
                state: "active".to_owned(),
                ..known.answer
            })
        })
    }

    /// The key of a Node, and the start of it that is current.
    pub(crate) fn active_node(&self, id: &str) -> Result<(String, Option<String>), Refusal> {
        self.with_runs(|database, runs| {
            let node = node(database, id)?;
            if node.as_ref().is_some_and(|node| node.state == "revoked") {
                // Another program may have removed it while this one had files of it open.
                runs.forget_node(database, id)?;
                return Ok(None);
            }
            let Some(node) = node.filter(|node| node.state == "active") else {
                return Ok(None);
            };
            Ok(Some((node.public_key_b64, current_boot(database, id)?)))
        })?
        .ok_or_else(Refusal::removed)
    }

    /// Take a PC out. Its identity never works again, and the copies of its runs go away.
    pub(crate) fn remove_node(&self, id: &str, reason: &str, now: f64) -> Result<(), Refusal> {
        self.with_runs(|database, runs| {
            let found = database.execute(
                "UPDATE nodes SET state = 'revoked', revoked_at = ?1, revocation_reason = ?2 \
                 WHERE node_id = ?3",
                params![now, reason, id],
            )?;
            if found == 0 {
                return Err(Refusal::rejected("Node identity is unknown"));
            }
            database.execute(
                "UPDATE enrollments SET state = 'revoked', revoked_at = ?1 WHERE node_id = ?2",
                params![now, id],
            )?;
            runs.forget_node(database, id)
        })
    }

    /// A Node says that it is there.
    pub(crate) fn heartbeat(&self, heartbeat: &Heartbeat, now: f64) -> Result<(), Refusal> {
        heartbeat.verify()?;
        let sequence = i64::try_from(heartbeat.sequence)
            .map_err(|_| Refusal::rejected("heartbeat sequence is too large"))?;
        if heartbeat.control_center_id != self.center {
            return Err(Refusal::rejected(
                "heartbeat targets a different Control Center",
            ));
        }
        let digest = heartbeat.request_digest();
        let payload = serde_json::to_string(&heartbeat.payload()).unwrap_or_default();
        self.with(|database| {
            let node = active(database, &heartbeat.node_id)?;
            if node.public_key_b64 != heartbeat.public_key_b64 {
                return Err(Refusal::rejected(
                    "heartbeat key does not match enrolled Node identity",
                ));
            }
            let known = database
                .query_row(
                    "SELECT request_digest FROM fleet_heartbeats WHERE heartbeat_id = ?1",
                    [&heartbeat.heartbeat_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            match known {
                Some(known) if known == digest => return Ok(()),
                Some(_) => {
                    return Err(Refusal::rejected(
                        "heartbeat id was reused with conflicting immutable content",
                    ));
                }
                None => {}
            }
            expect_next(database, heartbeat, sequence)?;
            let health = if heartbeat.is_degraded() {
                "degraded"
            } else {
                "healthy"
            };
            let (node, boot) = (&heartbeat.node_id, &heartbeat.boot_id);
            database.execute(
                "INSERT INTO fleet_heartbeats VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    heartbeat.heartbeat_id,
                    node,
                    boot,
                    sequence,
                    digest,
                    payload,
                    now,
                    health
                ],
            )?;
            database.execute(
                "INSERT INTO fleet_heartbeat_heads VALUES(?1, ?2, ?3, ?4) \
                 ON CONFLICT(node_id, boot_id) DO UPDATE SET \
                 last_sequence = excluded.last_sequence, \
                 last_heartbeat_id = excluded.last_heartbeat_id",
                params![node, boot, sequence, heartbeat.heartbeat_id],
            )?;
            database.execute(
                "INSERT INTO fleet_node_latest_heartbeat VALUES(?1, ?2) \
                 ON CONFLICT(node_id) DO UPDATE SET heartbeat_id = excluded.heartbeat_id",
                params![node, heartbeat.heartbeat_id],
            )?;
            if heartbeat.sequence.is_multiple_of(CLEAN_EVERY) {
                clean_up(database, node)?;
            }
            Ok(())
        })
    }

    /// Ask a Node for its time.
    pub(crate) fn new_clock_probe(&self, node: &str, now: f64) -> Result<ClockProbe, Refusal> {
        let probe = ClockProbe {
            probe_id: new_id("CLOCKPROBE")?,
            node_id: node.to_owned(),
            control_center_id: self.center.clone(),
            control_sent_at: now,
        };
        self.with(|database| {
            active(database, node)?;
            database.execute(
                "INSERT INTO fleet_clock_probes(probe_id, node_id, control_sent_at, state) \
                 VALUES(?1, ?2, ?3, 'pending')",
                params![probe.probe_id, node, now],
            )?;
            Ok(())
        })?;
        Ok(probe)
    }

    /// The Node's answer.
    pub(crate) fn clock_answer(&self, answer: &ClockAnswer, now: f64) -> Result<Clock, Refusal> {
        answer.verify()?;
        if answer.control_center_id != self.center {
            return Err(Refusal::rejected(
                "clock probe targets a different Control Center",
            ));
        }
        let digest = answer.request_digest();
        self.with(|database| {
            let node = active(database, &answer.node_id)?;
            if node.public_key_b64 != answer.public_key_b64 {
                return Err(Refusal::rejected(
                    "clock probe key does not match enrolled Node identity",
                ));
            }
            let found = database
                .query_row(
                    "SELECT node_id, control_sent_at, control_received_at, response_digest \
                     FROM fleet_clock_probes WHERE probe_id = ?1",
                    [&answer.probe_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let (asked, control_sent_at, received_at, known): (
                String,
                f64,
                Option<f64>,
                Option<String>,
            ) = found.ok_or_else(|| Refusal::rejected("clock probe is unknown"))?;
            if asked != answer.node_id {
                return Err(Refusal::rejected(
                    "clock probe response names a different Node",
                ));
            }
            let probe = ClockProbe {
                probe_id: answer.probe_id.clone(),
                node_id: asked,
                control_center_id: self.center.clone(),
                control_sent_at,
            };
            if let Some(received_at) = received_at {
                if known.as_deref() != Some(&digest) {
                    return Err(Refusal::rejected(
                        "clock probe id was reused with conflicting response",
                    ));
                }
                return Ok(answer.assess(&probe, received_at)?);
            }
            let clock = answer.assess(&probe, now)?;
            keep_clock(database, answer, &digest, clock, now)?;
            Ok(clock)
        })
    }
}

/// The newest measurement of a Node's clock since its last start.
pub(crate) fn clock_of(
    database: &Connection,
    node: &str,
    now: f64,
) -> Result<Option<ClockNow>, Refusal> {
    let found = database
        .query_row(
            "SELECT a.node_minus_control_offset_ms, a.uncertainty_ms, a.measured_at \
             FROM fleet_node_latest_clock l \
             JOIN fleet_clock_assessments a ON a.probe_id = l.probe_id \
             JOIN fleet_node_current_boot b ON b.node_id = l.node_id AND b.boot_id = a.boot_id \
             WHERE l.node_id = ?1",
            [node],
            |row| {
                Ok(ClockNow {
                    offset_ms: row.get(0)?,
                    uncertainty_ms: row.get(1)?,
                    age_ms: ((now - row.get::<_, f64>(2)?) * 1000.0).max(0.0),
                })
            },
        )
        .optional()?;
    Ok(found)
}

struct Known {
    answer: Enrollment,
    public_key_b64: String,
}

impl Known {
    fn check(&self, public_key_b64: &str) -> Result<(), Refusal> {
        if self.public_key_b64 != public_key_b64 {
            return Err(Refusal::rejected(
                "enrollment request id was reused with a different Node key",
            ));
        }
        if self.answer.state == "revoked" {
            return Err(Refusal::rejected("Node identity has been revoked"));
        }
        Ok(())
    }
}

fn enrollment(database: &Connection, request: &str) -> Result<Option<Known>, Refusal> {
    let found = database
        .query_row(
            "SELECT e.node_id, e.enrollment_request_id, e.control_center_id, n.state, \
             e.public_key_fingerprint, e.created_at, n.public_key_b64 \
             FROM enrollments e JOIN nodes n ON n.node_id = e.node_id \
             WHERE e.enrollment_request_id = ?1",
            [request],
            |row| {
                Ok(Known {
                    answer: Enrollment {
                        node_id: row.get(0)?,
                        enrollment_request_id: row.get(1)?,
                        control_center_id: row.get(2)?,
                        state: row.get(3)?,
                        public_key_fingerprint: row.get(4)?,
                        created_at: row.get(5)?,
                    },
                    public_key_b64: row.get(6)?,
                })
            },
        )
        .optional()?;
    Ok(found)
}

fn current_boot(database: &Connection, node: &str) -> Result<Option<String>, Refusal> {
    let found = database
        .query_row(
            "SELECT boot_id FROM fleet_node_current_boot WHERE node_id = ?1",
            [node],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found)
}

/// Heartbeats count up. A new start of a Node becomes the current one only if it names the
/// one before it. So an old message that comes late never brings an old start back.
fn expect_next(database: &Connection, heartbeat: &Heartbeat, sequence: i64) -> Result<(), Refusal> {
    let (node, boot) = (&heartbeat.node_id, &heartbeat.boot_id);
    let last = database
        .query_row(
            "SELECT last_sequence FROM fleet_heartbeat_heads WHERE node_id = ?1 AND boot_id = ?2",
            [node, boot],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    if last.is_some_and(|last| sequence <= last) {
        return Err(Refusal::rejected("stale or replayed heartbeat sequence"));
    }
    let current = current_boot(database, node)?;
    if current.as_ref() == Some(boot) {
        return Ok(());
    }
    if heartbeat.previous_boot_id != current {
        return Err(Refusal::rejected(if current.is_some() {
            "heartbeat does not prove transition from current Node boot"
        } else {
            "initial Node boot cannot claim an unobserved predecessor"
        }));
    }
    if last.is_some() {
        return Err(Refusal::rejected(
            "heartbeat belongs to a retired Node boot",
        ));
    }
    database.execute(
        "INSERT INTO fleet_node_current_boot VALUES(?1, ?2) \
         ON CONFLICT(node_id) DO UPDATE SET boot_id = excluded.boot_id",
        [node, boot],
    )?;
    Ok(())
}

fn keep_clock(
    database: &Connection,
    answer: &ClockAnswer,
    digest: &str,
    clock: Clock,
    now: f64,
) -> Result<(), Refusal> {
    database.execute(
        "UPDATE fleet_clock_probes SET state = 'completed', control_received_at = ?1, \
         response_digest = ?2 WHERE probe_id = ?3",
        params![now, digest, answer.probe_id],
    )?;
    database.execute(
        "INSERT INTO fleet_clock_assessments VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            answer.probe_id,
            answer.node_id,
            now,
            answer.boot_id,
            clock.offset_ms,
            clock.uncertainty_ms,
            clock.round_trip_ms
        ],
    )?;
    // An answer from before the last start says nothing about the clock now.
    if current_boot(database, &answer.node_id)?.is_none_or(|boot| boot == answer.boot_id) {
        database.execute(
            "INSERT INTO fleet_node_latest_clock VALUES(?1, ?2) \
             ON CONFLICT(node_id) DO UPDATE SET probe_id = excluded.probe_id",
            [&answer.node_id, &answer.probe_id],
        )?;
    }
    Ok(())
}

/// Remove old heartbeats and clock probes. Replays stay impossible: a heartbeat still needs
/// the next number, and a probe that is gone is unknown.
fn clean_up(database: &Connection, node: &str) -> Result<(), Refusal> {
    database.execute(
        "DELETE FROM fleet_heartbeats WHERE node_id = ?1 \
         AND rowid NOT IN (SELECT rowid FROM fleet_heartbeats WHERE node_id = ?1 \
             ORDER BY rowid DESC LIMIT ?2) \
         AND heartbeat_id NOT IN (SELECT heartbeat_id FROM fleet_node_latest_heartbeat)",
        params![node, KEPT],
    )?;
    let old = "SELECT probe_id FROM fleet_clock_probes WHERE node_id = ?1 \
               AND rowid NOT IN (SELECT rowid FROM fleet_clock_probes WHERE node_id = ?1 \
                   ORDER BY rowid DESC LIMIT ?2) \
               AND probe_id NOT IN (SELECT probe_id FROM fleet_node_latest_clock)";
    for table in ["fleet_clock_assessments", "fleet_clock_probes"] {
        database.execute(
            &format!("DELETE FROM {table} WHERE probe_id IN ({old})"),
            params![node, KEPT],
        )?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Credential, Enrollment, clock_of};
    use crate::identity::NodeKey;
    use crate::messages::{
        Capacity, ClockAnswer, EnrollmentAcknowledgement, EnrollmentRequest, Heartbeat, SyncStatus,
        new_id,
    };
    use crate::refusal::{Refusal, RefusalKind};
    use crate::store::Store;

    pub(crate) const CENTER: &str = "CC-00000000000000000000000000000000";
    pub(crate) const NOW: f64 = 1_800_000_000.0;

    pub(crate) fn store() -> (tempfile::TempDir, Store) {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path(), CENTER).unwrap();
        (folder, store)
    }

    fn join(
        store: &Store,
        request: &EnrollmentRequest,
        credential: &Credential,
        now: f64,
    ) -> Result<Enrollment, Refusal> {
        store.enroll(request, &credential.id, credential.secret.expose(), now)
    }

    fn request(key: &NodeKey, center: &str) -> EnrollmentRequest {
        EnrollmentRequest::new(&new_id("ENROLL").unwrap(), center, key).unwrap()
    }

    /// A PC that has joined.
    pub(crate) fn node(store: &Store, center: &str) -> (NodeKey, String) {
        let key = NodeKey::generate().unwrap();
        let credential = store.new_credential(600.0, NOW).unwrap();
        let request = request(&key, center);
        let answer = join(store, &request, &credential, NOW).unwrap();
        let id = answer.node_id;
        let message =
            EnrollmentAcknowledgement::new(&request.enrollment_request_id, &id, center, &key);
        let answer = store.acknowledge(&message, NOW).unwrap();
        assert_eq!(answer.state, "active");
        (key, id)
    }

    fn message<T>(result: Result<T, Refusal>) -> String {
        result
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    }

    #[test]
    fn a_secret_lets_one_pc_join() {
        let (_folder, store) = store();
        let credential = store.new_credential(600.0, NOW).unwrap();
        let key = NodeKey::generate().unwrap();
        let first = request(&key, CENTER);
        let answer = join(&store, &first, &credential, NOW + 600.0).unwrap();
        assert_eq!(answer.state, "pending_ack");
        // The answer got lost, and the PC asks again, even much later.
        let again = join(&store, &first, &credential, NOW + 9000.0).unwrap();
        assert_eq!(again, answer);
        // It doesn't belong here before it has said that it knows.
        let error = store.active_node(&answer.node_id).unwrap_err();
        assert_eq!(error.kind, RefusalKind::Removed);

        let other = request(&NodeKey::generate().unwrap(), CENTER);
        let error = message(join(&store, &other, &credential, NOW));
        assert!(error.contains("consumed"), "{error}");
        // The same key with a new request would be a second PC.
        let second = store.new_credential(600.0, NOW).unwrap();
        let error = message(join(&store, &request(&key, CENTER), &second, NOW));
        assert!(error.contains("already bound"), "{error}");
        // The same request with another key is somebody else.
        let mut stolen = request(&NodeKey::generate().unwrap(), CENTER);
        stolen.enrollment_request_id = first.enrollment_request_id;
        assert!(join(&store, &stolen, &second, NOW).is_err());
    }

    #[test]
    fn a_wrong_or_old_secret_lets_nobody_join() {
        let (_folder, store) = store();
        let request = request(&NodeKey::generate().unwrap(), CENTER);
        let credential = store.new_credential(600.0, NOW).unwrap();
        let error = message(join(&store, &request, &credential, NOW + 600.5));
        assert!(error.contains("expired"), "{error}");
        let wrong = Credential {
            secret: "x".repeat(43).into(),
            ..store.new_credential(600.0, NOW).unwrap()
        };
        // Nobody finds out from the answer whether a secret was used or is too old.
        for now in [NOW, NOW + 601.0] {
            let error = message(join(&store, &request, &wrong, now));
            assert!(error.contains("is invalid"), "{error}");
        }
        let unknown = Credential {
            id: new_id("BOOT").unwrap(),
            ..credential
        };
        assert!(message(join(&store, &request, &unknown, NOW)).contains("unknown"));
    }

    #[test]
    fn a_removed_pc_stays_out() {
        let (folder, store) = store();
        let (key, id) = node(&store, CENTER);
        assert_eq!(
            store.active_node(&id).unwrap(),
            (key.public_key_b64(), None)
        );
        // Another program removes it.
        let other = Store::open(folder.path(), CENTER).unwrap();
        other.remove_node(&id, "a test", NOW).unwrap();
        for result in [
            store.active_node(&id).err(),
            store
                .heartbeat(&heartbeat(&key, &id, 'a', 1, None), NOW)
                .err(),
            store.new_clock_probe(&id, NOW).err(),
        ] {
            assert_eq!(result.map(|error| error.kind), Some(RefusalKind::Removed));
        }
        assert!(store.remove_node("NODE-1", "a test", NOW).is_err());
    }

    #[test]
    fn a_database_belongs_to_one_center() {
        let (folder, store) = store();
        let other = "CC-11111111111111111111111111111111";
        assert!(message(Store::open(folder.path(), other)).contains("different"));
        store
            .with(|database| {
                let newer = "UPDATE fleet_meta SET value = 'v2' WHERE key = 'registry_version'";
                Ok(database.execute(newer, [])?)
            })
            .unwrap();
        assert!(message(Store::open(folder.path(), CENTER)).contains("unsupported"));
    }

    fn boot(letter: char) -> String {
        format!("BOOTID-{}", letter.to_string().repeat(32))
    }

    pub(crate) fn heartbeat(
        key: &NodeKey,
        node: &str,
        start: char,
        sequence: u64,
        previous: Option<char>,
    ) -> Heartbeat {
        let heartbeat = Heartbeat {
            heartbeat_id: new_id("HEARTBEAT").unwrap(),
            node_id: node.to_owned(),
            boot_id: boot(start),
            sequence,
            control_center_id: CENTER.to_owned(),
            agent_version: "1.0".to_owned(),
            host_os: "linux".to_owned(),
            provider: "local".to_owned(),
            capacity: Capacity {
                max_sessions: 1,
                active_sessions: 0,
                memory_mb: 8,
                available_memory_mb: 4,
                disk_free_mb: 2,
            },
            images: Vec::new(),
            active_session_ids: Vec::new(),
            degraded_conditions: Vec::new(),
            sync_status: SyncStatus::Unknown,
            node_time: NOW,
            monotonic_seconds: 1.0,
            public_key_b64: String::new(),
            proof_signature: String::new(),
            previous_boot_id: previous.map(boot),
        };
        heartbeat.signed_by(key).unwrap()
    }

    #[test]
    fn heartbeats_go_forward_only() {
        let (_folder, store) = store();
        let (key, id) = node(&store, CENTER);
        let beat = |start, sequence, previous| {
            store.heartbeat(&heartbeat(&key, &id, start, sequence, previous), NOW)
        };
        assert!(message(beat('a', 1, Some('b'))).contains("unobserved"));
        let first = heartbeat(&key, &id, 'a', 1, None);
        store.heartbeat(&first, NOW).unwrap();
        // Sent twice, because the answer got lost.
        store.heartbeat(&first, NOW).unwrap();
        assert!(message(beat('a', 1, None)).contains("stale"));
        beat('a', 7, None).unwrap();
        // A restart must name the start before it.
        assert!(message(beat('b', 1, None)).contains("does not prove"));
        beat('b', 1, Some('a')).unwrap();
        assert!(message(beat('a', 8, None)).contains("does not prove"));
        assert!(message(beat('a', 8, Some('b'))).contains("retired"));
        // Not with the key of somebody else.
        let (other, _) = node(&store, CENTER);
        let error = store.heartbeat(&heartbeat(&other, &id, 'b', 2, None), NOW);
        assert!(message(error).contains("key does not match"));
        // Nor with other content under the same name.
        let mut changed = heartbeat(&key, &id, 'b', 2, None);
        changed.heartbeat_id = first.heartbeat_id;
        let changed = changed.signed_by(&key).unwrap();
        assert!(message(store.heartbeat(&changed, NOW)).contains("reused"));
    }

    #[test]
    fn old_heartbeats_go_away() {
        let (_folder, store) = store();
        let (key, id) = node(&store, CENTER);
        for sequence in 1..=800 {
            store
                .heartbeat(&heartbeat(&key, &id, 'a', sequence, None), NOW)
                .unwrap();
        }
        let left: i64 = store
            .with(|database| {
                let count = "SELECT count(*) FROM fleet_heartbeats";
                Ok(database.query_row(count, [], |row| row.get(0))?)
            })
            .unwrap();
        assert_eq!(left, 500);
        let error = store.heartbeat(&heartbeat(&key, &id, 'a', 3, None), NOW);
        assert!(message(error).contains("stale"));
    }

    #[test]
    fn a_clock_is_measured() {
        let (_folder, store) = store();
        let (key, id) = node(&store, CENTER);
        store
            .heartbeat(&heartbeat(&key, &id, 'a', 1, None), NOW)
            .unwrap();
        let clock = |now| store.with(|database| clock_of(database, &id, now)).unwrap();
        assert!(clock(NOW).is_none());
        let probe = store.new_clock_probe(&id, NOW).unwrap();
        let answer = |start, received: f64| {
            let answer = ClockAnswer {
                probe_id: probe.probe_id.clone(),
                node_id: id.clone(),
                control_center_id: CENTER.to_owned(),
                boot_id: boot(start),
                node_received_at: received,
                node_sent_at: received,
                node_monotonic_seconds: 1.0,
                public_key_b64: String::new(),
                proof_signature: String::new(),
            };
            answer.signed_by(&key).unwrap()
        };
        // The PC is 10 s ahead, and the message took 0.5 s each way.
        let good = answer('a', NOW + 10.5);
        for now in [NOW + 1.0, NOW + 5.0] {
            // The second one is a repetition, and the first time stands.
            let clock = store.clock_answer(&good, now).unwrap();
            assert!((clock.offset_ms - 10_000.0).abs() < 0.01, "{clock:?}");
            assert!((clock.uncertainty_ms - 500.0).abs() < 0.01, "{clock:?}");
        }
        let error = store.clock_answer(&answer('a', NOW + 11.0), NOW + 1.0);
        assert!(message(error).contains("conflicting"));
        let measured = clock(NOW + 3.0).unwrap();
        assert!((measured.age_ms - 2000.0).abs() < 0.01);
        // After a restart the clock may be another one.
        store
            .heartbeat(&heartbeat(&key, &id, 'b', 1, Some('a')), NOW)
            .unwrap();
        assert!(clock(NOW).is_none());
    }
}
