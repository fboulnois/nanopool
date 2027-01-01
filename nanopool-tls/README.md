# nanopool-tls

A TLS connector for `tokio-postgres`, built on `native-tls` or `rustls`.

The crate works with `tokio-postgres` directly and with connection pools like `nanopool` and `deadpool-postgres`. It contains no unsafe code.

By default, `tokio-postgres` uses `sslmode=prefer`, which allows a connection without TLS if the server does not support it. This applies even when the connector is configured to verify the server certificate. To simplify configuration, `nanopool-tls` applies a single TLS mode to both the connection settings and the TLS connector.

## Usage

1. Add `nanopool-tls`, `tokio`, and `tokio-postgres` to your `Cargo.toml`:

```toml
[dependencies]
nanopool-tls = { version = "1.0", features = [ "rustls-ring" ] }
tokio = { version = "1", features = [ "rt" ] }
tokio-postgres = "0.7"
```

2. Configure TLS and connect to PostgreSQL:

```rust
use nanopool_tls::{TlsMode, configure, connect};

// require TLS and verify the server certificate and hostname
let tls = configure(TlsMode::VerifyFull)?;

// connect to PostgreSQL
let config = "host=db.example.com user=postgres".parse()?;
let (client, connection) = connect(&config, tls).await?;
tokio::spawn(connection);

// execute a query
let row = client.query_one("SELECT 1 + 2", &[]).await?;
let sum: i32 = row.get(0);
assert_eq!(sum, 3);
```

`connect` automatically applies the TLS mode to a copy of the connection settings. When using a connection pool, call `apply` before creating the pool:

```rust
use nanopool_tls::{TlsMode, configure};

let tls = configure(TlsMode::VerifyFull)?;
let mut config: tokio_postgres::Config = "host=db.example.com user=postgres".parse()?;
tls.apply(&mut config);
// pass `config` and `tls` to the pool
```

## Features

The crate requires a TLS backend. To use a different backend, replace `rustls-ring` in the example above with another feature from the table. If you enable multiple backends, the first one listed in the table is used.

| Feature | TLS library | Notes |
|---|---|---|
| `native-tls` | Platform-native TLS | Requires OpenSSL development headers on Linux |
| `rustls-ring` | `rustls` with `ring` | No post-quantum key exchange |
| `rustls-aws-lc-rs` | `rustls` with `aws-lc-rs` | Supports post-quantum key exchange |

All three backends support `tls-server-end-point` channel binding when the server certificate's signature algorithm provides a suitable hash.

## TLS modes

| Mode | TLS | Server certificate |
|---|---|---|
| `Disable` | never | not checked |
| `Prefer` | if the server supports it | not checked |
| `Require` | required | not checked |
| `VerifyCa` | required | signed by a trusted certificate authority |
| `VerifyFull` | required | signed by a trusted certificate authority and matching the hostname |

`TlsMode` uses libpq's `sslmode` names when parsing and displaying TLS modes. For example, `"verify-full"` corresponds to `TlsMode::VerifyFull`.

If either the connector or the connection settings require TLS, `apply` sets `sslmode` to `require`. `Disable` only overrides the default `prefer` mode, so the connection fails if you use `Disable` with `sslmode=require`.

## Trusted certificates

`VerifyCa` and `VerifyFull` use the operating system's trusted root certificates by default.

To use your own root certificates with `rustls`, set `SSL_CERT_FILE` to the path of a PEM file containing the certificates. This replaces the default set of trusted roots. With `native-tls`, the configuration depends on your operating system.

## Development

### Testing

To run the tests with each TLS backend:

```sh
cargo test -p nanopool-tls --features native-tls
cargo test -p nanopool-tls --features rustls-ring
cargo test -p nanopool-tls --features rustls-aws-lc-rs
```

The tests run TLS servers in-process and do not need a database.
