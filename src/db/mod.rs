//! Database access.
//!
//! GPUI's executors are not Tokio reactors, so every SQLx future is handed to
//! the Tokio runtime owned by [`runtime`]; see [`run`].

mod metadata;
mod postgres;
mod query;
mod rows;
mod runtime;

pub use metadata::{Column, Table, TableColumns, TableKind, CATALOG_COLUMN_LIMIT};
pub use postgres::{ConfigError, Connection, ConnectionConfig, DbError};
pub use query::{QueryError, QueryOutcome};
pub use rows::{
    escape_like, quote_ident, select_statement, where_clause, Condition, Operator, RowSet,
    WhereClause, READ_TIMEOUT,
};
pub use runtime::{run, spawn};
