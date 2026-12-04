//! The read-only data grid (design.md §8): one per open table tab.

mod model;
mod view;

pub use view::{bind_keys, TableView};
