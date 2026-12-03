//! Integration tests for the PostgreSQL layer.
//!
//! These tests need a disposable PostgreSQL instance and are ignored by
//! default. Point the variables below at a throwaway database, then run:
//!
//! ```sh
//! DB_HOST=127.0.0.1 DB_PORT=5432 DB_NAME=db_connect_test \
//! DB_USER=db_connect DB_PASSWORD=db_connect \
//! cargo test --test postgres -- --ignored
//! ```

use std::time::Duration;

use db_connect_gpui::db::{ConfigError, Connection, ConnectionConfig, DbError};

const TIMEOUT: Duration = Duration::from_secs(5);

fn from_env(password: &str) -> ConnectionConfig {
    let variable =
        |name: &str, fallback: &str| std::env::var(name).unwrap_or_else(|_| fallback.to_string());

    ConnectionConfig {
        host: variable("DB_HOST", "127.0.0.1"),
        port: variable("DB_PORT", "5432")
            .parse()
            .expect("DB_PORT must be a number"),
        database: variable("DB_NAME", "db_connect_test"),
        user: variable("DB_USER", "db_connect"),
        password: password.to_string(),
    }
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn connects_and_closes() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(&from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    assert!(!connection.is_closed());
    connection.close().await;
    assert!(connection.is_closed());
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn rejects_a_wrong_password() {
    let error = Connection::connect(&from_env("definitely-not-the-password"), TIMEOUT)
        .await
        .err();

    assert!(
        matches!(&error, Some(DbError::Authentication(_))),
        "expected an authentication error, got {error:?}"
    );
}

#[tokio::test]
async fn rejects_incomplete_settings_before_connecting() {
    let mut config = from_env("");
    config.host = "  ".to_string();

    let error = Connection::connect(&config, TIMEOUT).await.err();

    assert!(
        matches!(&error, Some(DbError::Config(ConfigError::MissingHost))),
        "expected a missing-host error, got {error:?}"
    );
}
