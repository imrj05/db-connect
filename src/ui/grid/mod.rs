//! The read-only data grid (design.md §8): one per open table tab.

mod filters;
mod model;
mod view;

pub use model::thousands;
pub use view::{bind_keys, Field, RowDetails, TableView};
