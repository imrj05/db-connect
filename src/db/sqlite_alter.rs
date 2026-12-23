//! SQLite column edits. The preview isn't an executable SQL input.

use std::sync::Arc;

use sqlx::{sqlite::SqliteConnectOptions, Connection as _, SqliteConnection, SqlitePool};

use super::{sqlite::quote, ColumnDraft, Connection, DbError};

fn failed(error: sqlx::Error) -> DbError {
    DbError::from_sqlx(error)
}

#[derive(Debug)]
pub struct Plan {
    statements: Vec<String>,
    schema_version: i64,
    database: Arc<SqliteConnectOptions>,
    rebuild: bool,
}

impl Plan {
    pub fn statements(&self) -> &[String] {
        &self.statements
    }
}

fn refused(reason: &str) -> DbError {
    DbError::Refused(reason.into())
}

fn complex() -> DbError {
    refused("This SQLite column definition is too complex to rebuild safely. Use the SQL editor.")
}

fn stale() -> DbError {
    refused("The SQLite schema or preview changed. Refresh the table and preview the edit again.")
}

fn pool(db: &Connection) -> Result<&SqlitePool, DbError> {
    db.sqlite()
        .ok_or_else(|| refused("This edit requires SQLite."))
}

async fn version(db: &mut SqliteConnection) -> Result<i64, DbError> {
    sqlx::query_scalar("PRAGMA main.schema_version")
        .fetch_one(db)
        .await
        .map_err(failed)
}

impl Connection {
    pub async fn sqlite_column_plan(
        &self,
        table: &str,
        before: Option<&ColumnDraft>,
        after: Option<&ColumnDraft>,
    ) -> Result<Plan, DbError> {
        let pool = pool(self)?;
        let mut tx = pool.begin().await.map_err(failed)?;
        let schema_version = version(&mut tx).await?;
        let sql: String = sqlx::query_scalar(
            "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name=? AND sql IS NOT NULL
             AND EXISTS (SELECT 1 FROM pragma_table_list WHERE schema='main' AND name=?1 AND type='table')"
        ).bind(table).fetch_optional(&mut *tx).await.map_err(failed)?
            .ok_or_else(|| refused("Choose an ordinary SQLite table."))?;
        if table.to_ascii_lowercase().starts_with("sqlite_") || table.contains('\0') {
            return Err(complex());
        }
        if let Some(new) = after {
            if new.name.trim().is_empty() || new.name.contains('\0') || new.comment.is_some() {
                return Err(refused("Provide a column name without NUL characters. SQLite doesn't support column comments."));
            }
        }
        let alter = format!("ALTER TABLE main.{}", quote(table));
        let mut statements = Vec::new();
        let mut rebuild = false;
        if let Some(old) = before {
            let columns: Vec<(String, String, bool, Option<String>, i64, i64)> = sqlx::query_as(
                "SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?, 'main') ORDER BY cid"
            ).bind(table).fetch_all(&mut *tx).await.map_err(failed)?;
            let pos = columns
                .iter()
                .position(|c| c.0 == old.name)
                .ok_or_else(stale)?;
            let (_, ty, not_null, default, key, hidden) = &columns[pos];
            if old.type_name != ty.trim()
                || old.nullable != (!not_null && *key == 0)
                || old.default != *default
                || *hidden != 0
            {
                return Err(stale());
            }
            let name = quote(&old.name);
            if let Some(new) = after {
                rebuild = old.type_name != new.type_name
                    || old.default != new.default
                    || old.nullable != new.nullable;
                if rebuild {
                    if *key != 0 || columns.iter().any(|c| c.5 != 0) {
                        return Err(refused("Rebuilding primary keys or tables with generated columns isn't supported."));
                    }
                    let body = rewrite(&sql, pos, old, new)?;
                    let rowid = ["rowid", "_rowid_", "oid"]
                        .into_iter()
                        .find(|alias| !columns.iter().any(|c| c.0.eq_ignore_ascii_case(alias)))
                        .ok_or_else(complex)?;
                    let names = std::iter::once(quote(rowid))
                        .chain(columns.iter().map(|c| quote(&c.0)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    statements = rebuild_table(&mut tx, table, &body, &names).await?;
                }
                if old.name != new.name {
                    statements.push(format!(
                        "{alter} RENAME COLUMN {name} TO {}",
                        quote(&new.name)
                    ));
                }
            } else {
                let fk: i64 = sqlx::query_scalar("SELECT count(*) FROM pragma_foreign_key_list(?, 'main') WHERE \"from\" = ? COLLATE NOCASE")
                    .bind(table).bind(&old.name).fetch_one(&mut *tx).await.map_err(failed)?;
                if *key != 0 || fk != 0 {
                    return Err(refused("Can't drop a primary or foreign key column here."));
                }
                statements.push(format!("{alter} DROP COLUMN {name}"));
            }
        } else {
            let new = after.ok_or_else(|| refused("Choose a column to edit."))?;
            statements.push(format!("{alter} ADD COLUMN {}", definition(new)?));
        }
        tx.commit().await.map_err(failed)?;
        Ok(Plan {
            statements,
            schema_version,
            database: pool.connect_options(),
            rebuild,
        })
    }

    pub async fn apply_sqlite_plan(&self, plan: Plan) -> Result<(), DbError> {
        let pool = pool(self)?;
        if !Arc::ptr_eq(&pool.connect_options(), &plan.database) {
            return Err(stale());
        }
        let mut db = pool.acquire().await.map_err(failed)?;
        if plan.rebuild {
            // DROP TABLE must not cascade into child rows. Never return this session
            // to the pool, even if cancelled while changing the pragma or committing.
            db.close_on_drop();
            sqlx::query("PRAGMA foreign_keys = OFF")
                .execute(&mut *db)
                .await
                .map_err(failed)?;
            if sqlx::query_scalar::<_, i64>("PRAGMA foreign_keys")
                .fetch_one(&mut *db)
                .await
                .map_err(failed)?
                != 0
            {
                return Err(refused(
                    "Couldn't suspend foreign keys for the SQLite rebuild.",
                ));
            }
        }
        let mut tx = db.begin_with("BEGIN IMMEDIATE").await.map_err(failed)?;
        if version(&mut tx).await? != plan.schema_version {
            return Err(stale());
        }
        for pragma in [
            "PRAGMA writable_schema",
            "PRAGMA ignore_check_constraints",
            "PRAGMA legacy_alter_table",
        ] {
            if sqlx::query_scalar::<_, i64>(pragma)
                .fetch_one(&mut *tx)
                .await
                .map_err(failed)?
                != 0
            {
                return Err(refused(
                    "SQLite schema or constraint checks are disabled on this session.",
                ));
            }
        }
        if sqlx::query("SELECT 1 FROM temp.sqlite_schema LIMIT 1")
            .fetch_optional(&mut *tx)
            .await
            .map_err(failed)?
            .is_some()
        {
            return Err(refused(
                "Can't edit the SQLite schema while temporary objects exist.",
            ));
        }
        for statement in plan.statements {
            sqlx::query(&statement)
                .execute(&mut *tx)
                .await
                .map_err(failed)?;
        }
        check_foreign_keys(&mut tx).await?;
        tx.commit().await.map_err(failed)
    }
}

// SQLite allows dropping a unique index that a foreign key depends on.
// Check the resulting schema inside the transaction, before making it permanent.
pub(super) async fn check_foreign_keys(db: &mut SqliteConnection) -> Result<(), DbError> {
    if sqlx::query("PRAGMA main.foreign_key_check")
        .fetch_optional(db)
        .await
        .map_err(failed)?
        .is_some()
    {
        return Err(refused("SQLite found a foreign key violation."));
    }
    Ok(())
}

async fn rebuild_table(
    db: &mut SqliteConnection,
    table: &str,
    body: &str,
    names: &str,
) -> Result<Vec<String>, DbError> {
    let objects: Vec<String> = sqlx::query_scalar(
        "SELECT sql FROM main.sqlite_schema WHERE tbl_name=? AND type IN ('index','trigger') AND sql IS NOT NULL ORDER BY rowid"
    ).bind(table).fetch_all(&mut *db).await.map_err(failed)?;
    let target = quote(table);
    let scratch = format!("__db_connect_new_{table}");
    let temp = quote(&scratch);
    let mut steps = vec![
        format!("CREATE TABLE main.{temp} {body}"),
        format!("INSERT OR ABORT INTO main.{temp} ({names}) SELECT {names} FROM main.{target}"),
    ];
    // Copy the high-water mark at apply time: the row with the largest id
    // may have been deleted, and writes don't advance schema_version.
    if body.to_ascii_uppercase().contains("AUTOINCREMENT") {
        let old = table.replace('\'', "''");
        let new = scratch.replace('\'', "''");
        steps.push(format!("UPDATE main.sqlite_sequence SET seq = max(seq, coalesce((SELECT seq FROM main.sqlite_sequence WHERE name = '{old}'), 0)) WHERE name = '{new}'"));
    }
    steps.push(format!("DROP TABLE main.{target}"));
    // Existing views and triggers still refer to the original table name.
    // Avoid reparsing them during the gap, but restore normal propagation
    // before any subsequent column rename. This session is never reused.
    steps.push("PRAGMA legacy_alter_table = ON".into());
    steps.push(format!("ALTER TABLE main.{temp} RENAME TO {target}"));
    steps.push("PRAGMA legacy_alter_table = OFF".into());
    steps.extend(objects);
    Ok(steps)
}

fn validate_type(ty: &str) -> Result<(), DbError> {
    let invalid = || refused("Use a simple SQLite type such as TEXT, INTEGER or NUMERIC(12,2).");
    let name = if let Some((name, args)) = ty.split_once('(') {
        let args = args.strip_suffix(')').ok_or_else(invalid)?;
        if args.split(',').count() > 2 || args.split(',').any(|n| n.trim().parse::<u32>().is_err())
        {
            return Err(invalid());
        }
        name.trim()
    } else {
        ty
    };
    match name.to_ascii_uppercase().as_str() {
        "INT" | "INTEGER" | "TINYINT" | "SMALLINT" | "MEDIUMINT" | "BIGINT" | "INT2" | "INT8"
        | "TEXT" | "CHAR" | "CHARACTER" | "VARCHAR" | "NVARCHAR" | "NCHAR" | "CLOB" | "BLOB"
        | "REAL" | "DOUBLE" | "DOUBLE PRECISION" | "FLOAT" | "NUMERIC" | "DECIMAL" | "BOOL"
        | "BOOLEAN" | "DATE" | "TIME" | "DATETIME" | "TIMESTAMP" | "JSON" | "ANY" => Ok(()),
        _ => Err(invalid()),
    }
}

fn literal(value: &str) -> bool {
    if value.contains('\0') {
        return false;
    }
    if let Some(inner) = value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return !inner.replace("''", "").contains('\'');
    }
    matches!(
        value.to_ascii_uppercase().as_str(),
        "NULL" | "TRUE" | "FALSE" | "CURRENT_TIMESTAMP" | "CURRENT_DATE" | "CURRENT_TIME"
    ) || value.parse::<f64>().is_ok_and(f64::is_finite)
}

fn definition(column: &ColumnDraft) -> Result<String, DbError> {
    let ty = column.type_name.trim();
    validate_type(ty)?;
    let mut sql = format!("{} {ty}", quote(&column.name));
    if !column.nullable {
        sql.push_str(" NOT NULL");
    }
    if let Some(value) = column.default.as_deref().map(str::trim) {
        if !literal(value) {
            return Err(refused(
                "Use a literal SQLite default, such as 0, 'text', NULL or CURRENT_TIMESTAMP.",
            ));
        }
        sql.push_str(" DEFAULT ");
        sql.push_str(value);
    }
    Ok(sql)
}

// Split only outside SQLite quotes and nested expressions. Keep the source
// slices so unrelated definitions never need to be interpreted or regenerated.
fn parts(sql: &str, commas: bool) -> Result<Vec<&str>, DbError> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut end_quote = None;
    let mut chars = sql.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        if let Some(end) = end_quote {
            if ch == end {
                if ch != ']' && chars.peek().is_some_and(|&(_, c)| c == end) {
                    chars.next();
                } else {
                    end_quote = None;
                }
            }
            continue;
        }
        match ch {
            '\'' | '"' | '`' => end_quote = Some(ch),
            '[' => end_quote = Some(']'),
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1).ok_or_else(complex)?,
            ';' | '\0' => return Err(complex()),
            '-' if sql[i..].starts_with("--") => return Err(complex()),
            '/' if sql[i..].starts_with("/*") => return Err(complex()),
            _ if depth == 0
                && (if commas {
                    ch == ','
                } else {
                    ch.is_ascii_whitespace()
                }) =>
            {
                if commas || start != i {
                    result.push(&sql[start..i]);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    if end_quote.is_some() || depth != 0 {
        return Err(complex());
    }
    if start < sql.len() {
        result.push(&sql[start..]);
    }
    Ok(result)
}

fn rewrite(sql: &str, pos: usize, old: &ColumnDraft, new: &ColumnDraft) -> Result<String, DbError> {
    let (prefix, body) = sql.split_once('(').ok_or_else(complex)?;
    // Refuse a delimiter inside a quoted table name or comment.
    parts(prefix, false)?;
    let body = body.trim_end().strip_suffix(')').ok_or_else(complex)?;
    let mut columns = parts(body, true)?;
    let column = columns.get_mut(pos).ok_or_else(complex)?;
    let words = parts(column, false)?;
    let mut tokens = words.into_iter();
    let name = tokens.next().ok_or_else(complex)?;
    if name != old.name
        && name != quote(&old.name)
        && name != format!("[{}]", old.name)
        && name != format!("`{}`", old.name.replace('`', "``"))
    {
        return Err(complex());
    }
    let ty = tokens.next().ok_or_else(complex)?;
    if !ty.eq_ignore_ascii_case(&old.type_name) {
        return Err(complex());
    }
    let mut not_null = false;
    let mut default = None;
    let mut keep = Vec::new();
    while let Some(word) = tokens.next() {
        match word.to_ascii_uppercase().as_str() {
            "NOT"
                if tokens
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("NULL")) =>
            {
                not_null = true
            }
            "DEFAULT" if default.is_none() => default = Some(tokens.next().ok_or_else(complex)?),
            "UNIQUE" => keep.push(word),
            "COLLATE" => {
                keep.push(word);
                keep.push(tokens.next().ok_or_else(complex)?);
            }
            "CHECK" => {
                let expr = tokens
                    .next()
                    .filter(|s| s.starts_with('(') && s.ends_with(')'))
                    .ok_or_else(complex)?;
                keep.extend([word, expr]);
            }
            check if check.starts_with("CHECK(") && check.ends_with(')') => keep.push(word),
            "REFERENCES" => {
                keep.push(word);
                keep.extend(tokens.by_ref());
            }
            _ => return Err(complex()),
        }
    }
    if not_null == old.nullable || default.is_some() != old.default.is_some() {
        return Err(complex());
    }
    if let (Some(expr), Some(expected)) = (default, old.default.as_deref()) {
        if expr != expected && expr != format!("({expected})") {
            return Err(complex());
        }
    }
    // Rename last via SQLite, so references in constraints, triggers and
    // indexes follow the column. Keep unchanged default expressions verbatim.
    let mut draft = new.clone();
    draft.name.clone_from(&old.name);
    if old.default == new.default {
        draft.default = None;
    }
    let mut replacement = definition(&draft)?;
    if old.default == new.default {
        if let Some(value) = default {
            replacement.push_str(&format!(" DEFAULT {value}"));
        }
    }
    for token in keep {
        replacement.push(' ');
        replacement.push_str(token);
    }
    let replacement = format!(
        "{}{}",
        &column[..column.len() - column.trim_start().len()],
        replacement
    );
    *column = &replacement;
    Ok(format!("({})", columns.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragments_are_not_column_definitions() {
        for ty in [
            "TEXT UNIQUE",
            "INT, hacked TEXT",
            "INT); DROP TABLE orders;--",
            "TEXT /*",
        ] {
            assert!(validate_type(ty).is_err(), "{ty}");
        }
        assert!(validate_type("numeric(12, 2)").is_ok());
        for value in [
            "0 NOT NULL",
            "'a' || 'b'",
            "'a'; delete from orders",
            "0--",
            "(random())",
        ] {
            assert!(!literal(value), "{value}");
        }
        assert!(literal("'it''s, ok'"));
        assert!(literal("-1.25"));
    }

    #[test]
    fn rejects_ambiguous_or_unsupported_definitions() {
        let draft = ColumnDraft {
            name: "x".into(),
            type_name: "TEXT".into(),
            nullable: true,
            ..Default::default()
        };
        for sql in [
            "CREATE TABLE t(x TEXT) WITHOUT ROWID",
            "CREATE TABLE t(x TEXT /* , */)",
            "CREATE TABLE t(x TEXT); DROP TABLE t",
            "CREATE TABLE t(x TEXT CONSTRAINT c UNIQUE)",
        ] {
            assert!(rewrite(sql, 0, &draft, &draft).is_err(), "{sql}");
        }
    }

    #[test]
    fn keeps_original_constraints_and_quoted_commas() {
        let sql = "CREATE TABLE orders (id INTEGER PRIMARY KEY, \"a,b\" TEXT NOT NULL DEFAULT ('a,b') CHECK(length(\"a,b\") > 0), FOREIGN KEY(id) REFERENCES p(id))";
        let before = ColumnDraft {
            name: "a,b".into(),
            type_name: "TEXT".into(),
            default: Some("'a,b'".into()),
            ..Default::default()
        };
        let after = ColumnDraft {
            nullable: true,
            default: None,
            type_name: "BLOB".into(),
            ..before.clone()
        };
        assert_eq!(rewrite(sql, 1, &before, &after).unwrap(), "(id INTEGER PRIMARY KEY, \"a,b\" BLOB CHECK(length(\"a,b\") > 0), FOREIGN KEY(id) REFERENCES p(id))");
        assert!(rewrite(
            "CREATE TABLE orders(id INTEGER, x TEXT)",
            1,
            &before,
            &after
        )
        .is_err());
    }
}
