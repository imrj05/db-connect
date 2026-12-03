//! SQL text tooling: currently completion.

pub mod completion;

pub use completion::{complete, Catalog, CatalogEntry, Suggestion, SuggestionKind};
