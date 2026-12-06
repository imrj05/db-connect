//! The read-only data grid (design.md §8): a [`ResultGrid`] of rows, used by
//! table tabs ([`TableView`]) and by SQL query results.

mod edits;
mod filters;
mod model;
mod result;
mod view;

pub use model::thousands;
pub use result::{bind_keys, ColumnsResized, Field, ResultGrid, RowDetails};
pub use view::{TableView, ROW_LIMIT};
