//! What typing a character does in the SQL editor, beyond inserting it:
//! closing brackets and quotes, stepping over a closer that is already there,
//! and uppercasing a keyword once the word ends. Settings > Editor turns each
//! on or off; with both off, typing inserts exactly what was typed.

use std::ops::Range;

use super::text_edit::EditState;
use crate::sql::{lex, TokenKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Typing {
    pub close_brackets: bool,
    pub uppercase_keywords: bool,
}

/// The string Tab inserts: a tab, or `width` spaces.
pub fn indent_unit(tabs: bool, width: u64) -> String {
    if tabs {
        "\t".to_string()
    } else {
        " ".repeat(width.clamp(1, 8) as usize)
    }
}

fn closer(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '\'' => Some('\''),
        '"' => Some('"'),
        _ => None,
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The kind of token that contains `offset` strictly inside it, if any.
fn inside(text: &str, offset: usize) -> Option<TokenKind> {
    lex(text)
        .into_iter()
        .find(|token| token.range.start < offset && offset < token.range.end)
        .map(|token| token.kind)
}

/// Inside a string, a quoted name or a comment, nothing is paired or
/// uppercased. A line comment runs to the line's end, so the end of the text
/// can be inside one too.
fn in_literal(text: &str, offset: usize) -> bool {
    let literal = |kind| {
        matches!(
            kind,
            TokenKind::String | TokenKind::QuotedIdentifier | TokenKind::Comment
        )
    };
    if inside(text, offset).is_some_and(literal) {
        return true;
    }
    // An unclosed string or comment ending right at the caret.
    lex(text).into_iter().any(|token| {
        token.range.end == offset
            && literal(token.kind)
            && match token.kind {
                TokenKind::Comment => text[token.range.clone()].starts_with("--"),
                _ => {
                    let body = &text[token.range.clone()];
                    let quote = body.chars().next().unwrap_or('\'');
                    body.len() < 2 || !body.ends_with(quote)
                }
            }
    })
}

/// When `typed` ends a word that is a keyword, the word's range and its
/// uppercase form. A name after `.` (`t.order`) is left alone.
pub fn keyword_before(text: &str, cursor: usize, typed: &str) -> Option<(Range<usize>, String)> {
    let ends_word = typed
        .chars()
        .next()
        .is_some_and(|c| !is_word_char(c) && c != '.');
    if !ends_word {
        return None;
    }
    let token = lex(&text[..cursor])
        .into_iter()
        .find(|token| token.range.end == cursor)?;
    if token.kind != TokenKind::Keyword {
        return None;
    }
    if text[..token.range.start].ends_with('.') {
        return None;
    }
    let word = &text[token.range.clone()];
    let upper = word.to_uppercase();
    (upper != word).then_some((token.range, upper))
}

/// Types `typed` over `range` (the selection when `None`) with `options`.
pub fn type_text(edit: &mut EditState, range: Option<Range<usize>>, typed: &str, options: Typing) {
    let range = range.unwrap_or_else(|| edit.selected_range());
    let text = edit.text().to_string();
    let mut chars = typed.chars();
    let single = match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    };
    let composing = edit.marked_range().is_some();

    if let (Some(c), true, false) = (single, options.close_brackets, composing) {
        let next = text[range.end..].chars().next();
        let literal = in_literal(&text, range.start);
        // A closer typed in front of the same closer steps over it.
        // A quote only closes a string the caret is in.
        let steps = match c {
            ')' | ']' => true,
            '\'' | '"' => literal,
            _ => false,
        };
        if range.is_empty() && next == Some(c) && steps {
            edit.move_to(range.end + c.len_utf8());
            return;
        }
        if let Some(close) = closer(c) {
            if !range.is_empty() {
                // Wrap the selection, and keep it selected.
                let inner = text[range.clone()].to_string();
                edit.replace(Some(range.clone()), &format!("{c}{inner}{close}"));
                let start = range.start + c.len_utf8();
                edit.select_range(start..start + inner.len());
                return;
            }
            let before = text[..range.start].chars().next_back();
            let pairs = !literal
                && match c {
                    // Not in `don't` or `x'…`, and not before a word.
                    '\'' | '"' => {
                        !before.is_some_and(is_word_char) && !next.is_some_and(is_word_char)
                    }
                    _ => !next.is_some_and(is_word_char),
                };
            if pairs {
                edit.replace(Some(range.clone()), &format!("{c}{close}"));
                edit.move_to(range.start + c.len_utf8());
                return;
            }
        }
    }

    if options.uppercase_keywords && !composing && range.is_empty() {
        if let Some((word, upper)) = keyword_before(&text, range.start, typed) {
            if !in_literal(&text, word.start) {
                // One change, so one Undo takes back both.
                edit.replace(Some(word.start..range.end), &format!("{upper}{typed}"));
                return;
            }
        }
    }
    edit.replace(Some(range), typed);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Typing = Typing {
        close_brackets: true,
        uppercase_keywords: true,
    };

    fn typed(text: &str, keys: &str, options: Typing) -> (String, usize) {
        let mut edit = EditState::new(text);
        edit.move_to(text.len());
        for key in keys.chars() {
            type_text(&mut edit, None, &key.to_string(), options);
        }
        (edit.text().to_string(), edit.cursor())
    }

    #[test]
    fn an_open_bracket_brings_its_closer() {
        assert_eq!(
            typed("select count", "(", ALL),
            ("select count()".into(), 13)
        );
        // Typing the closer steps over the one already there.
        assert_eq!(
            typed("select count", "(*)", ALL),
            ("select count(*)".into(), 15)
        );
        assert_eq!(
            typed("where x = ", "'a'", ALL),
            ("where x = 'a'".into(), 13)
        );
        // Off, it's just a bracket.
        assert_eq!(typed("f", "(", Typing::default()), ("f(".into(), 2));
    }

    #[test]
    fn quotes_pair_only_where_a_string_can_start() {
        assert_eq!(typed("-- don", "'", ALL).0, "-- don'");
        assert_eq!(typed("select 'it", "'", ALL).0, "select 'it'");
        assert_eq!(typed("don", "'", ALL).0, "don'");
    }

    #[test]
    fn a_selection_is_wrapped() {
        let mut edit = EditState::new("a + b");
        edit.select_range(0..5);
        type_text(&mut edit, None, "(", ALL);
        assert_eq!(edit.text(), "(a + b)");
        assert_eq!(edit.selected_range(), 1..6);
    }

    #[test]
    fn keywords_are_uppercased_when_the_word_ends() {
        assert_eq!(
            typed("", "select * from t where ", ALL).0,
            "SELECT * FROM t WHERE "
        );
        // Names, strings, comments and `t.order` stay as typed.
        assert_eq!(typed("", "select t.order ", ALL).0, "SELECT t.order ");
        assert_eq!(typed("select 'from", " ", ALL).0, "select 'from ");
        assert_eq!(typed("-- select", " ", ALL).0, "-- select ");
        assert_eq!(typed("", "select ", Typing::default()).0, "select ");
    }

    #[test]
    fn one_undo_takes_back_the_uppercasing_and_the_key() {
        let mut edit = EditState::new("select");
        edit.move_to(6);
        type_text(&mut edit, None, " ", ALL);
        assert_eq!(edit.text(), "SELECT ");
        edit.undo();
        assert_eq!(edit.text(), "select");
    }

    #[test]
    fn tab_inserts_the_chosen_indent() {
        assert_eq!(indent_unit(false, 4), "    ");
        assert_eq!(indent_unit(false, 2), "  ");
        assert_eq!(indent_unit(true, 4), "\t");
        assert_eq!(indent_unit(false, 0), " ", "at least one space");
    }
}
