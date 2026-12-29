use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        crypto::ring,
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    },
};

/// The `SSLRequest` message that `tokio-postgres` sends before negotiating TLS
const SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 4, 210, 22, 47];

/// A certificate authority that issues test certificates
pub(crate) struct TestAuthority {
    cert: rcgen::Certificate,
    key: rcgen::KeyPair,
}

impl TestAuthority {
    /// Generates a self-signed certificate authority
    pub(crate) fn new() -> Self {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "nanopool-tls test authority");
        let cert = params.self_signed(&key).unwrap();
        Self { cert, key }
    }

    /// Returns the certificate of the authority, to trust as a root
    pub(crate) fn root(&self) -> &CertificateDer<'static> {
        self.cert.der()
    }

    /// Issues a certificate for `name`, signed by the authority
    pub(crate) fn issue(&self, name: &str) -> TestCertificate {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(vec![name.to_string()]).unwrap();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        let cert = params.signed_by(&key, &self.cert, &self.key).unwrap();
        TestCertificate {
            cert: cert.der().clone(),
            key: PrivatePkcs8KeyDer::from(key.serialize_der()),
        }
    }
}

/// A certificate and its private key, presented by a test server
pub(crate) struct TestCertificate {
    cert: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
}

impl TestCertificate {
    /// Generates a self-signed certificate for `localhost`
    pub(crate) fn localhost() -> Self {
        Self::localhost_with(&rcgen::PKCS_ECDSA_P256_SHA256)
    }

    /// Generates a self-signed certificate for `localhost`, signed with `algorithm`
    pub(crate) fn localhost_with(algorithm: &'static rcgen::SignatureAlgorithm) -> Self {
        let key = rcgen::KeyPair::generate_for(algorithm).unwrap();
        let params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        let cert = params.self_signed(&key).unwrap();
        Self {
            cert: cert.der().clone(),
            key: PrivatePkcs8KeyDer::from(key.serialize_der()),
        }
    }

    /// Returns the DER encoding of the certificate
    pub(crate) fn der(&self) -> &CertificateDer<'static> {
        &self.cert
    }

    /// Returns a TLS server config that presents this certificate
    pub(crate) fn server_config(&self) -> Arc<ServerConfig> {
        let key = PrivateKeyDer::Pkcs8(self.key.clone_key());
        #[allow(deprecated)]
        let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![self.cert.clone()], key)
            .unwrap();
        Arc::new(config)
    }
}

/// Serves TLS on `stream` and echoes everything it receives
pub(crate) async fn echo_server<S>(stream: S, config: Arc<ServerConfig>)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let tls = TlsAcceptor::from(config).accept(stream).await.unwrap();
    let (mut reader, mut writer) = tokio::io::split(tls);
    let _ = tokio::io::copy(&mut reader, &mut writer).await;
}

/// Serves TLS on `stream` like a PostgreSQL server and returns the first
/// bytes of the startup message that arrive over TLS
pub(crate) async fn postgres_server(
    mut stream: DuplexStream,
    config: Arc<ServerConfig>,
) -> [u8; 8] {
    let mut request = [0; 8];
    stream.read_exact(&mut request).await.unwrap();
    assert_eq!(request, SSL_REQUEST);
    stream.write_all(b"S").await.unwrap();
    let mut tls = TlsAcceptor::from(config).accept(stream).await.unwrap();
    let mut startup = [0; 8];
    tls.read_exact(&mut startup).await.unwrap();
    startup
}

#[cfg(test)]
mod tests {
    use super::*;

    use tokio_rustls::{
        TlsConnector,
        client::TlsStream,
        rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
    };

    /// Connects a rustls client to `localhost` that trusts only `root`
    async fn connect(
        stream: DuplexStream,
        root: &CertificateDer<'static>,
    ) -> TlsStream<DuplexStream> {
        let mut roots = RootCertStore::empty();
        roots.add(root.clone()).unwrap();
        #[allow(deprecated)]
        let config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from("localhost").unwrap();
        let connector = TlsConnector::from(Arc::new(config));
        connector.connect(name, stream).await.unwrap()
    }

    #[tokio::test]
    async fn test_echo_server() {
        let certificate = TestCertificate::localhost();
        let (client, server) = tokio::io::duplex(64);
        let server = tokio::spawn(echo_server(server, certificate.server_config()));
        let mut tls = connect(client, certificate.der()).await;
        tls.write_all(b"hello").await.unwrap();
        tls.flush().await.unwrap();
        let mut reply = [0; 5];
        tls.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"hello");
        server.abort();
    }

    #[tokio::test]
    async fn test_postgres_server() {
        let certificate = TestCertificate::localhost();
        let (mut client, server) = tokio::io::duplex(64);
        let server = tokio::spawn(postgres_server(server, certificate.server_config()));
        client.write_all(&SSL_REQUEST).await.unwrap();
        let mut answer = [0; 1];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"S");
        let mut tls = connect(client, certificate.der()).await;
        let startup = [0, 0, 0, 8, 0, 3, 0, 0];
        tls.write_all(&startup).await.unwrap();
        tls.flush().await.unwrap();
        // drain the stream so the server can send its session tickets
        let drain = async {
            let _ = tokio::io::copy(&mut tls, &mut tokio::io::sink()).await;
        };
        let (received, ()) = tokio::join!(server, drain);
        assert_eq!(received.unwrap(), startup);
    }

    #[tokio::test]
    async fn test_issued_certificate() {
        let authority = TestAuthority::new();
        let certificate = authority.issue("localhost");
        let (client, server) = tokio::io::duplex(64);
        let server = tokio::spawn(echo_server(server, certificate.server_config()));
        let mut tls = connect(client, authority.root()).await;
        tls.write_all(b"hello").await.unwrap();
        tls.flush().await.unwrap();
        let mut reply = [0; 5];
        tls.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"hello");
        server.abort();
    }
}
