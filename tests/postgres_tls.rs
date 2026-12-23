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

/// A server that signs in by client certificate only (`hostssl … cert`), at
/// `DB_CERT_PORT`, with `ca.pem`, `client.pem`/`client.key` (CN = the user)
/// and `other.pem`/`other.key` (another CN) in `DB_CERT_DIR`.
#[tokio::test]
#[ignore = "requires a disposable PostgreSQL server that asks for client certificates"]
async fn a_client_certificate_signs_in_where_the_server_requires_one() {
    let (Ok(port), Ok(dir)) = (std::env::var("DB_CERT_PORT"), std::env::var("DB_CERT_DIR")) else {
        eprintln!("skipped: set DB_CERT_PORT and DB_CERT_DIR to run it");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mut config = ConnectionConfig {
        host: "localhost".into(),
        port: port.parse().unwrap(),
        database: std::env::var("DB_NAME").unwrap_or_else(|_| "db_connect_test".into()),
        user: std::env::var("DB_USER").unwrap_or_else(|_| "db_connect".into()),
        password: String::new(),
        tls_mode: TlsMode::VerifyFull,
        extras: Default::default(),
    };
    config.extras.ca_file = Some(dir.join("ca.pem"));

    // No certificate: refused.
    let error = Connection::connect(config.clone(), TIMEOUT)
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("certificate"), "{error}");

    // The user's certificate: in, and the server saw it.
    let mut signed = config.clone();
    signed.extras.cert_file = Some(dir.join("client.pem"));
    signed.extras.key_file = Some(dir.join("client.key"));
    let connection = Connection::connect(signed, TIMEOUT).await.unwrap();
    let read = connection
        .run_statements(
            &["select client_dn from pg_stat_ssl where pid = pg_backend_pid()".to_string()],
            1,
        )
        .await
        .unwrap();
    let dn = read.result.unwrap().rows[0][0].clone().unwrap();
    assert!(dn.contains("db_connect"), "{dn}");
    connection.close().await;

    // Someone else's certificate: refused for this user.
    let mut other = config.clone();
    other.extras.cert_file = Some(dir.join("other.pem"));
    other.extras.key_file = Some(dir.join("other.key"));
    assert!(Connection::connect(other, TIMEOUT).await.is_err());

    // A certificate without its key never reaches the server.
    let mut half = config;
    half.extras.cert_file = Some(dir.join("client.pem"));
    let error = Connection::connect(half, TIMEOUT).await.err().unwrap();
    assert!(error.to_string().contains("needs its key"), "{error}");
}
