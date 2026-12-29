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

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_tls(cx, Write::flush))?;
        Pin::new(this.0.get_mut().get_mut()).poll_shutdown(cx)
    }
}

/// Implementation of the `tokio-postgres` TLS stream for `TlsStream`
impl<S: AsyncRead + AsyncWrite + Unpin> tls::TlsStream for TlsStream<S> {
    fn channel_binding(&self) -> ChannelBinding {
        ChannelBinding::none()
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio_postgres::tls::{MakeTlsConnect, TlsConnect};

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
}
