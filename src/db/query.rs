//! Running SQL typed in the editor.
//!
//! Every statement runs alone, in its own transaction with a statement
//! timeout. Read-only runs use `READ ONLY` transactions that are always rolled
//! back; read-write runs (a window that allows writes, see
//! [`crate::profiles::WriteGuard`]) commit each statement that succeeds. Alone
//! matters: in one shared transaction, `commit; insert …` would end the
//! read-only transaction and run the insert outside it. Statements are split
//! by [`crate::sql::statements`], and each piece is first described (prepared)
//! by the server, which refuses more than one command per prepared statement,
//! so a piece the splitter got wrong cannot smuggle a second command through.
//!
//! In a read-only run, writes are therefore refused by the database ("cannot
//! execute INSERT in a read-only transaction"), never by matching keywords
//! here. [`QueryError::writes`] reports that refusal, so the caller can ask
//! before running the statement again with writes.
//!
//! Rows are read with the simple query protocol, which returns every value in
//! PostgreSQL's text form: any type shows as `psql` prints it, as in the grid.

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use sqlx::{Column as _, Either, Executor, Row, TypeInfo, ValueRef};

use super::{Access, Column, Connection, DbError, ReadCancellation, RowSet};

/// How one statement of a run went, for the Message view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementOutcome {
    /// The statement as sent.
    pub sql: String,
    /// Rows it returned, for one that returns rows.
    pub rows: Option<usize>,
    /// Rows it reported as changed, for one that doesn't.
    pub rows_affected: u64,
    pub elapsed: Duration,
    /// Why it failed; the statements after it were not sent.
    pub error: Option<String>,
}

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
    /// Each statement sent, in order.
    pub steps: Vec<StatementOutcome>,
}

/// A statement the server refused; the ones before it ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryError {
    /// 1-based, among the statements that were sent.
    pub statement: usize,
    pub total: usize,
    pub message: String,
    pub cancelled: bool,
    /// The server refused the statement because it writes and the run was
    /// read-only. The statements before it ran; it and the rest did not.
    pub writes: bool,
    /// The statements that ran before it, then it with its error.
    pub steps: Vec<StatementOutcome>,
}

impl std::fmt::Display for QueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.total > 1 && !self.cancelled {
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

impl QueryOutcome {
    /// Only offer a fresh read for one truncated SELECT, never the editor's
    /// current text, a batch, or DML with a RETURNING clause.
    pub fn export_sql(&self) -> Option<&str> {
        let [step] = self.steps.as_slice() else {
            return None;
        };
        (self.result.as_ref()?.truncated && exportable(&step.sql)).then_some(&step.sql)
    }
}

// Conservative eligibility check, not a substitute for a read-only transaction.
// Reject embedded separators even inside literals: dialects disagree on quoting.
fn exportable(sql: &str) -> bool {
    use crate::sql::{lex, TokenKind};
    let sql = sql.trim().trim_end_matches(';');
    if sql.contains(';') || sql.contains("/*!") || sql.contains("/*M!") {
        return false;
    }
    let mut tokens = lex(sql)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment));
    tokens
        .next()
        .is_some_and(|t| sql[t.range].eq_ignore_ascii_case("select"))
        && !tokens.any(|t| sql[t.range].eq_ignore_ascii_case("into"))
}

/// Editor reads keep a capped grid. Exports send each decoded row straight
/// to the file writer, including column metadata for an empty result.
pub(super) enum Output<'a> {
    Grid(usize),
    Export {
        sink: &'a mut dyn super::RowSink,
        count: usize,
    },
}

impl Output<'_> {
    pub(super) fn columns(&mut self, columns: &[Column]) -> Result<(), DbError> {
        if let Self::Export { sink, .. } = self {
            if columns.is_empty() {
                return Err(DbError::Failed(
                    "The query no longer returns columns.".into(),
                ));
            }
            sink.columns(columns).map_err(DbError::Failed)?;
        }
        Ok(())
    }

    pub(super) fn full(&self, count: usize) -> bool {
        matches!(self, Self::Grid(limit) if count == *limit)
    }

    pub(super) async fn push(
        &mut self,
        rows: &mut Vec<Vec<Option<String>>>,
        values: Vec<Option<String>>,
    ) -> Result<(), DbError> {
        match self {
            Self::Grid(_) => rows.push(values),
            Self::Export { sink, count } => {
                sink.row(&values).map_err(DbError::Failed)?;
                *count += 1;
                // A continuously ready row stream can starve the cancellation branch.
                if (*count).is_multiple_of(256) {
                    tokio::task::yield_now().await;
                }
            }
        }
        Ok(())
    }
}

impl Connection {
    pub(crate) async fn export_query(
        &self,
        sql: &str,
        mut cancellation: ReadCancellation,
        sink: &mut dyn super::RowSink,
    ) -> Result<(), DbError> {
        if cancellation.is_cancelled() {
            return Err(DbError::Cancelled);
        }
        if !exportable(sql) {
            return Err(DbError::Failed(
                "Only a single SELECT can be re-run for export.".into(),
            ));
        }
        let output = Output::Export { sink, count: 0 };
        let signal = Some(&mut cancellation);
        if let Some(pool) = self.sqlite() {
            super::sqlite_query::run(pool, sql, output, Access::ReadOnly, None, signal).await?;
        } else if let Some(pool) = self.mysql() {
            super::mysql_query::run(pool, sql, output, Access::ReadOnly, None, signal).await?;
        } else {
            self.read_transaction_with(Access::ReadOnly, None, signal, async move |tx| {
                read(tx, sql, output).await
            })
            .await?;
        }
        // A short final batch can finish before the driver observes cancellation.
        if cancellation.is_cancelled() {
            return Err(DbError::Cancelled);
        }
        Ok(())
    }

    /// Runs `statements` in order, each in its own read-only transaction, and
    /// stops at the first error. Reads at most `limit` rows of a result.
    pub async fn run_statements(
        &self,
        statements: &[String],
        limit: usize,
    ) -> Result<QueryOutcome, QueryError> {
        self.run_read(statements, limit, None, Access::ReadOnly)
            .await
    }

    /// Like [`Self::run_statements`], with a handle that can stop the whole
    /// run, and `access` saying whether statements may write and commit.
    pub async fn run_cancellable(
        &self,
        statements: &[String],
        limit: usize,
        cancellation: ReadCancellation,
        access: Access,
    ) -> Result<QueryOutcome, QueryError> {
        self.run_read(statements, limit, Some(cancellation), access)
            .await
    }

    async fn run_read(
        &self,
        statements: &[String],
        limit: usize,
        mut cancellation: Option<ReadCancellation>,
        access: Access,
    ) -> Result<QueryOutcome, QueryError> {
        let started = Instant::now();
        let mut outcome = QueryOutcome {
            result: None,
            statements: 0,
            rows_affected: 0,
            elapsed: Duration::ZERO,
            steps: Vec::new(),
        };

        for (index, statement) in statements.iter().enumerate() {
            let step_started = Instant::now();
            let read = if let Some(pool) = self.sqlite() {
                let timeout = self
                    .timeout_override()
                    .unwrap_or_else(super::read::statement_timeout);
                super::sqlite_query::run(
                    pool,
                    statement,
                    Output::Grid(limit),
                    access,
                    Some(timeout),
                    cancellation.as_mut(),
                )
                .await
            } else if let Some(pool) = self.mysql() {
                let timeout = self
                    .timeout_override()
                    .unwrap_or_else(super::read::statement_timeout);
                super::mysql_query::run(
                    pool,
                    statement,
                    Output::Grid(limit),
                    access,
                    Some(timeout),
                    cancellation.as_mut(),
                )
                .await
            } else {
                self.read_transaction(access, cancellation.as_mut(), async |tx| {
                    read(tx, statement, Output::Grid(limit)).await
                })
                .await
            };
            let (result, rows_affected) = match read {
                Ok(read) => read,
                Err(error) => {
                    let cancelled = matches!(error, DbError::Cancelled);
                    let writes =
                        access == Access::ReadOnly && matches!(error, DbError::ReadOnly(_));
                    let message = describe_error(error);
                    let mut steps = outcome.steps;
                    steps.push(StatementOutcome {
                        sql: statement.trim().to_string(),
                        rows: None,
                        rows_affected: 0,
                        elapsed: step_started.elapsed(),
                        error: Some(message.clone()),
                    });
                    return Err(QueryError {
                        statement: index + 1,
                        total: statements.len(),
                        cancelled,
                        writes,
                        message,
                        steps,
                    });
                }
            };
            outcome.steps.push(StatementOutcome {
                sql: statement.trim().to_string(),
                rows: result.as_ref().map(|set| set.rows.len()),
                rows_affected,
                elapsed: step_started.elapsed(),
                error: None,
            });
            if result.is_some() {
                outcome.result = result;
            }
            outcome.rows_affected = rows_affected;
            outcome.statements += 1;
        }

        outcome.elapsed = started.elapsed();
        Ok(outcome)
    }
}

async fn read(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    statement: &str,
    mut output: Output<'_>,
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

    output.columns(&columns)?;
    let mut rows = Vec::new();
    let mut rows_affected = 0;
    let mut truncated = false;
    {
        let mut stream = sqlx::raw_sql(statement).fetch_many(&mut **transaction);
        while let Some(item) = stream.next().await {
            match item.map_err(DbError::from_sqlx)? {
                Either::Left(done) => rows_affected = done.rows_affected(),
                Either::Right(row) => {
                    if output.full(rows.len()) {
                        // More than the limit: stop reading. The server has run
                        // the statement whole; the rollback or commit ends it.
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
                    output.push(&mut rows, values).await?;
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
        DbError::Failed(message) | DbError::ReadOnly(message) => message,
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
            cancelled: false,
            writes: false,
            steps: Vec::new(),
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
            cancelled: false,
            writes: false,
            steps: Vec::new(),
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
