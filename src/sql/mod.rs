//! SQL text tooling: completion, and the lexer the editor colours and splits
//! statements with.

pub mod completion;
pub mod format;
pub mod lexer;
pub mod writes;

pub use completion::{
    complete, insert_text, word_start, Catalog, CatalogEntry, Suggestion, SuggestionKind,
};
pub use format::format;
pub use lexer::{lex, statement_at, statement_span, statements, Token, TokenKind};
pub use writes::{unbounded_write, UnboundedWrite};
