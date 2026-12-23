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

/// The statement that creates database `name`, as the confirmation shows it.
pub fn create_database_statement(name: &str) -> String {
    format!("create database {}", super::quote_ident(name))
}

/// [`create_database_statement`] as `engine` quotes the name.
pub fn create_database_statement_for(engine: super::Engine, name: &str) -> String {
    match engine {
        super::Engine::MySql | super::Engine::MariaDb => {
            format!("create database {}", super::mysql::quote(name))
        }
        _ => create_database_statement(name),
    }
}

impl Connection {
    /// Creates database `name` on this server, owned by this user. It runs on
    /// its own, outside a transaction, as PostgreSQL requires.
    pub async fn create_database(&self, name: &str) -> Result<(), DbError> {
        if name.trim().is_empty() {
            return Err(DbError::Failed("Name the database first.".into()));
        }
        let statement = create_database_statement_for(self.engine(), name);
        self.execute(&statement).await?;
        Ok(())
    }

    /// The server's client sessions, other than the one asking.
    pub async fn sessions(&self) -> Result<RowSet, DbError> {
        let sessions = if self.mysql().is_some() {
            super::mysql::SESSIONS
        } else {
            SESSIONS
        };
        let outcome = self
            .run_statements(&[sessions.to_string()], 10_000)
            .await
            .map_err(|error| DbError::Failed(error.message))?;
        outcome
            .result
            .ok_or_else(|| DbError::Failed("The server returned no sessions.".into()))
    }

    /// Ends session `pid`: its transaction rolls back and its client is
    /// disconnected. False when there was no such session to end.
    pub async fn terminate(&self, pid: i32) -> Result<bool, DbError> {
        if let Some(pool) = self.mysql() {
            // KILL ends the session and rolls back its transaction; an
            // unknown id is an error, "Unknown thread id".
            return match super::mysql::execute(pool, &format!("kill {pid}")).await {
                Ok(_) => Ok(true),
                Err(DbError::Failed(message)) if message.contains("Unknown thread") => Ok(false),
                Err(error) => Err(error),
            };
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_database_name_is_quoted() {
        assert_eq!(
            create_database_statement("reports"),
            r#"create database "reports""#
        );
        assert_eq!(
            create_database_statement(r#"Q4 "draft""#),
            r#"create database "Q4 ""draft""""#
        );
    }
}
