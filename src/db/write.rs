//! Writing a table grid's pending edits.
//!
//! Each changed row becomes one `UPDATE … SET … WHERE key = …` whose values
//! are all bound parameters, sent as text and cast to the column's own type
//! (`$1::text::integer`), so whatever someone typed never becomes SQL text and
//! the server parses it exactly as `psql` would. Every statement must change
//! exactly one row, and all of them run in one transaction: one failure (a bad
//! value, a row that changed or vanished since it was read) rolls back every
//! one, and the edits stay pending.

use super::{quote_ident, Access, Connection, DbError};

/// One column's value, with the type to cast it to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellValue {
    pub column: String,
    /// The column's type as SQL writes it (`integer`, `public.mood`).
    pub sql_type: String,
    /// `None` is SQL NULL.
    pub value: Option<String>,
}

/// The new values for one row, found by its primary key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowUpdate {
    /// The row's primary key, as it was read.
    pub key: Vec<CellValue>,
    pub set: Vec<CellValue>,
}

/// An `UPDATE` and the values for its `$1`, `$2`, … parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateStatement {
    pub sql: String,
    pub values: Vec<Option<String>>,
}

/// The parameterised statement that writes `update` to `schema.table`.
pub fn update_statement(schema: &str, table: &str, update: &RowUpdate) -> UpdateStatement {
    let mut values = Vec::new();
    let mut placeholder = |cell: &CellValue| {
        values.push(cell.value.clone());
        format!("${}::text::{}", values.len(), cell.sql_type)
    };
    let set = update
        .set
        .iter()
        .map(|cell| format!("{} = {}", quote_ident(&cell.column), placeholder(cell)))
        .collect::<Vec<_>>()
        .join(", ");
    let key = update
        .key
        .iter()
        .map(|cell| format!("{} = {}", quote_ident(&cell.column), placeholder(cell)))
        .collect::<Vec<_>>()
        .join(" and ");
    UpdateStatement {
        sql: format!(
            "update {}.{} set {set} where {key}",
            quote_ident(schema),
            quote_ident(table)
        ),
        values,
    }
}

/// The same statement with its values written in, for a person to read
/// before confirming. Never sent to the server.
pub fn update_preview(schema: &str, table: &str, update: &RowUpdate) -> String {
    let pair = |cell: &CellValue| format!("{} = {}", quote_ident(&cell.column), literal(cell));
    let set: Vec<String> = update.set.iter().map(pair).collect();
    let key: Vec<String> = update.key.iter().map(pair).collect();
    format!(
        "update {}.{} set {} where {};",
        quote_ident(schema),
        quote_ident(table),
        set.join(", "),
        key.join(" and ")
    )
}

fn literal(cell: &CellValue) -> String {
    match &cell.value {
        Some(text) => format!("'{}'", text.replace('\'', "''")),
        None => "null".into(),
    }
}

/// Where the key in a refusal names the row: `id = 2`.
fn key_text(update: &RowUpdate) -> String {
    update
        .key
        .iter()
        .map(|cell| {
            format!(
                "{} = {}",
                cell.column,
                cell.value.as_deref().unwrap_or("NULL")
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl Connection {
    /// Writes every update to `schema.table` in one transaction, which
    /// commits only if each statement changed exactly one row. Returns how
    /// many rows changed.
    pub async fn update_rows(
        &self,
        schema: &str,
        table: &str,
        updates: &[RowUpdate],
    ) -> Result<u64, DbError> {
        self.read_transaction(Access::ReadWrite, None, async |tx| {
            for update in updates {
                let statement = update_statement(schema, table, update);
                let mut query = sqlx::query(&statement.sql);
                for value in statement.values {
                    query = query.bind(value);
                }
                let changed = query
                    .execute(&mut **tx)
                    .await
                    .map_err(DbError::from_sqlx)?
                    .rows_affected();
                if changed != 1 {
                    return Err(DbError::Refused(format!(
                        "The row where {} {}. Nothing was saved.",
                        key_text(update),
                        if changed == 0 {
                            "no longer exists"
                        } else {
                            "is not unique"
                        }
                    )));
                }
            }
            Ok(updates.len() as u64)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(column: &str, sql_type: &str, value: Option<&str>) -> CellValue {
        CellValue {
            column: column.into(),
            sql_type: sql_type.into(),
            value: value.map(str::to_string),
        }
    }

    fn update() -> RowUpdate {
        RowUpdate {
            key: vec![cell("id", "integer", Some("2"))],
            set: vec![
                cell("title", "text", Some("It's new")),
                cell("status", "public.order_status", None),
            ],
        }
    }

    #[test]
    fn values_are_bound_and_cast_to_each_columns_type() {
        let statement = update_statement("public", "orders", &update());
        assert_eq!(
            statement.sql,
            "update \"public\".\"orders\" set \"title\" = $1::text::text, \
             \"status\" = $2::text::public.order_status where \"id\" = $3::text::integer"
        );
        assert_eq!(
            statement.values,
            [Some("It's new".to_string()), None, Some("2".to_string())]
        );
    }

    #[test]
    fn a_composite_key_matches_every_key_column() {
        let mut update = update();
        update.key.push(cell("line", "smallint", Some("4")));
        let statement = update_statement("s", "order_items", &update);
        assert!(statement
            .sql
            .ends_with("where \"id\" = $3::text::integer and \"line\" = $4::text::smallint"));
        assert_eq!(statement.values.len(), 4);
    }

    #[test]
    fn identifiers_are_quoted() {
        let mut update = update();
        update.set[0].column = "odd \"name\"".into();
        let statement = update_statement("my schema", "t", &update);
        assert!(statement
            .sql
            .starts_with("update \"my schema\".\"t\" set \"odd \"\"name\"\"\" = $1"));
    }

    #[test]
    fn the_preview_writes_values_in_as_quoted_literals() {
        assert_eq!(
            update_preview("public", "orders", &update()),
            "update \"public\".\"orders\" set \"title\" = 'It''s new', \"status\" = null \
             where \"id\" = '2';"
        );
    }

    #[test]
    fn a_refusal_names_the_row_by_its_key() {
        assert_eq!(key_text(&update()), "id = 2");
    }
}
