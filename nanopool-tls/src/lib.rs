#![forbid(unsafe_code)]

#[cfg(not(any(
    feature = "native-tls",
    feature = "rustls-ring",
    feature = "rustls-aws-lc-rs"
)))]
compile_error!(
    "nanopool-tls requires a TLS backend: enable the `native-tls`, `rustls-ring`, or `rustls-aws-lc-rs` feature"
);

#[cfg(all(
    feature = "_rustls",
    not(any(feature = "rustls-ring", feature = "rustls-aws-lc-rs"))
))]
compile_error!(
    "the `_rustls` feature is internal: enable `rustls-ring` or `rustls-aws-lc-rs` instead"
);

mod connector;
mod error;
#[cfg(feature = "native-tls")]
mod io;
mod mode;
#[cfg(feature = "native-tls")]
mod native;
#[cfg(feature = "native-tls")]
mod stream;
#[cfg(test)]
mod testing;

/// The TLS library that connections use
#[cfg(feature = "native-tls")]
use native as backend;

#[cfg(feature = "native-tls")]
pub use connector::connect;
pub use connector::{Connector, configure};
pub use error::TlsError;
pub use mode::TlsMode;
#[cfg(feature = "native-tls")]
pub use stream::TlsStream;
