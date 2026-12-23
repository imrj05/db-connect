//! Changing a table's columns from the Structure view.
//!
//! A column edit becomes the `ALTER TABLE` statements that make the column
//! match the edit, and nothing else: an unchanged field writes nothing. Names
//! are quoted as identifiers and comments as string literals; the type and the
//! default are SQL the person typed (`numeric(12,2)`, `now()`), so they are
//! written as they are and the server parses them. All of a commit's
//! statements run in one transaction, as PostgreSQL's DDL is transactional:
//! if one fails, the table is left as it was.

use super::{quote_ident, Access, Connection, DbError, StructureColumn};

/// A column as the Structure editor holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnDraft {
    pub name: String,
    /// SQL, as typed: `text`, `numeric(12,2)`, `public.mood`.
    pub type_name: String,
    pub nullable: bool,
    /// An SQL expression, as typed; `None` for no default.
    pub default: Option<String>,
    pub comment: Option<String>,
}

impl From<&StructureColumn> for ColumnDraft {
    fn from(column: &StructureColumn) -> Self {
        Self {
            name: column.name.clone(),
            type_name: column.type_name.clone(),
            nullable: column.nullable,
            default: column.default.clone(),
            comment: column.comment.clone(),
        }
    }
}

/// The statements that turn `before` into `after` on `schema.table`, or that
/// add `after` when `before` is `None` (a new column).
///
/// For an existing column the type, nullability, default and comment change
/// first, under the old name, and the rename comes last.
pub fn alter_column(
    schema: &str,
    table: &str,
    before: Option<&ColumnDraft>,
    after: &ColumnDraft,
) -> Vec<String> {
    let relation = format!("{}.{}", quote_ident(schema), quote_ident(table));
    let alter = format!("alter table {relation}");
    let mut statements = Vec::new();
    let comment = |column: &str, comment: &Option<String>| {
        format!(
            "comment on column {relation}.{} is {}",
            quote_ident(column),
            comment
                .as_deref()
                .map_or_else(|| "null".to_string(), literal)
        )
    };

    let Some(before) = before else {
        let mut add = format!(
            "{alter} add column {} {}",
            quote_ident(&after.name),
            after.type_name.trim()
        );
        if !after.nullable {
            add.push_str(" not null");
        }
        if let Some(default) = &after.default {
            add.push_str(&format!(" default {}", default.trim()));
        }
        statements.push(add);
        if after.comment.is_some() {
            statements.push(comment(&after.name, &after.comment));
        }
        return statements;
    };

    let column = format!("{alter} alter column {}", quote_ident(&before.name));
    if after.type_name.trim() != before.type_name {
        statements.push(format!("{column} type {}", after.type_name.trim()));
    }
    if after.nullable != before.nullable {
        statements.push(if after.nullable {
            format!("{column} drop not null")
        } else {
            format!("{column} set not null")
        });
    }
    if after.default != before.default {
        statements.push(match &after.default {
            Some(default) => format!("{column} set default {}", default.trim()),
            None => format!("{column} drop default"),
        });
    }
    if after.comment != before.comment {
        statements.push(comment(&before.name, &after.comment));
    }
    if after.name != before.name {
        statements.push(format!(
            "{alter} rename column {} to {}",
            quote_ident(&before.name),
            quote_ident(&after.name)
        ));
    }
    statements
}

/// A new index as the Index editor holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexDraft {
    /// Empty: named after the table and its columns, `orders_customer_id_idx`.
    pub name: String,
    /// Column names, in index order.
    pub columns: Vec<String>,
    pub unique: bool,
    /// The access method: `btree`, `hash`, `gin`, …
    pub method: String,
    /// A partial index's predicate, SQL as typed.
    pub condition: Option<String>,
}

impl IndexDraft {
    /// The name the index gets: the one typed, or one made from the table and
    /// columns as PostgreSQL would choose (`_key` for unique, else `_idx`).
    pub fn index_name(&self, table: &str) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        let suffix = if self.unique { "key" } else { "idx" };
        format!("{table}_{}_{suffix}", self.columns.join("_"))
    }
}

/// The statement that adds `index` to `schema.table`.
pub fn create_index(schema: &str, table: &str, index: &IndexDraft) -> String {
    let columns: Vec<String> = index
        .columns
        .iter()
        .map(|column| quote_ident(column))
        .collect();
    let mut statement = format!(
        "create {}index {} on {}.{} using {} ({})",
        if index.unique { "unique " } else { "" },
        quote_ident(&index.index_name(table)),
        quote_ident(schema),
        quote_ident(table),
        quote_ident(index.method.trim()),
        columns.join(", ")
    );
    if let Some(condition) = &index.condition {
        statement.push_str(&format!(" where {}", condition.trim()));
    }
    statement
}

/// The statement that drops the index `name` in `schema`.
pub fn drop_index(schema: &str, name: &str) -> String {
    format!("drop index {}.{}", quote_ident(schema), quote_ident(name))
}

/// `text` as an SQL string literal.
fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

impl Connection {
    /// PostgreSQL and SQLite DDL are transactional. MySQL and MariaDB implicitly commit,
    /// so each confirmation must cover exactly one prepared statement.
    pub async fn run_ddl(&self, statements: &[String]) -> Result<(), DbError> {
        if let Some(pool) = self.sqlite() {
            // The index editor supplies quoted CREATE / DROP INDEX statements.
            // Column rebuilds use apply_sqlite_plan instead.
            let mut tx = pool.begin().await.map_err(DbError::from_sqlx)?;
            for statement in statements {
                sqlx::query(statement)
                    .execute(&mut *tx)
                    .await
                    .map_err(DbError::from_sqlx)?;
            }
            super::sqlite_alter::check_foreign_keys(&mut tx).await?;
            return tx.commit().await.map_err(DbError::from_sqlx);
        }
        if let Some(pool) = self.mysql() {
            let [statement] = statements else {
                return Err(DbError::Failed(
                    "Confirm one schema change at a time.".into(),
                ));
            };
            return super::mysql::execute(pool, statement).await.map(|_| ());
        }
        let statements = statements.to_vec();
        self.read_transaction(Access::ReadWrite, None, async |tx| {
            // Sent as one prepared statement each, so a type or default
            // typed with a `;` in it fails rather than running a second one.
            for statement in &statements {
                sqlx::query(statement)
                    .execute(&mut **tx)
                    .await
                    .map_err(DbError::from_sqlx)?;
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total() -> ColumnDraft {
        ColumnDraft {
            name: "total".into(),
            type_name: "numeric(12,2)".into(),
            nullable: true,
            default: None,
            comment: None,
        }
    }

    #[test]
    fn an_unchanged_column_writes_nothing() {
        assert!(alter_column("public", "orders", Some(&total()), &total()).is_empty());
    }

    #[test]
    fn each_changed_field_becomes_its_own_statement_and_the_rename_comes_last() {
        let after = ColumnDraft {
            name: "grand total".into(),
            type_name: " numeric(14,2) ".into(),
            nullable: false,
            default: Some("0".into()),
            comment: Some("Owner's total".into()),
        };
        assert_eq!(
            alter_column("public", "orders", Some(&total()), &after),
            [
                "alter table \"public\".\"orders\" alter column \"total\" type numeric(14,2)",
                "alter table \"public\".\"orders\" alter column \"total\" set not null",
                "alter table \"public\".\"orders\" alter column \"total\" set default 0",
                "comment on column \"public\".\"orders\".\"total\" is 'Owner''s total'",
                "alter table \"public\".\"orders\" rename column \"total\" to \"grand total\"",
            ]
        );
    }

    #[test]
    fn clearing_fields_drops_them() {
        let before = ColumnDraft {
            nullable: false,
            default: Some("0".into()),
            comment: Some("x".into()),
            ..total()
        };
        assert_eq!(
            alter_column("s", "t", Some(&before), &total()),
            [
                "alter table \"s\".\"t\" alter column \"total\" drop not null",
                "alter table \"s\".\"t\" alter column \"total\" drop default",
                "comment on column \"s\".\"t\".\"total\" is null",
            ]
        );
    }

    #[test]
    fn a_new_column_is_one_add_and_its_comment() {
        let column = ColumnDraft {
            name: "note".into(),
            type_name: "text".into(),
            nullable: false,
            default: Some("''".into()),
            comment: Some("Free text".into()),
        };
        assert_eq!(
            alter_column("public", "orders", None, &column),
            [
                "alter table \"public\".\"orders\" add column \"note\" text not null default ''",
                "comment on column \"public\".\"orders\".\"note\" is 'Free text'",
            ]
        );
        assert_eq!(
            alter_column("public", "orders", None, &total()),
            ["alter table \"public\".\"orders\" add column \"total\" numeric(12,2)"]
        );
    }

    fn by_customer() -> IndexDraft {
        IndexDraft {
            name: String::new(),
            columns: vec!["customer_id".into(), "placed_at".into()],
            unique: false,
            method: "btree".into(),
            condition: None,
        }
    }

    #[test]
    fn an_index_is_named_on_the_chosen_columns() {
        assert_eq!(
            create_index("public", "orders", &by_customer()),
            "create index \"orders_customer_id_placed_at_idx\" on \"public\".\"orders\" \
             using \"btree\" (\"customer_id\", \"placed_at\")"
        );
        let unique = IndexDraft {
            name: " one per day ".into(),
            unique: true,
            condition: Some("status <> 'cancelled'".into()),
            ..by_customer()
        };
        assert_eq!(
            create_index("s", "t", &unique),
            "create unique index \"one per day\" on \"s\".\"t\" using \"btree\" \
             (\"customer_id\", \"placed_at\") where status <> 'cancelled'"
        );
        let IndexDraft { name, .. } = &unique;
        assert_eq!(name.trim(), unique.index_name("t"));
        assert_eq!(
            IndexDraft {
                name: String::new(),
                ..unique
            }
            .index_name("t"),
            "t_customer_id_placed_at_key"
        );
    }

    #[test]
    fn dropping_names_the_index_in_its_schema() {
        assert_eq!(
            drop_index("public", "orders_customer_idx"),
            "drop index \"public\".\"orders_customer_idx\""
        );
    }

    #[test]
    fn names_are_quoted_as_identifiers() {
        let after = ColumnDraft {
            name: "a\"b".into(),
            ..total()
        };
        assert_eq!(
            alter_column("s", "t", Some(&total()), &after),
            ["alter table \"s\".\"t\" rename column \"total\" to \"a\"\"b\""]
        );
    }
}
