use tokio_postgres::{Config, config::SslMode};

use crate::{error::TlsError, mode::TlsMode};

/// A TLS connector for `tokio-postgres` connections
#[derive(Clone, Debug)]
pub struct Connector {
    mode: TlsMode,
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
    Ok(Connector { mode })
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
