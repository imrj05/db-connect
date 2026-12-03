//! Database access.
//!
//! GPUI's executors are not Tokio reactors, so every SQLx future is handed to
//! the Tokio runtime owned by [`runtime`]; see [`run`].

mod metadata;
mod postgres;
mod runtime;

pub use metadata::{Column, Table, TableKind};
pub use postgres::{ConfigError, Connection, ConnectionConfig, DbError};
pub use runtime::{run, spawn};
