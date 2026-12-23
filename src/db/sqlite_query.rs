//! SQL from the editor, on a SQLite file.
//!
//! Each statement runs alone in its own transaction, as on PostgreSQL. A
//! read-only run also turns on `PRAGMA query_only` for the connection, so
//! SQLite itself refuses any write ("attempt to write a readonly database"),
//! and rolls back; that refusal is [`DbError::ReadOnly`], which the editor
//! turns into its question before running the statement again with writes.
//!
//! SQLite has no statement timeout of its own. A progress handler checks a
//! flag every few thousand steps of the statement, and the timeout or Cancel
//! sets it: SQLite then stops the statement, and its transaction rolls back.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use sqlx::sqlite::{Sqlite, SqlitePool, SqliteRow};
use sqlx::{Column as _, Connection as _, Decode, Either, Executor, Row, TypeInfo, ValueRef};

use super::query::Output;
use super::{Access, Column, DbError, ReadCancellation, RowSet};

/// The handler's flag: still running, asked to stop, or past the statement
/// (its commit or rollback must not be stopped).
const RUNNING: u8 = 0;
const STOP: u8 = 1;
const ENDING: u8 = 2;

/// How many SQLite steps between checks of the flag.
const CHECK_EVERY: i32 = 2_000;

/// Runs one statement for the editor or a read-only export.
pub(super) async fn run(
    pool: &SqlitePool,
    statement: &str,
    output: Output<'_>,
    access: Access,
    timeout: Option<Duration>,
    cancellation: Option<&mut ReadCancellation>,
) -> Result<(Option<RowSet>, u64), DbError> {
    let mut conn = pool.acquire().await.map_err(DbError::from_sqlx)?;
    let state = Arc::new(AtomicU8::new(RUNNING));
    {
        let state = state.clone();
        let mut handle = conn.lock_handle().await.map_err(DbError::from_sqlx)?;
        // `false` stops the statement.
        handle.set_progress_handler(CHECK_EVERY, move || state.load(Ordering::Relaxed) != STOP);
    }
    let read_only = access == Access::ReadOnly;
    let pragma = if read_only {
        "pragma query_only = on"
    } else {
        "pragma query_only = off"
    };
    let ready = sqlx::query(pragma).execute(&mut *conn).await;

    let mut stopped = None;
    let result = match ready {
        Err(error) => Err(DbError::from_sqlx(error)),
        Ok(_) => {
            let work = statement_in_transaction(&mut conn, statement, output, access, &state);
            let mut work = std::pin::pin!(work);
            let stop = |reason: DbError, stopped: &mut Option<DbError>| {
                if state
                    .compare_exchange(RUNNING, STOP, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
                {
                    *stopped = Some(reason);
                }
            };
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
                    stop(DbError::Cancelled, &mut stopped);
                    work.await
                }
                _ = late => {
                    stop(DbError::Timeout(timeout.unwrap_or_default()), &mut stopped);
                    work.await
                }
            }
        }
    };

    // The connection goes back to the pool as it came out.
    let _ = sqlx::query("pragma query_only = off")
        .execute(&mut *conn)
        .await;
    if let Ok(mut handle) = conn.lock_handle().await {
        handle.remove_progress_handler();
    }
    match (result, stopped) {
        (Err(_), Some(reason)) => Err(reason),
        (result, _) => result,
    }
}

async fn statement_in_transaction(
    conn: &mut sqlx::pool::PoolConnection<Sqlite>,
    statement: &str,
    output: Output<'_>,
    access: Access,
    state: &AtomicU8,
) -> Result<(Option<RowSet>, u64), DbError> {
    // VACUUM can't run inside a transaction; it is a write, so only a run
    // that may write gets this far with one.
    if access == Access::ReadWrite && starts_with_word(statement, "vacuum") {
        let read = read(conn, statement, output).await;
        state.store(ENDING, Ordering::Relaxed);
        return read;
    }
    let mut transaction = conn.begin().await.map_err(DbError::from_sqlx)?;
    let read = read(&mut transaction, statement, output).await;
    state.store(ENDING, Ordering::Relaxed);
    let end = match (access, &read) {
        (Access::ReadWrite, Ok(_)) => transaction.commit().await,
        _ => transaction.rollback().await,
    };
    read.and_then(|value| end.map(|()| value).map_err(DbError::from_sqlx))
}

fn starts_with_word(statement: &str, word: &str) -> bool {
    statement
        .trim_start()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(word))
}

async fn read(
    conn: &mut sqlx::SqliteConnection,
    statement: &str,
    mut output: Output<'_>,
) -> Result<(Option<RowSet>, u64), DbError> {
    // Prepared first, for the columns even with no rows.
    let described = (&mut *conn).describe(statement).await.map_err(refusal)?;
    let columns: Vec<Column> = described
        .columns()
        .iter()
        .map(|column| {
            let type_name = match column.type_info().name() {
                "NULL" => String::new(),
                name => name.to_lowercase(),
            };
            Column {
                name: column.name().to_string(),
                sql_type: type_name.clone(),
                type_name,
                primary_key: false,
            }
        })
        .collect();

    output.columns(&columns)?;
    let mut rows = Vec::new();
    let mut rows_affected = 0;
    let mut truncated = false;
    {
        let mut stream = sqlx::raw_sql(statement).fetch_many(&mut *conn);
        while let Some(item) = stream.next().await {
            match item.map_err(refusal)? {
                Either::Left(done) => rows_affected += done.rows_affected(),
                Either::Right(row) => {
                    if output.full(rows.len()) {
                        truncated = true;
                        break;
                    }
                    output.push(&mut rows, values(&row)?).await?;
                }
            }
        }
    }
    let result = (!columns.is_empty()).then_some(RowSet {
        columns,
        rows,
        truncated,
    });
    Ok((result, rows_affected))
}

/// SQLite's refusal to write under `query_only` is a read-only error, as
/// PostgreSQL's `25006` is.
fn refusal(error: sqlx::Error) -> DbError {
    if let sqlx::Error::Database(database) = &error {
        // SQLITE_READONLY and its extended codes.
        let readonly = database
            .code()
            .and_then(|code| code.parse::<i32>().ok())
            .is_some_and(|code| code & 0xff == 8);
        if readonly {
            return DbError::ReadOnly(database.message().to_string());
        }
    }
    DbError::from_sqlx(error)
}

/// A row's values as text: numbers as SQLite prints them, a blob as `x'…'`.
fn values(row: &SqliteRow) -> Result<Vec<Option<String>>, DbError> {
    (0..row.len())
        .map(|index| {
            let value = row.try_get_raw(index).map_err(DbError::from_sqlx)?;
            if value.is_null() {
                return Ok(None);
            }
            let kind = value.type_info().name().to_string();
            let text = match kind.as_str() {
                "INTEGER" => <i64 as Decode<Sqlite>>::decode(value).map(|n| n.to_string()),
                "REAL" => <f64 as Decode<Sqlite>>::decode(value).map(real),
                "BLOB" => <Vec<u8> as Decode<Sqlite>>::decode(value).map(|bytes| hex(&bytes)),
                _ => <String as Decode<Sqlite>>::decode(value),
            };
            text.map(Some)
                .map_err(|error| DbError::Failed(error.to_string()))
        })
        .collect()
}

/// A real as SQLite's `cast(… as text)` writes it: `99.0`, not `99`.
fn real(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2 + 3);
    text.push_str("x'");
    for byte in bytes {
        text.push_str(&format!("{byte:02X}"));
    }
    text.push('\'');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reals_and_blobs_read_as_sqlite_writes_them() {
        assert_eq!(real(99.0), "99.0");
        assert_eq!(real(10.5), "10.5");
        assert_eq!(hex(&[0xca, 0xfe]), "x'CAFE'");
    }

    #[test]
    fn vacuum_is_found_at_the_start_only() {
        assert!(starts_with_word("  VACUUM;", "vacuum"));
        assert!(!starts_with_word("select 'vacuum'", "vacuum"));
        assert!(!starts_with_word("vacuumed", "vacuum"));
    }
}
