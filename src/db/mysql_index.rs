//! MySQL and MariaDB index statements.

use super::{mysql::quote, IndexDraft};

fn validate_name(kind: &str, name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.contains('\0') {
        return Err(format!("Enter a valid {kind} name"));
    }
    if name.chars().count() > 64 {
        return Err(format!("The {kind} name cannot exceed 64 characters"));
    }
    Ok(())
}

pub fn create_index(schema: &str, table: &str, draft: &IndexDraft) -> Result<String, String> {
    if draft.columns.is_empty() {
        return Err("Enter at least one index column".into());
    }
    if !draft.method.trim().eq_ignore_ascii_case("btree") {
        return Err("Only BTREE indexes are supported".into());
    }
    if draft.condition.is_some() {
        return Err("MySQL and MariaDB do not support partial indexes".into());
    }
    validate_name("database", schema)?;
    validate_name("table", table)?;
    for column in &draft.columns {
        validate_name("column", column)?;
    }
    let name = draft.index_name(table);
    validate_name("index", &name)?;
    if name.eq_ignore_ascii_case("PRIMARY") {
        return Err("PRIMARY is reserved for the primary key".into());
    }
    let columns: Vec<_> = draft.columns.iter().map(|column| quote(column)).collect();
    Ok(format!(
        "create {}index {} using btree on {}.{} ({})",
        if draft.unique { "unique " } else { "" },
        quote(&name),
        quote(schema),
        quote(table),
        columns.join(", ")
    ))
}

pub fn drop_index(schema: &str, table: &str, name: &str) -> String {
    format!(
        "drop index {} on {}.{}",
        quote(name),
        quote(schema),
        quote(table)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn creates_an_ordinary_index_with_the_generated_name() {
        assert_eq!(
            create_index("shop", "orders", &draft()).unwrap(),
            "create index `orders_customer_id_status_idx` using btree on `shop`.`orders` (`customer_id`, `status`)"
        );
    }

    #[test]
    fn quotes_every_identifier_and_drops_on_the_table() {
        let index = IndexDraft {
            name: "i`x".into(),
            unique: true,
            method: "BTREE".into(),
            columns: vec!["c`1".into(), "order".into()],
            ..draft()
        };
        assert_eq!(
            create_index("s`1", "t`1", &index).unwrap(),
            "create unique index `i``x` using btree on `s``1`.`t``1` (`c``1`, `order`)"
        );
        assert_eq!(
            drop_index("s`1", "t`1", &index.name),
            "drop index `i``x` on `s``1`.`t``1`"
        );
    }

    #[test]
    fn checks_explicit_and_generated_names_in_characters() {
        let mut index = draft();
        index.name = "é".repeat(64);
        assert!(create_index("shop", "orders", &index).is_ok());
        index.name.push('x');
        assert!(create_index("shop", "orders", &index).is_err());
        index.name.clear();
        assert!(create_index("shop", &"t".repeat(60), &index).is_err());
    }

    #[test]
    fn rejects_invalid_columns_and_unsupported_options() {
        let mut index = draft();
        index.condition = Some("status > 0".into());
        assert!(create_index("shop", "orders", &index).is_err());
        index.condition = None;
        index.method = "hash".into();
        assert!(create_index("shop", "orders", &index).is_err());
        index.method = "btree".into();
        index.name = "idx".into();
        for column in [" ".into(), "a\0b".into(), "c".repeat(65)] {
            index.columns = vec![column];
            assert!(create_index("shop", "orders", &index).is_err());
        }
        index.columns.clear();
        assert!(create_index("shop", "orders", &index).is_err());
    }
}
