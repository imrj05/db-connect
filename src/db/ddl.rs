//! A table's CREATE script, for the DDL view.
//!
//! PostgreSQL has no `pg_get_tabledef`, so the script is assembled from the
//! catalog: the owned sequences its defaults need, the columns, the table's
//! constraints, and the indexes no constraint covers. Running it on an empty
//! database rebuilds the table.

use sqlx::{postgres::PgRow, Row};

use super::{quote_ident, Access, Connection, DbError};

/// A table's CREATE script and how many rows the planner thinks it holds;
/// `None` until the table has been analysed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableDdl {
    pub script: String,
    pub estimated_rows: Option<i64>,
}

/// One column of the script, as the catalog describes it.
struct DdlColumn {
    name: String,
    type_name: String,
    not_null: bool,
    /// The default, or a stored column's expression.
    default: Option<String>,
    /// `a` (always) or `d` (by default) for an identity column, else empty.
    identity: String,
    /// `s` when the value is stored, computed from other columns.
    generated: String,
}

/// A constraint, as `pg_get_constraintdef` writes it.
struct DdlConstraint {
    name: String,
    kind: String,
    definition: String,
}

/// A serial column's sequence, and the column that owns it.
struct DdlSequence {
    name: String,
    column: String,
}

impl Connection {
    /// Both MySQL dialects accept DEFAULT, but not explicit generated values.
    pub(crate) async fn mysql_generated_columns(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<String>, DbError> {
        let Some(pool) = self.mysql() else {
            return Ok(Vec::new());
        };
        sqlx::query_scalar(
            "select column_name from information_schema.columns
            where table_schema = ? and table_name = ? and generation_expression <> ''",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(pool)
        .await
        .map_err(DbError::from_sqlx)
    }

    pub(crate) async fn export_definition(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<String, DbError> {
        if let Some(pool) = self.sqlite() {
            let sql = super::sqlite::table_definition(pool, table)
                .await?
                .ok_or_else(|| DbError::Failed("Expected a SQLite table".into()))?;
            return Ok(format!("{};", sql.trim_end_matches(';')));
        }
        if let Some(pool) = self.mysql() {
            let sql = super::mysql::create_statement(pool, schema, table).await?;
            if !sql.starts_with("CREATE TABLE ") {
                return Err(DbError::Failed(
                    "Include CREATE TABLE requires a base table, not a view.".into(),
                ));
            }
            return Ok(sql);
        }
        Ok(self.table_ddl(schema, table).await?.script)
    }

    /// Builds the SQL that recreates `table`.
    pub async fn table_ddl(&self, schema: &str, table: &str) -> Result<TableDdl, DbError> {
        if let Some(pool) = self.sqlite() {
            let _ = schema;
            return super::sqlite::table_ddl(pool, table).await;
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::table_ddl(pool, schema, table).await;
        }
        self.read_transaction(Access::ReadOnly, None, async |tx| {
            let relation = sqlx::query(
                "select c.relkind::text as kind,
                        -- Negative until ANALYZE has run; the view says so.
                        c.reltuples::bigint as estimated_rows
                 from pg_catalog.pg_class c
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 where n.nspname = $1 and c.relname = $2",
            )
            .bind(schema)
            .bind(table)
            .fetch_optional(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)?
            .ok_or_else(|| DbError::Failed(format!("{schema}.{table} is not there any more")))?;
            let kind: String = relation.try_get("kind").map_err(DbError::from_sqlx)?;
            let estimated_rows: i64 = relation
                .try_get("estimated_rows")
                .map_err(DbError::from_sqlx)?;
            let estimated_rows = (estimated_rows >= 0).then_some(estimated_rows);
            if kind != "r" {
                return Err(DbError::Failed(
                    "DDL is available for ordinary tables only".to_string(),
                ));
            }

            // Only a serial column's sequence needs creating: an identity
            // column's is made by its own clause.
            let sequences = sqlx::query(
                "select pg_catalog.format('%I.%I', sn.nspname, s.relname) as name,
                        a.attname as column_name
                 from pg_catalog.pg_depend dep
                 join pg_catalog.pg_class s on s.oid = dep.objid and s.relkind = 'S'
                 join pg_catalog.pg_namespace sn on sn.oid = s.relnamespace
                 join pg_catalog.pg_class c on c.oid = dep.refobjid
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 join pg_catalog.pg_attribute a
                   on a.attrelid = c.oid and a.attnum = dep.refobjsubid
                 where dep.classid = 'pg_class'::regclass
                   and dep.refclassid = 'pg_class'::regclass
                   and dep.deptype = 'a'
                   and n.nspname = $1 and c.relname = $2
                 order by a.attnum",
            )
            .bind(schema)
            .bind(table)
            .try_map(|row: PgRow| {
                Ok(DdlSequence {
                    name: row.try_get("name")?,
                    column: row.try_get("column_name")?,
                })
            })
            .fetch_all(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)?;

            let columns = sqlx::query(
                "select a.attname as name,
                        pg_catalog.format_type(a.atttypid, a.atttypmod) as type_name,
                        a.attnotnull as not_null,
                        pg_catalog.pg_get_expr(d.adbin, d.adrelid) as default_expr,
                        a.attidentity::text as identity,
                        a.attgenerated::text as generated
                 from pg_catalog.pg_attribute a
                 join pg_catalog.pg_class c on c.oid = a.attrelid
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 left join pg_catalog.pg_attrdef d
                   on d.adrelid = c.oid and d.adnum = a.attnum
                 where n.nspname = $1 and c.relname = $2
                   and a.attnum > 0 and not a.attisdropped
                 order by a.attnum",
            )
            .bind(schema)
            .bind(table)
            .try_map(|row: PgRow| {
                Ok(DdlColumn {
                    name: row.try_get("name")?,
                    type_name: row.try_get("type_name")?,
                    not_null: row.try_get("not_null")?,
                    default: row.try_get("default_expr")?,
                    identity: row.try_get("identity")?,
                    generated: row.try_get("generated")?,
                })
            })
            .fetch_all(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)?;

            let constraints = sqlx::query(
                "select con.conname as name,
                        con.contype::text as kind,
                        pg_catalog.pg_get_constraintdef(con.oid) as definition
                 from pg_catalog.pg_constraint con
                 join pg_catalog.pg_class c on c.oid = con.conrelid
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 where n.nspname = $1 and c.relname = $2
                 -- Keys first, then checks, then foreign keys, as pg_dump does.
                 order by case con.contype
                            when 'p' then 0 when 'u' then 1 when 'x' then 2
                            when 'c' then 3 else 4
                          end,
                          con.conname",
            )
            .bind(schema)
            .bind(table)
            .try_map(|row: PgRow| {
                Ok(DdlConstraint {
                    name: row.try_get("name")?,
                    kind: row.try_get("kind")?,
                    definition: row.try_get("definition")?,
                })
            })
            .fetch_all(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)?;

            let indexes: Vec<String> = sqlx::query_scalar(
                "select pg_catalog.pg_get_indexdef(idx.indexrelid)
                 from pg_catalog.pg_index idx
                 join pg_catalog.pg_class c on c.oid = idx.indrelid
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 where n.nspname = $1 and c.relname = $2
                   and not idx.indisprimary
                   and not exists (select 1 from pg_catalog.pg_constraint con
                                   where con.conindid = idx.indexrelid)
                 order by 1",
            )
            .bind(schema)
            .bind(table)
            .fetch_all(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)?;

            Ok(TableDdl {
                script: script(schema, table, &sequences, &columns, &constraints, &indexes),
                estimated_rows,
            })
        })
        .await
    }
}

/// The script itself, split out so its shape is tested without a server.
fn script(
    schema: &str,
    table: &str,
    sequences: &[DdlSequence],
    columns: &[DdlColumn],
    constraints: &[DdlConstraint],
    indexes: &[String],
) -> String {
    let mut lines = Vec::new();
    if !sequences.is_empty() {
        lines.push("-- Sequence".to_string());
        for sequence in sequences {
            lines.push(format!("CREATE SEQUENCE IF NOT EXISTS {};", sequence.name));
        }
        lines.push(String::new());
    }
    let mut clauses: Vec<String> = columns.iter().map(column_definition).collect();
    for constraint in constraints {
        // A NOT NULL constraint is already part of its column's clause.
        if constraint.kind == "n" {
            continue;
        }
        clauses.push(format!(
            "CONSTRAINT {} {}",
            quote_ident(&constraint.name),
            constraint.definition
        ));
    }
    lines.push("-- Table Definition".to_string());
    lines.push(format!(
        "CREATE TABLE {}.{} (",
        quote_ident(schema),
        quote_ident(table)
    ));
    lines.push(
        clauses
            .into_iter()
            .map(|clause| format!("    {clause}"))
            .collect::<Vec<_>>()
            .join(",\n"),
    );
    lines.push(");".to_string());
    if !sequences.is_empty() {
        lines.push(String::new());
        lines.push("-- Sequence ownership".to_string());
        for sequence in sequences {
            lines.push(format!(
                "ALTER SEQUENCE {} OWNED BY {}.{}.{};",
                sequence.name,
                quote_ident(schema),
                quote_ident(table),
                quote_ident(&sequence.column)
            ));
        }
    }
    if !indexes.is_empty() {
        lines.push(String::new());
        lines.push("-- Indexes".to_string());
        lines.extend(indexes.iter().map(|index| format!("{index};")));
    }
    lines.join("\n")
}

fn column_definition(column: &DdlColumn) -> String {
    let mut clause = format!("{} {}", quote_ident(&column.name), column.type_name);
    match column.identity.as_str() {
        "a" => clause.push_str(" GENERATED ALWAYS AS IDENTITY"),
        "d" => clause.push_str(" GENERATED BY DEFAULT AS IDENTITY"),
        _ => {
            if column.generated == "s" {
                // A stored column's expression arrives in `default`, already
                // parenthesised, and it can have no DEFAULT of its own.
                if let Some(expression) = &column.default {
                    clause.push_str(&format!(" GENERATED ALWAYS AS ({expression}) STORED"));
                }
                if column.not_null {
                    clause.push_str(" NOT NULL");
                }
                return clause;
            }
            if column.not_null {
                clause.push_str(" NOT NULL");
            }
            if let Some(default) = &column.default {
                clause.push_str(&format!(" DEFAULT {default}"));
            }
        }
    }
    clause
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str) -> DdlColumn {
        DdlColumn {
            name: name.into(),
            type_name: "integer".into(),
            not_null: false,
            default: None,
            identity: String::new(),
            generated: String::new(),
        }
    }

    #[test]
    fn a_script_names_sequences_then_the_table_then_its_indexes() {
        let mut key = column("id");
        key.not_null = true;
        key.default = Some("nextval('orders_id_seq'::regclass)".into());
        let constraints = [
            DdlConstraint {
                name: "orders_pkey".into(),
                kind: "p".into(),
                definition: "PRIMARY KEY (id)".into(),
            },
            DdlConstraint {
                name: "orders_tax_check".into(),
                kind: "c".into(),
                definition: "CHECK ((tax <= total))".into(),
            },
        ];
        let script = script(
            "public",
            "orders",
            &[DdlSequence {
                name: "public.orders_id_seq".into(),
                column: "id".into(),
            }],
            &[key, column("total")],
            &constraints,
            &["CREATE INDEX orders_customer_idx ON public.orders (customer_id)".into()],
        );
        let expected = [
            "-- Sequence",
            "CREATE SEQUENCE IF NOT EXISTS public.orders_id_seq;",
            "",
            "-- Table Definition",
            "CREATE TABLE \"public\".\"orders\" (",
            "    \"id\" integer NOT NULL DEFAULT nextval('orders_id_seq'::regclass),",
            "    \"total\" integer,",
            "    CONSTRAINT \"orders_pkey\" PRIMARY KEY (id),",
            "    CONSTRAINT \"orders_tax_check\" CHECK ((tax <= total))",
            ");",
            "",
            "-- Sequence ownership",
            "ALTER SEQUENCE public.orders_id_seq OWNED BY \"public\".\"orders\".\"id\";",
            "",
            "-- Indexes",
            "CREATE INDEX orders_customer_idx ON public.orders (customer_id);",
        ]
        .join("\n");
        assert_eq!(script, expected);
    }

    #[test]
    fn identity_and_stored_columns_are_written_once_each() {
        let mut id = column("id");
        id.not_null = true;
        id.identity = "d".into();
        let mut total = column("taxed_total");
        total.not_null = true;
        total.generated = "s".into();
        total.default = Some("(total + tax)".into());
        let script = script("s", "t", &[], &[id, total], &[], &[]);
        assert!(
            script.contains("\"id\" integer GENERATED BY DEFAULT AS IDENTITY"),
            "{script}"
        );
        assert!(
            script.contains(
                "\"taxed_total\" integer GENERATED ALWAYS AS ((total + tax)) STORED NOT NULL"
            ),
            "a stored column keeps its expression, its NOT NULL and no default: {script}"
        );
    }

    #[test]
    fn a_column_name_with_a_quote_is_quoted() {
        let mut odd = column("the \"name\"");
        odd.not_null = true;
        let script = script("s", "t", &[], &[odd], &[], &[]);
        assert!(script.contains("\"the \"\"name\"\"\" integer NOT NULL"));
    }
}
