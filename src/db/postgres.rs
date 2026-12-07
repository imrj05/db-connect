//! PostgreSQL connections.
//!
//! Passwords never appear in [`ConnectionConfig`]'s `Debug` output or in
//! [`DbError`] messages, so these types are safe to log.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgSslMode};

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
}

impl ConnectionConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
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
        Ok(())
    }

    fn connect_options(&self) -> PgConnectOptions {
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

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "{error}"),
            Self::Timeout(timeout) => {
                write!(f, "The connection timed out after {timeout:?}.")
            }
            Self::Authentication(detail) => {
                write!(f, "PostgreSQL rejected these credentials: {detail}")
            }
            Self::Unreachable(detail) => write!(f, "Could not reach the server: {detail}"),
            Self::Cancelled => f.write_str("Query cancelled."),
            Self::UnsupportedSort(column) => write!(
                f,
                "PostgreSQL can’t sort the column “{column}”. Choose another column."
            ),
            Self::ReadOnly(detail) | Self::Refused(detail) => f.write_str(detail),
            Self::Failed(detail) => write!(f, "The connection failed: {detail}"),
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
    MissingHost,
    InvalidPort,
    MissingDatabase,
    MissingUser,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::MissingHost => "Enter a host.",
            Self::InvalidPort => "Enter a port between 1 and 65535.",
            Self::MissingDatabase => "Enter a database name.",
            Self::MissingUser => "Enter a user name.",
        };
        f.write_str(message)
    }
}

impl std::error::Error for ConfigError {}

/// An open PostgreSQL connection.
///
/// Cloning shares the pool, so a second handle can be handed to another view
/// without opening more connections.
#[derive(Clone)]
pub struct Connection {
    pool: PgPool,
}

impl Connection {
    /// Opens a connection, giving up after `timeout`.
    ///
    /// Callers run this through [`crate::db::run`] so the UI thread keeps
    /// painting while the server answers.
    pub async fn connect(config: ConnectionConfig, timeout: Duration) -> Result<Self, DbError> {
        config.validate()?;
        Self::connect_with(config.connect_options(), timeout).await
    }

    /// Opens database `database` on the same server, as the same user, with
    /// the same password and TLS mode: ⌘K's other databases.
    pub async fn connect_to(&self, database: &str, timeout: Duration) -> Result<Self, DbError> {
        if database.trim().is_empty() {
            return Err(ConfigError::MissingDatabase.into());
        }
        let options = (*self.pool.connect_options()).clone().database(database);
        Self::connect_with(options, timeout).await
    }

    async fn connect_with(options: PgConnectOptions, timeout: Duration) -> Result<Self, DbError> {
        let connecting = PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(timeout)
            .connect_with(options);

        match tokio::time::timeout(timeout, connecting).await {
            Err(_) => Err(DbError::Timeout(timeout)),
            Ok(Err(error)) => Err(DbError::from_sqlx(error)),
            Ok(Ok(pool)) => Ok(Self { pool }),
        }
    }

    /// Runs a statement that returns no rows, such as DDL, and reports how many
    /// rows it affected.
    ///
    /// There is no client-side SQL inspection here: whether a statement may
    /// change data is enforced by the database role the connection uses.
    pub async fn execute(&self, statement: &str) -> Result<u64, DbError> {
        let result = sqlx::query(statement)
            .execute(&self.pool)
            .await
            .map_err(DbError::from_sqlx)?;

        Ok(result.rows_affected())
    }

    /// Checks the server answers again after it dropped this connection. The
    /// pool tests each idle connection before handing it out, so dead ones
    /// are replaced and the next read works without closing anything.
    pub async fn reconnect(&self) -> Result<(), DbError> {
        sqlx::query("select 1")
            .execute(&self.pool)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    pub(super) fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Closes the pool, cancelling in-flight reads and waiting for other work.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub fn is_closed(&self) -> bool {
        self.pool.is_closed()
    }
}

/// A connection that never connects, for UI tests that send nothing to a server.
#[cfg(test)]
impl Connection {
    pub(crate) fn unconnected() -> Self {
        let _runtime = super::runtime::enter();
        let options = PgConnectOptions::new()
            .host("127.0.0.1")
            .port(9)
            .database("none");
        Self {
            pool: PgPoolOptions::new()
                .max_connections(1)
                .connect_lazy_with(options),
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
