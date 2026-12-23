//! The filter bar above a table's grid (design.md §3, §7).
//!
//! Each row is `[✓] column operator value [−] [+]`. Rows are edited freely and
//! nothing reloads until Apply (Enter in a value, or ⌘↵), so a half-typed
//! value never runs. Enabled rows join with AND. A row whose operator is
//! "raw SQL" has no column: its value is a condition used as written. ⌘I adds
//! a row after the one being typed in, and ⌘B turns that row on or off. The
//! bar knows what was applied last and shows "Applied" when the rows still
//! match it.

use gpui::{
    actions, anchored, deferred, div, prelude::*, px, svg, App, Context, ElementId, Entity,
    EventEmitter, Focusable, FontWeight, KeyBinding, Subscription, Window,
};

use crate::db::{Column, Condition, Operator};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;
use crate::ui::components::{Button, IconButton, Submitted, TextField};

/// Read the table again with these filters. They become applied on success.
pub struct ApplyFilters(pub Vec<Condition>);

const CONTEXT: &str = "FilterBar";

actions!(
    filter_bar,
    [AddFilterRow, ToggleFilterRow, ApplyEveryFilter]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-i", AddFilterRow, Some(CONTEXT)),
        KeyBinding::new("secondary-b", ToggleFilterRow, Some(CONTEXT)),
        KeyBinding::new("secondary-enter", ApplyEveryFilter, Some(CONTEXT)),
    ]);
}

/// Text-like columns default to "contains"; everything else to "=".
pub fn default_operator(type_name: &str) -> Operator {
    match type_name {
        "text" | "varchar" | "bpchar" | "name" | "citext" | "json" | "jsonb" | "xml" => {
            Operator::Contains
        }
        _ => Operator::Equals,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Column,
    Operator,
}

struct FilterRow {
    enabled: bool,
    column: usize,
    operator: Operator,
    value: Entity<TextField>,
    _submit: Subscription,
}

pub struct FilterBar {
    columns: Vec<Column>,
    rows: Vec<FilterRow>,
    applied: Vec<Condition>,
    applying: bool,
    /// The open dropdown: which row and which picker.
    picker: Option<(usize, Picker)>,
    /// Rows to show once the columns are known, from [`Self::show`].
    waiting: Option<Vec<Condition>>,
}

impl EventEmitter<ApplyFilters> for FilterBar {}

impl FilterBar {
    pub fn new() -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            applied: Vec::new(),
            applying: false,
            picker: None,
            waiting: None,
        }
    }

    pub fn set_columns(&mut self, columns: Vec<Column>, cx: &mut Context<Self>) {
        if self.columns != columns {
            for row in &mut self.rows {
                row.column = row.column.min(columns.len().saturating_sub(1));
            }
            self.columns = columns;
            if let Some(conditions) = self.waiting.take() {
                self.show(conditions, cx);
            }
            cx.notify();
        }
    }

    /// Replaces the rows with `conditions`, as if typed, such as a followed
    /// foreign key's `id = 2`. Before the columns are read, the rows wait for
    /// them. A condition on a column the table lacks is left out.
    pub fn show(&mut self, conditions: Vec<Condition>, cx: &mut Context<Self>) {
        if self.columns.is_empty() {
            self.waiting = Some(conditions);
            return;
        }
        self.rows = conditions
            .iter()
            .filter_map(|condition| {
                let column = self
                    .columns
                    .iter()
                    .position(|column| column.name == condition.column)?;
                let text = condition.value.clone();
                let value = cx.new(|cx| TextField::new("Value", cx).with_text(text));
                let _submit = cx.subscribe(&value, |bar, _, _: &Submitted, cx| bar.apply(cx));
                Some(FilterRow {
                    enabled: true,
                    column,
                    operator: condition.operator,
                    value,
                    _submit,
                })
            })
            .collect();
        self.picker = None;
        cx.notify();
    }

    pub fn set_applied(&mut self, applied: Vec<Condition>, cx: &mut Context<Self>) {
        self.applied = applied;
        cx.notify();
    }

    pub fn set_applying(&mut self, applying: bool, cx: &mut Context<Self>) {
        self.applying = applying;
        cx.notify();
    }

    /// ⌘F: adds the first row if there is none (on `column`, if given), then
    /// focuses the last row's value.
    pub fn open(&mut self, column: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.columns.is_empty() {
            return;
        }
        if self.rows.is_empty() {
            self.add_row(self.rows.len(), column.unwrap_or(0), window, cx);
        } else if let Some(row) = self.rows.last() {
            window.focus(&row.value.focus_handle(cx));
        }
    }

    fn add_row(&mut self, at: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let column = column.min(self.columns.len().saturating_sub(1));
        let operator = default_operator(&self.columns[column].type_name);
        let value = cx.new(|cx| TextField::new("Value", cx));
        let _submit = cx.subscribe(&value, |bar, _, _: &Submitted, cx| bar.apply(cx));
        window.focus(&value.focus_handle(cx));

        self.rows.insert(
            at,
            FilterRow {
                enabled: true,
                column,
                operator,
                value,
                _submit,
            },
        );
        self.picker = None;
        cx.notify();
    }

    /// The row whose value is being typed in.
    fn focused_row(&self, window: &Window, cx: &App) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| row.value.focus_handle(cx).is_focused(window))
    }

    /// ⌘I: a new row after the focused one, on the same column.
    fn add_after_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self
            .focused_row(window, cx)
            .map_or(self.rows.len(), |row| row + 1);
        let column = at
            .checked_sub(1)
            .and_then(|row| self.rows.get(row))
            .map_or(0, |row| row.column);
        self.add_row(at, column, window, cx);
    }

    /// ⌘B: turns the focused row on or off. Nothing reloads until Apply.
    fn toggle_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.focused_row(window, cx) {
            self.rows[row].enabled = !self.rows[row].enabled;
            cx.notify();
        }
    }

    fn remove_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.rows.len() {
            self.rows.remove(index);
        }
        self.picker = None;
        // Removing the last row closes the bar, so the rows it filtered come back.
        if self.rows.is_empty() {
            self.apply(cx);
        }
        cx.notify();
    }

    fn conditions(&self, cx: &App) -> Vec<Condition> {
        self.rows
            .iter()
            .filter(|row| row.enabled)
            .map(|row| Condition {
                column: self.columns[row.column].name.clone(),
                operator: row.operator,
                value: row.value.read(cx).text().to_string(),
            })
            .collect()
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        self.picker = None;
        let conditions = self.conditions(cx);
        if conditions != self.applied || self.applying {
            cx.emit(ApplyFilters(conditions));
        }
        cx.notify();
    }

    fn toggle_picker(&mut self, row: usize, picker: Picker, cx: &mut Context<Self>) {
        self.picker = if self.picker == Some((row, picker)) {
            None
        } else {
            Some((row, picker))
        };
        cx.notify();
    }

    fn pick(&mut self, row: usize, picker: Picker, index: usize, cx: &mut Context<Self>) {
        if let Some(filter) = self.rows.get_mut(row) {
            match picker {
                Picker::Column => {
                    // A new column gets that column's natural operator, unless
                    // the current one is a NULL check, which suits any column.
                    if filter.operator.takes_value() {
                        filter.operator = default_operator(&self.columns[index].type_name);
                    }
                    filter.column = index;
                }
                Picker::Operator => filter.operator = Operator::ALL[index],
            }
        }
        self.picker = None;
        cx.notify();
    }

    /// A dropdown trigger plus, when open, its list drawn above everything.
    fn select(
        &self,
        row: usize,
        picker: Picker,
        label: String,
        width: f32,
        items: Vec<(String, bool)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::default();
        let open = self.picker == Some((row, picker));
        let kind = match picker {
            Picker::Column => "column",
            Picker::Operator => "operator",
        };

        let menu = open.then(|| {
            let list = div()
                .id(ElementId::Name(format!("filter-{row}-{kind}-list").into()))
                .w(px(width.max(160.0)))
                // Every operator fits: 13 rows of 24px and the padding.
                .max_h(px(320.0))
                .overflow_y_scroll()
                .py(px(4.0))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .rounded(px(6.0))
                .occlude()
                .on_mouse_down_out(cx.listener(|bar, _, _, cx| {
                    bar.picker = None;
                    cx.notify();
                }))
                .children(
                    items
                        .into_iter()
                        .enumerate()
                        .map(|(index, (text, current))| {
                            div()
                                .id(ElementId::Name(
                                    format!("filter-{row}-{kind}-{index}").into(),
                                ))
                                .h(px(24.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .text_size(px(12.0))
                                .text_color(theme.text)
                                .when(current, |item| item.font_weight(FontWeight::SEMIBOLD))
                                .hover(move |style| {
                                    style.bg(theme.accent).text_color(theme.accent_text)
                                })
                                .on_click(cx.listener(move |bar, _, _, cx| {
                                    bar.pick(row, picker, index, cx)
                                }))
                                .child(text)
                        }),
                );

            // Anchored at the trigger's bottom-left, kept inside the window.
            div().absolute().top(px(30.0)).left_0().child(
                deferred(anchored().snap_to_window_with_margin(px(8.0)).child(list))
                    .with_priority(1),
            )
        });

        div()
            .id(ElementId::Name(format!("filter-{row}-{kind}").into()))
            .relative()
            .w(px(width))
            .h(px(28.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .px(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if open { theme.accent } else { theme.border })
            .bg(theme.surface)
            .hover(move |style| style.bg(theme.hover))
            .on_click(cx.listener(move |bar, _, _, cx| bar.toggle_picker(row, picker, cx)))
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(theme.text)
                    .child(label),
            )
            .child(
                svg()
                    .path(IconKind::ChevronDown.path(IconTone::Muted))
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(theme.text_muted),
            )
            .children(menu)
    }

    fn checkbox(
        &self,
        row: usize,
        enabled: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(ElementId::Name(format!("filter-{row}-enabled").into()))
            .size(px(16.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .border_1()
            .border_color(if enabled { theme.accent } else { theme.border })
            .bg(if enabled { theme.accent } else { theme.surface })
            .on_click(cx.listener(move |bar, _, _, cx| {
                if let Some(filter) = bar.rows.get_mut(row) {
                    filter.enabled = !filter.enabled;
                    cx.notify();
                }
            }))
            .when(enabled, |box_| {
                box_.child(
                    svg()
                        .path(IconKind::Check.path(IconTone::OnAccent))
                        .size(px(12.0))
                        .text_color(theme.accent_text),
                )
            })
    }
}

impl Render for FilterBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        if self.rows.is_empty() || self.columns.is_empty() {
            return div().into_any_element();
        }

        let up_to_date = self.conditions(cx) == self.applied && !self.applying;
        let last = self.rows.len() - 1;

        let rows: Vec<_> = (0..self.rows.len())
            .map(|index| {
                let row = &self.rows[index];
                let column = &self.columns[row.column];
                let column_items = self
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.name.clone(), i == row.column))
                    .collect();
                let operator_items = Operator::ALL
                    .iter()
                    .map(|op| (op.label().to_string(), *op == row.operator))
                    .collect();

                let raw = row.operator == Operator::RawSql;
                let value: gpui::AnyElement = if row.operator.takes_value() {
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(row.value.clone())
                        .into_any_element()
                } else {
                    div().flex_1().into_any_element()
                };

                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(!row.enabled, |line| line.opacity(0.55))
                    .child(self.checkbox(index, row.enabled, theme, cx))
                    // Raw SQL names its own columns.
                    .when(!raw, |line| {
                        line.child(self.select(
                            index,
                            Picker::Column,
                            column.name.clone(),
                            160.0,
                            column_items,
                            cx,
                        ))
                    })
                    .child(self.select(
                        index,
                        Picker::Operator,
                        row.operator.label().to_string(),
                        128.0,
                        operator_items,
                        cx,
                    ))
                    .child(value)
                    .child(
                        IconButton::new(
                            ElementId::Name(format!("filter-{index}-remove").into()),
                            IconKind::Minus,
                            "Remove filter",
                        )
                        .on_click(cx.listener(move |bar, _, _, cx| bar.remove_row(index, cx))),
                    )
                    .child(
                        IconButton::new(
                            ElementId::Name(format!("filter-{index}-add").into()),
                            IconKind::Plus,
                            "Add filter",
                        )
                        .on_click(cx.listener(
                            move |bar, _, window, cx| {
                                let column = bar.rows[index].column;
                                bar.add_row(index + 1, column, window, cx);
                            },
                        )),
                    )
                    // design.md §7: "Applied" once the grid shows these filters.
                    .child(
                        div()
                            .w(px(72.0))
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .when(index == last && up_to_date, |slot| {
                                slot.child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(theme.text_muted)
                                        .child("Applied"),
                                )
                            })
                            .when(index == last && !up_to_date, |slot| {
                                slot.child(
                                    Button::new("filter-apply", "Apply")
                                        .primary()
                                        .on_click(cx.listener(|bar, _, _, cx| bar.apply(cx))),
                                )
                            }),
                    )
            })
            .collect();

        div()
            .key_context(CONTEXT)
            .on_action(
                cx.listener(|bar, _: &AddFilterRow, window, cx| bar.add_after_focused(window, cx)),
            )
            .on_action(
                cx.listener(|bar, _: &ToggleFilterRow, window, cx| bar.toggle_focused(window, cx)),
            )
            .on_action(cx.listener(|bar, _: &ApplyEveryFilter, _, cx| bar.apply(cx)))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .px(px(8.0))
            .py(px(4.0))
            .bg(theme.surface_muted)
            .border_b_1()
            .border_color(theme.border)
            .children(rows)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn shown_filters_wait_for_the_columns_then_fill_the_rows(cx: &mut gpui::TestAppContext) {
        let bar = cx.new(|_| FilterBar::new());
        let by_id = Condition {
            column: "id".into(),
            operator: Operator::Equals,
            value: "2".into(),
        };
        let missing = Condition {
            column: "gone".into(),
            ..by_id.clone()
        };
        bar.update(cx, |bar, cx| bar.show(vec![by_id.clone(), missing], cx));
        bar.read_with(cx, |bar, _| assert!(bar.rows.is_empty()));

        let column = |name: &str| Column {
            name: name.into(),
            type_name: "int4".into(),
            sql_type: "integer".into(),
            primary_key: false,
        };
        bar.update(cx, |bar, cx| {
            bar.set_columns(vec![column("name"), column("id")], cx)
        });
        bar.read_with(cx, |bar, cx| {
            assert_eq!(
                bar.conditions(cx),
                [by_id],
                "the missing column is left out"
            );
            assert_eq!(bar.rows[0].column, 1);
        });
    }

    #[gpui::test]
    fn keys_add_toggle_and_apply_rows_including_raw_sql(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            super::super::bind_keys(cx);
            crate::ui::components::bind_text_field_keys(cx);
        });
        let (bar, cx) = cx.add_window_view(|_, _| FilterBar::new());
        let applied = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = applied.clone();
        let column = |name: &str, type_name: &str| Column {
            name: name.into(),
            type_name: type_name.into(),
            sql_type: type_name.into(),
            primary_key: false,
        };
        cx.update(|window, cx| {
            window.activate_window();
            cx.subscribe(&bar, move |_, event: &ApplyFilters, _| {
                seen.borrow_mut().push(event.0.clone())
            })
            .detach();
            bar.update(cx, |bar, cx| {
                bar.set_columns(vec![column("id", "int4"), column("note", "text")], cx);
                bar.open(None, window, cx);
            });
        });
        cx.simulate_input("9");
        // ⌘I: a second row, focused; ⌘B turns it off.
        cx.simulate_keystrokes("cmd-i");
        cx.simulate_input("ignored");
        cx.simulate_keystrokes("cmd-b");
        // ⌘I again, switched to raw SQL.
        cx.simulate_keystrokes("cmd-i");
        cx.update(|_, cx| {
            bar.update(cx, |bar, cx| {
                let raw = Operator::ALL
                    .iter()
                    .position(|op| *op == Operator::RawSql)
                    .unwrap();
                bar.pick(2, Picker::Operator, raw, cx);
            })
        });
        cx.simulate_input("id % 2 = 0");
        cx.simulate_keystrokes("cmd-enter");

        let rows = cx.update(|_, cx| {
            bar.read(cx)
                .rows
                .iter()
                .map(|row| (row.enabled, row.operator))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            rows,
            [
                (true, Operator::Equals),
                (false, Operator::Equals),
                (true, Operator::RawSql)
            ]
        );
        let applied = applied.borrow();
        assert_eq!(applied.len(), 1);
        let applied: Vec<(Operator, &str)> = applied[0]
            .iter()
            .map(|condition| (condition.operator, condition.value.as_str()))
            .collect();
        assert_eq!(
            applied,
            [(Operator::Equals, "9"), (Operator::RawSql, "id % 2 = 0")]
        );
    }

    #[test]
    fn text_columns_default_to_contains() {
        for type_name in ["text", "varchar", "jsonb"] {
            assert_eq!(
                default_operator(type_name),
                Operator::Contains,
                "{type_name}"
            );
        }
    }

    #[test]
    fn other_columns_default_to_equals() {
        for type_name in ["int4", "numeric", "timestamptz", "bool", "_text"] {
            assert_eq!(default_operator(type_name), Operator::Equals, "{type_name}");
        }
    }
}
