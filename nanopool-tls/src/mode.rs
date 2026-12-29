use crate::error::TlsError;

/// TLS modes, named after libpq's `sslmode` values
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TlsMode {
    /// Connect without TLS
    Disable,
    /// Use TLS if the server supports it, otherwise connect without TLS
    Prefer,
    /// Require TLS without verifying the server certificate
    Require,
    /// Require TLS and a server certificate signed by a trusted CA
    VerifyCa,
    /// Require TLS and a trusted server certificate matching the hostname
    VerifyFull,
}

/// Convert `TlsMode` to its libpq name
impl std::fmt::Display for TlsMode {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let name = match self {
            TlsMode::Disable => "disable",
            TlsMode::Prefer => "prefer",
            TlsMode::Require => "require",
            TlsMode::VerifyCa => "verify-ca",
            TlsMode::VerifyFull => "verify-full",
        };
        f.write_str(name)
    }
}

/// Parse `TlsMode` from its libpq name
impl std::str::FromStr for TlsMode {
    type Err = TlsError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "disable" => Ok(TlsMode::Disable),
            "prefer" => Ok(TlsMode::Prefer),
            "require" => Ok(TlsMode::Require),
            "verify-ca" => Ok(TlsMode::VerifyCa),
            "verify-full" => Ok(TlsMode::VerifyFull),
            _ => Err(TlsError::InvalidTlsMode(s.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [(TlsMode, &str); 5] = [
        (TlsMode::Disable, "disable"),
        (TlsMode::Prefer, "prefer"),
        (TlsMode::Require, "require"),
        (TlsMode::VerifyCa, "verify-ca"),
        (TlsMode::VerifyFull, "verify-full"),
    ];

    #[test]
    fn test_display() {
        for (mode, name) in MODES {
            assert_eq!(mode.to_string(), name);
        }
    }

    #[test]
    fn test_from_str() {
        for (mode, name) in MODES {
            assert_eq!(name.parse::<TlsMode>().unwrap(), mode);
        }
    }

    #[test]
    fn test_from_str_invalid() {
        for name in ["allow", "VERIFY-FULL", " require", ""] {
            let error = name.parse::<TlsMode>().unwrap_err();
            assert!(matches!(error, TlsError::InvalidTlsMode(s) if s == name));
        }
    }
}
