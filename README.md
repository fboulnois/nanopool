# nanopool

A fast and tiny asynchronous database pool for PostgreSQL.

Nanopool is designed to be easy to use, with a simple API and minimal configuration. It builds on the Tokio ecosystem to minimize non-Tokio dependencies and supports only PostgreSQL to keep the implementation small and focused.

The pool uses a Tokio semaphore and a queue of idle connections for fast, concurrent access. Connections are reused without a round trip to the database, and closed connections are automatically replaced. Database operations are handled by `tokio-postgres`, with TLS support provided by `nanopool-tls` through either `native-tls` or `rustls`. Optional features like `uuid` can be enabled as needed.

## Usage

1. Add `nanopool` with a TLS feature to your `Cargo.toml`:

```toml
[dependencies]
nanopool = { version = "2.0", features = [ "rustls-ring" ] }
```

2. Create and use a connection pool:

```rust
use nanopool::{Pool, tls};

// create the pool with TLS support
let tls = tls::configure(tls::TlsMode::Prefer).unwrap();
let pool_size = 4;
let pool = Pool::new("postgresql://postgres:postgres@localhost/postgres", tls, pool_size).await.unwrap();

// or connect without TLS
// let pool = Pool::new("postgresql://postgres:postgres@localhost/postgres", tls::NoTls, pool_size).await.unwrap();

// returns a client that dereferences to a `tokio_postgres::Client`
let client = pool.client().await.unwrap();

// execute a query
let row = client.query_one("SELECT 1 + 2", &[]).await.unwrap();
let sum: i32 = row.get(0);

// the client is automatically returned to the pool when dropped
```

`TlsMode::Prefer` uses TLS when available and allows unencrypted connections otherwise. For production environments, use `TlsMode::VerifyFull` to require TLS and verify the server's identity.

## TLS

TLS is enabled with one of these features:

- `native-tls`: Uses the platform's TLS library, OpenSSL on Linux.
- `rustls-ring`: Uses `rustls` with `ring`, the smaller and faster build.
- `rustls-aws-lc-rs`: Uses `rustls` with `aws-lc-rs`, which supports post-quantum key exchange.

Without a TLS feature, only `tls::NoTls` is available and no TLS library is compiled.

`tls::TlsMode` follows libpq's `sslmode` values:

| Mode | TLS | Server certificate |
|---|---|---|
| `Disable` | never | not checked |
| `Prefer` | if the server supports it | not checked |
| `Require` | required | not checked |
| `VerifyCa` | required | signed by a trusted certificate authority |
| `VerifyFull` | required | signed by a trusted certificate authority and matching the hostname |

The pool enforces the mode: with `Require`, `VerifyCa` or `VerifyFull`, connecting fails rather than falling back to an unencrypted connection, even if the connection string allows one. See `nanopool-tls` for details.

## Optional features

- `uuid`: Enables support for UUIDs so they can be used in and returned from queries. This feature depends on the `uuid` crate. These can then be used from your code with `nanopool::uuid::Uuid`.

## Benchmarks

In the single-task benchmark, `nanopool` handles **more than twice as many checkouts per second as `deadpool-postgres`** and **over 300 times as many as `sqlx`**. See the [benchmarks](https://github.com/fboulnois/nanopool/blob/main/benchmarks/README.md) for the full results and how to run them.

## Development

### Building

To build the library:

```sh
cargo build
```

### Testing

To run unit tests, without and with TLS:

```sh
cargo test
cargo test --features rustls-ring
```

To also run integration tests against a PostgreSQL database:

```sh
docker compose -f tests/docker-compose.test.yml up -d
cargo test --features rustls-ring -- --include-ignored
```
