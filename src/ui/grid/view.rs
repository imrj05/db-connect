//! One table's rows, drawn as a virtualised grid.
//!
//! Layout: an outer element scrolls sideways and holds the header and the row
//! list at the grid's full width, so the header always lines up with the
//! cells. The row list scrolls vertically and only builds the rows in view.
//! Both are restricted to their own axis, so a trackpad swipe moves one or
//! the other, never the list down when you meant sideways.

use gpui::{
    actions, div, prelude::*, px, svg, uniform_list, App, ClipboardItem, Context, ElementId,
    Entity, FocusHandle, FontWeight, KeyBinding, MouseButton, ScrollStrategy, SharedString,
    Subscription, Task, UniformListScrollHandle, Window,
};

use super::filters::{ApplyFilters, FilterBar};
use super::model::{self, Cell};
use crate::db::{self, Connection, RowSet};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;
use crate::ui::components::Button;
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
        CopyCell
    ]
);

const CONTEXT: &str = "DataGrid";

/// design.md §8: the result cap. Reading more needs paging (not built yet).
pub const ROW_LIMIT: usize = 1_000;

const ROW_HEIGHT: f32 = 28.0;
const MONO: &str = "Menlo";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", MoveUp, Some(CONTEXT)),
        KeyBinding::new("down", MoveDown, Some(CONTEXT)),
        KeyBinding::new("left", MoveLeft, Some(CONTEXT)),
        KeyBinding::new("right", MoveRight, Some(CONTEXT)),
        KeyBinding::new("secondary-up", MoveToTop, Some(CONTEXT)),
        KeyBinding::new("secondary-down", MoveToBottom, Some(CONTEXT)),
        KeyBinding::new("secondary-c", CopyCell, Some(CONTEXT)),
    ]);
}

/// One row as the inspector lists it.
pub struct RowDetails {
    pub row: usize,
    pub selected_column: usize,
    pub fields: Vec<Field>,
}

pub struct Field {
    pub name: String,
    pub type_name: String,
    pub primary_key: bool,
    /// `None` is SQL NULL.
    pub value: Option<String>,
}

enum State {
    Loading,
    Ready(Grid),
    Failed(String),
}

/// Rows plus what is computed once from them.
struct Grid {
    set: RowSet,
    widths: Vec<f32>,
    gutter: f32,
}

impl Grid {
    fn new(set: RowSet) -> Self {
        let widths = set
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                model::column_width(
                    &column.name,
                    &column.type_name,
                    set.rows.iter().map(|row| row[index].as_deref()),
                )
            })
            .collect();
        let gutter = model::gutter_width(set.rows.len());

        Self {
            set,
            widths,
            gutter,
        }
    }

    fn width(&self) -> f32 {
        self.gutter + self.widths.iter().sum::<f32>()
    }

    fn shape(&self) -> (usize, usize) {
        (self.set.rows.len(), self.set.columns.len())
    }
}

pub struct TableView {
    table: TableRef,
    connection: Connection,
    state: State,
    selected: Option<Cell>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    filters: Entity<FilterBar>,
    /// Re-reading with new filters: the old rows stay up until the new ones
    /// arrive, so the grid doesn't flash empty on every Apply.
    refreshing: bool,
    /// Dropping the view cancels a read still in flight.
    _load: Option<Task<()>>,
    _apply: Subscription,
}

impl TableView {
    pub fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let filters = cx.new(|_| FilterBar::new());
        let _apply = cx.subscribe(&filters, |view, _, _: &ApplyFilters, cx| view.load(cx));
        let mut view = Self {
            table,
            connection,
            state: State::Loading,
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            filters,
            refreshing: false,
            _load: None,
            _apply,
        };
        view.load(cx);
        view
    }

    /// Reads the rows with the filters last applied. Starting another read
    /// drops this one's task, so a slow, older answer can never replace a
    /// newer one.
    fn load(&mut self, cx: &mut Context<Self>) {
        let conditions = self.filters.read(cx).applied().to_vec();
        let filtered = !conditions.is_empty();
        if matches!(self.state, State::Ready(_)) {
            self.refreshing = true;
        } else {
            self.state = State::Loading;
        }
        cx.notify();

        let connection = self.connection.clone();
        let schema = self.table.schema.clone();
        let name = self.table.name.clone();
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = db::run(async move {
                connection
                    .rows(&schema, &name, &conditions, ROW_LIMIT)
                    .await
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                view.refreshing = false;
                match result {
                    Ok(set) => {
                        let columns = set.columns.clone();
                        view.filters.update(cx, |bar, cx| {
                            bar.set_columns(columns, cx);
                            bar.set_error(None, cx);
                        });
                        view.state = State::Ready(Grid::new(set));
                        view.selected = None;
                        view.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    // A filter the server refused (say, letters for a number)
                    // is reported on the filter bar; the rows stay as they were.
                    Err(error) if filtered && matches!(view.state, State::Ready(_)) => {
                        let message = error.to_string();
                        view.filters
                            .update(cx, |bar, cx| bar.set_error(Some(message), cx));
                    }
                    Err(error) => view.state = State::Failed(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    /// ⌘F: opens the filter bar on the selected cell's column, or focuses it.
    pub fn show_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let column = self.selected.map(|cell| cell.column);
        self.filters
            .update(cx, |bar, cx| bar.open(column, window, cx));
    }

    /// How many filters the shown rows were read with.
    pub fn filter_count(&self, cx: &App) -> usize {
        self.filters.read(cx).applied_count()
    }

    /// The grid footer's text: row count, limit, and selection.
    pub fn summary(&self) -> SharedString {
        match &self.state {
            State::Loading => "Loading rows…".into(),
            State::Ready(_) if self.refreshing => "Loading rows…".into(),
            State::Failed(_) => "Could not load rows".into(),
            State::Ready(grid) => {
                model::summary(grid.set.rows.len(), grid.set.truncated, self.selected).into()
            }
        }
    }

    /// The selected row, field by field, for the inspector.
    pub fn details(&self) -> Option<RowDetails> {
        let (State::Ready(grid), Some(cell)) = (&self.state, self.selected) else {
            return None;
        };
        let values = &grid.set.rows[cell.row];
        Some(RowDetails {
            row: cell.row,
            selected_column: cell.column,
            fields: grid
                .set
                .columns
                .iter()
                .zip(values)
                .map(|(column, value)| Field {
                    name: column.name.clone(),
                    type_name: column.type_name.clone(),
                    primary_key: column.primary_key,
                    value: value.clone(),
                })
                .collect(),
        })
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
        cx.notify();
    }

    fn step(&mut self, rows: isize, columns: isize, cx: &mut Context<Self>) {
        let State::Ready(grid) = &self.state else {
            return;
        };
        let Some(cell) = model::step(self.selected, rows, columns, grid.shape()) else {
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
        self.select(cell, cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let (State::Ready(grid), Some(cell)) = (&self.state, self.selected) else {
            return;
        };
        // NULL copies as nothing: there is no text that means NULL everywhere.
        let value = grid.set.rows[cell.row][cell.column]
            .clone()
            .unwrap_or_default();
        cx.write_to_clipboard(ClipboardItem::new_string(value));
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement> {
        let theme = Theme::default();
        let State::Ready(grid) = &self.state else {
            return Vec::new();
        };
        let selected = self.selected;

        range
            .map(|row_index| {
                let row_selected = selected.is_some_and(|cell| cell.row == row_index);
                let values = &grid.set.rows[row_index];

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
                    .child(model::thousands(row_index + 1))
                    // design.md §8: the selected row's 2px accent bar.
                    .when(row_selected, |gutter| {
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

                    let content = match value {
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
                        .when(is_selected, |cell| cell.bg(theme.accent))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, window, cx| {
                                window.focus(&view.focus);
                                view.select(cell, cx);
                            }),
                        )
                        .child(content)
                });

                div()
                    .id(row_index)
                    .h(px(ROW_HEIGHT))
                    .w(px(grid.width()))
                    .flex()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .font_family(MONO)
                    .text_size(px(13.0))
                    .when(row_selected, |row| row.bg(theme.selection_muted))
                    .when(!row_selected, |row| {
                        row.hover(move |style| style.bg(theme.surface_muted))
                    })
                    .child(gutter)
                    .children(cells)
            })
            .collect()
    }

    fn header(grid: &Grid, theme: Theme) -> impl IntoElement {
        let cells = grid
            .set
            .columns
            .iter()
            .zip(&grid.widths)
            .map(|(column, width)| {
                div()
                    .w(px(*width))
                    .h_full()
                    .flex_shrink_0()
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
                    )
            });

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

    fn message(theme: Theme, text: impl Into<SharedString>) -> gpui::Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_8()
            .text_size(px(13.0))
            .text_color(theme.text_muted)
            .child(text.into())
    }
}

impl Render for TableView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();

        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|view, _: &MoveUp, _, cx| view.step(-1, 0, cx)))
            .on_action(cx.listener(|view, _: &MoveDown, _, cx| view.step(1, 0, cx)))
            .on_action(cx.listener(|view, _: &MoveLeft, _, cx| view.step(0, -1, cx)))
            .on_action(cx.listener(|view, _: &MoveRight, _, cx| view.step(0, 1, cx)))
            .on_action(
                cx.listener(|view, _: &MoveToTop, _, cx| view.step(-(isize::MAX / 2), 0, cx)),
            )
            .on_action(
                cx.listener(|view, _: &MoveToBottom, _, cx| view.step(isize::MAX / 2, 0, cx)),
            )
            .on_action(cx.listener(|view, _: &CopyCell, _, cx| view.copy(cx)));

        let grid = match &self.state {
            // design.md §10: say what is loading.
            State::Loading => {
                return root.child(Self::message(
                    theme,
                    format!("Loading {}…", self.table.qualified()),
                ))
            }
            State::Failed(error) => {
                return root.child(
                    Self::message(theme, error.clone()).child(
                        Button::new("retry-rows", "Try again")
                            .on_click(cx.listener(|view, _, _, cx| view.load(cx))),
                    ),
                )
            }
            State::Ready(grid) => grid,
        };

        let body = if grid.set.rows.is_empty() {
            div()
                .w(px(grid.width()))
                .p_4()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child(if self.filters.read(cx).applied_count() > 0 {
                    "No rows match these filters."
                } else {
                    "This table has no rows."
                })
                .into_any_element()
        } else {
            let mut list = uniform_list(
                "grid-rows",
                grid.set.rows.len(),
                cx.processor(Self::render_rows),
            )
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
            .child(
                div()
                    .w(px(grid.width()))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(Self::header(grid, theme))
                    .child(body),
            );
        sideways.style().restrict_scroll_to_axis = Some(true);

        root.child(self.filters.clone())
            .child(div().flex_1().min_h(px(0.0)).child(sideways))
    }
}
