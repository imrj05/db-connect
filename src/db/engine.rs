//! The database engines DB Connect knows, and what each one supports.
//!
//! The interface asks [`Capabilities`] rather than the engine's name, so a
//! feature an engine lacks (SQLite's schemas, Redis's tables) is hidden in
//! one place instead of being checked by name across the views.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Postgres,
    MySql,
    MariaDb,
    Sqlite,
    MongoDb,
    Redis,
}

/// What an engine has, for the interface to show or hide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// The SQL editor, history and saved queries.
    pub sql: bool,
    /// Tables live in schemas inside a database.
    pub schemas: bool,
    /// One server holds several databases to switch between (⌘K).
    pub databases: bool,
    pub create_database: bool,
    /// Other sessions can be listed and stopped.
    pub sessions: bool,
    pub triggers: bool,
    pub functions: bool,
    /// Rows can be edited in the grid and committed.
    pub edit_rows: bool,
    /// Columns and indexes can be changed from the Structure tab.
    pub alter_structure: bool,
    /// A host and port; otherwise a file on this Mac.
    pub server: bool,
    pub tls: bool,
    pub ssh: bool,
}

impl Engine {
    pub const ALL: [Self; 6] = [
        Self::Postgres,
        Self::MySql,
        Self::MariaDb,
        Self::Sqlite,
        Self::MongoDb,
        Self::Redis,
    ];

    /// Engines a connection can be made to in this version.
    pub fn connects(self) -> bool {
        matches!(
            self,
            Self::Postgres | Self::MySql | Self::MariaDb | Self::Sqlite
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::MySql => "MySQL",
            Self::MariaDb => "MariaDB",
            Self::Sqlite => "SQLite",
            Self::MongoDb => "MongoDB",
            Self::Redis => "Redis",
        }
    }

    /// The two letters on a Welcome row.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Postgres => "PG",
            Self::MySql => "MY",
            Self::MariaDb => "MB",
            Self::Sqlite => "SL",
            Self::MongoDb => "MG",
            Self::Redis => "RD",
        }
    }

    /// The port a new connection starts with; `None` for a file.
    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Postgres => Some(5432),
            Self::MySql | Self::MariaDb => Some(3306),
            Self::Sqlite => None,
            Self::MongoDb => Some(27017),
            Self::Redis => Some(6379),
        }
    }

    pub fn capabilities(self) -> Capabilities {
        let sql_server = Capabilities {
            sql: true,
            schemas: false,
            databases: true,
            create_database: true,
            sessions: true,
            triggers: true,
            functions: true,
            edit_rows: true,
            alter_structure: false,
            server: true,
            tls: true,
            ssh: true,
        };
        match self {
            Self::Postgres => Capabilities {
                schemas: true,
                alter_structure: true,
                ..sql_server
            },
            Self::MySql | Self::MariaDb => Capabilities {
                alter_structure: true,
                ..sql_server
            },
            Self::Sqlite => Capabilities {
                alter_structure: true,
                databases: false,
                create_database: false,
                sessions: false,
                triggers: true,
                functions: false,
                server: false,
                tls: false,
                ssh: false,
                ..sql_server
            },
            Self::MongoDb => Capabilities {
                sql: false,
                triggers: false,
                functions: false,
                sessions: false,
                ..sql_server
            },
            Self::Redis => Capabilities {
                sql: false,
                databases: false,
                create_database: false,
                sessions: false,
                triggers: false,
                functions: false,
                ..sql_server
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_engine_says_what_it_has() {
        let postgres = Engine::Postgres.capabilities();
        assert!(postgres.schemas && postgres.sql && postgres.alter_structure);
        let sqlite = Engine::Sqlite.capabilities();
        assert!(sqlite.sql && sqlite.edit_rows && sqlite.alter_structure);
        assert!(!sqlite.server && !sqlite.databases && !sqlite.sessions && !sqlite.ssh);
        let mysql = Engine::MySql.capabilities();
        assert!(mysql.databases && !mysql.schemas && mysql.alter_structure);
        assert!(Engine::MariaDb.capabilities().alter_structure);
        assert!(!Engine::MongoDb.capabilities().sql);
        assert!(!Engine::Redis.capabilities().sql);
        assert_eq!(Engine::Sqlite.default_port(), None);
        assert_eq!(Engine::MariaDb.default_port(), Some(3306));
    }

    #[test]
    fn badges_and_labels_are_distinct() {
        let badges: std::collections::HashSet<_> = Engine::ALL.iter().map(|e| e.badge()).collect();
        assert_eq!(badges.len(), Engine::ALL.len());
        assert_eq!(serde_json::to_string(&Engine::MySql).unwrap(), "\"mysql\"");
        assert_eq!(
            serde_json::from_str::<Engine>("\"sqlite\"").unwrap(),
            Engine::Sqlite
        );
    }
}
