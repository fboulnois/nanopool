use std::{
    hint::black_box,
    sync::Arc,
    time::{Duration, Instant},
};

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use deadpool_postgres::{Manager, Pool as Deadpool};
use nanopool::{pool::Pool, tls::NoTls};
use sqlx::postgres::PgPoolOptions;
use tokio::{runtime::Builder, sync::Barrier, task::JoinSet};

const SIZE: usize = 8;
const TASKS: &[usize] = &[1, 2, 4, 8, 16, 32, 64];
const SQL: &str = "SELECT 1";

#[derive(Clone)]
enum Driver {
    Nano(Pool),
    Deadpool(Deadpool),
    Sqlx(sqlx::PgPool),
}

impl Driver {
    async fn run(&self, query: bool, count: u64) {
        match self {
            Self::Nano(pool) => {
                for _ in 0..count {
                    let client = pool.client().await.unwrap();
                    if query {
                        black_box(client.simple_query(SQL).await.unwrap());
                    }
                }
            }
            Self::Deadpool(pool) => {
                for _ in 0..count {
                    let client = pool.get().await.unwrap();
                    if query {
                        black_box(client.simple_query(SQL).await.unwrap());
                    }
                }
            }
            Self::Sqlx(pool) => {
                for _ in 0..count {
                    let mut client = pool.acquire().await.unwrap();
                    if query {
                        black_box(sqlx::raw_sql(SQL).fetch_all(&mut *client).await.unwrap());
                    }
                }
            }
        }
    }

    async fn concurrent(&self, query: bool, tasks: usize, iterations: u64) -> Duration {
        let ready = Arc::new(Barrier::new(tasks));
        let mut jobs = JoinSet::new();
        for _ in 0..tasks {
            let ready = ready.clone();
            let driver = self.clone();
            jobs.spawn(async move {
                ready.wait().await;
                let start = Instant::now();
                driver.run(query, iterations).await;
                (start, Instant::now())
            });
        }
        let times = jobs.join_all().await;
        let start = times.iter().map(|t| t.0).min().unwrap();
        let end = times.iter().map(|t| t.1).max().unwrap();
        end - start
    }
}

async fn open_pools() -> [(&'static str, Driver); 3] {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgresql://postgres:postgres@127.0.0.1/postgres?sslmode=disable".into()
    });
    let nano = Pool::new(&url, NoTls, SIZE).await.unwrap();
    let dead = Deadpool::builder(Manager::new(url.parse().unwrap(), NoTls))
        .max_size(SIZE)
        .build()
        .unwrap();
    let sqlx = PgPoolOptions::new()
        .max_connections(SIZE as u32)
        .test_before_acquire(false)
        .connect(&url)
        .await
        .unwrap();

    // ensure all pools start with the same number of open connections
    let mut warm = Vec::new();
    for _ in 0..SIZE {
        warm.push((dead.get().await.unwrap(), sqlx.acquire().await.unwrap()));
    }
    drop(warm);
    [
        ("nanopool", Driver::Nano(nano)),
        ("deadpool", Driver::Deadpool(dead)),
        ("sqlx", Driver::Sqlx(sqlx)),
    ]
}

fn pools(c: &mut Criterion) {
    let runtime = Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let drivers = runtime.block_on(open_pools());

    for (name, query) in [("checkout", false), ("query", true)] {
        let mut group = c.benchmark_group(name);
        group.warm_up_time(Duration::from_secs(1));
        group.measurement_time(Duration::from_secs(3));
        for &tasks in TASKS {
            group.throughput(Throughput::Elements(tasks as u64));
            for (driver_name, driver) in &drivers {
                group.bench_function(BenchmarkId::new(*driver_name, tasks), |b| {
                    b.to_async(&runtime)
                        .iter_custom(|iters| driver.concurrent(query, tasks, iters));
                });
            }
        }
        group.finish();
    }
}

criterion_group!(benches, pools);
criterion_main!(benches);
