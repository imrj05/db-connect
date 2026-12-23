//! Statements that change every row of a table: an `UPDATE` or `DELETE`
//! without a `WHERE`. The query tab asks before running one, whatever the
//! environment, as it is rarely meant.

use super::lexer::{lex, Token, TokenKind};

/// An `UPDATE` or `DELETE` with no `WHERE`, and the table it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnboundedWrite {
    /// `UPDATE` or `DELETE`.
    pub verb: &'static str,
    /// The table as written, schema included when it was given.
    pub table: String,
}

/// When `statement` updates or deletes every row, which table. A `WHERE`
/// inside parentheses (a subquery) doesn't limit the outer statement; one
/// at the top level, `WHERE CURRENT OF` included, does. A statement that
/// starts with `WITH` isn't looked into.
pub fn unbounded_write(statement: &str) -> Option<UnboundedWrite> {
    let tokens: Vec<Token> = lex(statement)
        .into_iter()
        .filter(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();
    let text = |token: &Token| &statement[token.range.clone()];
    let word = |index: usize| {
        tokens
            .get(index)
            .map(|token| text(token).to_ascii_lowercase())
    };

    let verb = match word(0)?.as_str() {
        "update" => "UPDATE",
        "delete" => "DELETE",
        _ => return None,
    };
    let mut at = 1;
    if verb == "DELETE" {
        if word(at)?.as_str() != "from" {
            return None;
        }
        at += 1;
    }
    if word(at)?.as_str() == "only" {
        at += 1;
    }

    // The table: names joined by dots, quoted or not.
    let mut table = String::new();
    loop {
        let token = tokens.get(at)?;
        match token.kind {
            TokenKind::Word | TokenKind::QuotedIdentifier | TokenKind::Keyword => {
                table.push_str(text(token))
            }
            _ => return None,
        }
        at += 1;
        match tokens.get(at) {
            Some(dot) if text(dot) == "." => {
                table.push('.');
                at += 1;
            }
            _ => break,
        }
    }

    let mut depth = 0i32;
    for token in &tokens[at..] {
        match text(token) {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        if depth == 0 && text(token).eq_ignore_ascii_case("where") {
            return None;
        }
    }
    Some(UnboundedWrite { verb, table })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(sql: &str) -> Option<String> {
        unbounded_write(sql).map(|write| write.table)
    }

    #[test]
    fn updates_and_deletes_without_where_are_flagged() {
        assert_eq!(table("update t set x = 1"), Some("t".into()));
        assert_eq!(table("delete from t"), Some("t".into()));
        assert_eq!(
            table("DELETE FROM public.orders;"),
            Some("public.orders".into())
        );
        assert_eq!(
            table("update only \"Order Items\" set qty = 0"),
            Some("\"Order Items\"".into())
        );
        assert_eq!(unbounded_write("delete from t").unwrap().verb, "DELETE");
    }

    #[test]
    fn a_where_clause_limits_them() {
        assert_eq!(table("update t set x = 1 where id = 3"), None);
        assert_eq!(table("delete from t where id in (1, 2)"), None);
        assert_eq!(table("DELETE FROM t WHERE CURRENT OF c"), None);
        // `where` in a comment or a string isn't one.
        assert_eq!(table("delete from t -- where id = 1"), Some("t".into()));
        assert_eq!(table("update t set note = 'where'"), Some("t".into()));
    }

    #[test]
    fn a_where_in_a_subquery_does_not_count() {
        assert_eq!(
            table("update t set x = (select max(y) from u where u.id = 1)"),
            Some("t".into())
        );
        assert_eq!(table("delete from t using u where t.id = u.id"), None);
    }

    #[test]
    fn other_statements_are_left_alone() {
        assert_eq!(table("select * from t"), None);
        assert_eq!(table("insert into t values (1)"), None);
        assert_eq!(table("delete"), None);
        assert_eq!(table(""), None);
    }
}
