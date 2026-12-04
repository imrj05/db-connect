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

use std::time::Duration;

use sqlx::Row;

use super::{Column, Connection, DbError};

/// The rows of one table, as the grid shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSet {
    pub columns: Vec<Column>,
    /// One entry per row, one value per column; `None` is SQL NULL.
    pub rows: Vec<Vec<Option<String>>>,
    /// The table has more rows than were read.
    pub truncated: bool,
}

/// How long reading a table may take before the server cancels it.
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);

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
}

impl Operator {
    pub const ALL: [Self; 12] = [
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
        let columns = self.columns(schema, table).await?;
        let filter = where_clause(conditions, &columns).map_err(DbError::Failed)?;
        let statement = select_statement(schema, table, &columns, &filter.sql, limit);

        let mut transaction = self.pool().begin().await.map_err(DbError::from_sqlx)?;
        sqlx::query("set transaction read only")
            .execute(&mut *transaction)
            .await
            .map_err(DbError::from_sqlx)?;
        sqlx::query(&format!(
            "set local statement_timeout = {}",
            READ_TIMEOUT.as_millis()
        ))
        .execute(&mut *transaction)
        .await
        .map_err(DbError::from_sqlx)?;

        let mut query = sqlx::query(&statement);
        for value in filter.values {
            query = query.bind(value);
        }
        let fetched = query
            .fetch_all(&mut *transaction)
            .await
            .map_err(DbError::from_sqlx);
        // Nothing was written; ending the transaction either way is enough.
        let _ = transaction.rollback().await;

        let mut rows = fetched?
            .into_iter()
            .map(|row| {
                (0..columns.len())
                    .map(|index| row.try_get::<Option<String>, _>(index))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(DbError::from_sqlx)
            })
            .collect::<Result<Vec<_>, _>>()?;

        // One extra row was asked for, to learn whether there are more.
        let truncated = rows.len() > limit;
        rows.truncate(limit);

        Ok(RowSet {
            columns,
            rows,
            truncated,
        })
    }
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
/// Fails when a condition names a column the table doesn't have.
pub fn where_clause(conditions: &[Condition], columns: &[Column]) -> Result<WhereClause, String> {
    let mut parts = Vec::new();
    let mut values = Vec::new();

    for condition in conditions {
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

    format!(
        "{select} from {}.{}{where_sql} limit {}",
        quote_ident(schema),
        quote_ident(table),
        limit + 1
    )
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
