/// Errors returned when configuring TLS
#[derive(Debug)]
#[non_exhaustive]
pub enum TlsError {
    /// An invalid TLS mode was specified
    InvalidTlsMode(String),
}

/// Convert `TlsError` to a string
impl std::fmt::Display for TlsError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            TlsError::InvalidTlsMode(mode) => write!(f, "invalid TLS mode: {mode:?}"),
        }
    }
}

/// Implement `std::error::Error` for `TlsError`
impl std::error::Error for TlsError {}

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
}
