use std::{
    collections::VecDeque,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
};

use tokio::sync::Semaphore;
use tokio_postgres::{
    Client as PgClient, Socket,
    tls::{MakeTlsConnect, TlsConnect},
};

pub use tokio_postgres::Config;

use crate::errors::PoolError;

/// A future that opens a new connection
type Connect = Pin<Box<dyn Future<Output = Result<Box<PgClient>, PoolError>> + Send>>;

/// Shared state for the pool and its clients
struct Shared {
    idle: Mutex<VecDeque<Box<PgClient>>>,
    permits: Semaphore,
}

// the queue remains valid after a panic, so ignore mutex poisoning
impl Shared {
    fn pop(&self) -> Option<Box<PgClient>> {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        idle.pop_front()
    }

    fn push(&self, client: Box<PgClient>) {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        idle.push_back(client);
    }
}

/// A wrapper around the client that returns itself to the pool when dropped
pub struct Client {
    inner: Option<Box<PgClient>>,
    pool: Arc<Shared>,
}

impl std::ops::Deref for Client {
    type Target = PgClient;

    fn deref(&self) -> &Self::Target {
        self.inner.as_deref().unwrap()
    }
}

impl std::ops::DerefMut for Client {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.inner.as_deref_mut().unwrap()
    }
}

/// Return the client to the pool before its permit is released
impl Drop for Client {
    fn drop(&mut self) {
        if let Some(client) = self.inner.take() {
            self.pool.push(client);
            self.pool.permits.add_permits(1);
        }
    }
}

/// A callback function that is invoked when a connection error occurs
type PoolFn = Box<dyn Fn(Result<(), PoolError>) + Send + Sync + 'static>;

/// A connection pool for PostgreSQL clients
#[derive(Clone)]
pub struct Pool {
    shared: Arc<Shared>,
}

impl Pool {
    /// Create a new connection pool from a connection string
    ///
    /// This method creates a new PostgreSQL connection pool with the specified
    /// TLS configuration and number of connections. It parses the provided
    /// connection string into a PostgreSQL `Config` and creates the connections
    /// immediately.
    ///
    /// # Examples
    ///
    /// ## Without TLS
    ///
    /// ```
    /// # use nanopool::pool::Pool;
    /// # use nanopool::tls::NoTls;
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let pool = Pool::new(
    ///     "postgresql://postgres:password@localhost/mydb",
    ///     NoTls,
    ///     4
    /// ).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// ## With TLS
    ///
    /// ```
    /// # use nanopool::pool::Pool;
    /// # use nanopool::tls;
    /// # #[cfg(feature = "_tls")]
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let tls = tls::configure(tls::TlsMode::Prefer)?;
    /// let secure_pool = Pool::new(
    ///     "postgresql://postgres:password@localhost/mydb",
    ///     tls,
    ///     4
    /// ).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns a `PoolError` if the connection string cannot be parsed or the
    /// connections to the database cannot be established.
    ///
    /// # Notes
    ///
    /// If you need more control over the configuration, use `from_config` or
    /// `from_config_with_callback` instead.
    pub async fn new<T>(conn: impl Into<String>, tls: T, size: usize) -> Result<Self, PoolError>
    where
        T: MakeTlsConnect<Socket> + Clone + Send + Sync + 'static,
        <T as MakeTlsConnect<Socket>>::Stream: Send + 'static,
        <T as MakeTlsConnect<Socket>>::TlsConnect: Send,
        <<T as MakeTlsConnect<Socket>>::TlsConnect as TlsConnect<Socket>>::Future: Send,
    {
        let config = conn.into().parse::<Config>()?;
        Self::from_config(config, tls, size).await
    }

    /// Create a new connection pool from a configuration
    ///
    /// This method creates a new PostgreSQL connection pool with the specified
    /// TLS configuration and number of connections. It creates the connections
    /// immediately.
    ///
    /// # Examples
    ///
    /// ## Without TLS
    ///
    /// ```
    /// # use nanopool::pool::{Config, Pool};
    /// # use nanopool::tls::NoTls;
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut config = Config::new();
    /// let config = config
    ///   .user("postgres")
    ///   .password("password")
    ///   .host("localhost")
    ///   .dbname("mydb")
    ///   .clone();
    ///
    /// let pool = Pool::from_config(config, NoTls, 4).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// ## With TLS
    ///
    /// ```
    /// # use nanopool::pool::Config;
    /// # use nanopool::pool::Pool;
    /// # use nanopool::tls;
    /// # #[cfg(feature = "_tls")]
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut config = Config::new();
    /// let config = config
    ///   .user("postgres")
    ///   .password("password")
    ///   .host("localhost")
    ///   .dbname("mydb")
    ///   .clone();
    ///
    /// let tls = tls::configure(tls::TlsMode::Prefer)?;
    /// let secure_pool = Pool::from_config(config, tls, 4).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns a `PoolError` if the connection string cannot be parsed or the
    /// connections to the database cannot be established.
    ///
    /// # Notes
    ///
    /// If you need to handle connection errors after a connection is
    /// established, use `from_config_with_callback` instead.
    pub async fn from_config<T>(config: Config, tls: T, size: usize) -> Result<Self, PoolError>
    where
        T: MakeTlsConnect<Socket> + Clone + Send + Sync + 'static,
        <T as MakeTlsConnect<Socket>>::Stream: Send + 'static,
        <T as MakeTlsConnect<Socket>>::TlsConnect: Send,
        <<T as MakeTlsConnect<Socket>>::TlsConnect as TlsConnect<Socket>>::Future: Send,
    {
        Self::fill(config, tls, size, Arc::new(None)).await
    }

    /// Create a new connection pool from a configuration with a callback
    ///
    /// This method creates a new PostgreSQL connection pool with the specified
    /// TLS configuration and number of connections. It creates the connections
    /// immediately and invokes the callback function when a connection error
    /// occurs after a connection is established.
    ///
    /// # Examples
    ///
    /// ## Without TLS
    ///
    /// ```
    /// # use nanopool::pool::{Config, Pool};
    /// # use nanopool::tls::NoTls;
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut config = Config::new();
    /// let config = config
    ///   .user("postgres")
    ///   .password("password")
    ///   .host("localhost")
    ///   .dbname("mydb")
    ///   .clone();
    ///
    /// let pool = Pool::from_config_with_callback(
    ///   config,
    ///   NoTls,
    ///   4,
    ///   Box::new(|result| {
    ///     if let Err(err) = result {
    ///       eprintln!("Error: {}", err);
    ///     }
    ///   })
    /// ).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// ## With TLS
    ///
    /// ```
    /// # use nanopool::pool::{Config, Pool};
    /// # use nanopool::tls;
    /// # #[cfg(feature = "_tls")]
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut config = Config::new();
    /// let config = config
    ///   .user("postgres")
    ///   .password("password")
    ///   .host("localhost")
    ///   .dbname("mydb")
    ///   .clone();
    ///
    /// let tls = tls::configure(tls::TlsMode::Prefer)?;
    /// let secure_pool = Pool::from_config_with_callback(
    ///   config,
    ///   tls,
    ///   4,
    ///   Box::new(|result| {
    ///     if let Err(err) = result {
    ///       eprintln!("Error: {}", err);
    ///     }
    ///   })
    /// ).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns a `PoolError` if the connection string cannot be parsed or the
    /// connections to the database cannot be established.
    ///
    /// # Notes
    ///
    /// The callback function is invoked when a connection error occurs after
    /// the connection is established. The callback function is passed a
    /// `Result` that is `Ok(())` if the connection is successful and `Err` if
    /// an error occurs.
    pub async fn from_config_with_callback<T>(
        config: Config,
        tls: T,
        size: usize,
        callback: PoolFn,
    ) -> Result<Self, PoolError>
    where
        T: MakeTlsConnect<Socket> + Clone + Send + Sync + 'static,
        <T as MakeTlsConnect<Socket>>::Stream: Send + 'static,
        <T as MakeTlsConnect<Socket>>::TlsConnect: Send,
        <<T as MakeTlsConnect<Socket>>::TlsConnect as TlsConnect<Socket>>::Future: Send,
    {
        Self::fill(config, tls, size, Arc::new(Some(callback))).await
    }

    /// Initialize the pool and fill it with `size` connections
    async fn fill<T>(
        mut config: Config,
        tls: T,
        size: usize,
        callback: Arc<Option<PoolFn>>,
    ) -> Result<Self, PoolError>
    where
        T: MakeTlsConnect<Socket> + Clone + Send + Sync + 'static,
        <T as MakeTlsConnect<Socket>>::Stream: Send + 'static,
        <T as MakeTlsConnect<Socket>>::TlsConnect: Send,
        <<T as MakeTlsConnect<Socket>>::TlsConnect as TlsConnect<Socket>>::Future: Send,
    {
        assert!(size > 0, "pool size must be greater than zero");
        crate::tls::apply(&mut config, &tls);
        let connect = move || -> Connect {
            Box::pin(Self::connect(config.clone(), tls.clone(), callback.clone()))
        };
        let mut idle = VecDeque::with_capacity(size);
        for _ in 0..size {
            idle.push_back(connect().await?);
        }
        let shared = Shared {
            idle: Mutex::new(idle),
            permits: Semaphore::new(size),
        };
        Ok(Self {
            shared: Arc::new(shared),
        })
    }

    /// Create a new connection
    async fn connect<T>(
        config: Config,
        tls: T,
        handler: Arc<Option<PoolFn>>,
    ) -> Result<Box<PgClient>, PoolError>
    where
        T: MakeTlsConnect<Socket>,
        <T as MakeTlsConnect<Socket>>::Stream: Send + 'static,
    {
        let (client, connection) = config.connect(tls).await?;
        tokio::spawn(async move {
            let result = connection.await.map_err(PoolError::from);
            // callback is only invoked if an error occurs _after_ the connection is established
            if let Some(handler) = handler.as_ref() {
                handler(result);
            }
        });
        Ok(Box::new(client))
    }

    /// Acquire a client from the pool
    ///
    /// This method obtains a connection from the pool or waits until one
    /// becomes available. The returned `Client` automatically returns the
    /// underlying PostgreSQL connection to the pool when dropped.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// # use nanopool::pool::Pool;
    /// # use nanopool::tls::NoTls;
    /// # let pool = Pool::new("postgresql://postgres:postgres@localhost/postgres", NoTls, 4).await?;
    /// // Acquire a client from the pool
    /// let client = pool.client().await?;
    ///
    /// // Use the client for database operations
    /// let row = client.query_one("SELECT 1 + 2", &[]).await?;
    /// let sum: i32 = row.get(0);
    ///
    /// // The client will be automatically returned to the pool when it goes out of scope
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// This method currently returns no errors. The `Result` return type is
    /// retained for API compatibility.
    ///
    /// # Panics
    ///
    /// This method should never panic. A panic indicates an inconsistency
    /// in the pool's internal state.
    ///
    /// # Notes
    ///
    /// The returned `Client` implements `Drop` to automatically return the
    /// connection to the pool, so there's no need to explicitly release it.
    ///
    /// Waiters are queued in FIFO order. Cancelling a wait does not reduce
    /// the pool's capacity.
    pub async fn client(&self) -> Result<Client, PoolError> {
        let permit = self
            .shared
            .permits
            .acquire()
            .await
            .expect("pool semaphore should never be closed");
        // dropped clients return to the pool before releasing their permits
        let client = self
            .shared
            .pop()
            .expect("an idle client should always be available");
        // delegate permit release to Client::drop
        permit.forget();
        Ok(Client {
            inner: Some(client),
            pool: self.shared.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use tokio::task::JoinSet;

    use super::*;

    use crate::tls::NoTls;

    const CONNECTION_STRING: &str = "postgresql://postgres:postgres@localhost/postgres";
    const POOL_SIZE: usize = 4;

    #[ignore = "requires a database connection"]
    #[tokio::test]
    async fn test_pool_notls() {
        let pool = Pool::new(CONNECTION_STRING, NoTls, POOL_SIZE)
            .await
            .unwrap();
        let client = pool.client().await.unwrap();
        let row = client.query_one("SELECT 1 + 2", &[]).await.unwrap();
        let sum: i32 = row.get(0);
        assert_eq!(sum, 3);
    }

    #[cfg(feature = "_tls")]
    #[ignore = "requires a database connection"]
    #[tokio::test]
    async fn test_pool_tls() {
        let tls = crate::tls::configure(crate::tls::TlsMode::Prefer).unwrap();
        let pool = Pool::new(CONNECTION_STRING, tls, POOL_SIZE).await.unwrap();
        let client = pool.client().await.unwrap();
        let row = client.query_one("SELECT 1 + 2", &[]).await.unwrap();
        let sum: i32 = row.get(0);
        assert_eq!(sum, 3);
    }

    #[tokio::test]
    #[should_panic(expected = "both host and hostaddr are missing")]
    async fn test_pool_missing_host() {
        let _pool = Pool::new("", NoTls, POOL_SIZE).await.unwrap();
    }

    #[tokio::test]
    #[should_panic(expected = "Connection refused")]
    async fn test_pool_connection_refused() {
        let config = Config::new().host("localhost").port(65535).clone();
        let _pool = Pool::from_config(config, NoTls, POOL_SIZE).await.unwrap();
    }

    #[ignore = "requires a database connection"]
    #[tokio::test]
    async fn test_pool_client_query_error() {
        let pool = Pool::new(CONNECTION_STRING, NoTls, POOL_SIZE)
            .await
            .unwrap();
        let client = pool.client().await.unwrap();
        let _ = client
            .execute("SELECT pg_terminate_backend(pg_backend_pid())", &[])
            .await;
        assert!(client.query_one("SELECT 1 + 2", &[]).await.is_err());
    }

    #[ignore = "requires a database connection"]
    #[tokio::test]
    async fn test_pool_from_config() {
        let mut config = Config::new();
        let config = config
            .user("postgres")
            .password("postgres")
            .host("localhost")
            .dbname("postgres")
            .clone();
        let pool = Pool::from_config(config, NoTls, POOL_SIZE).await.unwrap();
        let client = pool.client().await.unwrap();
        let row = client.query_one("SELECT 1 + 2", &[]).await.unwrap();
        let sum: i32 = row.get(0);
        assert_eq!(sum, 3);
    }

    #[ignore = "requires a database connection"]
    #[tokio::test]
    async fn test_pool_from_config_with_callback() {
        let mut config = Config::new();
        let config = config
            .user("postgres")
            .password("postgres")
            .host("localhost")
            .dbname("postgres")
            .clone();
        let pool = Pool::from_config_with_callback(
            config,
            NoTls,
            POOL_SIZE,
            Box::new(|result| {
                assert!(result.is_err());
            }),
        )
        .await
        .unwrap();
        let client = pool.client().await.unwrap();
        let _ = client
            .execute("SELECT pg_terminate_backend(pg_backend_pid())", &[])
            .await;
        assert!(client.query_one("SELECT 1 + 2", &[]).await.is_err());
    }

    #[ignore = "requires a database connection"]
    #[tokio::test]
    async fn test_pool_mut_client() {
        let pool = Pool::new(CONNECTION_STRING, NoTls, POOL_SIZE)
            .await
            .unwrap();
        let mut client = pool.client().await.unwrap();
        let transaction = client.transaction().await.unwrap();
        let row = transaction.query_one("SELECT 1 + 2", &[]).await.unwrap();
        transaction.commit().await.unwrap();
        let sum: i32 = row.get(0);
        assert_eq!(sum, 3);
    }

    #[ignore = "requires a database connection"]
    #[tokio::test]
    async fn test_pool_stress() {
        let pool = Pool::new(CONNECTION_STRING, NoTls, POOL_SIZE)
            .await
            .unwrap();
        let mut join = JoinSet::new();
        // spawn tasks to simulate pool load
        for _i in 0..128 {
            let clone = pool.clone();
            join.spawn(async move {
                let client = clone.client().await.unwrap();
                let row = client
                    .query_one("SELECT random() FROM pg_sleep(0.1)", &[])
                    .await
                    .unwrap();
                let id: f64 = row.get(0);
                id
            });
        }
        let results = join.join_all().await;
        assert!(!results.is_empty());
    }

    #[cfg(feature = "_tls")]
    #[tokio::test]
    async fn test_pool_requires_tls() {
        use std::error::Error;

        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        // simulate a server that does not support TLS
        let server = async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.read_exact(&mut [0; 8]).await.unwrap();
            stream.write_all(b"N").await.unwrap();
        };
        // verify that the connector's TLS requirement overrides the default sslmode
        let conn = format!("postgresql://postgres@127.0.0.1:{port}/postgres");
        let tls = crate::tls::configure(crate::tls::TlsMode::Require).unwrap();
        let (pool, ()) = tokio::join!(Pool::new(conn, tls, 1), server);
        let error = pool.err().unwrap();
        let cause = error.source().and_then(Error::source).unwrap();
        assert_eq!(cause.to_string(), "server does not support TLS");
    }
}
