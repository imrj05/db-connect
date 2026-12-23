//! MySQL and MariaDB: one server, several databases.
//!
//! MySQL calls a database a schema, and a connection has one current
//! database. The explorer shows that one as its only schema, and ⌘K opens
//! another on the same server. Names are quoted with backticks.
//!
//! Values are read as text (`CAST(… AS CHAR)`), binary columns as `x'…'`
//! hex, so NULL stays apart from an empty string as in PostgreSQL. Filters
//! bind their values as `?` parameters, never pasting them into the SQL.
//! Catalog reads go through `information_schema`, each column named in
//! lowercase so rows read the same on MySQL and MariaDB.

use std::time::Duration;

use sqlx::mysql::{
    MySql, MySqlConnectOptions, MySqlPool, MySqlPoolOptions, MySqlRow, MySqlSslMode,
};
use sqlx::{Decode, Row, ValueRef};

use super::constraints::{Check, Trigger};
use super::metadata::{
    Column, ForeignKey, Function, StructureColumn, Table, TableColumns, TableIndex, TableKind,
};
use super::rows::{
    Condition, Operator, PageRequest, RowCount, RowSet, Sort, SortDirection, TablePage,
};
use super::{ConnectionConfig, DbError, TableDdl, TlsMode};

/// Databases the server keeps for itself, left out of ⌘K.
const SYSTEM: &[&str] = &["information_schema", "mysql", "performance_schema", "sys"];

/// Quotes a name for MySQL: `` `name` ``, a backtick doubled.
pub fn quote(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

pub(super) fn relation(schema: &str, table: &str) -> String {
    format!("{}.{}", quote(schema), quote(table))
}

fn failed(error: sqlx::Error) -> DbError {
    DbError::from_sqlx(error)
}

/// Column `index` as text, whatever type the server sent it as.
pub(super) fn text(row: &MySqlRow, index: usize) -> Result<Option<String>, DbError> {
    let value = row.try_get_raw(index).map_err(failed)?;
    if value.is_null() {
        return Ok(None);
    }
    let bytes = <&[u8] as Decode<MySql>>::decode(value)
        .map_err(|error| DbError::Failed(error.to_string()))?;
    Ok(Some(String::from_utf8_lossy(bytes).into_owned()))
}

/// Column `name` of a catalog row, as text; empty for NULL.
fn field(row: &MySqlRow, name: &str) -> Result<String, DbError> {
    let index = row
        .columns()
        .iter()
        .position(|column| sqlx::Column::name(column) == name)
        .ok_or_else(|| DbError::Failed(format!("The server sent no {name} column.")))?;
    Ok(text(row, index)?.unwrap_or_default())
}

fn optional(row: &MySqlRow, name: &str) -> Result<Option<String>, DbError> {
    let index = row
        .columns()
        .iter()
        .position(|column| sqlx::Column::name(column) == name)
        .ok_or_else(|| DbError::Failed(format!("The server sent no {name} column.")))?;
    text(row, index)
}

/// The driver's options for `config`: host, port, user and TLS.
pub fn options(config: &ConnectionConfig) -> MySqlConnectOptions {
    let mut options = MySqlConnectOptions::new()
        .host(&config.host)
        .port(config.port)
        .username(&config.user)
        .database(&config.database)
        .charset("utf8mb4")
        .ssl_mode(match config.tls_mode {
            TlsMode::Disable => MySqlSslMode::Disabled,
            TlsMode::Prefer => MySqlSslMode::Preferred,
            TlsMode::Require => MySqlSslMode::Required,
            TlsMode::VerifyFull => MySqlSslMode::VerifyIdentity,
        });
    // An empty password is no password: MySQL refuses an account without
    // one when the client sends an empty answer anyway.
    if !config.password.is_empty() {
        options = options.password(&config.password);
    }
    if let Some(ca) = &config.extras.ca_file {
        options = options.ssl_ca(ca);
    }
    if let (Some(cert), Some(key)) = (&config.extras.cert_file, &config.extras.key_file) {
        options = options.ssl_client_cert(cert).ssl_client_key(key);
    }
    options
}

pub async fn connect(
    options: MySqlConnectOptions,
    bootstrap: &str,
    timeout: Duration,
) -> Result<MySqlPool, DbError> {
    // One plain connection first: the pool would retry a refused port or a
    // wrong password until it timed out, and say only that.
    let probe = async {
        use sqlx::Connection as _;
        let mut session = sqlx::MySqlConnection::connect_with(&options)
            .await
            .map_err(failed)?;
        let ran = if bootstrap.trim().is_empty() {
            Ok(())
        } else {
            sqlx::Executor::execute(&mut session, sqlx::raw_sql(bootstrap.trim()))
                .await
                .map(|_| ())
        };
        let _ = session.close().await;
        ran.map_err(|error| match error {
            sqlx::Error::Database(_) => DbError::Failed(format!(
                "Run on connect failed: {}",
                DbError::from_sqlx(error).detail()
            )),
            other => DbError::from_sqlx(other),
        })
    };
    match tokio::time::timeout(timeout, probe).await {
        Err(_) => return Err(DbError::Timeout(timeout)),
        Ok(Err(error)) => return Err(error),
        Ok(Ok(())) => {}
    }
    let mut pool = MySqlPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(timeout);
    let bootstrap = bootstrap.trim().to_string();
    if !bootstrap.is_empty() {
        pool = pool.after_connect(move |connection, _| {
            let sql = bootstrap.clone();
            Box::pin(async move {
                sqlx::Executor::execute(&mut *connection, sqlx::raw_sql(&sql)).await?;
                Ok(())
            })
        });
    }
    tokio::time::timeout(timeout, pool.connect_with(options))
        .await
        .map_err(|_| DbError::Timeout(timeout))?
        .map_err(failed)
}

/// The connection's current database.
pub async fn current_database(pool: &MySqlPool) -> Result<String, DbError> {
    let row = sqlx::query("select database() as name")
        .fetch_one(pool)
        .await
        .map_err(failed)?;
    field(&row, "name")
}

/// The server's databases the user can see, the system ones left out.
pub async fn databases(pool: &MySqlPool) -> Result<Vec<String>, DbError> {
    let rows = sqlx::query(
        "select schema_name as name from information_schema.schemata order by schema_name",
    )
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let mut names = Vec::new();
    for row in &rows {
        let name = field(row, "name")?;
        if !SYSTEM.contains(&name.as_str()) {
            names.push(name);
        }
    }
    Ok(names)
}

pub async fn tables(pool: &MySqlPool, schema: &str) -> Result<Vec<Table>, DbError> {
    let rows = sqlx::query(
        "select table_name as name, table_type as kind from information_schema.tables
         where table_schema = ? order by table_name",
    )
    .bind(schema)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    rows.iter()
        .map(|row| {
            Ok(Table {
                schema: schema.to_string(),
                name: field(row, "name")?,
                kind: if field(row, "kind")? == "VIEW" {
                    TableKind::View
                } else {
                    TableKind::BaseTable
                },
            })
        })
        .collect()
}

/// Stored functions and procedures, with their parameters.
pub async fn functions(pool: &MySqlPool, schema: &str) -> Result<Vec<Function>, DbError> {
    let rows = sqlx::query(
        "select r.routine_name as name, r.routine_type as kind, r.dtd_identifier as result,
                (select group_concat(
                     concat_ws(' ', nullif(p.parameter_mode, 'IN'), p.parameter_name, p.dtd_identifier)
                     order by p.ordinal_position separator ', ')
                 from information_schema.parameters p
                 where p.specific_schema = r.routine_schema
                   and p.specific_name = r.specific_name and p.ordinal_position > 0) as arguments
         from information_schema.routines r
         where r.routine_schema = ? order by r.routine_name",
    )
    .bind(schema)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    rows.iter()
        .map(|row| {
            let procedure = field(row, "kind")? == "PROCEDURE";
            Ok(Function {
                schema: schema.to_string(),
                name: field(row, "name")?,
                arguments: field(row, "arguments")?,
                result: if procedure {
                    None
                } else {
                    optional(row, "result")?
                },
            })
        })
        .collect()
}

pub async fn columns(pool: &MySqlPool, schema: &str, table: &str) -> Result<Vec<Column>, DbError> {
    let rows = sqlx::query(
        "select column_name as name, data_type as type_name, column_type as sql_type,
                column_key as column_key
         from information_schema.columns
         where table_schema = ? and table_name = ? order by ordinal_position",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    rows.iter()
        .map(|row| {
            Ok(Column {
                name: field(row, "name")?,
                type_name: field(row, "type_name")?.to_lowercase(),
                sql_type: field(row, "sql_type")?,
                primary_key: field(row, "column_key")? == "PRI",
            })
        })
        .collect()
}

/// The primary key's columns in key order; none for a view or a table
/// without one, which then shows a preview from its first row.
async fn page_key(pool: &MySqlPool, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
    let rows = sqlx::query(
        "select column_name as name from information_schema.statistics
         where table_schema = ? and table_name = ? and index_name = 'PRIMARY'
         order by seq_in_index",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    rows.iter().map(|row| field(row, "name")).collect()
}

/// A column's value as text: binary ones as `x'…'`, bits as numbers, and
/// shapes as well-known text.
fn text_of(column: &Column) -> String {
    let name = quote(&column.name);
    match column.type_name.as_str() {
        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" => {
            format!("concat('x''', hex({name}), '''')")
        }
        "bit" => format!("cast({name} + 0 as char)"),
        "geometry" | "point" | "linestring" | "polygon" | "multipoint" | "multilinestring"
        | "multipolygon" | "geometrycollection" | "geomcollection" => format!("st_astext({name})"),
        _ => format!("cast({name} as char)"),
    }
}

/// The `where` clause for `conditions`, with `?` parameters. MySQL converts
/// a bound string to the column's type when it compares, so `id > 9`
/// compares numbers.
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
        let text = format!("cast({name} as char)");
        let mut bind = |value: String| {
            values.push(value);
            "?".to_string()
        };
        let value = || condition.value.clone();
        // MySQL's LIKE escapes with a backslash unless told otherwise.
        let like = |pattern: String| super::rows::escape_like(&pattern);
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
            Operator::Contains => {
                format!("{text} like {}", bind(format!("%{}%", like(value()))))
            }
            Operator::NotContains => {
                format!("{text} not like {}", bind(format!("%{}%", like(value()))))
            }
            Operator::StartsWith => format!("{text} like {}", bind(format!("{}%", like(value())))),
            Operator::EndsWith => format!("{text} like {}", bind(format!("%{}", like(value())))),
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

/// `order by`, NULLs last either way (MySQL puts them first going up), then
/// the key to keep pages stable.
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
        let name = quote(&sort.column);
        order.push(format!("{name} is null, {name} {direction}"));
    }
    for name in key {
        if sort.is_none_or(|sort| &sort.column != name) {
            order.push(format!("{} asc", quote(name)));
        }
    }
    Ok(if order.is_empty() {
        String::new()
    } else {
        format!(" order by {}", order.join(", "))
    })
}

type TextRows = Vec<Vec<Option<String>>>;

fn to_rows(fetched: &[MySqlRow], width: usize, limit: usize) -> Result<(TextRows, bool), DbError> {
    let truncated = fetched.len() > limit;
    let rows = fetched
        .iter()
        .take(limit)
        .map(|row| (0..width).map(|index| text(row, index)).collect())
        .collect::<Result<_, _>>()?;
    Ok((rows, truncated))
}

pub async fn table_page(
    pool: &MySqlPool,
    schema: &str,
    table: &str,
    request: PageRequest<'_>,
) -> Result<TablePage, DbError> {
    let columns = columns(pool, schema, table).await?;
    let key = page_key(pool, schema, table).await?;
    let pageable = !key.is_empty();
    let shown = super::rows::shown_columns(&columns, request.hidden);
    let (filter, values) = where_clause(request.conditions, &columns).map_err(DbError::Failed)?;
    let order = order_by(request.sort, &key, &columns)?;
    let select: Vec<String> = shown.iter().map(text_of).collect();
    let statement = format!(
        "select {} from {}{filter}{order} limit ? offset ?",
        if select.is_empty() {
            "null".to_string()
        } else {
            select.join(", ")
        },
        relation(schema, table),
    );
    let mut query = sqlx::query(&statement);
    for value in values {
        query = query.bind(value);
    }
    let offset = if pageable { request.offset } else { 0 };
    let fetched = query
        .bind(request.limit as u64 + 1)
        .bind(offset as u64)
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

/// Up to `limit` rows meeting `conditions`, in the server's order.
pub async fn rows(
    pool: &MySqlPool,
    schema: &str,
    table: &str,
    conditions: &[Condition],
    limit: usize,
) -> Result<RowSet, DbError> {
    let columns = columns(pool, schema, table).await?;
    let (filter, values) = where_clause(conditions, &columns).map_err(DbError::Failed)?;
    let select: Vec<String> = columns.iter().map(text_of).collect();
    let statement = format!(
        "select {} from {}{filter} limit ?",
        select.join(", "),
        relation(schema, table)
    );
    let mut query = sqlx::query(&statement);
    for value in values {
        query = query.bind(value);
    }
    let fetched = query
        .bind(limit as u64 + 1)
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

/// InnoDB's estimate for a large table, as the setting asks; a count
/// otherwise.
pub async fn row_count(
    pool: &MySqlPool,
    schema: &str,
    table: &str,
    estimate_above: u64,
) -> Result<RowCount, DbError> {
    let row = sqlx::query(
        "select cast(table_rows as char) as estimate from information_schema.tables
         where table_schema = ? and table_name = ?",
    )
    .bind(schema)
    .bind(table)
    .fetch_optional(pool)
    .await
    .map_err(failed)?;
    let estimate = match &row {
        Some(row) => optional(row, "estimate")?.and_then(|text| text.parse::<u64>().ok()),
        None => None,
    };
    if let Some(estimate) = estimate.filter(|estimate| *estimate > estimate_above) {
        return Ok(RowCount::Estimated(estimate));
    }
    let row = sqlx::query(&format!(
        "select cast(count(*) as char) as n from {}",
        relation(schema, table)
    ))
    .fetch_one(pool)
    .await
    .map_err(failed)?;
    Ok(RowCount::Exact(field(&row, "n")?.parse().unwrap_or(0)))
}

pub async fn foreign_keys(
    pool: &MySqlPool,
    schema: &str,
    table: &str,
) -> Result<Vec<ForeignKey>, DbError> {
    let rows = sqlx::query(
        "select column_name as name, referenced_table_schema as target_schema,
                referenced_table_name as target_table, referenced_column_name as target
         from information_schema.key_column_usage
         where table_schema = ? and table_name = ? and referenced_table_name is not null
         order by constraint_name, ordinal_position",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let mut keys: Vec<ForeignKey> = Vec::new();
    for row in &rows {
        let column = field(row, "name")?;
        if keys.iter().any(|key| key.column == column) {
            continue;
        }
        keys.push(ForeignKey {
            column,
            schema: field(row, "target_schema")?,
            table: field(row, "target_table")?,
            target: field(row, "target")?,
        });
    }
    Ok(keys)
}

pub async fn table_structure(
    pool: &MySqlPool,
    schema: &str,
    table: &str,
) -> Result<Vec<StructureColumn>, DbError> {
    let rows = sqlx::query(
        "select c.column_name as name, c.column_type as type_name, c.is_nullable as nullable,
                c.column_default as column_default, c.extra as extra,
                c.column_comment as column_comment, c.data_type as data_type,
                c.character_set_name as charset_name, c.collation_name as collation_name,
                version() as server_version,
                (select cast(s.seq_in_index as char) from information_schema.statistics s
                 where s.table_schema = c.table_schema and s.table_name = c.table_name
                   and s.index_name = 'PRIMARY' and s.column_name = c.column_name) as key_position
         from information_schema.columns c
         where c.table_schema = ? and c.table_name = ? order by c.ordinal_position",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let keys = foreign_keys(pool, schema, table).await?;
    rows.iter()
        .map(|row| {
            let name = field(row, "name")?;
            let extra = field(row, "extra")?;
            let version = field(row, "server_version")?;
            let maria = version.to_ascii_lowercase().contains("mariadb");
            let raw_default = optional(row, "column_default")?;
            let ambiguous_default = maria
                && raw_default.is_some()
                && super::mysql_alter::ambiguous_maria_defaults(&version);
            let default = super::mysql_alter::catalog_default(
                raw_default,
                &field(row, "data_type")?,
                maria,
                &extra,
            );
            let comment = field(row, "column_comment")?;
            Ok(StructureColumn {
                mysql_attributes: Some(super::mysql_alter::Attributes {
                    charset: optional(row, "charset_name")?,
                    collation: optional(row, "collation_name")?,
                    extra,
                    ambiguous_default,
                }),
                foreign_keys: keys
                    .iter()
                    .filter(|key| key.column == name)
                    .map(|key| format!("{}.{}.{}", key.schema, key.table, key.target))
                    .collect(),
                name,
                type_name: field(row, "type_name")?,
                nullable: field(row, "nullable")? == "YES",
                default,
                key_position: optional(row, "key_position")?.and_then(|text| text.parse().ok()),
                checks: Vec::new(),
                comment: (!comment.is_empty()).then_some(comment),
            })
        })
        .collect()
}

pub async fn table_indexes(
    pool: &MySqlPool,
    schema: &str,
    table: &str,
) -> Result<Vec<TableIndex>, DbError> {
    let rows = sqlx::query(
        "select index_name as name, cast(non_unique as char) as non_unique,
                index_type as algorithm, index_comment as index_comment,
                -- MariaDB has no `expression` column: a functional part
                -- reads as one, on either server.
                coalesce(column_name, '(expression)') as part
         from information_schema.statistics
         where table_schema = ? and table_name = ?
         order by index_name = 'PRIMARY' desc, index_name, seq_in_index",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let mut indexes: Vec<TableIndex> = Vec::new();
    for row in &rows {
        let name = field(row, "name")?;
        let part = field(row, "part")?;
        if let Some(index) = indexes.iter_mut().find(|index| index.name == name) {
            index.columns.push(part);
            continue;
        }
        let unique = field(row, "non_unique")? == "0";
        let comment = field(row, "index_comment")?;
        indexes.push(TableIndex {
            constraint: if name == "PRIMARY" {
                Some("primary key".to_string())
            } else {
                None
            },
            name,
            algorithm: field(row, "algorithm")?.to_lowercase(),
            unique,
            columns: vec![part],
            condition: None,
            include: Vec::new(),
            storage_parameters: None,
            comment: (!comment.is_empty()).then_some(comment),
        });
    }
    Ok(indexes)
}

pub(super) async fn create_statement(
    pool: &MySqlPool,
    schema: &str,
    table: &str,
) -> Result<String, DbError> {
    let row = sqlx::query(&format!("show create table {}", relation(schema, table)))
        .fetch_one(pool)
        .await
        .map_err(failed)?;
    // The statement is the second column, named Create Table or Create View.
    Ok(format!("{};", text(&row, 1)?.unwrap_or_default()))
}

/// The server's table or view definition followed by its triggers.
pub async fn table_ddl(pool: &MySqlPool, schema: &str, table: &str) -> Result<TableDdl, DbError> {
    let mut script = create_statement(pool, schema, table).await?;
    for trigger in triggers(pool, schema, table).await? {
        script.push_str(&format!("\n\n{};", trigger.definition));
    }
    Ok(TableDdl {
        script,
        estimated_rows: None,
    })
}

pub async fn checks(pool: &MySqlPool, schema: &str, table: &str) -> Result<Vec<Check>, DbError> {
    let rows = sqlx::query(
        "select cc.constraint_name as name, cc.check_clause as definition
         from information_schema.check_constraints cc
         join information_schema.table_constraints tc
           on tc.constraint_schema = cc.constraint_schema
          and tc.constraint_name = cc.constraint_name
         where tc.table_schema = ? and tc.table_name = ? and tc.constraint_type = 'CHECK'
         order by cc.constraint_name",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let columns = columns(pool, schema, table).await?;
    rows.iter()
        .map(|row| {
            let definition = field(row, "definition")?;
            Ok(Check {
                name: field(row, "name")?,
                columns: columns
                    .iter()
                    .filter(|column| definition.contains(&quote(&column.name)))
                    .map(|column| column.name.clone())
                    .collect(),
                definition: format!("CHECK {definition}"),
            })
        })
        .collect()
}

pub async fn triggers(
    pool: &MySqlPool,
    schema: &str,
    table: &str,
) -> Result<Vec<Trigger>, DbError> {
    let rows = sqlx::query(
        "select trigger_name as name, event_manipulation as event, action_timing as timing,
                action_statement as statement
         from information_schema.triggers
         where event_object_schema = ? and event_object_table = ?
         order by action_timing, event_manipulation, action_order",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    rows.iter()
        .map(|row| {
            let (name, event, timing, statement) = (
                field(row, "name")?,
                field(row, "event")?,
                field(row, "timing")?,
                field(row, "statement")?,
            );
            Ok(Trigger {
                definition: format!(
                    "CREATE TRIGGER {} {timing} {event} ON {} FOR EACH ROW {statement}",
                    quote(&name),
                    quote(table)
                ),
                name,
                event,
                timing,
                statement,
                enabled: true,
            })
        })
        .collect()
}

/// Every table's columns in `schema`, for completion, in one read.
pub async fn catalog(pool: &MySqlPool, schema: &str) -> Result<Vec<TableColumns>, DbError> {
    let rows = sqlx::query(
        "select table_name as table_name, column_name as name, data_type as type_name,
                column_type as sql_type, column_key as column_key
         from information_schema.columns where table_schema = ?
         order by table_name, ordinal_position limit ?",
    )
    .bind(schema)
    .bind(super::metadata::CATALOG_COLUMN_LIMIT)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    let mut catalog: Vec<TableColumns> = Vec::new();
    for row in &rows {
        let table = field(row, "table_name")?;
        let column = Column {
            name: field(row, "name")?,
            type_name: field(row, "type_name")?.to_lowercase(),
            sql_type: field(row, "sql_type")?,
            primary_key: field(row, "column_key")? == "PRI",
        };
        match catalog.last_mut() {
            Some(last) if last.table == table => last.columns.push(column),
            _ => catalog.push(TableColumns {
                schema: schema.to_string(),
                table,
                columns: vec![column],
            }),
        }
    }
    Ok(catalog)
}

pub async fn execute(pool: &MySqlPool, statement: &str) -> Result<u64, DbError> {
    let result = sqlx::query(statement).execute(pool).await.map_err(failed)?;
    Ok(result.rows_affected())
}

/// The Process List's columns, in its order; `pid` first, for Kill.
pub const SESSIONS: &str = "select id as pid, user as user, db as `database`, \
     '' as application, host as client, command as state, \
     cast(sec_to_time(time) as char) as running_for, state as waiting, info as query \
     from information_schema.processlist where id <> connection_id() order by time desc";

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, type_name: &str) -> Column {
        Column {
            name: name.into(),
            type_name: type_name.into(),
            sql_type: type_name.into(),
            primary_key: false,
        }
    }

    #[test]
    fn names_are_quoted_with_backticks() {
        assert_eq!(quote("orders"), "`orders`");
        assert_eq!(quote("odd`name"), "`odd``name`");
        assert_eq!(relation("shop", "order items"), "`shop`.`order items`");
    }

    #[test]
    fn binary_and_bit_columns_read_as_text() {
        assert_eq!(
            text_of(&column("avatar", "blob")),
            "concat('x''', hex(`avatar`), '''')"
        );
        assert_eq!(
            text_of(&column("active", "bit")),
            "cast(`active` + 0 as char)"
        );
        assert_eq!(
            text_of(&column("total", "decimal")),
            "cast(`total` as char)"
        );
    }

    #[test]
    fn filters_bind_their_values() {
        let columns = [column("name", "varchar"), column("id", "int")];
        let conditions = [
            Condition {
                column: "name".into(),
                operator: Operator::Contains,
                value: "50%_off".into(),
            },
            Condition {
                column: "id".into(),
                operator: Operator::Greater,
                value: "9".into(),
            },
        ];
        let (sql, values) = where_clause(&conditions, &columns).unwrap();
        assert_eq!(sql, " where cast(`name` as char) like ? and `id` > ?");
        assert_eq!(values, ["%50\\%\\_off%", "9"]);
    }

    #[test]
    fn nulls_sort_last_and_the_key_breaks_ties() {
        let columns = [column("id", "int"), column("total", "decimal")];
        let sort = Sort {
            column: "total".into(),
            direction: SortDirection::Descending,
        };
        assert_eq!(
            order_by(Some(&sort), &["id".into()], &columns).unwrap(),
            " order by `total` is null, `total` desc, `id` asc"
        );
    }
}
