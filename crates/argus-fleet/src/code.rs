//! The code that a new PC needs to join.

use std::fmt;
use std::net::Ipv4Addr;

use argus_core::secret::Secret;
use aws_lc_rs::digest::{SHA256, digest};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};

const START: &str = "argus-";
const VERSION: u8 = 1;

/// Everything that a new PC needs to find the Control Center, to know it again and to join.
///
/// A code is for one PC and for a few minutes. It holds a secret, so it is shown once and
/// never goes into an argument of a command.
#[derive(Debug, Clone)]
pub struct JoinCode {
    /// Where the Control Center may be reached. IPv4 addresses, and at most one name.
    pub addresses: Vec<String>,
    /// Its port.
    pub port: u16,
    /// SHA-256 of its certificate.
    pub certificate: [u8; 32],
    /// Name of the secret: `BOOT-` and 32 digits.
    pub credential_id: String,
    /// The secret.
    pub secret: Secret,
}

/// Why a code can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeError {
    /// It is not a whole code.
    Damaged,
    /// A newer version of Argus made it.
    TooNew,
}

impl fmt::Display for CodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Damaged => {
                "That isn't a complete Argus join code. Copy the whole code, from argus- to the end."
            }
            Self::TooNew => "This join code needs a newer version of Argus on this PC.",
        })
    }
}

impl std::error::Error for CodeError {}

fn checksum(bytes: &[u8]) -> [u8; 4] {
    let digest = digest(&SHA256, bytes);
    let start = digest.as_ref().first_chunk();
    start.copied().unwrap_or_default()
}

impl JoinCode {
    /// Write the code down. `None` if a part has the wrong form.
    #[must_use]
    pub fn encode(&self) -> Option<Secret> {
        let id = self.credential_id.strip_prefix("BOOT-")?;
        let id = u128::from_str_radix(id, 16)
            .ok()
            .filter(|_| id.len() == 32)?;
        let secret = BASE64_URL_SAFE_NO_PAD.decode(self.secret.expose()).ok()?;
        let secret: [u8; 32] = secret.try_into().ok()?;
        let hosts = self
            .addresses
            .iter()
            .filter_map(|text| text.parse::<Ipv4Addr>().ok());
        let hosts: Vec<Ipv4Addr> = hosts.take(6).collect();
        let is_name = |text: &&String| {
            text.parse::<Ipv4Addr>().is_err() && text.is_ascii() && text.len() <= 63
        };
        let name = self
            .addresses
            .iter()
            .find(is_name)
            .map_or("", String::as_str);

        let mut bytes = vec![VERSION];
        bytes.extend(id.to_be_bytes());
        bytes.extend(secret);
        bytes.extend(self.certificate);
        bytes.extend(self.port.to_be_bytes());
        bytes.push(u8::try_from(hosts.len()).ok()?);
        bytes.extend(hosts.iter().flat_map(Ipv4Addr::octets));
        bytes.push(u8::try_from(name.len()).ok()?);
        bytes.extend(name.bytes());
        bytes.extend(checksum(&bytes));
        Some(Secret::from(format!(
            "{START}{}",
            BASE64_URL_SAFE_NO_PAD.encode(bytes)
        )))
    }

    /// Read a code. Spaces and line breaks in it don't matter.
    ///
    /// # Errors
    /// It is not a code that this version can use.
    pub fn decode(text: &str) -> Result<Self, CodeError> {
        let text: String = text.split_whitespace().collect();
        let bytes = text
            .strip_prefix(START)
            .and_then(|text| BASE64_URL_SAFE_NO_PAD.decode(text).ok())
            .ok_or(CodeError::Damaged)?;
        let (bytes, check) = bytes.split_last_chunk().ok_or(CodeError::Damaged)?;
        if checksum(bytes) != *check {
            return Err(CodeError::Damaged);
        }
        match bytes.first() {
            Some(&VERSION) => Self::decode_parts(&bytes[1..]).ok_or(CodeError::Damaged),
            Some(_) => Err(CodeError::TooNew),
            None => Err(CodeError::Damaged),
        }
    }

    fn decode_parts(bytes: &[u8]) -> Option<Self> {
        let (id, rest) = bytes.split_first_chunk::<16>()?;
        let (secret, rest) = rest.split_first_chunk::<32>()?;
        let (certificate, rest) = rest.split_first_chunk::<32>()?;
        let (port, rest) = rest.split_first_chunk::<2>()?;
        let (count, mut rest) = rest.split_first()?;
        let mut addresses = Vec::new();
        for _ in 0..*count {
            let (host, behind) = rest.split_first_chunk::<4>()?;
            addresses.push(Ipv4Addr::from(*host).to_string());
            rest = behind;
        }
        let (length, name) = rest.split_first()?;
        if name.len() != usize::from(*length) || !name.is_ascii() {
            return None;
        }
        if !name.is_empty() {
            addresses.push(String::from_utf8(name.to_vec()).ok()?);
        }
        Some(Self {
            addresses,
            port: u16::from_be_bytes(*port),
            certificate: *certificate,
            credential_id: format!("BOOT-{:032x}", u128::from_be_bytes(*id)),
            secret: Secret::from(BASE64_URL_SAFE_NO_PAD.encode(secret)),
        })
    }
}

#[cfg(test)]
mod tests {
    use argus_core::secret::Secret;
    use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};

    use super::{CodeError, JoinCode, checksum};

    /// Made by the Python model of pull request 45, with values that protect nothing.
    const VECTOR: &str = "argus-AR8fHx8fHx8fHx8fHx8fHx8AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\
                          AKurq6urq6urq6urq6urq6urq6urq6urq6urq6urq6urufoCwKgBFAoAAAQJc3R1ZGlvLXBj\
                          LSafaA";

    fn code() -> JoinCode {
        JoinCode {
            addresses: ["192.168.1.20", "10.0.0.4", "studio-pc"]
                .map(str::to_owned)
                .to_vec(),
            port: 47610,
            certificate: [0xab; 32],
            credential_id: format!("BOOT-{}", "1f".repeat(16)),
            secret: Secret::from("A".repeat(43)),
        }
    }

    #[test]
    fn a_code_is_the_same_as_in_python() {
        assert_eq!(code().encode().unwrap().expose(), VECTOR);
        let spaced = format!(" {}\n {} ", &VECTOR[..40], &VECTOR[40..]);
        for text in [VECTOR, &spaced] {
            let read = JoinCode::decode(text).unwrap();
            assert_eq!(read.addresses, code().addresses);
            assert_eq!((read.port, read.certificate), (47610, [0xab; 32]));
            assert_eq!(read.credential_id, code().credential_id);
            assert_eq!(read.secret.expose(), code().secret.expose());
            // The secret doesn't get into a log.
            assert!(!format!("{read:?}").contains(&"A".repeat(20)));
        }
    }

    #[test]
    fn what_does_not_fit_is_left_out() {
        let mut code = code();
        code.addresses = (1..9).map(|host| format!("10.0.0.{host}")).collect();
        code.addresses.push("ü".to_owned());
        code.addresses.push("x".repeat(64));
        let read = JoinCode::decode(code.encode().unwrap().expose()).unwrap();
        assert_eq!(read.addresses, code.addresses[..6]);
        code.addresses.clear();
        let read = JoinCode::decode(code.encode().unwrap().expose()).unwrap();
        assert!(read.addresses.is_empty());
        code.credential_id = "BOOT-1".to_owned();
        assert!(code.encode().is_none());
    }

    #[test]
    fn a_damaged_code_is_refused() {
        for end in 0..VECTOR.len() {
            assert_eq!(
                JoinCode::decode(&VECTOR[..end]).err(),
                Some(CodeError::Damaged)
            );
        }
        let bytes = BASE64_URL_SAFE_NO_PAD.decode(&VECTOR[6..]).unwrap();
        for index in 0..bytes.len() {
            let mut bytes = bytes.clone();
            bytes[index] ^= 4;
            let text = format!("argus-{}", BASE64_URL_SAFE_NO_PAD.encode(bytes));
            assert_eq!(JoinCode::decode(&text).err(), Some(CodeError::Damaged));
        }
        // Whole, but with parts that don't add up, or made by another version.
        let mut parts = bytes[..bytes.len() - 4].to_vec();
        for (at, value, error) in [(83, 200, CodeError::Damaged), (0, 2, CodeError::TooNew)] {
            parts[at] = value;
            let whole = [&parts[..], &checksum(&parts)].concat();
            let text = format!("argus-{}", BASE64_URL_SAFE_NO_PAD.encode(whole));
            assert_eq!(JoinCode::decode(&text).err(), Some(error));
        }
    }
}
