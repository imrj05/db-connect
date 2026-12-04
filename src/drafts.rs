//! Query drafts: the text of open query tabs, kept between launches.
//!
//! Drafts belong to a server and database, so reconnecting to the same one
//! brings its query tabs back with their text, and another database's don't
//! leak in. Nothing in a draft runs by itself: a restored tab waits for ⌘↵.
//!
//! All drafts live in one small `drafts.json` in the app's data folder,
//! rewritten whole (beside the old copy, then renamed over it) when they
//! change. A blank tab isn't saved, and closing a tab drops its draft.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::storage::{data_dir, write_atomically};

const FILE_NAME: &str = "drafts.json";

/// One query tab's text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// The tab's number, so "Query 3" comes back as "Query 3".
    pub number: usize,
    pub sql: String,
    /// The saved query the tab is linked to, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<u64>,
}

/// Every connection's drafts, and the file they live in.
#[derive(Debug, Default)]
pub struct Drafts {
    /// By `user@host:port/database`, in tab order.
    by_target: BTreeMap<String, Vec<Draft>>,
    /// `None` keeps drafts in memory only (no data folder).
    path: Option<PathBuf>,
}

fn key(server: &str, database: &str) -> String {
    format!("{server}/{database}")
}

impl Drafts {
    /// Reads the drafts in `dir`. A missing or unreadable file is no drafts;
    /// the next save replaces it.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        let by_target = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            by_target,
            path: Some(path),
        }
    }

    /// The drafts in the app's data folder, or in memory if there is none.
    pub fn open_default() -> Self {
        data_dir().map_or_else(Self::default, |dir| Self::open(&dir))
    }

    /// `server` / `database`'s drafts, in tab order.
    pub fn get(&self, server: &str, database: &str) -> &[Draft] {
        self.by_target
            .get(&key(server, database))
            .map_or(&[], Vec::as_slice)
    }

    /// Replaces `server` / `database`'s drafts with `drafts`, leaving out blank
    /// ones, and writes the file if anything changed. A write failure keeps
    /// them in memory: a draft that can't be saved must not stop the editor.
    pub fn set(&mut self, server: &str, database: &str, drafts: Vec<Draft>) {
        let drafts: Vec<Draft> = drafts
            .into_iter()
            .filter(|draft| !draft.sql.trim().is_empty())
            .collect();
        let key = key(server, database);
        let current = self.by_target.get(&key).map_or(&[][..], Vec::as_slice);
        if current == drafts.as_slice() {
            return;
        }
        if drafts.is_empty() {
            self.by_target.remove(&key);
        } else {
            self.by_target.insert(key, drafts);
        }
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Ok(text) = serde_json::to_string_pretty(&self.by_target) {
            let _ = write_atomically(path, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = "me@localhost:5432";

    fn draft(number: usize, sql: &str) -> Draft {
        Draft {
            number,
            sql: sql.to_string(),
            saved: None,
        }
    }

    #[test]
    fn drafts_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::open(dir.path());
        drafts.set(
            SERVER,
            "app",
            vec![draft(1, "select 1"), draft(3, "select 3")],
        );

        let reopened = Drafts::open(dir.path());
        assert_eq!(
            reopened.get(SERVER, "app"),
            [draft(1, "select 1"), draft(3, "select 3")]
        );
    }

    #[test]
    fn each_database_keeps_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::open(dir.path());
        drafts.set(SERVER, "app", vec![draft(1, "select 1")]);
        drafts.set(SERVER, "other", vec![draft(1, "select 2")]);
        assert_eq!(drafts.get(SERVER, "app"), [draft(1, "select 1")]);
        assert_eq!(drafts.get(SERVER, "other"), [draft(1, "select 2")]);
        assert!(drafts.get("you@elsewhere:5432", "app").is_empty());
    }

    #[test]
    fn blank_tabs_are_not_drafts() {
        let mut drafts = Drafts::default();
        drafts.set(SERVER, "app", vec![draft(1, "  \n"), draft(2, "select 2")]);
        assert_eq!(drafts.get(SERVER, "app"), [draft(2, "select 2")]);
    }

    #[test]
    fn no_tabs_left_removes_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::open(dir.path());
        drafts.set(SERVER, "app", vec![draft(1, "select 1")]);
        drafts.set(SERVER, "app", Vec::new());
        assert!(Drafts::open(dir.path()).get(SERVER, "app").is_empty());
        let text = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(!text.contains("app"));
    }

    #[test]
    fn an_unreadable_file_is_no_drafts() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "{broken").unwrap();
        assert!(Drafts::open(dir.path()).get(SERVER, "app").is_empty());
    }

    #[test]
    fn unchanged_drafts_are_not_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::open(dir.path());
        drafts.set(SERVER, "app", vec![draft(1, "select 1")]);
        let path = dir.path().join(FILE_NAME);
        fs::remove_file(&path).unwrap();
        drafts.set(SERVER, "app", vec![draft(1, "select 1")]);
        assert!(!path.exists());
    }
}
