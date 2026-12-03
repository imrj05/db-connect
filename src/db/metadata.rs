//! The database's structure: schemas, tables, and views.

use sqlx::{query_scalar, Row};

use super::{Connection, DbError};

/// A table or view inside a schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub schema: String,
    pub name: String,
    pub kind: TableKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableKind {
    BaseTable,
    View,
}

impl Connection {
    /// Lists the schemas a user would browse.
    ///
    /// PostgreSQL's own schemas (`pg_catalog`, `pg_toast`, and the rest of the
    /// `pg_` prefix) and `information_schema` are hidden: they are not part of
    /// the user's data.
    pub async fn schemas(&self) -> Result<Vec<String>, DbError> {
        query_scalar::<_, String>(
            "select nspname
             from pg_namespace
             where nspname <> 'information_schema'
               and nspname not like 'pg\\_%'
             order by nspname",
        )
        .fetch_all(self.pool())
        .await
        .map_err(DbError::from_sqlx)
    }

    /// Lists the tables and views in `schema`, ordered by name.
    pub async fn tables(&self, schema: &str) -> Result<Vec<Table>, DbError> {
        let rows = sqlx::query(
            "select table_name, table_type
             from information_schema.tables
             where table_schema = $1
             order by table_name",
        )
        .bind(schema)
        .fetch_all(self.pool())
        .await
        .map_err(DbError::from_sqlx)?;

        rows.into_iter()
            .map(|row| {
                let name: String = row.try_get("table_name").map_err(DbError::from_sqlx)?;
                let table_type: String = row.try_get("table_type").map_err(DbError::from_sqlx)?;

                Ok(Table {
                    schema: schema.to_string(),
                    name,
                    kind: if table_type == "VIEW" {
                        TableKind::View
                    } else {
                        TableKind::BaseTable
                    },
                })
            })
            .collect()
    }
}
