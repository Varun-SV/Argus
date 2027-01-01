//! A PC's place in the Fleet of another one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::center::{ControlCenter, folder_of, host_name};
use crate::certificate::Certificate;
use crate::client::Client;
use crate::code::JoinCode;
use crate::error::{FleetError, Trouble};
use crate::feed;
use crate::files::{self, Lease, clean};
use crate::gateway::sha256_text;
use crate::gateway::{AskChallenge, Bootstrap, Enroll, Hello, OpenSession, session_payload};
use crate::identity::{NodeKey, signed_message};
use crate::local::Projects;
use crate::messages::{EnrollmentAcknowledgement, EnrollmentRequest, new_id};
use crate::pc;
use crate::registry::Enrollment;
use crate::runs::Profile;
use crate::store::now;

const MEMBERSHIP: &str = "membership.json";
const KEY: &str = "identity.key";
const STATUS: &str = "status.json";
const RUNNING: &str = "agent.lock";

/// What this PC knows about the Fleet that it joined.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    /// `pending` until the other PC knows that this one has its answer, then `active`.
    pub(crate) state: String,
    pub(crate) enrollment_request_id: String,
    pub(crate) control_center_id: String,
    #[serde(default)]
    pub(crate) control_center_name: String,
    pub(crate) addresses: Vec<String>,
    pub(crate) port: u16,
    /// The Control Center is on this PC too.
    #[serde(default)]
    pub(crate) only_self: bool,
    pub(crate) certificate_sha256: String,
    /// The name of this PC there.
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) node_id: String,
    #[serde(default)]
    pub(crate) joined_at: Option<f64>,
}

/// This PC's place in one Fleet.
#[derive(Debug, Clone)]
pub struct Membership {
    pub(crate) folder: PathBuf,
    pub(crate) record: Record,
}

/// How reporting goes, for people who ask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentStatus {
    /// `connected`, `connecting`, `blocked`, `removed` or `stopped`.
    pub state: String,
    /// Why, if it isn't connected.
    pub detail: String,
    /// Since when, in seconds since 1970.
    pub at: f64,
}

fn digest_from(text: &str) -> Option<[u8; 32]> {
    let mut digest = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (place, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * place..2 * place + 2], 16).ok()?;
    }
    Some(digest)
}

impl Membership {
    /// The Fleet that this PC belongs to, if it does. `root` is the folder of the Fleet.
    #[must_use]
    pub fn load(root: &Path) -> Option<Self> {
        let folder = root.join("node");
        // A damaged file is as good as none. The person can join again.
        let record = files::read_json(&folder.join(MEMBERSHIP)).ok()??;
        folder
            .join(KEY)
            .is_file()
            .then_some(Self { folder, record })
    }

    /// Whether this PC belongs there for good, and not only half.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.record.state == "active"
    }

    /// Whether the other PC is this one.
    #[must_use]
    pub fn is_self(&self) -> bool {
        self.record.only_self
    }

    /// The name of the PC that watches.
    #[must_use]
    pub fn center_name(&self) -> &str {
        let name = &self.record.control_center_name;
        if name.is_empty() {
            "another Argus"
        } else {
            name
        }
    }

    /// What this PC says about itself.
    pub(crate) fn profile(&self, system: String) -> Profile {
        Profile {
            name: self.name().to_owned(),
            os: system,
            argus_version: env!("CARGO_PKG_VERSION").to_owned(),
            shares_details: self.shares_details(),
        }
    }

    /// Whether the other PC sees texts and live pictures of the runs here, or only how far
    /// they are.
    #[must_use]
    pub fn shares_details(&self) -> bool {
        feed::shares_details(&self.folder)
    }

    /// Share texts and live pictures of runs that begin from now on, or none any more. Then
    /// the other PC deletes what it has of them.
    ///
    /// # Errors
    /// The choice can't be saved.
    pub fn share_details(&self, shares: bool) -> Result<(), FleetError> {
        Ok(feed::share_details(&self.folder, shares)?)
    }

    /// The name of this PC there.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.record.name
    }

    /// The identifier of this PC there.
    #[must_use]
    pub fn node_id(&self) -> &str {
        &self.record.node_id
    }

    /// The folders whose tests are reported.
    #[must_use]
    pub fn projects(&self) -> Projects {
        Projects::in_folder(&self.folder)
    }

    /// Whether a program on this PC reports now.
    #[must_use]
    pub fn is_reporting(&self) -> bool {
        Lease::is_taken(&self.folder.join(RUNNING))
    }

    /// Let only this program report. `None` if another one does, and doesn't stop soon.
    pub(crate) fn lease(&self) -> Result<Option<Lease>, FleetError> {
        // One that just lost its Fleet notices within a second or two.
        let wait = Duration::from_secs(4);
        Ok(Lease::take(&self.folder.join(RUNNING), wait)?)
    }

    /// How reporting went last.
    #[must_use]
    pub fn status(&self) -> Option<AgentStatus> {
        files::read_json(&self.folder.join(STATUS)).ok()?
    }

    pub(crate) fn write_status(&self, state: &str, detail: &str) {
        let status = AgentStatus {
            state: state.to_owned(),
            detail: detail.to_owned(),
            at: now(),
        };
        // Only people who ask how it goes need it.
        let _ = files::write_json(&self.folder.join(STATUS), &status);
    }

    pub(crate) fn key(&self) -> Result<NodeKey, FleetError> {
        NodeKey::load(&self.folder.join(KEY)).map_err(|_| {
            FleetError::here("This PC's Fleet identity can't be read. Leave, then join again.")
        })
    }

    pub(crate) fn client(&self) -> Result<Client, FleetError> {
        let digest = digest_from(&self.record.certificate_sha256).ok_or_else(|| {
            FleetError::here("This PC's Fleet membership is damaged. Leave, then join again.")
        })?;
        Client::new(&self.record.addresses, self.record.port, digest)
    }

    pub(crate) fn save(&self) -> Result<(), FleetError> {
        Ok(files::write_json(
            &self.folder.join(MEMBERSHIP),
            &self.record,
        )?)
    }

    fn forget(&self) -> Result<(), FleetError> {
        for name in [MEMBERSHIP, KEY, STATUS] {
            files::remove(&self.folder.join(name))?;
        }
        Ok(feed::forget(&self.folder)?)
    }
}

/// Join the Fleet that a code is for. `name` is how this PC is called there; without one it
/// has its own name. Doing it again is fine, with the same code or a new one.
///
/// # Errors
/// The code can't be used, the other PC doesn't answer or says no, or this PC belongs to
/// another Fleet.
pub async fn join(root: &Path, code: &str, name: &str) -> Result<Membership, FleetError> {
    let code = JoinCode::decode(code)?;
    let folder = root.join("node");
    files::private_folder(&folder)?;
    let certificate_sha256 = sha256_text(&code.certificate);
    let mut known = Membership::load(root);
    if let Some(member) = &known {
        let is_same = member.record.certificate_sha256 == certificate_sha256;
        if member.is_active() && is_same {
            if let Some(member) = reconnect(member, &code).await? {
                return Ok(member);
            }
            // The other PC has removed this one. So it joins as a new one.
            member.forget()?;
            known = None;
        } else if member.is_active() && !member.is_self() {
            return Err(FleetError::here(format!(
                "This PC already reports to {}. Leave that one first.",
                member.center_name()
            )));
        } else if member.is_active() {
            leave(root).await?;
            known = None;
        } else if !is_same {
            member.forget()?;
            known = None;
        }
    }

    let mut client = Client::new(&code.addresses, code.port, code.certificate)?;
    let hello: Hello = client.get("hello").await?;
    let is_new = known.is_none();
    let enrollment_request_id = match known {
        Some(member) => member.record.enrollment_request_id,
        None => new_id("ENROLL")?,
    };
    if is_new {
        NodeKey::generate()?.save(&folder.join(KEY))?;
    }
    // The key and the name of the request are kept before the code is spent. If the answer
    // gets lost, this PC asks again and is still the same one.
    let name = Some(clean(name, 64)).filter(|name| !name.is_empty());
    let name = name.unwrap_or_else(host_name);
    let mut member = Membership {
        folder,
        record: Record {
            state: "pending".to_owned(),
            enrollment_request_id,
            control_center_id: hello.control_center_id,
            control_center_name: clean(&hello.name, 64),
            addresses: client.addresses.clone(),
            port: code.port,
            only_self: is_own(root, &code.certificate),
            certificate_sha256,
            name: if name.is_empty() {
                "Unnamed PC".to_owned()
            } else {
                name
            },
            node_id: String::new(),
            joined_at: None,
        },
    };
    member.save()?;
    match enroll(&mut client, &member, &code).await {
        Ok(node_id) => {
            member.record.node_id = node_id;
            member.record.state = "active".to_owned();
            member.record.joined_at = Some(now());
            member.save()?;
            // So that the other PC has a name for this one before it reports anything. If that
            // doesn't work now, reporting begins with it.
            let _ = introduce(&member).await;
            Ok(member)
        }
        Err(error) => {
            if error.code() == "rejected" {
                member.forget()?;
            }
            Err(explain(error))
        }
    }
}

async fn enroll(
    client: &mut Client,
    member: &Membership,
    code: &JoinCode,
) -> Result<String, FleetError> {
    let (key, record) = (member.key()?, &member.record);
    let (request, center) = (&record.enrollment_request_id, &record.control_center_id);
    let answer: Enrollment = client
        .post(
            "enroll",
            &Enroll {
                request: EnrollmentRequest::new(request, center, &key)?,
                bootstrap: Bootstrap {
                    credential_id: code.credential_id.clone(),
                    secret: code.secret.expose().to_owned(),
                },
            },
        )
        .await?;
    let message = EnrollmentAcknowledgement::new(request, &answer.node_id, center, &key);
    let _: Value = client.post("enroll/acknowledge", &message).await?;
    Ok(answer.node_id)
}

/// Why this PC couldn't join, in words that say what to do.
fn explain(error: FleetError) -> FleetError {
    if error.trouble != Trouble::Refused {
        return error;
    }
    let reason = error.to_string();
    let text = if reason.contains("consumed") {
        "That join code was already used. Make a new one on the other PC.".to_owned()
    } else if reason.contains("expired") {
        "That join code has expired. Make a new one on the other PC.".to_owned()
    } else {
        format!("The other PC refused: {reason}")
    };
    error.saying(text)
}

/// Whether the code leads back to this PC.
fn is_own(root: &Path, certificate: &[u8; 32]) -> bool {
    ControlCenter::exists(root)
        && Certificate::of(&folder_of(root)).is_ok_and(|own| own.digest() == *certificate)
}

/// Find a known Control Center at the addresses of a new code. `None` if it has removed this
/// PC.
async fn reconnect(member: &Membership, code: &JoinCode) -> Result<Option<Membership>, FleetError> {
    let mut member = member.clone();
    member.record.addresses.clone_from(&code.addresses);
    member.record.port = code.port;
    let mut link = Link::new(&member)?;
    match link.open(&member).await {
        Ok(()) => {
            member.record.addresses = link.client.addresses;
            member.save()?;
            Ok(Some(member))
        }
        Err(error) if error.code() == "removed" => Ok(None),
        Err(error) => Err(error),
    }
}

async fn introduce(member: &Membership) -> Result<Value, FleetError> {
    let mut link = Link::new(member)?;
    link.open(member).await?;
    let profile = member.profile(pc::system());
    link.client.post("profile", &profile).await
}

/// Stop reporting and forget this PC's identity. Returns whether the other PC knows.
///
/// # Errors
/// The files can't be removed.
pub async fn leave(root: &Path) -> Result<bool, FleetError> {
    let Some(member) = Membership::load(root) else {
        return Ok(true);
    };
    let told = async {
        let mut link = Link::new(&member)?;
        link.open(&member).await?;
        link.client.post::<Value>("leave", &json!({})).await
    };
    let told = !member.is_active()
        || match told.await {
            Ok(_) => true,
            // It has let go of this PC before.
            Err(error) => error.code() == "removed",
        };
    member.forget()?;
    Ok(told)
}

/// A connection to the Control Center where this PC has signed in.
pub(crate) struct Link {
    pub(crate) client: Client,
    pub(crate) key: NodeKey,
    /// Name of this start of the program.
    pub(crate) boot: String,
    /// The start before this one, as the other side knows it. The first heartbeat must name
    /// it.
    pub(crate) previous_boot: Option<String>,
}

impl Link {
    pub(crate) fn new(member: &Membership) -> Result<Self, FleetError> {
        Ok(Self {
            client: member.client()?,
            key: member.key()?,
            boot: new_id("BOOTID")?,
            previous_boot: None,
        })
    }

    /// Sign in.
    pub(crate) async fn open(&mut self, member: &Membership) -> Result<(), FleetError> {
        #[derive(Deserialize)]
        struct Challenge {
            challenge: String,
        }
        #[derive(Deserialize)]
        struct Opened {
            session_token: String,
            current_boot_id: Option<String>,
        }

        let record = &member.record;
        let damaged =
            || FleetError::here("This PC's Fleet membership is damaged. Leave, then join again.");
        let certificate = digest_from(&record.certificate_sha256).ok_or_else(damaged)?;
        self.client.token = None;
        let ask = AskChallenge {
            node_id: record.node_id.clone(),
        };
        let Challenge { challenge } = self.client.post("session/challenge", &ask).await?;
        let signed = session_payload(
            &record.control_center_id,
            &record.node_id,
            &self.boot,
            &challenge,
            &certificate,
        );
        let proof = OpenSession {
            node_id: record.node_id.clone(),
            boot_id: self.boot.clone(),
            challenge,
            proof_signature: self.key.sign(&signed_message("node-session", &signed)),
        };
        let opened: Opened = self.client.post("session", &proof).await?;
        self.client.token = Some(opened.session_token);
        let current = opened.current_boot_id;
        if current.as_ref() != Some(&self.boot) {
            self.previous_boot = current;
        }
        Ok(())
    }
}
