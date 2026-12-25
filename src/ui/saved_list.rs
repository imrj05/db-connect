//! The sidebar's Queries tab: the saved queries for the connected database,
//! by name.
//!
//! A click selects one; a double click or Enter opens it (in the tab it is
//! already open in, if any). Delete asks in the confirmation modal before it
//! removes the query; the SQL in an open tab stays there as an unsaved query.

use std::ops::Range;

use gpui::{
    actions, div, prelude::*, px, uniform_list, App, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, KeyBinding, MouseButton, ScrollStrategy, SharedString, Subscription,
    UniformListScrollHandle, Window,
};

use super::components::{Button, EmptyState};
use super::confirm::Request;
use super::sidebar::matches;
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
    /// Delete was pressed for saved query `id`: ask, then call [`SavedList::delete`].
    AskDelete(u64),
    /// Saved query `id` was deleted; tabs linked to it become unsaved.
    Deleted(u64),
}

/// The modal that asks before saved query `query` is deleted.
pub fn delete_request(query: &SavedQuery) -> Request {
    Request {
        title: format!("Delete \"{}\"?", query.name),
        message: format!(
            "The saved query is removed from {}'s Queries for good. \
             A tab that has it open keeps the SQL as an unsaved query.",
            query.database
        ),
        statements: Vec::new(),
        verb: "Delete query".to_string(),
        ..Default::default()
    }
}

/// The SQL's first non-blank line, for the row's second line.
fn first_line(sql: &str) -> &str {
    sql.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
}

pub struct SavedList {
    store: Entity<SavedQueries>,
    /// `(server, database)` the list shows.
    scope: (String, String),
    /// The sidebar search; blank shows them all.
    query: String,
    /// Ids in scope that match the search, in list order.
    visible: Vec<u64>,
    selected: Option<u64>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _observe_store: Subscription,
}

impl EventEmitter<SavedListEvent> for SavedList {}

impl Focusable for SavedList {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SavedList {
    pub fn new(
        store: Entity<SavedQueries>,
        scope: (String, String),
        cx: &mut Context<Self>,
    ) -> Self {
        let observe_store = cx.observe(&store, |view, _, cx| view.refresh(cx));
        let mut view = Self {
            store,
            scope,
            query: String::new(),
            visible: Vec::new(),
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _observe_store: observe_store,
        };
        view.refresh(cx);
        view
    }

    pub fn get<'a>(&self, id: u64, cx: &'a App) -> Option<&'a SavedQuery> {
        let (server, database) = &self.scope;
        self.store
            .read(cx)
            .get(id)
            .filter(|query| &query.server == server && &query.database == database)
    }

    /// The saved queries the list shows, in its order.
    pub fn in_scope<'a>(&self, cx: &'a App) -> Vec<&'a SavedQuery> {
        let (server, database) = &self.scope;
        self.store.read(cx).for_target(server, database)
    }

    /// Saves new SQL in the current scope and selects it.
    pub fn add(&mut self, name: &str, sql: &str, cx: &mut Context<Self>) -> u64 {
        let (server, database) = &self.scope;
        let id = self.store.update(cx, |store, cx| {
            let id = store.add(name, sql, server, database);
            cx.notify();
            id
        });
        self.selected = Some(id);
        id
    }

    pub fn update_sql(&mut self, id: u64, sql: &str, cx: &mut Context<Self>) -> bool {
        self.get(id, cx).is_some()
            && self.store.update(cx, |store, cx| {
                let updated = store.update_sql(id, sql);
                if updated {
                    cx.notify();
                }
                updated
            })
    }

    pub fn rename(&mut self, id: u64, name: &str, cx: &mut Context<Self>) -> bool {
        self.get(id, cx).is_some()
            && self.store.update(cx, |store, cx| {
                let renamed = store.rename(id, name);
                if renamed {
                    cx.notify();
                }
                renamed
            })
    }

    /// Shows only the queries whose name or SQL matches `query`.
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.query != query {
            self.query = query.to_string();
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let search = self.query.clone();
        self.visible = self
            .in_scope(cx)
            .into_iter()
            .filter(|query| matches(&search, &[&query.name, &query.sql]))
            .map(|query| query.id)
            .collect();
        if self
            .selected
            .is_some_and(|selected| !self.visible.contains(&selected))
        {
            self.selected = None;
        }
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(&id) = self.visible.get(index) {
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

    /// Asks the workspace to confirm deleting the selected query.
    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected {
            cx.emit(SavedListEvent::AskDelete(id));
        }
    }

    /// Deletes saved query `id`, once the person has confirmed it.
    pub fn delete(&mut self, id: u64, cx: &mut Context<Self>) {
        let removed = self.store.update(cx, |store, cx| {
            let removed = store.remove(id);
            if removed {
                cx.notify();
            }
            removed
        });
        if removed {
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
                let query = self.get(id, cx)?;
                let selected = self.selected == Some(id);
                // Filled while the list has focus, quieter when it doesn't.
                let (background, text, muted) = match (selected, focused) {
                    (true, true) => (
                        theme.selection_muted,
                        theme.sidebar_text,
                        theme.sidebar_text_muted,
                    ),
                    (true, false) => (
                        theme.sidebar_hover,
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
                        .rounded(px(6.0))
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

        if self.visible.is_empty() && !self.query.trim().is_empty() {
            return root.child(
                EmptyState::new("No matches")
                    .description("No saved query's name or SQL has those words.")
                    .on_sidebar(),
            );
        }
        if self.visible.is_empty() {
            let empty = EmptyState::new("No saved queries").description(format!(
                "Press {} in a query tab to save it here.",
                if cfg!(target_os = "macos") {
                    "⌘S"
                } else {
                    "Ctrl+S"
                }
            ));
            return root.child(empty.on_sidebar());
        }

        let count = match self.visible.len() {
            1 => "1 query".to_string(),
            count => format!("{count} queries"),
        };
        let has_selection = self.selected.is_some();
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
                        Button::new("delete-saved-query", "Delete")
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

    #[test]
    fn deleting_asks_with_the_name_and_a_verb() {
        let query = SavedQuery {
            id: 4,
            name: "Monthly totals".to_string(),
            sql: "select 1".to_string(),
            server: "me@localhost:5432".to_string(),
            database: "billing".to_string(),
        };
        let request = delete_request(&query);
        assert_eq!(request.title, "Delete \"Monthly totals\"?");
        assert!(request.message.contains("billing's Queries"));
        assert_eq!(request.verb, "Delete query");
    }

    #[gpui::test]
    fn search_matches_the_name_and_the_sql(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = cx.new(|_| SavedQueries::open(dir.path()));
        let scope = ("me@localhost:5432".to_string(), "billing".to_string());
        let list = cx.new(|cx| SavedList::new(store.clone(), scope, cx));
        let (monthly, unpaid) = list.update(cx, |list, cx| {
            (
                list.add("Monthly revenue", "select sum(total) from orders", cx),
                list.add("Unpaid", "select * from invoices where paid = false", cx),
            )
        });
        // Another database's query never shows.
        store.update(cx, |store, _| {
            store.add(
                "Monthly elsewhere",
                "select 1",
                "me@localhost:5432",
                "other",
            )
        });

        let shown = |query: &str, cx: &mut gpui::TestAppContext| {
            list.update(cx, |list, cx| {
                list.set_query(query, cx);
                list.visible.clone()
            })
        };
        assert_eq!(shown("", cx), [monthly, unpaid]);
        assert_eq!(shown("MONTHLY", cx), [monthly], "by name, ignoring case");
        assert_eq!(shown("invoices", cx), [unpaid], "by SQL");
        assert_eq!(
            shown("monthly orders", cx),
            [monthly],
            "name and SQL together"
        );
        assert!(shown("monthly invoices", cx).is_empty());
    }
}
