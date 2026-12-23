//! Writing a table grid's pending changes: edited rows and added ones.
//!
//! Each edited row becomes one `UPDATE … SET … WHERE key = …`, rows marked for
//! deletion one `DELETE … WHERE key IN (…)`, and each added row one `INSERT`
//! naming only the columns that were filled in, so the server fills the rest
//! from their defaults (a serial key, `now()`). They run in that order, so a
//! row can be deleted and one with the same key added in a single commit. Every value is
//! a bound parameter, sent as text and cast to the column's own type
//! (`$1::text::integer`), so whatever someone typed never becomes SQL text and
//! the server parses it exactly as `psql` would. NULL and a column's default
//! are the keywords `null` and `default`, never a value. Every statement must change
//! exactly the rows it names, and all of them run in one transaction: one failure (a bad
//! value, a row that changed or vanished since it was read) rolls back every
//! one, and the changes stay pending.

//!
//! SQLite has no casts of that kind and no `default` in an `UPDATE`: there a
//! value is a numbered parameter (`?1`) that SQLite converts by the column's
//! affinity, and setting a column back to its default is refused.

use super::{quote_ident, Access, Connection, DbError, Engine};

/// How a statement writes its parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dialect {
    /// `$1::text::integer`.
    Postgres,
    /// `?1`.
    Sqlite,
    /// `?`, in order, and names in backticks.
    MySql,
}

impl Dialect {
    fn of(engine: Engine) -> Self {
        match engine {
            Engine::Sqlite => Self::Sqlite,
            Engine::MySql | Engine::MariaDb => Self::MySql,
            _ => Self::Postgres,
        }
    }

    /// The `index`th parameter (1-based), for a column of `sql_type`.
    fn parameter(self, index: usize, sql_type: &str) -> String {
        match self {
            Self::Postgres => format!("${index}::text::{sql_type}"),
            Self::Sqlite => format!("?{index}"),
            Self::MySql => "?".to_string(),
        }
    }

    fn quote(self, name: &str) -> String {
        match self {
            Self::MySql => super::mysql::quote(name),
            _ => quote_ident(name),
        }
    }
}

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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowUpdate {
    /// The row's primary key, as it was read.
    pub key: Vec<CellValue>,
    pub set: Vec<CellValue>,
    /// Columns set back to their defaults.
    pub defaults: Vec<String>,
}

/// A new row: the columns filled in (a `None` value is NULL). The rest take
/// their defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowInsert {
    pub values: Vec<CellValue>,
}

/// Everything a commit writes to one table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableChanges {
    pub updates: Vec<RowUpdate>,
    /// The primary keys of rows to delete, as they were read.
    pub deletes: Vec<Vec<CellValue>>,
    pub inserts: Vec<RowInsert>,
}

impl TableChanges {
    pub fn is_empty(&self) -> bool {
        self.updates.is_empty() && self.deletes.is_empty() && self.inserts.is_empty()
    }

    /// How many rows the commit touches.
    pub fn rows(&self) -> usize {
        self.updates.len() + self.deletes.len() + self.inserts.len()
    }

    /// The statements a commit runs, in order: the updates, the delete, then
    /// the inserts.
    pub fn statements(&self, schema: &str, table: &str) -> Vec<WriteStatement> {
        self.statements_for(Engine::Postgres, schema, table)
    }

    /// [`Self::statements`] as `engine` writes them.
    pub fn statements_for(&self, engine: Engine, schema: &str, table: &str) -> Vec<WriteStatement> {
        let dialect = Dialect::of(engine);
        let updates = self
            .updates
            .iter()
            .map(|update| update_in(dialect, schema, table, update));
        let inserts = self
            .inserts
            .iter()
            .map(|insert| insert_in(dialect, schema, table, insert));
        let deletes =
            (!self.deletes.is_empty()).then(|| delete_in(dialect, schema, table, &self.deletes));
        updates.chain(deletes).chain(inserts).collect()
    }
}

/// A statement and the values for its `$1`, `$2`, … parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteStatement {
    pub sql: String,
    pub values: Vec<Option<String>>,
    /// For an update, the row it must find, as a refusal names it: `id = 2`.
    pub key: Option<String>,
    /// How many rows it must change, or nothing is saved.
    pub rows: u64,
}

/// The parameterised statement that writes `update` to `schema.table`.
pub fn update_statement(schema: &str, table: &str, update: &RowUpdate) -> WriteStatement {
    update_in(Dialect::Postgres, schema, table, update)
}

fn update_in(dialect: Dialect, schema: &str, table: &str, update: &RowUpdate) -> WriteStatement {
    let mut values = Vec::new();
    let set = update
        .set
        .iter()
        .map(|cell| {
            format!(
                "{} = {}",
                dialect.quote(&cell.column),
                value(dialect, &mut values, cell)
            )
        })
        .chain(
            update
                .defaults
                .iter()
                .map(|column| format!("{} = default", dialect.quote(column))),
        )
        .collect::<Vec<_>>()
        .join(", ");
    let mut placeholder = |cell: &CellValue| {
        values.push(cell.value.clone());
        dialect.parameter(values.len(), &cell.sql_type)
    };
    let key = update
        .key
        .iter()
        .map(|cell| format!("{} = {}", dialect.quote(&cell.column), placeholder(cell)))
        .collect::<Vec<_>>()
        .join(" and ");
    WriteStatement {
        sql: format!(
            "update {}.{} set {set} where {key}",
            dialect.quote(schema),
            dialect.quote(table)
        ),
        values,
        key: Some(key_text(&update.key)),
        rows: 1,
    }
}

/// The parameterised statement that deletes the rows with `keys` from
/// `schema.table`: `where "id" in (…)`, or a row comparison for a key of
/// several columns.
pub fn delete_statement(schema: &str, table: &str, keys: &[Vec<CellValue>]) -> WriteStatement {
    delete_in(Dialect::Postgres, schema, table, keys)
}

fn delete_in(
    dialect: Dialect,
    schema: &str,
    table: &str,
    keys: &[Vec<CellValue>],
) -> WriteStatement {
    let mut values = Vec::new();
    let columns: Vec<String> = keys
        .first()
        .map(|key| key.iter().map(|cell| dialect.quote(&cell.column)).collect())
        .unwrap_or_default();
    let rows: Vec<String> = keys
        .iter()
        .map(|key| {
            let row: Vec<String> = key
                .iter()
                .map(|cell| {
                    values.push(cell.value.clone());
                    dialect.parameter(values.len(), &cell.sql_type)
                })
                .collect();
            if row.len() == 1 {
                row[0].clone()
            } else {
                format!("({})", row.join(", "))
            }
        })
        .collect();
    let target = if columns.len() == 1 {
        columns[0].clone()
    } else {
        format!("({})", columns.join(", "))
    };
    WriteStatement {
        sql: format!(
            "delete from {}.{} where {target} in ({})",
            dialect.quote(schema),
            dialect.quote(table),
            rows.join(", ")
        ),
        values,
        key: None,
        rows: keys.len() as u64,
    }
}

/// The parameterised statement that adds `insert` to `schema.table`; with no
/// column filled in, a row of defaults.
pub fn insert_statement(schema: &str, table: &str, insert: &RowInsert) -> WriteStatement {
    insert_in(Dialect::Postgres, schema, table, insert)
}

fn insert_in(dialect: Dialect, schema: &str, table: &str, insert: &RowInsert) -> WriteStatement {
    let relation = format!("{}.{}", dialect.quote(schema), dialect.quote(table));
    if insert.values.is_empty() {
        return WriteStatement {
            sql: format!("insert into {relation} default values"),
            values: Vec::new(),
            key: None,
            rows: 1,
        };
    }
    let columns: Vec<String> = insert
        .values
        .iter()
        .map(|cell| dialect.quote(&cell.column))
        .collect();
    let mut values = Vec::new();
    let placeholders: Vec<String> = insert
        .values
        .iter()
        .map(|cell| value(dialect, &mut values, cell))
        .collect();
    WriteStatement {
        sql: format!(
            "insert into {relation} ({}) values ({})",
            columns.join(", "),
            placeholders.join(", ")
        ),
        values,
        key: None,
        rows: 1,
    }
}

/// A value to write: a parameter cast to the column's type, or the keyword
/// `null`, which needs no cast.
fn value(dialect: Dialect, values: &mut Vec<Option<String>>, cell: &CellValue) -> String {
    match &cell.value {
        Some(text) => {
            values.push(Some(text.clone()));
            dialect.parameter(values.len(), &cell.sql_type)
        }
        None => "null".into(),
    }
}

/// `statement` with each `$n::text` parameter replaced by its value as a
/// quoted literal (`'Ada'::text`), for a person to read or
/// copy. Made from the statement that is sent, so it can't differ from what
/// runs; it is never sent itself.
pub fn preview(statement: &WriteStatement) -> String {
    // One pass, left to right: a value written in is never read again, so
    // text like `$2::text` inside a value stays as typed.
    let mut preview = String::with_capacity(statement.sql.len());
    let mut rest = statement.sql.as_str();
    let mut next = 0;
    while let Some(at) = rest.find(['$', '?']) {
        if rest.as_bytes()[at] == b'?' {
            // SQLite's `?n`, or MySQL's `?`, which takes the next value.
            preview.push_str(&rest[..at]);
            let digits = rest[at + 1..]
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len() - at - 1);
            if digits == 0 {
                match statement.values.get(next) {
                    Some(value) => preview.push_str(&literal(value.as_deref())),
                    None => preview.push('?'),
                }
                next += 1;
                rest = &rest[at + 1..];
                continue;
            }
            match rest[at + 1..at + 1 + digits].parse::<usize>() {
                Ok(number) if (1..=statement.values.len()).contains(&number) => {
                    preview.push_str(&literal(statement.values[number - 1].as_deref()));
                    rest = &rest[at + 1 + digits..];
                }
                _ => {
                    preview.push('?');
                    rest = &rest[at + 1..];
                }
            }
            continue;
        }
        preview.push_str(&rest[..at]);
        let digits = rest[at + 1..]
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len() - at - 1);
        let number = rest[at + 1..at + 1 + digits].parse::<usize>().ok();
        let after = &rest[at + 1 + digits..];
        match (number, after.strip_prefix("::text")) {
            (Some(number), Some(after)) if (1..=statement.values.len()).contains(&number) => {
                preview.push_str(&literal(statement.values[number - 1].as_deref()));
                rest = after;
            }
            _ => {
                preview.push('$');
                rest = &rest[at + 1..];
            }
        }
    }
    preview.push_str(rest);
    preview + ";"
}

fn literal(value: Option<&str>) -> String {
    match value {
        Some(text) => format!("'{}'", text.replace('\'', "''")),
        None => "null".into(),
    }
}

/// Where the key in a refusal names the row: `id = 2`.
fn key_text(key: &[CellValue]) -> String {
    key.iter()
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

/// Why a statement that changed `changed` rows, not the ones it named,
/// stopped the commit.
fn refusal(statement: &WriteStatement, changed: u64) -> String {
    let what = match (&statement.key, changed) {
        (Some(key), 0) => format!("The row where {key} no longer exists"),
        (Some(key), _) => format!("The row where {key} is not unique"),
        (None, changed) if changed < statement.rows => format!(
            "{} of the {} rows to delete no longer exist",
            statement.rows - changed,
            statement.rows
        ),
        (None, changed) => format!(
            "The statement changed {changed} rows, not {}",
            statement.rows
        ),
    };
    format!("{what}. Nothing was saved.")
}

impl Connection {
    /// Writes `changes` to `schema.table` in one transaction, which commits
    /// only if each statement changed exactly one row. Returns how many rows
    /// were written.
    pub async fn write_changes(
        &self,
        schema: &str,
        table: &str,
        changes: &TableChanges,
    ) -> Result<u64, DbError> {
        let statements = changes.statements_for(self.engine(), schema, table);
        if let Some(pool) = self.mysql() {
            let mut tx = pool.begin().await.map_err(DbError::from_sqlx)?;
            for statement in &statements {
                let mut query = sqlx::query(&statement.sql);
                for value in &statement.values {
                    query = query.bind(value.clone());
                }
                // The driver asks for rows found, not only changed, so an
                // update to the same value still counts its row.
                let changed = query
                    .execute(&mut *tx)
                    .await
                    .map_err(DbError::from_sqlx)?
                    .rows_affected();
                if changed != statement.rows {
                    return Err(DbError::Refused(refusal(statement, changed)));
                }
            }
            tx.commit().await.map_err(DbError::from_sqlx)?;
            return Ok(statements.len() as u64);
        }
        if let Some(pool) = self.sqlite() {
            if changes
                .updates
                .iter()
                .any(|update| !update.defaults.is_empty())
            {
                return Err(DbError::Refused(
                    "SQLite can't set a column back to its default in an edit; type the value \
                     instead. Nothing was saved."
                        .to_string(),
                ));
            }
            let mut tx = pool.begin().await.map_err(DbError::from_sqlx)?;
            for statement in &statements {
                let mut query = sqlx::query(&statement.sql);
                for value in &statement.values {
                    query = query.bind(value.clone());
                }
                let changed = query
                    .execute(&mut *tx)
                    .await
                    .map_err(DbError::from_sqlx)?
                    .rows_affected();
                if changed != statement.rows {
                    // Dropping the transaction rolls it back.
                    return Err(DbError::Refused(refusal(statement, changed)));
                }
            }
            tx.commit().await.map_err(DbError::from_sqlx)?;
            return Ok(statements.len() as u64);
        }
        self.read_transaction(Access::ReadWrite, None, async |tx| {
            for statement in &statements {
                let mut query = sqlx::query(&statement.sql);
                for value in &statement.values {
                    query = query.bind(value.clone());
                }
                let changed = query
                    .execute(&mut **tx)
                    .await
                    .map_err(DbError::from_sqlx)?
                    .rows_affected();
                if changed != statement.rows {
                    return Err(DbError::Refused(refusal(statement, changed)));
                }
            }
            Ok(statements.len() as u64)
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

    #[test]
    fn sqlite_binds_numbered_parameters_without_casts() {
        let changes = TableChanges {
            updates: vec![RowUpdate {
                key: vec![cell("rowid", "", Some("7"))],
                set: vec![cell("name", "text", Some("It's"))],
                defaults: Vec::new(),
            }],
            deletes: vec![vec![cell("rowid", "", Some("8"))]],
            inserts: vec![RowInsert {
                values: vec![
                    cell("name", "text", Some("New")),
                    cell("note", "blob", None),
                ],
            }],
        };
        let statements = changes.statements_for(Engine::Sqlite, "main", "people");
        assert_eq!(
            statements[0].sql,
            "update \"main\".\"people\" set \"name\" = ?1 where \"rowid\" = ?2"
        );
        assert_eq!(
            statements[1].sql,
            "delete from \"main\".\"people\" where \"rowid\" in (?1)"
        );
        assert_eq!(
            statements[2].sql,
            "insert into \"main\".\"people\" (\"name\", \"note\") values (?1, null)"
        );
        assert_eq!(
            preview(&statements[0]),
            "update \"main\".\"people\" set \"name\" = 'It''s' where \"rowid\" = '7';"
        );
    }

    #[test]
    fn mysql_quotes_with_backticks_and_binds_in_order() {
        let changes = TableChanges {
            updates: vec![RowUpdate {
                key: vec![cell("id", "int", Some("2"))],
                set: vec![
                    cell("name", "varchar(100)", Some("It's")),
                    cell("email", "", None),
                ],
                defaults: vec!["credit".into()],
            }],
            deletes: vec![
                vec![cell("id", "int", Some("3"))],
                vec![cell("id", "int", Some("4"))],
            ],
            inserts: Vec::new(),
        };
        let statements = changes.statements_for(Engine::MySql, "shop", "customers");
        assert_eq!(
            statements[0].sql,
            "update `shop`.`customers` set `name` = ?, `email` = null, `credit` = default where `id` = ?"
        );
        assert_eq!(
            preview(&statements[0]),
            "update `shop`.`customers` set `name` = 'It''s', `email` = null, `credit` = default where `id` = '2';"
        );
        assert_eq!(
            statements[1].sql,
            "delete from `shop`.`customers` where `id` in (?, ?)"
        );
        assert_eq!(
            preview(&statements[1]),
            "delete from `shop`.`customers` where `id` in ('3', '4');"
        );
    }

    fn update() -> RowUpdate {
        RowUpdate {
            key: vec![cell("id", "integer", Some("2"))],
            set: vec![
                cell("title", "text", Some("It's new")),
                cell("status", "public.order_status", None),
            ],
            defaults: vec!["updated_at".into()],
        }
    }

    #[test]
    fn values_are_bound_and_cast_to_each_columns_type() {
        let statement = update_statement("public", "orders", &update());
        assert_eq!(
            statement.sql,
            "update \"public\".\"orders\" set \"title\" = $1::text::text, \
             \"status\" = null, \"updated_at\" = default where \"id\" = $2::text::integer"
        );
        assert_eq!(
            statement.values,
            [Some("It's new".to_string()), Some("2".to_string())]
        );
    }

    #[test]
    fn a_composite_key_matches_every_key_column() {
        let mut update = update();
        update.key.push(cell("line", "smallint", Some("4")));
        let statement = update_statement("s", "order_items", &update);
        assert!(statement
            .sql
            .ends_with("where \"id\" = $2::text::integer and \"line\" = $3::text::smallint"));
        assert_eq!(statement.values.len(), 3);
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
    fn the_preview_is_the_statement_with_its_values_written_in() {
        assert_eq!(
            preview(&update_statement("public", "orders", &update())),
            "update \"public\".\"orders\" set \"title\" = 'It''s new'::text, \
             \"status\" = null, \"updated_at\" = default where \"id\" = '2'::integer;"
        );
    }

    #[test]
    fn null_and_default_are_keywords_not_strings() {
        let update = RowUpdate {
            key: vec![cell("id", "integer", Some("1"))],
            set: vec![
                cell("note", "text", None),
                cell("word", "text", Some("NULL")),
            ],
            defaults: vec!["status".into()],
        };
        let statement = update_statement("s", "t", &update);
        assert_eq!(
            statement.sql,
            "update \"s\".\"t\" set \"note\" = null, \"word\" = $1::text::text, \
             \"status\" = default where \"id\" = $2::text::integer"
        );
        // The text NULL is a value; NULL and DEFAULT are never sent as one.
        assert_eq!(
            statement.values,
            [Some("NULL".to_string()), Some("1".to_string())]
        );
        assert_eq!(
            preview(&statement),
            "update \"s\".\"t\" set \"note\" = null, \"word\" = 'NULL'::text, \
             \"status\" = default where \"id\" = '1'::integer;"
        );
    }

    #[test]
    fn the_preview_matches_the_statement_for_every_parameter() {
        // Ten values, so `$1` and `$10` are both there.
        let update = RowUpdate {
            key: vec![cell("id", "integer", Some("7"))],
            set: (0..9)
                .map(|n| cell(&format!("c{n}"), "text", Some(&format!("v{n}"))))
                .collect(),
            ..RowUpdate::default()
        };
        let statement = update_statement("s", "t", &update);
        let preview = preview(&statement);
        let mut expected = statement.sql.clone();
        for (index, value) in statement.values.iter().enumerate().rev() {
            let value = value.as_deref().unwrap();
            expected = expected.replace(&format!("${}::text", index + 1), &format!("'{value}'"));
        }
        assert_eq!(preview, expected + ";");
        assert!(preview.contains("\"c8\" = 'v8'::text where \"id\" = '7'::integer"));
        assert!(!preview.contains('$'));
    }

    #[test]
    fn a_value_that_looks_like_a_parameter_stays_as_typed() {
        let mut update = update();
        update.set[0].value = Some("$2::text costs $5".into());
        let preview = preview(&update_statement("public", "orders", &update));
        assert!(
            preview.contains("\"title\" = '$2::text costs $5'::text"),
            "{preview}"
        );
        assert!(
            preview.ends_with("where \"id\" = '2'::integer;"),
            "{preview}"
        );
    }

    #[test]
    fn an_insert_names_only_the_filled_columns() {
        let insert = RowInsert {
            values: vec![
                cell("title", "text", Some("Lamp")),
                cell("price", "numeric", Some("9.5")),
                cell("note", "text", None),
            ],
        };
        let statement = insert_statement("public", "products", &insert);
        assert_eq!(
            statement.sql,
            "insert into \"public\".\"products\" (\"title\", \"price\", \"note\") \
             values ($1::text::text, $2::text::numeric, null)"
        );
        assert_eq!(
            statement.values,
            [Some("Lamp".to_string()), Some("9.5".to_string())]
        );
        assert_eq!(
            preview(&statement),
            "insert into \"public\".\"products\" (\"title\", \"price\", \"note\") \
             values ('Lamp'::text, '9.5'::numeric, null);"
        );
    }

    #[test]
    fn an_untouched_new_row_takes_every_default() {
        let statement = insert_statement("public", "products", &RowInsert::default());
        assert_eq!(
            statement.sql,
            "insert into \"public\".\"products\" default values"
        );
        assert!(statement.values.is_empty());
    }

    #[test]
    fn changes_run_updates_then_inserts() {
        let changes = TableChanges {
            updates: vec![update()],
            inserts: vec![RowInsert::default()],
            ..Default::default()
        };
        let statements = changes.statements("public", "orders");
        assert_eq!(changes.rows(), 2);
        assert!(statements[0].sql.starts_with("update "));
        assert_eq!(statements[0].key.as_deref(), Some("id = 2"));
        assert!(statements[1].sql.starts_with("insert "));
        assert!(TableChanges::default().is_empty());
    }

    #[test]
    fn marked_rows_become_one_delete_by_key() {
        let keys = vec![
            vec![cell("id", "integer", Some("2"))],
            vec![cell("id", "integer", Some("5"))],
        ];
        let statement = delete_statement("public", "orders", &keys);
        assert_eq!(
            statement.sql,
            "delete from \"public\".\"orders\" where \"id\" in ($1::text::integer, $2::text::integer)"
        );
        assert_eq!(statement.rows, 2);
        assert_eq!(
            preview(&statement),
            "delete from \"public\".\"orders\" where \"id\" in ('2'::integer, '5'::integer);"
        );
    }

    #[test]
    fn a_composite_key_deletes_by_row_comparison() {
        let keys = vec![vec![
            cell("order_id", "integer", Some("1")),
            cell("line", "smallint", Some("3")),
        ]];
        assert_eq!(
            delete_statement("s", "order_items", &keys).sql,
            "delete from \"s\".\"order_items\" where (\"order_id\", \"line\") \
             in (($1::text::integer, $2::text::smallint))"
        );
    }

    #[test]
    fn deletes_run_after_updates_and_before_inserts() {
        let changes = TableChanges {
            updates: vec![update()],
            deletes: vec![vec![cell("id", "integer", Some("9"))]],
            inserts: vec![RowInsert::default()],
        };
        let kinds: Vec<String> = changes
            .statements("public", "orders")
            .iter()
            .map(|statement| statement.sql.split(' ').next().unwrap().to_string())
            .collect();
        assert_eq!(kinds, ["update", "delete", "insert"]);
        assert_eq!(changes.rows(), 3);
    }

    #[test]
    fn refusals_say_which_rows_were_missing() {
        let keys = vec![
            vec![cell("id", "integer", Some("2"))],
            vec![cell("id", "integer", Some("5"))],
        ];
        let delete = delete_statement("public", "orders", &keys);
        assert_eq!(
            refusal(&delete, 1),
            "1 of the 2 rows to delete no longer exist. Nothing was saved."
        );
        let update = update_statement("public", "orders", &update());
        assert_eq!(
            refusal(&update, 0),
            "The row where id = 2 no longer exists. Nothing was saved."
        );
    }

    #[test]
    fn a_refusal_names_the_row_by_its_key() {
        assert_eq!(key_text(&update().key), "id = 2");
    }
}
