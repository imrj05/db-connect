//! SQL text tooling: completion, and the lexer the editor colours and splits
//! statements with.

pub mod completion;
pub mod lexer;

pub use completion::{complete, Catalog, CatalogEntry, Suggestion, SuggestionKind};
pub use lexer::{lex, statement_at, statements, Token, TokenKind};
