//! Defining a new table without writing SQL: the New Table dialog's columns
//! become one `CREATE TABLE`.
//!
//! The type and the default are SQL the person typed (`text`,
//! `numeric(12,2)`, `now()`), written as they are, so the server parses them
//! — the same rule the column editor follows. Names are quoted per engine,
//! and the primary key is a table constraint, so it can cover one column or
//! several.

use super::{quote_ident, Connection, DbError, Engine};

/// A column as the New Table dialog holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewColumn {
    pub name: String,
    /// SQL, as typed: `text`, `varchar(120)`, `numeric(12,2)`.
    pub type_name: String,
    /// False writes `not null`.
    pub nullable: bool,
    /// Part of the table's primary key.
    pub primary_key: bool,
    /// An SQL expression, as typed; `None` for no default.
    pub default: Option<String>,
}

/// Quotes `name` the way `engine` does: backticks for MySQL, double quotes
/// otherwise.
pub fn quote_for(engine: Engine, name: &str) -> String {
    match engine {
        Engine::MySql | Engine::MariaDb => super::mysql::quote(name),
        _ => quote_ident(name),
    }
}

/// The `CREATE TABLE` for `schema.table` with `columns`, as the confirmation
/// shows it. An empty `schema` leaves the table unqualified.
pub fn create_table_statement(
    engine: Engine,
    schema: &str,
    table: &str,
    columns: &[NewColumn],
) -> String {
    let named = |name: &str| quote_for(engine, name);
    let relation = if schema.trim().is_empty() {
        named(table)
    } else {
        format!("{}.{}", named(schema), named(table))
    };

    let mut lines: Vec<String> = columns
        .iter()
        .map(|column| {
            let mut clause = format!("{} {}", named(&column.name), column.type_name.trim());
            // A key column is never null: PostgreSQL and MySQL make it so, and
            // SQLite does not, so it is always written.
            if !column.nullable || column.primary_key {
                clause.push_str(" not null");
            }
            if let Some(default) = column.default.as_deref().map(str::trim) {
                if !default.is_empty() {
                    clause.push_str(" default ");
                    clause.push_str(default);
                }
            }
            clause
        })
        .collect();

    // One table constraint, so several columns can make up the key.
    let key: Vec<String> = columns
        .iter()
        .filter(|column| column.primary_key)
        .map(|column| named(&column.name))
        .collect();
    if !key.is_empty() {
        lines.push(format!("primary key ({})", key.join(", ")));
    }

    format!("create table {relation} (\n  {}\n)", lines.join(",\n  "))
}

impl Connection {
    /// Creates `schema.table` with `columns`, writing nothing else. It runs as
    /// one statement, so either the table exists afterwards or nothing changed.
    pub async fn create_table(
        &self,
        schema: &str,
        table: &str,
        columns: &[NewColumn],
    ) -> Result<(), DbError> {
        let statement = create_table_statement(self.engine(), schema, table, columns);
        self.run_ddl(&[statement]).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, type_name: &str) -> NewColumn {
        NewColumn {
            name: name.to_string(),
            type_name: type_name.to_string(),
            nullable: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_single_column_key_is_a_table_constraint() {
        let columns = [
            NewColumn {
                nullable: false,
                primary_key: true,
                ..column("id", "integer")
            },
            column("name", "text"),
        ];
        assert_eq!(
            create_table_statement(Engine::Postgres, "public", "orders", &columns),
            "create table \"public\".\"orders\" (\n  \"id\" integer not null,\n  \
             \"name\" text,\n  primary key (\"id\")\n)"
        );
    }

    #[test]
    fn several_key_columns_are_one_constraint() {
        let columns = [
            NewColumn {
                primary_key: true,
                ..column("region", "text")
            },
            NewColumn {
                primary_key: true,
                ..column("code", "text")
            },
        ];
        let sql = create_table_statement(Engine::Postgres, "app", "rates", &columns);
        assert!(
            sql.ends_with("primary key (\"region\", \"code\")\n)"),
            "{sql}"
        );
    }

    #[test]
    fn a_default_is_written_as_typed() {
        let columns = [NewColumn {
            nullable: false,
            default: Some("now()".into()),
            ..column("created_at", "timestamptz")
        }];
        assert_eq!(
            create_table_statement(Engine::Postgres, "public", "t", &columns),
            "create table \"public\".\"t\" (\n  \"created_at\" timestamptz not null default now()\n)"
        );
    }

    #[test]
    fn a_key_column_is_written_not_null_even_when_nullable_is_ticked() {
        let columns = [NewColumn {
            nullable: true,
            primary_key: true,
            ..column("id", "integer")
        }];
        assert_eq!(
            create_table_statement(Engine::Sqlite, "main", "t", &columns),
            "create table \"main\".\"t\" (\n  \"id\" integer not null,\n  primary key (\"id\")\n)"
        );
    }

    #[test]
    fn mysql_is_quoted_with_backticks_and_names_its_database() {
        let columns = [column("id", "int")];
        assert_eq!(
            create_table_statement(Engine::MySql, "billing", "orders", &columns),
            "create table `billing`.`orders` (\n  `id` int\n)"
        );
    }

    #[test]
    fn a_quote_in_a_name_is_doubled() {
        let columns = [column(r#"a"b"#, "text")];
        assert_eq!(
            create_table_statement(Engine::Sqlite, "main", "t", &columns),
            "create table \"main\".\"t\" (\n  \"a\"\"b\" text\n)"
        );
    }

    #[test]
    fn an_empty_schema_leaves_the_table_unqualified() {
        let columns = [column("id", "int")];
        assert_eq!(
            create_table_statement(Engine::Postgres, "", "t", &columns),
            "create table \"t\" (\n  \"id\" int\n)"
        );
    }
}
