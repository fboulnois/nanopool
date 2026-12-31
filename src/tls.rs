use tokio_postgres::Config;

pub use tokio_postgres::NoTls;

#[cfg(feature = "_tls")]
pub use nanopool_tls::{Connector, TlsError, TlsMode, configure};

/// Prevent fallback to plaintext when the connector requires TLS
#[cfg(feature = "_tls")]
pub(crate) fn apply<T: 'static>(config: &mut Config, tls: &T) {
    if let Some(connector) = (tls as &dyn std::any::Any).downcast_ref::<Connector>() {
        connector.apply(config);
    }
}

/// No-op when built without TLS support
#[cfg(not(feature = "_tls"))]
pub(crate) fn apply<T: 'static>(_config: &mut Config, _tls: &T) {}
