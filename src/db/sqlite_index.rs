//! SQLite index statements.

use super::{sqlite::quote, IndexDraft};

pub fn create_index(schema: &str, table: &str, draft: &IndexDraft) -> Result<String, String> {
    if draft.columns.is_empty() {
        return Err("Enter at least one index column".into());
    }
    if !draft.method.trim().eq_ignore_ascii_case("btree") {
        return Err("Only BTREE indexes are supported".into());
    }
    if draft.condition.is_some() {
        return Err("The SQLite index editor does not support partial indexes".into());
    }
    let name = draft.index_name(table);
    for identifier in [schema, table, &name]
        .into_iter()
        .chain(draft.columns.iter().map(String::as_str))
    {
        if identifier.trim().is_empty() || identifier.contains('\0') {
            return Err("Enter valid schema, table, index and column names".into());
        }
    }
    // SQLite can interpret a double-quoted unknown column as a string literal.
    let columns: Vec<_> = draft
        .columns
        .iter()
        .map(|column| format!("`{}`", column.replace('`', "``")))
        .collect();
    Ok(format!(
        "create {}index {}.{} on {} ({})",
        if draft.unique { "unique " } else { "" },
        quote(schema),
        quote(&name),
        quote(table),
        columns.join(", ")
    ))
}

pub fn drop_index(schema: &str, name: &str) -> String {
    format!("drop index {}.{}", quote(schema), quote(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::{Connection, Executor, SqliteConnection};

    fn draft() -> IndexDraft {
        IndexDraft {
            name: String::new(),
            columns: vec!["customer_id".into(), "status".into()],
            unique: false,
            method: "btree".into(),
            condition: None,
        }
    }

    #[test]
    fn qualifies_only_the_index_and_escapes_identifiers() {
        let index = IndexDraft {
            name: "i\"x".into(),
            unique: true,
            columns: vec!["c`1".into(), "order".into()],
            ..draft()
        };
        assert_eq!(
            create_index("s\"1", "t\"1", &index).unwrap(),
            r#"create unique index "s""1"."i""x" on "t""1" (`c``1`, `order`)"#
        );
        assert_eq!(
            drop_index("s\"1", &index.name),
            r#"drop index "s""1"."i""x""#
        );
    }

    #[tokio::test]
    async fn creates_and_drops_a_generated_index_but_rejects_a_misspelled_column() {
        let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        db.execute("create table orders (customer_id, status)")
            .await
            .unwrap();
        let mut index = draft();
        let sql = create_index("main", "orders", &index).unwrap();
        db.execute(sql.as_str()).await.unwrap();
        let sql = drop_index("main", "orders_customer_id_status_idx");
        db.execute(sql.as_str()).await.unwrap();
        index.columns[1] = "sta tus".into();
        let sql = create_index("main", "orders", &index).unwrap();
        let error = db.execute(sql.as_str()).await.unwrap_err();
        assert!(error.to_string().contains("no such column"));
    }

    #[test]
    fn rejects_missing_columns_and_unsupported_options() {
        let mut index = draft();
        index.condition = Some("1; drop table orders".into());
        assert!(create_index("main", "orders", &index).is_err());
        index.condition = None;
        index.method = "hash".into();
        assert!(create_index("main", "orders", &index).is_err());
        index.method = "btree".into();
        index.columns.clear();
        assert!(create_index("main", "orders", &index).is_err());
    }
}
