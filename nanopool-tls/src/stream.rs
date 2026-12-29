use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::tls::{self, ChannelBinding};

use crate::backend::{self, Session};

/// A TLS stream to a PostgreSQL server
pub struct TlsStream<S>(Session<S>);

impl<S> TlsStream<S> {
    pub(crate) fn new(session: Session<S>) -> Self {
        Self(session)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> TlsStream<S> {
    /// Returns the hash of the server certificate for `tls-server-end-point`
    /// channel binding, if the TLS library can compute it
    fn server_end_point(&self) -> Option<Vec<u8>> {
        backend::server_end_point(&self.0)
    }
}

/// Implementation of `AsyncRead` for `TlsStream`
impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for TlsStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_read(cx, buf)
    }
}

/// Implementation of `AsyncWrite` for `TlsStream`
impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for TlsStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().0).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_flush(cx)
    }

    /// Sends a TLS close-notify, then shuts down the inner stream
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_shutdown(cx)
    }
}

/// Implementation of the `tokio-postgres` TLS stream for `TlsStream`
impl<S: AsyncRead + AsyncWrite + Unpin> tls::TlsStream for TlsStream<S> {
    fn channel_binding(&self) -> ChannelBinding {
        match self.server_end_point() {
            Some(hash) => ChannelBinding::tls_server_end_point(hash),
            None => ChannelBinding::none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio_postgres::tls::{MakeTlsConnect, TlsConnect};
    use tokio_rustls::TlsAcceptor;

    use crate::{
        TlsMode, configure,
        testing::{TestCertificate, echo_server},
    };

    #[tokio::test]
    async fn test_round_trip() {
        // force partial reads and writes using a small buffer
        let (client, server) = tokio::io::duplex(64);
        let server_config = TestCertificate::localhost().server_config();
        let server = tokio::spawn(echo_server(server, server_config));
        let mut connector = configure(TlsMode::Require).unwrap();
        let handshake =
            MakeTlsConnect::<DuplexStream>::make_tls_connect(&mut connector, "localhost").unwrap();
        let tls = handshake.connect(client).await.unwrap();
        let data: Vec<u8> = (0..=u8::MAX).cycle().take(1 << 20).collect();
        let mut received = vec![0; data.len()];
        let (mut reader, mut writer) = tokio::io::split(tls);
        // TLS libraries may buffer written data until it is flushed
        let write = async {
            writer.write_all(&data).await?;
            writer.flush().await
        };
        let round_trip = async { tokio::join!(write, reader.read_exact(&mut received)) };
        // fail rather than hang if the round trip stalls
        let (written, read) = tokio::time::timeout(Duration::from_secs(10), round_trip)
            .await
            .expect("round trip timed out");
        written.unwrap();
        read.unwrap();
        assert_eq!(received, data);
        server.abort();
    }

    #[tokio::test]
    async fn test_large_round_trip_over_tcp() {
        use tokio::net::{TcpListener, TcpStream};

        // over TCP, writes can outpace reads and fill the TLS library's buffers
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_config = TestCertificate::localhost().server_config();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            echo_server(stream, server_config).await;
        });
        let client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut connector = configure(TlsMode::Require).unwrap();
        let handshake =
            MakeTlsConnect::<TcpStream>::make_tls_connect(&mut connector, "localhost").unwrap();
        let tls = handshake.connect(client).await.unwrap();
        let data: Vec<u8> = (0..=u8::MAX).cycle().take(16 << 20).collect();
        let mut received = vec![0; data.len()];
        let (mut reader, mut writer) = tokio::io::split(tls);
        // TLS libraries may buffer written data until it is flushed
        let write = async {
            writer.write_all(&data).await?;
            writer.flush().await
        };
        // fail as soon as either side fails, rather than waiting for the other
        let round_trip = async { tokio::try_join!(write, reader.read_exact(&mut received)) };
        // fail rather than hang if the round trip stalls
        tokio::time::timeout(Duration::from_secs(10), round_trip)
            .await
            .expect("round trip timed out")
            .unwrap();
        assert_eq!(received, data);
        server.abort();
    }

    #[tokio::test]
    async fn test_shutdown_sends_close_notify() {
        // hold the server's unread session tickets using a large buffer
        let (client, server) = tokio::io::duplex(16 * 1024);
        let server_config = TestCertificate::localhost().server_config();
        let server = tokio::spawn(async move {
            let mut tls = TlsAcceptor::from(server_config)
                .accept(server)
                .await
                .unwrap();
            let mut received = Vec::new();
            tls.read_to_end(&mut received).await.map(|_| received)
        });
        let mut connector = configure(TlsMode::Require).unwrap();
        let handshake =
            MakeTlsConnect::<DuplexStream>::make_tls_connect(&mut connector, "localhost").unwrap();
        let mut tls = handshake.connect(client).await.unwrap();
        tls.write_all(b"goodbye").await.unwrap();
        tls.shutdown().await.unwrap();
        // rustls only reports a clean end of stream after a TLS close-notify
        assert_eq!(server.await.unwrap().unwrap(), b"goodbye");
    }

    #[tokio::test]
    async fn test_server_end_point() {
        use sha2::{Digest, Sha256, Sha384};

        // certificates are hashed with the hash of their signature algorithm,
        // and Ed25519 signatures have no hash, so they have no channel binding
        let sha256: fn(&[u8]) -> Vec<u8> = |der| Sha256::digest(der).to_vec();
        let sha384: fn(&[u8]) -> Vec<u8> = |der| Sha384::digest(der).to_vec();
        let cases = [
            ("ECDSA P-256", &rcgen::PKCS_ECDSA_P256_SHA256, Some(sha256)),
            ("ECDSA P-384", &rcgen::PKCS_ECDSA_P384_SHA384, Some(sha384)),
            ("Ed25519", &rcgen::PKCS_ED25519, None),
        ];
        for (name, algorithm, hash) in cases {
            let certificate = TestCertificate::localhost_with(algorithm);
            let (client, server) = tokio::io::duplex(16 * 1024);
            let server = tokio::spawn(echo_server(server, certificate.server_config()));
            let mut connector = configure(TlsMode::Require).unwrap();
            let handshake =
                MakeTlsConnect::<DuplexStream>::make_tls_connect(&mut connector, "localhost")
                    .unwrap();
            let tls = handshake.connect(client).await.unwrap();
            let expected = hash.map(|hash| hash(certificate.der()));
            assert_eq!(tls.server_end_point(), expected, "{name} certificate");
            server.abort();
        }
    }
}
