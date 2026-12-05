//! The database's structure: schemas, tables, and views.

use sqlx::{postgres::PgRow, query_scalar, Row};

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

/// A column of a table, as completion and the grid need it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// The internal PostgreSQL type name, such as `int4` or `timestamptz`.
    pub type_name: String,
    /// The type as SQL would write it, without a length or precision, such as
    /// `integer`, `character varying`, or `public.mood`. Made by PostgreSQL's
    /// `format_type`, which quotes and qualifies names as needed, so it can be
    /// used in a cast.
    pub sql_type: String,
    pub primary_key: bool,
}

impl Connection {
    /// Lists the schemas a user would browse.
    ///
    /// The databases on this server the user may connect to, by name:
    /// templates and databases that refuse connections are left out.
    pub async fn databases(&self) -> Result<Vec<String>, DbError> {
        query_scalar::<_, String>(
            "select datname
             from pg_database
             where datallowconn
               and not datistemplate
               and has_database_privilege(datname, 'CONNECT')
             order by datname",
        )
        .fetch_all(self.pool())
        .await
        .map_err(DbError::from_sqlx)
    }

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

impl Connection {
    /// Lists `table`'s columns in declaration order.
    pub async fn columns(&self, schema: &str, table: &str) -> Result<Vec<Column>, DbError> {
        Self::read_columns(self.pool(), schema, table).await
    }

    pub(super) async fn read_columns<'e>(
        executor: impl sqlx::PgExecutor<'e>,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Column>, DbError> {
        Self::read_column_metadata(executor, schema, table)
            .await?
            .iter()
            .map(|row| {
                let position: Option<i32> =
                    row.try_get("key_position").map_err(DbError::from_sqlx)?;
                decode_column(row, position.is_some())
            })
            .collect()
    }

    /// The columns and, if it covers the whole scan, the key in index order.
    pub(super) async fn read_page_columns<'e>(
        executor: impl sqlx::PgExecutor<'e>,
        schema: &str,
        table: &str,
    ) -> Result<(Vec<Column>, Vec<String>), DbError> {
        let rows = Self::read_column_metadata(executor, schema, table).await?;
        let mut columns = Vec::with_capacity(rows.len());
        let mut key = Vec::new();
        for row in &rows {
            let position: Option<i32> = row.try_get("key_position").map_err(DbError::from_sqlx)?;
            let column = decode_column(row, position.is_some())?;
            if let Some(position) = position {
                if row.try_get("key_covers_scan").map_err(DbError::from_sqlx)? {
                    key.push((position, column.name.clone()));
                }
            }
            columns.push(column);
        }
        key.sort_unstable_by_key(|(position, _)| *position);
        Ok((columns, key.into_iter().map(|(_, name)| name).collect()))
    }

    async fn read_column_metadata<'e>(
        executor: impl sqlx::PgExecutor<'e>,
        schema: &str,
        table: &str,
    ) -> Result<Vec<PgRow>, DbError> {
        // indkey is zero-based; only the first indnkeyatts entries are key
        // columns. A partitioned PK covers its partitions; an ordinary
        // table's PK doesn't constrain rows in its inheritance children.
        sqlx::query(
            "select a.attname as name,
                    t.typname as type_name,
                    format_type(a.atttypid, null) as sql_type,
                    array_position((i.indkey::int2[])[0:i.indnkeyatts - 1], a.attnum) as key_position,
                    c.relkind = 'p' or (c.relkind = 'r' and not exists (
                        select 1 from pg_inherits where inhparent = c.oid
                    )) as key_covers_scan
             from pg_attribute a
             join pg_class c on c.oid = a.attrelid
             join pg_namespace n on n.oid = c.relnamespace
             join pg_type t on t.oid = a.atttypid
             left join pg_index i on i.indrelid = c.oid and i.indisprimary and i.indisvalid
             where n.nspname = $1
               and c.relname = $2
               and a.attnum > 0
               and not a.attisdropped
             order by a.attnum",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(executor)
        .await
        .map_err(DbError::from_sqlx)
    }
}

fn decode_column(row: &PgRow, primary_key: bool) -> Result<Column, DbError> {
    Ok(Column {
        name: row.try_get("name").map_err(DbError::from_sqlx)?,
        type_name: row.try_get("type_name").map_err(DbError::from_sqlx)?,
        sql_type: row.try_get("sql_type").map_err(DbError::from_sqlx)?,
        primary_key,
    })
}

/// A table or view and its columns, for completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableColumns {
    pub schema: String,
    pub table: String,
    pub columns: Vec<Column>,
}

/// Columns read for completion, at most; a database past this completes from
/// the first ones by schema and table name.
pub const CATALOG_COLUMN_LIMIT: i64 = 100_000;

impl Connection {
    /// The schemas an unqualified name is looked up in, in order
    /// (`current_schemas(false)`: the search path's schemas that exist,
    /// without the implicit `pg_catalog`).
    pub async fn search_path(&self) -> Result<Vec<String>, DbError> {
        sqlx::query_scalar("select unnest(current_schemas(false))::text")
            .fetch_all(self.pool())
            .await
            .map_err(DbError::from_sqlx)
    }

    /// Every user table's and view's columns, in one query, ordered by
    /// schema, table, and column position. System schemas are left out, as in
    /// [`Self::schemas`].
    pub async fn catalog(&self) -> Result<Vec<TableColumns>, DbError> {
        let rows = sqlx::query(
            "select n.nspname as schema,
                    c.relname as table_name,
                    a.attname as name,
                    t.typname as type_name,
                    format_type(a.atttypid, null) as sql_type,
                    exists (
                        select 1
                        from pg_index i
                        where i.indrelid = c.oid
                          and i.indisprimary and i.indisvalid
                          and a.attnum = any((i.indkey::int2[])[0:i.indnkeyatts - 1])
                    ) as primary_key
             from pg_class c
             join pg_namespace n on n.oid = c.relnamespace
             join pg_attribute a on a.attrelid = c.oid
             join pg_type t on t.oid = a.atttypid
             where c.relkind in ('r', 'v', 'm', 'p', 'f')
               and n.nspname <> 'information_schema'
               and n.nspname not like 'pg\\_%'
               and a.attnum > 0
               and not a.attisdropped
             order by n.nspname, c.relname, a.attnum
             limit $1",
        )
        .bind(CATALOG_COLUMN_LIMIT)
        .fetch_all(self.pool())
        .await
        .map_err(DbError::from_sqlx)?;

        let mut tables: Vec<TableColumns> = Vec::new();
        for row in rows {
            let schema: String = row.try_get("schema").map_err(DbError::from_sqlx)?;
            let table: String = row.try_get("table_name").map_err(DbError::from_sqlx)?;
            let primary_key = row.try_get("primary_key").map_err(DbError::from_sqlx)?;
            let column = decode_column(&row, primary_key)?;
            match tables.last_mut() {
                Some(last) if last.schema == schema && last.table == table => {
                    last.columns.push(column)
                }
                _ => tables.push(TableColumns {
                    schema,
                    table,
                    columns: vec![column],
                }),
            }
        }
        Ok(tables)
    }
}
