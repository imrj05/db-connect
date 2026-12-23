//! PostgreSQL connections.
//!
//! Passwords never appear in [`ConnectionConfig`]'s `Debug` output or in
//! [`DbError`] messages, so these types are safe to log.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgSslMode};

use sqlx::mysql::MySqlPool;
use sqlx::sqlite::SqlitePool;

use super::engine::{Capabilities, Engine};

use super::ssh::{self, SshConfig, SshError, Tunnel};

/// How a PostgreSQL connection uses TLS.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TlsMode {
    /// Connect without TLS (also the default for profiles saved before TLS support).
    #[default]
    Disable,
    /// Try unverified TLS first; use plaintext if the server does not support TLS.
    Prefer,
    /// Require encryption without verifying the server's identity.
    Require,
    /// Require encryption and verify the certificate chain and host name.
    VerifyFull,
}

/// The settings needed to open a PostgreSQL connection.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectionConfig {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub tls_mode: TlsMode,
    /// May be empty. Whether an empty password is acceptable is decided by the
    /// server's authentication method, not by the client; an empty value is sent
    /// as-is. Ambient credentials such as `PGPASSWORD` or `~/.pgpass` are never
    /// read, so the connection uses exactly what is set here.
    pub password: String,
    pub extras: ConnectExtras,
}

/// How the connection gets there, beyond host and port.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectExtras {
    /// Which engine to speak; a SQLite file's path is `database`.
    pub engine: Engine,
    /// Reach the database through this SSH server; `host` and `port` are
    /// then as the SSH server sees them.
    pub ssh: Option<SshConfig>,
    /// SQL run on every new session before it is used, such as
    /// `SET search_path TO app, public`. Blank runs nothing.
    pub bootstrap: String,
    /// PEM files for TLS: the CA that signed the server's certificate (for
    /// Verify full), and a client certificate and its key for servers that
    /// ask for one.
    pub ca_file: Option<PathBuf>,
    pub cert_file: Option<PathBuf>,
    pub key_file: Option<PathBuf>,
}

impl ConnectionConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.extras.engine == Engine::Sqlite {
            // A file: no host, user, TLS or tunnel.
            if self.database.trim().is_empty() {
                return Err(ConfigError::MissingFile);
            }
            return Ok(());
        }
        if self.host.trim().is_empty() {
            return Err(ConfigError::MissingHost);
        }
        if self.port == 0 {
            return Err(ConfigError::InvalidPort);
        }
        if self.database.trim().is_empty() {
            return Err(ConfigError::MissingDatabase);
        }
        if self.user.trim().is_empty() {
            return Err(ConfigError::MissingUser);
        }
        let extras = &self.extras;
        if extras.cert_file.is_some() != extras.key_file.is_some() {
            return Err(ConfigError::CertificateWithoutKey);
        }
        if self.tls_mode == TlsMode::Disable
            && (extras.ca_file.is_some() || extras.cert_file.is_some())
        {
            return Err(ConfigError::CertificateNeedsTls);
        }
        if let Some(ssh) = &self.extras.ssh {
            if ssh.host.trim().is_empty() {
                return Err(ConfigError::MissingSshHost);
            }
            if ssh.port == 0 {
                return Err(ConfigError::InvalidSshPort);
            }
            if ssh.user.trim().is_empty() {
                return Err(ConfigError::MissingSshUser);
            }
        }
        Ok(())
    }

    fn connect_options(&self) -> PgConnectOptions {
        let mut options = self.base_options();
        if let Some(ca) = &self.extras.ca_file {
            options = options.ssl_root_cert(ca);
        }
        if let (Some(cert), Some(key)) = (&self.extras.cert_file, &self.extras.key_file) {
            options = options.ssl_client_cert(cert).ssl_client_key(key);
        }
        options
    }

    fn base_options(&self) -> PgConnectOptions {
        PgConnectOptions::new()
            .host(&self.host)
            .port(self.port)
            .database(&self.database)
            .username(&self.user)
            .password(&self.password)
            .application_name("DB Connect")
            .ssl_mode(match self.tls_mode {
                TlsMode::Disable => PgSslMode::Disable,
                TlsMode::Prefer => PgSslMode::Prefer,
                TlsMode::Require => PgSslMode::Require,
                TlsMode::VerifyFull => PgSslMode::VerifyFull,
            })
    }
}

impl fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("tls_mode", &self.tls_mode)
            .field("password", &"<redacted>")
            .field("extras", &self.extras)
            .finish()
    }
}

/// A connection or database operation failed.
#[derive(Debug)]
pub enum DbError {
    Config(ConfigError),
    Timeout(Duration),
    Authentication(String),
    Unreachable(String),
    Cancelled,
    UnsupportedSort(String),
    /// The statement would write, and its transaction is read-only (`25006`).
    ReadOnly(String),
    /// The app stopped a write itself, such as an edit whose row is gone; the
    /// message says what happened and is shown as it is.
    Refused(String),
    Failed(String),
    Ssh(SshError),
}

impl DbError {
    pub(super) fn from_sqlx(error: sqlx::Error) -> Self {
        match error {
            sqlx::Error::Database(database_error) => {
                let message = database_error.message().to_string();
                match database_error.code().as_deref() {
                    // invalid_password and invalid_authorization_specification.
                    Some("28P01") | Some("28000") => Self::Authentication(message),
                    // read_only_sql_transaction: the server's word that this writes.
                    Some("25006") => Self::ReadOnly(message),
                    _ => Self::Failed(message),
                }
            }
            sqlx::Error::Io(error) => Self::Unreachable(error.to_string()),
            other => Self::Failed(other.to_string()),
        }
    }
}

impl DbError {
    /// The server's or the app's words, without the lead-in `Display` adds.
    pub fn detail(&self) -> String {
        match self {
            Self::Authentication(detail)
            | Self::Unreachable(detail)
            | Self::ReadOnly(detail)
            | Self::Refused(detail)
            | Self::Failed(detail) => detail.clone(),
            other => other.to_string(),
        }
    }
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "{error}"),
            Self::Timeout(timeout) => {
                write!(f, "The connection timed out after {timeout:?}.")
            }
            Self::Authentication(detail) => {
                write!(f, "The server rejected these credentials: {detail}")
            }
            Self::Unreachable(detail) => write!(f, "Could not reach the server: {detail}"),
            Self::Cancelled => f.write_str("Query cancelled."),
            Self::UnsupportedSort(column) => write!(
                f,
                "PostgreSQL can’t sort the column “{column}”. Choose another column."
            ),
            Self::ReadOnly(detail) | Self::Refused(detail) => f.write_str(detail),
            Self::Failed(detail) => write!(f, "The connection failed: {detail}"),
            Self::Ssh(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<ConfigError> for DbError {
    fn from(error: ConfigError) -> Self {
        Self::Config(error)
    }
}

/// Why the configured settings are incomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    MissingFile,
    MissingHost,
    InvalidPort,
    MissingDatabase,
    MissingUser,
    MissingSshHost,
    InvalidSshPort,
    MissingSshUser,
    CertificateWithoutKey,
    CertificateNeedsTls,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::MissingFile => "Choose a database file.",
            Self::MissingHost => "Enter a host.",
            Self::InvalidPort => "Enter a port between 1 and 65535.",
            Self::MissingDatabase => "Enter a database name.",
            Self::MissingUser => "Enter a user name.",
            Self::MissingSshHost => "Enter the SSH server.",
            Self::InvalidSshPort => "Enter an SSH port between 1 and 65535.",
            Self::MissingSshUser => "Enter the SSH user.",
            Self::CertificateWithoutKey => {
                "A client certificate needs its key, and a key its certificate."
            }
            Self::CertificateNeedsTls => {
                "Certificates need TLS: choose a TLS mode other than Disable."
            }
        };
        f.write_str(message)
    }
}

impl std::error::Error for ConfigError {}

/// The engine-specific half of a [`Connection`]: its pool.
#[derive(Clone)]
pub(super) enum Backend {
    Postgres(PgPool),
    Sqlite(SqlitePool),
    /// MySQL or MariaDB: one driver, two names.
    MySql(MySqlPool, Engine),
}

/// An open database connection.
///
/// Cloning shares the pool, so a second handle can be handed to another view
/// without opening more connections.
#[derive(Clone)]
pub struct Connection {
    backend: Backend,
    /// The SSH tunnel the pool connects through, kept open while any handle
    /// to the pool is.
    tunnel: Option<Arc<Tunnel>>,
    /// Run on each session the pool opens, for other databases too.
    bootstrap: Arc<str>,
    /// A statement timeout of its own, instead of Settings'.
    timeout: Option<Duration>,
}

impl Connection {
    /// Opens a connection, giving up after `timeout`.
    ///
    /// Callers run this through [`crate::db::run`] so the UI thread keeps
    /// painting while the server answers.
    pub async fn connect(config: ConnectionConfig, timeout: Duration) -> Result<Self, DbError> {
        config.validate()?;
        let bootstrap: Arc<str> = config.extras.bootstrap.trim().into();
        match config.extras.engine {
            Engine::Postgres => {}
            Engine::Sqlite => {
                let path = crate::profiles::expand_home(config.database.trim());
                let pool = super::sqlite::connect(std::path::Path::new(&path), &bootstrap, timeout)
                    .await?;
                return Ok(Self {
                    backend: Backend::Sqlite(pool),
                    tunnel: None,
                    bootstrap,
                    timeout: None,
                });
            }
            engine @ (Engine::MySql | Engine::MariaDb) => {
                let mut options = super::mysql::options(&config);
                let tunnel = match &config.extras.ssh {
                    None => None,
                    Some(ssh) => {
                        let tunnel = ssh::open(ssh, &config.host, config.port, timeout)
                            .await
                            .map_err(DbError::Ssh)?;
                        options = options.host("127.0.0.1").port(tunnel.local_port());
                        Some(Arc::new(tunnel))
                    }
                };
                let pool = super::mysql::connect(options, &bootstrap, timeout).await?;
                return Ok(Self {
                    backend: Backend::MySql(pool, engine),
                    tunnel,
                    bootstrap,
                    timeout: None,
                });
            }
            other => {
                return Err(DbError::Failed(format!(
                    "{} connections aren't supported yet.",
                    other.label()
                )))
            }
        }
        let Some(ssh) = &config.extras.ssh else {
            return Self::connect_with(config.connect_options(), None, bootstrap, timeout).await;
        };
        let tunnel = ssh::open(ssh, &config.host, config.port, timeout)
            .await
            .map_err(DbError::Ssh)?;
        let options = config
            .connect_options()
            .host("127.0.0.1")
            .port(tunnel.local_port());
        Self::connect_with(options, Some(Arc::new(tunnel)), bootstrap, timeout).await
    }

    /// Opens database `database` on the same server, as the same user, with
    /// the same password and TLS mode: ⌘K's other databases.
    pub async fn connect_to(&self, database: &str, timeout: Duration) -> Result<Self, DbError> {
        if database.trim().is_empty() {
            return Err(ConfigError::MissingDatabase.into());
        }
        if let Backend::MySql(pool, engine) = &self.backend {
            let options = (*pool.connect_options()).clone().database(database);
            let pool = super::mysql::connect(options, &self.bootstrap, timeout).await?;
            return Ok(Self {
                backend: Backend::MySql(pool, *engine),
                tunnel: self.tunnel.clone(),
                bootstrap: self.bootstrap.clone(),
                timeout: None,
            });
        }
        let options = (*self.pool()?.connect_options()).clone().database(database);
        // Through the same tunnel, which the new pool keeps open too.
        Self::connect_with(
            options,
            self.tunnel.clone(),
            self.bootstrap.clone(),
            timeout,
        )
        .await
    }

    async fn connect_with(
        options: PgConnectOptions,
        tunnel: Option<Arc<Tunnel>>,
        bootstrap: Arc<str>,
        timeout: Duration,
    ) -> Result<Self, DbError> {
        if !bootstrap.is_empty() {
            // The pool retries a session whose setup fails until it times
            // out; try the bootstrap once first, so its own error is shown.
            let probe = async {
                use sqlx::Connection as _;
                let mut session = sqlx::PgConnection::connect_with(&options).await?;
                let ran = sqlx::Executor::execute(&mut session, &*bootstrap).await;
                let _ = session.close().await;
                ran.map(|_| ())
            };
            match tokio::time::timeout(timeout, probe).await {
                Err(_) => return Err(DbError::Timeout(timeout)),
                Ok(Err(error @ sqlx::Error::Database(_))) => {
                    return Err(DbError::Failed(format!(
                        "Run on connect failed: {}",
                        DbError::from_sqlx(error).detail()
                    )))
                }
                Ok(Err(error)) => return Err(DbError::from_sqlx(error)),
                Ok(Ok(())) => {}
            }
        }
        let mut pool = PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(timeout);
        if !bootstrap.is_empty() {
            let sql = bootstrap.clone();
            pool = pool.after_connect(move |connection, _| {
                let sql = sql.clone();
                Box::pin(async move {
                    // A plain string runs as a simple query, so several
                    // statements separated by `;` all run.
                    sqlx::Executor::execute(&mut *connection, &*sql).await?;
                    Ok(())
                })
            });
        }
        let connecting = pool.connect_with(options);

        match tokio::time::timeout(timeout, connecting).await {
            Err(_) => Err(DbError::Timeout(timeout)),
            Ok(Err(error)) => Err(DbError::from_sqlx(error)),
            Ok(Ok(pool)) => Ok(Self {
                backend: Backend::Postgres(pool),
                tunnel,
                bootstrap,
                timeout: None,
            }),
        }
    }

    /// Runs a statement that returns no rows, such as DDL, and reports how many
    /// rows it affected.
    ///
    /// There is no client-side SQL inspection here: whether a statement may
    /// change data is enforced by the database role the connection uses.
    pub async fn execute(&self, statement: &str) -> Result<u64, DbError> {
        if let Some(pool) = self.sqlite() {
            return super::sqlite::execute(pool, statement).await;
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::execute(pool, statement).await;
        }
        let result = sqlx::query(statement)
            .execute(self.pool()?)
            .await
            .map_err(DbError::from_sqlx)?;

        Ok(result.rows_affected())
    }

    /// Checks the server answers again after it dropped this connection. The
    /// pool tests each idle connection before handing it out, so dead ones
    /// are replaced and the next read works without closing anything.
    pub async fn reconnect(&self) -> Result<(), DbError> {
        if let Some(pool) = self.sqlite() {
            return super::sqlite::execute(pool, "select 1").await.map(|_| ());
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::execute(pool, "select 1").await.map(|_| ());
        }
        sqlx::query("select 1")
            .execute(self.pool()?)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    /// This handle's reads stop after `timeout` whatever Settings says.
    pub fn with_statement_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    pub(super) fn timeout_override(&self) -> Option<Duration> {
        self.timeout
    }

    /// The PostgreSQL pool, for the code that speaks PostgreSQL; another
    /// engine is told this isn't something it does yet.
    pub(super) fn pool(&self) -> Result<&PgPool, DbError> {
        match &self.backend {
            Backend::Postgres(pool) => Ok(pool),
            Backend::Sqlite(_) | Backend::MySql(..) => Err(DbError::Failed(format!(
                "{} doesn't support this yet.",
                self.engine().label()
            ))),
        }
    }

    pub(super) fn sqlite(&self) -> Option<&SqlitePool> {
        match &self.backend {
            Backend::Sqlite(pool) => Some(pool),
            _ => None,
        }
    }

    pub(super) fn mysql(&self) -> Option<&MySqlPool> {
        match &self.backend {
            Backend::MySql(pool, _) => Some(pool),
            _ => None,
        }
    }

    pub fn engine(&self) -> Engine {
        match &self.backend {
            Backend::Postgres(_) => Engine::Postgres,
            Backend::Sqlite(_) => Engine::Sqlite,
            Backend::MySql(_, engine) => *engine,
        }
    }

    pub fn capabilities(&self) -> Capabilities {
        self.engine().capabilities()
    }

    /// Closes the pool, cancelling in-flight reads and waiting for other work.
    pub async fn close(&self) {
        match &self.backend {
            Backend::Postgres(pool) => pool.close().await,
            Backend::Sqlite(pool) => pool.close().await,
            Backend::MySql(pool, _) => pool.close().await,
        }
    }

    pub fn is_closed(&self) -> bool {
        match &self.backend {
            Backend::Postgres(pool) => pool.is_closed(),
            Backend::Sqlite(pool) => pool.is_closed(),
            Backend::MySql(pool, _) => pool.is_closed(),
        }
    }
}

/// A connection that never connects, for UI tests that send nothing to a server.
#[cfg(test)]
impl Connection {
    pub(crate) fn unconnected_mysql() -> Self {
        let _runtime = super::runtime::enter();
        let options = sqlx::mysql::MySqlConnectOptions::new()
            .host("127.0.0.1")
            .port(9);
        Self {
            backend: Backend::MySql(MySqlPool::connect_lazy_with(options), Engine::MySql),
            tunnel: None,
            bootstrap: "".into(),
            timeout: None,
        }
    }

    pub(crate) fn unconnected() -> Self {
        let _runtime = super::runtime::enter();
        let options = PgConnectOptions::new()
            .host("127.0.0.1")
            .port(9)
            .database("none");
        Self {
            backend: Backend::Postgres(
                PgPoolOptions::new()
                    .max_connections(1)
                    .connect_lazy_with(options),
            ),
            tunnel: None,
            bootstrap: "".into(),
            timeout: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> ConnectionConfig {
        ConnectionConfig {
            host: "localhost".to_string(),
            port: 5432,
            database: "analytics".to_string(),
            user: "analyst".to_string(),
            tls_mode: TlsMode::default(),
            password: "hunter2".to_string(),
            extras: Default::default(),
        }
    }

    #[test]
    fn tls_mode_is_set_explicitly_in_driver_options() {
        for (tls_mode, expected) in [
            (TlsMode::Disable, PgSslMode::Disable),
            (TlsMode::Prefer, PgSslMode::Prefer),
            (TlsMode::Require, PgSslMode::Require),
            (TlsMode::VerifyFull, PgSslMode::VerifyFull),
        ] {
            let settings = ConnectionConfig {
                tls_mode,
                ..config()
            };
            let actual = settings.connect_options().get_ssl_mode();
            assert_eq!(
                std::mem::discriminant(&actual),
                std::mem::discriminant(&expected),
                "{tls_mode:?} produced {actual:?}, expected {expected:?}",
            );
        }
    }

    #[test]
    fn complete_settings_are_valid() {
        assert_eq!(config().validate(), Ok(()));
    }

    #[test]
    fn blank_fields_are_rejected() {
        let mut settings = config();
        settings.host = "  ".to_string();
        assert_eq!(settings.validate(), Err(ConfigError::MissingHost));

        let mut settings = config();
        settings.database = String::new();
        assert_eq!(settings.validate(), Err(ConfigError::MissingDatabase));

        let mut settings = config();
        settings.user = String::new();
        assert_eq!(settings.validate(), Err(ConfigError::MissingUser));
    }

    #[test]
    fn port_zero_is_rejected() {
        let mut settings = config();
        settings.port = 0;
        assert_eq!(settings.validate(), Err(ConfigError::InvalidPort));
    }

    #[test]
    fn empty_password_is_allowed() {
        let mut settings = config();
        settings.password = String::new();
        assert_eq!(settings.validate(), Ok(()));
    }

    #[test]
    fn debug_output_redacts_the_password() {
        let settings = config();
        let debug = format!("{settings:?}");
        assert!(debug.contains("localhost"));
        assert!(!debug.contains("hunter2"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn errors_do_not_repeat_settings() {
        let settings = config();
        let errors = [
            DbError::Config(ConfigError::MissingHost),
            DbError::Timeout(Duration::from_secs(5)),
            DbError::Authentication("password authentication failed".to_string()),
            DbError::Unreachable("Connection refused".to_string()),
            DbError::Failed("unexpected".to_string()),
        ];
        for error in errors {
            let text = error.to_string();
            assert!(!text.contains("hunter2"));
            assert!(!text.contains(&settings.password));
        }
    }
}
