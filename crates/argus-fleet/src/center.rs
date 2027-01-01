//! The PC that watches the others.

use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs as _, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::Duration;

use argus_core::secret::Secret;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::certificate::Certificate;
use crate::code::JoinCode;
use crate::error::FleetError;
use crate::files::{self, Lease, clean};
use crate::messages::{is_id, new_id};
use crate::store::{Store, now};

/// Where other PCs connect, if nobody chose another port.
pub const PORT: u16 = 47610;
/// How long a join code works, in seconds.
const CODE_SECONDS: f64 = 600.0;

const SETTINGS: &str = "settings.json";
const RUNNING: &str = "running.lock";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Settings {
    control_center_id: String,
    name: String,
    port: u16,
    /// What another version has written.
    #[serde(flatten)]
    others: Map<String, Value>,
}

/// What a PC keeps to watch others: its certificate, who has joined, and the copies of their
/// runs.
///
/// More than one program may open it, such as one that watches and one that makes a join
/// code. Only one at a time lets other PCs connect.
pub struct ControlCenter {
    pub(crate) folder: PathBuf,
    settings: Settings,
    pub(crate) certificate: Certificate,
    pub(crate) store: Store,
}

impl std::fmt::Debug for ControlCenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ControlCenter").field(&self.id()).finish()
    }
}

/// Where the files are, below the folder of the Fleet.
pub(crate) fn folder_of(root: &Path) -> PathBuf {
    root.join("control-center")
}

impl ControlCenter {
    /// Open it, or make it for the first time.
    ///
    /// # Errors
    /// Its files can't be used.
    pub fn open(root: &Path) -> Result<Self, FleetError> {
        let folder = folder_of(root);
        files::private_folder(&folder)?;
        let path = folder.join(SETTINGS);
        let settings = files::read_json::<Settings>(&path)?;
        let settings = match settings.filter(|known| is_id(&known.control_center_id, "CC")) {
            Some(settings) => settings,
            None => {
                let name = Some(host_name()).filter(|name| !name.is_empty());
                let new = Settings {
                    control_center_id: new_id("CC")?,
                    name: name.unwrap_or_else(|| "Argus".to_owned()),
                    port: PORT,
                    others: Map::new(),
                };
                files::write_json(&path, &new)?;
                new
            }
        };
        let store = Store::open(&folder, &settings.control_center_id).map_err(|error| {
            let folder = folder.display();
            FleetError::here(format!(
                "The list of PCs can't be opened: {error} ({folder})"
            ))
        })?;
        Ok(Self {
            certificate: Certificate::of(&folder)?,
            settings,
            store,
            folder,
        })
    }

    /// Whether this PC has ever watched others.
    #[must_use]
    pub fn exists(root: &Path) -> bool {
        folder_of(root).join(SETTINGS).is_file()
    }

    /// Whether a program on this PC lets others connect now.
    #[must_use]
    pub fn is_running(root: &Path) -> bool {
        Lease::is_taken(&folder_of(root).join(RUNNING))
    }

    /// Let only this program have other PCs connect. `None` if another one does.
    pub(crate) fn lease(&self) -> Result<Option<Lease>, FleetError> {
        let wait = Duration::from_secs(1);
        Ok(Lease::take(&self.folder.join(RUNNING), wait)?)
    }

    /// Its identifier.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.settings.control_center_id
    }

    /// Its name, as other PCs see it.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.settings.name
    }

    /// The port where other PCs connect.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.settings.port
    }

    pub(crate) fn set_port(&mut self, port: u16) -> Result<(), FleetError> {
        if self.settings.port != port {
            self.settings.port = port;
            files::write_json(&self.folder.join(SETTINGS), &self.settings)?;
        }
        Ok(())
    }

    /// A code with which one more PC can join, and when it stops working, in seconds since
    /// 1970. Without addresses it has those of this PC.
    ///
    /// # Errors
    /// The secret in it can't be kept.
    pub fn new_join_code(&self, addresses: Option<&[String]>) -> Result<(Secret, f64), FleetError> {
        let credential = self.store.new_credential(CODE_SECONDS, now())?;
        let addresses = addresses.map_or_else(
            || {
                let own = own_addresses()
                    .into_iter()
                    .map(|address| address.to_string());
                own.chain([host_name()]).collect()
            },
            <[String]>::to_vec,
        );
        let code = JoinCode {
            addresses: addresses
                .into_iter()
                .filter(|address| !address.is_empty())
                .collect(),
            port: self.port(),
            certificate: self.certificate.digest(),
            credential_id: credential.id,
            secret: credential.secret,
        };
        let code = code
            .encode()
            .ok_or_else(|| FleetError::here("a join code can't be made"))?;
        Ok((code, credential.expires_at))
    }

    /// Take a PC out. It can't report any more, and the copies of its runs go away here. Its
    /// own files stay with it.
    ///
    /// # Errors
    /// There is no such PC, or the files can't be changed.
    pub fn remove(&self, node_id: &str) -> Result<(), FleetError> {
        let reason = "removed by the Control Center owner";
        Ok(self.store.remove_node(node_id, reason, now())?)
    }
}

/// The name of this PC.
pub(crate) fn host_name() -> String {
    #[cfg(unix)]
    let name = rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned();
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    clean(&name, 64)
}

/// Addresses of this PC. The first one is most likely the one that others can reach.
fn own_addresses() -> Vec<Ipv4Addr> {
    // This only picks a way out. Nothing is sent, and nobody has this address.
    let way_out = UdpSocket::bind("0.0.0.0:0").and_then(|socket| {
        socket.connect("192.0.2.1:9")?;
        Ok(socket.local_addr()?.ip())
    });
    let named = (host_name(), 0).to_socket_addrs();
    let named = named.into_iter().flatten().map(|address| address.ip());
    let mut found = Vec::new();
    for address in way_out.into_iter().chain(named) {
        if let IpAddr::V4(address) = address
            && !address.is_loopback()
            && !address.is_link_local()
            && !address.is_unspecified()
            && !found.contains(&address)
        {
            found.push(address);
        }
    }
    found.truncate(6);
    found
}

#[cfg(test)]
mod tests {
    use super::ControlCenter;
    use crate::code::JoinCode;

    #[test]
    fn a_center_stays_the_same() {
        let root = tempfile::tempdir().unwrap();
        assert!(!ControlCenter::exists(root.path()));
        let mut first = ControlCenter::open(root.path()).unwrap();
        assert!(ControlCenter::exists(root.path()) && !ControlCenter::is_running(root.path()));
        first.set_port(50_000).unwrap();
        let lease = first.lease().unwrap();
        assert!(lease.is_some() && ControlCenter::is_running(root.path()));
        let second = ControlCenter::open(root.path()).unwrap();
        assert_eq!((second.id(), second.port()), (first.id(), 50_000));
        assert!(second.lease().unwrap().is_none());

        let (code, _) = second.new_join_code(None).unwrap();
        let code = JoinCode::decode(code.expose()).unwrap();
        assert_eq!(code.port, 50_000);
        assert_eq!(code.certificate, first.certificate.digest());
        let only = ["127.0.0.1".to_owned()];
        let (code, _) = second.new_join_code(Some(&only)).unwrap();
        assert_eq!(JoinCode::decode(code.expose()).unwrap().addresses, only);
    }
}
