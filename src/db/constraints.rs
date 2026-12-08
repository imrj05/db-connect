//! A table's check constraints and triggers, for the panels under the
//! Structure and Index views.

use sqlx::{postgres::PgRow, Row};

use super::{Access, Connection, DbError};

/// A check constraint, as the Checks panel lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    /// The columns it mentions; empty for a whole-row check.
    pub columns: Vec<String>,
    pub definition: String,
}

/// A trigger on the table, as the Triggers panel lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub name: String,
    /// INSERT, UPDATE, DELETE and TRUNCATE, as many as it fires on.
    pub event: String,
    /// BEFORE, AFTER or INSTEAD OF.
    pub timing: String,
    /// The function call it runs, arguments and all, taken from its definition.
    pub statement: String,
    /// The whole CREATE TRIGGER, as pg_get_triggerdef writes it.
    pub definition: String,
    /// False when the trigger is disabled and does not fire.
    pub enabled: bool,
}

impl Connection {
    /// Lists `table`'s check constraints by name.
    pub async fn table_checks(&self, schema: &str, table: &str) -> Result<Vec<Check>, DbError> {
        if self.sqlite().is_some() {
            return Ok(Vec::new());
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::checks(pool, schema, table).await;
        }
        self.read_transaction(Access::ReadOnly, None, async |tx| {
            sqlx::query(
                "select con.conname as name,
                        array(select a.attname
                              from unnest(con.conkey) as k(attnum)
                              join pg_catalog.pg_attribute a
                                on a.attrelid = con.conrelid and a.attnum = k.attnum
                              order by k.attnum) as columns,
                        pg_catalog.pg_get_constraintdef(con.oid) as definition
                 from pg_catalog.pg_constraint con
                 join pg_catalog.pg_class c on c.oid = con.conrelid
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 where n.nspname = $1 and c.relname = $2 and con.contype = 'c'
                 order by con.conname",
            )
            .bind(schema)
            .bind(table)
            .try_map(|row: PgRow| {
                Ok(Check {
                    name: row.try_get("name")?,
                    columns: row.try_get("columns")?,
                    definition: row.try_get("definition")?,
                })
            })
            .fetch_all(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)
        })
        .await
    }

    /// Lists `table`'s triggers by name, leaving out the internal ones that
    /// keep constraints in force.
    pub async fn table_triggers(&self, schema: &str, table: &str) -> Result<Vec<Trigger>, DbError> {
        if self.sqlite().is_some() {
            return Ok(Vec::new());
        }
        if let Some(pool) = self.mysql() {
            return super::mysql::triggers(pool, schema, table).await;
        }
        self.read_transaction(Access::ReadOnly, None, async |tx| {
            sqlx::query(
                "select t.tgname as name,
                        array_to_string(array(select e from unnest(array[
                            case when t.tgtype & 4 <> 0 then 'INSERT' end,
                            case when t.tgtype & 16 <> 0 then 'UPDATE' end,
                            case when t.tgtype & 8 <> 0 then 'DELETE' end,
                            case when t.tgtype & 32 <> 0 then 'TRUNCATE' end
                        ]) as e where e is not null), ', ') as event,
                        case when t.tgtype & 2 <> 0 then 'BEFORE'
                             when t.tgtype & 64 <> 0 then 'INSTEAD OF'
                             else 'AFTER' end as timing,
                        t.tgenabled::text as enabled,
                        pg_catalog.pg_get_triggerdef(t.oid) as definition
                 from pg_catalog.pg_trigger t
                 join pg_catalog.pg_class c on c.oid = t.tgrelid
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace
                 where n.nspname = $1 and c.relname = $2
                   and not t.tgisinternal
                   -- A partition's copy of its parent's trigger names the
                   -- partition but belongs to the parent.
                   and t.tgparentid = 0
                 order by t.tgname",
            )
            .bind(schema)
            .bind(table)
            .try_map(|row: PgRow| {
                let definition: String = row.try_get("definition")?;
                let enabled: String = row.try_get("enabled")?;
                Ok(Trigger {
                    name: row.try_get("name")?,
                    event: row.try_get("event")?,
                    timing: row.try_get("timing")?,
                    statement: statement(&definition),
                    definition,
                    enabled: enabled == "O",
                })
            })
            .fetch_all(&mut **tx)
            .await
            .map_err(DbError::from_sqlx)
        })
        .await
    }
}

/// The function call a trigger runs, taken from its own definition so the list
/// and the definition beside it agree, arguments and all.
fn statement(definition: &str) -> String {
    let Some((_, call)) = definition.rsplit_once("EXECUTE ") else {
        return String::new();
    };
    call.trim_start_matches("FUNCTION ")
        .trim_start_matches("PROCEDURE ")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_statement_is_the_call_the_definition_runs() {
        assert_eq!(
            statement("CREATE TRIGGER orders_audit BEFORE UPDATE ON public.orders FOR EACH ROW EXECUTE FUNCTION audit_row()"),
            "audit_row()"
        );
        assert_eq!(
            statement("CREATE TRIGGER t AFTER INSERT ON s.t FOR EACH ROW EXECUTE FUNCTION audit('orders', 'ins')"),
            "audit('orders', 'ins')",
            "arguments are part of the call"
        );
        assert_eq!(statement("not a trigger"), "");
    }
}
