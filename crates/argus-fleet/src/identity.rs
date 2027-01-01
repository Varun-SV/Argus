//! Keys and signatures (Ed25519).

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::Path;

use argus_ates::json;
use argus_core::paths;
use argus_core::secret::Secret;
use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::{SecureRandom as _, SystemRandom};
use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};
use serde_json::{Value, json};

const IDENTITY_VERSION: &str = "argus-fleet-node-ed25519-v1";
const KEY_FILE_VERSION: &str = "argus-fleet-node-key-v1";

/// Why a key or a signature can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityError(String);

impl IdentityError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for IdentityError {}

/// Bytes in the text form of the messages. Every value has only one.
pub(crate) fn encode(bytes: &[u8]) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

fn decode(text: &str) -> Result<Vec<u8>, IdentityError> {
    // This engine refuses fill characters and bits that are left over.
    let bytes = BASE64_URL_SAFE_NO_PAD.decode(text).ok();
    bytes
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| IdentityError::new("encoded identity value is not canonical base64url"))
}

fn public_key(text: &str) -> Result<Vec<u8>, IdentityError> {
    decode(text)?
        .try_into()
        .map(|key: [u8; 32]| key.to_vec())
        .map_err(|_| IdentityError::new("Ed25519 public key must contain exactly 32 bytes"))
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    let digest = digest(&SHA256, bytes);
    let digits = digest.as_ref().iter().map(|byte| format!("{byte:02x}"));
    format!("sha256:{}", digits.collect::<String>())
}

/// Random bytes from the system.
pub(crate) fn random<const LENGTH: usize>() -> Result<[u8; LENGTH], IdentityError> {
    let mut bytes = [0; LENGTH];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| IdentityError::new("this computer gives no random numbers"))?;
    Ok(bytes)
}

/// What a person can compare to tell two keys apart.
///
/// # Errors
/// The text is no public key.
pub fn fingerprint(public_key_b64: &str) -> Result<String, IdentityError> {
    public_key(public_key_b64).map(|key| sha256(&key))
}

/// Check that the owner of the key wrote the message.
///
/// # Errors
/// The owner did not, or the key or the signature is damaged.
pub fn verify_signature(
    public_key_b64: &str,
    message: &[u8],
    signature_b64: &str,
) -> Result<(), IdentityError> {
    let (key, signature) = (public_key(public_key_b64)?, decode(signature_b64)?);
    if signature.len() != 64 {
        return Err(IdentityError::new(
            "Ed25519 signature must contain exactly 64 bytes",
        ));
    }
    UnparsedPublicKey::new(&ED25519, key)
        .verify(message, &signature)
        .map_err(|_| IdentityError::new("Node proof-of-possession signature is invalid"))
}

/// The bytes that are signed. The kind is part of them, so a signature for one purpose is of
/// no use for another.
#[must_use]
pub fn signed_message(kind: &str, payload: &Value) -> Vec<u8> {
    json::canonical(&json!({
        "fleet_identity_version": IDENTITY_VERSION,
        "kind": kind,
        "payload": payload,
    }))
}

/// The key of a PC. Its secret half stays here and never appears in debug output.
pub struct NodeKey {
    pair: Ed25519KeyPair,
    seed: Secret,
}

impl fmt::Debug for NodeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("NodeKey").field(&self.fingerprint()).finish()
    }
}

impl NodeKey {
    /// A new key.
    ///
    /// # Errors
    /// The system gives no random numbers.
    pub fn generate() -> Result<Self, IdentityError> {
        Self::from_seed(&random::<32>()?)
    }

    pub(crate) fn from_seed(seed: &[u8]) -> Result<Self, IdentityError> {
        if seed.len() != 32 {
            return Err(IdentityError::new(
                "Ed25519 private key must contain exactly 32 bytes",
            ));
        }
        let pair = Ed25519KeyPair::from_seed_unchecked(seed)
            .map_err(|_| IdentityError::new("Node private key is invalid"))?;
        Ok(Self {
            pair,
            seed: Secret::from(encode(seed)),
        })
    }

    /// The half that everybody may know.
    #[must_use]
    pub fn public_key_b64(&self) -> String {
        encode(self.pair.public_key().as_ref())
    }

    /// See [`fingerprint`].
    #[must_use]
    pub fn fingerprint(&self) -> String {
        sha256(self.pair.public_key().as_ref())
    }

    /// Sign a message.
    #[must_use]
    pub fn sign(&self, message: &[u8]) -> String {
        encode(self.pair.sign(message).as_ref())
    }

    /// Read the key from its file.
    ///
    /// # Errors
    /// The file can't be read, is damaged, or other people on this computer can read it.
    pub fn load(path: &Path) -> Result<Self, IdentityError> {
        let text = read(path).map_err(|error| {
            IdentityError(format!(
                "Node private key file cannot be read safely: {error}"
            ))
        })?;
        let record = json::read(text.expose().as_bytes())
            .ok_or_else(|| IdentityError::new("Node private key file cannot be read safely"))?;
        if record["version"] != KEY_FILE_VERSION {
            return Err(IdentityError::new("unsupported Node private key file"));
        }
        let key = Self::from_seed(&decode(record["private_key"].as_str().unwrap_or_default())?)?;
        if record["public_key_fingerprint"] != key.fingerprint() {
            return Err(IdentityError::new(
                "Node private key file fingerprint does not match",
            ));
        }
        Ok(key)
    }

    /// Write the key to a file that only this user can read.
    ///
    /// # Errors
    /// The file can't be written.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let folder = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // The file is private either way.
            let _ = fs::set_permissions(folder, fs::Permissions::from_mode(0o700));
        }
        let record = json!({
            "version": KEY_FILE_VERSION,
            "private_key": self.seed.expose(),
            "public_key_fingerprint": self.fingerprint(),
        });
        // Only this user can read a temporary file, and it takes the place of an older key at
        // once.
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(&json::canonical(&record))?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

fn read(path: &Path) -> io::Result<Secret> {
    let file = paths::open_own_file(path, OpenOptions::new().read(true))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "other users of this computer can open it",
            ));
        }
    }
    let mut text = String::new();
    file.take(64 * 1024).read_to_string(&mut text)?;
    Ok(Secret::from(text))
}
