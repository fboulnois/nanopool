use std::sync::Arc;

use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};
use tokio::io::{AsyncRead, AsyncWrite};
#[cfg(not(feature = "rustls-ring"))]
use tokio_rustls::rustls::crypto::aws_lc_rs as crypto;
#[cfg(feature = "rustls-ring")]
use tokio_rustls::rustls::crypto::ring as crypto;
use tokio_rustls::rustls::{
    self, CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use x509_cert::{Certificate, der::Decode, spki::ObjectIdentifier};

use crate::{error::TlsError, mode::TlsMode};

/// The rustls client config, shared by every connection of a connector
pub(crate) type TlsConnector = Arc<ClientConfig>;

/// Builds a rustls client config with the certificate checks of the TLS mode
///
/// The verifying modes trust the system's root certificates, and also
/// `roots`, which are DER-encoded certificates.
pub(crate) fn connector(mode: TlsMode, roots: &[&[u8]]) -> Result<TlsConnector, TlsError> {
    // rustls deprecates `ring` because it lacks post-quantum support
    #[allow(deprecated)]
    let provider = Arc::new(crypto::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?;
    let config = match mode {
        TlsMode::Disable | TlsMode::Prefer | TlsMode::Require => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyCert(provider)))
            .with_no_client_auth(),
        TlsMode::VerifyCa => {
            let verifier =
                WebPkiServerVerifier::builder_with_provider(root_store(roots)?, provider)
                    .build()
                    .map_err(|err| rustls::Error::General(err.to_string()))?;
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(IgnoreHostname(verifier)))
                .with_no_client_auth()
        }
        TlsMode::VerifyFull => builder
            .with_root_certificates(root_store(roots)?)
            .with_no_client_auth(),
    };
    Ok(Arc::new(config))
}

/// Loads the system's root certificates, and also `roots`
fn root_store(roots: &[&[u8]]) -> Result<Arc<RootCertStore>, TlsError> {
    let mut store = RootCertStore::empty();
    store.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    for root in roots {
        store.add(CertificateDer::from(*root))?;
    }
    if store.is_empty() {
        return Err(TlsError::NoRootCertificates);
    }
    Ok(Arc::new(store))
}

/// Accepts any server certificate, but still verifies handshake signatures
#[derive(Debug)]
struct AcceptAnyCert(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Verifies that the server certificate is signed by a trusted CA, but not
/// that it matches the hostname
#[derive(Debug)]
struct IgnoreHostname(Arc<WebPkiServerVerifier>);

impl ServerCertVerifier for IgnoreHostname {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        // the certificate chain is verified before the hostname
        let result =
            self.0
                .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now);
        match result {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) => Ok(ServerCertVerified::assertion()),
            result => result,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

/// Performs a TLS handshake over an async stream
pub(crate) async fn handshake<S>(
    connector: &TlsConnector,
    domain: &str,
    stream: S,
) -> Result<Session<S>, TlsError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let name = ServerName::try_from(domain.to_string())
        .map_err(|_| TlsError::InvalidHostname(domain.to_string()))?;
    let session = tokio_rustls::TlsConnector::from(connector.clone())
        .connect(name, stream)
        .await?;
    Ok(session)
}

/// A TLS session over an async stream
pub(crate) type Session<S> = tokio_rustls::client::TlsStream<S>;

/// Returns the hash of the server certificate for `tls-server-end-point`
/// channel binding, if its signature algorithm has a suitable hash
pub(crate) fn server_end_point<S>(session: &Session<S>) -> Option<Vec<u8>> {
    let certificate = session.get_ref().1.peer_certificates()?.first()?;
    tls_server_end_point(certificate)
}

/// The hashes used for `tls-server-end-point` channel binding
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndPointHash {
    Sha224,
    Sha256,
    Sha384,
    Sha512,
}

/// Certificate signature algorithms and their channel binding hash: the hash
/// of the signature, or SHA-256 for MD5 and SHA-1 (RFC 5929, section 4.1)
const END_POINT_HASHES: [(ObjectIdentifier, EndPointHash); 11] = [
    // md5WithRSAEncryption
    (
        ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.4"),
        EndPointHash::Sha256,
    ),
    // sha1WithRSAEncryption
    (
        ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.5"),
        EndPointHash::Sha256,
    ),
    // sha256WithRSAEncryption
    (
        ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.11"),
        EndPointHash::Sha256,
    ),
    // sha384WithRSAEncryption
    (
        ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.12"),
        EndPointHash::Sha384,
    ),
    // sha512WithRSAEncryption
    (
        ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.13"),
        EndPointHash::Sha512,
    ),
    // sha224WithRSAEncryption
    (
        ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.14"),
        EndPointHash::Sha224,
    ),
    // ecdsa-with-SHA1
    (
        ObjectIdentifier::new_unwrap("1.2.840.10045.4.1"),
        EndPointHash::Sha256,
    ),
    // ecdsa-with-SHA224
    (
        ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.1"),
        EndPointHash::Sha224,
    ),
    // ecdsa-with-SHA256
    (
        ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.2"),
        EndPointHash::Sha256,
    ),
    // ecdsa-with-SHA384
    (
        ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.3"),
        EndPointHash::Sha384,
    ),
    // ecdsa-with-SHA512
    (
        ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.4"),
        EndPointHash::Sha512,
    ),
];

impl EndPointHash {
    /// Returns the channel binding hash for a certificate signed with `algorithm`
    fn for_signature(algorithm: &ObjectIdentifier) -> Option<Self> {
        END_POINT_HASHES
            .iter()
            .find(|(oid, _)| oid == algorithm)
            .map(|&(_, hash)| hash)
    }

    fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            EndPointHash::Sha224 => Sha224::digest(data).to_vec(),
            EndPointHash::Sha256 => Sha256::digest(data).to_vec(),
            EndPointHash::Sha384 => Sha384::digest(data).to_vec(),
            EndPointHash::Sha512 => Sha512::digest(data).to_vec(),
        }
    }
}

/// Returns the `tls-server-end-point` hash of a DER-encoded certificate
fn tls_server_end_point(certificate: &[u8]) -> Option<Vec<u8>> {
    let parsed = Certificate::from_der(certificate).ok()?;
    let hash = EndPointHash::for_signature(&parsed.signature_algorithm().oid)?;
    Some(hash.digest(certificate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_end_point_hash() {
        let cases = [
            (
                "md5WithRSAEncryption",
                "1.2.840.113549.1.1.4",
                Some(EndPointHash::Sha256),
            ),
            (
                "sha1WithRSAEncryption",
                "1.2.840.113549.1.1.5",
                Some(EndPointHash::Sha256),
            ),
            (
                "sha256WithRSAEncryption",
                "1.2.840.113549.1.1.11",
                Some(EndPointHash::Sha256),
            ),
            (
                "sha384WithRSAEncryption",
                "1.2.840.113549.1.1.12",
                Some(EndPointHash::Sha384),
            ),
            (
                "sha512WithRSAEncryption",
                "1.2.840.113549.1.1.13",
                Some(EndPointHash::Sha512),
            ),
            (
                "sha224WithRSAEncryption",
                "1.2.840.113549.1.1.14",
                Some(EndPointHash::Sha224),
            ),
            (
                "ecdsa-with-SHA1",
                "1.2.840.10045.4.1",
                Some(EndPointHash::Sha256),
            ),
            (
                "ecdsa-with-SHA224",
                "1.2.840.10045.4.3.1",
                Some(EndPointHash::Sha224),
            ),
            (
                "ecdsa-with-SHA256",
                "1.2.840.10045.4.3.2",
                Some(EndPointHash::Sha256),
            ),
            (
                "ecdsa-with-SHA384",
                "1.2.840.10045.4.3.3",
                Some(EndPointHash::Sha384),
            ),
            (
                "ecdsa-with-SHA512",
                "1.2.840.10045.4.3.4",
                Some(EndPointHash::Sha512),
            ),
            ("Ed25519", "1.3.101.112", None),
            ("Ed448", "1.3.101.113", None),
            ("RSASSA-PSS", "1.2.840.113549.1.1.10", None),
        ];
        for (name, oid, expected) in cases {
            let oid = ObjectIdentifier::new_unwrap(oid);
            assert_eq!(EndPointHash::for_signature(&oid), expected, "{name}");
        }
    }

    #[test]
    fn test_end_point_hash_lengths() {
        let cases = [
            (EndPointHash::Sha224, 28),
            (EndPointHash::Sha256, 32),
            (EndPointHash::Sha384, 48),
            (EndPointHash::Sha512, 64),
        ];
        for (hash, length) in cases {
            assert_eq!(hash.digest(b"certificate").len(), length, "{hash:?}");
        }
    }

    #[test]
    fn test_tls_server_end_point_invalid_certificate() {
        assert_eq!(tls_server_end_point(b"not a certificate"), None);
    }
}
