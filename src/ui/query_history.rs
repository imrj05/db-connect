//! The sidebar's History tab (design.md §15): the queries that ran on this
//! connection, newest first, under a heading for each day, each with the time
//! it ran and its SQL in colour. The sidebar search keeps the runs whose SQL
//! has every word typed.
//!
//! A click selects a run; a double click or Enter opens its SQL in a new query
//! tab. Nothing re-runs until ⌘↵ there, so opening an old `delete` is safe.

use gpui::{
    actions, div, list, prelude::*, px, AnyElement, App, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, KeyBinding, ListAlignment, ListState, MouseButton,
    SharedString, StyledText, Subscription, Window,
};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::Timestamp;

use super::components::{sql_highlights, Button, EmptyState};
use super::confirm::Request;
use super::sidebar::matches;
use crate::query_log::{now, QueryLog, QueryRecord};
use crate::theme::Theme;

actions!(query_history, [SelectPrevious, SelectNext, OpenSelected]);

const CONTEXT: &str = "QueryHistory";

/// Two lines: the SQL, then what happened.
const ROW_HEIGHT: f32 = 44.0;
/// A day's heading.
const DAY_HEIGHT: f32 = 24.0;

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

/// "14:32 · 12 rows · 4 ms", or "14:32 · Failed · 4 ms" when the server
/// refused it. `clock` is when it ran, in local time.
pub fn record_detail(record: &QueryRecord, clock: &str) -> String {
    let what = match (&record.error, record.rows) {
        (Some(_), _) => "Failed".to_string(),
        (None, Some(1)) => "1 row".to_string(),
        (None, Some(rows)) => format!("{} rows", super::grid::thousands(rows)),
        (None, None) => "Ran".to_string(),
    };
    format!("{clock} · {what} · {} ms", record.elapsed_ms)
}

/// One line of the list: a day's heading, or a run (an index into the runs
/// shown).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Day(String),
    Run(usize),
}

/// The local date and time a run started, `ran_at` seconds after the epoch.
fn local(ran_at: u64, tz: &TimeZone) -> (Date, String) {
    let when = Timestamp::from_second(i64::try_from(ran_at).unwrap_or(i64::MAX))
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(tz.clone());
    (when.date(), when.strftime("%H:%M").to_string())
}

/// "Today", "Yesterday", "Monday 1 December" this year, else with the year.
pub fn day_label(day: Date, today: Date) -> String {
    if day == today {
        "Today".to_string()
    } else if today.yesterday().ok() == Some(day) {
        "Yesterday".to_string()
    } else if day.year() == today.year() {
        day.strftime("%A %-d %B").to_string()
    } else {
        day.strftime("%A %-d %B %Y").to_string()
    }
}

/// The lines for runs on `days` (newest first): a heading wherever the day
/// changes, then the runs of that day.
pub fn lines(days: &[Date], today: Date) -> Vec<Line> {
    let mut lines = Vec::with_capacity(days.len() + 4);
    let mut current = None;
    for (index, &day) in days.iter().enumerate() {
        if current != Some(day) {
            lines.push(Line::Day(day_label(day, today)));
            current = Some(day);
        }
        lines.push(Line::Run(index));
    }
    lines
}

pub struct QueryHistory {
    log: Entity<QueryLog>,
    /// `(server, database)` the list shows.
    scope: (String, String),
    /// The sidebar search; blank shows every run.
    query: String,
    /// Indices into the log's records that are in scope and match, newest first.
    visible: Vec<usize>,
    /// The local time each visible run started, `HH:MM`.
    clocks: Vec<String>,
    /// Day headings and runs, in list order.
    lines: Vec<Line>,
    /// Index into `visible` and the selected run, since shared log indices shift.
    selected: Option<(usize, QueryRecord)>,
    focus: FocusHandle,
    list: ListState,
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
            query: String::new(),
            visible: Vec::new(),
            clocks: Vec::new(),
            lines: Vec::new(),
            selected: None,
            focus: cx.focus_handle(),
            list: ListState::new(0, ListAlignment::Top, px(200.0)),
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

    /// Shows only the runs whose SQL has every word of `query`.
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.query != query {
            self.query = query.to_string();
            self.refilter(cx);
        }
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let (server, database) = &self.scope;
        let records = self.log.read(cx).records();
        self.visible = records
            .iter()
            .enumerate()
            .filter(|(_, record)| &record.server == server && &record.database == database)
            .filter(|(_, record)| matches(&self.query, &[&record.sql]))
            .map(|(index, _)| index)
            .collect();
        let tz = TimeZone::system();
        let (days, clocks): (Vec<Date>, Vec<String>) = self
            .visible
            .iter()
            .map(|&index| local(records[index].ran_at, &tz))
            .unzip();
        let today = local(now(), &tz).0;
        self.clocks = clocks;
        self.lines = lines(&days, today);
        self.list.reset(self.lines.len());
        self.selected = self.selected.take().and_then(|(_, selected)| {
            let index = self.visible.iter().position(|&i| records[i] == selected)?;
            Some((index, selected))
        });
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(&record) = self.visible.get(index) {
            self.selected = Some((index, self.log.read(cx).records()[record].clone()));
            if let Some(line) = self.lines.iter().position(|line| *line == Line::Run(index)) {
                self.list.scroll_to_reveal_item(line);
            }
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

    fn render_line(
        &mut self,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::default();
        let index = match self.lines.get(line) {
            Some(Line::Run(index)) => *index,
            Some(Line::Day(label)) => {
                return div()
                    .h(px(DAY_HEIGHT))
                    .px(px(8.0))
                    .pt(px(6.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.sidebar_text_muted)
                    .child(label.clone())
                    .into_any_element();
            }
            None => return div().into_any_element(),
        };
        let focused = self.focus.is_focused(window);
        let records = self.log.read(cx).records();
        let record = &records[self.visible[index]];
        let selected = self.selected.as_ref().is_some_and(|(i, _)| *i == index);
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
        let detail_color = if record.failed() && !(selected && focused) {
            theme.danger
        } else {
            muted
        };
        // Coloured like the editor, except on the accent, where colours would
        // fight it.
        let headline = match record.headline() {
            "" => StyledText::new(SharedString::from("(blank)")),
            line if selected && focused => StyledText::new(SharedString::from(line.to_string())),
            line => StyledText::new(SharedString::from(line.to_string()))
                .with_highlights(sql_highlights(line)),
        };
        let clock = self.clocks.get(index).map_or("", String::as_str);
        let detail = record_detail(record, clock);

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
            .rounded(px(6.0))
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
                    .child(detail),
            )
            .into_any_element()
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

        if self.visible.is_empty() && !self.query.trim().is_empty() {
            return root.child(
                EmptyState::new("No matches")
                    .description("No query run here has those words.")
                    .on_sidebar(),
            );
        }
        if self.visible.is_empty() {
            let empty = if crate::settings::current(cx).record_query_history {
                EmptyState::new("No history yet")
                    .description("Queries you run on this database are listed here.")
            } else {
                EmptyState::new("Query history is off")
                    .description("Turn it on in Settings > Security.")
            };
            return root.child(empty.on_sidebar());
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

        let list = list(self.list.clone(), cx.processor(Self::render_line))
            .flex_1()
            .min_h(px(0.0));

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
    fn details_say_when_and_what_happened() {
        assert_eq!(
            record_detail(&record(Some(1_200), None), "14:32"),
            "14:32 · 1,200 rows · 7 ms"
        );
        assert_eq!(
            record_detail(&record(Some(1), None), "09:05"),
            "09:05 · 1 row · 7 ms"
        );
        assert_eq!(
            record_detail(&record(None, None), "00:00"),
            "00:00 · Ran · 7 ms"
        );
        assert_eq!(
            record_detail(&record(None, Some("syntax error")), "23:59"),
            "23:59 · Failed · 7 ms"
        );
    }

    #[test]
    fn times_are_local() {
        // 2026-12-06 23:30 UTC is already 04:30 on the 7th at +05:00.
        let ran_at = 1_796_599_800;
        let utc = local(ran_at, &TimeZone::UTC);
        assert_eq!(utc, (jiff::civil::date(2026, 12, 6), "23:30".to_string()));
        let east = local(ran_at, &TimeZone::fixed(jiff::tz::offset(5)));
        assert_eq!(east, (jiff::civil::date(2026, 12, 7), "04:30".to_string()));
    }

    #[test]
    fn days_are_named_from_today() {
        let today = jiff::civil::date(2026, 12, 7);
        assert_eq!(day_label(today, today), "Today");
        assert_eq!(
            day_label(jiff::civil::date(2026, 12, 6), today),
            "Yesterday"
        );
        assert_eq!(
            day_label(jiff::civil::date(2026, 12, 1), today),
            "Tuesday 1 December"
        );
        assert_eq!(
            day_label(jiff::civil::date(2025, 11, 30), today),
            "Sunday 30 November 2025"
        );
    }

    #[test]
    fn each_day_gets_one_heading_above_its_runs() {
        let today = jiff::civil::date(2026, 12, 7);
        let yesterday = jiff::civil::date(2026, 12, 6);
        assert_eq!(
            lines(&[today, today, yesterday], today),
            [
                Line::Day("Today".into()),
                Line::Run(0),
                Line::Run(1),
                Line::Day("Yesterday".into()),
                Line::Run(2),
            ]
        );
        assert!(lines(&[], today).is_empty());
    }
}
