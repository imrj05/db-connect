//! MySQL CHANGE replaces the whole definition, even for a rename.

use super::mysql::{quote, relation};
use super::{ColumnDraft, StructureColumn};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attributes {
    pub(super) charset: Option<String>,
    pub(super) collation: Option<String>,
    pub(super) extra: String,
    pub(super) ambiguous_default: bool,
}

fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn character_type(kind: &str) -> bool {
    matches!(
        kind,
        "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext" | "enum" | "set"
    )
}

fn current_timestamp(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    matches!(
        lower.strip_prefix("current_timestamp"),
        Some("" | "()" | "(0)" | "(1)" | "(2)" | "(3)" | "(4)" | "(5)" | "(6)")
    )
}

/// Before MariaDB 10.2.7 a literal and an expression could look identical.
pub(super) fn ambiguous_maria_defaults(version: &str) -> bool {
    let mut parts = version.trim_start_matches("5.5.5-").split(['.', '-']);
    let mut number = || {
        parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0)
    };
    (number(), number(), number()) < (10, 2, 7)
}

/// MariaDB reports SQL literals, including 'NULL' distinct from NULL.
/// MySQL reports the value itself, even for empty or quote-prefixed strings.
pub(super) fn catalog_default(
    value: Option<String>,
    kind: &str,
    maria: bool,
    extra: &str,
) -> Option<String> {
    let value = value?;
    if extra.to_ascii_uppercase().contains(" GENERATED") || (maria && value == "NULL") {
        return None;
    }
    if !maria
        && !extra.contains("DEFAULT_GENERATED")
        && (character_type(kind)
            || matches!(kind, "date" | "time" | "datetime" | "timestamp")
                && !current_timestamp(&value))
    {
        return Some(literal(&value));
    }
    Some(value)
}

fn kind(sql: &str) -> String {
    sql.split(['(', ' '])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

// Never splice arbitrary catalog expressions into a new definition. In
// particular, binary defaults may already have lost bytes on text decoding.
fn quoted_literal(sql: &str) -> bool {
    sql.strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .is_some_and(|s| !s.replace("''", "").contains('\''))
}

fn check_default(kind: &str, sql: &str) -> Result<(), String> {
    let quoted = quoted_literal(sql);
    let safe = match kind {
        "timestamp" | "datetime" => quoted || current_timestamp(sql),
        "date" | "time" => quoted,
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint" | "decimal" | "float"
        | "double" | "year" => quoted || sql.parse::<f64>().is_ok_and(f64::is_finite),
        "bit" => sql
            .strip_prefix("b'")
            .and_then(|s| s.strip_suffix('\''))
            .is_some_and(|s| s.bytes().all(|b| matches!(b, b'0' | b'1'))),
        _ => character_type(kind) && quoted,
    };
    if !safe || sql.contains('\u{fffd}') {
        return Err("Cannot safely reproduce this column's default. Use the SQL editor.".into());
    }
    Ok(())
}

/// Type and default are SQL entered in Structure. Execute the result as a
/// single prepared statement; MySQL DDL implicitly commits.
pub fn alter_column(
    schema: &str,
    table: &str,
    before: Option<&StructureColumn>,
    after: &ColumnDraft,
) -> Result<Vec<String>, String> {
    if before.is_some_and(|column| ColumnDraft::from(column) == *after) {
        return Ok(Vec::new());
    }
    let ty = after.type_name.trim();
    let default = after.default.as_deref().map(str::trim);
    // The pooled session may use NO_BACKSLASH_ESCAPES or ANSI_QUOTES.
    if [
        ty,
        default.unwrap_or_default(),
        after.comment.as_deref().unwrap_or_default(),
    ]
    .iter()
    .any(|s| s.contains(['\\', '\0']))
        || ty.contains('"')
        || default.is_some_and(|s| s.contains('"') && !quoted_literal(s))
    {
        return Err("Backslashes, NULs and SQL double quotes depend on the session mode. Use the SQL editor.".into());
    }
    let mut sql = format!("alter table {} ", relation(schema, table));
    let mut auto_increment = false;
    if let Some(column) = before {
        let attrs = column
            .mysql_attributes
            .as_ref()
            .ok_or("Missing MySQL column attributes. Refresh Structure.")?;
        if attrs.ambiguous_default {
            return Err(
                "MariaDB before 10.2.7 reports ambiguous defaults. Use the SQL editor.".into(),
            );
        }
        let original_kind = kind(&column.type_name);
        if matches!(
            original_kind.as_str(),
            "geometry"
                | "point"
                | "linestring"
                | "polygon"
                | "multipoint"
                | "multilinestring"
                | "multipolygon"
                | "geometrycollection"
                | "geomcollection"
        ) {
            return Err(
                "Cannot safely preserve the spatial reference system. Use the SQL editor.".into(),
            );
        }
        auto_increment = attrs.extra.eq_ignore_ascii_case("auto_increment");
        if !attrs.extra.is_empty()
            && !auto_increment
            && !(attrs.extra == "DEFAULT_GENERATED"
                && matches!(original_kind.as_str(), "timestamp" | "datetime")
                && column.default.as_deref().is_some_and(current_timestamp))
        {
            return Err(format!(
                "Cannot safely preserve {}. Use the SQL editor.",
                attrs.extra
            ));
        }
        if column.default == after.default {
            if let Some(value) = &column.default {
                check_default(&original_kind, value)?;
            }
        }
        sql.push_str(&format!(
            "change column {} {} {ty}",
            quote(&column.name),
            quote(&after.name)
        ));
        match (&attrs.charset, &attrs.collation) {
            (Some(charset), Some(collation)) if character_type(&kind(ty)) => {
                sql.push_str(&format!(" character set {charset} collate {collation}"));
            }
            (None, None) if !character_type(&original_kind) => {}
            _ => return Err("Cannot preserve this character set and collation with the requested type. Use the SQL editor.".into()),
        }
    } else {
        sql.push_str(&format!("add column {} {ty}", quote(&after.name)));
    }
    sql.push_str(if after.nullable { " null" } else { " not null" });
    if let Some(value) = default {
        sql.push_str(&format!(" default {value}"));
    }
    if auto_increment {
        sql.push_str(" auto_increment");
    }
    if let Some(comment) = &after.comment {
        sql.push_str(&format!(" comment {}", literal(comment)));
    }
    Ok(vec![sql])
}

pub fn drop_column(schema: &str, table: &str, name: &str) -> String {
    format!(
        "alter table {} drop column {}",
        relation(schema, table),
        quote(name)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column() -> StructureColumn {
        StructureColumn {
            name: "old`name".into(),
            type_name: "varchar(40)".into(),
            nullable: false,
            default: Some("'it''s mine'".into()),
            comment: Some("Sue's".into()),
            key_position: None,
            foreign_keys: vec![],
            checks: vec![],
            mysql_attributes: Some(Attributes {
                charset: Some("utf8mb4".into()),
                collation: Some("utf8mb4_bin".into()),
                extra: String::new(),
                ambiguous_default: false,
            }),
        }
    }

    #[test]
    fn one_complete_definition_per_edit() {
        let before = column();
        let mut draft = ColumnDraft::from(&before);
        assert!(alter_column("s", "t", Some(&before), &draft)
            .unwrap()
            .is_empty());
        draft.name = "new".into();
        assert_eq!(alter_column("s`1", "t", Some(&before), &draft).unwrap(), [
            "alter table `s``1`.`t` change column `old``name` `new` varchar(40) character set utf8mb4 collate utf8mb4_bin not null default 'it''s mine' comment 'Sue''s'"
        ]);
        draft.nullable = true;
        assert_eq!(alter_column("s", "t", None, &draft).unwrap(), [
            "alter table `s`.`t` add column `new` varchar(40) null default 'it''s mine' comment 'Sue''s'"
        ]);
    }

    #[test]
    fn catalog_literals_are_quoted_once() {
        for (raw, sql) in [
            ("", "''"),
            ("NULL", "'NULL'"),
            ("it's mine", "'it''s mine'"),
            ("'a'", "'''a'''"),
            ("current_timestamp", "'current_timestamp'"),
        ] {
            assert_eq!(
                catalog_default(Some(raw.into()), "varchar", false, "").as_deref(),
                Some(sql)
            );
            assert_eq!(
                catalog_default(Some(sql.into()), "varchar", true, "").as_deref(),
                Some(sql)
            );
        }
        assert_eq!(
            catalog_default(Some("NULL".into()), "varchar", true, ""),
            None
        );
    }

    #[test]
    fn refuses_lossy_changes_but_not_no_ops() {
        let mut before = column();
        for extra in [
            "VIRTUAL GENERATED",
            "on update CURRENT_TIMESTAMP",
            "INVISIBLE",
        ] {
            before.mysql_attributes.as_mut().unwrap().extra = extra.into();
            let mut draft = ColumnDraft::from(&before);
            assert!(alter_column("s", "t", Some(&before), &draft)
                .unwrap()
                .is_empty());
            draft.name = "new".into();
            assert!(alter_column("s", "t", Some(&before), &draft)
                .unwrap_err()
                .contains(extra));
        }
    }

    #[test]
    fn preserves_auto_increment_and_timestamp_defaults() {
        let mut before = column();
        before.type_name = "int unsigned".into();
        before.default = None;
        before.comment = None;
        let attrs = before.mysql_attributes.as_mut().unwrap();
        attrs.charset = None;
        attrs.collation = None;
        attrs.extra = "auto_increment".into();
        let mut draft = ColumnDraft::from(&before);
        draft.name = "id".into();
        assert!(alter_column("s", "t", Some(&before), &draft).unwrap()[0]
            .ends_with("int unsigned not null auto_increment"));

        before.type_name = "timestamp(3)".into();
        before.mysql_attributes.as_mut().unwrap().extra = "DEFAULT_GENERATED".into();
        before.default = catalog_default(
            Some("CURRENT_TIMESTAMP(3)".into()),
            "timestamp",
            false,
            "DEFAULT_GENERATED",
        );
        let mut draft = ColumnDraft::from(&before);
        draft.name = "created".into();
        assert!(alter_column("s", "t", Some(&before), &draft).unwrap()[0]
            .ends_with("default CURRENT_TIMESTAMP(3)"));
    }

    #[test]
    fn rejects_ambiguous_catalog_defaults() {
        assert!(ambiguous_maria_defaults("10.2.6-MariaDB"));
        assert!(!ambiguous_maria_defaults("5.5.5-10.11.4-MariaDB"));
        assert!(check_default("varchar", "concat('a', 'b')").is_err());
        assert!(check_default("varchar", "'unsafe' extra '").is_err());
        assert!(check_default("varbinary", "'a'").is_err());
    }

    #[test]
    fn refuses_mode_dependent_escaping() {
        let mut draft = ColumnDraft::from(&column());
        draft.comment = Some(r"a\'b".into());
        assert!(alter_column("s", "t", None, &draft).is_err());
        draft.comment = None;
        draft.default = Some(r"'a\nb'".into());
        assert!(alter_column("s", "t", None, &draft).is_err());
    }
}
