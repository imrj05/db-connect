//! A PostgreSQL-aware lexer for the editor: enough to colour SQL and to find
//! where statements end, without parsing it.
//!
//! It knows the places where a `;` or `--` is *not* what it looks like:
//! string literals (`'it''s'`, `E'a\'b'`), quoted identifiers (`"a;b"`),
//! dollar-quoted bodies (`$fn$ ... ; ... $fn$`), and line and nested block
//! comments. Anything unterminated runs to the end of the text, as the server
//! would read it.

use std::ops::Range;

use super::completion::is_keyword;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    /// Any other bare word: a table, column, or function name.
    Word,
    QuotedIdentifier,
    String,
    Number,
    /// `$1`, `$2`: a statement parameter.
    Parameter,
    Comment,
    Semicolon,
    Whitespace,
    /// Operators and punctuation.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub range: Range<usize>,
}

pub fn lex(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let start = i;
        let c = bytes[i];
        let next = bytes.get(i + 1).copied();

        let kind = if c.is_ascii_whitespace() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            TokenKind::Whitespace
        } else if c == b'-' && next == Some(b'-') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            TokenKind::Comment
        } else if c == b'/' && next == Some(b'*') {
            i = skip_block_comment(bytes, i);
            TokenKind::Comment
        } else if c == b'\'' {
            i = skip_quoted(bytes, i, b'\'', false);
            TokenKind::String
        } else if (c == b'e' || c == b'E') && next == Some(b'\'') {
            // E'...' strings allow backslash escapes.
            i = skip_quoted(bytes, i + 1, b'\'', true);
            TokenKind::String
        } else if c == b'"' {
            i = skip_quoted(bytes, i, b'"', false);
            TokenKind::QuotedIdentifier
        } else if c == b'$' {
            if let Some(end) = dollar_quote(text, i) {
                i = end;
                TokenKind::String
            } else if next.is_some_and(|n| n.is_ascii_digit()) {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                TokenKind::Parameter
            } else {
                i += 1;
                TokenKind::Other
            }
        } else if c.is_ascii_digit() || (c == b'.' && next.is_some_and(|n| n.is_ascii_digit())) {
            i = skip_number(bytes, i);
            TokenKind::Number
        } else if is_word_start(text, i) {
            while i < bytes.len() && is_word_continue(text, i) {
                i += char_len(text, i);
            }
            if is_keyword(&text[start..i]) {
                TokenKind::Keyword
            } else {
                TokenKind::Word
            }
        } else if c == b';' {
            i += 1;
            TokenKind::Semicolon
        } else {
            i += char_len(text, i);
            TokenKind::Other
        };

        tokens.push(Token {
            kind,
            range: start..i,
        });
    }

    tokens
}

fn char_len(text: &str, i: usize) -> usize {
    text[i..].chars().next().map_or(1, char::len_utf8)
}

fn is_word_start(text: &str, i: usize) -> bool {
    text[i..]
        .chars()
        .next()
        .is_some_and(|c| c == '_' || c.is_alphabetic())
}

fn is_word_continue(text: &str, i: usize) -> bool {
    text[i..]
        .chars()
        .next()
        .is_some_and(|c| c == '_' || c == '$' || c.is_alphanumeric())
}

/// Past a quoted run that opens at `i`. A doubled quote is an escaped quote;
/// with `backslash`, so is `\'`.
fn skip_quoted(bytes: &[u8], mut i: usize, quote: u8, backslash: bool) -> usize {
    i += 1;
    while i < bytes.len() {
        if backslash && bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            if bytes.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// Past a `/* */` comment, which PostgreSQL lets nest.
fn skip_block_comment(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    bytes.len()
}

fn skip_number(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b'_') {
        i += 1;
    }
    // An exponent: 1e10, 2.5E-3.
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut j = i + 1;
        if j < bytes.len() && (bytes[j] == b'+' || bytes[j] == b'-') {
            j += 1;
        }
        if j < bytes.len() && bytes[j].is_ascii_digit() {
            i = j;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    i
}

/// A `$tag$ ... $tag$` body starting at `i`, if one starts there: returns the
/// end of the closing tag (or the text's end when it never closes).
fn dollar_quote(text: &str, i: usize) -> Option<usize> {
    let rest = &text[i + 1..];
    let tag_len = rest.find('$')?;
    let tag = &rest[..tag_len];
    let valid = tag
        .chars()
        .enumerate()
        .all(|(n, c)| c == '_' || c.is_alphabetic() || (n > 0 && c.is_ascii_digit()));
    if !valid {
        return None;
    }
    let delimiter = &text[i..i + tag_len + 2];
    let body = i + delimiter.len();
    Some(
        text[body..]
            .find(delimiter)
            .map_or(text.len(), |close| body + close + delimiter.len()),
    )
}

/// The statements in `text`, as trimmed ranges without their `;`. A stretch
/// with nothing but whitespace and comments is not a statement.
pub fn statements(text: &str) -> Vec<Range<usize>> {
    spans(text)
        .into_iter()
        .filter_map(|span| span.statement)
        .collect()
}

/// The statement to run for a caret at `cursor`: the one it is in, or when it
/// sits in a blank stretch (say, after the last `;`), the nearest one before
/// it, else the nearest one after.
pub fn statement_at(text: &str, cursor: usize) -> Option<Range<usize>> {
    let spans = spans(text);
    let index = spans
        .iter()
        .position(|span| cursor <= span.end)
        .unwrap_or(spans.len().saturating_sub(1));

    if let Some(statement) = spans.get(index).and_then(|span| span.statement.clone()) {
        return Some(statement);
    }
    spans[..index.min(spans.len())]
        .iter()
        .rev()
        .chain(spans.iter().skip(index + 1))
        .find_map(|span| span.statement.clone())
}

/// The whole stretch between the real `;`s around `cursor`, untrimmed: the
/// one statement completion should read, even while it is half typed.
pub fn statement_span(text: &str, cursor: usize) -> Range<usize> {
    let mut start = 0;
    for token in lex(text) {
        if token.kind != TokenKind::Semicolon {
            continue;
        }
        if token.range.end <= cursor {
            start = token.range.end;
        } else {
            return start..token.range.start;
        }
    }
    start..text.len()
}

/// A stretch of text up to and including a `;` (or the text's end).
struct Span {
    /// Where the stretch ends, including its `;`.
    end: usize,
    /// The trimmed statement inside, if it has one.
    statement: Option<Range<usize>>,
}

fn spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut first: Option<usize> = None;
    let mut last = 0;

    let mut close = |first: &mut Option<usize>, last: usize, end: usize| {
        spans.push(Span {
            end,
            statement: first.take().map(|start| start..last),
        });
    };

    for token in lex(text) {
        match token.kind {
            TokenKind::Semicolon => close(&mut first, last, token.range.end),
            TokenKind::Whitespace | TokenKind::Comment => {}
            _ => {
                first.get_or_insert(token.range.start);
                last = token.range.end;
            }
        }
    }
    close(&mut first, last, text.len());
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(TokenKind, &str)> {
        lex(text)
            .into_iter()
            .filter(|token| token.kind != TokenKind::Whitespace)
            .map(|token| (token.kind, &text[token.range]))
            .collect()
    }

    fn texts<'a>(text: &'a str, ranges: &[Range<usize>]) -> Vec<&'a str> {
        ranges.iter().map(|range| &text[range.clone()]).collect()
    }

    #[test]
    fn lexes_the_basic_kinds() {
        use TokenKind::*;
        assert_eq!(
            kinds("SELECT id, 'a' FROM t WHERE n > 1.5e3 -- note"),
            [
                (Keyword, "SELECT"),
                (Word, "id"),
                (Other, ","),
                (String, "'a'"),
                (Keyword, "FROM"),
                (Word, "t"),
                (Keyword, "WHERE"),
                (Word, "n"),
                (Other, ">"),
                (Number, "1.5e3"),
                (Comment, "-- note"),
            ]
        );
    }

    #[test]
    fn quotes_escape_by_doubling() {
        assert_eq!(kinds("'it''s'"), [(TokenKind::String, "'it''s'")]);
        assert_eq!(
            kinds(r#""a""b""#),
            [(TokenKind::QuotedIdentifier, r#""a""b""#)]
        );
    }

    #[test]
    fn e_strings_allow_backslash_escapes() {
        assert_eq!(kinds(r"E'a\'b'"), [(TokenKind::String, r"E'a\'b'")]);
    }

    #[test]
    fn dollar_quotes_hold_anything() {
        let text = "$fn$ select 1; -- x $fn$";
        assert_eq!(kinds(text), [(TokenKind::String, text)]);
        assert_eq!(kinds("$$a;b$$"), [(TokenKind::String, "$$a;b$$")]);
        assert_eq!(kinds("$1"), [(TokenKind::Parameter, "$1")]);
    }

    #[test]
    fn block_comments_nest() {
        let text = "/* a /* b */ c */";
        assert_eq!(kinds(text), [(TokenKind::Comment, text)]);
    }

    #[test]
    fn unterminated_runs_to_the_end() {
        assert_eq!(kinds("'abc"), [(TokenKind::String, "'abc")]);
        assert_eq!(kinds("/* abc"), [(TokenKind::Comment, "/* abc")]);
    }

    #[test]
    fn words_may_be_unicode() {
        assert_eq!(kinds("café_1"), [(TokenKind::Word, "café_1")]);
    }

    #[test]
    fn statements_split_on_real_semicolons_only() {
        let text = "select ';'; select \"a;b\" from t;\n$$x;y$$; -- c;\nselect 3";
        assert_eq!(
            texts(text, &statements(text)),
            ["select ';'", "select \"a;b\" from t", "$$x;y$$", "select 3"]
        );
    }

    #[test]
    fn comment_only_stretches_are_not_statements() {
        let text = "-- just a note;\n;  ; /* x */";
        assert!(statements(text).is_empty());
    }

    #[test]
    fn statement_at_picks_the_one_under_the_caret() {
        let text = "select 1;\nselect 2;\nselect 3";
        let at = |cursor| statement_at(text, cursor).map(|range| &text[range]);

        assert_eq!(at(0), Some("select 1"));
        assert_eq!(at(8), Some("select 1"));
        assert_eq!(at(12), Some("select 2"));
        assert_eq!(at(text.len()), Some("select 3"));
    }

    #[test]
    fn statement_at_after_the_last_semicolon_falls_back_to_the_one_before() {
        let text = "select 1;\nselect 2;\n\n";
        assert_eq!(
            statement_at(text, text.len()).map(|range| &text[range]),
            Some("select 2")
        );
    }

    #[test]
    fn statement_at_in_leading_blank_space_takes_the_next_one() {
        let text = ";\n\nselect 1";
        assert_eq!(
            statement_at(text, 1).map(|range| &text[range]),
            Some("select 1")
        );
    }

    #[test]
    fn statement_span_is_the_stretch_between_semicolons() {
        let text = "select 1; select a. from t; select 3";
        let cursor = text.find("a.").unwrap() + 2;
        assert_eq!(&text[statement_span(text, cursor)], " select a. from t");
        assert_eq!(&text[statement_span(text, 3)], "select 1");
        assert_eq!(&text[statement_span(text, text.len())], " select 3");
        // A `;` inside a string doesn't split.
        let text = "select ';', x";
        assert_eq!(statement_span(text, text.len()), 0..text.len());
    }

    #[test]
    fn statement_at_ignores_semicolons_in_comments_and_strings() {
        let text = "select ';' as a -- not; here\n, 1;\n\
                    /* ; */ select $$x;y$$, \"a;b\";\n\
                    select 3";
        let at = |needle: &str| {
            let cursor = text.find(needle).unwrap() + 1;
            statement_at(text, cursor).map(|range| text[range].trim().to_string())
        };
        assert_eq!(
            at("as a").as_deref(),
            Some("select ';' as a -- not; here\n, 1")
        );
        // In the comment, the string and the quoted name: the same statement.
        assert_eq!(at("not;"), at("as a"));
        assert_eq!(
            at("x;y").as_deref(),
            // A comment before the statement isn't part of it.
            Some("select $$x;y$$, \"a;b\"")
        );
        assert_eq!(at("a;b"), at("x;y"));
        assert_eq!(at("select 3").as_deref(), Some("select 3"));
    }

    #[test]
    fn nothing_to_run_in_empty_text() {
        assert_eq!(statement_at("", 0), None);
        assert_eq!(statement_at("  -- x", 3), None);
    }
}
