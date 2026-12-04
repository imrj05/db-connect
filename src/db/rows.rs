//! Reading a table's rows for the data grid.
//!
//! Every value comes back as PostgreSQL's own text form (`::text`), so any
//! type, including arrays, JSON, ranges, and user-defined enums, displays the
//! way `psql` would show it, and NULL stays distinct from an empty string.
//!
//! The read runs inside a `READ ONLY` transaction that is always rolled back,
//! with a statement timeout, so opening a table can never change it or hang the
//! connection.

use std::time::Duration;

use sqlx::Row;

use super::{Column, Connection, DbError};

/// The rows of one table, as the grid shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSet {
    pub columns: Vec<Column>,
    /// One entry per row, one value per column; `None` is SQL NULL.
    pub rows: Vec<Vec<Option<String>>>,
    /// The table has more rows than were read.
    pub truncated: bool,
}

/// How long reading a table may take before the server cancels it.
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);

impl Connection {
    /// Reads up to `limit` rows of `schema.table`, in the server's order.
    pub async fn rows(&self, schema: &str, table: &str, limit: usize) -> Result<RowSet, DbError> {
        let columns = self.columns(schema, table).await?;
        let statement = select_statement(schema, table, &columns, limit);

        let mut transaction = self.pool().begin().await.map_err(DbError::from_sqlx)?;
        sqlx::query("set transaction read only")
            .execute(&mut *transaction)
            .await
            .map_err(DbError::from_sqlx)?;
        sqlx::query(&format!(
            "set local statement_timeout = {}",
            READ_TIMEOUT.as_millis()
        ))
        .execute(&mut *transaction)
        .await
        .map_err(DbError::from_sqlx)?;

        let fetched = sqlx::query(&statement)
            .fetch_all(&mut *transaction)
            .await
            .map_err(DbError::from_sqlx);
        // Nothing was written; ending the transaction either way is enough.
        let _ = transaction.rollback().await;

        let mut rows = fetched?
            .into_iter()
            .map(|row| {
                (0..columns.len())
                    .map(|index| row.try_get::<Option<String>, _>(index))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(DbError::from_sqlx)
            })
            .collect::<Result<Vec<_>, _>>()?;

        // One extra row was asked for, to learn whether there are more.
        let truncated = rows.len() > limit;
        rows.truncate(limit);

        Ok(RowSet {
            columns,
            rows,
            truncated,
        })
    }
}

/// Quotes an identifier the way PostgreSQL's `quote_ident` always would.
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `select "a"::text, "b"::text from "schema"."table" limit <limit + 1>`.
///
/// Names are quoted, never interpolated raw, and the limit is a number, so
/// nothing taken from the catalog can change the statement's shape.
pub fn select_statement(schema: &str, table: &str, columns: &[Column], limit: usize) -> String {
    let list = columns
        .iter()
        .map(|column| format!("{}::text", quote_ident(&column.name)))
        .collect::<Vec<_>>()
        .join(", ");

    // PostgreSQL accepts an empty select list (`select from t`).
    let select = if list.is_empty() {
        "select".to_string()
    } else {
        format!("select {list}")
    };

    format!(
        "{select} from {}.{} limit {}",
        quote_ident(schema),
        quote_ident(table),
        limit + 1
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str) -> Column {
        Column {
            name: name.to_string(),
            type_name: "text".to_string(),
            primary_key: false,
        }
    }

    #[test]
    fn identifiers_are_always_quoted() {
        assert_eq!(quote_ident("users"), r#""users""#);
        assert_eq!(quote_ident("Order Items"), r#""Order Items""#);
    }

    #[test]
    fn quotes_inside_identifiers_are_doubled() {
        assert_eq!(
            quote_ident(r#"a"; drop table x; --"#),
            r#""a""; drop table x; --""#
        );
    }

    #[test]
    fn select_casts_every_column_to_text_and_reads_one_extra_row() {
        let statement = select_statement("public", "users", &[column("id"), column("name")], 1000);
        assert_eq!(
            statement,
            r#"select "id"::text, "name"::text from "public"."users" limit 1001"#
        );
    }

    #[test]
    fn a_table_without_columns_still_selects_its_rows() {
        assert_eq!(
            select_statement("public", "empty", &[], 10),
            r#"select from "public"."empty" limit 11"#
        );
    }
}
