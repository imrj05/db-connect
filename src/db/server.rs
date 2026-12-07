//! The server's sessions, for the Process List: who is connected and what
//! they run, and ending one.

use super::{Connection, DbError, RowSet};

/// One row per client session, oldest query first. The columns are the
/// Process List's, in its order; `pid` comes first, for Kill.
const SESSIONS: &str = "select pid, usename as user, datname as database, \
     application_name as application, \
     coalesce(client_addr::text, 'local') as client, state, \
     to_char(now() - query_start, 'HH24:MI:SS') as running_for, \
     wait_event_type as waiting, query \
     from pg_stat_activity \
     where backend_type = 'client backend' and pid <> pg_backend_pid() \
     order by query_start nulls last";

impl Connection {
    /// The server's client sessions, other than the one asking.
    pub async fn sessions(&self) -> Result<RowSet, DbError> {
        let outcome = self
            .run_statements(&[SESSIONS.to_string()], 10_000)
            .await
            .map_err(|error| DbError::Failed(error.message))?;
        outcome
            .result
            .ok_or_else(|| DbError::Failed("The server returned no sessions.".into()))
    }

    /// Ends session `pid`: its transaction rolls back and its client is
    /// disconnected. False when there was no such session to end.
    pub async fn terminate(&self, pid: i32) -> Result<bool, DbError> {
        let outcome = self
            .run_statements(&[format!("select pg_terminate_backend({pid})")], 1)
            .await
            .map_err(|error| DbError::Failed(error.message))?;
        let ended = outcome
            .result
            .and_then(|set| set.rows.into_iter().next())
            .and_then(|row| row.into_iter().next().flatten());
        Ok(ended.as_deref() == Some("t"))
    }
}
