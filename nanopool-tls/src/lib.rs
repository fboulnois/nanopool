#![forbid(unsafe_code)]
#![cfg_attr(not(doctest), doc = include_str!("../README.md"))]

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
#[cfg(all(feature = "_rustls", not(feature = "native-tls")))]
mod rustls;
mod stream;
#[cfg(test)]
mod testing;

// the TLS library that connections use: native-tls if enabled, otherwise rustls
#[cfg(feature = "native-tls")]
use crate::native as backend;
#[cfg(all(feature = "_rustls", not(feature = "native-tls")))]
use crate::rustls as backend;

pub use connector::{Connector, configure, connect};
pub use error::TlsError;
pub use mode::TlsMode;
pub use stream::TlsStream;
