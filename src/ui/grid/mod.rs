//! The read-only data grid (design.md §8): a [`ResultGrid`] of rows, used by
//! table tabs ([`TableView`]) and by SQL query results.

mod edits;
mod filters;
mod model;
mod result;
mod view;

pub use model::{set_font_size as set_grid_font_size, thousands};

/// Cells containing `query`, ignoring case, as (row, column) in reading order.
pub fn find_cells(rows: &[Vec<Option<String>>], query: &str) -> Vec<(usize, usize)> {
    model::find_matches(rows, query)
        .into_iter()
        .map(|cell| (cell.row, cell.column))
        .collect()
}
pub use result::{ColumnsResized, Field, FollowKey, ResultGrid, RowDetails};
pub use view::{ColumnsHidden, CommitHeld, TableView};

/// The grid's keys and its table tab's.
pub fn bind_keys(cx: &mut gpui::App) {
    result::bind_keys(cx);
    view::bind_keys(cx);
    filters::bind_keys(cx);
}
