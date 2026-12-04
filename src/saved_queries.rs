//! Saved queries: named SQL kept for a server and database, listed in the
//! sidebar's Queries tab.
//!
//! Unlike a draft, a saved query outlives its tab: closing the tab keeps it,
//! and opening it again brings back the saved text. All saved queries live in
//! one `saved_queries.json` in the app's data folder, rewritten whole (beside
//! the old copy, then renamed over it) on every change.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::storage::{data_dir, write_atomically};

const FILE_NAME: &str = "saved_queries.json";

/// The longest name a suggested name gets, in characters.
const SUGGESTED_NAME_LENGTH: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedQuery {
    /// Stable across renames; what a tab remembers.
    pub id: u64,
    pub name: String,
    pub sql: String,
    /// `user@host:port`.
    pub server: String,
    pub database: String,
}

/// A name to offer when a query is first saved: its first non-blank line,
/// shortened, or "Untitled query" for blank SQL.
pub fn suggested_name(sql: &str) -> String {
    let line = sql
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .trim_end_matches(';')
        .trim_end();
    if line.is_empty() {
        return "Untitled query".to_string();
    }
    if line.chars().count() <= SUGGESTED_NAME_LENGTH {
        return line.to_string();
    }
    let short: String = line.chars().take(SUGGESTED_NAME_LENGTH - 1).collect();
    format!("{}…", short.trim_end())
}

#[derive(Debug, Default)]
pub struct SavedQueries {
    /// In the order they were saved.
    queries: Vec<SavedQuery>,
    /// `None` keeps them in memory only (no data folder).
    path: Option<PathBuf>,
}

impl SavedQueries {
    /// Reads the saved queries in `dir`. A missing file is none saved yet.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        let queries = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            queries,
            path: Some(path),
        }
    }

    /// The saved queries in the app's data folder, or in memory if none.
    pub fn open_default() -> Self {
        data_dir().map_or_else(Self::default, |dir| Self::open(&dir))
    }

    pub fn get(&self, id: u64) -> Option<&SavedQuery> {
        self.queries.iter().find(|query| query.id == id)
    }

    /// `server` / `database`'s saved queries, by name (case-insensitive).
    pub fn for_target(&self, server: &str, database: &str) -> Vec<&SavedQuery> {
        let mut queries: Vec<&SavedQuery> = self
            .queries
            .iter()
            .filter(|query| query.server == server && query.database == database)
            .collect();
        queries.sort_by_key(|query| (query.name.to_lowercase(), query.id));
        queries
    }

    /// Saves new SQL under `name`, returning its id.
    pub fn add(&mut self, name: &str, sql: &str, server: &str, database: &str) -> u64 {
        let id = self.queries.iter().map(|query| query.id).max().unwrap_or(0) + 1;
        self.queries.push(SavedQuery {
            id,
            name: name.trim().to_string(),
            sql: sql.to_string(),
            server: server.to_string(),
            database: database.to_string(),
        });
        self.save();
        id
    }

    /// Replaces a saved query's SQL. False when it no longer exists.
    pub fn update_sql(&mut self, id: u64, sql: &str) -> bool {
        self.change(id, |query| query.sql = sql.to_string())
    }

    /// Renames a saved query. A blank name is refused.
    pub fn rename(&mut self, id: u64, name: &str) -> bool {
        let name = name.trim();
        !name.is_empty() && self.change(id, |query| query.name = name.to_string())
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.queries.len();
        self.queries.retain(|query| query.id != id);
        let removed = self.queries.len() != before;
        if removed {
            self.save();
        }
        removed
    }

    fn change(&mut self, id: u64, change: impl FnOnce(&mut SavedQuery)) -> bool {
        let Some(query) = self.queries.iter_mut().find(|query| query.id == id) else {
            return false;
        };
        change(query);
        self.save();
        true
    }

    /// A write failure keeps the change in memory for this session.
    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Ok(text) = serde_json::to_string_pretty(&self.queries) {
            let _ = write_atomically(path, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = "me@localhost:5432";

    #[test]
    fn saved_queries_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let mut saved = SavedQueries::open(dir.path());
        let id = saved.add("Orders today", "select 1", SERVER, "app");

        let reopened = SavedQueries::open(dir.path());
        let query = reopened.get(id).unwrap();
        assert_eq!(query.name, "Orders today");
        assert_eq!(query.sql, "select 1");
    }

    #[test]
    fn ids_stay_unique_after_a_removal() {
        let mut saved = SavedQueries::default();
        let first = saved.add("a", "select 1", SERVER, "app");
        let second = saved.add("b", "select 2", SERVER, "app");
        saved.remove(first);
        let third = saved.add("c", "select 3", SERVER, "app");
        assert_ne!(third, second);
    }

    #[test]
    fn each_database_lists_its_own_by_name() {
        let mut saved = SavedQueries::default();
        saved.add("zeta", "select 1", SERVER, "app");
        saved.add("Alpha", "select 2", SERVER, "app");
        saved.add("beta", "select 3", SERVER, "other");
        let names: Vec<_> = saved
            .for_target(SERVER, "app")
            .iter()
            .map(|query| query.name.as_str())
            .collect();
        assert_eq!(names, ["Alpha", "zeta"]);
    }

    #[test]
    fn update_rename_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let mut saved = SavedQueries::open(dir.path());
        let id = saved.add("a", "select 1", SERVER, "app");
        assert!(saved.update_sql(id, "select 2"));
        assert!(saved.rename(id, "  b  "));
        assert!(!saved.rename(id, "   "), "a blank name is refused");
        let reopened = SavedQueries::open(dir.path());
        assert_eq!(reopened.get(id).unwrap().sql, "select 2");
        assert_eq!(reopened.get(id).unwrap().name, "b");

        assert!(saved.remove(id));
        assert!(!saved.update_sql(id, "select 3"));
        assert!(SavedQueries::open(dir.path()).get(id).is_none());
    }

    #[test]
    fn names_are_suggested_from_the_first_line() {
        assert_eq!(
            suggested_name("\n  select * from orders;\n"),
            "select * from orders"
        );
        assert_eq!(suggested_name("  "), "Untitled query");
        let long = format!("select {}", "x".repeat(60));
        let name = suggested_name(&long);
        assert_eq!(name.chars().count(), SUGGESTED_NAME_LENGTH);
        assert!(name.ends_with('…'));
    }
}
