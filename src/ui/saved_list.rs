//! The sidebar's Queries tab: the saved queries for the connected database,
//! by name.
//!
//! A click selects one; a double click or Enter opens it (in the tab it is
//! already open in, if any). Delete asks once more before it removes the
//! query; the SQL in an open tab stays there as an unsaved query.

use std::ops::Range;

use gpui::{
    actions, div, prelude::*, px, uniform_list, App, Context, ElementId, EventEmitter, FocusHandle,
    Focusable, KeyBinding, MouseButton, ScrollStrategy, SharedString, UniformListScrollHandle,
    Window,
};

use super::components::{Button, EmptyState};
use crate::saved_queries::{SavedQueries, SavedQuery};
use crate::theme::Theme;

actions!(saved_list, [SelectPrevious, SelectNext, OpenSelected]);

const CONTEXT: &str = "SavedQueries";

/// Two lines: the name, then the SQL's first line.
const ROW_HEIGHT: f32 = 44.0;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("enter", OpenSelected, Some(CONTEXT)),
    ]);
}

/// What the list asks the workspace to do.
pub enum SavedListEvent {
    /// Open saved query `id` (or bring its tab to the front).
    Open(u64),
    /// Saved query `id` was deleted; tabs linked to it become unsaved.
    Deleted(u64),
}

/// The SQL's first non-blank line, for the row's second line.
fn first_line(sql: &str) -> &str {
    sql.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
}

pub struct SavedList {
    store: SavedQueries,
    /// `(server, database)` the list shows; `None` shows nothing.
    scope: Option<(String, String)>,
    /// Ids in scope, in list order.
    visible: Vec<u64>,
    selected: Option<u64>,
    /// Delete was pressed once for the selected query; the next press deletes.
    confirming_delete: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<SavedListEvent> for SavedList {}

impl Focusable for SavedList {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SavedList {
    pub fn new(store: SavedQueries, cx: &mut Context<Self>) -> Self {
        Self {
            store,
            scope: None,
            visible: Vec::new(),
            selected: None,
            confirming_delete: false,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn get(&self, id: u64) -> Option<&SavedQuery> {
        self.store.get(id)
    }

    /// The saved queries the list shows, in its order.
    pub fn in_scope(&self) -> Vec<&SavedQuery> {
        self.visible
            .iter()
            .filter_map(|&id| self.store.get(id))
            .collect()
    }

    /// Shows the queries saved for `server` / `database`.
    pub fn set_scope(&mut self, scope: Option<(String, String)>, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.selected = None;
            self.refresh(cx);
        }
    }

    /// Saves new SQL in the current scope and selects it. `None` when not
    /// connected.
    pub fn add(&mut self, name: &str, sql: &str, cx: &mut Context<Self>) -> Option<u64> {
        let (server, database) = self.scope.clone()?;
        let id = self.store.add(name, sql, &server, &database);
        self.selected = Some(id);
        self.refresh(cx);
        Some(id)
    }

    pub fn update_sql(&mut self, id: u64, sql: &str, cx: &mut Context<Self>) -> bool {
        let updated = self.store.update_sql(id, sql);
        self.refresh(cx);
        updated
    }

    pub fn rename(&mut self, id: u64, name: &str, cx: &mut Context<Self>) -> bool {
        let renamed = self.store.rename(id, name);
        self.refresh(cx);
        renamed
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.visible = match &self.scope {
            None => Vec::new(),
            Some((server, database)) => self
                .store
                .for_target(server, database)
                .iter()
                .map(|query| query.id)
                .collect(),
        };
        if self
            .selected
            .is_some_and(|selected| !self.visible.contains(&selected))
        {
            self.selected = None;
        }
        self.confirming_delete = false;
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(&id) = self.visible.get(index) {
            if self.selected != Some(id) {
                self.confirming_delete = false;
            }
            self.selected = Some(id);
            self.scroll.scroll_to_item(index, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn selected_index(&self) -> Option<usize> {
        self.selected
            .and_then(|id| self.visible.iter().position(|&visible| visible == id))
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.visible.is_empty() {
            return;
        }
        let next = match self.selected_index() {
            None => 0,
            Some(index) => index
                .saturating_add_signed(delta)
                .min(self.visible.len() - 1),
        };
        self.select(next, cx);
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected {
            cx.emit(SavedListEvent::Open(id));
        }
    }

    /// The first press asks; the second deletes.
    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected else {
            return;
        };
        if !self.confirming_delete {
            self.confirming_delete = true;
            cx.notify();
            return;
        }
        if self.store.remove(id) {
            self.refresh(cx);
            cx.emit(SavedListEvent::Deleted(id));
        }
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement> {
        let theme = Theme::default();
        let focused = self.focus.is_focused(window);

        range
            .filter_map(|index| {
                let id = self.visible[index];
                let query = self.store.get(id)?;
                let selected = self.selected == Some(id);
                // Accent while the list has focus, quieter when it doesn't.
                let (background, text, muted) = match (selected, focused) {
                    (true, true) => (theme.accent, theme.accent_text, theme.accent_text),
                    (true, false) => (
                        theme.selection_muted,
                        theme.sidebar_text,
                        theme.sidebar_text_muted,
                    ),
                    _ => (theme.sidebar, theme.sidebar_text, theme.sidebar_text_muted),
                };
                let sql: SharedString = match first_line(&query.sql) {
                    "" => "(blank)".into(),
                    line => line.to_string().into(),
                };

                Some(
                    div()
                        .id(ElementId::Name(format!("saved-query-{id}").into()))
                        .h(px(ROW_HEIGHT))
                        .px(px(8.0))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(px(2.0))
                        .rounded(px(4.0))
                        .bg(background)
                        .when(!selected, |row| {
                            row.hover(move |style| style.bg(theme.sidebar_hover))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, window, cx| {
                                window.focus(&view.focus);
                                view.select(index, cx);
                            }),
                        )
                        .on_click(cx.listener(move |_, event: &gpui::ClickEvent, _, cx| {
                            if event.click_count() == 2 {
                                cx.emit(SavedListEvent::Open(id));
                            }
                        }))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(text)
                                .child(query.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .font_family("Menlo")
                                .text_size(px(11.0))
                                .text_color(muted)
                                .child(sql),
                        ),
                )
            })
            .collect()
    }
}

impl Render for SavedList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();

        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|view, _: &SelectPrevious, _, cx| view.step(-1, cx)))
            .on_action(cx.listener(|view, _: &SelectNext, _, cx| view.step(1, cx)))
            .on_action(cx.listener(|view, _: &OpenSelected, _, cx| view.open_selected(cx)));

        if self.visible.is_empty() {
            let empty = match self.scope {
                None => EmptyState::new("Not connected")
                    .description("Connect to see the queries saved there."),
                Some(_) => EmptyState::new("No saved queries").description(format!(
                    "Press {} in a query tab to save it here.",
                    if cfg!(target_os = "macos") {
                        "⌘S"
                    } else {
                        "Ctrl+S"
                    }
                )),
            };
            return root.child(empty.on_sidebar());
        }

        let count = match self.visible.len() {
            1 => "1 query".to_string(),
            count => format!("{count} queries"),
        };
        let has_selection = self.selected.is_some();
        let delete_label = if self.confirming_delete {
            "Confirm delete"
        } else {
            "Delete"
        };
        let header = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pb(px(6.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.sidebar_text_muted)
                    .child(count),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        Button::new("open-saved-query", "Open")
                            .disabled(!has_selection)
                            .on_click(cx.listener(|view, _, _, cx| view.open_selected(cx))),
                    )
                    .child(
                        Button::new("delete-saved-query", delete_label)
                            .disabled(!has_selection)
                            .on_click(cx.listener(|view, _, _, cx| view.delete_selected(cx))),
                    ),
            );

        let mut list = uniform_list(
            "saved-queries",
            self.visible.len(),
            cx.processor(Self::render_rows),
        )
        .track_scroll(self.scroll.clone())
        .flex_1()
        .min_h(px(0.0));
        list.style().restrict_scroll_to_axis = Some(true);

        root.child(header).child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_show_the_first_real_line() {
        assert_eq!(first_line("\n  select *\nfrom t"), "select *");
        assert_eq!(first_line(""), "");
    }
}
