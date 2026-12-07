//! Live tests for the PostgreSQL TLS modes (ignored by default).
//!
//! Run two disposable PostgreSQL servers with the same database and role: one
//! with `ssl = on` and one with `ssl = off`. Both must allow plaintext loopback
//! connections. The TLS server needs a certificate with `DNS:localhost` in its
//! SAN and no IP SAN for `127.0.0.1`. Both addresses should reach that server.
//! Supply the issuing CA as a PEM file trusted only for this test process:
//!
//! ```sh
//! SSL_CERT_FILE=/path/to/ca.pem DB_TLS_PORT=55432 DB_PLAINTEXT_PORT=55433 \
//! DB_NAME=db_connect_test DB_USER=db_connect DB_PASSWORD=db_connect \
//! cargo test --test postgres_tls -- --ignored
//! ```

use std::time::Duration;

use db_connect_gpui::db::{Connection, ConnectionConfig, TlsMode};

const TIMEOUT: Duration = Duration::from_secs(5);

fn config(host: &str, port_variable: &str, tls_mode: TlsMode) -> ConnectionConfig {
    let variable =
        |name: &str, fallback: &str| std::env::var(name).unwrap_or_else(|_| fallback.to_string());
    ConnectionConfig {
        host: host.to_string(),
        port: std::env::var(port_variable)
            .unwrap_or_else(|_| panic!("set {port_variable} to the disposable server's port"))
            .parse()
            .unwrap_or_else(|_| panic!("{port_variable} must be a port number")),
        database: variable("DB_NAME", "db_connect_test"),
        user: variable("DB_USER", "db_connect"),
        password: variable("DB_PASSWORD", "db_connect"),
        tls_mode,
        extras: Default::default(),
    }
}

async fn assert_session_encryption(config: ConnectionConfig, encrypted: bool) {
    let mode = config.tls_mode;
    let connection = Connection::connect(config, TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("{mode:?} could not connect: {error}"));
    let matching_sessions = connection
        .execute(&format!(
            "select 1 from pg_stat_ssl where pid = pg_backend_pid() and ssl = {encrypted}"
        ))
        .await
        .expect("read this session's TLS state");
    connection.close().await;
    assert_eq!(matching_sessions, 1, "{mode:?} expected ssl = {encrypted}");
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL server with TLS enabled"]
async fn negotiates_tls_only_when_requested() {
    for (mode, encrypted) in [
        (TlsMode::Disable, false),
        (TlsMode::Prefer, true),
        (TlsMode::Require, true),
    ] {
        assert_session_encryption(config("localhost", "DB_TLS_PORT", mode), encrypted).await;
    }
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL server with TLS disabled"]
async fn only_prefer_can_fall_back_when_tls_is_requested() {
    assert_session_encryption(
        config("127.0.0.1", "DB_PLAINTEXT_PORT", TlsMode::Prefer),
        false,
    )
    .await;
    for mode in [TlsMode::Require, TlsMode::VerifyFull] {
        let error = Connection::connect(config("127.0.0.1", "DB_PLAINTEXT_PORT", mode), TIMEOUT)
            .await
            .err()
            .unwrap_or_else(|| panic!("{mode:?} must not fall back to plaintext"));
        assert!(
            error.to_string().contains("server does not support TLS"),
            "{mode:?} failed for the wrong reason: {error}"
        );
    }
}

#[tokio::test]
#[ignore = "requires a trusted TLS certificate for localhost but not 127.0.0.1"]
async fn verify_full_checks_the_requested_host() {
    assert_session_encryption(
        config("localhost", "DB_TLS_PORT", TlsMode::VerifyFull),
        true,
    )
    .await;
    let error = Connection::connect(
        config("127.0.0.1", "DB_TLS_PORT", TlsMode::VerifyFull),
        TIMEOUT,
    )
    .await
    .err()
    .expect("VerifyFull must reject the wrong host");
    assert!(
        error.to_string().contains("certificate not valid for name"),
        "expected a host mismatch, got {error}"
    );
}
