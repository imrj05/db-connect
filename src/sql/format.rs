//! ⌘I: lays SQL out again, one clause per line.
//!
//! It works on the lexer's tokens and only changes the space between them:
//! every word, string, comment and operator comes out as it went in, apart
//! from keywords, which are upper-cased (PostgreSQL folds unquoted words, so
//! that changes nothing). The layout depends only on the tokens, so
//! formatting formatted SQL gives the same text.

use super::lexer::{lex, TokenKind};

const INDENT: &str = "  ";

/// Characters that make up an operator; adjacent ones form one (`::`, `<=`).
const OPERATOR: &str = "+-*/<>=~!@#%^&|`?:";

/// Keywords that start a line: a clause of their statement.
const CLAUSES: [&str; 15] = [
    "SELECT",
    "FROM",
    "WHERE",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "VALUES",
    "SET",
    "RETURNING",
    "WITH",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "UPDATE",
    "INSERT",
];

/// Words before JOIN that belong on its line.
const JOIN_WORDS: [&str; 7] = [
    "LEFT", "RIGHT", "INNER", "FULL", "CROSS", "NATURAL", "OUTER",
];

/// Keywords followed by a space before `(`; any other keyword is a function
/// (`COALESCE(`, `LEFT(`).
const SPACED: [&str; 16] = [
    "IN", "VALUES", "AS", "ON", "USING", "EXISTS", "ANY", "ALL", "NOT", "AND", "OR", "INTO",
    "TABLE", "OVER", "FROM", "WHERE",
];

#[derive(Clone, Debug)]
struct Piece {
    kind: TokenKind,
    text: String,
}

impl Piece {
    fn is(&self, word: &str) -> bool {
        self.kind == TokenKind::Keyword && self.text == word
    }

    fn is_operator(&self) -> bool {
        self.kind == TokenKind::Other && self.text.chars().all(|c| OPERATOR.contains(c))
    }
}

/// The tokens without white space: keywords upper-cased, and operator
/// characters that touched in `text` joined into one.
fn pieces(text: &str) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut touching = false;
    for token in lex(text) {
        let source = &text[token.range.clone()];
        if token.kind == TokenKind::Whitespace {
            touching = false;
            continue;
        }
        let piece = Piece {
            kind: token.kind,
            text: if token.kind == TokenKind::Keyword {
                source.to_uppercase()
            } else {
                source.to_string()
            },
        };
        match pieces.last_mut() {
            Some(last) if touching && last.is_operator() && piece.is_operator() => {
                last.text.push_str(&piece.text);
            }
            _ => pieces.push(piece),
        }
        touching = true;
    }
    pieces
}

/// One level of parentheses.
struct Frame {
    /// A `(SELECT …)`: its clauses get lines of their own.
    block: bool,
    indent: usize,
    /// The clause last started at this level, such as `SELECT`.
    clause: Option<String>,
    /// A `BETWEEN` waits for its `AND`, which stays on the line.
    between: bool,
    /// The current clause's commas start lines (a SELECT list).
    list: bool,
}

impl Frame {
    fn new(block: bool, indent: usize) -> Self {
        Self {
            block,
            indent,
            clause: None,
            between: false,
            list: false,
        }
    }
}

struct Writer {
    out: String,
    /// The next piece starts a line.
    line_start: bool,
}

impl Writer {
    fn newline(&mut self, indent: usize) {
        while self.out.ends_with(' ') {
            self.out.pop();
        }
        // Already at the start of a line: only its indent changes.
        if !self.line_start && !self.out.is_empty() {
            self.out.push('\n');
        }
        self.out.push_str(&INDENT.repeat(indent));
        self.line_start = true;
    }

    fn push(&mut self, text: &str, space: bool) {
        if space && !self.line_start {
            self.out.push(' ');
        }
        self.out.push_str(text);
        self.line_start = false;
    }
}

pub fn format(text: &str) -> String {
    let pieces = pieces(text);
    let mut writer = Writer {
        out: String::new(),
        line_start: true,
    };
    let mut frames = vec![Frame::new(true, 0)];
    let mut blank_line = false;
    let mut after_comment = false;

    for (index, piece) in pieces.iter().enumerate() {
        let prev = index.checked_sub(1).map(|i| &pieces[i]);
        let next = pieces.get(index + 1);
        let frame = frames.last_mut().expect("a frame");
        let indent = frame.indent;

        if blank_line {
            writer.newline(0);
            writer.out.push('\n');
            writer.line_start = true;
            blank_line = false;
        } else if after_comment {
            writer.newline(indent + usize::from(frame.clause.is_some()));
        }
        after_comment = false;

        // Does this piece start a line?
        let starts_clause = frame.block && starts_clause(piece, prev, next);
        if starts_clause {
            writer.newline(indent);
            frame.clause = Some(piece.text.clone());
            frame.between = false;
            frame.list =
                matches!(piece.text.as_str(), "SELECT" | "SET") && has_list(&pieces[index + 1..]);
        } else if frame.block
            && (piece.is("AND") || piece.is("OR"))
            && matches!(
                frame.clause.as_deref(),
                Some("WHERE" | "HAVING") | Some("JOIN")
            )
        {
            if piece.is("AND") && frame.between {
                frame.between = false;
            } else {
                writer.newline(indent + 1);
            }
        }
        if piece.is("BETWEEN") {
            frame.between = true;
        }

        let space = space_before(piece, prev, pieces.get(index.wrapping_sub(2)));
        writer.push(&piece.text, space);

        // What it means for the pieces after it.
        let depth = frames.len();
        let frame = frames.last_mut().expect("a frame");
        let (frame_indent, comma_breaks) = (frame.indent, frame.block && frame.list);
        match piece.text.as_str() {
            "(" if piece.kind == TokenKind::Other => {
                let block = next.is_some_and(|next| next.is("SELECT") || next.is("WITH"));
                let inner = frame_indent + 1;
                frames.push(Frame::new(block, inner));
                if block {
                    writer.newline(inner);
                }
            }
            ")" if piece.kind == TokenKind::Other && depth > 1 => {
                frames.pop();
            }
            "," if comma_breaks => writer.newline(frame_indent + 1),
            _ => {}
        }
        if piece.kind == TokenKind::Semicolon {
            frames.truncate(1);
            frames[0] = Frame::new(true, 0);
            blank_line = next.is_some();
        } else if piece.is("SELECT") || piece.is("SET") {
            let frame = frames.last().expect("a frame");
            if frame.list {
                writer.newline(frame.indent + 1);
            }
        } else if piece.kind == TokenKind::Comment && piece.text.starts_with("--") {
            after_comment = next.is_some();
        }
    }

    // A `)` that closes a block goes on its own line: done as a fix-up so
    // the loop above stays one pass.
    close_blocks(&writer.out)
}

/// Whether `piece` begins a clause line of its statement.
fn starts_clause(piece: &Piece, prev: Option<&Piece>, next: Option<&Piece>) -> bool {
    if piece.kind != TokenKind::Keyword {
        return false;
    }
    let after = |word: &str| prev.is_some_and(|prev| prev.is(word));
    let text = piece.text.as_str();
    match text {
        "GROUP" | "ORDER" => next.is_some_and(|next| next.is("BY")),
        // DELETE FROM and a FROM inside EXTRACT/SUBSTRING-like calls stay put.
        "FROM" => !after("DELETE") && !after("DISTINCT"),
        "DELETE" => true,
        "JOIN" => !JOIN_WORDS.iter().any(|word| after(word)),
        word if JOIN_WORDS.contains(&word) && word != "OUTER" => {
            next.is_some_and(|next| next.is("JOIN") || next.is("OUTER"))
        }
        "UPDATE" => !after("DO") && !after("FOR"),
        _ => CLAUSES.contains(&text),
    }
}

/// Whether the clause starting here has a comma at its own level before the
/// next clause.
fn has_list(rest: &[Piece]) -> bool {
    let mut depth = 0usize;
    for (index, piece) in rest.iter().enumerate() {
        match piece.text.as_str() {
            "(" if piece.kind == TokenKind::Other => depth += 1,
            ")" if piece.kind == TokenKind::Other => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            "," if depth == 0 => return true,
            _ if piece.kind == TokenKind::Semicolon => return false,
            _ if depth == 0
                && starts_clause(
                    piece,
                    index.checked_sub(1).map(|i| &rest[i]),
                    rest.get(index + 1),
                ) =>
            {
                return false
            }
            _ => {}
        }
    }
    false
}

/// Whether a space separates `piece` from the one before it on a line.
fn space_before(piece: &Piece, prev: Option<&Piece>, before_prev: Option<&Piece>) -> bool {
    let Some(prev) = prev else {
        return false;
    };
    let text = piece.text.as_str();
    let other = |piece: &Piece, chars: &[&str]| {
        piece.kind == TokenKind::Other && chars.contains(&piece.text.as_str())
    };
    // Never make a comment out of two pieces.
    let joined = format!("{}{}", prev.text, piece.text);
    if joined.contains("--") || joined.contains("/*") || joined.contains("*/") {
        return true;
    }
    if piece.kind == TokenKind::Semicolon || other(piece, &[",", ")", "]", ".", "["]) {
        return false;
    }
    if other(prev, &["(", "[", "."]) || prev.text == "::" || text == "::" {
        return false;
    }
    if text == "(" && piece.kind == TokenKind::Other {
        return match prev.kind {
            TokenKind::Keyword => SPACED.contains(&prev.text.as_str()),
            // `INSERT INTO t (a, b)` is a list, `count(*)` a call.
            TokenKind::Word | TokenKind::QuotedIdentifier => {
                before_prev.is_some_and(|word| word.is("INTO") || word.is("TABLE"))
            }
            _ => true,
        };
    }
    // A sign: `-1` after an operator, `(`, `,` or a keyword.
    if prev.is_operator()
        && (prev.text == "-" || prev.text == "+")
        && before_prev.is_none_or(|before| {
            before.is_operator() || other(before, &["(", ","]) || before.kind == TokenKind::Keyword
        })
    {
        return false;
    }
    true
}

/// Puts a `)` that ends a block subquery on its own line, at the block's
/// outer indent. Blocks are the only places a line ends with `(`.
fn close_blocks(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::new();
    // The indent of each open block's `(` line.
    let mut open: Vec<usize> = Vec::new();
    for line in lines {
        let mut line = line.to_string();
        let indent = line.len() - line.trim_start().len();
        // Close blocks whose `)` this line holds: scan for the matching one.
        loop {
            let Some(&outer) = open.last() else {
                break;
            };
            let Some(at) = matching_close(&line) else {
                break;
            };
            open.pop();
            let (head, tail) = line.split_at(at);
            let head = head.trim_end().to_string();
            if head.trim().is_empty() {
                line = format!("{}{}", " ".repeat(outer), tail.trim_start());
                break;
            }
            out.push(head);
            line = format!("{}{}", " ".repeat(outer), tail);
        }
        if line.trim_end().ends_with('(') {
            open.push(indent);
        }
        out.push(line);
    }
    let mut text = out.join("\n");
    if text.ends_with('\n') {
        text.pop();
    }
    text
}

/// Where the `)` that closes an enclosing block is in `line`: the first `)`
/// with no `(` before it on the line, outside strings and comments.
fn matching_close(line: &str) -> Option<usize> {
    let mut depth = 0usize;
    for token in lex(line) {
        if token.kind != TokenKind::Other {
            continue;
        }
        match &line[token.range.clone()] {
            "(" => depth += 1,
            ")" if depth == 0 => return Some(token.range.start),
            ")" => depth -= 1,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pieces a text is made of, as the formatter compares them.
    fn texts(text: &str) -> Vec<String> {
        lex(text)
            .into_iter()
            .filter(|token| token.kind != TokenKind::Whitespace)
            .map(|token| {
                let source = &text[token.range];
                if token.kind == TokenKind::Keyword {
                    source.to_uppercase()
                } else {
                    source.to_string()
                }
            })
            .collect()
    }

    const SAMPLES: [&str; 8] = [
        "select id, name from customers where id > 1 and name like 'A%' order by id",
        "select o.id,c.name ,  sum(o.total)::numeric(10,2) as total from orders o left join customers c on c.id=o.customer_id group by o.id,c.name having count(*)>1",
        "-- top customers\nselect * from t; /* two */ select 'a;b', \"x;y\", $$c;d$$ from u -- trailing",
        "select * from (select id from orders where total between 1 and 5 and id <> 3) sub where id in (1,2,3)",
        "insert into t (a, b) values (1, -2), ($1, 'x') returning id",
        "update t set a = 1, b = coalesce(b, 0) where id = any($1)",
        "with recent as (select * from orders) select count(*) from recent",
        "select a->>'k', a#>'{x}', b || c, d @> e from t where x is not null",
    ];

    #[test]
    fn formatting_keeps_every_token_comment_and_string() {
        for sample in SAMPLES {
            let formatted = format(sample);
            assert_eq!(texts(&formatted), texts(sample), "{formatted}");
        }
    }

    #[test]
    #[ignore = "prints the samples, to look at the layout"]
    fn print_samples() {
        for sample in SAMPLES {
            println!("{}\n-----", format(sample));
        }
    }

    #[test]
    fn formatting_twice_changes_nothing() {
        for sample in SAMPLES {
            let once = format(sample);
            assert_eq!(format(&once), once, "{once}");
        }
    }

    #[test]
    fn clauses_start_lines_and_select_lists_take_one_line_each() {
        assert_eq!(
            format("select id, name from customers where id > 1 and name like 'A%' order by id"),
            "SELECT\n  id,\n  name\nFROM customers\nWHERE id > 1\n  AND name LIKE 'A%'\nORDER BY id"
        );
        assert_eq!(format("select 1"), "SELECT 1");
    }

    #[test]
    fn joins_casts_calls_and_signs_read_naturally() {
        assert_eq!(
            format("select sum(o.total)::numeric(10,2) from orders o left join c on c.id=o.c_id"),
            "SELECT sum(o.total)::numeric(10, 2)\nFROM orders o\nLEFT JOIN c ON c.id = o.c_id"
        );
        assert_eq!(
            format("insert into t (a) values (-1)"),
            "INSERT INTO t (a)\nVALUES (-1)"
        );
    }

    #[test]
    fn subqueries_are_indented_and_between_keeps_its_and() {
        assert_eq!(
            format("select * from (select id from o where t between 1 and 5 and id <> 3) s"),
            "SELECT *\nFROM (\n  SELECT id\n  FROM o\n  WHERE t BETWEEN 1 AND 5\n    AND id <> 3\n) s"
        );
    }

    #[test]
    fn statements_are_a_blank_line_apart_and_line_comments_end_their_line() {
        assert_eq!(
            format("-- note\nselect 1; select 2 -- why"),
            "-- note\nSELECT 1;\n\nSELECT 2 -- why"
        );
    }
}
