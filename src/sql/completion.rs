//! SQL completion.
//!
//! Given the text before the caret and the columns already loaded, produce the
//! ranked list an editor popup shows: the columns of the table in scope, the
//! wildcard, tables where a relation is expected, functions, and keywords.
//!
//! The word being typed and the clause position come from the text before the
//! caret. The tables in scope come from the whole statement, because `FROM` is
//! usually typed after the caret has moved into the SELECT list.

use crate::db::Column;

/// How many suggestions the popup is given; the popup scrolls the rest away.
const LIMIT: usize = 50;

/// What a suggestion refers to, which decides its icon in the popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    /// `*`, meaning every column of the qualified table.
    Wildcard,
    Column,
    Table,
    Function,
    Keyword,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    pub kind: SuggestionKind,
    /// Type name for columns, schema for tables.
    pub detail: Option<String>,
    pub primary_key: bool,
    /// The schema to write before a table's name: set when the schema isn't on
    /// the connection's search path, where the bare name wouldn't be found.
    pub schema: Option<String>,
}

/// A table and its columns, as loaded from the database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogEntry {
    pub schema: String,
    pub name: String,
    pub columns: Vec<Column>,
}

#[derive(Default)]
pub struct Catalog {
    tables: Vec<CatalogEntry>,
    search_path: Vec<String>,
}

impl Catalog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(
        &mut self,
        schema: impl Into<String>,
        table: impl Into<String>,
        columns: Vec<Column>,
    ) {
        self.tables.push(CatalogEntry {
            schema: schema.into(),
            name: table.into(),
            columns,
        });
    }

    /// The schemas the connection finds unqualified names in
    /// (`current_schemas(false)`). Tables elsewhere are inserted as
    /// `schema.table`. Until it is set, every table is qualified, which is
    /// always correct, if longer.
    pub fn set_search_path(&mut self, schemas: Vec<String>) {
        self.search_path = schemas;
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    pub fn tables(&self) -> &[CatalogEntry] {
        &self.tables
    }
}

/// Suggests completions for `text`, with `cursor` as a byte offset.
pub fn complete(catalog: &Catalog, text: &str, cursor: usize) -> Vec<Suggestion> {
    let cursor = floor_char_boundary(text, cursor.min(text.len()));
    let before = &text[..cursor];

    if in_string_or_comment(before) {
        return Vec::new();
    }

    // The word and clause come from what is typed up to the caret; the tables in
    // scope come from the whole statement, because `FROM` is usually written after
    // the caret is already sitting on `alias.` in the SELECT list.
    let tokens_before = tokenize(before);
    if typing_a_number(&tokens_before, before.len()) {
        return Vec::new();
    }
    let statement = tokenize(text);
    let (word, qualifier) = word_at(&tokens_before, before);

    let mut suggestions = Vec::new();

    if let Some(qualifier) = qualifier {
        let schema_tables: Vec<&CatalogEntry> = catalog
            .tables
            .iter()
            .filter(|entry| entry.schema.eq_ignore_ascii_case(&qualifier))
            .collect();
        if let Some(entry) = resolve(catalog, &statement, &qualifier) {
            suggestions.push(Suggestion {
                label: "*".to_string(),
                kind: SuggestionKind::Wildcard,
                detail: Some(entry.name.clone()),
                primary_key: false,
                schema: None,
            });
            suggestions.extend(entry.columns.iter().map(column_suggestion));
        } else if in_table_position(&tokens_before, before.len()) {
            // `from sales.`: the schema is already written, so only the name.
            suggestions.extend(
                schema_tables
                    .into_iter()
                    .map(|entry| table_suggestion(catalog, entry, false)),
            );
        }
    } else if in_table_position(&tokens_before, before.len()) {
        suggestions.extend(
            catalog
                .tables
                .iter()
                .map(|entry| table_suggestion(catalog, entry, true)),
        );
    } else {
        for entry in tables_in_scope(catalog, &statement) {
            suggestions.extend(entry.columns.iter().map(column_suggestion));
        }
        suggestions.extend(FUNCTIONS.iter().map(|label| Suggestion {
            label: (*label).to_string(),
            kind: SuggestionKind::Function,
            detail: None,
            primary_key: false,
            schema: None,
        }));
        suggestions.extend(KEYWORDS.iter().map(|label| Suggestion {
            label: (*label).to_string(),
            kind: SuggestionKind::Keyword,
            detail: None,
            primary_key: false,
            schema: None,
        }));
    }

    rank(&mut suggestions, &word);
    suggestions.truncate(LIMIT);
    suggestions
}

/// Where the word being completed starts: the identifier characters right
/// before `cursor`. Accepting a suggestion replaces `word_start..cursor`.
pub fn word_start(text: &str, cursor: usize) -> usize {
    let before = &text[..cursor];
    before
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(cursor, |(index, _)| index)
}

/// The text a suggestion inserts. A table or column whose name isn't a plain
/// lowercase identifier is quoted, so `Order Items` goes in as
/// `"Order Items"` and still names the right table.
pub fn insert_text(suggestion: &Suggestion) -> String {
    match suggestion.kind {
        SuggestionKind::Column => identifier(&suggestion.label),
        SuggestionKind::Table => match &suggestion.schema {
            Some(schema) => format!("{}.{}", identifier(schema), identifier(&suggestion.label)),
            None => identifier(&suggestion.label),
        },
        _ => suggestion.label.clone(),
    }
}

/// A name as written in SQL: bare when it is a plain lowercase identifier,
/// quoted otherwise.
fn identifier(name: &str) -> String {
    let plain = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if plain {
        name.to_string()
    } else {
        crate::db::quote_ident(name)
    }
}

/// A table to suggest. With `qualify`, one outside the search path carries
/// its schema, so accepting it writes a name PostgreSQL will find.
fn table_suggestion(catalog: &Catalog, entry: &CatalogEntry, qualify: bool) -> Suggestion {
    let on_path = catalog
        .search_path
        .iter()
        .any(|schema| schema == &entry.schema);
    Suggestion {
        label: entry.name.clone(),
        kind: SuggestionKind::Table,
        detail: Some(entry.schema.clone()),
        primary_key: false,
        schema: (qualify && !on_path).then(|| entry.schema.clone()),
    }
}

fn column_suggestion(column: &Column) -> Suggestion {
    Suggestion {
        label: column.name.clone(),
        kind: SuggestionKind::Column,
        detail: Some(column.type_name.clone()),
        primary_key: column.primary_key,
        schema: None,
    }
}

fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

// --- tokenizing -------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Ident,
    Keyword,
    Dot,
    Comma,
    Other,
}

#[derive(Clone, Copy, Debug)]
struct Token<'a> {
    text: &'a str,
    kind: Kind,
    end: usize,
}

fn tokenize(input: &str) -> Vec<Token<'_>> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let c = bytes[i] as char;

        if c == '\'' {
            i = skip_string(bytes, i);
            continue;
        }
        if c == '-' && bytes.get(i + 1) == Some(&b'-') {
            i = skip_line(bytes, i);
            continue;
        }
        if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            while i < bytes.len()
                && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_')
            {
                i += 1;
            }
            let text = &input[start..i];
            let kind = if text.starts_with(|c: char| c.is_ascii_digit()) {
                Kind::Other
            } else if is_keyword(text) {
                Kind::Keyword
            } else {
                Kind::Ident
            };
            tokens.push(Token { text, kind, end: i });
            continue;
        }
        if c == '.' {
            tokens.push(Token {
                text: ".",
                kind: Kind::Dot,
                end: i + 1,
            });
        } else if c == ',' {
            tokens.push(Token {
                text: ",",
                kind: Kind::Comma,
                end: i + 1,
            });
        }
        i += 1;
    }

    tokens
}

fn skip_string(bytes: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            if bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    i
}

fn skip_line(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

/// True when the caret sits inside a string literal or a line comment.
fn in_string_or_comment(input: &str) -> bool {
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                let end = skip_string(bytes, i);
                if end >= bytes.len() {
                    return true;
                }
                i = end;
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                let end = skip_line(bytes, i);
                if end >= bytes.len() {
                    return true;
                }
                i = end;
            }
            _ => i += 1,
        }
    }

    false
}

// --- cursor context ---------------------------------------------------------

/// The word being typed, plus the qualifier before a `.` if there is one.
fn word_at(tokens: &[Token<'_>], before: &str) -> (String, Option<String>) {
    let Some(last) = tokens.last() else {
        return (String::new(), None);
    };

    if last.end != before.len() {
        return (String::new(), None);
    }

    match last.kind {
        Kind::Ident => {
            let qualifier = tokens.len().checked_sub(3).and_then(|index| {
                let dot = &tokens[index + 1];
                let name = &tokens[index];
                (dot.kind == Kind::Dot && name.kind == Kind::Ident).then(|| name.text.to_string())
            });
            (last.text.to_string(), qualifier)
        }
        Kind::Dot => {
            let qualifier = tokens.len().checked_sub(2).and_then(|index| {
                (tokens[index].kind == Kind::Ident).then(|| tokens[index].text.to_string())
            });
            (String::new(), qualifier)
        }
        _ => (String::new(), None),
    }
}

/// True when the caret sits right after a number (`limit 1`) or its decimal
/// point (`1.`): nothing to complete there, and an open list would only take
/// Enter away from the newline.
fn typing_a_number(tokens: &[Token<'_>], input_len: usize) -> bool {
    let number = |token: &Token<'_>| {
        token.kind == Kind::Other && token.text.starts_with(|c: char| c.is_ascii_digit())
    };
    match tokens {
        [.., last] if last.end == input_len && number(last) => true,
        [.., before_dot, dot] if dot.kind == Kind::Dot && dot.end == input_len => {
            number(before_dot) && before_dot.end + 1 == dot.end
        }
        _ => false,
    }
}

/// True when the caret is where a table name belongs.
fn in_table_position(tokens: &[Token<'_>], input_len: usize) -> bool {
    let mut index = tokens.len();

    // Drop the word being typed; it is not part of the clause yet.
    if let Some(last) = tokens.last() {
        if matches!(last.kind, Kind::Ident | Kind::Dot) && last.end == input_len {
            index -= 1;
        }
    }

    while index > 0 {
        index -= 1;
        match tokens[index].kind {
            Kind::Comma => {
                return last_keyword(tokens, index)
                    .map(|keyword| is_relation_keyword(keyword))
                    .unwrap_or(false);
            }
            Kind::Keyword => return is_relation_keyword(tokens[index].text),
            _ => {}
        }
    }

    false
}

fn last_keyword<'a>(tokens: &'a [Token<'a>], before: usize) -> Option<&'a str> {
    tokens[..before]
        .iter()
        .rev()
        .find(|token| token.kind == Kind::Keyword)
        .map(|token| token.text)
}

fn is_relation_keyword(text: &str) -> bool {
    matches!(
        text.to_ascii_lowercase().as_str(),
        "from" | "join" | "update" | "into"
    )
}

// --- scope ------------------------------------------------------------------

/// The table a qualifier refers to, matching an alias or a table name.
fn resolve<'a>(
    catalog: &'a Catalog,
    tokens: &'a [Token<'a>],
    qualifier: &str,
) -> Option<&'a CatalogEntry> {
    let qualifier = qualifier.to_ascii_lowercase();

    relations(catalog, tokens)
        .into_iter()
        .find_map(|(entry, alias)| {
            let matches_alias = alias == Some(qualifier.as_str());
            let matches_name = entry.name.to_ascii_lowercase() == qualifier;
            (matches_alias || matches_name).then_some(entry)
        })
}

/// Every table mentioned in the statement before the caret.
fn tables_in_scope<'a>(catalog: &'a Catalog, tokens: &'a [Token<'a>]) -> Vec<&'a CatalogEntry> {
    let mut entries: Vec<&CatalogEntry> = Vec::new();

    for (entry, _) in relations(catalog, tokens) {
        if !entries
            .iter()
            .any(|existing| existing.schema == entry.schema && existing.name == entry.name)
        {
            entries.push(entry);
        }
    }

    entries
}

/// Pairs each `from`/`join`/`update`/`into` target with its alias, when written.
fn relations<'a>(
    catalog: &'a Catalog,
    tokens: &'a [Token<'a>],
) -> Vec<(&'a CatalogEntry, Option<&'a str>)> {
    let mut found = Vec::new();
    let mut index = 0;

    while index < tokens.len() {
        if tokens[index].kind != Kind::Keyword || !is_relation_keyword(tokens[index].text) {
            index += 1;
            continue;
        }

        index = push_relation(catalog, tokens, index + 1, &mut found);

        // `from a, b` continues the relation list without repeating the keyword.
        while tokens.get(index).map(|token| token.kind) == Some(Kind::Comma) {
            let next = index + 1;
            if tokens.get(next).map(|token| token.kind) != Some(Kind::Ident) {
                break;
            }
            index = push_relation(catalog, tokens, next, &mut found);
        }
    }

    found
}

/// Reads one relation and its alias, appending it when the catalog knows it.
fn push_relation<'a>(
    catalog: &'a Catalog,
    tokens: &'a [Token<'a>],
    index: usize,
    found: &mut Vec<(&'a CatalogEntry, Option<&'a str>)>,
) -> usize {
    let Some((schema, name, mut next)) = read_relation_name(tokens, index) else {
        return index;
    };

    let alias = read_alias(tokens, &mut next);
    let entry = catalog.tables.iter().find(|entry| {
        entry.name.eq_ignore_ascii_case(name)
            && schema
                .map(|schema| entry.schema.eq_ignore_ascii_case(schema))
                .unwrap_or(true)
    });

    if let Some(entry) = entry {
        found.push((entry, alias));
    }

    next
}

/// Reads `name`, `schema.name`, or a quoted-free identifier sequence.
fn read_relation_name<'a>(
    tokens: &[Token<'a>],
    index: usize,
) -> Option<(Option<&'a str>, &'a str, usize)> {
    if tokens.get(index)?.kind != Kind::Ident {
        return None;
    }

    if tokens.get(index + 1).map(|token| token.kind) == Some(Kind::Dot) {
        if let Some(name) = tokens.get(index + 2) {
            if name.kind == Kind::Ident {
                return Some((Some(tokens[index].text), name.text, index + 3));
            }
        }
    }

    Some((None, tokens[index].text, index + 1))
}

fn read_alias<'a>(tokens: &[Token<'a>], index: &mut usize) -> Option<&'a str> {
    if tokens
        .get(*index)
        .map(|token| token.text.eq_ignore_ascii_case("as"))
        .unwrap_or(false)
    {
        *index += 2;
        return tokens.get(*index - 1).map(|token| token.text);
    }

    if tokens.get(*index).map(|token| token.kind) == Some(Kind::Ident) {
        let alias = tokens[*index].text;
        *index += 1;
        return Some(alias);
    }

    None
}

// --- ranking ----------------------------------------------------------------

fn rank(suggestions: &mut Vec<Suggestion>, word: &str) {
    if !word.is_empty() {
        suggestions.retain(|suggestion| {
            suggestion
                .label
                .to_ascii_lowercase()
                .contains(&word.to_ascii_lowercase())
        });
    }

    suggestions.sort_by_key(|suggestion| {
        let label = suggestion.label.to_ascii_lowercase();
        let word = word.to_ascii_lowercase();
        let match_score = if !word.is_empty() && suggestion.label.starts_with(&word) {
            0
        } else if !word.is_empty() && label.starts_with(&word) {
            1
        } else {
            2
        };
        let kind_score = match suggestion.kind {
            SuggestionKind::Wildcard => 0,
            SuggestionKind::Column => 1,
            SuggestionKind::Table => 2,
            SuggestionKind::Function => 3,
            SuggestionKind::Keyword => 4,
        };

        (match_score, kind_score, label)
    });

    suggestions.dedup_by(|a, b| a.label.eq_ignore_ascii_case(&b.label) && a.kind == b.kind);
}

// --- vocabulary -------------------------------------------------------------

const FUNCTIONS: [&str; 14] = [
    "avg",
    "cast",
    "coalesce",
    "count",
    "date_trunc",
    "length",
    "lower",
    "max",
    "min",
    "now",
    "round",
    "substring",
    "sum",
    "upper",
];

const KEYWORDS: &[&str] = &[
    "add",
    "all",
    "alter",
    "and",
    "as",
    "asc",
    "begin",
    "between",
    "by",
    "case",
    "check",
    "column",
    "commit",
    "constraint",
    "create",
    "cross",
    "default",
    "delete",
    "desc",
    "distinct",
    "drop",
    "else",
    "end",
    "exists",
    "fetch",
    "for",
    "foreign",
    "from",
    "full",
    "group",
    "having",
    "if",
    "ilike",
    "in",
    "index",
    "inner",
    "insert",
    "into",
    "is",
    "join",
    "key",
    "lateral",
    "left",
    "like",
    "limit",
    "materialized",
    "not",
    "null",
    "offset",
    "on",
    "or",
    "order",
    "outer",
    "primary",
    "references",
    "replace",
    "returning",
    "right",
    "rollback",
    "select",
    "set",
    "table",
    "then",
    "union",
    "unique",
    "update",
    "using",
    "values",
    "view",
    "where",
    "with",
];

pub(crate) fn is_keyword(text: &str) -> bool {
    KEYWORDS
        .iter()
        .any(|keyword| keyword.eq_ignore_ascii_case(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, type_name: &str, primary_key: bool) -> Column {
        Column {
            name: name.to_string(),
            type_name: type_name.to_string(),
            sql_type: type_name.to_string(),
            primary_key,
        }
    }

    #[test]
    fn the_word_starts_after_the_last_non_identifier() {
        assert_eq!(word_start("select na", 9), 7);
        assert_eq!(word_start("select w.", 9), 9);
        assert_eq!(word_start("café", "café".len()), 0);
        assert_eq!(word_start("", 0), 0);
    }

    #[test]
    fn odd_names_are_quoted_when_inserted() {
        let suggestion = |label: &str, kind| Suggestion {
            label: label.to_string(),
            kind,
            detail: None,
            primary_key: false,
            schema: None,
        };
        assert_eq!(
            insert_text(&suggestion("created_at", SuggestionKind::Column)),
            "created_at"
        );
        assert_eq!(
            insert_text(&suggestion("Order Items", SuggestionKind::Table)),
            "\"Order Items\""
        );
        assert_eq!(
            insert_text(&suggestion("Name", SuggestionKind::Column)),
            "\"Name\""
        );
        assert_eq!(
            insert_text(&suggestion("1st", SuggestionKind::Column)),
            "\"1st\""
        );
        assert_eq!(insert_text(&suggestion("*", SuggestionKind::Wildcard)), "*");
        assert_eq!(
            insert_text(&suggestion("select", SuggestionKind::Keyword)),
            "select"
        );
    }

    fn catalog() -> Catalog {
        let mut catalog = Catalog::new();
        catalog.insert(
            "sales",
            "products",
            vec![
                column("id", "int4", true),
                column("name", "text", false),
                column("price", "numeric", false),
                column("stock", "int4", false),
            ],
        );
        catalog.insert(
            "sales",
            "reviews",
            vec![
                column("id", "int4", true),
                column("product_id", "int4", false),
                column("rating", "int4", false),
                column("body", "text", false),
            ],
        );
        catalog.insert(
            "hr",
            "employees",
            vec![column("id", "int4", true), column("name", "text", false)],
        );
        catalog
    }

    fn at(text: &str) -> Vec<Suggestion> {
        complete(&catalog(), text, text.len())
    }

    fn at_cursor(text: &str, cursor: usize) -> Vec<Suggestion> {
        complete(&catalog(), text, cursor)
    }

    fn labels(suggestions: &[Suggestion]) -> Vec<&str> {
        suggestions
            .iter()
            .map(|suggestion| suggestion.label.as_str())
            .collect()
    }

    fn find<'a>(suggestions: &'a [Suggestion], label: &str) -> &'a Suggestion {
        suggestions
            .iter()
            .find(|suggestion| suggestion.label == label)
            .unwrap_or_else(|| panic!("missing {label} in {:?}", labels(suggestions)))
    }

    #[test]
    fn nothing_is_offered_while_typing_a_number() {
        assert!(at("select 1").is_empty());
        assert!(at("select * from products limit 25").is_empty());
        assert!(at("select 1.").is_empty());
        assert!(at("select 1.5").is_empty());
        // A space after the number is a new word again.
        assert!(!at("select 1 ").is_empty());
        // Digits inside a name are still part of the name.
        let text = "select * from t2";
        assert!(!typing_a_number(&tokenize(text), text.len()));
    }

    #[test]
    fn suggests_keywords_for_a_partial_word() {
        let suggestions = at("sel");

        assert_eq!(suggestions[0].label, "select");
        assert_eq!(suggestions[0].kind, SuggestionKind::Keyword);
    }

    #[test]
    fn suggests_tables_where_a_relation_belongs() {
        let suggestions = at("select * from pro");

        assert_eq!(suggestions[0].label, "products");
        assert_eq!(suggestions[0].kind, SuggestionKind::Table);
        assert_eq!(suggestions[0].detail.as_deref(), Some("sales"));
    }

    #[test]
    fn tables_off_the_search_path_go_in_with_their_schema() {
        let mut catalog = catalog();
        catalog.set_search_path(vec!["sales".to_string()]);
        let text = "select * from ";
        let suggestions = complete(&catalog, text, text.len());
        assert_eq!(insert_text(find(&suggestions, "products")), "products");
        assert_eq!(insert_text(find(&suggestions, "employees")), "hr.employees");
    }

    #[test]
    fn without_a_search_path_every_table_is_qualified() {
        assert_eq!(
            insert_text(find(&at("select * from pro"), "products")),
            "sales.products"
        );
    }

    #[test]
    fn a_written_schema_lists_its_tables_by_name() {
        let suggestions = at("select * from hr.");
        assert_eq!(labels(&suggestions), ["employees"]);
        assert_eq!(insert_text(&suggestions[0]), "employees");
        // A word after the dot filters them.
        assert_eq!(labels(&at("select * from sales.rev")), ["reviews"]);
    }

    #[test]
    fn odd_schema_names_are_quoted_too() {
        let mut catalog = Catalog::new();
        catalog.insert("Big Shop", "Order Items", Vec::new());
        let text = "select * from Ord";
        let suggestions = complete(&catalog, text, text.len());
        assert_eq!(insert_text(&suggestions[0]), "\"Big Shop\".\"Order Items\"");
    }

    #[test]
    fn suggests_tables_after_insert_into() {
        assert_eq!(at("insert into rev")[0].label, "reviews");
    }

    #[test]
    fn continues_a_relation_list_after_a_comma() {
        assert_eq!(at("select * from products p, rev")[0].label, "reviews");
    }

    #[test]
    fn offers_the_columns_of_the_table_in_scope() {
        let suggestions = at("select  from products where ");

        assert_eq!(
            find(&suggestions, "price").detail.as_deref(),
            Some("numeric")
        );
        assert!(find(&suggestions, "id").primary_key);
        assert!(
            !labels(&suggestions).contains(&"rating"),
            "reviews is not in scope: {:?}",
            labels(&suggestions)
        );
    }

    #[test]
    fn qualified_columns_follow_the_alias_written_after_the_caret() {
        let text = "select p. from products p";
        let suggestions = at_cursor(text, "select p.".len());

        assert_eq!(suggestions[0].label, "*");
        assert_eq!(suggestions[0].kind, SuggestionKind::Wildcard);
        assert_eq!(suggestions[0].detail.as_deref(), Some("products"));
        assert_eq!(find(&suggestions, "stock").detail.as_deref(), Some("int4"));
        assert!(!labels(&suggestions).contains(&"rating"));
    }

    #[test]
    fn qualified_columns_accept_the_table_name() {
        let text = "select products. from products";
        let suggestions = at_cursor(text, "select products.".len());

        assert_eq!(suggestions[0].label, "*");
        assert_eq!(find(&suggestions, "price").kind, SuggestionKind::Column);
    }

    #[test]
    fn joins_merge_both_tables_when_unqualified() {
        let suggestions = at("select  from products p join reviews r where ");

        assert_eq!(find(&suggestions, "price").kind, SuggestionKind::Column);
        assert_eq!(find(&suggestions, "rating").kind, SuggestionKind::Column);
    }

    #[test]
    fn a_column_shared_by_two_tables_is_suggested_once() {
        let suggestions = at("select  from products p join reviews r where ");
        let ids = suggestions
            .iter()
            .filter(|suggestion| suggestion.label == "id")
            .count();

        assert_eq!(ids, 1, "{:?}", labels(&suggestions));
    }

    #[test]
    fn prefixes_filter_and_rank_columns() {
        let suggestions = at_cursor("select rat from reviews", "select rat".len());

        assert_eq!(suggestions[0].label, "rating");
        assert!(!labels(&suggestions).contains(&"price"));
    }

    #[test]
    fn the_wildcard_is_only_offered_when_qualified() {
        let unqualified = at("select  from products ");

        assert!(!labels(&unqualified).contains(&"*"));
    }

    #[test]
    fn no_suggestions_inside_a_string_or_a_comment() {
        assert!(at("select 'sel").is_empty());
        assert!(at("select 1 -- sel").is_empty());
        assert!(at("-- products
select sel")
        .iter()
        .any(|s| s.label == "select"));
    }

    #[test]
    fn an_empty_catalog_still_offers_vocabulary() {
        let suggestions = complete(&Catalog::new(), "co", 2);

        assert!(labels(&suggestions).contains(&"count"));
        assert!(labels(&suggestions).contains(&"commit"));
    }

    #[test]
    fn a_cursor_past_the_end_is_clamped() {
        let suggestions = complete(&catalog(), "sel", 99);

        assert_eq!(suggestions[0].label, "select");
    }

    #[test]
    fn a_cursor_inside_a_multibyte_character_does_not_panic() {
        let text = "select 'é' from products";
        let cursor = text.find('é').unwrap() + 1;

        let _ = complete(&catalog(), text, cursor);
    }
}
