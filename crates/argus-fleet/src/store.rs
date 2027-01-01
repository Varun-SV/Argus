//! The database of a Control Center.
//!
//! It has the same tables as in the Python version. More than one program may use it at the
//! same time: one watches while another makes a join code.

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior};

use crate::files;
use crate::refusal::Refusal;
use crate::registry::active;
use crate::runs::Runs;

const REGISTRY_VERSION: &str = "argus-fleet-registry-v1";

const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS fleet_meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS bootstrap_credentials (
        credential_id TEXT PRIMARY KEY,
        control_center_id TEXT NOT NULL,
        secret_digest TEXT NOT NULL,
        expires_at REAL NOT NULL,
        created_at REAL NOT NULL,
        consumed_at REAL,
        consumed_by_enrollment_request_id TEXT
    );
    CREATE TABLE IF NOT EXISTS nodes (
        node_id TEXT PRIMARY KEY,
        control_center_id TEXT NOT NULL,
        public_key_b64 TEXT NOT NULL,
        public_key_fingerprint TEXT NOT NULL UNIQUE,
        state TEXT NOT NULL,
        created_at REAL NOT NULL,
        acknowledged_at REAL,
        revoked_at REAL,
        revocation_reason TEXT
    );
    CREATE TABLE IF NOT EXISTS enrollments (
        enrollment_request_id TEXT PRIMARY KEY,
        control_center_id TEXT NOT NULL,
        node_id TEXT NOT NULL REFERENCES nodes(node_id),
        public_key_fingerprint TEXT NOT NULL,
        state TEXT NOT NULL,
        bootstrap_credential_id TEXT NOT NULL,
        created_at REAL NOT NULL,
        acknowledged_at REAL,
        revoked_at REAL
    );
    CREATE TABLE IF NOT EXISTS fleet_heartbeats (
        heartbeat_id TEXT PRIMARY KEY,
        node_id TEXT NOT NULL REFERENCES nodes(node_id),
        boot_id TEXT NOT NULL,
        sequence INTEGER NOT NULL,
        request_digest TEXT NOT NULL,
        payload_json TEXT NOT NULL,
        received_at REAL NOT NULL,
        health_state TEXT NOT NULL,
        UNIQUE(node_id, boot_id, sequence)
    );
    CREATE TABLE IF NOT EXISTS fleet_heartbeat_heads (
        node_id TEXT NOT NULL REFERENCES nodes(node_id),
        boot_id TEXT NOT NULL,
        last_sequence INTEGER NOT NULL,
        last_heartbeat_id TEXT NOT NULL,
        PRIMARY KEY(node_id, boot_id)
    );
    CREATE TABLE IF NOT EXISTS fleet_node_latest_heartbeat (
        node_id TEXT PRIMARY KEY REFERENCES nodes(node_id),
        heartbeat_id TEXT NOT NULL REFERENCES fleet_heartbeats(heartbeat_id)
    );
    CREATE TABLE IF NOT EXISTS fleet_clock_probes (
        probe_id TEXT PRIMARY KEY,
        node_id TEXT NOT NULL REFERENCES nodes(node_id),
        control_sent_at REAL NOT NULL,
        state TEXT NOT NULL,
        control_received_at REAL,
        response_digest TEXT
    );
    CREATE TABLE IF NOT EXISTS fleet_clock_assessments (
        probe_id TEXT PRIMARY KEY REFERENCES fleet_clock_probes(probe_id),
        node_id TEXT NOT NULL REFERENCES nodes(node_id),
        measured_at REAL NOT NULL,
        boot_id TEXT NOT NULL,
        node_minus_control_offset_ms REAL NOT NULL,
        uncertainty_ms REAL NOT NULL,
        round_trip_ms REAL NOT NULL
    );
    CREATE TABLE IF NOT EXISTS fleet_node_latest_clock (
        node_id TEXT PRIMARY KEY REFERENCES nodes(node_id),
        probe_id TEXT NOT NULL REFERENCES fleet_clock_assessments(probe_id)
    );
    CREATE TABLE IF NOT EXISTS fleet_node_current_boot (
        node_id TEXT PRIMARY KEY REFERENCES nodes(node_id),
        boot_id TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS fleet_node_profiles (
        node_id TEXT PRIMARY KEY REFERENCES nodes(node_id),
        profile_json TEXT NOT NULL,
        updated_at REAL NOT NULL
    );
    CREATE TABLE IF NOT EXISTS fleet_observed_runs (
        run_id TEXT PRIMARY KEY,
        node_id TEXT NOT NULL REFERENCES nodes(node_id),
        origin TEXT NOT NULL,
        name TEXT NOT NULL,
        state TEXT NOT NULL,
        first_seen_at REAL NOT NULL,
        last_event_at REAL NOT NULL,
        ended_at REAL,
        projection_json TEXT NOT NULL,
        details_json TEXT,
        frame_json TEXT
    );
    CREATE INDEX IF NOT EXISTS fleet_observed_runs_by_node
        ON fleet_observed_runs(node_id, first_seen_at);
    CREATE TABLE IF NOT EXISTS fleet_observed_receipts (
        run_id TEXT NOT NULL,
        sequence INTEGER NOT NULL,
        event_id TEXT NOT NULL,
        event_digest TEXT NOT NULL,
        received_at REAL NOT NULL,
        clock_offset_ms REAL,
        clock_uncertainty_ms REAL,
        clock_sample_age_ms REAL,
        PRIMARY KEY(run_id, sequence)
    );
";

/// The clock of this PC, in seconds since 1970.
pub(crate) fn now() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs_f64()
}

/// What a Control Center knows: the PCs that joined, and their runs.
pub(crate) struct Store {
    /// Name of the Control Center.
    pub(crate) center: String,
    inner: Mutex<Inner>,
}

struct Inner {
    database: Connection,
    runs: Runs,
}

impl Store {
    /// Open the database in the folder of a Control Center, or make one.
    ///
    /// # Errors
    /// It can't be opened, belongs to another Control Center, or is from a newer version.
    pub(crate) fn open(folder: &Path, center: &str) -> Result<Self, Refusal> {
        files::private_folder(folder)?;
        let database = Connection::open(folder.join("fleet.db"))?;
        database.busy_timeout(Duration::from_secs(10))?;
        database.pragma_update(None, "foreign_keys", true)?;
        database.pragma_update(None, "journal_mode", "WAL")?;
        database.pragma_update(None, "synchronous", "FULL")?;
        database.execute_batch(TABLES)?;
        for (key, value, problem) in [
            (
                "registry_version",
                REGISTRY_VERSION,
                "unsupported Fleet registry version",
            ),
            (
                "control_center_id",
                center,
                "Fleet registry belongs to a different Control Center",
            ),
        ] {
            database.execute(
                "INSERT INTO fleet_meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO NOTHING",
                [key, value],
            )?;
            let found: String = database.query_row(
                "SELECT value FROM fleet_meta WHERE key = ?1",
                [key],
                |row| row.get(0),
            )?;
            if found != value {
                return Err(Refusal::rejected(problem));
            }
        }
        Ok(Self {
            center: center.to_owned(),
            inner: Mutex::new(Inner {
                database,
                runs: Runs::in_folder(folder)?,
            }),
        })
    }

    /// Do something with the database, all of it or nothing.
    pub(crate) fn with<T>(
        &self,
        work: impl FnOnce(&Transaction<'_>) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        self.with_runs(|database, _| work(database))
    }

    /// As [`Self::with`], with the files of the runs at hand.
    pub(crate) fn with_runs<T>(
        &self,
        work: impl FnOnce(&Transaction<'_>, &mut Runs) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Inner { database, runs } = &mut *inner;
        let database = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = work(&database, runs)?;
        database.commit()?;
        Ok(result)
    }
}

impl Store {
    /// As [`Self::with_runs`], for something that a PC says. It can have been removed since it
    /// began to speak, and then nothing of it may be written any more.
    pub(crate) fn with_runs_of<T>(
        &self,
        id: &str,
        work: impl FnOnce(&Transaction<'_>, &mut Runs) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        self.with_runs(|database, runs| {
            active(database, id)?;
            work(database, runs)
        })
    }
}

/// A Node as the database has it.
pub(crate) struct Node {
    pub(crate) state: String,
    pub(crate) public_key_b64: String,
}

/// Find a Node.
pub(crate) fn node(database: &Connection, id: &str) -> Result<Option<Node>, Refusal> {
    let found = database
        .query_row(
            "SELECT state, public_key_b64 FROM nodes WHERE node_id = ?1",
            [id],
            |row| {
                Ok(Node {
                    state: row.get(0)?,
                    public_key_b64: row.get(1)?,
                })
            },
        )
        .optional()?;
    Ok(found)
}
