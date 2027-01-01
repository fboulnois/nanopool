# PostgreSQL pool benchmarks

With one task, Nanopool handled **more than twice as many checkouts per second as Deadpool** and **over 300 times as many as SQLx**. SQLx pings PostgreSQL when returning a connection, while Nanopool and Deadpool check connection state locally.

The [benchmarks](benches/pool.rs) compare checkout and query throughput as concurrency increases from 1 to 64 tasks. Each pool starts with eight open connections. All three use the same Tokio runtime with four worker threads.

## Checkout

Each task repeatedly acquires a client and drops it immediately. The table shows total checkouts per second across all tasks.

| Tasks | Nanopool | Deadpool | SQLx |
|---:|---:|---:|---:|
| 1 | 7.57M | 3.24M | 24.3K |
| 2 | 10.01M | 4.86M | 24.4K |
| 4 | 6.57M | 4.29M | 24.4K |
| 8 | 6.53M | 4.29M | 24.4K |
| 16 | 3.64M | 2.77M | 24.4K |
| 32 | 3.60M | 2.75M | 24.4K |
| 64 | 3.58M | 2.74M | 24.4K |

Deadpool uses its default [Fast recycling mode](https://docs.rs/deadpool-postgres/0.15.0/deadpool_postgres/enum.RecyclingMethod.html#variant.Fast). For SQLx, `test_before_acquire(false)` disables the check at checkout. The [ping on return](https://github.com/launchbadge/sqlx/blob/v0.9.1/sqlx-core/src/pool/connection.rs#L307-L314) still limits how quickly tasks can reuse connections.

## Query

Each task acquires a client, runs `SELECT 1`, collects the result and drops the client. The table shows completed operations per second across all tasks.

| Tasks | Nanopool | Deadpool | SQLx |
|---:|---:|---:|---:|
| 1 | 4.0K | 4.0K | 3.4K |
| 2 | 7.8K | 7.6K | 6.4K |
| 4 | 12.8K | 13.3K | 10.9K |
| 8 | 22.3K | 22.3K | 11.6K |
| 16 | 22.8K | 22.7K | 11.7K |
| 32 | 22.8K | 22.7K | 11.7K |
| 64 | 22.6K | 22.6K | 11.7K |

Nanopool and Deadpool both use `tokio-postgres` and achieve query throughput within 1% of each other from 8 to 64 concurrent tasks. Query throughput levels off at about eight concurrent tasks, corresponding to the pool size.

## Concurrency model

Each task represents an independent consumer of the pool. The benchmarks vary the task count from 1 to 64 to measure how each pool handles increasing demand.

The benchmarks use four Tokio worker threads and eight connections per pool to keep the limits on both CPU parallelism and database concurrency constant.

In a separate test, adding worker threads reduced concurrent checkout throughput for Nanopool and Deadpool but had little effect on query throughput.

## Measurement

All three drivers use PostgreSQL's simple query protocol through `simple_query` or `raw_sql`.

Criterion warms up each case for one second and targets three seconds of measurement. For each sample, the tasks wait at a barrier, then each performs the same number of iterations. Timing starts when the first task begins work and ends when the last finishes.

Use `thrpt` (operations per second) to compare task counts. Criterion reports `time` per iteration, which includes one operation per task.

The example run used 100 samples per case. The 95% confidence intervals were within about 1% of the estimates. Checkout throughput varied by several percent between runs.

| Component | Example run |
|---|---|
| CPU | AMD Ryzen 9 9900X |
| Database | PostgreSQL 19.0 in Docker over localhost TCP |
| Toolchain | Rust 1.101.0, Tokio 1.55.1, Criterion 0.8.2 |
| Pools | Nanopool 2, deadpool-postgres 0.15.0, SQLx 0.9.1 |
| Shared driver | tokio-postgres 0.7.19 for Nanopool and Deadpool |

## Run the benchmarks

The benchmarks use a separate Cargo workspace because SQLx 0.9.1 requires Rust 1.94 or newer. From the repository root, start PostgreSQL and wait for `pg_isready` to report that it accepts connections.

```sh
docker compose -f tests/docker-compose.test.yml up -d
docker compose -f tests/docker-compose.test.yml exec postgres pg_isready -U postgres
```

The suite uses `127.0.0.1:5432` by default. To use another local test instance, set `DATABASE_URL` to a PostgreSQL URL with `sslmode=disable`. All three drivers use plaintext.

```sh
# Run all 42 cases
cargo bench --locked --manifest-path benchmarks/Cargo.toml

# Run the checkout sweep for Nanopool
cargo bench --locked --manifest-path benchmarks/Cargo.toml -- 'checkout/nanopool'

# Run one query case with 32 tasks
cargo bench --locked --manifest-path benchmarks/Cargo.toml -- 'query/nanopool/32'
```

Criterion prints estimates and confidence intervals in the terminal. Open `benchmarks/target/criterion/report/index.html` for the HTML report.

### Compare revisions

Save a baseline before changing the library. After the change, repeat the run on the same machine and PostgreSQL instance.

```sh
cargo bench --locked --manifest-path benchmarks/Cargo.toml -- --save-baseline before
cargo bench --locked --manifest-path benchmarks/Cargo.toml -- --baseline before
```
