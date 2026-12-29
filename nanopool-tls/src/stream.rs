use std::{
    io::{self, Read, Write},
    pin::Pin,
    task::{Context, Poll, ready},
};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::tls::{self, ChannelBinding};

use crate::io::SyncStream;

/// A TLS stream to a PostgreSQL server
pub struct TlsStream<S>(native_tls::TlsStream<SyncStream<S>>);

impl<S> TlsStream<S> {
    pub(crate) fn new(stream: native_tls::TlsStream<SyncStream<S>>) -> Self {
        Self(stream)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> TlsStream<S> {
    /// Returns the hash of the server certificate for `tls-server-end-point`
    /// channel binding, if the TLS library can compute it
    fn server_end_point(&self) -> Option<Vec<u8>> {
        self.0.tls_server_end_point().ok().flatten()
    }

    /// Runs a blocking TLS operation, mapping `WouldBlock` to `Pending`
    fn poll_tls<T>(
        &mut self,
        cx: &Context<'_>,
        operation: impl FnOnce(&mut native_tls::TlsStream<SyncStream<S>>) -> io::Result<T>,
    ) -> Poll<io::Result<T>> {
        self.0.get_mut().set_waker(cx);
        match operation(&mut self.0) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Poll::Pending,
            result => Poll::Ready(result),
        }
    }
}

/// Implementation of `AsyncRead` for `TlsStream`
impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for TlsStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let read = ready!(
            self.get_mut()
                .poll_tls(cx, |tls| tls.read(buf.initialize_unfilled()))
        )?;
        buf.advance(read);
        Poll::Ready(Ok(()))
    }
}

/// Implementation of `AsyncWrite` for `TlsStream`
impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for TlsStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.get_mut().poll_tls(cx, |tls| tls.write(buf))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().poll_tls(cx, Write::flush)
    }

    /// Sends a TLS close-notify, then shuts down the inner stream
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_tls(cx, native_tls::TlsStream::shutdown))?;
        Pin::new(this.0.get_mut().get_mut()).poll_shutdown(cx)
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
        let (written, read) =
            tokio::join!(writer.write_all(&data), reader.read_exact(&mut received));
        written.unwrap();
        read.unwrap();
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
        use sha2::{Digest, Sha256};

        // the test certificate is signed with ECDSA and SHA-256, so it is hashed with SHA-256
        let certificate = TestCertificate::localhost();
        let (client, server) = tokio::io::duplex(16 * 1024);
        let server = tokio::spawn(echo_server(server, certificate.server_config()));
        let mut connector = configure(TlsMode::Require).unwrap();
        let handshake =
            MakeTlsConnect::<DuplexStream>::make_tls_connect(&mut connector, "localhost").unwrap();
        let tls = handshake.connect(client).await.unwrap();
        let expected = Sha256::digest(certificate.der()).to_vec();
        assert_eq!(tls.server_end_point(), Some(expected));
        server.abort();
    }
}
