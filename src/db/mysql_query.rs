//! SQL from the editor, on MySQL or MariaDB.
//!
//! Each statement runs alone, as on PostgreSQL. A read-only run sets the
//! session and its transaction `READ ONLY`, so the server refuses any write
//! with SQLSTATE `25006`, as PostgreSQL does, DDL included (MySQL commits
//! before DDL, and the session stays read-only). The one thing MySQL lets a
//! read-only session do is change server settings with `SET GLOBAL` or
//! `SET PERSIST`, so those count as writes here.
//!
//! Each statement is described (prepared) first, which takes one statement
//! only, so a piece the splitter got wrong can't carry a second one through.
//! A few statements can't be prepared (error 1295); they run as they are.
//!
//! The timeout and Cancel send `KILL QUERY` for this session from a second
//! connection: the statement stops, its transaction rolls back, and the
//! session stays open.

use std::time::Duration;

use futures_util::StreamExt;
use sqlx::mysql::{MySqlDatabaseError, MySqlPool, MySqlRow};
use sqlx::{Column as _, Either, Executor, Row, TypeInfo};

use super::query::Output;
use super::{Access, Column, DbError, ReadCancellation, RowSet};

/// MySQL's "This command is not supported in the prepared statement
/// protocol yet".
const NOT_PREPARABLE: u16 = 1295;

pub(super) async fn run(
    pool: &MySqlPool,
    statement: &str,
    output: Output<'_>,
    access: Access,
    timeout: Option<Duration>,
    cancellation: Option<&mut ReadCancellation>,
) -> Result<(Option<RowSet>, u64), DbError> {
    let read_only = access == Access::ReadOnly;
    if read_only && changes_settings(statement) {
        return Err(DbError::ReadOnly(
            "This changes the server's settings, which a read-only run doesn't do.".to_string(),
        ));
    }
    let mut conn = pool.acquire().await.map_err(DbError::from_sqlx)?;
    let id_row = sqlx::query("select cast(connection_id() as char) as id")
        .fetch_one(&mut *conn)
        .await
        .map_err(DbError::from_sqlx)?;
    let session = super::mysql::text(&id_row, 0)?.unwrap_or_default();
    let (mode, begin) = if read_only {
        (
            "set session transaction read only",
            "start transaction read only",
        )
    } else {
        ("set session transaction read write", "start transaction")
    };
    (&mut *conn)
        .execute(sqlx::raw_sql(mode))
        .await
        .map_err(DbError::from_sqlx)?;
    let begun = (&mut *conn).execute(sqlx::raw_sql(begin)).await;

    let mut stopped = None;
    let result = match begun {
        Err(error) => Err(DbError::from_sqlx(error)),
        Ok(_) => {
            let mut work = std::pin::pin!(read(&mut conn, statement, output));
            let cancelled = async {
                match cancellation {
                    Some(signal) => signal.wait().await,
                    None => std::future::pending().await,
                }
            };
            let late = async {
                match timeout {
                    Some(after) => tokio::time::sleep(after).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                result = &mut work => result,
                _ = cancelled => {
                    stopped = Some(DbError::Cancelled);
                    kill_query(pool, &session).await;
                    work.await
                }
                _ = late => {
                    stopped = Some(DbError::Timeout(timeout.unwrap_or_default()));
                    kill_query(pool, &session).await;
                    work.await
                }
            }
        }
    };

    let end = match (access, &result) {
        (Access::ReadWrite, Ok(_)) if stopped.is_none() => "commit",
        _ => "rollback",
    };
    let ended = (&mut *conn).execute(sqlx::raw_sql(end)).await;
    // The session goes back to the pool as it came out.
    let _ = (&mut *conn)
        .execute(sqlx::raw_sql("set session transaction read write"))
        .await;
    // Stopped is stopped even when the statement says otherwise: an
    // interrupted SLEEP() returns 1 instead of failing.
    match (result, stopped) {
        (_, Some(reason)) => Err(reason),
        (Ok(value), None) => ended.map(|_| value).map_err(DbError::from_sqlx),
        (Err(error), None) => Err(error),
    }
}

/// `SET GLOBAL`, `SET PERSIST` and their `@@` forms: they change the
/// server for everyone, and MySQL allows them in a read-only transaction.
fn changes_settings(statement: &str) -> bool {
    let words: Vec<String> = statement
        .split_whitespace()
        .take(2)
        .map(str::to_ascii_lowercase)
        .collect();
    match words.as_slice() {
        [set, scope, ..] if set == "set" => {
            let scope = scope.trim_start_matches("@@");
            ["global", "persist", "persist_only"]
                .iter()
                .any(|word| scope == *word || scope.starts_with(&format!("{word}.")))
        }
        _ => false,
    }
}

/// Stops session `id`'s running statement, from a connection of its own.
async fn kill_query(pool: &MySqlPool, id: &str) {
    use sqlx::Connection as _;
    // The id came from the server; anything else isn't sent.
    let Ok(id) = id.parse::<u64>() else {
        return;
    };
    let stop = async {
        let mut control = sqlx::MySqlConnection::connect_with(&pool.connect_options()).await?;
        (&mut control)
            .execute(sqlx::raw_sql(&format!("kill query {id}")))
            .await?;
        control.close().await
    };
    let _ = tokio::time::timeout(Duration::from_secs(5), stop).await;
}

async fn read(
    conn: &mut sqlx::MySqlConnection,
    statement: &str,
    mut output: Output<'_>,
) -> Result<(Option<RowSet>, u64), DbError> {
    // Prepared first: one statement only, and the columns even with no rows.
    let mut columns = match (&mut *conn).describe(statement).await {
        Ok(described) => Some(
            described
                .columns()
                .iter()
                .map(|column| column_of(column.name(), column.type_info().name()))
                .collect::<Vec<_>>(),
        ),
        Err(error) if error_number(&error) == Some(NOT_PREPARABLE) => None,
        Err(error) => return Err(DbError::from_sqlx(error)),
    };

    output.columns(columns.as_deref().unwrap_or_default())?;
    let mut rows = Vec::new();
    let mut rows_affected = 0;
    let mut truncated = false;
    let mut kinds: Vec<String> = Vec::new();
    {
        let mut stream = (&mut *conn).fetch_many(sqlx::raw_sql(statement));
        while let Some(item) = stream.next().await {
            match item.map_err(DbError::from_sqlx)? {
                Either::Left(done) => rows_affected += done.rows_affected(),
                Either::Right(row) => {
                    if kinds.is_empty() {
                        kinds = row
                            .columns()
                            .iter()
                            .map(|column| column.type_info().name().to_string())
                            .collect();
                        if columns.is_none() {
                            columns = Some(
                                row.columns()
                                    .iter()
                                    .map(|column| {
                                        column_of(column.name(), column.type_info().name())
                                    })
                                    .collect(),
                            );
                        }
                    }
                    if output.full(rows.len()) {
                        truncated = true;
                        break;
                    }
                    output.push(&mut rows, values(&row, &kinds)?).await?;
                }
            }
        }
    }
    let result = columns
        .filter(|columns| !columns.is_empty())
        .map(|columns| RowSet {
            columns,
            rows,
            truncated,
        });
    Ok((result, rows_affected))
}

fn column_of(name: &str, type_name: &str) -> Column {
    let type_name = type_name.to_lowercase();
    Column {
        name: name.to_string(),
        sql_type: type_name.clone(),
        type_name,
        primary_key: false,
    }
}

fn error_number(error: &sqlx::Error) -> Option<u16> {
    error
        .as_database_error()?
        .try_downcast_ref::<MySqlDatabaseError>()
        .map(MySqlDatabaseError::number)
}

/// A row read with the text protocol: every value is already text, except
/// binary ones, which read as `x'…'`, and bits, as numbers.
fn values(row: &MySqlRow, kinds: &[String]) -> Result<Vec<Option<String>>, DbError> {
    (0..row.len())
        .map(|index| {
            let kind = kinds.get(index).map(String::as_str).unwrap_or("");
            if !(kind.contains("BLOB")
                || kind.contains("BINARY")
                || kind == "BIT"
                || kind == "GEOMETRY")
            {
                return super::mysql::text(row, index);
            }
            let value = row.try_get_raw(index).map_err(DbError::from_sqlx)?;
            if sqlx::ValueRef::is_null(&value) {
                return Ok(None);
            }
            let bytes = <&[u8] as sqlx::Decode<sqlx::MySql>>::decode(value)
                .map_err(|error| DbError::Failed(error.to_string()))?;
            Ok(Some(if kind == "BIT" {
                bytes
                    .iter()
                    .fold(0u64, |n, byte| (n << 8) | u64::from(*byte))
                    .to_string()
            } else {
                let mut text = String::from("x'");
                for byte in bytes {
                    text.push_str(&format!("{byte:02X}"));
                }
                text.push('\'');
                text
            }))
        })
        .collect()
}

/// Fails to compile if the run stops being `Send`: the app runs it on the
/// database runtime. Calling sqlx through `RawSql::execute(conn)` instead of
/// `conn.execute(raw_sql)` is what broke it once, for MySQL only.
#[allow(dead_code)]
fn send_check(pool: &'static MySqlPool, statement: &'static str) {
    fn send<T: Send>(_: T) {}
    send(run(
        pool,
        statement,
        Output::Grid(1),
        Access::ReadOnly,
        None,
        None,
    ));
    send(kill_query(pool, statement));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_settings_count_as_writes() {
        assert!(changes_settings("SET GLOBAL max_connections = 200"));
        assert!(changes_settings("set  persist sort_buffer_size = 1"));
        assert!(changes_settings("set @@global.max_connections = 1"));
        assert!(changes_settings("set @@persist_only.x = 1"));
        assert!(!changes_settings("set @total = 3"));
        assert!(!changes_settings("set session sql_mode = ''"));
        assert!(!changes_settings("select 'set global'"));
    }
}
