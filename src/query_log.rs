//! Query history (design.md §15): every run, kept on disk between launches.
//!
//! Each run is one JSON line appended to `history.jsonl` in the app's data
//! folder, so recording a run never rewrites the file. Loading keeps the
//! newest [`LIMIT`] runs and skips lines it can't read, so a damaged line
//! loses that one entry, not the whole history. The file is rewritten only to
//! drop old entries or to clear it.
//!
//! What is stored: the SQL, the server (`user@host:port`), the database, when
//! it ran, how long it took, the row count, and the error if it failed. Never
//! the password, which the connection form never hands out.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::storage::{data_dir, write_atomically};

/// How many runs the history keeps.
pub const LIMIT: usize = 500;

const FILE_NAME: &str = "history.jsonl";

/// One run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryRecord {
    pub sql: String,
    /// `user@host:port`.
    pub server: String,
    pub database: String,
    /// Seconds since the Unix epoch.
    pub ran_at: u64,
    pub elapsed_ms: u64,
    /// Rows returned, when the last statement returned rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    /// The server's message, when it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl QueryRecord {
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// The first line of SQL that isn't blank, for a list row.
    pub fn headline(&self) -> &str {
        self.sql
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("")
    }
}

/// Seconds since the Unix epoch, now.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// "just now", "5 min ago", "3 h ago", "2 d ago": short enough for a 240px
/// sidebar, and no time zone to get wrong.
pub fn ago(ran_at: u64, now: u64) -> String {
    let seconds = now.saturating_sub(ran_at);
    match seconds {
        0..60 => "just now".to_string(),
        60..3_600 => format!("{} min ago", seconds / 60),
        3_600..86_400 => format!("{} h ago", seconds / 3_600),
        _ => format!("{} d ago", seconds / 86_400),
    }
}

/// The runs, newest first, and the file they live in.
#[derive(Debug, Default)]
pub struct QueryLog {
    /// Newest first.
    records: Vec<QueryRecord>,
    /// `None` keeps the history in memory only (no data folder, or tests).
    path: Option<PathBuf>,
}

impl QueryLog {
    /// Reads the history in `dir`. A missing or unreadable file is an empty
    /// history; the next run creates the file.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        let mut records: Vec<QueryRecord> = File::open(&path)
            .map(|file| {
                BufReader::new(file)
                    .lines()
                    .map_while(Result::ok)
                    .filter_map(|line| serde_json::from_str(&line).ok())
                    .collect()
            })
            .unwrap_or_default();
        records.reverse();

        let mut log = Self {
            records,
            path: Some(path),
        };
        if log.records.len() > LIMIT {
            log.records.truncate(LIMIT);
            log.rewrite();
        }
        log
    }

    /// The history in the app's data folder, or in memory if there is none.
    pub fn open_default() -> Self {
        data_dir().map_or_else(Self::default, |dir| Self::open(&dir))
    }

    /// Newest first.
    pub fn records(&self) -> &[QueryRecord] {
        &self.records
    }

    /// Records a run and appends it to the file. A write failure keeps it in
    /// memory: losing history must never stop a query.
    pub fn push(&mut self, record: QueryRecord) {
        if let Some(path) = &self.path {
            let _ = append(path, &record);
        }
        self.records.insert(0, record);
        if self.records.len() > LIMIT * 2 {
            // The file grows by appending; trim it now and then, not per run.
            self.records.truncate(LIMIT);
            self.rewrite();
        }
    }

    /// Forgets every run, on disk too.
    pub fn clear(&mut self) {
        self.records.clear();
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }

    /// Clears only the History tab's database; other windows keep their runs.
    pub(crate) fn clear_target(&mut self, server: &str, database: &str) {
        let before = self.records.len();
        self.records
            .retain(|record| record.server != server || record.database != database);
        if self.records.len() != before {
            self.rewrite();
        }
    }

    fn rewrite(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let mut text = String::new();
        for record in self.records.iter().rev() {
            if let Ok(line) = serde_json::to_string(record) {
                text.push_str(&line);
                text.push('\n');
            }
        }
        let _ = write_atomically(path, &text);
    }
}

fn append(path: &Path, record: &QueryRecord) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut line = serde_json::to_string(record).map_err(std::io::Error::other)?;
    line.push('\n');
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    // One write per line, so a line is never interleaved with another.
    file.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(sql: &str) -> QueryRecord {
        QueryRecord {
            sql: sql.to_string(),
            server: "me@localhost:5432".to_string(),
            database: "app".to_string(),
            ran_at: 100,
            elapsed_ms: 4,
            rows: Some(2),
            error: None,
        }
    }

    #[test]
    fn runs_survive_reopening_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = QueryLog::open(dir.path());
        log.push(record("select 1"));
        log.push(record("select 2"));

        let reopened = QueryLog::open(dir.path());
        let sql: Vec<_> = reopened.records().iter().map(|r| r.sql.as_str()).collect();
        assert_eq!(sql, ["select 2", "select 1"]);
    }

    #[test]
    fn a_damaged_line_loses_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = QueryLog::open(dir.path());
        log.push(record("select 1"));
        let path = dir.path().join(FILE_NAME);
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{not json\n").unwrap();
        drop(file);
        log.push(record("select 2"));

        assert_eq!(QueryLog::open(dir.path()).records().len(), 2);
    }

    #[test]
    fn keeps_the_newest_runs_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = QueryLog::open(dir.path());
        for index in 0..LIMIT + 5 {
            log.push(record(&format!("select {index}")));
        }
        let reopened = QueryLog::open(dir.path());
        assert_eq!(reopened.records().len(), LIMIT);
        assert_eq!(reopened.records()[0].sql, format!("select {}", LIMIT + 4));
        // Reopening trimmed the file, too.
        let lines = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(lines.lines().count(), LIMIT);
    }

    #[test]
    fn clear_forgets_everything() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = QueryLog::open(dir.path());
        log.push(record("select 1"));
        log.clear();
        assert!(log.records().is_empty());
        assert!(QueryLog::open(dir.path()).records().is_empty());
    }

    #[test]
    fn clearing_one_database_keeps_other_windows_history_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = QueryLog::open(dir.path());
        let app = record("select 1");
        let mut other_database = record("select 2");
        other_database.database = "other".into();
        let mut other_server = record("select 3");
        other_server.server = "me@remote:5432".into();
        log.push(app.clone());
        log.push(other_database.clone());
        log.push(other_server.clone());

        log.clear_target(&app.server, &app.database);
        let want = [other_server, other_database];
        assert_eq!(log.records(), want);
        assert_eq!(QueryLog::open(dir.path()).records(), want);
    }

    #[test]
    fn failures_keep_the_message_and_leave_out_rows() {
        let mut failed = record("selec 1");
        failed.rows = None;
        failed.error = Some("syntax error".to_string());
        let line = serde_json::to_string(&failed).unwrap();
        assert!(!line.contains("rows"));
        assert!(failed.failed());
        assert_eq!(serde_json::from_str::<QueryRecord>(&line).unwrap(), failed);
    }

    #[test]
    fn the_headline_is_the_first_real_line() {
        assert_eq!(record("\n  select *\n  from t").headline(), "select *");
        assert_eq!(record("   ").headline(), "");
    }

    #[test]
    fn ages_are_short() {
        assert_eq!(ago(100, 130), "just now");
        assert_eq!(ago(0, 300), "5 min ago");
        assert_eq!(ago(0, 3 * 3_600 + 5), "3 h ago");
        assert_eq!(ago(0, 2 * 86_400), "2 d ago");
        // A clock that went backwards isn't the future.
        assert_eq!(ago(500, 100), "just now");
    }
}
