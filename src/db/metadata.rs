//! The database's structure: schemas, tables, views, and functions.

use sqlx::{postgres::PgRow, query_scalar, Row};

use super::{Access, Connection, DbError};

/// A table or view inside a schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub schema: String,
    pub name: String,
    pub kind: TableKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableKind {
    /// A table, partitioned table, or foreign table.
    BaseTable,
    View,
    MaterializedView,
}

/// A function or procedure in a schema, as the sidebar lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub schema: String,
    pub name: String,
    /// The arguments as SQL writes them: `customer integer, since date`.
    pub arguments: String,
    /// What it returns (`bigint`, `SETOF orders`); `None` for a procedure.
    pub result: Option<String>,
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
        if self.sqlite().is_some() {
            return Ok(Vec::new());
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::databases(pool).await;
        }
        query_scalar::<_, String>(
            "select datname
             from pg_database
             where datallowconn
               and not datistemplate
               and has_database_privilege(datname, 'CONNECT')
             order by datname",
        )
        .fetch_all(self.pool()?)
        .await
        .map_err(DbError::from_sqlx)
    }

    /// PostgreSQL's own schemas (`pg_catalog`, `pg_toast`, and the rest of the
    /// `pg_` prefix) and `information_schema` are hidden: they are not part of
    /// the user's data.
    pub async fn schemas(&self) -> Result<Vec<String>, DbError> {
        if self.sqlite().is_some() {
            return Ok(vec![super::sqlite::MAIN.to_string()]);
        }
        if let Some(pool) = self.mysql() {
            // A connection has one database; ⌘K opens another.
            return Ok(vec![super::mysql::current_database(pool).await?]);
        }
        query_scalar::<_, String>(
            "select nspname
             from pg_namespace
             where nspname <> 'information_schema'
               and nspname not like 'pg\\_%'
             order by nspname",
        )
        .fetch_all(self.pool()?)
        .await
        .map_err(DbError::from_sqlx)
    }

    /// Lists the tables, views and materialized views in `schema` that the
    /// user owns or holds a privilege on, ordered by name.
    ///
    /// Read from `pg_class`, not `information_schema.tables`, which leaves
    /// materialized views out.
    pub async fn tables(&self, schema: &str) -> Result<Vec<Table>, DbError> {
        if let Some(pool) = self.sqlite() {
            return super::sqlite::tables(pool).await;
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::tables(pool, schema).await;
        }
        let rows = sqlx::query(
            "select c.relname as name, c.relkind::text as kind
             from pg_catalog.pg_class c
             join pg_catalog.pg_namespace n on n.oid = c.relnamespace
             where n.nspname = $1
               and c.relkind in ('r', 'p', 'f', 'v', 'm')
               and (pg_catalog.pg_has_role(c.relowner, 'USAGE')
                    or pg_catalog.has_table_privilege(c.oid,
                         'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'))
             order by c.relname",
        )
        .bind(schema)
        .fetch_all(self.pool()?)
        .await
        .map_err(DbError::from_sqlx)?;

        rows.into_iter()
            .map(|row| {
                let name: String = row.try_get("name").map_err(DbError::from_sqlx)?;
                let kind: String = row.try_get("kind").map_err(DbError::from_sqlx)?;
                Ok(Table {
                    schema: schema.to_string(),
                    name,
                    kind: match kind.as_str() {
                        "v" => TableKind::View,
                        "m" => TableKind::MaterializedView,
                        _ => TableKind::BaseTable,
                    },
                })
            })
            .collect()
    }

    /// Lists the functions and procedures in `schema`, by name then
    /// arguments. Aggregates, window functions, and the members of an
    /// extension (`pgcrypto`'s dozens) are left out.
    pub async fn functions(&self, schema: &str) -> Result<Vec<Function>, DbError> {
        if self.sqlite().is_some() {
            return Ok(Vec::new());
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::functions(pool, schema).await;
        }
        let rows = sqlx::query(
            "select p.proname as name,
                    pg_catalog.pg_get_function_identity_arguments(p.oid) as arguments,
                    case when p.prokind = 'p' then null
                         else pg_catalog.pg_get_function_result(p.oid) end as result
             from pg_catalog.pg_proc p
             join pg_catalog.pg_namespace n on n.oid = p.pronamespace
             where n.nspname = $1
               and p.prokind in ('f', 'p')
               and not exists (select 1 from pg_catalog.pg_depend d
                               where d.classid = 'pg_catalog.pg_proc'::regclass
                                 and d.objid = p.oid and d.deptype = 'e')
             order by p.proname, 2",
        )
        .bind(schema)
        .fetch_all(self.pool()?)
        .await
        .map_err(DbError::from_sqlx)?;

        rows.into_iter()
            .map(|row| {
                Ok(Function {
                    schema: schema.to_string(),
                    name: row.try_get("name").map_err(DbError::from_sqlx)?,
                    arguments: row.try_get("arguments").map_err(DbError::from_sqlx)?,
                    result: row.try_get("result").map_err(DbError::from_sqlx)?,
                })
            })
            .collect()
    }
}

/// A visible column and its definitions for the Structure view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructureColumn {
    /// Attributes that CHANGE COLUMN must restate on MySQL and MariaDB.
    pub mysql_attributes: Option<super::mysql_alter::Attributes>,
    pub name: String,
    /// PostgreSQL's SQL type name, including any length or precision.
    pub type_name: String,
    pub nullable: bool,
    /// The column default, not a generated column's expression.
    pub default: Option<String>,
    /// The one-based position in the declared primary key, if any.
    pub key_position: Option<i32>,
    /// The schema, relation and target column for each foreign key mapping.
    pub foreign_keys: Vec<String>,
    pub checks: Vec<String>,
    pub comment: Option<String>,
}

/// A one-column foreign key: `column` holds values of `target` in
/// `schema.table`. Keys over several columns aren't followed from one cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignKey {
    pub column: String,
    pub schema: String,
    pub table: String,
    pub target: String,
}

/// An index on a table, as the Index view lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableIndex {
    pub name: String,
    /// The access method: btree, hash, gin, and so on.
    pub algorithm: String,
    pub unique: bool,
    /// Key columns and expressions, in index order.
    pub columns: Vec<String>,
    /// The partial index's predicate, if it has one.
    pub condition: Option<String>,
    /// Columns stored in the index but not searched.
    pub include: Vec<String>,
    pub storage_parameters: Option<String>,
    pub comment: Option<String>,
    /// The constraint the index backs (a primary key, a unique or exclusion
    /// constraint); such an index goes only with its constraint.
    pub constraint: Option<String>,
}

impl Connection {
    /// `table`'s one-column foreign keys, by column position. A column in
    /// several such keys gets the first by constraint name.
    pub async fn foreign_keys(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<ForeignKey>, DbError> {
        if let Some(pool) = self.sqlite() {
            return super::sqlite::foreign_keys(pool, table).await;
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::foreign_keys(pool, schema, table).await;
        }
        self.read_transaction(Access::ReadOnly, None, async |tx| {
            sqlx::query(
                "select distinct on (a.attnum)
                        a.attname as column_name,
                        rn.nspname as target_schema,
                        rc.relname as target_table,
                        ra.attname as target_column
                 from pg_catalog.pg_constraint fk
                 join pg_catalog.pg_class c on c.oid = fk.conrelid
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 join pg_catalog.pg_attribute a on a.attrelid = c.oid and a.attnum = fk.conkey[1]
                 join pg_catalog.pg_class rc on rc.oid = fk.confrelid
                 join pg_catalog.pg_namespace rn on rn.oid = rc.relnamespace
                 join pg_catalog.pg_attribute ra on ra.attrelid = rc.oid and ra.attnum = fk.confkey[1]
                 where fk.contype = 'f'
                   and pg_catalog.cardinality(fk.conkey) = 1
                   and n.nspname = $1
                   and c.relname = $2
                 order by a.attnum, fk.conname",
            )
            .bind(schema)
            .bind(table)
            .try_map(|row: PgRow| {
                Ok(ForeignKey {
                    column: row.try_get("column_name")?,
                    schema: row.try_get("target_schema")?,
                    table: row.try_get("target_table")?,
                    target: row.try_get("target_column")?,
                })
            })
            .fetch_all(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)
        })
        .await
    }

    /// Lists `table`'s visible columns and their definitions in declaration order.
    pub async fn table_structure(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<StructureColumn>, DbError> {
        if let Some(pool) = self.sqlite() {
            return super::sqlite::table_structure(pool, table).await;
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::table_structure(pool, schema, table).await;
        }
        self.read_transaction(Access::ReadOnly, None, async |tx| {
            sqlx::query(
                "select a.attname as name,
                        pg_catalog.format_type(a.atttypid, a.atttypmod) as type_name,
                        not (a.attnotnull or (t.typtype = 'd' and t.typnotnull)) as nullable,
                        case when a.attgenerated = '' then pg_catalog.pg_get_expr(d.adbin, d.adrelid)
                             end as column_default,
                        pg_catalog.array_position(pk.conkey, a.attnum) as key_position,
                        array(
                            select pg_catalog.format('%I.%I.%I', rn.nspname, rc.relname, ra.attname)
                            from pg_catalog.pg_constraint fk
                            join pg_catalog.generate_subscripts(fk.conkey, 1) as mapping(position)
                              on fk.conkey[mapping.position] = a.attnum
                            join pg_catalog.pg_class rc on rc.oid = fk.confrelid
                            join pg_catalog.pg_namespace rn on rn.oid = rc.relnamespace
                            join pg_catalog.pg_attribute ra on ra.attrelid = rc.oid
                              and ra.attnum = fk.confkey[mapping.position]
                            where fk.conrelid = c.oid and fk.contype = 'f'
                            order by fk.conname, fk.oid, mapping.position
                        ) as foreign_keys,
                        array(
                            select pg_catalog.pg_get_expr(chk.conbin, chk.conrelid)
                            from pg_catalog.pg_constraint chk
                            where chk.conrelid = c.oid and chk.contype = 'c'
                              -- A whole-row reference is cataloged as attribute 0.
                              and (a.attnum = any(chk.conkey) or 0 = any(chk.conkey))
                            order by chk.conname, chk.oid
                        ) as checks,
                        pg_catalog.col_description(c.oid, a.attnum) as comment
                 from pg_catalog.pg_class c
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 join pg_catalog.pg_attribute a on a.attrelid = c.oid
                 join pg_catalog.pg_type t on t.oid = a.atttypid
                 left join pg_catalog.pg_attrdef d on d.adrelid = c.oid and d.adnum = a.attnum
                 left join pg_catalog.pg_constraint pk on pk.conrelid = c.oid and pk.contype = 'p'
                 where n.nspname = $1
                   and c.relname = $2
                   and c.relkind in ('r', 'v', 'm', 'f', 'p')
                   and a.attnum > 0 and not a.attisdropped
                   and not pg_catalog.pg_is_other_temp_schema(n.oid)
                   and (pg_catalog.pg_has_role(c.relowner, 'USAGE')
                        or pg_catalog.has_column_privilege(c.oid, a.attnum,
                                                           'SELECT, INSERT, UPDATE, REFERENCES'))
                 order by a.attnum",
            )
            .bind(schema)
            .bind(table)
            .try_map(|row: PgRow| {
                Ok(StructureColumn {
                    mysql_attributes: None,
                    name: row.try_get("name")?,
                    type_name: row.try_get("type_name")?,
                    nullable: row.try_get("nullable")?,
                    default: row.try_get("column_default")?,
                    key_position: row.try_get("key_position")?,
                    foreign_keys: row.try_get("foreign_keys")?,
                    checks: row.try_get("checks")?,
                    comment: row.try_get("comment")?,
                })
            })
            .fetch_all(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)
        })
        .await
    }

    /// Lists `table`'s indexes, the primary key first, then by name.
    pub async fn table_indexes(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<TableIndex>, DbError> {
        if let Some(pool) = self.sqlite() {
            return super::sqlite::table_indexes(pool, table).await;
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::table_indexes(pool, schema, table).await;
        }
        self.read_transaction(Access::ReadOnly, None, async |tx| {
            sqlx::query(
                "select i.relname as name,
                        am.amname as algorithm,
                        idx.indisunique as is_unique,
                        array(select pg_catalog.pg_get_indexdef(idx.indexrelid, key, true)
                              from pg_catalog.generate_series(1, idx.indnkeyatts) as key
                              order by key) as columns,
                        pg_catalog.pg_get_expr(idx.indpred, idx.indrelid) as condition,
                        array(select pg_catalog.pg_get_indexdef(idx.indexrelid, key, true)
                              from pg_catalog.generate_series(idx.indnkeyatts + 1, idx.indnatts) as key
                              order by key) as include,
                        nullif(array_to_string(i.reloptions, ', '), '') as storage_parameters,
                        pg_catalog.obj_description(i.oid, 'pg_class') as comment,
                        (select con.conname from pg_catalog.pg_constraint con
                         where con.conindid = idx.indexrelid
                           and con.conrelid = idx.indrelid
                         limit 1) as constraint_name
                 from pg_catalog.pg_index idx
                 join pg_catalog.pg_class i on i.oid = idx.indexrelid
                 join pg_catalog.pg_class c on c.oid = idx.indrelid
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 join pg_catalog.pg_am am on am.oid = i.relam
                 where n.nspname = $1
                   and c.relname = $2
                 order by idx.indisprimary desc, i.relname",
            )
            .bind(schema)
            .bind(table)
            .try_map(|row: PgRow| {
                Ok(TableIndex {
                    name: row.try_get("name")?,
                    algorithm: row.try_get("algorithm")?,
                    unique: row.try_get("is_unique")?,
                    columns: row.try_get("columns")?,
                    condition: row.try_get("condition")?,
                    include: row.try_get("include")?,
                    storage_parameters: row.try_get("storage_parameters")?,
                    comment: row.try_get("comment")?,
                    constraint: row.try_get("constraint_name")?,
                })
            })
            .fetch_all(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)
        })
        .await
    }

    /// Lists `table`'s columns in declaration order.
    pub async fn columns(&self, schema: &str, table: &str) -> Result<Vec<Column>, DbError> {
        if let Some(pool) = self.sqlite() {
            return super::sqlite::columns(pool, table).await;
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::columns(pool, schema, table).await;
        }
        Self::read_columns(self.pool()?, schema, table).await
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
        if self.sqlite().is_some() {
            return Ok(vec![super::sqlite::MAIN.to_string()]);
        }
        if let Some(pool) = self.mysql() {
            return Ok(vec![super::mysql::current_database(pool).await?]);
        }
        sqlx::query_scalar("select unnest(current_schemas(false))::text")
            .fetch_all(self.pool()?)
            .await
            .map_err(DbError::from_sqlx)
    }

    /// Every user table's and view's columns, in one query, ordered by
    /// schema, table, and column position. System schemas are left out, as in
    /// [`Self::schemas`].
    pub async fn catalog(&self) -> Result<Vec<TableColumns>, DbError> {
        if let Some(pool) = self.sqlite() {
            return super::sqlite::catalog(pool).await;
        }
        if let Some(pool) = self.mysql() {
            let database = super::mysql::current_database(pool).await?;
            return super::mysql::catalog(pool, &database).await;
        }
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
        .fetch_all(self.pool()?)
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
