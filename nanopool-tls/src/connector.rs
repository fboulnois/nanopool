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
}
