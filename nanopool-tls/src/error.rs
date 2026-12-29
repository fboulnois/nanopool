/// Errors returned when configuring or establishing TLS
#[derive(Debug)]
#[non_exhaustive]
pub enum TlsError {
    /// An invalid TLS mode was specified
    InvalidTlsMode(String),
    /// TLS was requested, but the TLS mode is `Disable`
    TlsDisabled,
    /// The hostname cannot be used to verify a TLS server
    InvalidHostname(String),
    /// No trusted root certificates were found to verify a TLS server
    NoRootCertificates,
    /// An I/O operation failed during the TLS handshake
    Io(std::io::Error),
    /// A native-tls operation failed
    #[cfg(feature = "native-tls")]
    NativeTls(native_tls::Error),
    /// A rustls operation failed
    #[cfg(feature = "_rustls")]
    Rustls(tokio_rustls::rustls::Error),
}

/// Convert `TlsError` to a string
impl std::fmt::Display for TlsError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            TlsError::InvalidTlsMode(mode) => write!(f, "invalid TLS mode: {mode:?}"),
            TlsError::TlsDisabled => f.write_str("TLS was requested, but TLS is disabled"),
            TlsError::InvalidHostname(name) => write!(f, "invalid TLS hostname: {name:?}"),
            TlsError::NoRootCertificates => f.write_str("no trusted root certificates were found"),
            TlsError::Io(err) => std::fmt::Display::fmt(err, f),
            #[cfg(feature = "native-tls")]
            TlsError::NativeTls(err) => std::fmt::Display::fmt(err, f),
            #[cfg(feature = "_rustls")]
            TlsError::Rustls(err) => std::fmt::Display::fmt(err, f),
        }
    }
}

/// Implement `std::error::Error` for `TlsError`
impl std::error::Error for TlsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TlsError::InvalidTlsMode(_)
            | TlsError::TlsDisabled
            | TlsError::InvalidHostname(_)
            | TlsError::NoRootCertificates => None,
            TlsError::Io(err) => Some(err),
            #[cfg(feature = "native-tls")]
            TlsError::NativeTls(err) => Some(err),
            #[cfg(feature = "_rustls")]
            TlsError::Rustls(err) => Some(err),
        }
    }
}

/// Convert `std::io::Error` to `TlsError`
impl From<std::io::Error> for TlsError {
    fn from(err: std::io::Error) -> Self {
        TlsError::Io(err)
    }
}

/// Convert `native_tls::Error` to `TlsError`
#[cfg(feature = "native-tls")]
impl From<native_tls::Error> for TlsError {
    fn from(err: native_tls::Error) -> Self {
        TlsError::NativeTls(err)
    }
}

/// Convert `rustls::Error` to `TlsError`
#[cfg(feature = "_rustls")]
impl From<tokio_rustls::rustls::Error> for TlsError {
    fn from(err: tokio_rustls::rustls::Error) -> Self {
        TlsError::Rustls(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::error::Error;

    #[test]
    fn test_invalid_tls_mode() {
        let error = TlsError::InvalidTlsMode("allow".to_string());
        assert_eq!(error.to_string(), "invalid TLS mode: \"allow\"");
        assert!(error.source().is_none());
    }

    #[test]
    fn test_invalid_tls_mode_empty() {
        let error = TlsError::InvalidTlsMode(String::new());
        assert_eq!(error.to_string(), "invalid TLS mode: \"\"");
    }

    #[test]
    fn test_tls_disabled() {
        let error = TlsError::TlsDisabled;
        assert_eq!(error.to_string(), "TLS was requested, but TLS is disabled");
        assert!(error.source().is_none());
    }
}
