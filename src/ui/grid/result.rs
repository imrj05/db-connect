//! A set of rows drawn as a virtualised grid, with cell selection and the
//! keyboard. Used by a table tab (under its filter bar) and by a SQL query's
//! results.
//!
//! Layout: an outer element scrolls sideways and holds the header and the row
//! list at the grid's full width, so the header always lines up with the
//! cells. The row list scrolls vertically and only builds the rows in view.
//! Both are restricted to their own axis, so a trackpad swipe moves one or
//! the other, never the list down when you meant sideways.

use gpui::{
    actions, div, prelude::*, px, svg, uniform_list, App, ClipboardItem, Context, ElementId,
    EventEmitter, FocusHandle, FontWeight, KeyBinding, MouseButton, ScrollHandle, ScrollStrategy,
    SharedString, Subscription, UniformListScrollHandle, Window,
};

use super::model::{self, Cell};
use crate::db::{RowSet, Sort, SortDirection};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;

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

const ROW_HEIGHT: f32 = 28.0;
const MONO: &str = "Menlo";
const SORT_INDICATOR_WIDTH: f32 = 14.0;

pub(super) struct SortColumn(pub String);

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

/// Rows plus what is computed once from them.
struct Grid {
    set: RowSet,
    widths: Vec<f32>,
    gutter: f32,
}

impl Grid {
    fn new(set: RowSet, sortable: bool) -> Self {
        let widths = set
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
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

#[derive(Default)]
struct TableHeader {
    sort: Option<Sort>,
    columns: Vec<(FocusHandle, Subscription)>,
    scroll: ScrollHandle,
    reveal_after_update: bool,
}

pub struct ResultGrid {
    grid: Option<Grid>,
    table_header: Option<TableHeader>,
    selected: Option<Cell>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// Shown under the header when there are no rows.
    empty_text: SharedString,
}

impl EventEmitter<SortColumn> for ResultGrid {}

impl ResultGrid {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            grid: None,
            table_header: None,
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            empty_text: "No rows.".into(),
        }
    }

    /// Shows `set`, with the selection cleared and the list at the top.
    pub fn set_rows(&mut self, set: RowSet, cx: &mut Context<Self>) {
        self.grid = Some(Grid::new(set, self.table_header.is_some()));
        self.selected = None;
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
        Some(model::summary(
            grid.set.rows.len(),
            grid.set.truncated && !pageable,
            self.selected,
        ))
    }

    /// The selected row, field by field, for the inspector.
    pub fn details(&self) -> Option<RowDetails> {
        let (Some(grid), Some(cell)) = (&self.grid, self.selected) else {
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
        let Some(grid) = &self.grid else {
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
        let (Some(grid), Some(cell)) = (&self.grid, self.selected) else {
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
        let Some(grid) = &self.grid else {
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

    fn reveal_header(grid: &Grid, header: &TableHeader, index: usize) -> bool {
        let Some(&width) = grid.widths.get(index) else {
            return false;
        };
        let mut offset = header.scroll.offset();
        let left = px(grid.gutter + grid.widths[..index].iter().sum::<f32>());
        let width = px(width);
        let viewport = header.scroll.bounds().size.width;
        let target = (-offset.x).clamp((left + width - viewport).min(left), left);
        if target != -offset.x {
            offset.x = -target;
            header.scroll.set_offset(offset);
            true
        } else {
            false
        }
    }

    fn header(&self, grid: &Grid, theme: Theme, cx: &Context<Self>) -> impl IntoElement {
        let cells = grid.set.columns.iter().zip(&grid.widths).enumerate().map(
            |(index, (column, width))| {
                let cell = div()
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

        let root = div()
            .size_full()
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

        let Some(grid) = &self.grid else {
            return root;
        };

        if let Some(header) = &mut self.table_header {
            let count = grid.set.columns.len();
            header.columns.truncate(count);
            for index in header.columns.len()..count {
                let focus = cx.focus_handle().tab_stop(true);
                let subscription = cx.on_focus(&focus, window, move |view, _, cx| {
                    if let (Some(grid), Some(header)) = (&view.grid, &view.table_header) {
                        if Self::reveal_header(grid, header, index) {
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
                    Self::reveal_header(grid, header, index);
                }
            }
        }

        let body = if grid.set.rows.is_empty() {
            div()
                .w(px(grid.width()))
                .p_4()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child(self.empty_text.clone())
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
            .when_some(self.table_header.as_ref(), |element, header| {
                element.track_scroll(&header.scroll)
            })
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

        root.child(sideways)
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
            let header = grid.read(cx).table_header.as_ref().unwrap();
            assert!(header.columns[1].0.is_focused(window));
            assert!(header.scroll.offset().x < px(0.0));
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
        let before = cx.update(|_, cx| {
            grid.read(cx)
                .table_header
                .as_ref()
                .unwrap()
                .scroll
                .offset()
                .x
        });
        cx.update(|_, cx| grid.update(cx, |view, cx| view.set_table_rows(rows(), None, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let view = grid.read(cx);
            let header = view.table_header.as_ref().unwrap();
            assert!(header.columns[1].0.is_focused(window));
            assert!(header.scroll.offset().x < before);
            let right = px(view.grid.as_ref().unwrap().width()) + header.scroll.offset().x;
            let viewport = header.scroll.bounds().size.width;
            assert!(
                right <= viewport + px(1.0),
                "right={right:?} viewport={viewport:?}"
            );
        });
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
}
