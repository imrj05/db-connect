//! Running SQL typed in the editor.
//!
//! Every statement runs alone, in its own `READ ONLY` transaction with a
//! statement timeout, and that transaction is always rolled back. Alone
//! matters: in one shared transaction, `commit; insert …` would end the
//! read-only transaction and run the insert outside it. Statements are split
//! by [`crate::sql::statements`], and each piece is first described (prepared)
//! by the server, which refuses more than one command per prepared statement,
//! so a piece the splitter got wrong cannot smuggle a second command through.
//!
//! Writes are therefore refused by the database ("cannot execute INSERT in a
//! read-only transaction"), never by matching keywords here.
//!
//! Rows are read with the simple query protocol, which returns every value in
//! PostgreSQL's text form: any type shows as `psql` prints it, as in the grid.

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use sqlx::{Column as _, Either, Executor, Row, TypeInfo, ValueRef};

use super::{Column, Connection, DbError, RowSet, READ_TIMEOUT};

/// What a run produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryOutcome {
    /// The rows of the last statement that returns rows (`select`, `show`,
    /// `explain`, …), if any did.
    pub result: Option<RowSet>,
    /// How many statements ran.
    pub statements: usize,
    /// Rows the last statement reported as affected, for one with no rows.
    pub rows_affected: u64,
    pub elapsed: Duration,
}

/// A statement the server refused; the ones before it ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryError {
    /// 1-based, among the statements that were sent.
    pub statement: usize,
    pub total: usize,
    pub message: String,
}

impl std::fmt::Display for QueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.total > 1 {
            write!(
                f,
                "Statement {} of {}: {}",
                self.statement, self.total, self.message
            )
        } else {
            f.write_str(&self.message)
        }
    }
}

impl Connection {
    /// Runs `statements` in order, each in its own read-only transaction, and
    /// stops at the first error. Reads at most `limit` rows of a result.
    pub async fn run_statements(
        &self,
        statements: &[String],
        limit: usize,
    ) -> Result<QueryOutcome, QueryError> {
        let started = Instant::now();
        let mut outcome = QueryOutcome {
            result: None,
            statements: 0,
            rows_affected: 0,
            elapsed: Duration::ZERO,
        };

        for (index, statement) in statements.iter().enumerate() {
            let fail = |error: DbError| QueryError {
                statement: index + 1,
                total: statements.len(),
                message: describe_error(error),
            };
            let (result, rows_affected) = self.run_one(statement, limit).await.map_err(fail)?;
            if result.is_some() {
                outcome.result = result;
            }
            outcome.rows_affected = rows_affected;
            outcome.statements += 1;
        }

        outcome.elapsed = started.elapsed();
        Ok(outcome)
    }

    async fn run_one(
        &self,
        statement: &str,
        limit: usize,
    ) -> Result<(Option<RowSet>, u64), DbError> {
        let mut transaction = self.pool().begin().await.map_err(DbError::from_sqlx)?;
        sqlx::query("set transaction read only")
            .execute(&mut *transaction)
            .await
            .map_err(DbError::from_sqlx)?;
        sqlx::query(&format!(
            "set local statement_timeout = {}",
            READ_TIMEOUT.as_millis()
        ))
        .execute(&mut *transaction)
        .await
        .map_err(DbError::from_sqlx)?;

        let result = read(&mut transaction, statement, limit).await;
        let _ = transaction.rollback().await;
        result
    }
}

async fn read(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    statement: &str,
    limit: usize,
) -> Result<(Option<RowSet>, u64), DbError> {
    // Prepared first: one command only, and the columns even with no rows.
    let described = (&mut **transaction)
        .describe(statement)
        .await
        .map_err(DbError::from_sqlx)?;
    let columns: Vec<Column> = described
        .columns()
        .iter()
        .map(|column| {
            let type_name = column.type_info().name().to_lowercase();
            Column {
                name: column.name().to_string(),
                sql_type: type_name.clone(),
                type_name,
                primary_key: false,
            }
        })
        .collect();

    let mut rows = Vec::new();
    let mut rows_affected = 0;
    let mut truncated = false;
    {
        let mut stream = sqlx::raw_sql(statement).fetch_many(&mut **transaction);
        while let Some(item) = stream.next().await {
            match item.map_err(DbError::from_sqlx)? {
                Either::Left(done) => rows_affected = done.rows_affected(),
                Either::Right(row) => {
                    if rows.len() == limit {
                        // More than the limit: stop reading; the rollback ends it.
                        truncated = true;
                        break;
                    }
                    let values = (0..row.len())
                        .map(|index| {
                            let value = row.try_get_raw(index).map_err(DbError::from_sqlx)?;
                            if value.is_null() {
                                return Ok(None);
                            }
                            Ok(Some(match value.as_str() {
                                Ok(text) => text.to_string(),
                                Err(_) => "(binary value)".to_string(),
                            }))
                        })
                        .collect::<Result<Vec<_>, DbError>>()?;
                    rows.push(values);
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

/// The server's message on its own: "The connection failed:" would be wrong
/// here, since the connection is fine and the statement is what failed.
fn describe_error(error: DbError) -> String {
    match error {
        DbError::Failed(message) => message,
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_name_the_statement_when_there_are_several() {
        let error = QueryError {
            statement: 2,
            total: 3,
            message: "syntax error at or near \"selec\"".to_string(),
        };
        assert_eq!(
            error.to_string(),
            "Statement 2 of 3: syntax error at or near \"selec\""
        );
    }

    #[test]
    fn a_single_statement_error_is_just_the_message() {
        let error = QueryError {
            statement: 1,
            total: 1,
            message: "relation \"nope\" does not exist".to_string(),
        };
        assert_eq!(error.to_string(), "relation \"nope\" does not exist");
    }

    #[test]
    fn server_messages_lose_the_connection_prefix() {
        assert_eq!(describe_error(DbError::Failed("boom".to_string())), "boom");
        assert!(describe_error(DbError::Timeout(Duration::from_secs(1))).contains("timed out"));
    }
}
