//! The sidebar's History tab (design.md §15): the queries that ran on this
//! connection, newest first.
//!
//! A click selects a run; a double click or Enter opens its SQL in a new query
//! tab. Nothing re-runs until ⌘↵ there, so opening an old `delete` is safe.

use std::ops::Range;

use gpui::{
    actions, div, prelude::*, px, uniform_list, App, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, KeyBinding, MouseButton, ScrollStrategy, SharedString, Subscription,
    UniformListScrollHandle, Window,
};

use super::components::{Button, EmptyState};
use super::confirm::Request;
use crate::query_log::{ago, now, QueryLog, QueryRecord};
use crate::theme::Theme;

actions!(query_history, [SelectPrevious, SelectNext, OpenSelected]);

const CONTEXT: &str = "QueryHistory";

/// Two lines: the SQL, then what happened.
const ROW_HEIGHT: f32 = 44.0;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("enter", OpenSelected, Some(CONTEXT)),
    ]);
}

/// Open this SQL in a new query tab.
pub struct OpenQuery(pub String);

/// Clear was pressed: ask, then call [`QueryHistory::clear`].
pub struct AskClear;

/// The modal that asks before `runs` runs on `database` leave the history.
pub fn clear_request(database: &str, runs: usize) -> Request {
    let what = match runs {
        1 => "1 run".to_string(),
        runs => format!("{} runs", super::grid::thousands(runs)),
    };
    Request {
        title: format!("Clear the history of {database}?"),
        message: format!(
            "{what} on {database} {} this Mac's history for good. \
             Saved queries and open tabs stay.",
            if runs == 1 { "leaves" } else { "leave" }
        ),
        statements: Vec::new(),
        verb: format!("Clear {what}"),
        ..Default::default()
    }
}

/// "12 rows · 4 ms · 5 min ago", or "Failed · …" when the server refused it.
pub fn record_detail(record: &QueryRecord, now: u64) -> String {
    let what = match (&record.error, record.rows) {
        (Some(_), _) => "Failed".to_string(),
        (None, Some(1)) => "1 row".to_string(),
        (None, Some(rows)) => format!("{} rows", super::grid::thousands(rows)),
        (None, None) => "Ran".to_string(),
    };
    format!(
        "{what} · {} ms · {}",
        record.elapsed_ms,
        ago(record.ran_at, now)
    )
}

pub struct QueryHistory {
    log: Entity<QueryLog>,
    /// `(server, database)` the list shows.
    scope: (String, String),
    /// Indices into the log's records that are in scope, newest first.
    visible: Vec<usize>,
    /// Index into `visible` and the selected run, since shared log indices shift.
    selected: Option<(usize, QueryRecord)>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _observe_log: Subscription,
}

impl EventEmitter<OpenQuery> for QueryHistory {}
impl EventEmitter<AskClear> for QueryHistory {}

impl Focusable for QueryHistory {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl QueryHistory {
    pub fn new(log: Entity<QueryLog>, scope: (String, String), cx: &mut Context<Self>) -> Self {
        let observe_log = cx.observe(&log, |view, _, cx| view.refilter(cx));
        let mut view = Self {
            log,
            scope,
            visible: Vec::new(),
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _observe_log: observe_log,
        };
        view.refilter(cx);
        view
    }

    /// What to ask before clearing this database's runs.
    pub fn clear_request(&self) -> Request {
        clear_request(&self.scope.1, self.visible.len())
    }

    /// Clears this database's runs, once the person has confirmed it.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let (server, database) = &self.scope;
        self.log.update(cx, |log, cx| {
            log.clear_target(server, database);
            cx.notify();
        });
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let (server, database) = &self.scope;
        let records = self.log.read(cx).records();
        self.visible = records
            .iter()
            .enumerate()
            .filter(|(_, record)| &record.server == server && &record.database == database)
            .map(|(index, _)| index)
            .collect();
        self.selected = self.selected.take().and_then(|(_, selected)| {
            let index = self.visible.iter().position(|&i| records[i] == selected)?;
            Some((index, selected))
        });
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(&record) = self.visible.get(index) {
            self.selected = Some((index, self.log.read(cx).records()[record].clone()));
            self.scroll.scroll_to_item(index, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.visible.is_empty() {
            return;
        }
        let next = match &self.selected {
            None => 0,
            Some((index, _)) => index
                .saturating_add_signed(delta)
                .min(self.visible.len() - 1),
        };
        self.select(next, cx);
    }

    fn index_of(&self, record: &QueryRecord, cx: &App) -> Option<usize> {
        let records = self.log.read(cx).records();
        self.visible
            .iter()
            .position(|&index| records.get(index) == Some(record))
    }

    fn open(&self, record: &QueryRecord, cx: &mut Context<Self>) {
        if self.index_of(record, cx).is_some() {
            cx.emit(OpenQuery(record.sql.clone()));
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
        let now = now();
        let records = self.log.read(cx).records();

        range
            .map(|index| {
                let record = &records[self.visible[index]];
                let selected = self.selected.as_ref().is_some_and(|(i, _)| *i == index);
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
                let detail_color = if record.failed() && !(selected && focused) {
                    theme.danger
                } else {
                    muted
                };
                let headline: SharedString = match record.headline() {
                    "" => "(blank)".into(),
                    line => line.to_string().into(),
                };

                // Another workspace's run can shift the shared history between
                // painting and clicking. Act on the displayed record, not its old index.
                let clicked = record.clone();
                let pressed = clicked.clone();
                div()
                    .id(ElementId::Name(format!("history-{index}").into()))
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
                            if let Some(index) = view.index_of(&pressed, cx) {
                                view.select(index, cx);
                            }
                        }),
                    )
                    .on_click(cx.listener(move |view, event: &gpui::ClickEvent, _, cx| {
                        if event.click_count() == 2 {
                            view.open(&clicked, cx);
                        }
                    }))
                    .child(
                        div()
                            .truncate()
                            .font_family("Menlo")
                            .text_size(px(12.0))
                            .text_color(text)
                            .child(headline),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(detail_color)
                            .child(record_detail(record, now)),
                    )
            })
            .collect()
    }
}

impl Render for QueryHistory {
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
            .on_action(cx.listener(|view, _: &OpenSelected, _, cx| {
                if let Some((_, record)) = &view.selected {
                    view.open(record, cx);
                }
            }));

        if self.visible.is_empty() {
            return root.child(
                EmptyState::new("No history yet")
                    .description("Queries you run on this database are listed here.")
                    .on_sidebar(),
            );
        }

        let count = match self.visible.len() {
            1 => "1 query".to_string(),
            count => format!("{count} queries"),
        };
        let header = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .pb(px(6.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.sidebar_text_muted)
                    .child(count),
            )
            .child(
                Button::new("clear-history", "Clear")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AskClear))),
            );

        let mut list = uniform_list(
            "query-history",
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
    fn clearing_asks_with_the_count() {
        let one = clear_request("billing", 1);
        assert_eq!(one.title, "Clear the history of billing?");
        assert_eq!(one.verb, "Clear 1 run");
        assert_eq!(clear_request("billing", 1200).verb, "Clear 1,200 runs");
        assert!(one.message.starts_with("1 run on billing leaves this Mac"));
    }

    fn record(rows: Option<usize>, error: Option<&str>) -> QueryRecord {
        QueryRecord {
            sql: "select 1".to_string(),
            server: "me@localhost:5432".to_string(),
            database: "app".to_string(),
            ran_at: 0,
            elapsed_ms: 7,
            rows,
            error: error.map(str::to_string),
        }
    }

    #[test]
    fn details_say_what_happened() {
        assert_eq!(
            record_detail(&record(Some(1_200), None), 30),
            "1,200 rows · 7 ms · just now"
        );
        assert_eq!(
            record_detail(&record(Some(1), None), 120),
            "1 row · 7 ms · 2 min ago"
        );
        assert_eq!(
            record_detail(&record(None, None), 0),
            "Ran · 7 ms · just now"
        );
        assert_eq!(
            record_detail(&record(None, Some("syntax error")), 0),
            "Failed · 7 ms · just now"
        );
    }
}
