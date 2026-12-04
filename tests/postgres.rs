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

use db_connect_gpui::db::{ConfigError, Connection, ConnectionConfig, DbError, TableKind};
use db_connect_gpui::sql::{complete, Catalog};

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
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    assert!(!connection.is_closed());
    connection.close().await;
    assert!(connection.is_closed());
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn rejects_a_wrong_password() {
    let error = Connection::connect(from_env("definitely-not-the-password"), TIMEOUT)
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

    let error = Connection::connect(config, TIMEOUT).await.err();

    assert!(
        matches!(&error, Some(DbError::Config(ConfigError::MissingHost))),
        "expected a missing-host error, got {error:?}"
    );
}

#[tokio::test]
#[ignore = "requires a PostgreSQL instance that accepts connections without a password"]
async fn connects_without_a_password() {
    let connection = Connection::connect(from_env(""), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect without a password: {error}"));

    assert!(!connection.is_closed());
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn lists_schemas_tables_and_views() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let schema = "db_connect_meta";
    connection
        .execute(&format!("drop schema if exists {schema} cascade"))
        .await
        .expect("could not clear the test schema");
    connection
        .execute(&format!("create schema {schema}"))
        .await
        .expect("could not create the test schema");
    connection
        .execute(&format!("create table {schema}.widgets (id int)"))
        .await
        .expect("could not create the test table");
    connection
        .execute(&format!(
            "create view {schema}.widget_view as select 1 as one"
        ))
        .await
        .expect("could not create the test view");

    let schemas = connection.schemas().await.expect("could not list schemas");
    assert!(schemas.iter().any(|name| name == schema));
    assert!(schemas.iter().any(|name| name == "public"));
    assert!(!schemas.iter().any(|name| name == "information_schema"));
    assert!(!schemas.iter().any(|name| name.starts_with("pg_")));

    let tables = connection
        .tables(schema)
        .await
        .expect("could not list tables");
    assert_eq!(tables.len(), 2, "got {tables:?}");
    assert!(tables
        .iter()
        .any(|table| table.name == "widgets" && table.kind == TableKind::BaseTable));
    assert!(tables
        .iter()
        .any(|table| table.name == "widget_view" && table.kind == TableKind::View));

    let missing = connection
        .tables("no_such_schema")
        .await
        .expect("could not list tables");
    assert!(missing.is_empty());

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn suggests_columns_from_live_metadata() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let schema = "db_connect_complete";
    connection
        .execute(&format!("drop schema if exists {schema} cascade"))
        .await
        .expect("could not clear the test schema");
    connection
        .execute(&format!("create schema {schema}"))
        .await
        .expect("could not create the test schema");
    connection
        .execute(&format!(
            "create table {schema}.widgets (
                 id serial primary key,
                 price numeric,
                 created_at timestamptz
             )"
        ))
        .await
        .expect("could not create the test table");

    let columns = connection
        .columns(schema, "widgets")
        .await
        .expect("could not list columns");
    assert_eq!(columns.len(), 3, "got {columns:?}");
    assert_eq!(columns[0].name, "id");
    assert_eq!(columns[0].type_name, "int4");
    assert!(columns[0].primary_key);
    assert_eq!(columns[1].type_name, "numeric");
    assert!(!columns[1].primary_key);
    assert_eq!(columns[2].type_name, "timestamptz");

    let mut catalog = Catalog::new();
    catalog.insert(schema, "widgets", columns);

    let sql = format!("select w. from {schema}.widgets w");
    let suggestions = complete(&catalog, &sql, "select w.".len());
    assert_eq!(suggestions[0].label, "*");
    assert_eq!(suggestions[0].detail.as_deref(), Some("widgets"));
    assert!(
        suggestions
            .iter()
            .any(|suggestion| suggestion.label == "created_at"
                && suggestion.detail.as_deref() == Some("timestamptz")),
        "got {:?}",
        suggestions.iter().map(|s| &s.label).collect::<Vec<_>>()
    );

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn reads_rows_as_text_and_reports_truncation() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let schema = "db_connect_rows";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!(
            r#"create table {schema}."Odd ""Name""" (id int primary key, note text, tags int[], doc jsonb)"#
        ),
        format!(
            r#"insert into {schema}."Odd ""Name""" values
               (1, 'first', '{{1,2}}', '{{"a": 1}}'),
               (2, '', null, null),
               (3, null, '{{}}', '[]')"#
        ),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }

    let set = connection
        .rows(schema, r#"Odd "Name""#, 10)
        .await
        .expect("could not read rows");
    let names: Vec<_> = set
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    assert_eq!(names, ["id", "note", "tags", "doc"]);
    assert!(set.columns[0].primary_key);
    assert!(!set.truncated);
    assert_eq!(set.rows.len(), 3);

    let row = |id: &str| {
        set.rows
            .iter()
            .find(|row| row[0].as_deref() == Some(id))
            .unwrap_or_else(|| panic!("no row {id}"))
    };
    assert_eq!(row("1")[2].as_deref(), Some("{1,2}"));
    assert_eq!(row("1")[3].as_deref(), Some(r#"{"a": 1}"#));
    // An empty string and NULL stay different.
    assert_eq!(row("2")[1].as_deref(), Some(""));
    assert_eq!(row("3")[1], None);

    let capped = connection
        .rows(schema, r#"Odd "Name""#, 2)
        .await
        .expect("could not read rows");
    assert_eq!(capped.rows.len(), 2);
    assert!(capped.truncated);

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}
