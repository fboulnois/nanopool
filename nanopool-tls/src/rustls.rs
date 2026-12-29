use std::sync::Arc;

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

/// Returns `None`, as channel binding is not computed for rustls
pub(crate) fn server_end_point<S>(_session: &Session<S>) -> Option<Vec<u8>> {
    None
}
