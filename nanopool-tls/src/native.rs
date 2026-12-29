use std::{
    future::poll_fn,
    io::{self, Read, Write},
    pin::Pin,
    task::{Context, Poll, ready},
};

pub(crate) use native_tls::TlsConnector;
use native_tls::{Certificate, HandshakeError, MidHandshakeTlsStream, TlsStream};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::{error::TlsError, io::SyncStream, mode::TlsMode};

/// Builds a native TLS connector with the certificate checks of the TLS mode
///
/// The connector trusts the system's root certificates, and also `roots`,
/// which are DER-encoded certificates.
pub(crate) fn connector(mode: TlsMode, roots: &[&[u8]]) -> Result<TlsConnector, TlsError> {
    let mut builder = TlsConnector::builder();
    for root in roots {
        builder.add_root_certificate(Certificate::from_der(root)?);
    }
    match mode {
        TlsMode::Disable | TlsMode::Prefer | TlsMode::Require => {
            builder.danger_accept_invalid_certs(true);
            builder.danger_accept_invalid_hostnames(true);
        }
        TlsMode::VerifyCa => {
            builder.danger_accept_invalid_hostnames(true);
        }
        TlsMode::VerifyFull => {}
    }
    Ok(builder.build()?)
}

/// The progress of a TLS handshake
enum HandshakeState<S> {
    Start(SyncStream<S>),
    Resume(MidHandshakeTlsStream<SyncStream<S>>),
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
    let mut state = Some(HandshakeState::Start(SyncStream::new(stream)));
    poll_fn(|cx| {
        let result = match state.take().expect("handshake is polled after completion") {
            HandshakeState::Start(mut stream) => {
                stream.set_waker(cx);
                connector.connect(domain, stream)
            }
            HandshakeState::Resume(mut stream) => {
                stream.get_mut().set_waker(cx);
                stream.handshake()
            }
        };
        match result {
            Ok(stream) => Poll::Ready(Ok(Session(stream))),
            Err(HandshakeError::WouldBlock(stream)) => {
                state = Some(HandshakeState::Resume(stream));
                Poll::Pending
            }
            Err(HandshakeError::Failure(error)) => Poll::Ready(Err(error.into())),
        }
    })
    .await
}

/// A TLS session over an async stream
pub(crate) struct Session<S>(TlsStream<SyncStream<S>>);

impl<S: AsyncRead + AsyncWrite + Unpin> Session<S> {
    /// Runs a blocking TLS operation, mapping `WouldBlock` to `Pending`
    fn poll_tls<T>(
        &mut self,
        cx: &Context<'_>,
        operation: impl FnOnce(&mut TlsStream<SyncStream<S>>) -> io::Result<T>,
    ) -> Poll<io::Result<T>> {
        self.0.get_mut().set_waker(cx);
        match operation(&mut self.0) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Poll::Pending,
            result => Poll::Ready(result),
        }
    }
}

/// Returns the hash of the server certificate for `tls-server-end-point`
/// channel binding, if the TLS library can compute it
pub(crate) fn server_end_point<S>(session: &Session<S>) -> Option<Vec<u8>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    session.0.tls_server_end_point().ok().flatten()
}

/// Implementation of `AsyncRead` for `Session`
impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for Session<S> {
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

/// Implementation of `AsyncWrite` for `Session`
impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Session<S> {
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
        ready!(this.poll_tls(cx, TlsStream::shutdown))?;
        Pin::new(this.0.get_mut().get_mut()).poll_shutdown(cx)
    }
}
