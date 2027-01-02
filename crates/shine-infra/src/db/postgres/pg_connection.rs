use crate::{
    db::{
        cacerts::{get_root_cert_store, CertError},
        pool_error_logger::PoolErrorLogger,
        postgres::PgError,
        ListenerStatus,
    },
    health::StatusProvider,
    web::PROD_STAGE,
};
use async_trait::async_trait;
use bb8::{ManageConnection, Pool as BB8Pool, PooledConnection, RunError};
use bb8_postgres::PostgresConnectionManager;
use refinery::{Report, Runner};
use std::ops::Deref;
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use std::{collections::HashMap, ops::DerefMut};
use thiserror::Error as ThisError;
use tokio::sync::RwLock;
use tokio_postgres::{tls::MakeTlsConnect, GenericClient, IsolationLevel, Statement};
use tokio_postgres_rustls::MakeRustlsConnect;

use super::PgListener;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PgStatementId(usize);

pub trait PgRawConnection: GenericClient {}
impl<T> PgRawConnection for T where T: GenericClient {}

type PreparedStatementBuilder = (String, Vec<PgType>);

/// The first key of the advisory lock the migrations take, the second one is the hash of the history table. It keeps
/// the migration locks apart from any other use of the advisory locks of the database ("migr").
const MIGRATION_LOCK_CLASS: i32 = 0x6d69_6772;

pub struct PgConnection<T>
where
    T: PgRawConnection,
{
    prepared_statement_id: Arc<AtomicUsize>,
    prepared_statements_builder: Arc<RwLock<HashMap<usize, PreparedStatementBuilder>>>,
    prepared_statements: Arc<RwLock<HashMap<usize, Statement>>>,
    client: T,
    listener: PgListener,
}

impl<T: PgRawConnection> PgConnection<T> {
    #[inline]
    pub async fn create_prepared_statement(&self, stmt: &str, types: Vec<PgType>) -> PgStatementId {
        let id = self.prepared_statement_id.fetch_add(1, Ordering::Relaxed);
        let mut prepared_statements = self.prepared_statements_builder.write().await;
        prepared_statements.insert(id, (stmt.to_string(), types));
        PgStatementId(id)
    }

    #[inline]
    pub async fn get_prepared_statement(&self, prepared_id: PgStatementId) -> Result<Statement, PgRawError> {
        // Fast path: already prepared on this connection.
        if let Some(prepared) = self.prepared_statements.read().await.get(&prepared_id.0) {
            return Ok(prepared.to_owned());
        }

        // Copy the builder entry out so the prepare round-trip below holds no lock. Ids come only
        // from create_prepared_statement, never from user/DB input, so a missing id is a program
        // error, not a recoverable condition.
        let Some((stmt, types)) = self
            .prepared_statements_builder
            .read()
            .await
            .get(&prepared_id.0)
            .cloned()
        else {
            panic!(
                "No prepared statement registered for id {}: statement was not built, or a handle was used across pools (independent id spaces)",
                prepared_id.0
            );
        };

        let prepared = self.client.prepare_typed(&stmt, &types).await?;

        // A pooled connection is used by one task at a time, so a concurrent prepare of the same id
        // cannot happen; entry() keeps the cache single-valued if that assumption ever changes
        // (the redundant prepared statement is dropped, deallocating it server-side).
        Ok(self
            .prepared_statements
            .write()
            .await
            .entry(prepared_id.0)
            .or_insert(prepared)
            .clone())
    }

    #[inline]
    pub async fn listen<F>(&self, channel: &str, handler: F) -> Result<(), PgError>
    where
        F: Fn(Option<&str>) + Send + Sync + 'static,
    {
        self.listener.listen(channel, handler).await
    }

    #[inline]
    pub async fn unlisten(&self, channel: &str) -> Result<(), PgError> {
        self.listener.unlisten(channel).await
    }

    #[inline]
    pub async fn unlisten_all(&self) -> Result<(), PgError> {
        self.listener.unlisten_all().await
    }

    #[inline]
    pub async fn listener_backend_pid(&self) -> Option<i32> {
        self.listener.backend_pid().await
    }
}

impl PgConnection<PgRawClient> {
    fn new(
        pg_client: PgRawClient,
        listener: PgListener,
        prepared_statement_id: Arc<AtomicUsize>,
        prepared_statements_builder: Arc<RwLock<HashMap<usize, PreparedStatementBuilder>>>,
    ) -> Self {
        Self {
            prepared_statement_id,
            prepared_statements_builder,
            prepared_statements: Arc::new(RwLock::new(HashMap::default())),
            client: pg_client,
            listener,
        }
    }

    /// Runs the migrations of the service called `name`, its history is kept in the table `__migration__{name}`.
    /// This is the only place allowed to call the refinery runner directly (see `disallowed-methods` in `clippy.toml`).
    ///
    /// Not tests usually use a single database, hence keeping the migration history separate for each service is important.
    #[allow(clippy::disallowed_methods)]
    pub async fn migrate(&mut self, name: &str, mut runner: Runner) -> Result<Report, PgError> {
        let table = format!("__migration__{name}");
        runner.set_migration_table_name(&table);

        self.client.batch_execute("SET statement_timeout = 0").await?;

        // Everything that can fail is in this block: its `?` leaves the block, not the function, so the statement
        // timeout below is restored whatever happens.
        let result = async {
            // Refinery does not lock. Runs of the same migrations at the same time would both find a version
            // unapplied and the second would fail. A session advisory lock on the history table makes the others
            // wait, and they find everything applied. The lock is the connection's, it is always released before
            // the connection goes back to the pool. A failed lock is not held, there is nothing to release.
            self.client
                .execute(
                    "SELECT pg_advisory_lock($1, hashtext($2))",
                    &[&MIGRATION_LOCK_CLASS, &table],
                )
                .await?;
            let result = runner.run_async(&mut self.client).await;
            let unlock = self
                .client
                .execute(
                    "SELECT pg_advisory_unlock($1, hashtext($2))",
                    &[&MIGRATION_LOCK_CLASS, &table],
                )
                .await;

            // The migration error is the one that matters, report it before a failed unlock.
            let report = result.map_err(PgError::SqlMigration)?;
            unlock?;
            Ok::<_, PgError>(report)
        }
        .await;
        let reset = self.client.batch_execute("RESET statement_timeout").await;

        // The error of the migration is the one that matters, report it before a failed restore.
        let report = result?;
        reset?;

        tracing::info!(
            "Applied {} postgres migration(s) of {name}",
            report.applied_migrations().len()
        );
        Ok(report)
    }

    #[inline]
    pub async fn transaction(
        &mut self,
        isolation_level: Option<IsolationLevel>,
    ) -> Result<PgConnection<PgRawTransaction<'_>>, PgRawError> {
        let mut transaction_builder = self.client.build_transaction();
        if let Some(level) = isolation_level {
            transaction_builder = transaction_builder.isolation_level(level);
        }
        let transaction = transaction_builder.start().await?;
        Ok(PgConnection {
            prepared_statement_id: self.prepared_statement_id.clone(),
            prepared_statements_builder: self.prepared_statements_builder.clone(),
            prepared_statements: self.prepared_statements.clone(),
            client: transaction,
            listener: self.listener.clone(),
        })
    }
}

impl PgConnection<PgRawTransaction<'_>> {
    pub async fn commit(self) -> Result<(), PgRawError> {
        self.client.commit().await
    }

    pub async fn rollback(self) -> Result<(), PgRawError> {
        self.client.rollback().await
    }
}

impl<T: PgRawConnection> Deref for PgConnection<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.client
    }
}

impl<T: PgRawConnection> DerefMut for PgConnection<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.client
    }
}

pub struct PgConnectionManager {
    connection_manager: PostgresConnectionManager<MakeRustlsConnect>,
    prepared_statement_id: Arc<AtomicUsize>,
    prepared_statements_builder: Arc<RwLock<HashMap<usize, PreparedStatementBuilder>>>,
    listener: PgListener,
}

impl PgConnectionManager {
    pub fn new(
        config: PgConfig,
        tls: MakeRustlsConnect,
        connect_timeout: Duration,
        wake_interval: Option<Duration>,
        max_reconnect_backoff: Duration,
    ) -> Self {
        let connection_manager = PostgresConnectionManager::new(config.clone(), tls.clone());
        let listener = PgListener::new(config, tls, connect_timeout, wake_interval, max_reconnect_backoff);

        Self {
            connection_manager,
            prepared_statement_id: Arc::new(AtomicUsize::new(1)),
            prepared_statements_builder: Arc::new(RwLock::new(HashMap::default())),
            listener,
        }
    }
}

impl bb8::ManageConnection for PgConnectionManager {
    type Connection = PgConnection<PgRawClient>;
    type Error = PgRawError;

    async fn connect(&self) -> Result<Self::Connection, Self::Error> {
        let conn = self.connection_manager.connect().await?;
        Ok(PgConnection::new(
            conn,
            self.listener.clone(),
            self.prepared_statement_id.clone(),
            self.prepared_statements_builder.clone(),
        ))
    }

    async fn is_valid(&self, conn: &mut Self::Connection) -> Result<(), Self::Error> {
        self.connection_manager.is_valid(&mut conn.client).await
    }

    fn has_broken(&self, conn: &mut Self::Connection) -> bool {
        self.connection_manager.has_broken(&mut conn.client)
    }
}

pub type PgPoolError = RunError<<PgConnectionManager as ManageConnection>::Error>;

/// The connection pool together with the handle of the listener its manager owns, as bb8 gives no
/// access to the manager. Derefs to the bb8 pool.
#[derive(Clone)]
pub struct PgConnectionPool {
    pool: BB8Pool<PgConnectionManager>,
    listener: PgListener,
}

impl std::fmt::Debug for PgConnectionPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgConnectionPool")
            .field("pool", &self.pool)
            .finish_non_exhaustive()
    }
}

impl PgConnectionPool {
    pub async fn listener_status(&self) -> ListenerStatus {
        self.listener.status().await
    }

    /// A round trip on one pooled connection, as any request would do. A connection found dead is
    /// dropped by the pool, so a repeated call tries the next one. Bounded, to answer even if the
    /// database does not.
    pub async fn check(&self) -> bool {
        const TIMEOUT: Duration = Duration::from_secs(2);

        let round_trip = async {
            let conn = self.pool.get().await.ok()?;
            conn.execute("SELECT 1", &[]).await.ok()
        };
        matches!(tokio::time::timeout(TIMEOUT, round_trip).await, Ok(Some(_)))
    }
}

impl Deref for PgConnectionPool {
    type Target = BB8Pool<PgConnectionManager>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.pool
    }
}

pub type PgPooledConnection<'a> = PooledConnection<'a, PgConnectionManager>;
pub type PgRawError = tokio_postgres::Error;
pub type PgStatement = tokio_postgres::Statement;

pub type PgConfig = tokio_postgres::Config;
pub type PgType = tokio_postgres::types::Type;

pub type PgRawClient = tokio_postgres::Client;
type PgSocket = tokio_postgres::Socket;
type PgSocketStream = <MakeRustlsConnect as MakeTlsConnect<PgSocket>>::Stream;
pub type PgRawSocketConnection = tokio_postgres::Connection<PgSocket, PgSocketStream>;
pub type PgRawTransaction<'a> = tokio_postgres::Transaction<'a>;
pub type PgClient = PgConnection<PgRawClient>;
pub type PgTransaction<'a> = PgConnection<PgRawTransaction<'a>>;

/// A shorthand used for the return types in the ToSql and FromSql implementations.
pub type PgConvertError = Box<dyn std::error::Error + Sync + Send>;

#[derive(ThisError, Debug)]
pub enum PgConnectionError {
    #[error(transparent)]
    PgError(#[from] PgRawError),
    #[error("Certificate load error")]
    CertError(#[source] CertError),
    #[error("TLS configuration error")]
    TlsConfigError(#[from] rustls::Error),
    #[error(transparent)]
    ConfigError(#[from] crate::db::CnsParamError),
    #[error("Connection string parameter {0:?} must be greater than zero")]
    InvalidPoolParam(&'static str),
    #[error("Production Postgres connections must set sslmode=require")]
    TlsRequired,
}

pub struct PostgresPoolStatus {
    pool: PgConnectionPool,
}

impl PostgresPoolStatus {
    pub fn new(pool: PgConnectionPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl StatusProvider for PostgresPoolStatus {
    fn name(&self) -> &'static str {
        "postgres"
    }

    async fn status(&self) -> serde_json::Value {
        let state = self.pool.state();
        serde_json::json!({
            "connections": state.connections,
            "idleConnections": state.idle_connections,
            "healthy": self.pool.check().await,
            "listener": self.pool.listener_status().await
        })
    }
}

/// Statement bound applied as a session default unless the connection string already sets
/// `options=-c statement_timeout=...`.
const DEFAULT_STATEMENT_TIMEOUT_MS: u64 = 10_000;

/// TCP-level bound applied as a session default unless the connection string already sets
/// `tcp_user_timeout`.
const DEFAULT_TCP_USER_TIMEOUT: Duration = Duration::from_secs(10);

/// Keepalive probes, applied unless the connection string sets them. An idle connection to a server that is
/// gone (a failover, a dropped NAT entry) gives no error, and tokio-postgres starts to probe only after 2
/// hours, so the first query that uses it would wait for the TCP user timeout and fail. With these a dead idle
/// connection is found, and replaced by the pool, in about a minute.
const DEFAULT_KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
const DEFAULT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const DEFAULT_KEEPALIVE_RETRIES: u32 = 3;

/// The idle time tokio-postgres starts with. It cannot be told from one that was set, so a connection string
/// that sets exactly this keeps the new default.
const TOKIO_POSTGRES_KEEPALIVE_IDLE: Duration = Duration::from_secs(2 * 60 * 60);

/// Applies the session defaults to `pg_config`, without overriding anything the connection
/// string already set explicitly.
fn apply_session_timeouts(pg_config: &mut PgConfig) {
    if pg_config.get_tcp_user_timeout().is_none() {
        pg_config.tcp_user_timeout(DEFAULT_TCP_USER_TIMEOUT);
    }
    if pg_config.get_keepalives_idle() == TOKIO_POSTGRES_KEEPALIVE_IDLE {
        pg_config.keepalives_idle(DEFAULT_KEEPALIVE_IDLE);
    }
    if pg_config.get_keepalives_interval().is_none() {
        pg_config.keepalives_interval(DEFAULT_KEEPALIVE_INTERVAL);
    }
    if pg_config.get_keepalives_retries().is_none() {
        pg_config.keepalives_retries(DEFAULT_KEEPALIVE_RETRIES);
    }
    let statement_timeout = format!("-c statement_timeout={DEFAULT_STATEMENT_TIMEOUT_MS}");
    match pg_config.get_options() {
        None => {
            pg_config.options(statement_timeout);
        }
        Some(existing) if !existing.contains("statement_timeout") => {
            pg_config.options(format!("{existing} {statement_timeout}"));
        }
        Some(_) => {}
    }
}

/// Format: `postgres://...?connect_timeout=3&pool_timeout=5&max_size=10`
/// - `connect_timeout`: PostgreSQL native parameter in SECONDS (TCP connection establishment)
/// - `pool_timeout`: custom parameter in SECONDS for bb8 pool (acquiring connection from pool, including waiting for connection to be established if pool is exhausted)
/// - `max_size`: custom parameter for the maximum number of pooled connections (default 10)
/// - `options`: PostgreSQL native parameter; defaults to `-c statement_timeout=10000` unless set
/// - `tcp_user_timeout`: PostgreSQL native parameter; defaults to 10s unless set
///
/// In the production `stage` the connection string must set `sslmode=require` (a missing `sslmode`
/// fails too, as the driver default is not `require`).
pub async fn create_postgres_pool(stage: &str, cns: &str) -> Result<PgConnectionPool, PgConnectionError> {
    // Parse and validate before the TLS/cert setup so a bad connection string fails fast without
    // touching the cert store or a crypto provider.
    let mut cns = crate::db::ConnectionString::parse(cns);
    let pool_timeout_s = cns.take_u64("pool_timeout")?.unwrap_or(30);
    let max_size = cns.take_u64("max_size")?.unwrap_or(10);
    if stage == PROD_STAGE && !cns.check_property("sslmode", "require") {
        return Err(PgConnectionError::TlsRequired);
    }
    let cns_clean = cns.into_cns();

    // Reject the degenerate values bb8 would otherwise accept: max_size=0 builds a pool that can
    // never hand out a connection (and a value > u32::MAX would truncate to 0 in the cast below),
    // and pool_timeout=0 makes every checkout time out immediately.
    if max_size == 0 || max_size > u32::MAX as u64 {
        return Err(PgConnectionError::InvalidPoolParam("max_size"));
    }
    if pool_timeout_s == 0 {
        return Err(PgConnectionError::InvalidPoolParam("pool_timeout"));
    }
    let pool_timeout = std::time::Duration::from_secs(pool_timeout_s);
    let max_size = max_size as u32;

    let certs = get_root_cert_store().map_err(PgConnectionError::CertError)?;
    let tls_config =
        rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(certs)
            .with_no_client_auth();

    let tls = MakeRustlsConnect::new(tls_config);

    let mut pg_config = PgConfig::from_str(&cns_clean)?;
    apply_session_timeouts(&mut pg_config);

    // The listener's keep-alive connect needs a hard bound (tokio_postgres's connect_timeout covers
    // only the socket): honor the connection string's connect_timeout if set, else a sane default.
    let connect_timeout = pg_config
        .get_connect_timeout()
        .copied()
        .unwrap_or(PgListener::DEFAULT_CONNECT_TIMEOUT);
    let postgres_manager = PgConnectionManager::new(pg_config, tls, connect_timeout, None, pool_timeout);
    let listener = postgres_manager.listener.clone();
    let pool = bb8::Pool::builder()
        .max_size(max_size)
        .connection_timeout(pool_timeout)
        .error_sink(Box::new(PoolErrorLogger("postgres")))
        .build(postgres_manager)
        .await?;

    tracing::info!(
        "Postgres pool created (max_size: {max_size}, pool_timeout: {pool_timeout:?}, connect_timeout: {connect_timeout:?})"
    );
    Ok(PgConnectionPool { pool, listener })
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::web::TEST_STAGE;

    // Degenerate pool params are rejected before any network I/O, so these run without a server.
    // Parsing (non-integer / duplicate values) is covered by the connection-string parser's own
    // tests; here only the range checks are exercised.
    fn invalid_param(err: PgConnectionError) -> &'static str {
        match err {
            PgConnectionError::InvalidPoolParam(name) => name,
            other => panic!("expected InvalidPoolParam, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn max_size_zero_is_rejected_not_panicked() {
        let err = create_postgres_pool(TEST_STAGE, "postgres://localhost?max_size=0")
            .await
            .unwrap_err();
        assert_eq!(invalid_param(err), "max_size");
    }

    #[tokio::test]
    async fn max_size_overflowing_u32_is_rejected() {
        let cns = format!("postgres://localhost?max_size={}", u32::MAX as u64 + 1);
        let err = create_postgres_pool(TEST_STAGE, &cns).await.unwrap_err();
        assert_eq!(invalid_param(err), "max_size");
    }

    #[tokio::test]
    async fn pool_timeout_zero_is_rejected() {
        let err = create_postgres_pool(TEST_STAGE, "postgres://localhost?pool_timeout=0")
            .await
            .unwrap_err();
        assert_eq!(invalid_param(err), "pool_timeout");
    }

    // The TLS check runs before any certificate or connection setup, so only the rejections can be
    // tested without a database; accepting `sslmode=require` is covered by `check_property` tests.
    #[tokio::test]
    async fn prod_rejects_non_require_sslmode_even_with_pool_params() {
        for cns in [
            "postgres://u:p@host/db?sslmode=disable&pool_timeout=5&max_size=3",
            "postgres://u:p@host/db?pool_timeout=5&max_size=3",
            "postgres://u:p@host/db",
        ] {
            let err = create_postgres_pool(PROD_STAGE, cns).await.unwrap_err();
            assert!(matches!(err, PgConnectionError::TlsRequired), "{cns}: {err:?}");
        }
    }

    #[tokio::test]
    async fn prod_check_runs_after_pool_params_are_validated() {
        let err = create_postgres_pool(PROD_STAGE, "postgres://host/db?sslmode=require&max_size=0")
            .await
            .unwrap_err();
        assert_eq!(invalid_param(err), "max_size");
    }
}
