//! Reading a table's rows for the data grid.
//!
//! Every value comes back as PostgreSQL's own text form (`::text`), so any
//! type, including arrays, JSON, ranges, and user-defined enums, displays the
//! way `psql` would show it, and NULL stays distinct from an empty string.
//!
//! The read runs inside a `READ ONLY` transaction that is always rolled back,
//! with a statement timeout, so opening a table can never change it or hang the
//! connection.
//!
//! Filters become a `where` clause whose values are always bound parameters:
//! what someone types into a filter never becomes part of the SQL text.

use sqlx::{
    postgres::{PgDatabaseError, PgRow},
    Row,
};

use futures_util::StreamExt;

use super::{Access, Column, Connection, DbError, ReadCancellation};

/// The rows of one table, as the grid shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSet {
    pub columns: Vec<Column>,
    /// One entry per row, one value per column; `None` is SQL NULL.
    pub rows: Vec<Vec<Option<String>>>,
    /// More rows matched beyond the end of this result.
    pub truncated: bool,
}

/// A table's size: counted, or the planner's estimate for a large one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowCount {
    Exact(u64),
    Estimated(u64),
}

/// A page of table rows, or a capped preview when the scan has no usable key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TablePage {
    /// The columns read: all of them but the hidden ones.
    pub rows: RowSet,
    /// Every column the table has, hidden or not, primary key marked.
    pub columns: Vec<Column>,
    /// Whether the full scan has a primary key usable for paging.
    pub pageable: bool,
}

/// Which column to order by before applying any primary-key tie-breaker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: String,
    pub direction: SortDirection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

/// How a filter compares a column with its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Equals,
    NotEquals,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    IsNull,
    IsNotNull,
    /// The value is a condition in SQL, used as written; the column is ignored.
    RawSql,
}

impl Operator {
    pub const ALL: [Self; 13] = [
        Self::Equals,
        Self::NotEquals,
        Self::Less,
        Self::LessOrEqual,
        Self::Greater,
        Self::GreaterOrEqual,
        Self::Contains,
        Self::NotContains,
        Self::StartsWith,
        Self::EndsWith,
        Self::IsNull,
        Self::IsNotNull,
        Self::RawSql,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Equals => "=",
            Self::NotEquals => "≠",
            Self::Less => "<",
            Self::LessOrEqual => "≤",
            Self::Greater => ">",
            Self::GreaterOrEqual => "≥",
            Self::Contains => "contains",
            Self::NotContains => "doesn't contain",
            Self::StartsWith => "starts with",
            Self::EndsWith => "ends with",
            Self::IsNull => "is NULL",
            Self::IsNotNull => "is not NULL",
            Self::RawSql => "raw SQL",
        }
    }

    /// Whether the operator compares against a typed value.
    pub fn takes_value(self) -> bool {
        !matches!(self, Self::IsNull | Self::IsNotNull)
    }
}

/// One filter: `column operator value`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    pub column: String,
    pub operator: Operator,
    /// Ignored by operators that take no value.
    pub value: String,
}

/// Where [`Connection::export_rows`] sends what it reads.
pub trait RowSink: Send {
    fn columns(&mut self, columns: &[Column]) -> Result<(), String>;
    fn row(&mut self, values: &[Option<String>]) -> Result<(), String>;
}

impl Connection {
    /// Reads up to `limit` rows of `schema.table` that meet every condition,
    /// in the server's order.
    pub async fn rows(
        &self,
        schema: &str,
        table: &str,
        conditions: &[Condition],
        limit: usize,
    ) -> Result<RowSet, DbError> {
        self.read_rows(schema, table, conditions, limit, None).await
    }

    /// Like [`Self::rows`], with a handle that can stop the read.
    pub async fn rows_cancellable(
        &self,
        schema: &str,
        table: &str,
        conditions: &[Condition],
        limit: usize,
        cancellation: ReadCancellation,
    ) -> Result<RowSet, DbError> {
        self.read_rows(schema, table, conditions, limit, Some(cancellation))
            .await
    }

    /// How many rows `schema.table` has: counted exactly, unless the
    /// planner's estimate is above `estimate_above` (or the count would be
    /// slow), when the estimate is returned. A table never analyzed has no
    /// estimate and is counted.
    pub async fn row_count(
        &self,
        schema: &str,
        table: &str,
        estimate_above: u64,
    ) -> Result<RowCount, DbError> {
        if let Some(pool) = self.sqlite() {
            let _ = (schema, estimate_above);
            return super::sqlite::row_count(pool, table).await;
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::row_count(pool, schema, table, estimate_above).await;
        }
        let target = format!("{}.{}", quote_ident(schema), quote_ident(table));
        let estimate: Option<f32> = sqlx::query_scalar(
            "select c.reltuples from pg_catalog.pg_class c
             join pg_catalog.pg_namespace n on n.oid = c.relnamespace
             where n.nspname = $1 and c.relname = $2",
        )
        .bind(schema)
        .bind(table)
        .fetch_optional(self.pool()?)
        .await
        .map_err(DbError::from_sqlx)?;
        // -1 (PostgreSQL 14+) or 0 with pages: never analyzed.
        if let Some(estimate) = estimate.filter(|estimate| *estimate >= 0.0) {
            let estimate = estimate.round() as u64;
            if estimate > estimate_above {
                return Ok(RowCount::Estimated(estimate));
            }
        }
        self.read_transaction(super::Access::ReadOnly, None, async |tx| {
            let count: i64 = sqlx::query_scalar(&format!("select count(*) from {target}"))
                .fetch_one(&mut **tx)
                .await
                .map_err(DbError::from_sqlx)?;
            Ok(RowCount::Exact(count.max(0) as u64))
        })
        .await
    }

    /// Reads a page in native PostgreSQL order, with NULLs last. The primary
    /// key provides the default order and breaks ties in explicit sorts.
    /// Without a key covering the scan, reads a preview from offset zero.
    #[expect(clippy::too_many_arguments, reason = "table grid paging API")]
    pub async fn table_page(
        &self,
        schema: &str,
        table: &str,
        conditions: &[Condition],
        sort: Option<&Sort>,
        offset: usize,
        limit: usize,
        cancellation: ReadCancellation,
    ) -> Result<TablePage, DbError> {
        let request = PageRequest {
            conditions,
            sort,
            offset,
            limit,
            hidden: &[],
        };
        self.table_page_showing(schema, table, request, cancellation)
            .await
    }

    /// [`Self::table_page`] without the `hidden` columns in its SELECT. The
    /// primary key is always read: rows are written back by it, and part of a
    /// key could match other rows. Filters and the sort may still name a
    /// hidden column.
    pub async fn table_page_showing(
        &self,
        schema: &str,
        table: &str,
        request: PageRequest<'_>,
        mut cancellation: ReadCancellation,
    ) -> Result<TablePage, DbError> {
        if let Some(pool) = self.sqlite() {
            let _ = (schema, &cancellation);
            return super::sqlite::table_page(pool, table, request).await;
        }
        if let Some(pool) = self.mysql() {
            let _ = &cancellation;
            return super::mysql::table_page(pool, schema, table, request).await;
        }
        let PageRequest {
            conditions,
            sort,
            offset,
            limit,
            hidden,
        } = request;
        let (fetch_limit, offset) = page_bounds(limit, offset)?;
        let (columns, shown, fetched, pageable) = self
            .read_transaction(Access::ReadOnly, Some(&mut cancellation), async |tx| {
                let relation = format!("{}.{}", quote_ident(schema), quote_ident(table));
                // Acquire the scan's read locks before examining its primary key.
                // LIMIT 0 takes the normal SELECT locks, even for views, without reading rows.
                sqlx::query(&format!("select 1 from {relation} limit 0"))
                    .execute(&mut **tx)
                    .await
                    .map_err(DbError::from_sqlx)?;
                let (columns, key) = Self::read_page_columns(&mut **tx, schema, table).await?;
                let pageable = !key.is_empty();
                let filter = where_clause(conditions, &columns).map_err(DbError::Failed)?;
                let shown = shown_columns(&columns, hidden);
                let statement = page_statement(&relation, &columns, &shown, &filter, sort, &key)?;
                let mut query = sqlx::query(&statement);
                for value in filter.values {
                    query = query.bind(value);
                }
                let fetched = query
                    .bind(fetch_limit)
                    .bind(if pageable { offset } else { 0 })
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(|error| page_error(error, sort))?;
                Ok((columns, shown, fetched, pageable))
            })
            .await?;
        Ok(TablePage {
            rows: to_row_set(shown, fetched, limit)?,
            columns,
            pageable,
        })
    }

    /// Streams every row of `schema.table` that meets the conditions to
    /// `sink`, in `sort` order and then the primary key's (so the output is
    /// stable), with no row limit and no statement timeout. The sink gets the
    /// columns before any row. Returns how many rows were read. An `Err` from
    /// the sink stops the read with that message.
    pub async fn export_rows(
        &self,
        schema: &str,
        table: &str,
        conditions: &[Condition],
        sort: Option<&Sort>,
        mut cancellation: ReadCancellation,
        sink: &mut dyn RowSink,
    ) -> Result<u64, DbError> {
        if self.sqlite().is_some() || self.mysql().is_some() {
            return self
                .export_in_pages(schema, table, conditions, sort, cancellation, sink)
                .await;
        }
        self.read_transaction_with(
            Access::ReadOnly,
            None,
            Some(&mut cancellation),
            async |tx| {
                let relation = format!("{}.{}", quote_ident(schema), quote_ident(table));
                let (found, key) = Self::read_page_columns(&mut **tx, schema, table).await?;
                sink.columns(&found).map_err(DbError::Failed)?;
                let filter = where_clause(conditions, &found).map_err(DbError::Failed)?;
                let statement = export_statement(&relation, &found, &filter, sort, &key)?;
                let mut query = sqlx::query(&statement);
                for value in filter.values {
                    query = query.bind(value);
                }
                let mut rows = query.fetch(&mut **tx);
                let mut count = 0;
                let mut values = Vec::with_capacity(found.len());
                while let Some(row) = rows.next().await {
                    let row = row.map_err(|error| page_error(error, sort))?;
                    values.clear();
                    for index in 0..found.len() {
                        values.push(
                            row.try_get::<Option<String>, _>(index)
                                .map_err(DbError::from_sqlx)?,
                        );
                    }
                    sink.row(&values).map_err(DbError::Failed)?;
                    count += 1;
                }
                Ok(count)
            },
        )
        .await
    }

    /// SQLite and MySQL: page after page through the table's own reads,
    /// as the grid shows them, until the last; one read for a view or a
    /// table without a key, which can't be paged.
    async fn export_in_pages(
        &self,
        schema: &str,
        table: &str,
        conditions: &[Condition],
        sort: Option<&Sort>,
        mut cancellation: ReadCancellation,
        sink: &mut dyn RowSink,
    ) -> Result<u64, DbError> {
        const PAGE: usize = 5_000;
        let mut offset = 0;
        let mut count = 0;
        loop {
            if cancellation.is_cancelled() {
                return Err(DbError::Cancelled);
            }
            let (_handle, page_cancellation) = super::cancellable_read();
            let page = self
                .table_page_showing(
                    schema,
                    table,
                    PageRequest {
                        conditions,
                        sort,
                        offset,
                        limit: PAGE,
                        hidden: &[],
                    },
                    page_cancellation,
                )
                .await?;
            if offset == 0 {
                sink.columns(&page.columns).map_err(DbError::Failed)?;
            }
            if !page.pageable {
                let rows = self
                    .read_rows(schema, table, conditions, usize::MAX / 2, None)
                    .await?;
                for row in &rows.rows {
                    sink.row(row).map_err(DbError::Failed)?;
                }
                return Ok(rows.rows.len() as u64);
            }
            // A table without a primary key pages by SQLite's rowid, read
            // first and not one of the table's columns.
            let skip = page.rows.columns.len().saturating_sub(page.columns.len());
            for row in &page.rows.rows {
                sink.row(&row[skip..]).map_err(DbError::Failed)?;
                count += 1;
            }
            if !page.rows.truncated {
                return Ok(count);
            }
            offset += PAGE;
        }
    }

    async fn read_rows(
        &self,
        schema: &str,
        table: &str,
        conditions: &[Condition],
        limit: usize,
        mut cancellation: Option<ReadCancellation>,
    ) -> Result<RowSet, DbError> {
        if let Some(pool) = self.sqlite() {
            let _ = (schema, &cancellation);
            return super::sqlite::rows(pool, table, conditions, limit).await;
        }
        if let Some(pool) = self.mysql() {
            let _ = &cancellation;
            return super::mysql::rows(pool, schema, table, conditions, limit).await;
        }
        let (columns, fetched) = self
            .read_transaction(Access::ReadOnly, cancellation.as_mut(), async |tx| {
                let columns = Self::read_columns(&mut **tx, schema, table).await?;
                let filter = where_clause(conditions, &columns).map_err(DbError::Failed)?;
                let statement = select_statement(schema, table, &columns, &filter.sql, limit);
                let mut query = sqlx::query(&statement);
                for value in filter.values {
                    query = query.bind(value);
                }
                let fetched = query
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(DbError::from_sqlx)?;
                Ok((columns, fetched))
            })
            .await?;

        to_row_set(columns, fetched, limit)
    }
}

fn page_error(error: sqlx::Error, sort: Option<&Sort>) -> DbError {
    if let (Some(sort), sqlx::Error::Database(database)) = (sort, &error) {
        if database
            .try_downcast_ref::<PgDatabaseError>()
            .is_some_and(|pg| {
                pg.code() == "42883" && pg.routine() == Some("get_sort_group_operators")
            })
        {
            return DbError::UnsupportedSort(sort.column.clone());
        }
    }
    DbError::from_sqlx(error)
}

fn to_row_set(columns: Vec<Column>, fetched: Vec<PgRow>, limit: usize) -> Result<RowSet, DbError> {
    // One extra row was asked for, to learn whether there are more.
    let truncated = fetched.len() > limit;
    let rows = fetched
        .into_iter()
        .take(limit)
        .map(|row| {
            (0..columns.len())
                .map(|index| row.try_get::<Option<String>, _>(index))
                .collect::<Result<Vec<_>, _>>()
                .map_err(DbError::from_sqlx)
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(RowSet {
        columns,
        rows,
        truncated,
    })
}

/// Quotes an identifier the way PostgreSQL's `quote_ident` always would.
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A `where` clause and the values for its `$1`, `$2`, … parameters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WhereClause {
    /// Empty when there are no conditions; otherwise starts with ` where `.
    pub sql: String,
    pub values: Vec<String>,
}

/// Builds the `where` clause for `conditions`, joined with `and`.
///
/// - Comparisons cast the parameter to the column's type, so `id > 9` compares
///   numbers and dates compare as dates. A value the type can't accept is
///   reported by the server ("invalid input syntax for type integer").
/// - Text matches compare the column's text form case-insensitively, with `%`,
///   `_`, and `\` in the value matched literally.
///
/// - A raw SQL condition is used as written, in brackets, and needs no
///   column; an empty one is left out. Table reads are read-only, so it can't
///   write.
///
/// Fails when a condition names a column the table doesn't have.
pub fn where_clause(conditions: &[Condition], columns: &[Column]) -> Result<WhereClause, String> {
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
        let column = columns
            .iter()
            .find(|column| column.name == condition.column)
            .ok_or_else(|| format!("This table has no column named {}.", condition.column))?;
        let name = quote_ident(&column.name);

        let mut parameter = |value: String| {
            values.push(value);
            format!("${}", values.len())
        };
        let typed = |parameter: String| format!("cast({parameter} as {})", column.sql_type);

        let part = match condition.operator {
            Operator::RawSql => unreachable!("raw SQL is handled above"),
            Operator::IsNull => format!("{name} is null"),
            Operator::IsNotNull => format!("{name} is not null"),
            Operator::Equals => format!("{name} = {}", typed(parameter(condition.value.clone()))),
            Operator::NotEquals => {
                format!("{name} <> {}", typed(parameter(condition.value.clone())))
            }
            Operator::Less => format!("{name} < {}", typed(parameter(condition.value.clone()))),
            Operator::LessOrEqual => {
                format!("{name} <= {}", typed(parameter(condition.value.clone())))
            }
            Operator::Greater => format!("{name} > {}", typed(parameter(condition.value.clone()))),
            Operator::GreaterOrEqual => {
                format!("{name} >= {}", typed(parameter(condition.value.clone())))
            }
            Operator::Contains => format!(
                "{name}::text ilike {}",
                parameter(format!("%{}%", escape_like(&condition.value)))
            ),
            Operator::NotContains => format!(
                "{name}::text not ilike {}",
                parameter(format!("%{}%", escape_like(&condition.value)))
            ),
            Operator::StartsWith => format!(
                "{name}::text ilike {}",
                parameter(format!("{}%", escape_like(&condition.value)))
            ),
            Operator::EndsWith => format!(
                "{name}::text ilike {}",
                parameter(format!("%{}", escape_like(&condition.value)))
            ),
        };
        parts.push(part);
    }

    Ok(WhereClause {
        sql: if parts.is_empty() {
            String::new()
        } else {
            format!(" where {}", parts.join(" and "))
        },
        values,
    })
}

/// Escapes `\`, `%`, and `_` so a `like` pattern matches them literally
/// (backslash is `like`'s default escape character).
pub fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// `select "a"::text, "b"::text from "schema"."table"<where> limit <limit + 1>`.
///
/// Names are quoted, never interpolated raw, the `where` clause carries only
/// parameters, and the limit is a number, so nothing typed or taken from the
/// catalog can change the statement's shape.
pub fn select_statement(
    schema: &str,
    table: &str,
    columns: &[Column],
    where_sql: &str,
    limit: usize,
) -> String {
    let relation = format!("{}.{}", quote_ident(schema), quote_ident(table));
    let select = select_from(&relation, columns, where_sql);
    format!("{select} limit {}", limit + 1)
}

fn page_bounds(limit: usize, offset: usize) -> Result<(i64, i64), DbError> {
    let fetch_limit = limit
        .checked_add(1)
        .and_then(|limit| i64::try_from(limit).ok())
        .ok_or_else(|| DbError::Failed("The page limit is too large.".into()))?;
    let offset = i64::try_from(offset)
        .map_err(|_| DbError::Failed("The page offset is too large.".into()))?;
    Ok((fetch_limit, offset))
}

/// What a table page reads, beyond the table: its filters, sort, where it
/// starts, how many rows, and the columns left out.
#[derive(Clone, Copy, Debug, Default)]
pub struct PageRequest<'a> {
    pub conditions: &'a [Condition],
    pub sort: Option<&'a Sort>,
    pub offset: usize,
    pub limit: usize,
    /// Column names left out of the SELECT; key columns are read anyway.
    pub hidden: &'a [String],
}

/// `columns` without the `hidden` ones, keeping every primary-key column.
pub fn shown_columns(columns: &[Column], hidden: &[String]) -> Vec<Column> {
    columns
        .iter()
        .filter(|column| column.primary_key || !hidden.contains(&column.name))
        .cloned()
        .collect()
}

/// `columns` are every column, for checking the sort; `shown` the ones read.
fn page_statement(
    relation: &str,
    columns: &[Column],
    shown: &[Column],
    filter: &WhereClause,
    sort: Option<&Sort>,
    key: &[String],
) -> Result<String, DbError> {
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
        order.push(format!(
            "{relation}.{} {direction} nulls last",
            quote_ident(&sort.column)
        ));
    }
    // Qualify ORDER BY terms so PostgreSQL uses native columns, not the
    // text projections. If the selected column is in the key, order it once.
    for name in key {
        if sort.is_none_or(|sort| &sort.column != name) {
            order.push(format!("{relation}.{} asc nulls last", quote_ident(name)));
        }
    }
    let mut statement = select_from(relation, shown, &filter.sql);
    if !order.is_empty() {
        statement.push_str(" order by ");
        statement.push_str(&order.join(", "));
    }
    let next = filter.values.len() + 1;
    Ok(format!("{statement} limit ${next} offset ${}", next + 1))
}

/// [`page_statement`] without the limit and offset: every matching row.
fn export_statement(
    relation: &str,
    columns: &[Column],
    filter: &WhereClause,
    sort: Option<&Sort>,
    key: &[String],
) -> Result<String, DbError> {
    let paged = page_statement(relation, columns, columns, filter, sort, key)?;
    let cut = paged
        .rfind(" limit $")
        .expect("page statements end with their limit");
    Ok(paged[..cut].to_string())
}

fn select_from(relation: &str, columns: &[Column], where_sql: &str) -> String {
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

    format!("{select} from {relation}{where_sql}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str) -> Column {
        typed(name, "text")
    }

    fn typed(name: &str, sql_type: &str) -> Column {
        Column {
            name: name.to_string(),
            type_name: sql_type.to_string(),
            sql_type: sql_type.to_string(),
            primary_key: false,
        }
    }

    fn condition(column: &str, operator: Operator, value: &str) -> Condition {
        Condition {
            column: column.to_string(),
            operator,
            value: value.to_string(),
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
        let statement =
            select_statement("public", "users", &[column("id"), column("name")], "", 1000);
        assert_eq!(
            statement,
            r#"select "id"::text, "name"::text from "public"."users" limit 1001"#
        );
    }

    #[test]
    fn a_table_without_columns_still_selects_its_rows() {
        assert_eq!(
            select_statement("public", "empty", &[], "", 10),
            r#"select from "public"."empty" limit 11"#
        );
    }

    #[test]
    fn page_orders_native_columns_and_binds_bounds_after_filters() {
        let name = r#"Odd "Column""#;
        let columns = [typed(name, "integer"), column("bucket"), column("id")];
        let filter = where_clause(&[condition(name, Operator::Greater, "9")], &columns).unwrap();
        let sort = Sort {
            column: name.into(),
            direction: SortDirection::Descending,
        };
        let statement = page_statement(
            r#""s"."t""#,
            &columns,
            &columns,
            &filter,
            Some(&sort),
            &["bucket".into(), "id".into()],
        )
        .unwrap();
        assert_eq!(
            statement,
            concat!(
                r#"select "Odd ""Column"""::text, "bucket"::text, "id"::text from "s"."t""#,
                r#" where "Odd ""Column""" > cast($1 as integer)"#,
                r#" order by "s"."t"."Odd ""Column""" desc nulls last, "s"."t"."bucket" asc nulls last,"#,
                r#" "s"."t"."id" asc nulls last limit $2 offset $3"#,
            )
        );
    }

    #[test]
    fn page_does_not_repeat_a_sort_column_in_the_key() {
        let sort = Sort {
            column: "id".into(),
            direction: SortDirection::Descending,
        };
        let statement = page_statement(
            r#""s"."t""#,
            &[column("id"), column("bucket")],
            &[column("id"), column("bucket")],
            &WhereClause::default(),
            Some(&sort),
            &["bucket".into(), "id".into()],
        )
        .unwrap();
        assert!(statement.ends_with(
            r#" order by "s"."t"."id" desc nulls last, "s"."t"."bucket" asc nulls last limit $1 offset $2"#
        ));
    }

    #[test]
    fn hidden_columns_are_left_out_of_the_select_but_still_filter_and_sort() {
        let mut id = column("id");
        id.primary_key = true;
        let columns = [id, column("note"), typed("total", "numeric")];
        let hidden = ["note".to_string(), "total".to_string(), "id".to_string()];
        let shown = shown_columns(&columns, &hidden);
        // The key is read even when asked to hide it.
        let names: Vec<&str> = shown.iter().map(|column| column.name.as_str()).collect();
        assert_eq!(names, ["id"]);

        let filter = where_clause(&[condition("total", Operator::Greater, "9")], &columns).unwrap();
        let sort = Sort {
            column: "note".into(),
            direction: SortDirection::Ascending,
        };
        let statement = page_statement(
            r#""s"."t""#,
            &columns,
            &shown,
            &filter,
            Some(&sort),
            &["id".into()],
        )
        .unwrap();
        assert_eq!(
            statement,
            concat!(
                r#"select "id"::text from "s"."t" where "total" > cast($1 as numeric)"#,
                r#" order by "s"."t"."note" asc nulls last, "s"."t"."id" asc nulls last"#,
                r#" limit $2 offset $3"#,
            )
        );
    }

    #[test]
    fn page_rejects_unknown_sort_columns() {
        let sort = Sort {
            column: "missing".into(),
            direction: SortDirection::Ascending,
        };
        let error = page_statement(
            r#""s"."t""#,
            &[],
            &[],
            &WhereClause::default(),
            Some(&sort),
            &[],
        )
        .unwrap_err();
        assert!(matches!(error, DbError::Failed(message) if message.contains("missing")));
    }

    #[test]
    fn page_bounds_reserve_one_extra_row_and_reject_overflow() {
        assert_eq!(page_bounds(2, 5).unwrap(), (3, 5));
        assert!(page_bounds(usize::MAX, 0).is_err());
        if let Ok(too_large) = usize::try_from(i64::MAX as u64 + 1) {
            assert!(page_bounds(0, too_large).is_err());
            assert!(page_bounds(too_large - 1, 0).is_err());
        }
    }

    #[test]
    fn no_conditions_means_no_where_clause() {
        assert_eq!(
            where_clause(&[], &[column("a")]),
            Ok(WhereClause::default())
        );
    }

    #[test]
    fn comparisons_cast_the_parameter_to_the_column_type() {
        let columns = [
            typed("id", "integer"),
            typed("placed_at", "timestamp with time zone"),
        ];
        let clause = where_clause(
            &[
                condition("id", Operator::Greater, "9"),
                condition("placed_at", Operator::LessOrEqual, "2026-02-01"),
            ],
            &columns,
        )
        .unwrap();

        assert_eq!(
            clause.sql,
            r#" where "id" > cast($1 as integer) and "placed_at" <= cast($2 as timestamp with time zone)"#
        );
        assert_eq!(clause.values, ["9", "2026-02-01"]);
    }

    #[test]
    fn typed_values_never_enter_the_sql() {
        let attack = "1; drop table users; --";
        let clause = where_clause(
            &[condition("id", Operator::Equals, attack)],
            &[typed("id", "integer")],
        )
        .unwrap();

        assert!(!clause.sql.contains("drop"));
        assert_eq!(clause.values, [attack]);
    }

    #[test]
    fn text_matches_are_case_insensitive_and_literal() {
        let clause = where_clause(
            &[
                condition("note", Operator::Contains, "50%_off"),
                condition("note", Operator::StartsWith, "a\\b"),
                condition("note", Operator::EndsWith, "z"),
                condition("note", Operator::NotContains, "x"),
            ],
            &[column("note")],
        )
        .unwrap();

        assert_eq!(
            clause.sql,
            r#" where "note"::text ilike $1 and "note"::text ilike $2 and "note"::text ilike $3 and "note"::text not ilike $4"#
        );
        assert_eq!(clause.values, ["%50\\%\\_off%", "a\\\\b%", "%z", "%x%"]);
    }

    #[test]
    fn null_checks_take_no_parameter() {
        let clause = where_clause(
            &[
                condition("a", Operator::IsNull, "ignored"),
                condition("b", Operator::IsNotNull, ""),
            ],
            &[column("a"), column("b")],
        )
        .unwrap();

        assert_eq!(clause.sql, r#" where "a" is null and "b" is not null"#);
        assert!(clause.values.is_empty());
    }

    #[test]
    fn enabled_rows_join_with_and_and_raw_sql_is_used_as_written() {
        let clause = where_clause(
            &[
                condition("id", Operator::Greater, "9"),
                condition(
                    "ignored",
                    Operator::RawSql,
                    " total > 2 * discount or note ~ '^x' ",
                ),
                condition("note", Operator::Contains, "a"),
                condition("id", Operator::RawSql, "  "),
            ],
            &[typed("id", "integer"), column("note")],
        )
        .unwrap();

        assert_eq!(
            clause.sql,
            r#" where "id" > cast($1 as integer) and (total > 2 * discount or note ~ '^x') and "note"::text ilike $2"#
        );
        // Typed values stay parameters, numbered past the raw SQL.
        assert_eq!(clause.values, ["9", "%a%"]);
    }

    #[test]
    fn an_unknown_column_is_an_error() {
        let error = where_clause(&[condition("gone", Operator::Equals, "1")], &[column("a")]);
        assert_eq!(
            error,
            Err("This table has no column named gone.".to_string())
        );
    }

    #[test]
    fn the_where_clause_sits_before_the_limit() {
        let statement = select_statement("s", "t", &[column("a")], r#" where "a" is null"#, 5);
        assert_eq!(
            statement,
            r#"select "a"::text from "s"."t" where "a" is null limit 6"#
        );
    }

    #[test]
    fn every_operator_has_a_label() {
        for operator in Operator::ALL {
            assert!(!operator.label().is_empty());
        }
        assert!(!Operator::IsNull.takes_value());
        assert!(Operator::Contains.takes_value());
    }
}
