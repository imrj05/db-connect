//! The read-only, striped grid that Structure and Index draw.

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, Div, ElementId, FontWeight, Window};

use crate::theme::Theme;

const MONO: &str = "Menlo";

/// A heading and the width beneath it.
pub(super) struct Column {
    pub label: &'static str,
    pub width: f32,
}

/// A cell's text; `None` draws a dash, as the reference does for empty values.
pub(super) type Cell = Option<String>;

/// Called with a row's index (among the rows given) when it is clicked.
pub(super) type OnRow = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A grid of `rows`, each with one cell per column, that scrolls both ways.
pub(super) fn grid(
    id: &'static str,
    columns: &'static [Column],
    rows: Vec<Vec<Cell>>,
    empty: &'static str,
    theme: Theme,
) -> impl IntoElement {
    clickable_grid(id, columns, rows, empty, theme, None, None)
}

/// [`grid`], where clicking a row calls `on_row` and row `selected` is
/// highlighted.
pub(super) fn clickable_grid(
    id: &'static str,
    columns: &'static [Column],
    rows: Vec<Vec<Cell>>,
    empty: &'static str,
    theme: Theme,
    selected: Option<usize>,
    on_row: Option<OnRow>,
) -> impl IntoElement {
    let mut body = div()
        .id(ElementId::Name(format!("{id}-rows").into()))
        .flex_1()
        .min_h(px(0.0))
        .overflow_y_scroll()
        .when(rows.is_empty(), |body| {
            body.p_4().text_color(theme.text_muted).child(empty)
        })
        .children(rows.into_iter().enumerate().map(|(index, values)| {
            debug_assert_eq!(
                values.len(),
                columns.len(),
                "a row needs one cell per column"
            );
            let row = row(theme)
                .font_family(MONO)
                .bg(if selected == Some(index) {
                    theme.selection_muted
                } else if index % 2 == 0 {
                    theme.surface
                } else {
                    theme.canvas
                })
                .children(
                    values
                        .into_iter()
                        .enumerate()
                        .map(|(index, value)| cell(columns, index, value, theme)),
                );
            match on_row.clone() {
                None => row.into_any_element(),
                Some(on_row) => row
                    .id(ElementId::Name(format!("{id}-row-{index}").into()))
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.hover))
                    .on_click(move |_, window, cx| on_row(index, window, cx))
                    .into_any_element(),
            }
        }));
    body.style().restrict_scroll_to_axis = Some(true);

    let mut horizontal = div()
        .id(ElementId::Name(format!("{id}-horizontal").into()))
        .flex_1()
        .min_h(px(0.0))
        .overflow_x_scroll()
        .child(
            div()
                .w_full()
                .min_w(px(columns.iter().map(|column| column.width).sum()))
                .h_full()
                .flex()
                .flex_col()
                .child(
                    row(theme)
                        .flex_shrink_0()
                        .bg(theme.surface_muted)
                        .font_weight(FontWeight::MEDIUM)
                        .children(columns.iter().enumerate().map(|(index, column)| {
                            cell(columns, index, Some(column.label.to_owned()), theme)
                        })),
                )
                .child(body),
        );
    horizontal.style().restrict_scroll_to_axis = Some(true);
    horizontal
}

fn row(theme: Theme) -> Div {
    div()
        .flex()
        .w_full()
        .border_b_1()
        .border_color(theme.border_subtle)
        .text_size(px(12.0))
}

fn cell(columns: &[Column], index: usize, value: Cell, theme: Theme) -> Div {
    div()
        .w(px(columns[index].width))
        .flex_shrink_0()
        .when(index == columns.len() - 1, |cell| cell.flex_grow())
        .when(index > 0, |cell| {
            cell.border_l_1().border_color(theme.border_subtle)
        })
        .px(px(8.0))
        .py(px(5.0))
        .whitespace_normal()
        .when(value.is_none(), |cell| cell.text_color(theme.text_muted))
        .child(value.unwrap_or_else(|| "—".to_string()))
}
