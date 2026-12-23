//! A table tab's DDL view: the highlighted CREATE script, with Copy, and the
//! planner's row estimate along the bottom.

use std::ops::Range;

use gpui::{div, prelude::*, px, ClipboardItem, Context, SharedString, StyledText, Task, Window};

use super::components::sql_highlights;
use super::tabs::TableRef;
use super::{Button, EmptyState};
use crate::db::{self, Connection, TableDdl};
use crate::theme::Theme;

const MONO: &str = "Menlo";

pub(super) struct DdlView {
    table: TableRef,
    connection: Connection,
    result: Option<Result<TableDdl, db::DbError>>,
    load: Option<Task<()>>,
}

impl DdlView {
    pub(super) fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            table,
            connection,
            result: None,
            load: None,
        };
        view.reload(cx);
        view
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        if self.load.is_some() {
            return;
        }
        let connection = self.connection.clone();
        let table = self.table.clone();
        if matches!(self.result, Some(Err(_))) {
            self.result = None;
        }
        self.load = Some(cx.spawn(async move |this, cx| {
            let result =
                db::run(async move { connection.table_ddl(&table.schema, &table.name).await })
                    .await;
            let _ = this.update(cx, |view, cx| {
                view.result = Some(result);
                view.load = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn script(&self, ddl: &TableDdl, theme: Theme) -> impl IntoElement {
        let lines = highlighted_lines(&ddl.script);
        let mut body = div()
            .id("ddl-script")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .px(px(12.0))
            .py(px(8.0))
            .font_family(MONO)
            .text_size(px(12.0))
            .text_color(theme.text)
            .children(lines.into_iter().map(|(number, text, highlights)| {
                let line = if text.is_empty() {
                    div().child(" ").into_any_element()
                } else {
                    StyledText::new(SharedString::from(text))
                        .with_highlights(highlights)
                        .into_any_element()
                };
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .min_w(px(24.0))
                            .flex_shrink_0()
                            .text_color(theme.text_subtle)
                            .child(number.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .child(line),
                    )
            }));
        body.style().restrict_scroll_to_axis = Some(true);

        div().size_full().flex().flex_col().child(body).child(
            div()
                .h(px(32.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .px(px(8.0))
                .bg(theme.surface_muted)
                .border_t_1()
                .border_color(theme.border)
                .child(Button::new("ddl-copy", "Copy").on_click({
                    let script = ddl.script.clone();
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(script.clone()));
                    }
                }))
                // Only PostgreSQL keeps a planner estimate.
                .when(
                    self.connection.engine() == crate::db::Engine::Postgres,
                    |bar| {
                        bar.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(match ddl.estimated_rows {
                                    Some(rows) => format!("Estimated rows {rows}"),
                                    None => "Estimated rows — (not analyzed)".to_string(),
                                }),
                        )
                    },
                ),
        )
    }
}

impl Render for DdlView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let message = match &self.result {
            None => EmptyState::new("Writing the CREATE script…"),
            Some(Err(error)) => {
                EmptyState::new("Couldn’t write the DDL").description(error.to_string())
            }
            Some(Ok(ddl)) => {
                return self.script(ddl, theme).into_any_element();
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child(message)
            .when(self.result.is_some(), |body| {
                body.child(
                    Button::new("retry-ddl", "Retry")
                        .on_click(cx.listener(|view, _, _, cx| view.reload(cx))),
                )
            })
            .into_any_element()
    }
}

/// One numbered line of the script, with the highlights inside it.
type HighlightedLine = (usize, String, Vec<(Range<usize>, gpui::HighlightStyle)>);

/// The script line by line, numbered from one, each with the highlights that
/// fall inside it. Tokens are found once for the whole script, so a comment
/// that spans lines keeps its colour.
fn highlighted_lines(script: &str) -> Vec<HighlightedLine> {
    let highlights = sql_highlights(script);
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, line) in script.split('\n').enumerate() {
        let end = start + line.len();
        let inside = highlights
            .iter()
            .filter(|(range, _)| range.start < end && range.end > start)
            .map(|(range, style)| {
                (
                    range.start.max(start) - start..range.end.min(end) - start,
                    *style,
                )
            })
            .collect();
        lines.push((index + 1, line.to_string(), inside));
        start = end + 1;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coloured(lines: &[HighlightedLine], line: usize) -> Vec<String> {
        lines[line]
            .2
            .iter()
            .map(|(range, _)| lines[line].1[range.clone()].to_string())
            .collect()
    }

    #[test]
    fn every_line_is_numbered_and_keeps_only_its_own_highlights() {
        let lines = highlighted_lines("-- Table Definition\nCREATE TABLE t (\n    id integer\n);");
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].0, 1);
        assert_eq!(lines[1].1, "CREATE TABLE t (");
        assert_eq!(coloured(&lines, 1), ["CREATE", "TABLE"]);
        assert_eq!(coloured(&lines, 0), ["-- Table Definition"]);
    }

    #[test]
    fn a_comment_running_over_a_line_break_stays_coloured_on_both() {
        let lines = highlighted_lines("/* one\ntwo */ SELECT 1");
        assert_eq!(coloured(&lines, 0), ["/* one"]);
        assert_eq!(coloured(&lines, 1)[0], "two */");
        assert!(coloured(&lines, 1).contains(&"SELECT".to_string()));
    }
}
