//! Transactions shared by the SQL editor and table grid: read-only and rolled
//! back, or, for the editor where the window allows writes, committed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::{future, pin::pin, time::Duration};

use sqlx::{postgres::PgConnection, Connection as _, Postgres, Transaction};
use tokio::sync::oneshot;

use super::{Connection, DbError};

/// PostgreSQL's per-statement timeout for table reads and editor SQL, until
/// Settings says otherwise.
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// The timeout every connection uses unless it has its own: Settings' query
/// timeout, in milliseconds.
static STATEMENT_TIMEOUT_MS: AtomicU64 = AtomicU64::new(READ_TIMEOUT.as_millis() as u64);

/// Sets the statement timeout for reads from now on, on every connection.
pub fn set_statement_timeout(timeout: Duration) {
    STATEMENT_TIMEOUT_MS.store(timeout.as_millis().max(1) as u64, Ordering::Relaxed);
}

pub fn statement_timeout() -> Duration {
    Duration::from_millis(STATEMENT_TIMEOUT_MS.load(Ordering::Relaxed))
}

/// Dropping the handle (closing a tab or replacing a read) also requests cancellation.
pub struct ReadHandle(oneshot::Sender<()>);

/// The cancellation signal passed to the database runtime.
pub struct ReadCancellation(oneshot::Receiver<()>);

/// Creates a handle and the signal that its cancellation will wake.
pub fn cancellable_read() -> (ReadHandle, ReadCancellation) {
    let (sender, receiver) = oneshot::channel();
    (ReadHandle(sender), ReadCancellation(receiver))
}

/// What a transaction may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// `READ ONLY`, and rolled back: the server refuses any write.
    ReadOnly,
    /// Read-write, and committed when the statement succeeds.
    ReadWrite,
}

impl ReadHandle {
    pub fn cancel(self) {
        drop(self.0);
    }
}

impl ReadCancellation {
    /// Waits until the read is cancelled, or its handle dropped.
    pub(super) async fn wait(&mut self) {
        let _ = (&mut self.0).await;
    }

    /// Whether the read was cancelled, without waiting.
    pub(super) fn is_cancelled(&mut self) -> bool {
        !matches!(self.0.try_recv(), Err(oneshot::error::TryRecvError::Empty))
    }
}

impl Connection {
    /// A transaction whose statements stop after the statement timeout.
    pub(super) async fn read_transaction<T>(
        &self,
        access: Access,
        cancellation: Option<&mut ReadCancellation>,
        read: impl AsyncFnOnce(&mut Transaction<'_, Postgres>) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let timeout = self.timeout_override().unwrap_or_else(statement_timeout);
        self.read_transaction_with(access, Some(timeout), cancellation, read)
            .await
    }

    /// `timeout: None` lets statements run as long as they need, for an
    /// export; cancellation still stops them.
    pub(super) async fn read_transaction_with<T>(
        &self,
        access: Access,
        timeout: Option<Duration>,
        cancellation: Option<&mut ReadCancellation>,
        read: impl AsyncFnOnce(&mut Transaction<'_, Postgres>) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let pool = self.pool()?;
        let mut cancelled = pin!(async {
            let manual = async {
                match cancellation {
                    Some(signal) => {
                        let _ = (&mut signal.0).await;
                    }
                    None => future::pending::<()>().await,
                }
            };
            tokio::select! { _ = manual => {}, _ = pool.close_event() => {} }
        });
        let mut conn = tokio::select! {
            biased;
            _ = &mut cancelled => return Err(DbError::Cancelled),
            conn = pool.acquire() => conn.map_err(DbError::from_sqlx)?,
        };
        let mut target = None;
        tokio::select! {
            biased;
            _ = &mut cancelled => {},
            result = async {
                let (mut tx, identity) = prepare_read(&mut conn, access, timeout).await.map_err(DbError::from_sqlx)?;
                target = Some(identity);
                let result = read(&mut tx).await;
                let end = match (access, &result) {
                    (Access::ReadWrite, Ok(_)) => tx.commit().await,
                    _ => tx.rollback().await,
                };
                result.and_then(|value| end.map(|()| value).map_err(DbError::from_sqlx))
            } => return result,
        }
        let Some((pid, xact_start)) = target else {
            // No user SQL ran, but BEGIN may be on the wire and unacknowledged.
            // SQLx cannot reliably queue a rollback in that case.
            drop(conn.detach());
            return Err(DbError::Cancelled);
        };

        // SQLx 0.8 doesn't expose PostgreSQL's protocol CancelRequest. End this
        // checkout's backend using a separate connection as the same role, even
        // if all pool slots are busy. Unlike a statement cancel, termination
        // cannot miss a query just because it hasn't started executing yet.
        let stop = tokio::time::timeout(Duration::from_secs(5), async {
            let mut control = PgConnection::connect_with(&pool.connect_options()).await?;
            let terminated = sqlx::query_scalar::<_, bool>(
                "select pg_catalog.pg_terminate_backend(pid) from pg_catalog.pg_stat_activity
                 where pid = $1 and extract(epoch from xact_start)::text = $2
                   and usename = session_user and datname = current_database()",
            )
            .bind(pid)
            .bind(xact_start)
            .fetch_optional(&mut control)
            .await?;
            if terminated == Some(true) {
                // The signal was sent; confirm the backend is gone before
                // reporting success. Each check takes a fresh activity snapshot.
                while sqlx::query_scalar::<_, bool>(
                    "select exists (select from pg_catalog.pg_stat_activity where pid = $1)",
                )
                .bind(pid)
                .fetch_one(&mut control)
                .await?
                {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
            Ok::<_, sqlx::Error>(terminated)
        })
        .await;
        // The stopped checkout must never be returned to the pool, even if the
        // control connection failed. Detach and close the socket without flush.
        drop(conn.detach());
        match stop {
            Ok(Ok(Some(true))) => Err(DbError::Cancelled),
            _ => Err(DbError::Failed(
                "Stopped reading, but could not confirm the server stopped the query.".into(),
            )),
        }
    }
}

async fn prepare_read(
    conn: &mut PgConnection,
    access: Access,
    timeout: Option<Duration>,
) -> Result<(Transaction<'_, Postgres>, (i32, String)), sqlx::Error> {
    let mut tx = conn.begin().await?;
    let mode = match access {
        Access::ReadOnly => "set transaction read only",
        // Explicit, so a server whose default is read-only still refuses
        // loudly rather than this window believing it can write.
        Access::ReadWrite => "set transaction read write",
    };
    sqlx::query(mode).execute(&mut *tx).await?;
    // Zero turns the server's timeout off for this transaction.
    sqlx::query(&format!(
        "set local statement_timeout = {}",
        timeout.map_or(0, |timeout| timeout.as_millis())
    ))
    .execute(&mut *tx)
    .await?;

    // Track the transaction, not just a PID that a proxy or server
    // could have reassigned. Ordinary reads don't need pg_stat_activity.
    let target = sqlx::query_as(
        "select pg_catalog.pg_backend_pid(), extract(epoch from pg_catalog.transaction_timestamp())::text",
    )
    .fetch_one(&mut *tx)
    .await?;
    Ok((tx, target))
}
