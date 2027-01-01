//! The certificate of a Control Center.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aws_lc_rs::digest::{SHA256, digest};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs as provider};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, Error, ServerConfig, SignatureScheme,
};

use crate::files;

const CERTIFICATE: &str = "tls-cert.pem";
const KEY: &str = "tls-key.pem";

/// The certificate by which Nodes know their Control Center.
///
/// Nobody else vouches for it. A Node gets its SHA-256 with the join code and talks to no
/// other. It is valid for 20 years: an end would cut off every PC on one day, and protects
/// nothing when the exact bytes are compared.
pub(crate) struct Certificate {
    certificate: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

impl Certificate {
    /// Read the certificate in a folder, or make one.
    pub(crate) fn of(folder: &Path) -> io::Result<Self> {
        let (certificate, key) = (folder.join(CERTIFICATE), folder.join(KEY));
        match (
            files::read(&certificate, 64 * 1024),
            files::read(&key, 64 * 1024),
        ) {
            (Ok(certificate), Ok(key)) => Self::read(&certificate, &key).ok_or_else(|| {
                let message = "the certificate of this Control Center is damaged";
                io::Error::new(io::ErrorKind::InvalidData, message)
            }),
            (Err(error), _) | (_, Err(error)) if error.kind() != io::ErrorKind::NotFound => {
                Err(error)
            }
            _ => {
                let (new_certificate, new_key) = make().map_err(io::Error::other)?;
                files::write(&key, new_key.as_bytes())?;
                files::write(&certificate, new_certificate.as_bytes())?;
                Self::read(new_certificate.as_bytes(), new_key.as_bytes())
                    .ok_or_else(|| io::Error::other("a new certificate can't be read"))
            }
        }
    }

    fn read(certificate: &[u8], key: &[u8]) -> Option<Self> {
        Some(Self {
            certificate: CertificateDer::from_pem_slice(certificate).ok()?,
            key: PrivateKeyDer::from_pem_slice(key).ok()?,
        })
    }

    /// Its SHA-256.
    pub(crate) fn digest(&self) -> [u8; 32] {
        digest_of(&self.certificate)
    }

    /// Settings for a server that shows it.
    pub(crate) fn server(&self) -> Result<ServerConfig, Error> {
        ServerConfig::builder_with_provider(Arc::new(provider::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![self.certificate.clone()], self.key.clone_key())
    }
}

fn digest_of(certificate: &CertificateDer<'_>) -> [u8; 32] {
    let digest = digest(&SHA256, certificate);
    digest.as_ref().try_into().unwrap_or_default()
}

fn make() -> Result<(String, String), rcgen::Error> {
    use rcgen::{CertificateParams, DnType, IsCa, KeyPair, PKCS_ECDSA_P256_SHA256, date_time_ymd};
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let mut parts = CertificateParams::default();
    parts.distinguished_name = rcgen::DistinguishedName::new();
    parts
        .distinguished_name
        .push(DnType::CommonName, "Argus Control Center");
    parts.is_ca = IsCa::ExplicitNoCa;
    let year = jiff::Timestamp::now().strftime("%Y").to_string();
    let year: i32 = year.parse().unwrap_or(2027);
    let day = |years: i32| date_time_ymd(year + years, 1, 1);
    // A clock that is a little behind is no reason to refuse it.
    parts.not_before = day(-1);
    parts.not_after = day(20);
    let certificate = parts.self_signed(&key)?;
    Ok((certificate.pem(), key.serialize_pem()))
}

/// Settings for a client that talks to the owner of one certificate and to nobody else.
/// `saw_other` tells whether somebody else has answered.
pub(crate) fn client(digest: [u8; 32], saw_other: Arc<AtomicBool>) -> Result<ClientConfig, Error> {
    let crypto = Arc::new(provider::default_provider());
    let only = Arc::new(Only {
        digest,
        saw_other,
        crypto: Arc::clone(&crypto),
    });
    Ok(ClientConfig::builder_with_provider(crypto)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(only)
        .with_no_client_auth())
}

/// Accepts one certificate. Who signed it, for which name and until when doesn't matter.
#[derive(Debug)]
struct Only {
    digest: [u8; 32],
    saw_other: Arc<AtomicBool>,
    crypto: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Only {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if digest_of(certificate) == self.digest {
            Ok(ServerCertVerified::assertion())
        } else {
            self.saw_other.store(true, Ordering::Relaxed);
            let wrong = CertificateError::ApplicationVerificationFailure;
            Err(Error::InvalidCertificate(wrong))
        }
    }

    // Anybody can show a certificate. Only its owner can sign with it.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let known = &self.crypto.signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, certificate, signature, known)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let known = &self.crypto.signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, certificate, signature, known)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.crypto
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use rustls::pki_types::ServerName;
    use rustls::{ClientConnection, ServerConnection, StreamOwned};

    use super::{Certificate, client};

    /// Ask a server with the certificate of a folder for a word, as a client that knows a
    /// digest.
    fn ask(folder: &Path, digest: [u8; 32]) -> Result<String, String> {
        let certificate = Certificate::of(folder).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let settings = Arc::new(certificate.server().unwrap());
            let (stream, _) = listener.accept().unwrap();
            let connection = ServerConnection::new(settings).unwrap();
            let mut stream = StreamOwned::new(connection, stream);
            let _ = stream.write_all(b"hello");
            stream.conn.send_close_notify();
            let _ = stream.flush();
        });
        let name = ServerName::try_from("argus.invalid").unwrap();
        let saw_other = Arc::new(AtomicBool::new(false));
        let settings = Arc::new(client(digest, Arc::clone(&saw_other)).unwrap());
        let connection = ClientConnection::new(settings, name).unwrap();
        let mut stream = StreamOwned::new(connection, TcpStream::connect(address).unwrap());
        let mut text = String::new();
        let answer = stream.read_to_string(&mut text);
        drop(stream);
        server.join().unwrap();
        assert_eq!(saw_other.load(Ordering::Relaxed), answer.is_err());
        answer.map(|_| text).map_err(|error| error.to_string())
    }

    #[test]
    fn only_one_certificate_is_accepted() {
        let folders = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let [own, other] = folders.each_ref().map(|folder| {
            let digest = Certificate::of(folder.path()).unwrap().digest();
            // It stays the same.
            assert_eq!(Certificate::of(folder.path()).unwrap().digest(), digest);
            digest
        });
        assert_eq!(ask(folders[0].path(), own).as_deref(), Ok("hello"));
        let refusal = ask(folders[0].path(), other).unwrap_err();
        assert!(
            refusal.contains("ApplicationVerificationFailure"),
            "{refusal}"
        );
    }

    /// Somebody who only has the certificate, which every server shows to all, is not it.
    #[test]
    fn a_certificate_without_its_key_is_no_proof() {
        let folders = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        for folder in &folders {
            Certificate::of(folder.path()).unwrap();
        }
        let digest = Certificate::of(folders[0].path()).unwrap().digest();
        let shown = folders[0].path().join(super::CERTIFICATE);
        std::fs::copy(shown, folders[1].path().join(super::CERTIFICATE)).unwrap();
        let stolen = Certificate::of(folders[1].path()).unwrap();
        assert_eq!(stolen.digest(), digest);
        assert!(stolen.server().is_err());
    }

    #[test]
    fn a_damaged_certificate_is_not_replaced() {
        let folder = tempfile::tempdir().unwrap();
        Certificate::of(folder.path()).unwrap();
        std::fs::write(folder.path().join(super::KEY), "x").unwrap();
        assert!(Certificate::of(folder.path()).is_err());
    }
}
