//! PostgreSQL connections.
//!
//! Passwords never appear in [`ConnectionConfig`]'s `Debug` output or in
//! [`DbError`] messages, so these types are safe to log.

use std::fmt;
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgSslMode};

/// The settings needed to open a PostgreSQL connection.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectionConfig {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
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
            // TLS support is not compiled in yet. `Prefer` keeps working against
            // local servers and still fails loudly against servers that require
            // TLS instead of silently downgrading a required connection.
            .ssl_mode(PgSslMode::Prefer)
    }
}

impl fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// Why a connection could not be established.
#[derive(Debug)]
pub enum DbError {
    Config(ConfigError),
    Timeout(Duration),
    Authentication(String),
    Unreachable(String),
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

        let connecting = PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(timeout)
            .connect_with(config.connect_options());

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

    pub(super) fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Closes the pool, waiting for in-flight queries to finish.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub fn is_closed(&self) -> bool {
        self.pool.is_closed()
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
            password: "hunter2".to_string(),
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
