//! SQLite: a database in one file on this Mac.
//!
//! SQLite has one schema, `main`, so the explorer shows that. Values are read
//! as text (`CAST(… AS TEXT)`), and a blob as `x'…'` hex, so NULL stays
//! distinct from an empty string as it does for PostgreSQL. Filters bind
//! their values as `?` parameters, never pasting them into the SQL.
//!
//! A table pages by its primary key, or by `rowid` when it has none; a view
//! has neither, so it shows a preview from its first row, as in PostgreSQL.

use std::path::Path;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions, SqliteRow};
use sqlx::Row;

use super::metadata::{
    Column, ForeignKey, StructureColumn, Table, TableColumns, TableIndex, TableKind,
};
use super::rows::{
    escape_like, Condition, Operator, PageRequest, RowCount, RowSet, Sort, SortDirection, TablePage,
};
use super::{DbError, TableDdl};

/// The key of a table without a primary key.
const ROWID: &str = "rowid";

/// The one schema of a SQLite file.
pub const MAIN: &str = "main";

/// Quotes a name for SQLite.
pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn failed(error: sqlx::Error) -> DbError {
    DbError::from_sqlx(error)
}

/// Opens the file at `path`, which must exist: a mistyped path should say
/// so, not create an empty database.
pub async fn connect(
    path: &Path,
    bootstrap: &str,
    timeout: Duration,
) -> Result<SqlitePool, DbError> {
    if !path.is_file() {
        return Err(DbError::Unreachable(format!(
            "There is no database file at {}.",
            path.display()
        )));
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    let mut pool = SqlitePoolOptions::new()
        .max_connections(2)
        .acquire_timeout(timeout);
    let bootstrap = bootstrap.trim().to_string();
    if !bootstrap.is_empty() {
        pool = pool.after_connect(move |connection, _| {
            let sql = bootstrap.clone();
            Box::pin(async move {
                sqlx::Executor::execute(&mut *connection, &*sql).await?;
                Ok(())
            })
        });
    }
    let pool = tokio::time::timeout(timeout, pool.connect_with(options))
        .await
        .map_err(|_| DbError::Timeout(timeout))?
        .map_err(failed)?;
    // Reading the schema proves the file is a SQLite database.
    sqlx::query("select count(*) from sqlite_master")
        .execute(&pool)
        .await
        .map_err(|error| match error {
            sqlx::Error::Database(_) => {
                DbError::Failed(format!("{} isn't a SQLite database.", path.display()))
            }
            other => failed(other),
        })?;
    Ok(pool)
}

pub async fn tables(pool: &SqlitePool) -> Result<Vec<Table>, DbError> {
    let rows = sqlx::query(
        "select name, type from sqlite_master
         where type in ('table', 'view') and name not like 'sqlite\\_%' escape '\\'
         order by name",
    )
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    rows.iter()
        .map(|row| {
            let kind: String = row.try_get("type").map_err(failed)?;
            Ok(Table {
                schema: MAIN.to_string(),
                name: row.try_get("name").map_err(failed)?,
                kind: if kind == "view" {
                    TableKind::View
                } else {
                    TableKind::BaseTable
                },
            })
        })
        .collect()
}

/// The declared type, lowercased; SQLite allows none, which reads as `blob`
/// affinity, so an empty one stays empty.
fn declared_type(row: &SqliteRow) -> Result<String, DbError> {
    let text: String = row.try_get("type").map_err(failed)?;
    Ok(text.trim().to_string())
}

pub async fn columns(pool: &SqlitePool, table: &str) -> Result<Vec<Column>, DbError> {
    let rows = sqlx::query("select name, type, pk from pragma_table_info(?1) order by cid")
        .bind(table)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
    rows.iter()
        .map(|row| {
            let declared = declared_type(row)?;
            let key: i64 = row.try_get("pk").map_err(failed)?;
            Ok(Column {
                name: row.try_get("name").map_err(failed)?,
                type_name: declared.to_lowercase(),
                sql_type: declared,
                primary_key: key > 0,
            })
        })
        .collect()
}

/// The primary key's columns in key order, or `rowid` for a table without
/// one; nothing for a view or a `WITHOUT ROWID` table without a key.
async fn page_key(pool: &SqlitePool, table: &str) -> Result<Vec<String>, DbError> {
    let rows = sqlx::query("select name, pk from pragma_table_info(?1) where pk > 0 order by pk")
        .bind(table)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
    let key: Vec<String> = rows
        .iter()
        .map(|row| row.try_get("name").map_err(failed))
        .collect::<Result<_, _>>()?;
    if !key.is_empty() {
        return Ok(key);
    }
    match table_definition(pool, table).await? {
        Some(sql) if !sql.to_lowercase().contains("without rowid") => Ok(vec!["rowid".to_string()]),
        _ => Ok(Vec::new()),
    }
}

/// Just the table, without triggers that would fire while reloading exported rows.
pub(super) async fn table_definition(
    pool: &SqlitePool,
    table: &str,
) -> Result<Option<String>, DbError> {
    Ok(
        sqlx::query_scalar("select sql from sqlite_master where type = 'table' and name = ?1")
            .bind(table)
            .fetch_optional(pool)
            .await
            .map_err(failed)?
            .flatten(),
    )
}

/// A column's value as text: blobs as `x'…'`, so they read and stay apart
/// from strings.
fn text_of(name: &str) -> String {
    let column = quote(name);
    format!(
        "case when typeof({column}) = 'blob' then 'x''' || hex({column}) || '''' \
         else cast({column} as text) end"
    )
}

/// The `where` clause for `conditions`, with `?` parameters. Comparisons go
/// through the column's affinity, so `id > 9` compares numbers.
pub fn where_clause(
    conditions: &[Condition],
    columns: &[Column],
) -> Result<(String, Vec<String>), String> {
    let mut parts = Vec::new();
    let mut values = Vec::new();
    for condition in conditions {
        if condition.operator == Operator::RawSql {
            let sql = condition.value.trim();
            if !sql.is_empty() {
                parts.push(format!("({sql})"));
            }
            continue;
        }
        if !columns.iter().any(|column| column.name == condition.column) {
            return Err(format!(
                "This table has no column named {}.",
                condition.column
            ));
        }
        let name = quote(&condition.column);
        let text = format!("cast({name} as text)");
        let mut bind = |value: String| {
            values.push(value);
            "?".to_string()
        };
        let value = || condition.value.clone();
        let part = match condition.operator {
            Operator::RawSql => unreachable!("handled above"),
            Operator::IsNull => format!("{name} is null"),
            Operator::IsNotNull => format!("{name} is not null"),
            Operator::Equals => format!("{name} = {}", bind(value())),
            Operator::NotEquals => format!("{name} <> {}", bind(value())),
            Operator::Less => format!("{name} < {}", bind(value())),
            Operator::LessOrEqual => format!("{name} <= {}", bind(value())),
            Operator::Greater => format!("{name} > {}", bind(value())),
            Operator::GreaterOrEqual => format!("{name} >= {}", bind(value())),
            Operator::Contains => format!(
                "{text} like {} escape '\\'",
                bind(format!("%{}%", escape_like(&condition.value)))
            ),
            Operator::NotContains => format!(
                "{text} not like {} escape '\\'",
                bind(format!("%{}%", escape_like(&condition.value)))
            ),
            Operator::StartsWith => format!(
                "{text} like {} escape '\\'",
                bind(format!("{}%", escape_like(&condition.value)))
            ),
            Operator::EndsWith => format!(
                "{text} like {} escape '\\'",
                bind(format!("%{}", escape_like(&condition.value)))
            ),
        };
        parts.push(part);
    }
    let sql = if parts.is_empty() {
        String::new()
    } else {
        format!(" where {}", parts.join(" and "))
    };
    Ok((sql, values))
}

fn order_by(sort: Option<&Sort>, key: &[String], columns: &[Column]) -> Result<String, DbError> {
    let mut order = Vec::new();
    if let Some(sort) = sort {
        if !columns.iter().any(|column| column.name == sort.column) {
            return Err(DbError::Failed(format!(
                "This table has no column named {}.",
                sort.column
            )));
        }
        let direction = match sort.direction {
            SortDirection::Ascending => "asc",
            SortDirection::Descending => "desc",
        };
        order.push(format!("{} {direction} nulls last", quote(&sort.column)));
    }
    for name in key {
        if sort.is_none_or(|sort| &sort.column != name) {
            // `rowid` is a keyword here, not a quoted name.
            let term = if name == "rowid" {
                "rowid".to_string()
            } else {
                quote(name)
            };
            order.push(format!("{term} asc"));
        }
    }
    Ok(if order.is_empty() {
        String::new()
    } else {
        format!(" order by {}", order.join(", "))
    })
}

/// Rows as text, one value per column; `None` is NULL.
type TextRows = Vec<Vec<Option<String>>>;

fn to_rows(fetched: &[SqliteRow], width: usize, limit: usize) -> Result<(TextRows, bool), DbError> {
    let truncated = fetched.len() > limit;
    let rows = fetched
        .iter()
        .take(limit)
        .map(|row| {
            (0..width)
                .map(|index| row.try_get::<Option<String>, _>(index).map_err(failed))
                .collect()
        })
        .collect::<Result<_, _>>()?;
    Ok((rows, truncated))
}

pub async fn table_page(
    pool: &SqlitePool,
    table: &str,
    request: PageRequest<'_>,
) -> Result<TablePage, DbError> {
    let columns = columns(pool, table).await?;
    let key = page_key(pool, table).await?;
    let pageable = !key.is_empty();
    let mut shown = super::rows::shown_columns(&columns, request.hidden);
    let (filter, values) = where_clause(request.conditions, &columns).map_err(DbError::Failed)?;
    let order = order_by(request.sort, &key, &columns)?;
    let mut select: Vec<String> = shown.iter().map(|column| text_of(&column.name)).collect();
    if key == [ROWID] {
        // No primary key: `rowid` is the key a row is edited by, read first.
        select.insert(0, format!("cast({ROWID} as text)"));
        shown.insert(
            0,
            Column {
                name: ROWID.to_string(),
                type_name: "integer".to_string(),
                sql_type: "integer".to_string(),
                primary_key: true,
            },
        );
    }
    let statement = format!(
        "select {} from {}{filter}{order} limit ? offset ?",
        if select.is_empty() {
            "null".to_string()
        } else {
            select.join(", ")
        },
        quote(table),
    );
    let mut query = sqlx::query(&statement);
    for value in values {
        query = query.bind(value);
    }
    let offset = if pageable { request.offset } else { 0 };
    let fetched = query
        .bind(request.limit as i64 + 1)
        .bind(offset as i64)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
    let (rows, truncated) = to_rows(&fetched, shown.len(), request.limit)?;
    Ok(TablePage {
        rows: RowSet {
            columns: shown,
            rows,
            truncated,
        },
        columns,
        pageable,
    })
}

/// Up to `limit` rows meeting `conditions`, in the file's order.
pub async fn rows(
    pool: &SqlitePool,
    table: &str,
    conditions: &[Condition],
    limit: usize,
) -> Result<RowSet, DbError> {
    let columns = columns(pool, table).await?;
    let (filter, values) = where_clause(conditions, &columns).map_err(DbError::Failed)?;
    let select: Vec<String> = columns.iter().map(|column| text_of(&column.name)).collect();
    let statement = format!(
        "select {} from {}{filter} limit ?",
        select.join(", "),
        quote(table)
    );
    let mut query = sqlx::query(&statement);
    for value in values {
        query = query.bind(value);
    }
    let fetched = query
        .bind(limit as i64 + 1)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
    let (rows, truncated) = to_rows(&fetched, columns.len(), limit)?;
    Ok(RowSet {
        columns,
        rows,
        truncated,
    })
}

/// SQLite keeps no estimate, so it counts.
pub async fn row_count(pool: &SqlitePool, table: &str) -> Result<RowCount, DbError> {
    let count: i64 = sqlx::query_scalar(&format!("select count(*) from {}", quote(table)))
        .fetch_one(pool)
        .await
        .map_err(failed)?;
    Ok(RowCount::Exact(count.max(0) as u64))
}

pub async fn foreign_keys(pool: &SqlitePool, table: &str) -> Result<Vec<ForeignKey>, DbError> {
    let rows = sqlx::query(
        r#"select "from", "table", "to" from pragma_foreign_key_list(?1) order by id, seq"#,
    )
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let mut keys: Vec<ForeignKey> = Vec::new();
    for row in &rows {
        let column: String = row.try_get("from").map_err(failed)?;
        if keys.iter().any(|key| key.column == column) {
            continue;
        }
        let target: Option<String> = row.try_get("to").map_err(failed)?;
        keys.push(ForeignKey {
            column,
            schema: MAIN.to_string(),
            table: row.try_get("table").map_err(failed)?,
            // No target column means the other table's primary key.
            target: target.unwrap_or_default(),
        });
    }
    Ok(keys)
}

pub async fn table_structure(
    pool: &SqlitePool,
    table: &str,
) -> Result<Vec<StructureColumn>, DbError> {
    let rows = sqlx::query(
        "select name, type, \"notnull\", dflt_value, pk from pragma_table_info(?1) order by cid",
    )
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let keys = foreign_keys(pool, table).await?;
    rows.iter()
        .map(|row| {
            let name: String = row.try_get("name").map_err(failed)?;
            let not_null: i64 = row.try_get("notnull").map_err(failed)?;
            let key: i64 = row.try_get("pk").map_err(failed)?;
            Ok(StructureColumn {
                mysql_attributes: None,
                foreign_keys: keys
                    .iter()
                    .filter(|fk| fk.column == name)
                    .map(|fk| format!("{}.{}", fk.table, fk.target))
                    .collect(),
                name,
                type_name: declared_type(row)?,
                nullable: not_null == 0 && key == 0,
                default: row.try_get("dflt_value").map_err(failed)?,
                key_position: (key > 0).then_some(key as i32),
                checks: Vec::new(),
                comment: None,
            })
        })
        .collect()
}

pub async fn table_indexes(pool: &SqlitePool, table: &str) -> Result<Vec<TableIndex>, DbError> {
    let list = sqlx::query(
        r#"select name, "unique", origin, partial from pragma_index_list(?1) order by name"#,
    )
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let mut indexes = Vec::new();
    for row in &list {
        let name: String = row.try_get("name").map_err(failed)?;
        let unique: i64 = row.try_get("unique").map_err(failed)?;
        let origin: String = row.try_get("origin").map_err(failed)?;
        let partial: i64 = row.try_get("partial").map_err(failed)?;
        let columns: Vec<Option<String>> =
            sqlx::query_scalar("select name from pragma_index_info(?1) order by seqno")
                .bind(&name)
                .fetch_all(pool)
                .await
                .map_err(failed)?;
        let condition = if partial == 1 {
            let sql: Option<String> = sqlx::query_scalar(
                "select sql from sqlite_master where type = 'index' and name = ?1",
            )
            .bind(&name)
            .fetch_optional(pool)
            .await
            .map_err(failed)?
            .flatten();
            sql.and_then(|sql| {
                let lower = sql.to_lowercase();
                lower
                    .rfind(" where ")
                    .map(|at| sql[at + 7..].trim().to_string())
            })
        } else {
            None
        };
        indexes.push(TableIndex {
            name,
            algorithm: "btree".to_string(),
            unique: unique == 1,
            columns: columns
                .into_iter()
                .map(|column| column.unwrap_or_else(|| "(expression)".to_string()))
                .collect(),
            condition,
            include: Vec::new(),
            storage_parameters: None,
            comment: None,
            constraint: match origin.as_str() {
                "pk" => Some("primary key".to_string()),
                "u" => Some("unique".to_string()),
                _ => None,
            },
        });
    }
    Ok(indexes)
}

/// The table's `CREATE` statement and its indexes' and triggers', as SQLite
/// stored them.
pub async fn table_ddl(pool: &SqlitePool, table: &str) -> Result<TableDdl, DbError> {
    let statements: Vec<Option<String>> = sqlx::query_scalar(
        "select sql from sqlite_master where tbl_name = ?1 and sql is not null
         order by case type when 'table' then 0 when 'view' then 0 when 'index' then 1 else 2 end, name",
    )
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let script = statements
        .into_iter()
        .flatten()
        .map(|sql| format!("{};", sql.trim_end_matches(';')))
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(TableDdl {
        script,
        estimated_rows: None,
    })
}

/// Every table's columns, for completion.
pub async fn catalog(pool: &SqlitePool) -> Result<Vec<TableColumns>, DbError> {
    let mut catalog = Vec::new();
    for table in tables(pool).await? {
        let columns = columns(pool, &table.name).await?;
        catalog.push(TableColumns {
            schema: MAIN.to_string(),
            table: table.name,
            columns,
        });
    }
    Ok(catalog)
}

pub async fn execute(pool: &SqlitePool, statement: &str) -> Result<u64, DbError> {
    let result = sqlx::query(statement).execute(pool).await.map_err(failed)?;
    Ok(result.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str) -> Column {
        Column {
            name: name.into(),
            type_name: "integer".into(),
            sql_type: "INTEGER".into(),
            primary_key: false,
        }
    }

    #[test]
    fn filters_bind_their_values() {
        let conditions = [
            Condition {
                column: "id".into(),
                operator: Operator::Greater,
                value: "9".into(),
            },
            Condition {
                column: "name".into(),
                operator: Operator::Contains,
                value: "50%".into(),
            },
        ];
        let (sql, values) = where_clause(&conditions, &[column("id"), column("name")]).unwrap();
        assert_eq!(
            sql,
            " where \"id\" > ? and cast(\"name\" as text) like ? escape '\\'"
        );
        assert_eq!(values, ["9", "%50\\%%"]);
        assert!(where_clause(
            &[Condition {
                column: "nope".into(),
                operator: Operator::Equals,
                value: "1".into()
            }],
            &[column("id")]
        )
        .is_err());
    }

    #[test]
    fn names_are_quoted_with_double_quotes() {
        assert_eq!(quote("order \"items\""), "\"order \"\"items\"\"\"");
    }
}
