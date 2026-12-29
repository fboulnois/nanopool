use std::{future::poll_fn, task::Poll};

use native_tls::{Certificate, HandshakeError, MidHandshakeTlsStream, TlsConnector, TlsStream};
use tokio::io::{AsyncRead, AsyncWrite};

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
) -> Result<TlsStream<SyncStream<S>>, TlsError>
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
            Ok(stream) => Poll::Ready(Ok(stream)),
            Err(HandshakeError::WouldBlock(stream)) => {
                state = Some(HandshakeState::Resume(stream));
                Poll::Pending
            }
            Err(HandshakeError::Failure(error)) => Poll::Ready(Err(error.into())),
        }
    })
    .await
}
