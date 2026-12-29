#[cfg(feature = "native-tls")]
use std::{future::Future, pin::Pin};

#[cfg(feature = "native-tls")]
use tokio::io::{AsyncRead, AsyncWrite};
#[cfg(feature = "native-tls")]
use tokio_postgres::{
    Client, Connection, Socket,
    tls::{MakeTlsConnect, TlsConnect},
};
use tokio_postgres::{Config, config::SslMode};

use crate::{error::TlsError, mode::TlsMode};
#[cfg(feature = "native-tls")]
use crate::{native, stream::TlsStream};

/// A TLS connector for `tokio-postgres` connections
#[derive(Clone, Debug)]
pub struct Connector {
    mode: TlsMode,
    #[cfg(feature = "native-tls")]
    native: native_tls::TlsConnector,
}

impl Connector {
    /// Returns the TLS mode of the connector
    #[must_use]
    pub fn mode(&self) -> TlsMode {
        self.mode
    }

    /// Applies the connector's TLS mode to `config`
    ///
    /// Preserves any TLS requirement from the connector or `config`.
    /// `Disable` only overrides the default `prefer` mode.
    pub fn apply<'a>(&self, config: &'a mut Config) -> &'a mut Config {
        let ssl_mode = match (self.mode, config.get_ssl_mode()) {
            (TlsMode::Disable, SslMode::Prefer) => SslMode::Disable,
            (TlsMode::Disable | TlsMode::Prefer, current) => current,
            (TlsMode::Require | TlsMode::VerifyCa | TlsMode::VerifyFull, _) => SslMode::Require,
        };
        config.ssl_mode(ssl_mode)
    }
}

/// Configures a TLS connector for the selected TLS mode
///
/// # Errors
///
/// Returns a `TlsError` if the TLS backend cannot be configured
pub fn configure(mode: TlsMode) -> Result<Connector, TlsError> {
    Ok(Connector {
        mode,
        #[cfg(feature = "native-tls")]
        native: native::connector(mode, &[])?,
    })
}

/// Connects to a PostgreSQL server using the connector's TLS mode
///
/// Applies the TLS mode to a copy of `config`, preserving any TLS
/// requirement from either the connector or `config`.
///
/// # Errors
///
/// Returns a `tokio_postgres::Error` if the connection cannot be established
#[cfg(feature = "native-tls")]
pub async fn connect(
    config: &Config,
    tls: Connector,
) -> Result<(Client, Connection<Socket, TlsStream<Socket>>), tokio_postgres::Error> {
    let mut config = config.clone();
    tls.apply(&mut config);
    config.connect(tls).await
}

/// A TLS handshake with a single host, created by a `Connector`
#[cfg(feature = "native-tls")]
pub struct Handshake {
    mode: TlsMode,
    connector: native_tls::TlsConnector,
    domain: String,
}

/// Implementation of `MakeTlsConnect` for `Connector`
#[cfg(feature = "native-tls")]
impl<S> MakeTlsConnect<S> for Connector
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = TlsStream<S>;
    type TlsConnect = Handshake;
    type Error = TlsError;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Self::TlsConnect, Self::Error> {
        Ok(Handshake {
            mode: self.mode,
            connector: self.native.clone(),
            domain: domain.to_string(),
        })
    }
}

/// Implementation of `TlsConnect` for `Handshake`
#[cfg(feature = "native-tls")]
impl<S> TlsConnect<S> for Handshake
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = TlsStream<S>;
    type Error = TlsError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Stream, Self::Error>> + Send>>;

    /// Performs the TLS handshake, unless the TLS mode is `Disable`
    fn connect(self, stream: S) -> Self::Future {
        Box::pin(async move {
            if self.mode == TlsMode::Disable {
                return Err(TlsError::TlsDisabled);
            }
            let stream = native::handshake(&self.connector, &self.domain, stream).await?;
            Ok(TlsStream::new(stream))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "native-tls")]
    use crate::testing::{TestAuthority, TestCertificate, postgres_server};

    #[test]
    fn test_configure() {
        for mode in [
            TlsMode::Disable,
            TlsMode::Prefer,
            TlsMode::Require,
            TlsMode::VerifyCa,
            TlsMode::VerifyFull,
        ] {
            assert_eq!(configure(mode).unwrap().mode(), mode);
        }
    }

    #[test]
    fn test_apply() {
        let cases = [
            (TlsMode::Disable, SslMode::Disable, SslMode::Disable),
            (TlsMode::Disable, SslMode::Prefer, SslMode::Disable),
            (TlsMode::Disable, SslMode::Require, SslMode::Require),
            (TlsMode::Prefer, SslMode::Disable, SslMode::Disable),
            (TlsMode::Prefer, SslMode::Prefer, SslMode::Prefer),
            (TlsMode::Prefer, SslMode::Require, SslMode::Require),
            (TlsMode::Require, SslMode::Disable, SslMode::Require),
            (TlsMode::Require, SslMode::Prefer, SslMode::Require),
            (TlsMode::Require, SslMode::Require, SslMode::Require),
            (TlsMode::VerifyCa, SslMode::Disable, SslMode::Require),
            (TlsMode::VerifyCa, SslMode::Prefer, SslMode::Require),
            (TlsMode::VerifyCa, SslMode::Require, SslMode::Require),
            (TlsMode::VerifyFull, SslMode::Disable, SslMode::Require),
            (TlsMode::VerifyFull, SslMode::Prefer, SslMode::Require),
            (TlsMode::VerifyFull, SslMode::Require, SslMode::Require),
        ];
        for (mode, current, expected) in cases {
            let mut config = Config::new();
            config.ssl_mode(current);
            configure(mode).unwrap().apply(&mut config);
            assert_eq!(config.get_ssl_mode(), expected, "{mode} with {current:?}");
        }
    }

    #[test]
    fn test_apply_connection_string() {
        let mut config: Config = "host=localhost sslmode=require".parse().unwrap();
        let connector = configure(TlsMode::Prefer).unwrap();
        assert_eq!(
            connector.apply(&mut config).get_ssl_mode(),
            SslMode::Require
        );
    }

    #[cfg(feature = "native-tls")]
    #[tokio::test]
    async fn test_connect_raw_over_tls() {
        let (client, server) = tokio::io::duplex(64);
        let mut connector = configure(TlsMode::Require).unwrap();
        let tls = MakeTlsConnect::<tokio::io::DuplexStream>::make_tls_connect(
            &mut connector,
            "localhost",
        )
        .unwrap();
        let mut config = Config::new();
        connector.apply(config.user("postgres"));
        let server_config = TestCertificate::localhost().server_config();
        let (client, startup) = tokio::join!(
            config.connect_raw(client, tls),
            postgres_server(server, server_config),
        );
        // the stub server closes the connection after the startup message
        assert!(client.is_err());
        // protocol version 3.0 arrived over TLS
        assert_eq!(startup[4..], [0, 3, 0, 0]);
    }

    #[cfg(feature = "native-tls")]
    #[tokio::test]
    async fn test_disable_refuses_tls() {
        use std::error::Error;

        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (client, mut server) = tokio::io::duplex(64);
        let mut connector = configure(TlsMode::Disable).unwrap();
        let tls = MakeTlsConnect::<tokio::io::DuplexStream>::make_tls_connect(
            &mut connector,
            "localhost",
        )
        .unwrap();
        // `Disable` does not override `sslmode=require`
        let mut config: Config = "user=postgres sslmode=require".parse().unwrap();
        connector.apply(&mut config);
        // the server accepts TLS to trigger the connector, then closes the
        // connection to ensure any handshake attempt fails
        let server = async move {
            server.read_exact(&mut [0; 8]).await.unwrap();
            server.write_all(b"S").await.unwrap();
        };
        let (client, ()) = tokio::join!(config.connect_raw(client, tls), server);
        let error = client.err().unwrap();
        let cause = error.source().unwrap().downcast_ref::<TlsError>();
        assert!(matches!(cause, Some(TlsError::TlsDisabled)));
    }

    #[cfg(feature = "native-tls")]
    #[tokio::test]
    async fn test_certificate_checks() {
        use tokio_rustls::TlsAcceptor;

        let authority = TestAuthority::new();
        // whether each certificate is accepted by Prefer, Require, VerifyCa, VerifyFull
        let cases = [
            (
                "self-signed",
                TestCertificate::localhost(),
                [true, true, false, false],
            ),
            (
                "wrong hostname",
                authority.issue("wrong.example"),
                [true, true, true, false],
            ),
            (
                "trusted",
                authority.issue("localhost"),
                [true, true, true, true],
            ),
        ];
        let modes = [
            TlsMode::Prefer,
            TlsMode::Require,
            TlsMode::VerifyCa,
            TlsMode::VerifyFull,
        ];
        for (name, certificate, accepted) in cases {
            for (mode, accepted) in modes.into_iter().zip(accepted) {
                let mut connector = Connector {
                    mode,
                    native: native::connector(mode, &[authority.root()]).unwrap(),
                };
                let tls = MakeTlsConnect::<tokio::io::DuplexStream>::make_tls_connect(
                    &mut connector,
                    "localhost",
                )
                .unwrap();
                // hold the server's unread session tickets using a large buffer
                let (client, server) = tokio::io::duplex(16 * 1024);
                let server = async {
                    let _ = TlsAcceptor::from(certificate.server_config())
                        .accept(server)
                        .await;
                };
                let (client, ()) = tokio::join!(tls.connect(client), server);
                assert_eq!(client.is_ok(), accepted, "{name} certificate with {mode}");
            }
        }
    }

    #[cfg(feature = "native-tls")]
    #[tokio::test]
    async fn test_connect_applies_tls_mode() {
        use std::error::Error;

        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        // the server refuses TLS, then closes the connection
        let server = async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.read_exact(&mut [0; 8]).await.unwrap();
            stream.write_all(b"N").await.unwrap();
        };
        // the config allows a connection without TLS, but the connector requires TLS
        let mut config = Config::new();
        config.host("127.0.0.1").port(port).user("postgres");
        let tls = configure(TlsMode::Require).unwrap();
        let (client, ()) = tokio::join!(connect(&config, tls), server);
        let error = client.err().unwrap();
        let cause = error.source().unwrap().to_string();
        assert_eq!(cause, "server does not support TLS");
    }
}
