//! Database access.
//!
//! GPUI's executors are not Tokio reactors, so every SQLx future is handed to
//! the Tokio runtime owned by [`runtime`]; see [`run`].

mod alter;
mod constraints;
mod create_table;
mod ddl;
mod engine;
mod metadata;
pub mod mongo;
pub mod mysql;
pub mod mysql_alter;
pub mod mysql_index;
mod mysql_query;
mod postgres;
mod query;
mod read;
pub mod redis;
mod rows;
mod runtime;
mod server;
pub mod sqlite;
pub mod sqlite_alter;
pub mod sqlite_index;
mod sqlite_query;
pub mod ssh;
pub mod url;
pub use server::{create_database_statement, create_database_statement_for};
mod write;

pub use alter::{alter_column, create_index, drop_index, ColumnDraft, IndexDraft};
pub use constraints::{Check, Trigger};
pub use create_table::{create_table_statement, quote_for, NewColumn};
pub use ddl::TableDdl;
pub use engine::{Capabilities, Engine};
pub use metadata::{
    Column, ForeignKey, Function, StructureColumn, Table, TableColumns, TableIndex, TableKind,
    CATALOG_COLUMN_LIMIT,
};
pub use postgres::{ConfigError, ConnectExtras, Connection, ConnectionConfig, DbError, TlsMode};
pub use query::{QueryError, QueryOutcome, StatementOutcome};
pub use read::{
    cancellable_read, set_statement_timeout, statement_timeout, Access, ReadCancellation,
    ReadHandle, READ_TIMEOUT,
};
pub use rows::{
    escape_like, quote_ident, select_statement, shown_columns, where_clause, Condition, Operator,
    PageRequest, RowCount, RowSet, RowSink, Sort, SortDirection, TablePage, WhereClause,
};
pub use runtime::{run, spawn};
pub use write::{
    delete_statement, insert_statement, preview, update_statement, CellValue, RowInsert, RowUpdate,
    TableChanges, WriteStatement,
};
