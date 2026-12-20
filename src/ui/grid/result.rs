//! A set of rows drawn as a virtualised grid, with cell selection and the
//! keyboard. Used by a table tab (under its filter bar) and by a SQL query's
//! results.
//!
//! Layout: an outer element scrolls sideways and holds the header and the row
//! list at the grid's full width, so the header always lines up with the
//! cells. The row list scrolls vertically and only builds the rows in view.
//! Both are restricted to their own axis, so a trackpad swipe moves one or
//! the other, never the list down when you meant sideways.
//!
//! ⌘Y (or double-clicking a cell) opens the cell viewer under the selected
//! cell: the whole value, JSON pretty-printed, scrollable, with Copy. It
//! follows the selection as the arrow keys move it; ⌘Y again or Esc closes it.
//!
//! Space (or ⌘-click) selects the selected cell's row, and again unselects
//! it; several rows can be selected. ⌘⇧C copies the selected rows as CSV with
//! a header line (the current row when none are selected), and ⌘C copies them
//! tab-separated for a spreadsheet (a single cell when none are). Esc clears
//! the selected rows once the cell viewer is closed.
//!
//! A table's grid is editable when a primary key identifies its rows: Enter
//! or a double-click opens an editor in the selected cell, Enter or Tab keeps
//! the new value as a pending edit (Tab moves right, the arrow keys up and
//! down), and Esc reverts. Pending cells are tinted amber with a corner mark,
//! and their rows get a dot in the gutter. Nothing reaches the server until a
//! commit. Delete (or Backspace) marks the selected rows, or the current one,
//! for deletion: struck through on red until a commit, and Delete again on
//! them takes the mark off; an added row is simply removed. ⌥⌫ sets the
//! selected cell (or that column of the selected rows) to NULL, and ⌥⇧⌫ to
//! the column's default, drawn as a muted NULL or DEFAULT until a commit. Query results,
//! views, and keyless tables stay read-only, and Enter
//! there says why in the footer; a double-click opens the cell viewer instead.
//!
//! Columns resize by dragging a header's right edge (double-click fits the
//! column to its values) or with ⌥⌘← / ⌥⌘→ (⌥⌘0 fits) on the selected cell's or
//! focused header's column. A resized width is kept by column name while the
//! grid lives, so sorting, filtering, paging, or running the query again keeps it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    actions, anchored, canvas, deferred, div, prelude::*, px, svg, uniform_list, App,
    ClipboardItem, Context, CursorStyle, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    ScrollHandle, ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window,
};

use super::edits::{self, Deletion, Edits, Entry};
use super::model::{self, Cell};
use crate::db::{Condition, ForeignKey, Operator, RowSet, Sort, SortDirection, TableChanges};
use crate::export;
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;
use crate::ui::components::{
    Button, Cancelled, FocusNext, FocusPrevious, IconButton, Submitted, TextField,
};
use crate::ui::tabs::TableRef;

actions!(
    data_grid,
    [
        MoveUp,
        MoveDown,
        MoveLeft,
        MoveRight,
        MoveToTop,
        MoveToBottom,
        CopyCell,
        NarrowColumn,
        WidenColumn,
        FitColumn,
        ToggleCellViewer,
        CloseCellViewer,
        ToggleRowSelection,
        CopyRowsAsCsv,
        EditCell,
        DeleteRows,
        SetNull,
        SetDefault
    ]
);

const CONTEXT: &str = "DataGrid";

const ROW_HEIGHT: f32 = 28.0;
const MONO: &str = "Menlo";
const SORT_INDICATOR_WIDTH: f32 = 14.0;
/// The grab area at a header's right edge.
const RESIZE_HANDLE_WIDTH: f32 = 6.0;

/// A column edge being dragged.
struct ColumnResize {
    column: usize,
    start_x: Pixels,
    start_width: f32,
}

pub(super) struct SortColumn(pub String);

/// A resize finished (a drag released, a key step, a fit): every width the
/// person chose, by column name, for saving.
pub struct ColumnsResized(pub HashMap<String, f32>);

/// A foreign-key cell's → was clicked: open the row `value` refers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowKey {
    pub key: ForeignKey,
    pub value: String,
}

impl FollowKey {
    /// The referenced table.
    pub fn table(&self) -> TableRef {
        TableRef::new(&self.key.schema, &self.key.table)
    }

    /// The filter that shows the referenced row: `target = value`.
    pub fn condition(&self) -> Condition {
        Condition {
            column: self.key.target.clone(),
            operator: Operator::Equals,
            value: self.value.clone(),
        }
    }
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", MoveUp, Some(CONTEXT)),
        KeyBinding::new("down", MoveDown, Some(CONTEXT)),
        KeyBinding::new("left", MoveLeft, Some(CONTEXT)),
        KeyBinding::new("right", MoveRight, Some(CONTEXT)),
        KeyBinding::new("secondary-up", MoveToTop, Some(CONTEXT)),
        KeyBinding::new("secondary-down", MoveToBottom, Some(CONTEXT)),
        KeyBinding::new("secondary-c", CopyCell, Some(CONTEXT)),
        KeyBinding::new("alt-secondary-left", NarrowColumn, Some(CONTEXT)),
        KeyBinding::new("alt-secondary-right", WidenColumn, Some(CONTEXT)),
        KeyBinding::new("alt-secondary-0", FitColumn, Some(CONTEXT)),
        KeyBinding::new("secondary-y", ToggleCellViewer, Some(CONTEXT)),
        KeyBinding::new("escape", CloseCellViewer, Some(CONTEXT)),
        KeyBinding::new("space", ToggleRowSelection, Some(CONTEXT)),
        KeyBinding::new("secondary-shift-c", CopyRowsAsCsv, Some(CONTEXT)),
        KeyBinding::new("enter", EditCell, Some(CONTEXT)),
        KeyBinding::new("backspace", DeleteRows, Some(CONTEXT)),
        KeyBinding::new("delete", DeleteRows, Some(CONTEXT)),
        KeyBinding::new("alt-backspace", SetNull, Some(CONTEXT)),
        KeyBinding::new("alt-shift-backspace", SetDefault, Some(CONTEXT)),
    ]);
}

/// One row as the inspector lists it.
pub struct RowDetails {
    pub row: usize,
    pub selected_column: usize,
    /// How many rows the fields describe: 1, or the rows selected with
    /// Space or ⌘-click when there are two or more.
    pub rows: usize,
    /// Those rows, in order.
    pub indices: Vec<usize>,
    /// Whether the fields can be edited: a table's rows with a primary key.
    pub editable: bool,
    pub fields: Vec<Field>,
}

pub struct Field {
    pub name: String,
    pub type_name: String,
    pub primary_key: bool,
    /// `None` is SQL NULL. With several rows, the value they share.
    pub value: Option<String>,
    /// How many different values the rows hold here (NULL counts as one);
    /// 1 when they agree, and always 1 for a single row.
    pub distinct: usize,
    /// Whether any of the rows has a pending edit here.
    pub pending: bool,
}

/// Rows plus what is computed once from them.
struct Grid {
    set: RowSet,
    widths: Vec<f32>,
    gutter: f32,
    /// The number the first row shows, and whether numbers show at all;
    /// the gutter's width follows both.
    first_row: usize,
    numbers: bool,
}

impl Grid {
    /// `resized` holds widths the person chose, by column name.
    fn new(set: RowSet, sortable: bool, resized: &HashMap<String, f32>) -> Self {
        let widths = set
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                if let Some(&width) = resized.get(&column.name) {
                    return width;
                }
                let width = model::column_width(
                    &column.name,
                    &column.type_name,
                    set.rows.iter().map(|row| row[index].as_deref()),
                );
                if sortable {
                    (width + SORT_INDICATOR_WIDTH).min(model::MAX_COLUMN_WIDTH)
                } else {
                    width
                }
            })
            .collect();
        let mut grid = Self {
            set,
            widths,
            gutter: 0.0,
            first_row: 1,
            numbers: true,
        };
        grid.fit_gutter();
        grid
    }

    fn fit_gutter(&mut self) {
        self.gutter = if self.numbers {
            model::gutter_width(self.first_row + self.set.rows.len().saturating_sub(1))
        } else {
            model::MARK_GUTTER
        };
    }

    fn width(&self) -> f32 {
        self.gutter + self.widths.iter().sum::<f32>()
    }

    /// Column `index` sized to its header and sampled values.
    fn fitted(&self, index: usize, sortable: bool) -> f32 {
        let column = &self.set.columns[index];
        let width = model::fitted_width(
            &column.name,
            &column.type_name,
            self.set.rows.iter().map(|row| row[index].as_deref()),
        );
        if sortable {
            model::resized_width(width + SORT_INDICATOR_WIDTH)
        } else {
            width
        }
    }

    /// Rows and columns, with `added` rows after the ones read.
    fn shape(&self, added: usize) -> (usize, usize) {
        (self.set.rows.len() + added, self.set.columns.len())
    }
}

/// The editor open in one cell.
struct CellEditor {
    cell: Cell,
    field: Entity<TextField>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Default)]
struct TableHeader {
    sort: Option<Sort>,
    columns: Vec<(FocusHandle, Subscription)>,
    reveal_after_update: bool,
}

pub struct ResultGrid {
    grid: Option<Grid>,
    /// The number the first row shows (1, or a later page's first).
    first_row: usize,
    table_header: Option<TableHeader>,
    selected: Option<Cell>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// The sideways scroll of the header and rows together.
    sideways: ScrollHandle,
    /// Shown under the header when there are no rows.
    empty_text: SharedString,
    /// Widths the person chose, by column name.
    resized: HashMap<String, f32>,
    column_resize: Option<ColumnResize>,
    /// The cell viewer shows the selected cell's value.
    viewer_open: bool,
    /// Rows selected with Space or ⌘-click, for copying; in row order.
    marked: BTreeSet<usize>,
    /// Pending edits, or why these rows can't be edited.
    edits: Result<Edits, SharedString>,
    pub(super) committing: bool,
    editor: Option<CellEditor>,
    /// Shown in the footer until the selection moves: why Enter did nothing.
    notice: Option<SharedString>,
    /// One-column foreign keys, by column name: their cells get a →.
    links: HashMap<String, ForeignKey>,
    /// Text searched for in the results; matching cells are tinted.
    highlight: Option<String>,
    matched: Rc<HashSet<Cell>>,
}

impl EventEmitter<SortColumn> for ResultGrid {}
impl EventEmitter<ColumnsResized> for ResultGrid {}
impl EventEmitter<FollowKey> for ResultGrid {}

impl ResultGrid {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            grid: None,
            first_row: 1,
            table_header: None,
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            sideways: ScrollHandle::new(),
            empty_text: "No rows.".into(),
            resized: HashMap::new(),
            column_resize: None,
            viewer_open: false,
            highlight: None,
            matched: Rc::default(),
            marked: BTreeSet::new(),
            edits: Err(edits::QUERY_RESULTS.into()),
            committing: false,
            editor: None,
            notice: None,
            links: HashMap::new(),
        }
    }

    /// Shows `set`, with the selection cleared and the list at the top.
    /// The table's one-column foreign keys; their cells get a → that
    /// opens the row they refer to.
    pub fn set_foreign_keys(&mut self, keys: Vec<ForeignKey>, cx: &mut Context<Self>) {
        self.links = keys
            .into_iter()
            .map(|key| (key.column.clone(), key))
            .collect();
        cx.notify();
    }

    /// The number the first row shows: a later page goes on counting.
    pub fn set_first_row(&mut self, first: usize, cx: &mut Context<Self>) {
        self.first_row = first.max(1);
        if let Some(grid) = &mut self.grid {
            grid.first_row = self.first_row;
            grid.fit_gutter();
        }
        cx.notify();
    }

    pub fn set_rows(&mut self, set: RowSet, cx: &mut Context<Self>) {
        let mut grid = Grid::new(set, self.table_header.is_some(), &self.resized);
        grid.first_row = self.first_row;
        grid.numbers = crate::settings::current(cx).row_numbers;
        grid.fit_gutter();
        self.grid = Some(grid);
        self.match_highlight();
        self.column_resize = None;
        self.selected = None;
        self.viewer_open = false;
        self.marked.clear();
        self.editor = None;
        self.notice = None;
        if let Ok(edits) = &mut self.edits {
            edits.clear();
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub(super) fn set_table_rows(
        &mut self,
        set: RowSet,
        sort: Option<Sort>,
        cx: &mut Context<Self>,
    ) {
        let header = self.table_header.get_or_insert_with(TableHeader::default);
        header.sort = sort;
        header.reveal_after_update = true;
        self.set_rows(set, cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.grid = None;
        self.selected = None;
        self.viewer_open = false;
        self.marked.clear();
        self.editor = None;
        if let Ok(edits) = &mut self.edits {
            edits.clear();
        }
        cx.notify();
    }

    pub fn has_rows(&self) -> bool {
        self.grid.is_some()
    }

    pub fn set_empty_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.empty_text = text.into();
        cx.notify();
    }

    /// The selected cell's column, if a cell is selected.
    pub fn selected_column(&self) -> Option<usize> {
        self.selected.map(|cell| cell.column)
    }

    /// The footer's count: rows, the limit, and the selection.
    pub fn summary(&self) -> Option<String> {
        self.page_summary(false)
    }

    pub(super) fn page_summary(&self, pageable: bool) -> Option<String> {
        let grid = self.grid.as_ref()?;
        let mut summary = model::summary(
            grid.set.rows.len() + self.added_rows(),
            grid.set.truncated && !pageable,
            self.selected,
            self.marked.len(),
        );
        // A table tab without a usable key already says so after the summary.
        let said_already = !pageable
            && self
                .notice
                .as_ref()
                .is_some_and(|notice| notice.as_ref() == edits::NO_KEY);
        if let Some(notice) = self.notice.as_ref().filter(|_| !said_already) {
            summary.push_str(&format!(" · {notice}"));
        }
        Some(summary)
    }

    /// Lets the person edit these rows of `table`, or, with `None`, keeps
    /// them read-only because no primary key identifies them. Call after the
    /// rows are set; it starts with no pending edits.
    pub(super) fn set_editable(&mut self, table: Option<TableRef>, cx: &mut Context<Self>) {
        let Some(grid) = &self.grid else {
            return;
        };
        self.edits = match table {
            Some(table) => Edits::new(table, &grid.set),
            None => Err(edits::NO_KEY),
        }
        .map_err(SharedString::from);
        cx.notify();
    }

    /// What a commit writes: an update per edited row, an insert per added
    /// one; `None` when nothing is pending.
    pub(super) fn pending_changes(&self) -> Option<(TableRef, TableChanges)> {
        let (Some(grid), Ok(edits)) = (&self.grid, &self.edits) else {
            return None;
        };
        (!edits.is_empty()).then(|| (edits.table().clone(), edits.changes(&grid.set.columns)))
    }

    /// Delete: marks the selected rows (or the current one) for deletion,
    /// or takes the mark off when they all have it.
    pub(super) fn delete_rows(&mut self, cx: &mut Context<Self>) {
        if self.committing {
            return;
        }
        let Some(grid) = &self.grid else {
            return;
        };
        let rows: Vec<usize> = if self.marked.is_empty() {
            self.selected.map(|cell| cell.row).into_iter().collect()
        } else {
            self.marked.iter().copied().collect()
        };
        let edits = match &mut self.edits {
            Ok(edits) => edits,
            Err(reason) => {
                self.notice = Some(reason.clone());
                cx.notify();
                return;
            }
        };
        if edits.delete_rows(&grid.set, &rows) == Deletion::Nothing {
            return;
        }
        // Added rows may be gone, and later ones moved up: keep the
        // selection on a row that is still there.
        let total = grid.set.rows.len() + edits.added_rows();
        let read = grid.set.rows.len();
        self.marked.retain(|&row| row < read);
        if let Some(cell) = self.selected.filter(|cell| cell.row >= total) {
            self.selected = total.checked_sub(1).map(|row| Cell { row, ..cell });
        }
        cx.notify();
    }

    /// ⌥⌫ and ⌥⇧⌫: sets the selected cell to NULL or to its column's
    /// default, as a pending edit; with rows selected, that column of each.
    /// Rows to delete are skipped.
    pub fn set_null(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_entry(Entry::Null, window, cx);
    }

    pub fn set_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_entry(Entry::Default, window, cx);
    }

    fn set_entry(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if self.committing {
            return;
        }
        self.leave_editor(window, cx);
        let (Some(grid), Some(selected)) = (&self.grid, self.selected) else {
            return;
        };
        let edits = match &mut self.edits {
            Ok(edits) => edits,
            Err(reason) => {
                self.notice = Some(reason.clone());
                cx.notify();
                return;
            }
        };
        let rows: Vec<usize> = if self.marked.is_empty() {
            vec![selected.row]
        } else {
            self.marked.iter().copied().collect()
        };
        let rows: Vec<usize> = rows
            .into_iter()
            .filter(|&row| !edits.is_deleted(row))
            .collect();
        if rows.is_empty() {
            self.notice = Some("This row will be deleted: press Delete to keep it".into());
            cx.notify();
            return;
        }
        for row in rows {
            let cell = Cell {
                row,
                column: selected.column,
            };
            edits.set(&grid.set, cell, entry.clone());
        }
        cx.notify();
    }

    /// Whether a cell's editor is open.
    #[cfg(test)]
    pub(super) fn is_editing(&self) -> bool {
        self.editor.is_some()
    }

    /// How many rows were added and not committed yet.
    fn added_rows(&self) -> usize {
        self.edits.as_ref().map_or(0, Edits::added_rows)
    }

    /// ⌘I: adds an empty row after the others and edits its first column
    /// that isn't part of the key (a key usually fills itself in).
    pub(super) fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_editor(window, cx);
        let Some(grid) = &self.grid else {
            return;
        };
        let column = grid
            .set
            .columns
            .iter()
            .position(|column| !column.primary_key)
            .unwrap_or(0);
        let row = match &mut self.edits {
            Ok(edits) => edits.add_row(),
            Err(reason) => {
                self.notice = Some(reason.clone());
                cx.notify();
                return;
            }
        };
        self.scroll.scroll_to_item(row, ScrollStrategy::Bottom);
        Self::reveal_column(grid, &self.sideways, column);
        let cell = Cell { row, column };
        self.select(cell, cx);
        self.start_editing(cell, window, cx);
    }

    pub(super) fn finish_commit(&mut self, success: bool, cx: &mut Context<Self>) {
        self.committing = false;
        if success {
            self.discard_edits(cx);
            // The displayed keys may now be stale, even if the reload fails.
            self.edits = Err("Reload the table before editing again".into());
        }
        cx.notify();
    }

    /// Drops every pending edit and closes the editor.
    pub(crate) fn discard_edits(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        // Whatever it said about pending edits no longer holds.
        self.notice = None;
        if let Ok(edits) = &mut self.edits {
            edits.clear();
        }
        // Added rows are gone, and so is a selection on one.
        if let Some(grid) = &self.grid {
            let read = grid.set.rows.len();
            if self.selected.is_some_and(|cell| cell.row >= read) {
                self.selected = None;
                self.viewer_open = false;
            }
            self.marked.retain(|&row| row < read);
        }
        cx.notify();
    }

    /// Says `text` in the footer until the selection moves.
    pub(super) fn set_notice(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice = Some(text.into());
        cx.notify();
    }

    /// Keeps what the open editor holds, if one is open, so a commit sees it.
    pub(super) fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_editor(window, cx);
    }

    /// How many cells have pending edits; `None` when the rows are read-only.
    pub fn pending_count(&self) -> Option<usize> {
        self.edits.as_ref().ok().map(Edits::len)
    }

    /// What `cell` shows: its pending edit, else the value read.
    fn entry(&self, grid: &Grid, cell: Cell) -> Entry {
        let edits = self.edits.as_ref().ok();
        if let Some(added) = edits.and_then(|edits| edits.added_value(cell)) {
            return added.clone();
        }
        match edits.and_then(|edits| edits.get(cell)) {
            Some(edit) => edit.new.clone(),
            None => Entry::from_value(grid.set.rows[cell.row][cell.column].clone()),
        }
    }

    /// The text `cell` shows; `None` for NULL and DEFAULT.
    fn value(&self, grid: &Grid, cell: Cell) -> Option<String> {
        self.entry(grid, cell).text().map(str::to_string)
    }

    /// Opens the editor in `cell`, or says in the footer why it can't.
    fn start_editing(&mut self, cell: Cell, window: &mut Window, cx: &mut Context<Self>) {
        if self.committing {
            return;
        }
        let Some(grid) = &self.grid else {
            return;
        };
        match &self.edits {
            Err(reason) => {
                self.notice = Some(reason.clone());
                cx.notify();
                return;
            }
            Ok(edits) if edits.is_deleted(cell.row) => {
                self.notice = Some("This row will be deleted: press Delete to keep it".into());
                cx.notify();
                return;
            }
            Ok(_) => {}
        }
        let text = self.value(grid, cell).unwrap_or_default();
        self.viewer_open = false;
        // The whole value starts selected: typing replaces it, ← or → keep it.
        let field = cx.new(|cx| {
            let mut field = TextField::new("", cx).with_text(text).inline();
            field.select_all_text(cx);
            field
        });
        let focus = field.read(cx).focus_handle(cx);
        let _subscriptions = vec![
            cx.subscribe_in(&field, window, |view, _, _: &Submitted, window, cx| {
                view.finish_editing(true, window, cx);
            }),
            cx.subscribe_in(&field, window, |view, _, _: &Cancelled, window, cx| {
                view.finish_editing(false, window, cx);
            }),
            // Clicking elsewhere keeps what was typed, as a spreadsheet does.
            cx.on_blur(&focus, window, |view, _, cx| view.keep_edit(cx)),
        ];
        window.focus(&focus);
        self.editor = Some(CellEditor {
            cell,
            field,
            _subscriptions,
        });
        cx.notify();
    }

    /// Closes the editor, keeping its value as a pending edit or not, and
    /// gives the grid its focus back.
    fn finish_editing(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        if keep {
            self.keep_edit(cx);
        } else if self.editor.take().is_some() {
            cx.notify();
        }
        window.focus(&self.focus);
    }

    /// Closes the editor and keeps its value as a pending edit.
    pub(crate) fn keep_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        let text = editor.field.read(cx).text().to_string();
        self.keep_text(editor.cell, text);
        cx.notify();
    }

    /// Keeps `text`, as typed into an editor, as `cell`'s pending edit.
    fn keep_text(&mut self, cell: Cell, text: String) {
        if self.committing {
            return;
        }
        let Some(grid) = &self.grid else {
            return;
        };
        if cell.row >= grid.set.rows.len() + self.added_rows()
            || cell.column >= grid.set.columns.len()
        {
            return;
        }
        // An untouched NULL or DEFAULT stays as it is: the editor shows it as
        // empty, and an empty string is a different value.
        let shown = self.entry(grid, cell);
        if text.is_empty() && shown.text().is_none() {
            return;
        }
        if let Ok(edits) = &mut self.edits {
            // Emptied, a new row's cell goes back to the column's default.
            let entry = if text.is_empty() && edits.is_added(cell.row) {
                Entry::Default
            } else {
                Entry::Text(text)
            };
            edits.set(&grid.set, cell, entry);
        }
    }

    /// Whether the inspector may edit `rows`; if not, the footer says why.
    pub fn may_edit_rows(&mut self, rows: &[usize], cx: &mut Context<Self>) -> bool {
        if self.committing {
            return false;
        }
        let reason: SharedString = match &self.edits {
            Err(reason) => reason.clone(),
            Ok(edits) if rows.iter().all(|&row| edits.is_deleted(row)) => {
                "This row will be deleted: press Delete to keep it".into()
            }
            Ok(_) => return true,
        };
        self.notice = Some(reason);
        cx.notify();
        false
    }

    /// The inspector's edit: `text` in `column` of each of `rows` (rows to
    /// delete are skipped), as pending edits, the same ones the grid's editor
    /// makes.
    pub fn set_text_at(
        &mut self,
        rows: &[usize],
        column: usize,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        for &row in rows {
            self.keep_text(Cell { row, column }, text.to_string());
        }
        cx.notify();
    }

    /// Keeps an open editor's value before the selection moves.
    fn leave_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() {
            self.finish_editing(true, window, cx);
        }
    }

    /// The selected row, field by field, for the inspector.
    pub fn details(&self) -> Option<RowDetails> {
        let (Some(grid), Some(cell)) = (&self.grid, self.selected) else {
            return None;
        };
        // Two or more selected rows are described together; otherwise the
        // current row is.
        let rows: Vec<usize> = if self.marked.len() >= 2 {
            self.marked.iter().copied().collect()
        } else {
            vec![cell.row]
        };
        Some(RowDetails {
            row: cell.row,
            selected_column: cell.column,
            rows: rows.len(),
            editable: !self.committing && self.edits.is_ok(),
            indices: rows.clone(),
            fields: grid
                .set
                .columns
                .iter()
                .enumerate()
                .map(|(index, column)| {
                    let values: Vec<Option<String>> = rows
                        .iter()
                        .map(|&row| self.value(grid, Cell { row, column: index }))
                        .collect();
                    Field {
                        name: column.name.clone(),
                        type_name: column.type_name.clone(),
                        primary_key: column.primary_key,
                        value: values[0].clone(),
                        distinct: model::distinct_values(values.iter().map(Option::as_deref)),
                        pending: self.edits.as_ref().is_ok_and(|edits| {
                            rows.iter()
                                .any(|&row| edits.get(Cell { row, column: index }).is_some())
                        }),
                    }
                })
                .collect(),
        })
    }

    /// Each column's name and type, in grid order, for Jump to Column.
    pub fn column_names(&self) -> Vec<(String, String)> {
        self.grid.as_ref().map_or_else(Vec::new, |grid| {
            grid.set
                .columns
                .iter()
                .map(|column| (column.name.clone(), column.type_name.clone()))
                .collect()
        })
    }

    /// ⌘L's choice: selects `column` in the selected row (the first row when
    /// none is selected) and scrolls sideways just enough to show it whole.
    pub fn jump_to_column(&mut self, column: usize, cx: &mut Context<Self>) {
        let Some(grid) = &self.grid else {
            return;
        };
        if column >= grid.widths.len() {
            return;
        }
        Self::reveal_column(grid, &self.sideways, column);
        let rows = grid.shape(self.added_rows()).0;
        let row = self.selected.map_or(0, |cell| cell.row);
        if rows > 0 {
            if self.selected.is_none() {
                self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            self.select(Cell { row, column }, cx);
        } else {
            cx.notify();
        }
    }

    /// Tints the cells that contain `query`, ignoring case; `None` stops.
    pub fn set_highlight(&mut self, query: Option<String>, cx: &mut Context<Self>) {
        self.highlight = query.filter(|query| !query.trim().is_empty());
        self.match_highlight();
        cx.notify();
    }

    fn match_highlight(&mut self) {
        let matched = match (&self.grid, &self.highlight) {
            (Some(grid), Some(query)) => model::find_matches(&grid.set.rows, query)
                .into_iter()
                .collect(),
            _ => HashSet::new(),
        };
        self.matched = Rc::new(matched);
    }

    /// Selects `cell` and scrolls it into view, both ways.
    pub fn select_and_reveal(&mut self, row: usize, column: usize, cx: &mut Context<Self>) {
        let Some(grid) = &self.grid else {
            return;
        };
        self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        Self::reveal_column(grid, &self.sideways, column);
        self.select(Cell { row, column }, cx);
    }

    /// The selected cell, as (row, column) on this page.
    pub fn selected_cell(&self) -> Option<(usize, usize)> {
        self.selected.map(|cell| (cell.row, cell.column))
    }

    /// Moves the selection to `column` in the selected row.
    pub fn select_column(&mut self, column: usize, cx: &mut Context<Self>) {
        if let Some(cell) = self.selected {
            self.select(Cell { column, ..cell }, cx);
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    fn select(&mut self, cell: Cell, cx: &mut Context<Self>) {
        self.selected = Some(cell);
        self.notice = None;
        cx.notify();
    }

    fn step(&mut self, rows: isize, columns: isize, cx: &mut Context<Self>) {
        let Some(grid) = &self.grid else {
            return;
        };
        let shape = grid.shape(self.added_rows());
        let Some(cell) = model::step(self.selected, rows, columns, shape) else {
            return;
        };
        // Bottom when moving down, so the list scrolls a row at a time instead
        // of jumping the selected row to the top.
        let strategy = if rows > 0 {
            ScrollStrategy::Bottom
        } else {
            ScrollStrategy::Top
        };
        self.scroll.scroll_to_item(cell.row, strategy);
        // And sideways, so ← → never leave the selected cell off screen.
        Self::reveal_column(grid, &self.sideways, cell.column);
        self.select(cell, cx);
    }

    /// The rows on screen, for exporting a query's results.
    pub fn rows(&self) -> Option<&RowSet> {
        self.grid.as_ref().map(|grid| &grid.set)
    }

    /// ⌘Y: opens the viewer on the selected cell, or closes it. With no cell
    /// selected there is nothing to show.
    pub fn toggle_viewer(&mut self, cx: &mut Context<Self>) {
        self.viewer_open = !self.viewer_open && self.selected.is_some();
        cx.notify();
    }

    pub fn viewer_open(&self) -> bool {
        self.viewer_open
    }

    pub fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    fn close_viewer(&mut self, cx: &mut Context<Self>) -> bool {
        std::mem::take(&mut self.viewer_open)
            .then(|| cx.notify())
            .is_some()
    }

    /// The popover under the viewed cell.
    fn viewer(&self, grid: &Grid, cell: Cell, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::default();
        let column = &grid.set.columns[cell.column];
        let value = self.value(grid, cell);

        let (detail, body) = match &value {
            Some(text) => {
                let shown = model::viewer_text(text, &column.type_name);
                let mut detail = model::viewer_detail(text);
                if shown.json {
                    detail = format!("JSON · {detail}");
                }
                let body = div()
                    .font_family(MONO)
                    .text_size(px(12.0))
                    .text_color(theme.text)
                    .child(shown.text)
                    .when(shown.truncated, |body| {
                        body.child(
                            div()
                                .pt_2()
                                .font_family(".SystemUIFont")
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(format!(
                                    "Showing the first {} characters. Copy takes the whole value.",
                                    model::thousands(model::VIEWER_MAX_CHARS)
                                )),
                        )
                    });
                (detail, body)
            }
            None => (
                "NULL".to_string(),
                div()
                    .italic()
                    .text_size(px(12.0))
                    .text_color(theme.text_subtle)
                    .child("NULL — no value. Copy is off: no text means NULL everywhere."),
            ),
        };

        let header = div()
            .flex_shrink_0()
            .h(px(36.0))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(MONO)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(column.name.clone()),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .flex_1()
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(theme.text_subtle)
                    .child(format!("{} · {detail}", column.type_name)),
            )
            .child(
                Button::new("viewer-copy", "Copy")
                    .disabled(value.is_none())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(text) = &value {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        }
                    })),
            )
            .child(
                IconButton::new("viewer-close", IconKind::XMark, "Close")
                    .shortcut("Esc")
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.close_viewer(cx);
                    })),
            );

        let panel = div()
            .id("cell-viewer")
            .w(px(480.0))
            .flex()
            .flex_col()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(8.0))
            .shadow_lg()
            .overflow_hidden()
            .cursor_default()
            // The popover is its own surface: presses and scrolling here
            // don't select cells or scroll the grid underneath.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(header)
            .child(
                div()
                    .id("cell-viewer-body")
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .p_3()
                    .child(body),
            );

        div()
            .absolute()
            .top(px(ROW_HEIGHT))
            .left_0()
            .child(
                deferred(anchored().snap_to_window_with_margin(px(8.0)).child(panel))
                    .with_priority(1),
            )
            .into_any_element()
    }

    /// Column `index`'s width, or `None` past the last column.
    pub fn column_width(&self, index: usize) -> Option<f32> {
        self.grid.as_ref()?.widths.get(index).copied()
    }

    /// Sets column `index` to `width` (clamped) and remembers it by name.
    pub fn resize_column(&mut self, index: usize, width: f32, cx: &mut Context<Self>) {
        let Some(grid) = &mut self.grid else {
            return;
        };
        let (Some(current), Some(column)) =
            (grid.widths.get_mut(index), grid.set.columns.get(index))
        else {
            return;
        };
        let width = model::resized_width(width);
        if *current != width {
            *current = width;
            self.resized.insert(column.name.clone(), width);
            cx.notify();
        }
    }

    /// Widths chosen before, by column name, applied when rows arrive.
    pub fn set_resized_widths(&mut self, widths: HashMap<String, f32>, cx: &mut Context<Self>) {
        self.resized = widths
            .into_iter()
            .map(|(name, width)| (name, model::resized_width(width)))
            .collect();
        if let Some(grid) = &mut self.grid {
            for (column, width) in grid.set.columns.iter().zip(&mut grid.widths) {
                if let Some(&resized) = self.resized.get(&column.name) {
                    *width = resized;
                }
            }
            cx.notify();
        }
    }

    fn finish_resize(&mut self, cx: &mut Context<Self>) {
        cx.emit(ColumnsResized(self.resized.clone()));
    }

    /// Sizes column `index` to its header and sampled values.
    pub fn fit_column(&mut self, index: usize, cx: &mut Context<Self>) {
        let sortable = self.table_header.is_some();
        if let Some(width) = self
            .grid
            .as_ref()
            .filter(|grid| index < grid.widths.len())
            .map(|grid| grid.fitted(index, sortable))
        {
            self.resize_column(index, width, cx);
            self.finish_resize(cx);
        }
    }

    /// The column the keyboard resizes: a focused header's, else the selected cell's.
    fn keyboard_column(&self, window: &Window) -> Option<usize> {
        self.table_header
            .as_ref()
            .and_then(|header| {
                header
                    .columns
                    .iter()
                    .position(|(focus, _)| focus.is_focused(window))
            })
            .or(self.selected.map(|cell| cell.column))
    }

    fn step_column(&mut self, delta: f32, window: &Window, cx: &mut Context<Self>) {
        if let Some(index) = self.keyboard_column(window) {
            if let Some(width) = self.column_width(index) {
                self.resize_column(index, width + delta, cx);
                self.finish_resize(cx);
            }
        }
    }

    // Movement and release are captured window-wide while dragging, so the
    // drag keeps going when the pointer leaves the narrow handle.
    fn column_resize_capture(cx: &mut Context<Self>) -> impl IntoElement {
        let moved = cx.listener(|view, event: &MouseMoveEvent, _, cx| {
            let Some(resize) = &view.column_resize else {
                return;
            };
            if !event.dragging() {
                view.column_resize = None;
                cx.notify();
                return;
            }
            let (column, width) = (
                resize.column,
                resize.start_width + f32::from(event.position.x - resize.start_x),
            );
            view.resize_column(column, width, cx);
            cx.stop_propagation();
        });
        let released = cx.listener(|view, event: &MouseUpEvent, _, cx| {
            if event.button != MouseButton::Left {
                return;
            }
            if let Some(resize) = view.column_resize.take() {
                if view.column_width(resize.column) != Some(resize.start_width) {
                    view.finish_resize(cx);
                }
                cx.notify();
                cx.stop_propagation();
            }
        });
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |event, phase, window, cx| {
                    if phase.capture() {
                        moved(event, window, cx);
                    }
                });
                window.on_mouse_event(move |event, phase, window, cx| {
                    if phase.capture() {
                        released(event, window, cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Space: selects the current row, or unselects it.
    fn toggle_row(&mut self, row: usize, cx: &mut Context<Self>) {
        if !self.marked.remove(&row) {
            self.marked.insert(row);
        }
        cx.notify();
    }

    /// The selected rows, in order; Esc clears them. False when none were.
    fn clear_marked(&mut self, cx: &mut Context<Self>) -> bool {
        if self.marked.is_empty() {
            return false;
        }
        self.marked.clear();
        cx.notify();
        true
    }

    /// The selected rows as text: CSV with a header for ⌘⇧C (the current row
    /// when none are selected), tab-separated without one for ⌘C.
    fn rows_text(&self, delimiter: export::Delimiter, header: bool) -> Option<String> {
        let grid = self.grid.as_ref()?;
        let rows: Vec<usize> = if self.marked.is_empty() {
            vec![self.selected?.row]
        } else {
            self.marked.iter().copied().collect()
        };
        let columns: Vec<&str> = grid.set.columns.iter().map(|c| c.name.as_str()).collect();
        let values: Vec<Vec<Option<String>>> = rows
            .iter()
            .map(|&row| {
                (0..columns.len())
                    .map(|column| self.value(grid, Cell { row, column }))
                    .collect()
            })
            .collect();
        Some(model::delimited(
            &columns,
            values.iter().map(Vec::as_slice),
            delimiter,
            header,
        ))
    }

    /// ⌘⇧C: the selected rows (or the current one) as CSV on the clipboard.
    pub fn copy_rows_as_csv(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.rows_text(export::Delimiter::Comma, true) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if !self.marked.is_empty() {
            if let Some(text) = self.rows_text(export::Delimiter::Tab, false) {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            return;
        }
        let (Some(grid), Some(cell)) = (&self.grid, self.selected) else {
            return;
        };
        // NULL copies as nothing: there is no text that means NULL everywhere.
        let value = self.value(grid, cell).unwrap_or_default();
        cx.write_to_clipboard(ClipboardItem::new_string(value));
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement> {
        let theme = Theme::default();
        let display = crate::settings::current(cx);
        let Some(grid) = &self.grid else {
            return Vec::new();
        };
        let first_row = grid.first_row;
        let selected = self.selected;
        let matched = self.matched.clone();
        let mut match_bg = theme.cell_match;
        match_bg.a = 0.2;
        // Like Quick Look, the viewer shows while the grid has focus. It is
        // deferred, so it would otherwise paint over the palette and sheets,
        // which take focus when they open; it comes back when they close.
        let viewer_open = self.viewer_open && self.focus.contains_focused(window, cx);
        // Built once, for the one selected cell, if it is in this range.
        let mut viewer = match (viewer_open, selected) {
            (true, Some(cell)) if range.contains(&cell.row) => Some(self.viewer(grid, cell, cx)),
            _ => None,
        };

        let edits = self.edits.as_ref().ok();
        let mut editor = self
            .editor
            .as_ref()
            .filter(|editor| range.contains(&editor.cell.row))
            .map(|editor| (editor.cell, editor.field.clone()));

        range
            .map(|row_index| {
                let row_selected = selected.is_some_and(|cell| cell.row == row_index);
                let row_marked = self.marked.contains(&row_index);
                let row_added = edits.is_some_and(|edits| edits.is_added(row_index));
                let row_deleted = edits.is_some_and(|edits| edits.is_deleted(row_index));
                let row_changed =
                    !row_added && edits.is_some_and(|edits| edits.row_changed(row_index));
                let added_values: Vec<Option<String>>;
                let values = if row_added {
                    added_values = (0..grid.set.columns.len())
                        .map(|column| {
                            self.value(
                                grid,
                                Cell {
                                    row: row_index,
                                    column,
                                },
                            )
                        })
                        .collect();
                    &added_values
                } else {
                    &grid.set.rows[row_index]
                };

                let gutter = div()
                    .w(px(grid.gutter))
                    .h_full()
                    .flex_shrink_0()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_end()
                    .pr(px(8.0))
                    .text_size(px(11.0))
                    .text_color(theme.text_subtle)
                    .border_r_1()
                    .border_color(theme.border_subtle)
                    // An added row has no number yet: a green + instead.
                    .when(row_added, |gutter| {
                        gutter
                            .text_color(theme.env_local)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("+")
                    })
                    .when(!row_added && display.row_numbers, |gutter| {
                        gutter.child(model::thousands(first_row + row_index))
                    })
                    // A row to delete: a red dot before its number.
                    .when(row_deleted, |gutter| {
                        gutter.child(
                            div()
                                .absolute()
                                .left(px(6.0))
                                .top(px(ROW_HEIGHT / 2.0 - 3.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(theme.env_prod),
                        )
                    })
                    // A row with pending edits: an amber dot before its number.
                    .when(row_changed, |gutter| {
                        gutter.child(
                            div()
                                .absolute()
                                .left(px(6.0))
                                .top(px(ROW_HEIGHT / 2.0 - 3.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(theme.env_staging),
                        )
                    })
                    // design.md §8: the selected row's 2px accent bar.
                    .when(row_selected || row_marked, |gutter| {
                        gutter.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(2.0))
                                .bg(theme.accent),
                        )
                    });

                let cells = values.iter().enumerate().map(|(column_index, value)| {
                    let cell = Cell {
                        row: row_index,
                        column: column_index,
                    };
                    let is_selected = selected == Some(cell);
                    let pending = edits.and_then(|edits| edits.get(cell));
                    // A cell left to, or set to, the column's default.
                    let default = edits
                        .and_then(|edits| edits.added_value(cell))
                        .or(pending.map(|edit| &edit.new))
                        == Some(&Entry::Default);
                    let pending_value;
                    let value = match pending {
                        Some(edit) => {
                            pending_value = edit.new.text().map(str::to_string);
                            &pending_value
                        }
                        None => value,
                    };
                    let field = match &editor {
                        Some((at, _)) if *at == cell => editor.take().map(|(_, field)| field),
                        _ => None,
                    };
                    if let Some(field) = field {
                        return div()
                            .id(ElementId::Name(
                                format!("cell-{row_index}-{column_index}").into(),
                            ))
                            .w(px(grid.widths[column_index]))
                            .h_full()
                            .flex_shrink_0()
                            // Presses inside the editor place its caret; they
                            // don't reach the cell, which would take focus back.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            // Tab keeps the value and moves right, Shift-Tab left,
                            // instead of leaving the grid.
                            .capture_action(cx.listener(|view, _: &FocusNext, window, cx| {
                                cx.stop_propagation();
                                view.leave_editor(window, cx);
                                view.step(0, 1, cx);
                            }))
                            .capture_action(cx.listener(|view, _: &FocusPrevious, window, cx| {
                                cx.stop_propagation();
                                view.leave_editor(window, cx);
                                view.step(0, -1, cx);
                            }))
                            .child(field)
                            .into_any_element();
                    }

                    // A saved value in a foreign-key column can be followed;
                    // a pending one isn't in the database yet.
                    let link = match (value, pending) {
                        (Some(text), None) => grid
                            .set
                            .columns
                            .get(column_index)
                            .and_then(|column| self.links.get(&column.name))
                            .map(|key| FollowKey {
                                key: key.clone(),
                                value: text.clone(),
                            }),
                        _ => None,
                    };
                    let content = match value {
                        None if default => div()
                            .italic()
                            .text_color(if is_selected {
                                theme.accent_text
                            } else {
                                theme.text_subtle
                            })
                            .child("DEFAULT"),
                        Some(text) => div()
                            .truncate()
                            .text_color(if is_selected {
                                theme.accent_text
                            } else {
                                theme.text
                            })
                            .child(model::display_text(text)),
                        // design.md §8: NULL is italic and muted, never blank.
                        None => div()
                            .italic()
                            .text_color(if is_selected {
                                theme.accent_text
                            } else {
                                theme.text_subtle
                            })
                            .child("NULL"),
                    };

                    div()
                        .id(ElementId::Name(
                            format!("cell-{row_index}-{column_index}").into(),
                        ))
                        .w(px(grid.widths[column_index]))
                        .h_full()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .px(px(model::CELL_PADDING / 2.0))
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(theme.border_subtle)
                        .relative()
                        // design.md §8: a pending edit is amber with a 1px
                        // ring and a corner mark, so it reads without colour.
                        .when(pending.is_some(), |cell| {
                            cell.bg(theme.cell_dirty_bg)
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .border_1()
                                        .border_color(theme.env_staging),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(2.0))
                                        .right(px(2.0))
                                        .size(px(5.0))
                                        .bg(theme.env_staging),
                                )
                        })
                        .when(matched.contains(&cell), |element| element.bg(match_bg))
                        .when(is_selected, |cell| cell.bg(theme.accent))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                                window.focus(&view.focus);
                                view.select(cell, cx);
                                if event.modifiers.secondary() {
                                    view.toggle_row(cell.row, cx);
                                } else if event.click_count == 2 {
                                    // An editable grid edits; a read-only one
                                    // still shows the whole value.
                                    if view.edits.is_ok() {
                                        // Or the grid's own focus-on-click,
                                        // which runs after this, takes the
                                        // focus back from the editor.
                                        window.prevent_default();
                                        view.start_editing(cell, window, cx);
                                    } else {
                                        view.viewer_open = true;
                                    }
                                }
                            }),
                        )
                        .child(content.flex_1().min_w(px(0.0)))
                        .children(link.map(|follow| {
                            div()
                                .id(ElementId::Name(
                                    format!("follow-{row_index}-{column_index}").into(),
                                ))
                                .debug_selector(move || {
                                    format!("follow-{row_index}-{column_index}")
                                })
                                .flex_shrink_0()
                                .px(px(4.0))
                                .rounded(px(3.0))
                                .cursor_pointer()
                                .text_color(if is_selected {
                                    theme.accent_text
                                } else {
                                    theme.text_subtle
                                })
                                .hover(move |style| style.text_color(theme.accent))
                                .tooltip(move |_, cx| {
                                    crate::ui::components::Tooltip::view(
                                        "Open the Referenced Row".into(),
                                        None,
                                        cx,
                                    )
                                })
                                // The press is the arrow's, not the cell's: it
                                // neither selects nor starts an edit.
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(follow.clone());
                                }))
                                .child("→")
                        }))
                        .when(is_selected && viewer_open, |element| {
                            element.child(viewer.take().unwrap_or_else(|| div().into_any_element()))
                        })
                        .into_any_element()
                });

                div()
                    .id(row_index)
                    .h(px(ROW_HEIGHT))
                    .w(px(grid.width()))
                    .flex()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .font_family(SharedString::from(display.grid_font.clone()))
                    .text_size(px(display.grid_font_size.clamp(10, 16) as f32))
                    .when(display.striped_rows && row_index % 2 == 1, |row| {
                        row.bg(theme.row_stripe)
                    })
                    .when(row_added, |row| row.bg(theme.row_added_bg))
                    // design.md §8: a row to delete is struck through on red.
                    .when(row_deleted, |row| {
                        row.bg(theme.row_deleted_bg)
                            .line_through()
                            .text_color(theme.text_muted)
                    })
                    .when(row_selected || row_marked, |row| {
                        row.bg(theme.selection_muted)
                    })
                    // Hover would hide an added or deleted row's tint.
                    .when(
                        !row_selected && !row_marked && !row_added && !row_deleted,
                        |row| row.hover(move |style| style.bg(theme.surface_muted)),
                    )
                    .child(gutter)
                    .children(cells)
            })
            .collect()
    }

    /// Scrolls sideways just enough to show column `index` whole (its left
    /// edge, when it is wider than the view). The first column brings the
    /// row numbers back too. True when the offset changed.
    fn reveal_column(grid: &Grid, sideways: &ScrollHandle, index: usize) -> bool {
        let viewport = sideways.bounds().size.width;
        let mut offset = sideways.offset();
        let Some(target) = model::revealed_offset(
            -f32::from(offset.x),
            f32::from(viewport),
            grid.gutter,
            &grid.widths,
            index,
        ) else {
            return false;
        };
        offset.x = px(-target);
        sideways.set_offset(offset);
        true
    }

    fn header(&self, grid: &Grid, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let cells = grid.set.columns.iter().zip(&grid.widths).enumerate().map(
            |(index, (column, width))| {
                let width = *width;
                let dragging = self
                    .column_resize
                    .as_ref()
                    .is_some_and(|resize| resize.column == index);
                // The edge to drag. A press here starts a resize (a double
                // press fits the column) and never reaches the header's sort.
                let handle = div()
                    .id(("resize-column", index))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(RESIZE_HANDLE_WIDTH))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .hover(move |style| style.bg(theme.selection_muted))
                    .when(dragging, |handle| handle.bg(theme.accent))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            if event.click_count >= 2 {
                                view.column_resize = None;
                                view.fit_column(index, cx);
                            } else {
                                view.column_resize = Some(ColumnResize {
                                    column: index,
                                    start_x: event.position.x,
                                    start_width: width,
                                });
                                cx.notify();
                            }
                        }),
                    );
                let cell = div()
                    .w(px(width))
                    .h_full()
                    .flex_shrink_0()
                    .relative()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px(px(model::CELL_PADDING / 2.0))
                    .overflow_hidden()
                    .border_r_1()
                    .border_color(theme.border_subtle)
                    .when(column.primary_key, |cell| {
                        cell.child(
                            svg()
                                .path(IconKind::Key.path(IconTone::Muted))
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(theme.text_muted),
                        )
                    });
                let applied_sort = self.table_header.as_ref().and_then(|header| {
                    header
                        .sort
                        .as_ref()
                        .filter(|sort| sort.column == column.name)
                });
                let cell = cell
                    .when_some(applied_sort, |cell, sort| {
                        let arrow = match sort.direction {
                            SortDirection::Ascending => "↑",
                            SortDirection::Descending => "↓",
                        };
                        cell.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.accent)
                                .child(arrow),
                        )
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(column.name.clone()),
                    )
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.text_subtle)
                            .child(column.type_name.clone()),
                    );
                let cell = cell.child(handle);
                if let Some(header) = &self.table_header {
                    let name = column.name.clone();
                    cell.id(("table-column", index))
                        .track_focus(&header.columns[index].0)
                        .cursor_pointer()
                        .hover(move |style| style.bg(theme.hover))
                        .focus(move |style| {
                            style
                                .bg(theme.selection_muted)
                                .border_color(theme.focus_ring)
                        })
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(SortColumn(name.clone()))))
                        .into_any_element()
                } else {
                    cell.into_any_element()
                }
            },
        );

        div()
            .h(px(ROW_HEIGHT))
            .w(px(grid.width()))
            .flex_shrink_0()
            .flex()
            .bg(theme.surface_muted)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .w(px(grid.gutter))
                    .h_full()
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(theme.border_subtle),
            )
            .children(cells)
    }
}

impl Render for ResultGrid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        // Settings may have turned row numbers on or off since the rows came.
        let numbers = crate::settings::current(cx).row_numbers;
        if let Some(grid) = self.grid.as_mut().filter(|grid| grid.numbers != numbers) {
            grid.numbers = numbers;
            grid.fit_gutter();
        }

        let root = div()
            .size_full()
            .bg(theme.surface)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|view, _: &MoveUp, window, cx| {
                view.leave_editor(window, cx);
                view.step(-1, 0, cx)
            }))
            .on_action(cx.listener(|view, _: &MoveDown, window, cx| {
                view.leave_editor(window, cx);
                view.step(1, 0, cx)
            }))
            .on_action(cx.listener(|view, _: &MoveLeft, window, cx| {
                view.leave_editor(window, cx);
                view.step(0, -1, cx)
            }))
            .on_action(cx.listener(|view, _: &MoveRight, window, cx| {
                view.leave_editor(window, cx);
                view.step(0, 1, cx)
            }))
            .on_action(
                cx.listener(|view, _: &MoveToTop, _, cx| view.step(-(isize::MAX / 2), 0, cx)),
            )
            .on_action(
                cx.listener(|view, _: &MoveToBottom, _, cx| view.step(isize::MAX / 2, 0, cx)),
            )
            .on_action(cx.listener(|view, _: &CopyCell, _, cx| view.copy(cx)))
            .on_action(cx.listener(|view, _: &NarrowColumn, window, cx| {
                view.step_column(-model::RESIZE_STEP, window, cx)
            }))
            .on_action(cx.listener(|view, _: &WidenColumn, window, cx| {
                view.step_column(model::RESIZE_STEP, window, cx)
            }))
            .on_action(cx.listener(|view, _: &ToggleCellViewer, _, cx| view.toggle_viewer(cx)))
            .on_action(cx.listener(|view, _: &CloseCellViewer, _, cx| {
                // Then the selected rows; past that, Esc means something else.
                if !view.close_viewer(cx) && !view.clear_marked(cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|view, _: &ToggleRowSelection, _, cx| {
                // While editing, Space is a character for the editor.
                if view.editor.is_some() {
                    cx.propagate();
                    return;
                }
                if let Some(cell) = view.selected {
                    view.toggle_row(cell.row, cx);
                }
            }))
            .on_action(cx.listener(|view, _: &CopyRowsAsCsv, _, cx| view.copy_rows_as_csv(cx)))
            .on_action(cx.listener(|view, _: &DeleteRows, _, cx| view.delete_rows(cx)))
            .on_action(cx.listener(|view, _: &SetNull, window, cx| {
                view.set_null(window, cx);
            }))
            .on_action(cx.listener(|view, _: &SetDefault, window, cx| {
                view.set_default(window, cx);
            }))
            .on_action(cx.listener(|view, _: &EditCell, window, cx| {
                if let Some(cell) = view.selected {
                    view.start_editing(cell, window, cx);
                }
            }))
            .on_action(cx.listener(|view, _: &FitColumn, window, cx| {
                if let Some(index) = view.keyboard_column(window) {
                    view.fit_column(index, cx);
                }
            }));

        let Some(grid) = &self.grid else {
            return root;
        };

        if let Some(header) = &mut self.table_header {
            let count = grid.set.columns.len();
            header.columns.truncate(count);
            for index in header.columns.len()..count {
                let focus = cx.focus_handle().tab_stop(true);
                let subscription = cx.on_focus(&focus, window, move |view, _, cx| {
                    if let Some(grid) = &view.grid {
                        if Self::reveal_column(grid, &view.sideways, index) {
                            cx.notify();
                        }
                    }
                });
                header.columns.push((focus, subscription));
            }
            if std::mem::take(&mut header.reveal_after_update) {
                if let Some(index) = header
                    .columns
                    .iter()
                    .position(|(focus, _)| focus.is_focused(window))
                {
                    Self::reveal_column(grid, &self.sideways, index);
                }
            }
        }

        let rows = grid.set.rows.len() + self.added_rows();
        let body = if rows == 0 {
            div()
                .w(px(grid.width()))
                .p_4()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child(self.empty_text.clone())
                .into_any_element()
        } else {
            let mut list = uniform_list("grid-rows", rows, cx.processor(Self::render_rows))
                .track_scroll(self.scroll.clone())
                .w(px(grid.width()))
                .flex_1()
                .min_h(px(0.0));
            list.style().restrict_scroll_to_axis = Some(true);
            list.into_any_element()
        };

        let mut sideways = div()
            .id("grid-horizontal")
            .size_full()
            .overflow_x_scroll()
            .track_scroll(&self.sideways)
            .child(
                div()
                    .w(px(grid.width()))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.header(grid, theme, cx))
                    .child(body),
            );
        sideways.style().restrict_scroll_to_axis = Some(true);

        let resizing = self.column_resize.is_some();
        root.relative().child(sideways).when(resizing, |root| {
            // The resize cursor everywhere while dragging, not only over
            // the thin handle the pointer has left.
            root.child(Self::column_resize_capture(cx)).child(
                div()
                    .absolute()
                    .inset_0()
                    .cursor(CursorStyle::ResizeLeftRight),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Column;
    use gpui::{size, KeyUpEvent, Keystroke, TestAppContext};
    use std::{cell::RefCell, rc::Rc};

    fn rows() -> RowSet {
        RowSet {
            columns: ["first", "second"]
                .into_iter()
                .map(|name| Column {
                    name: name.into(),
                    type_name: "text".into(),
                    sql_type: "text".into(),
                    primary_key: false,
                })
                .collect(),
            rows: vec![vec![Some("a".repeat(50)), Some("b".repeat(50))]; 1_000],
            truncated: true,
        }
    }

    #[gpui::test]
    fn the_gutter_follows_row_numbers_and_counts_on_from_the_page(cx: &mut TestAppContext) {
        use crate::settings::Settings;
        cx.update(|cx| cx.set_global(Settings::default()));
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        let gutter = |grid: &Entity<ResultGrid>, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| grid.read(cx).grid.as_ref().unwrap().gutter)
        };
        cx.update(|_, cx| grid.update(cx, |grid, cx| grid.set_rows(rows(), cx)));
        // 1,000 rows numbered from 1: four digits.
        assert_eq!(gutter(&grid, cx), model::gutter_width(1_000));

        // Page 34 of 300-row pages starts at 9,901: five digits.
        cx.update(|_, cx| grid.update(cx, |grid, cx| grid.set_first_row(9_901, cx)));
        assert_eq!(gutter(&grid, cx), model::gutter_width(10_900));

        // Numbers off: the narrow gutter, picked up on the next draw.
        cx.update(|_, cx| {
            crate::settings::update_settings(cx, |settings| {
                settings.row_numbers = false;
                settings.striped_rows = true;
            })
        });
        cx.run_until_parked();
        assert_eq!(gutter(&grid, cx), model::MARK_GUTTER);
        cx.update(|_, cx| crate::settings::update_settings(cx, |settings| settings.row_numbers = true));
        cx.run_until_parked();
        assert_eq!(gutter(&grid, cx), model::gutter_width(10_900));
    }

    #[gpui::test]
    fn jumping_to_a_column_selects_it_and_scrolls_it_into_view(cx: &mut TestAppContext) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.simulate_resize(size(px(410.0), px(300.0)));
        cx.update(|window, cx| {
            window.activate_window();
            grid.update(cx, |grid, cx| grid.set_table_rows(rows(), None, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let names: Vec<String> = grid
                .read(cx)
                .column_names()
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            assert_eq!(names, ["first", "second"]);
        });

        // "second" starts off screen to the right.
        let (expected, before) = cx.update(|_, cx| {
            let view = grid.read(cx);
            let layout = view.grid.as_ref().unwrap();
            let before = -f32::from(view.sideways.offset().x);
            let expected = model::revealed_offset(
                before,
                f32::from(view.sideways.bounds().size.width),
                layout.gutter,
                &layout.widths,
                1,
            );
            (expected, before)
        });
        assert_eq!(before, 0.0);
        let expected = expected.expect("the second column needs a scroll");
        cx.update(|_, cx| grid.update(cx, |grid, cx| grid.jump_to_column(1, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = grid.read(cx);
            // The scroll handle keeps whole pixels.
            assert!((-f32::from(view.sideways.offset().x) - expected).abs() <= 0.5);
            assert_eq!(view.selected, Some(Cell { row: 0, column: 1 }));
        });

        // From a selected row, the row stays; back to the first column the
        // row numbers come back into view.
        cx.update(|_, cx| {
            grid.update(cx, |grid, cx| {
                grid.select(Cell { row: 5, column: 1 }, cx);
                grid.jump_to_column(0, cx);
            })
        });
        cx.update(|_, cx| {
            let view = grid.read(cx);
            assert_eq!(view.selected, Some(Cell { row: 5, column: 0 }));
            assert_eq!(view.sideways.offset().x, px(0.0));
        });
        // A column that isn't there changes nothing.
        cx.update(|_, cx| grid.update(cx, |grid, cx| grid.jump_to_column(9, cx)));
        cx.update(|_, cx| {
            assert_eq!(grid.read(cx).selected, Some(Cell { row: 5, column: 0 }))
        });
    }

    fn customer_key() -> ForeignKey {
        ForeignKey {
            column: "customer_id".into(),
            schema: "public".into(),
            table: "customers".into(),
            target: "id".into(),
        }
    }

    #[test]
    fn following_a_key_filters_its_table_to_the_value() {
        let follow = FollowKey {
            key: customer_key(),
            value: "2".into(),
        };
        assert_eq!(follow.table(), TableRef::new("public", "customers"));
        assert_eq!(
            follow.condition(),
            Condition {
                column: "id".into(),
                operator: Operator::Equals,
                value: "2".into(),
            }
        );
    }

    #[gpui::test]
    fn key_cells_with_a_value_have_an_arrow_that_follows_it(cx: &mut TestAppContext) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.simulate_resize(size(px(600.0), px(300.0)));
        let followed = Rc::new(RefCell::new(Vec::new()));
        let subscription = cx.update(|window, cx| {
            window.activate_window();
            let set = RowSet {
                columns: ["id", "customer_id"]
                    .into_iter()
                    .map(|name| Column {
                        name: name.into(),
                        type_name: "int4".into(),
                        sql_type: "integer".into(),
                        primary_key: name == "id",
                    })
                    .collect(),
                rows: vec![
                    vec![Some("10".into()), Some("2".into())],
                    vec![Some("11".into()), None],
                ],
                truncated: false,
            };
            grid.update(cx, |grid, cx| {
                grid.set_table_rows(set, None, cx);
                grid.set_foreign_keys(vec![customer_key()], cx);
            });
            let followed = followed.clone();
            cx.subscribe(&grid, move |_, event: &FollowKey, _| {
                followed.borrow_mut().push(event.clone());
            })
        });
        cx.run_until_parked();

        // Only the key column's non-NULL cell has one.
        assert!(cx.debug_bounds("follow-0-0").is_none());
        assert!(cx.debug_bounds("follow-1-1").is_none(), "NULL refers to nothing");
        let arrow = cx.debug_bounds("follow-0-1").unwrap();
        cx.simulate_click(arrow.center(), gpui::Modifiers::default());
        assert_eq!(
            followed.borrow().as_slice(),
            [FollowKey {
                key: customer_key(),
                value: "2".into(),
            }]
        );
        // The press was the arrow's: the cell wasn't selected.
        cx.update(|_, cx| assert!(grid.read(cx).selected.is_none()));
        drop(subscription);
    }

    #[gpui::test]
    fn tabbing_to_an_offscreen_table_header_reveals_it_and_enter_requests_sort(
        cx: &mut TestAppContext,
    ) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.simulate_resize(size(px(410.0), px(300.0)));
        let clicked = Rc::new(RefCell::new(Vec::new()));
        let subscription = cx.update(|window, cx| {
            window.activate_window();
            grid.update(cx, |grid, cx| grid.set_table_rows(rows(), None, cx));
            let clicked = clicked.clone();
            cx.subscribe(&grid, move |_, event: &SortColumn, _| {
                clicked.borrow_mut().push(event.0.clone());
            })
        });
        cx.run_until_parked();
        cx.update(|window, _| window.focus_next());
        cx.run_until_parked();
        cx.update(|window, _| window.focus_next());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let view = grid.read(cx);
            let header = view.table_header.as_ref().unwrap();
            assert!(header.columns[1].0.is_focused(window));
            assert!(view.sideways.offset().x < px(0.0));
        });
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").unwrap(),
        });
        assert_eq!(clicked.borrow().as_slice(), ["second"]);
        drop(subscription);
    }

    #[gpui::test]
    fn a_focused_header_stays_visible_when_the_new_page_widens_its_neighbor(
        cx: &mut TestAppContext,
    ) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.simulate_resize(size(px(410.0), px(300.0)));
        cx.update(|window, cx| {
            window.activate_window();
            let mut short = rows();
            short.rows = vec![vec![Some("a".into()), Some("b".repeat(50))]];
            grid.update(cx, |view, cx| view.set_table_rows(short, None, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.focus(&grid.read(cx).table_header.as_ref().unwrap().columns[1].0)
        });
        cx.run_until_parked();
        let before = cx.update(|_, cx| grid.read(cx).sideways.offset().x);
        cx.update(|_, cx| grid.update(cx, |view, cx| view.set_table_rows(rows(), None, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let view = grid.read(cx);
            let header = view.table_header.as_ref().unwrap();
            assert!(header.columns[1].0.is_focused(window));
            assert!(view.sideways.offset().x < before);
            let right = px(view.grid.as_ref().unwrap().width()) + view.sideways.offset().x;
            let viewport = view.sideways.bounds().size.width;
            assert!(
                right <= viewport + px(1.0),
                "right={right:?} viewport={viewport:?}"
            );
        });
    }

    #[gpui::test]
    fn dragging_a_header_edge_resizes_the_column_without_sorting(cx: &mut TestAppContext) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.simulate_resize(size(px(900.0), px(300.0)));
        let sorted = Rc::new(RefCell::new(Vec::new()));
        let subscription = cx.update(|window, cx| {
            window.activate_window();
            grid.update(cx, |grid, cx| grid.set_table_rows(rows(), None, cx));
            let sorted = sorted.clone();
            cx.subscribe(&grid, move |_, event: &SortColumn, _| {
                sorted.borrow_mut().push(event.0.clone());
            })
        });
        cx.run_until_parked();

        let (gutter, first) = cx.update(|_, cx| {
            let view = grid.read(cx);
            (
                view.grid.as_ref().unwrap().gutter,
                view.column_width(0).unwrap(),
            )
        });
        // Inside the first column's right-edge handle, in the header row.
        let edge = gpui::point(px(gutter + first - 2.0), px(ROW_HEIGHT / 2.0));
        let none = gpui::Modifiers::default();
        cx.simulate_mouse_down(edge, MouseButton::Left, none);
        cx.run_until_parked();
        cx.simulate_mouse_move(
            edge - gpui::point(px(100.0), px(0.0)),
            MouseButton::Left,
            none,
        );
        cx.simulate_mouse_up(
            edge - gpui::point(px(100.0), px(0.0)),
            MouseButton::Left,
            none,
        );
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = grid.read(cx);
            assert_eq!(view.column_width(0), Some(first - 100.0));
            assert!(view.column_resize.is_none());
        });
        assert!(sorted.borrow().is_empty(), "a resize must not sort");

        // New rows for the same columns (a sort, filter, or page) keep the width.
        cx.update(|_, cx| grid.update(cx, |grid, cx| grid.set_table_rows(rows(), None, cx)));
        cx.update(|_, cx| assert_eq!(grid.read(cx).column_width(0), Some(first - 100.0)));

        // A double press on the edge fits the column, past the usual cap.
        let edge = gpui::point(px(gutter + first - 100.0 - 2.0), px(ROW_HEIGHT / 2.0));
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: edge,
            modifiers: none,
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_mouse_up(edge, MouseButton::Left, none);
        cx.run_until_parked();
        let fitted =
            model::fitted_width("first", "text", [Some("a".repeat(50).as_str())].into_iter())
                + SORT_INDICATOR_WIDTH;
        cx.update(|_, cx| assert_eq!(grid.read(cx).column_width(0), Some(fitted)));
        assert!(sorted.borrow().is_empty());
        drop(subscription);
    }

    #[gpui::test]
    fn a_finished_resize_reports_its_widths_once_and_saved_widths_apply(cx: &mut TestAppContext) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.simulate_resize(size(px(900.0), px(300.0)));
        let reported = Rc::new(RefCell::new(Vec::new()));
        let subscription = cx.update(|window, cx| {
            window.activate_window();
            // Widths saved earlier arrive before the rows do.
            grid.update(cx, |grid, cx| {
                grid.set_resized_widths(HashMap::from([("second".to_string(), 150.0)]), cx);
                grid.set_table_rows(rows(), None, cx);
            });
            let reported = reported.clone();
            cx.subscribe(&grid, move |_, event: &ColumnsResized, _| {
                reported.borrow_mut().push(event.0.clone());
            })
        });
        cx.run_until_parked();
        let (gutter, first) = cx.update(|_, cx| {
            let view = grid.read(cx);
            assert_eq!(view.column_width(1), Some(150.0));
            (
                view.grid.as_ref().unwrap().gutter,
                view.column_width(0).unwrap(),
            )
        });

        let edge = gpui::point(px(gutter + first - 2.0), px(ROW_HEIGHT / 2.0));
        let none = gpui::Modifiers::default();
        cx.simulate_mouse_down(edge, MouseButton::Left, none);
        cx.run_until_parked();
        for step in 1..=5 {
            let x = px(step as f32 * 10.0);
            cx.simulate_mouse_move(edge - gpui::point(x, px(0.0)), MouseButton::Left, none);
        }
        cx.simulate_mouse_up(
            edge - gpui::point(px(50.0), px(0.0)),
            MouseButton::Left,
            none,
        );
        cx.run_until_parked();
        assert_eq!(
            reported.borrow().as_slice(),
            [HashMap::from([
                ("first".to_string(), first - 50.0),
                ("second".to_string(), 150.0)
            ])],
            "one report per drag, with every chosen width"
        );

        // A press on the edge that doesn't move reports nothing.
        let edge = edge - gpui::point(px(50.0), px(0.0));
        cx.simulate_mouse_down(edge, MouseButton::Left, none);
        cx.run_until_parked();
        cx.simulate_mouse_up(edge, MouseButton::Left, none);
        cx.run_until_parked();
        assert_eq!(reported.borrow().len(), 1);
        drop(subscription);
    }

    #[gpui::test]
    fn space_selects_rows_and_the_copies_follow_them(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        let mut set = rows();
        set.rows.truncate(3);
        set.rows[0] = vec![Some("1".into()), Some("a, b".into())];
        set.rows[1] = vec![Some("2".into()), None];
        set.rows[2] = vec![Some("3".into()), Some("c".into())];
        set.truncated = false;
        cx.update(|window, cx| {
            window.activate_window();
            grid.update(cx, |grid, cx| grid.set_rows(set, cx));
            window.focus(grid.read(cx).focus_handle());
        });
        cx.run_until_parked();
        let clipboard = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
        };

        // Nothing selected: Space and the copies do nothing.
        cx.simulate_keystrokes("space cmd-shift-c");
        assert_eq!(clipboard(cx), None);

        // ⌘⇧C with no rows selected copies the current row.
        cx.simulate_keystrokes("down cmd-shift-c");
        assert_eq!(clipboard(cx).as_deref(), Some("first,second\n1,\"a, b\"\n"));

        // Space selects rows 1 and 3, in row order whatever the order pressed.
        cx.simulate_keystrokes("down down space up up space");
        cx.update(|_, cx| {
            assert_eq!(
                grid.read(cx).summary().as_deref(),
                Some("2 of 3 rows selected")
            )
        });
        cx.simulate_keystrokes("cmd-shift-c");
        assert_eq!(
            clipboard(cx).as_deref(),
            Some("first,second\n1,\"a, b\"\n3,c\n")
        );
        // ⌘C copies them tab-separated, without the header.
        cx.simulate_keystrokes("cmd-c");
        assert_eq!(clipboard(cx).as_deref(), Some("1\ta, b\n3\tc\n"));

        // Space again unselects; Esc clears the rest, then ⌘C is one cell again.
        cx.simulate_keystrokes("space");
        cx.update(|_, cx| assert_eq!(grid.read(cx).marked.len(), 1));
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(grid.read(cx).marked.is_empty()));
        cx.simulate_keystrokes("cmd-c");
        assert_eq!(clipboard(cx).as_deref(), Some("1"));
    }

    #[gpui::test]
    fn the_arrow_keys_scroll_sideways_to_the_selected_cell(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.simulate_resize(size(px(300.0), px(300.0)));
        // Query results: no table header, the case that never scrolled.
        let mut set = rows();
        set.rows.truncate(5);
        cx.update(|window, cx| {
            window.activate_window();
            grid.update(cx, |grid, cx| grid.set_rows(set, cx));
            window.focus(grid.read(cx).focus_handle());
        });
        cx.run_until_parked();
        let shown = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                let view = grid.read(cx);
                let grid = view.grid.as_ref().unwrap();
                let column = view.selected_column().unwrap();
                let left = -f32::from(view.sideways.offset().x) + 0.0;
                let viewport = f32::from(view.sideways.bounds().size.width);
                // In view as far as it can be: revealing it again moves nothing.
                let revealed =
                    model::revealed_offset(left, viewport, grid.gutter, &grid.widths, column)
                        .is_none();
                (left.abs(), revealed)
            })
        };

        cx.simulate_keystrokes("down");
        assert_eq!(shown(cx), (0.0, true));
        // Each column is far wider than half the view: → scrolls to it.
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        let (left, visible) = shown(cx);
        assert!(left > 0.0 && visible, "scrolled to column 2: {left}");
        // ← goes back to the first column and the row numbers.
        cx.simulate_keystrokes("left");
        cx.run_until_parked();
        assert_eq!(shown(cx), (0.0, true));
    }

    #[gpui::test]
    fn details_describe_several_selected_rows_together(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        let mut set = rows();
        set.rows.truncate(3);
        set.rows[0] = vec![Some("paid".into()), Some("a".into())];
        set.rows[1] = vec![Some("paid".into()), None];
        set.rows[2] = vec![Some("paid".into()), Some("c".into())];
        cx.update(|window, cx| {
            window.activate_window();
            grid.update(cx, |grid, cx| grid.set_rows(set, cx));
            window.focus(grid.read(cx).focus_handle());
        });
        cx.run_until_parked();
        let details = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                let details = grid.read(cx).details().expect("details");
                let fields = details
                    .fields
                    .iter()
                    .map(|field| (field.value.clone(), field.distinct))
                    .collect::<Vec<_>>();
                (details.rows, details.row, fields)
            })
        };

        // One selected row, or none: the current row, as before.
        cx.simulate_keystrokes("down space");
        assert_eq!(
            details(cx),
            (1, 0, vec![(Some("paid".into()), 1), (Some("a".into()), 1)])
        );

        // Rows 1 and 2: they agree on the first field, not the second (NULL).
        cx.simulate_keystrokes("down space");
        let (rows, row, fields) = details(cx);
        assert_eq!((rows, row), (2, 1));
        assert_eq!(fields[0], (Some("paid".into()), 1));
        assert_eq!(fields[1].1, 2);

        // All three; then Esc goes back to the current row.
        cx.simulate_keystrokes("down space");
        assert_eq!(details(cx).2[1].1, 3);
        cx.simulate_keystrokes("escape");
        assert_eq!(details(cx).0, 1);
    }

    #[gpui::test]
    fn the_cell_viewer_opens_follows_the_selection_and_closes(cx: &mut TestAppContext) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.update(|window, cx| {
            window.activate_window();
            grid.update(cx, |grid, cx| grid.set_rows(rows(), cx));
            window.focus(grid.read(cx).focus_handle());
        });
        cx.run_until_parked();

        // Nothing selected: nothing to view.
        cx.update(|window, cx| window.dispatch_action(Box::new(ToggleCellViewer), cx));
        cx.update(|_, cx| assert!(!grid.read(cx).viewer_open()));

        cx.update(|window, cx| {
            window.dispatch_action(Box::new(MoveDown), cx);
            window.dispatch_action(Box::new(ToggleCellViewer), cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(grid.read(cx).viewer_open()));
        // The arrows move the selection and the viewer with it.
        cx.update(|window, cx| window.dispatch_action(Box::new(MoveRight), cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = grid.read(cx);
            assert!(view.viewer_open());
            assert_eq!(view.selected_column(), Some(1));
        });
        // ⌘Y again closes it, and opens it again.
        cx.update(|window, cx| window.dispatch_action(Box::new(ToggleCellViewer), cx));
        cx.update(|_, cx| assert!(!grid.read(cx).viewer_open()));
        cx.update(|window, cx| window.dispatch_action(Box::new(ToggleCellViewer), cx));
        cx.run_until_parked();

        // Esc closes it; new rows close it too.
        cx.update(|window, cx| window.dispatch_action(Box::new(CloseCellViewer), cx));
        cx.update(|_, cx| assert!(!grid.read(cx).viewer_open()));
        cx.update(|window, cx| window.dispatch_action(Box::new(ToggleCellViewer), cx));
        cx.update(|_, cx| grid.update(cx, |grid, cx| grid.set_rows(rows(), cx)));
        cx.update(|_, cx| assert!(!grid.read(cx).viewer_open()));
    }

    #[gpui::test]
    fn double_clicking_a_cell_opens_the_viewer_on_it(cx: &mut TestAppContext) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.simulate_resize(size(px(900.0), px(300.0)));
        cx.update(|window, cx| {
            window.activate_window();
            grid.update(cx, |grid, cx| grid.set_rows(rows(), cx));
        });
        cx.run_until_parked();
        let (gutter, first) = cx.update(|_, cx| {
            let view = grid.read(cx);
            (
                view.grid.as_ref().unwrap().gutter,
                view.column_width(0).unwrap(),
            )
        });
        // The second column of the third row.
        let cell = gpui::point(px(gutter + first + 20.0), px(ROW_HEIGHT * 3.5));
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: cell,
            modifiers: gpui::Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_mouse_up(cell, MouseButton::Left, gpui::Modifiers::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = grid.read(cx);
            assert!(view.viewer_open());
            assert_eq!(view.selected, Some(Cell { row: 2, column: 1 }));
        });
    }

    #[gpui::test]
    fn the_keyboard_resizes_the_selected_cells_column(cx: &mut TestAppContext) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.update(|window, cx| {
            grid.update(cx, |grid, cx| {
                grid.set_rows(rows(), cx);
                grid.select(Cell { row: 0, column: 1 }, cx);
            });
            window.focus(grid.read(cx).focus_handle());
        });
        cx.run_until_parked();
        let before = cx.update(|_, cx| grid.read(cx).column_width(1).unwrap());
        cx.update(|window, cx| {
            window.dispatch_action(Box::new(NarrowColumn), cx);
            window.dispatch_action(Box::new(NarrowColumn), cx);
        });
        cx.update(|_, cx| {
            let view = grid.read(cx);
            assert_eq!(
                view.column_width(1),
                Some(before - 2.0 * model::RESIZE_STEP)
            );
            assert_eq!(
                view.column_width(0),
                Some(before),
                "only the selected column"
            );
        });
        cx.update(|window, cx| window.dispatch_action(Box::new(FitColumn), cx));
        let fitted = model::fitted_width(
            "second",
            "text",
            [Some("b".repeat(50).as_str())].into_iter(),
        );
        cx.update(|_, cx| assert_eq!(grid.read(cx).column_width(1), Some(fitted)));
    }

    #[gpui::test]
    fn query_results_keep_the_capped_summary_and_no_sort_tab_stop(cx: &mut TestAppContext) {
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.update(|_, cx| grid.update(cx, |grid, cx| grid.set_rows(rows(), cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.focus_next();
            assert!(window.focused(cx).is_none());
            assert_eq!(grid.read(cx).summary().as_deref(), Some("First 1,000 rows"));
        });
    }

    /// Three rows of `customers`: `id` (the key), `name`, `note`.
    fn customers() -> RowSet {
        let column = |name: &str, primary_key| Column {
            name: name.into(),
            type_name: "text".into(),
            sql_type: "text".into(),
            primary_key,
        };
        RowSet {
            columns: vec![
                column("id", true),
                column("name", false),
                column("note", false),
            ],
            rows: vec![
                vec![Some("1".into()), Some("Ada".into()), None],
                vec![Some("2".into()), Some("Grace".into()), Some("vip".into())],
                vec![Some("3".into()), Some("Edsger".into()), None],
            ],
            truncated: false,
        }
    }

    fn editable_grid(
        cx: &mut TestAppContext,
    ) -> (Entity<ResultGrid>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            bind_keys(cx);
            crate::ui::components::bind_text_field_keys(cx);
        });
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.update(|window, cx| {
            window.activate_window();
            grid.update(cx, |grid, cx| {
                grid.set_table_rows(customers(), None, cx);
                grid.set_editable(Some(TableRef::new("public", "customers")), cx);
            });
            window.focus(grid.read(cx).focus_handle());
        });
        cx.run_until_parked();
        (grid, cx)
    }

    fn shown(
        grid: &Entity<ResultGrid>,
        cx: &mut gpui::VisualTestContext,
        cell: Cell,
    ) -> Option<String> {
        cx.update(|_, cx| {
            let view = grid.read(cx);
            view.value(view.grid.as_ref().unwrap(), cell)
        })
    }

    #[gpui::test]
    fn a_commit_freezes_the_grid_and_failure_restores_editing(cx: &mut TestAppContext) {
        let (grid, cx) = editable_grid(cx);
        let cell = Cell { row: 0, column: 1 };
        grid.update_in(cx, |grid, window, cx| {
            grid.set_text_at(&[0], 1, "first", cx);
            grid.committing = true;
            grid.start_editing(cell, window, cx);
            assert!(!grid.is_editing());
            assert!(!grid.may_edit_rows(&[0], cx));
            grid.set_text_at(&[0], 1, "second", cx);
            grid.select(cell, cx);
            grid.set_null(window, cx);
            grid.delete_rows(cx);
            assert!(!grid.edits.as_ref().unwrap().is_deleted(0));
            grid.finish_commit(false, cx);
        });
        assert_eq!(shown(&grid, cx, cell).as_deref(), Some("first"));
        grid.update(cx, |grid, cx| grid.set_text_at(&[0], 1, "retry", cx));
        assert_eq!(shown(&grid, cx, cell).as_deref(), Some("retry"));
        grid.update(cx, |grid, cx| {
            grid.finish_commit(true, cx);
            assert!(!grid.may_edit_rows(&[0], cx), "wait for fresh rows");
        });
    }

    #[gpui::test]
    fn enter_edits_a_cell_and_keeps_the_value_as_a_pending_edit(cx: &mut TestAppContext) {
        let (grid, cx) = editable_grid(cx);
        let name = Cell { row: 0, column: 1 };

        cx.simulate_keystrokes("down right enter");
        cx.update(|_, cx| assert!(grid.read(cx).editor.is_some()));
        // The editor starts with the value selected, so typing replaces it.
        cx.simulate_input("Hopper");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let view = grid.read(cx);
            assert!(view.editor.is_none());
            assert!(view.focus.is_focused(window), "the grid has focus back");
            assert_eq!(view.pending_count(), Some(1));
            let edit = view.edits.as_ref().unwrap().get(name).unwrap();
            assert_eq!(edit.old.as_deref(), Some("Ada"));
            assert_eq!(edit.key, vec![("id".to_string(), Some("1".to_string()))]);
            assert_eq!(view.summary().as_deref(), Some("Row 1 of 3"));
            // The inspector shows the pending value.
            assert_eq!(
                view.details().unwrap().fields[1].value.as_deref(),
                Some("Hopper")
            );
        });
        assert_eq!(shown(&grid, cx, name).as_deref(), Some("Hopper"));

        // Editing it back to what was read drops the edit.
        cx.simulate_keystrokes("enter");
        cx.simulate_input("Ada");
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| assert_eq!(grid.read(cx).pending_count(), Some(0)));
    }

    #[gpui::test]
    fn escape_reverts_the_cell_being_edited(cx: &mut TestAppContext) {
        let (grid, cx) = editable_grid(cx);
        cx.simulate_keystrokes("down right enter");
        cx.simulate_input("typo");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let view = grid.read(cx);
            assert!(view.editor.is_none());
            assert!(view.focus.is_focused(window));
            assert_eq!(view.pending_count(), Some(0));
        });
        assert_eq!(
            shown(&grid, cx, Cell { row: 0, column: 1 }).as_deref(),
            Some("Ada")
        );
    }

    #[gpui::test]
    fn tab_and_the_arrows_keep_the_edit_and_move(cx: &mut TestAppContext) {
        let (grid, cx) = editable_grid(cx);
        cx.simulate_keystrokes("down right enter");
        cx.simulate_input("Hopper");
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = grid.read(cx);
            assert_eq!(view.selected, Some(Cell { row: 0, column: 2 }));
            assert_eq!(view.pending_count(), Some(1));
        });
        // Down keeps the note and moves to the next row.
        cx.simulate_keystrokes("enter");
        cx.simulate_input("new");
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = grid.read(cx);
            assert!(view.editor.is_none());
            assert_eq!(view.selected, Some(Cell { row: 1, column: 2 }));
            assert_eq!(view.pending_count(), Some(2));
            assert!(view.edits.as_ref().unwrap().row_changed(0));
            assert!(!view.edits.as_ref().unwrap().row_changed(1));
        });
    }

    #[gpui::test]
    fn an_untouched_null_stays_null_and_space_types_in_the_editor(cx: &mut TestAppContext) {
        let (grid, cx) = editable_grid(cx);
        let note = Cell { row: 0, column: 2 };
        cx.simulate_keystrokes("down right right enter enter");
        cx.update(|_, cx| assert_eq!(grid.read(cx).pending_count(), Some(0)));
        assert_eq!(shown(&grid, cx, note), None);

        cx.simulate_keystrokes("enter");
        cx.simulate_input("a");
        cx.simulate_keystrokes("space");
        cx.simulate_input("b");
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| assert!(grid.read(cx).marked.is_empty(), "space selected no row"));
        assert_eq!(shown(&grid, cx, note).as_deref(), Some("a b"));
    }

    #[gpui::test]
    fn read_only_rows_refuse_editing_with_a_reason(cx: &mut TestAppContext) {
        cx.update(|cx| {
            bind_keys(cx);
            crate::ui::components::bind_text_field_keys(cx);
        });
        let (grid, cx) = cx.add_window_view(|_, cx| ResultGrid::new(cx));
        cx.update(|window, cx| {
            window.activate_window();
            let mut set = customers();
            set.columns[0].primary_key = false;
            grid.update(cx, |grid, cx| grid.set_rows(set, cx));
            window.focus(grid.read(cx).focus_handle());
        });
        cx.run_until_parked();

        // Query results.
        cx.simulate_keystrokes("down enter");
        cx.update(|_, cx| {
            let view = grid.read(cx);
            assert!(view.editor.is_none());
            assert_eq!(view.pending_count(), None);
            assert_eq!(
                view.summary().as_deref(),
                Some("Row 1 of 3 · Read-only: query results can't be edited")
            );
        });
        // The notice goes once the selection moves.
        cx.simulate_keystrokes("down");
        cx.update(|_, cx| assert_eq!(grid.read(cx).summary().as_deref(), Some("Row 2 of 3")));

        // A table without a primary key.
        cx.update(|_, cx| {
            grid.update(cx, |grid, cx| {
                grid.set_editable(Some(TableRef::new("public", "log")), cx)
            })
        });
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            let view = grid.read(cx);
            assert!(view.editor.is_none());
            assert_eq!(
                view.page_summary(true).as_deref(),
                Some("Row 2 of 3 · Read-only: no primary key identifies its rows")
            );
            // A keyless table tab already says so; the notice doesn't repeat it.
            assert_eq!(view.page_summary(false).as_deref(), Some("Row 2 of 3"));
        });
    }

    #[gpui::test]
    fn new_rows_drop_the_editor_and_the_pending_edits(cx: &mut TestAppContext) {
        let (grid, cx) = editable_grid(cx);
        cx.simulate_keystrokes("down right enter");
        cx.simulate_input("Hopper");
        cx.simulate_keystrokes("enter enter");
        cx.update(|_, cx| {
            grid.update(cx, |grid, cx| grid.set_table_rows(customers(), None, cx));
            let view = grid.read(cx);
            assert!(view.editor.is_none());
            assert_eq!(view.pending_count(), Some(0));
        });
    }

    #[gpui::test]
    fn double_clicking_an_editable_cell_edits_it_and_keeps_the_focus(cx: &mut TestAppContext) {
        let (grid, cx) = editable_grid(cx);
        cx.simulate_resize(size(px(900.0), px(300.0)));
        cx.run_until_parked();
        let (gutter, first) = cx.update(|_, cx| {
            let view = grid.read(cx);
            (
                view.grid.as_ref().unwrap().gutter,
                view.column_width(0).unwrap(),
            )
        });
        // `name` in the second row.
        let cell = gpui::point(px(gutter + first + 20.0), px(ROW_HEIGHT * 2.5));
        for click_count in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position: cell,
                modifiers: gpui::Modifiers::default(),
                click_count,
                first_mouse: false,
            });
            cx.simulate_mouse_up(cell, MouseButton::Left, gpui::Modifiers::default());
        }
        cx.run_until_parked();
        cx.update(|window, cx| {
            let view = grid.read(cx);
            assert!(!view.viewer_open(), "an editable grid edits instead");
            let editor = view.editor.as_ref().expect("editor open");
            assert_eq!(editor.cell, Cell { row: 1, column: 1 });
            assert!(editor.field.read(cx).focus_handle(cx).is_focused(window));
        });
        cx.simulate_input("Hopper");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            shown(&grid, cx, Cell { row: 1, column: 1 }).as_deref(),
            Some("Hopper")
        );
    }
}
