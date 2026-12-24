//! A SQL query tab (design.md §3 "Views inside a tab", §15): the editor above,
//! a run bar, and the last result below.
//!
//! ⌘↵ runs the selection if there is one, otherwise the statement under the
//! caret; ⇧⌘↵ runs every statement. Each statement runs alone (see
//! `db/query.rs`). How writes go depends on the connection's environment
//! (design.md §10, [`WriteGuard`]): on local and development databases they
//! commit; elsewhere a run starts read-only, and a statement the server
//! refuses as a write waits for confirmation (staging, unlocked production)
//! or is refused (production, locked).
//!
//! ⌘S saves the query: the first time it asks for a name in the run bar, after
//! that it updates the saved SQL. The workspace owns the saved queries; this
//! view asks with [`SaveRequest`] and is told the result with `set_saved`.

use gpui::{
    actions, anchored, deferred, div, prelude::*, px, relative, svg, App, Context, Entity,
    EventEmitter, Focusable, FontWeight, KeyBinding, SharedString, Subscription, Task, Window,
};

use std::rc::Rc;

use super::chart_view::{series_color, ChartPlot};
use super::components::{
    Button, Cancelled, CodeEditor, IconButton, Join, SearchField, Submitted, TextField,
};
use super::confirm::Request;
use super::grid::ResultGrid;
use crate::chart::{self, ChartKind};
use crate::db::{self, Access, Connection};
use crate::icons::{IconKind, IconTone};
use crate::profiles::{Environment, WriteGuard};
use crate::result_pages;
use crate::saved_queries::suggested_name;
use crate::sql::{complete, statement_at, statement_span, statements, Catalog};
use crate::sql::{unbounded_write, UnboundedWrite};
use crate::theme::Theme;

actions!(query, [RunCurrent, RunAll, CancelRun, Save, FormatSql]);

const CONTEXT: &str = "QueryView";

pub fn bind_keys(cx: &mut App) {
    let key = |id: &str| crate::keymap::keystroke_for(cx, id);
    let bindings = [
        KeyBinding::new(&key("run-current"), RunCurrent, Some(CONTEXT)),
        KeyBinding::new(&key("run-all"), RunAll, Some(CONTEXT)),
        KeyBinding::new(&key("format-sql"), FormatSql, Some(CONTEXT)),
        KeyBinding::new(&key("cancel-run"), CancelRun, Some(CONTEXT)),
        KeyBinding::new(&key("save-query"), Save, Some(CONTEXT)),
    ];
    cx.bind_keys(bindings);
}

pub(crate) fn shortcut(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// The statements a run sends: with `all`, every statement; otherwise the
/// ones inside a non-empty selection, or the one under the caret.
pub fn pieces_to_run(
    text: &str,
    selection: std::ops::Range<usize>,
    cursor: usize,
    all: bool,
) -> Vec<String> {
    if all {
        return statements(text)
            .into_iter()
            .map(|range| text[range].to_string())
            .collect();
    }
    if !selection.is_empty() {
        let selected = &text[selection];
        return statements(selected)
            .into_iter()
            .map(|range| selected[range].to_string())
            .collect();
    }
    statement_at(text, cursor)
        .map(|range| vec![text[range].to_string()])
        .unwrap_or_default()
}

/// Completion for the editor: the engine reads only the statement around the
/// caret, so tables named in other statements don't leak into its scope.
fn completion_source(catalog: Rc<Catalog>) -> super::components::CompletionSource {
    Rc::new(move |text: &str, cursor: usize| {
        let span = statement_span(text, cursor);
        complete(&catalog, &text[span.clone()], cursor - span.start)
    })
}

/// The run bar's account of a finished run.
/// `changed` is the rows the last statement reported as affected, for one
/// that returned no rows (an `update`, a `delete`).
pub fn outcome_text(
    rows: Option<(usize, bool)>,
    statements: usize,
    changed: u64,
    elapsed_ms: u128,
) -> String {
    let what = match rows {
        Some((count, true)) => format!("First {} rows", super::grid::thousands(count)),
        Some((1, false)) => "1 row".to_string(),
        Some((count, false)) => format!("{} rows", super::grid::thousands(count)),
        None if statements == 1 && changed == 1 => "1 row changed".to_string(),
        None if statements == 1 && changed > 1 => {
            format!("{} rows changed", super::grid::thousands(changed as usize))
        }
        None if statements == 1 => "Statement ran".to_string(),
        None => format!("{statements} statements ran"),
    };
    format!("{what} · {elapsed_ms} ms")
}

/// How many rows of each result the editor reads. The SQL is never
/// rewritten: a statement with its own `LIMIT` returns what it asks for, and
/// one that returns more stops being read at the limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowLimit {
    None,
    Hundred,
    #[default]
    Thousand,
    TenThousand,
}

impl RowLimit {
    pub const ALL: [RowLimit; 4] = [Self::None, Self::Hundred, Self::Thousand, Self::TenThousand];

    /// The most rows read from one result.
    pub fn rows(self) -> usize {
        match self {
            Self::None => usize::MAX,
            Self::Hundred => 100,
            Self::Thousand => 1_000,
            Self::TenThousand => 10_000,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No limit",
            Self::Hundred => "100 rows",
            Self::Thousand => "1,000 rows",
            Self::TenThousand => "10,000 rows",
        }
    }

    /// As `workspace.json` keeps it: 0 for no limit.
    pub fn saved(self) -> usize {
        match self {
            Self::None => 0,
            limit => limit.rows(),
        }
    }

    /// A saved value back; anything unknown is the default.
    pub fn from_saved(rows: usize) -> Self {
        Self::ALL
            .into_iter()
            .find(|limit| limit.saved() == rows)
            .unwrap_or_default()
    }
}

/// The person picked another limit; the workspace saves it and gives it to
/// every query tab.
pub struct RowLimitChosen(pub RowLimit);

/// Which part of a query tab's results shows: the rows, or a line per
/// statement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResultsPane {
    #[default]
    Data,
    Message,
    Chart,
}

/// How one statement went, as the Message view writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineOutcome {
    Rows(usize),
    Changed(u64),
    Ran,
    Failed(String),
    /// After a failure, or a write that was refused or declined.
    NotRun,
}

/// One line of the Message view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageLine {
    pub sql: String,
    pub outcome: LineOutcome,
    /// None for a statement that was not run.
    pub elapsed_ms: Option<u128>,
}

impl MessageLine {
    fn not_run(sql: &str) -> Self {
        Self {
            sql: sql.trim().to_string(),
            outcome: LineOutcome::NotRun,
            elapsed_ms: None,
        }
    }

    /// The status column: "3 rows", "1 row changed", "Not run".
    pub fn status(&self) -> String {
        let rows = |count: usize, noun: &str| match count {
            1 => format!("1 {noun}"),
            count => format!("{} {noun}s", super::grid::thousands(count)),
        };
        match &self.outcome {
            LineOutcome::Rows(count) => rows(*count, "row"),
            LineOutcome::Changed(count) => format!("{} changed", rows(*count as usize, "row")),
            LineOutcome::Ran => "OK".to_string(),
            LineOutcome::Failed(message) => message.clone(),
            LineOutcome::NotRun => "Not run".to_string(),
        }
    }
}

/// A line per statement in `sent`: what ran, from `steps`, then "Not run" for
/// the statements after them.
pub fn message_lines(steps: &[db::StatementOutcome], sent: &[String]) -> Vec<MessageLine> {
    let ran = steps.iter().map(|step| MessageLine {
        sql: step.sql.clone(),
        outcome: match (&step.error, step.rows) {
            (Some(error), _) => LineOutcome::Failed(error.clone()),
            (None, Some(rows)) => LineOutcome::Rows(rows),
            (None, None) if step.rows_affected > 0 => LineOutcome::Changed(step.rows_affected),
            (None, None) => LineOutcome::Ran,
        },
        elapsed_ms: Some(step.elapsed.as_millis()),
    });
    let rest = sent
        .iter()
        .skip(steps.len())
        .map(|sql| MessageLine::not_run(sql));
    ran.chain(rest).collect()
}

/// A run finished, for the query history. The workspace adds where it ran.
#[derive(Clone, Debug)]
pub struct QueryRan {
    /// The statements that were sent, each ending in `;`.
    pub sql: String,
    pub elapsed_ms: u64,
    pub rows: Option<usize>,
    pub error: Option<String>,
}

/// The text a run records: what was sent, one statement after another.
pub fn sent_text(pieces: &[String]) -> String {
    pieces
        .iter()
        .map(|piece| format!("{};", piece.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Asks the workspace to change the saved queries for this tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveRequest {
    /// Save this tab's SQL as a new query called `name`.
    New { name: String, sql: String },
    /// Save this tab's SQL over saved query `id`.
    Update { id: u64, sql: String },
    /// Rename saved query `id`.
    Rename { id: u64, name: String },
}

/// The saved query a tab is linked to, as last saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub id: u64,
    pub name: String,
    pub sql: String,
}

/// What the run bar's name field is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    New,
    Rename(u64),
}

/// The footer's search: the field, and where its text was found among every
/// row read.
struct ResultSearch {
    field: Entity<SearchField>,
    /// The text the matches were found for.
    query: String,
    /// (row, column) across all pages, in reading order.
    matches: Vec<(usize, usize)>,
    /// Which match is selected.
    at: Option<usize>,
    _subscriptions: [Subscription; 3],
}

struct NameField {
    field: Entity<TextField>,
    naming: Naming,
    _subscriptions: [Subscription; 2],
}

enum Status {
    Idle,
    Running,
    Cancelling,
    Cancelled,
    Done(String),
    Failed(String),
    /// A statement writes; it and the rest wait for the person to confirm.
    Confirm(PendingWrite),
    /// A statement writes, and the window's production lock is closed.
    Locked {
        statement: usize,
        total: usize,
    },
    /// The person chose not to run a write.
    NotRun,
}

/// A run held back at a statement that writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingWrite {
    /// The statement that writes and those after it.
    pub pieces: Vec<String>,
    /// 1-based, among the statements of the run.
    pub statement: usize,
    pub total: usize,
    /// The whole run, only if history was enabled when Run was pressed.
    pub history_sql: Option<String>,
    /// Held before anything ran, because a statement changes every row.
    pub unbounded: Option<UnboundedWrite>,
}

/// "This statement writes to app", or "Statement 2 of 3 writes to app".
pub fn writes_heading(statement: usize, total: usize, database: &str) -> String {
    if total > 1 {
        format!("Statement {statement} of {total} writes to {database}")
    } else {
        format!("This statement writes to {database}")
    }
}

/// Why the confirmation asks, and what confirming does.
pub fn confirm_text(
    environment: Environment,
    database: &str,
    after_others: bool,
    remaining: usize,
) -> String {
    let what = match environment {
        Environment::Production => {
            format!("{database} is a production database, unlocked in this window.")
        }
        other => format!("{database} is a {} database.", other.label().to_lowercase()),
    };
    let before = if after_others {
        " The statements before it ran read-only."
    } else {
        ""
    };
    let these = if remaining > 1 {
        format!("these {remaining} statements, in order")
    } else {
        "it".to_string()
    };
    format!("{what}{before} Nothing has been written yet. Running commits {these}.")
}

/// The modal that asks before a run with an UPDATE or DELETE without WHERE:
/// it names the table, and its verb says what happens to the rows.
pub fn unbounded_request(
    environment: Environment,
    database: &str,
    pending: &PendingWrite,
    write: &UnboundedWrite,
) -> Request {
    let (does, verb) = match write.verb {
        "DELETE" => ("deletes", "Delete every row"),
        _ => ("updates", "Update every row"),
    };
    let these = if pending.pieces.len() > 1 {
        format!("these {} statements, in order", pending.pieces.len())
    } else {
        "it".to_string()
    };
    Request {
        title: format!("This {does} every row of {}", write.table),
        message: format!(
            "The {} has no WHERE clause, so it applies to all of {} in {database}, a {} \
             database. Nothing has run yet. Running commits {these}.",
            write.verb,
            write.table,
            environment.label().to_lowercase(),
        ),
        statements: pending.pieces.clone(),
        verb: verb.to_string(),
        copy: true,
        blocked: None,
    }
}

/// The modal that asks before a held write runs: every statement left.
pub fn write_request(environment: Environment, database: &str, pending: &PendingWrite) -> Request {
    if let Some(write) = &pending.unbounded {
        return unbounded_request(environment, database, pending, write);
    }
    Request {
        title: writes_heading(pending.statement, pending.total, database),
        message: confirm_text(
            environment,
            database,
            pending.statement > 1,
            pending.pieces.len(),
        ),
        statements: pending.pieces.clone(),
        verb: format!("Run on {database}"),
        copy: true,
        blocked: None,
    }
}

/// A write is waiting for the person to confirm it; the workspace asks.
pub struct WriteHeld;

/// The transaction mode a run starts in under `guard`.
pub fn first_access(guard: WriteGuard) -> Access {
    match guard {
        WriteGuard::Allowed => Access::ReadWrite,
        WriteGuard::Confirm | WriteGuard::Locked => Access::ReadOnly,
    }
}

pub struct QueryView {
    connection: Connection,
    /// The connection's environment and whether this window's production
    /// lock is open: together, how writes are guarded. The workspace keeps
    /// `unlocked` current.
    environment: Environment,
    unlocked: bool,
    /// The database's name, for the confirmation.
    database: String,
    editor: Entity<CodeEditor>,
    results: Entity<ResultGrid>,
    status: Status,
    saved: Option<Saved>,
    /// Shown in the run bar while asking for a name.
    name_field: Option<NameField>,
    run_handle: Option<db::ReadHandle>,
    /// The Run button's menu: Run Current and Run All.
    run_menu: bool,
    limit: RowLimit,
    /// The status line's limit pop-up.
    limit_menu: bool,
    /// The last run, a line per statement.
    messages: Vec<MessageLine>,
    /// Every row read from the last result; the grid shows one page.
    result: Option<db::RowSet>,
    export_sql: Option<String>,
    result_page: usize,
    /// The Chart view's x column, y columns and kind.
    chart_x: usize,
    chart_ys: Vec<usize>,
    chart_kind: ChartKind,
    search: Option<ResultSearch>,
    pane: ResultsPane,
    _run: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl QueryView {
    pub fn new(
        connection: Connection,
        catalog: Rc<Catalog>,
        environment: Environment,
        unlocked: bool,
        database: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            CodeEditor::new(
                "Write SQL here. ⌘↵ runs the statement under the caret, ⇧⌘↵ runs them all.",
                cx,
            )
        });
        editor.update(cx, |editor, cx| {
            editor.set_completion_source(completion_source(catalog), cx)
        });
        let results = cx.new(ResultGrid::new);
        results.update(cx, |grid, cx| {
            grid.set_empty_text("The statement returned no rows.", cx)
        });
        let _subscriptions = vec![
            // The caret readout and the footer follow these.
            cx.observe(&editor, |_, _, cx| cx.notify()),
            cx.observe(&results, |_, _, cx| cx.notify()),
        ];

        Self {
            connection,
            environment,
            unlocked,
            database,
            editor,
            results,
            status: Status::Idle,
            saved: None,
            name_field: None,
            run_handle: None,
            run_menu: false,
            limit: RowLimit::default(),
            limit_menu: false,
            messages: Vec::new(),
            result: None,
            export_sql: None,
            result_page: 0,
            chart_x: 0,
            chart_ys: Vec::new(),
            chart_kind: ChartKind::default(),
            search: None,
            pane: ResultsPane::Data,
            _run: None,
            _subscriptions,
        }
    }

    #[cfg(test)]
    pub fn row_limit(&self) -> RowLimit {
        self.limit
    }

    /// The limit the workspace keeps; it takes effect at the next run.
    pub fn set_row_limit(&mut self, limit: RowLimit, cx: &mut Context<Self>) {
        self.limit = limit;
        cx.notify();
    }

    fn toggle_limit_menu(&mut self, cx: &mut Context<Self>) {
        self.limit_menu = !self.limit_menu;
        cx.notify();
    }

    fn choose_limit(&mut self, limit: RowLimit, cx: &mut Context<Self>) {
        self.limit_menu = false;
        self.limit = limit;
        cx.emit(RowLimitChosen(limit));
        cx.notify();
    }

    /// The limit pop-up: each choice, the current one ticked.
    fn limit_menu(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = div()
            .id("limit-menu")
            .min_w(px(140.0))
            .p(px(4.0))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(6.0))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                view.limit_menu = false;
                cx.notify();
            }))
            .children(RowLimit::ALL.into_iter().map(|limit| {
                let chosen = limit == self.limit;
                let label = limit.label();
                div()
                    .id(label)
                    .debug_selector(move || format!("limit {label}"))
                    .h(px(26.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(4.0))
                    .text_size(px(12.0))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.accent).text_color(theme.accent_text))
                    .on_click(cx.listener(move |view, _, _, cx| view.choose_limit(limit, cx)))
                    .child(div().w(px(12.0)).when(chosen, |mark| {
                        mark.child(
                            svg()
                                .path(IconKind::Check.path(IconTone::Primary))
                                .size(px(12.0))
                                .text_color(theme.text),
                        )
                    }))
                    .child(label)
            }));
        div().absolute().top(px(32.0)).right_0().child(
            deferred(
                anchored()
                    .anchor(gpui::Corner::TopRight)
                    .snap_to_window_with_margin(px(8.0))
                    .child(menu),
            )
            .with_priority(1),
        )
    }

    /// ⌘I: beautifies the selection, or the whole editor.
    pub fn format_sql(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| editor.format_sql(cx));
    }

    /// Keeps `result` and shows its first page.
    fn show_result(&mut self, result: Option<db::RowSet>, cx: &mut Context<Self>) {
        // Other columns: pick the chart's axes again. The x-axis starts on the
        // first column that isn't a number, such as a date or a name.
        let names = |set: &Option<db::RowSet>| {
            set.as_ref().map(|set| {
                set.columns
                    .iter()
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>()
            })
        };
        if names(&result) != names(&self.result) {
            self.chart_ys.clear();
            self.chart_x = result.as_ref().map_or(0, |set| {
                (0..set.columns.len())
                    .find(|&column| !chart::is_numeric(set, column))
                    .unwrap_or(0)
            });
        }
        self.result = result;
        self.export_sql = None;
        self.result_page = 0;
        self.show_page(cx);
        if let Some(search) = &mut self.search {
            search.query.clear();
            search.matches.clear();
        }
        self.find(cx);
    }

    /// The footer's search button: opens the field, focused, or closes it.
    pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self.results
                .update(cx, |grid, cx| grid.set_highlight(None, cx));
            cx.notify();
            return;
        }
        let field = cx.new(|cx| SearchField::new("Search results", cx));
        window.focus(&field.focus_handle(cx));
        let _subscriptions = [
            // Each keystroke finds again.
            cx.observe(&field, |view, _, cx| view.find(cx)),
            cx.subscribe(&field, |view, _, _: &Submitted, cx| {
                view.step_match(true, cx)
            }),
            cx.subscribe_in(&field, window, |view, _, _: &Cancelled, window, cx| {
                view.toggle_search(window, cx)
            }),
        ];
        self.search = Some(ResultSearch {
            field,
            query: String::new(),
            matches: Vec::new(),
            at: None,
            _subscriptions,
        });
        cx.notify();
    }

    /// Finds the field's text in every row read, when it changed.
    fn find(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        let query = search.field.read(cx).text(cx).to_string();
        if query == search.query && !search.matches.is_empty() {
            return;
        }
        search.matches = self
            .result
            .as_ref()
            .map(|set| super::grid::find_cells(&set.rows, &query))
            .unwrap_or_default();
        search.at = None;
        search.query = query.clone();
        self.results
            .update(cx, |grid, cx| grid.set_highlight(Some(query), cx));
        cx.notify();
    }

    /// Next (Enter) or previous match: turns to its page and selects it.
    pub fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        let count = search.matches.len();
        if count == 0 {
            return;
        }
        let at = match (search.at, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        };
        search.at = Some(at);
        let (row, column) = search.matches[at];
        let page = row / result_pages::PAGE;
        if page != self.result_page {
            self.result_page = page;
            self.show_page(cx);
        }
        let row = row - page * result_pages::PAGE;
        self.results
            .update(cx, |grid, cx| grid.select_and_reveal(row, column, cx));
        cx.notify();
    }

    /// "3 of 12", or why there is nothing to step through.
    fn match_label(&self) -> Option<String> {
        let search = self.search.as_ref()?;
        Some(match (search.matches.len(), search.at) {
            _ if search.query.trim().is_empty() => String::new(),
            (0, _) => "No matches".to_string(),
            (count, None) => format!("{count} matches"),
            (count, Some(at)) => format!("{} of {count}", at + 1),
        })
    }

    /// The footer's search: a button, and while open the field, the count
    /// and previous / next.
    pub fn search_controls(view: &Entity<Self>, cx: &App) -> Option<impl IntoElement> {
        let query = view.read(cx);
        if query.result.is_none() || query.pane != ResultsPane::Data {
            return None;
        }
        let theme = Theme::default();
        let toggle = {
            let view = view.downgrade();
            IconButton::new(
                "results-search",
                IconKind::MagnifyingGlass,
                "Search results",
            )
            .active(query.search.is_some())
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |query, cx| query.toggle_search(window, cx));
            })
        };
        let step = |id: &'static str, icon, label: &'static str, forward: bool| {
            let view = view.downgrade();
            IconButton::new(id, icon, label).on_click(move |_, _, cx| {
                let _ = view.update(cx, |query, cx| query.step_match(forward, cx));
            })
        };
        let open = query.search.as_ref().map(|search| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().w(px(180.0)).child(search.field.clone()))
                .child(
                    div()
                        .min_w(px(72.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(query.match_label().unwrap_or_default()),
                )
                .child(step(
                    "results-search-prev",
                    IconKind::ChevronLeft,
                    "Previous match",
                    false,
                ))
                .child(step(
                    "results-search-next",
                    IconKind::ChevronRight,
                    "Next match",
                    true,
                ))
        });
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                .children(open)
                .child(toggle),
        )
    }

    /// Hands the grid the rows of the current page.
    fn show_page(&mut self, cx: &mut Context<Self>) {
        let page = self.result.as_ref().map(|set| {
            let range = result_pages::page_range(set.rows.len(), self.result_page);
            db::RowSet {
                columns: set.columns.clone(),
                rows: set.rows[range].to_vec(),
                // The footer's range says when the limit cut it short.
                truncated: set.truncated && !self.paged(),
            }
        });
        let first = self.result_page * result_pages::PAGE + 1;
        self.results.update(cx, |grid, cx| {
            grid.set_first_row(first, cx);
            match page {
                Some(set) => grid.set_rows(set, cx),
                None => grid.clear(cx),
            }
        });
        cx.notify();
    }

    /// Every row read from the last result, across its pages.
    pub fn result_rows(&self) -> Option<&db::RowSet> {
        self.result.as_ref()
    }

    pub fn export_sql(&self) -> Option<&str> {
        self.export_sql.as_deref()
    }

    /// The result needs more than one page.
    fn paged(&self) -> bool {
        self.result
            .as_ref()
            .is_some_and(|set| result_pages::page_count(set.rows.len()) > 1)
    }

    /// Prev (`next` false) or Next, when there is such a page.
    pub fn turn_page(&mut self, next: bool, cx: &mut Context<Self>) {
        let Some(total) = self.result.as_ref().map(|set| set.rows.len()) else {
            return;
        };
        let last = result_pages::page_count(total) - 1;
        let page = match next {
            true if self.result_page < last => self.result_page + 1,
            false if self.result_page > 0 => self.result_page - 1,
            _ => return,
        };
        self.result_page = page;
        self.show_page(cx);
    }

    /// The footer's Prev and Next, for a result of more than one page.
    pub fn pager(view: &Entity<Self>, cx: &App) -> Option<impl IntoElement> {
        let query = view.read(cx);
        if !query.paged() || query.pane != ResultsPane::Data {
            return None;
        }
        let total = query.result.as_ref().map_or(0, |set| set.rows.len());
        let page = query.result_page;
        let button = |id, label, next: bool, enabled: bool| {
            let view = view.downgrade();
            Button::new(id, label)
                .disabled(!enabled)
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |query, cx| query.turn_page(next, cx));
                })
        };
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .gap_1()
                .child(button("result-prev", "Prev", false, page > 0))
                .child(button(
                    "result-next",
                    "Next",
                    true,
                    page + 1 < result_pages::page_count(total),
                )),
        )
    }

    fn set_chart_x(&mut self, column: usize, cx: &mut Context<Self>) {
        self.chart_x = column;
        cx.notify();
    }

    /// Adds or removes a y column.
    fn toggle_chart_y(&mut self, column: usize, cx: &mut Context<Self>) {
        if let Some(at) = self.chart_ys.iter().position(|&y| y == column) {
            self.chart_ys.remove(at);
        } else {
            self.chart_ys.push(column);
        }
        cx.notify();
    }

    fn set_chart_kind(&mut self, kind: ChartKind, cx: &mut Context<Self>) {
        self.chart_kind = kind;
        cx.notify();
    }

    /// The Chart view: axis pickers, then the plot of every row read.
    fn chart_view(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(set) = &self.result else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child("Run a statement that returns rows to chart them.")
                .into_any_element();
        };
        let chip = |id: String, label: String, on: bool, color: Option<gpui::Hsla>| {
            let selector = id.clone();
            div()
                .id(gpui::ElementId::Name(id.into()))
                .debug_selector(move || selector.clone())
                .h(px(22.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap_1()
                .rounded(px(11.0))
                .border_1()
                .border_color(if on { theme.accent } else { theme.border })
                .bg(if on {
                    theme.selection_muted
                } else {
                    theme.surface
                })
                .text_size(px(12.0))
                .text_color(theme.text)
                .cursor_pointer()
                .hover(move |style| style.bg(theme.hover))
                .children(color.map(|color| div().size(px(8.0)).rounded(px(4.0)).bg(color)))
                .child(label)
        };
        let heading = |text: &'static str| {
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(text)
        };
        let x_chips = set.columns.iter().enumerate().map(|(index, column)| {
            chip(
                format!("chart-x {}", column.name),
                column.name.clone(),
                index == self.chart_x,
                None,
            )
            .on_click(cx.listener(move |view, _, _, cx| view.set_chart_x(index, cx)))
        });
        let y_chips = (0..set.columns.len())
            .filter(|&index| chart::is_numeric(set, index))
            .map(|index| {
                let at = self.chart_ys.iter().position(|&y| y == index);
                chip(
                    format!("chart-y {}", set.columns[index].name),
                    set.columns[index].name.clone(),
                    at.is_some(),
                    at.map(series_color),
                )
                .on_click(cx.listener(move |view, _, _, cx| view.toggle_chart_y(index, cx)))
            })
            .collect::<Vec<_>>();
        let kind_chip = |kind: ChartKind, label: &'static str| {
            chip(
                format!("chart-kind {label}"),
                label.to_string(),
                self.chart_kind == kind,
                None,
            )
            .on_click(cx.listener(move |view, _, _, cx| view.set_chart_kind(kind, cx)))
        };
        let no_numbers = y_chips.is_empty();
        let controls = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(16.0)).child(heading("X")))
                    .children(x_chips)
                    .child(div().flex_1())
                    .child(kind_chip(ChartKind::Line, "Line"))
                    .child(kind_chip(ChartKind::Bar, "Bar")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(16.0)).child(heading("Y")))
                    .children(y_chips)
                    .when(no_numbers, |row| {
                        row.child(heading("No column of these results holds numbers."))
                    }),
            );

        let body: gpui::AnyElement = if self.chart_ys.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .debug_selector(|| "chart-empty".to_owned())
                .child("Pick a y-axis column to draw a chart.")
                .into_any_element()
        } else {
            let data = chart::build(set, self.chart_x, &self.chart_ys);
            let skipped = data.skipped;
            div()
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .gap_1()
                .child(div().flex_1().min_h(px(0.0)).child(ChartPlot {
                    chart: data,
                    kind: self.chart_kind,
                }))
                .when(skipped > 0, |body| {
                    body.child(
                        div()
                            .pl(px(56.0))
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(match skipped {
                                1 => "1 value isn't a number and was skipped.".to_string(),
                                n => format!("{n} values aren't numbers and were skipped."),
                            }),
                    )
                })
                .into_any_element()
        };

        div()
            .size_full()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap_3()
            .child(controls)
            .child(body)
            .into_any_element()
    }

    pub fn results_pane(&self) -> ResultsPane {
        self.pane
    }

    /// The footer's Data / Message switch.
    pub fn set_results_pane(&mut self, pane: ResultsPane, cx: &mut Context<Self>) {
        self.pane = pane;
        cx.notify();
    }

    /// The Message view: a line per statement of the last run.
    fn message_view(&self, theme: Theme) -> gpui::AnyElement {
        if self.messages.is_empty() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child("Run a statement to see how each one went.")
                .into_any_element();
        }
        div()
            .id("query-messages")
            .size_full()
            .overflow_y_scroll()
            .py(px(4.0))
            .flex()
            .flex_col()
            .children(self.messages.iter().enumerate().map(|(index, line)| {
                let color = match line.outcome {
                    LineOutcome::Failed(_) => theme.danger,
                    LineOutcome::NotRun => theme.text_subtle,
                    _ => theme.text_muted,
                };
                let selector = format!("message-line {}", index + 1);
                div()
                    .debug_selector(move || selector.clone())
                    .min_h(px(26.0))
                    .px(px(12.0))
                    .py(px(4.0))
                    .flex()
                    .items_start()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .text_size(px(12.0))
                    .child(
                        div()
                            .w(px(24.0))
                            .flex_shrink_0()
                            .text_color(theme.text_subtle)
                            .child(format!("{}", index + 1)),
                    )
                    .child(
                        div()
                            .w(px(320.0))
                            .flex_shrink_0()
                            .truncate()
                            .font_family("Menlo")
                            .text_color(theme.text)
                            .child(line.sql.replace('\n', " ")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_color(color)
                            .child(line.status()),
                    )
                    .children(line.elapsed_ms.map(|ms| {
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_muted)
                            .child(format!("{ms} ms"))
                    }))
            }))
            .into_any_element()
    }

    /// The chevron beside Run: opens or closes its menu.
    pub fn toggle_run_menu(&mut self, cx: &mut Context<Self>) {
        self.run_menu = !self.run_menu;
        cx.notify();
    }

    /// A choice in the Run menu, which then closes.
    fn run_from_menu(&mut self, all: bool, cx: &mut Context<Self>) {
        self.run_menu = false;
        self.run(all, cx);
    }

    /// The Run menu: each way to run, with its key, below the chevron.
    fn run_menu(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |id: &'static str, label: &'static str, keys: &'static str, all: bool| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .h(px(26.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .rounded(px(4.0))
                .text_size(px(12.0))
                .text_color(theme.text)
                .cursor_pointer()
                .hover(move |style| style.bg(theme.accent).text_color(theme.accent_text))
                .on_click(cx.listener(move |view, _, _, cx| view.run_from_menu(all, cx)))
                .child(label)
                .child(div().text_color(theme.text_muted).child(keys))
        };
        let menu = div()
            .id("run-menu")
            .min_w(px(220.0))
            .p(px(4.0))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(6.0))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                view.run_menu = false;
                cx.notify();
            }))
            .child(item(
                "run-menu-current",
                "Run Current Statement",
                shortcut("⌘↵", "Ctrl+Enter"),
                false,
            ))
            .child(item(
                "run-menu-all",
                "Run All Statements",
                shortcut("⇧⌘↵", "Ctrl+Shift+Enter"),
                true,
            ));
        div().absolute().top(px(34.0)).left_0().child(
            deferred(anchored().snap_to_window_with_margin(px(8.0)).child(menu)).with_priority(1),
        )
    }

    /// Puts `sql` in the editor, for a query re-opened from the history. It
    /// doesn't run: that still takes ⌘↵.
    pub fn set_text(&mut self, sql: impl Into<String>, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_text(sql, cx));
    }

    /// Completes from `catalog` from now on (it loads after the tab opens).
    pub fn set_catalog(&mut self, catalog: Rc<Catalog>, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            editor.set_completion_source(completion_source(catalog), cx)
        });
    }

    fn guard(&self) -> WriteGuard {
        self.environment.write_guard(self.unlocked)
    }

    /// The window's production lock opened or closed. Locking withdraws a
    /// write waiting for confirmation.
    pub fn set_unlocked(&mut self, unlocked: bool, cx: &mut Context<Self>) {
        self.unlocked = unlocked;
        match (&self.status, self.guard()) {
            (Status::Confirm(pending), WriteGuard::Locked) => {
                self.status = Status::Locked {
                    statement: pending.statement,
                    total: pending.total,
                };
            }
            // "This window is read-only" is no longer true; run it again.
            (Status::Locked { .. }, guard) if guard != WriteGuard::Locked => {
                self.status = Status::Idle;
            }
            _ => {}
        }
        cx.notify();
    }

    /// Links this tab to a saved query, or unlinks it.
    pub fn set_saved(&mut self, saved: Option<Saved>, cx: &mut Context<Self>) {
        self.saved = saved;
        cx.notify();
    }

    pub fn saved(&self) -> Option<&Saved> {
        self.saved.as_ref()
    }

    /// The text differs from what was last saved. Never true for a tab that
    /// isn't saved: that one is a draft.
    pub fn is_modified(&self, cx: &App) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| saved.sql != self.text(cx))
    }

    /// ⌘S: updates the saved query, or asks for a name the first time.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.name_field.is_some() {
            self.confirm_name(window, cx);
            return;
        }
        let sql = self.text(cx).to_string();
        match &self.saved {
            Some(saved) => cx.emit(SaveRequest::Update { id: saved.id, sql }),
            None => self.ask_name(Naming::New, suggested_name(&sql), window, cx),
        }
    }

    fn ask_name(
        &mut self,
        naming: Naming,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = cx.new(|cx| TextField::new("Query name", cx).with_text(name));
        let _subscriptions = [
            cx.subscribe_in(&field, window, |view, _, _: &Submitted, window, cx| {
                view.confirm_name(window, cx)
            }),
            cx.subscribe_in(&field, window, |view, _, _: &Cancelled, window, cx| {
                view.close_name_field(window, cx)
            }),
        ];
        window.focus(&field.focus_handle(cx));
        self.name_field = Some(NameField {
            field,
            naming,
            _subscriptions,
        });
        cx.notify();
    }

    /// Saves or renames with the typed name. A blank name keeps the field open.
    fn confirm_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name_field) = &self.name_field else {
            return;
        };
        let name = name_field.field.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        let request = match name_field.naming {
            Naming::New => SaveRequest::New {
                name,
                sql: self.text(cx).to_string(),
            },
            Naming::Rename(id) => SaveRequest::Rename { id, name },
        };
        self.close_name_field(window, cx);
        cx.emit(request);
    }

    fn close_name_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name_field = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// The save controls at the end of the run bar.
    fn save_controls(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(name_field) = &self.name_field {
            let label = match name_field.naming {
                Naming::New => "Save",
                Naming::Rename(_) => "Rename",
            };
            return div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(240.0)).child(name_field.field.clone()))
                .child(
                    Button::new("confirm-name", label)
                        .primary()
                        .on_click(cx.listener(|view, _, window, cx| view.confirm_name(window, cx))),
                )
                .child(
                    Button::new("cancel-name", "Cancel").on_click(
                        cx.listener(|view, _, window, cx| view.close_name_field(window, cx)),
                    ),
                )
                .into_any_element();
        }

        let save = Button::new("save-query", format!("Save  {}", shortcut("⌘S", "Ctrl+S")))
            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx)));
        let Some(saved) = &self.saved else {
            return save.into_any_element();
        };

        // The saved name; clicking it renames. "Edited" says what the tab's
        // dot says, in words.
        let id = saved.id;
        let name = saved.name.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(save)
            .child(
                div()
                    .id("rename-query")
                    .max_w(px(200.0))
                    .truncate()
                    .px(px(4.0))
                    .rounded(px(4.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .hover(move |style| style.bg(theme.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.ask_name(Naming::Rename(id), name.clone(), window, cx)
                    }))
                    .child(saved.name.clone()),
            )
            .when(self.is_modified(cx), |controls| {
                controls.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("Edited"),
                )
            })
            .into_any_element()
    }

    /// The editor's text, for the drafts.
    pub fn text<'a>(&self, cx: &'a App) -> &'a str {
        self.editor.read(cx).text()
    }

    pub fn results(&self) -> &Entity<ResultGrid> {
        &self.results
    }

    pub fn focus_editor(&self, window: &mut Window, cx: &App) {
        window.focus(&self.editor.focus_handle(cx));
    }

    /// The footer's text.
    pub fn summary(&self, cx: &App) -> SharedString {
        match &self.status {
            Status::Idle => "".into(),
            Status::Running => "Running…".into(),
            Status::Cancelling => "Cancelling…".into(),
            Status::Cancelled => "Query cancelled".into(),
            Status::Failed(_) => "The query failed".into(),
            Status::Confirm(_) => "Waiting for confirmation".into(),
            Status::Locked { .. } => "Read-only: nothing was written".into(),
            Status::NotRun => "Not run: nothing was written".into(),
            Status::Done(_) if self.paged() => {
                let set = self.result.as_ref().expect("a paged result");
                result_pages::range_label(set.rows.len(), self.result_page, set.truncated).into()
            }
            Status::Done(text) => self
                .results
                .read(cx)
                .summary()
                .unwrap_or_else(|| text.clone())
                .into(),
        }
    }

    /// Whether a run is on its way to the server.
    pub fn is_running(&self) -> bool {
        matches!(self.status, Status::Running | Status::Cancelling)
    }

    /// ⌘. or Cancel: stops the run on the server.
    pub fn cancel_run(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.run_handle.take() {
            handle.cancel();
            self.status = Status::Cancelling;
            cx.notify();
        }
    }

    pub fn run(&mut self, all: bool, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Running | Status::Cancelling) {
            return;
        }
        let editor = self.editor.read(cx);
        let pieces = pieces_to_run(editor.text(), editor.selected_range(), editor.cursor(), all);
        if pieces.is_empty() {
            self.status = Status::Done("Nothing to run".to_string());
            cx.notify();
            return;
        }

        let settings = crate::settings::current(cx);
        let history_sql = settings.record_query_history.then(|| sent_text(&pieces));
        self.messages.clear();
        // An UPDATE or DELETE without WHERE asks first, wherever it runs. A
        // locked window refuses writes anyway, so it isn't asked there.
        if settings.warn_unbounded_writes && self.guard() != WriteGuard::Locked {
            if let Some(write) = pieces.iter().find_map(|piece| unbounded_write(piece)) {
                self.show_result(None, cx);
                let total = pieces.len();
                self.status = Status::Confirm(PendingWrite {
                    pieces,
                    statement: 1,
                    total,
                    history_sql,
                    unbounded: Some(write),
                });
                cx.emit(WriteHeld);
                cx.notify();
                return;
            }
        }
        self.start(pieces, history_sql, 1, first_access(self.guard()), cx);
    }

    /// What to ask while a write waits for confirmation.
    pub fn write_request(&self) -> Option<Request> {
        match &self.status {
            Status::Confirm(pending) => {
                Some(write_request(self.environment, &self.database, pending))
            }
            _ => None,
        }
    }

    /// Runs the write waiting for confirmation, and the statements after it.
    pub fn confirm_write(&mut self, cx: &mut Context<Self>) {
        let Status::Confirm(pending) = &self.status else {
            return;
        };
        let pending = pending.clone();
        self.start(
            pending.pieces,
            pending.history_sql,
            pending.statement,
            Access::ReadWrite,
            cx,
        );
    }

    pub fn decline_write(&mut self, cx: &mut Context<Self>) {
        if let Status::Confirm(pending) = &self.status {
            let skipped = pending.pieces.iter().map(|sql| MessageLine::not_run(sql));
            self.messages.extend(skipped);
            self.status = Status::NotRun;
            cx.notify();
        }
    }

    /// Sends `pieces`, which start at statement `first` (1-based) of the run
    /// recorded as `history_sql` when recording is on.
    fn start(
        &mut self,
        pieces: Vec<String>,
        history_sql: Option<String>,
        first: usize,
        access: Access,
        cx: &mut Context<Self>,
    ) {
        self.status = Status::Running;
        cx.notify();

        let connection = self.connection.clone();
        let limit = self.limit.rows();
        let sent = pieces.clone();
        let total = first - 1 + pieces.len();
        let (handle, cancellation) = db::cancellable_read();
        self.run_handle = Some(handle);
        self._run = Some(cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let result = db::run(async move {
                connection
                    .run_cancellable(&pieces, limit, cancellation, access)
                    .await
            })
            .await;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let _ = this.update(cx, |view, cx| {
                view.run_handle = None;
                // Statement numbers count from the start of the whole run.
                let result = result.map_err(|mut error| {
                    error.statement += first - 1;
                    error.total = total;
                    error
                });
                if let Err(error) = &result {
                    if error.writes {
                        // The refused write isn't a failure: it waits to be asked.
                        let ran = &error.steps[..error.steps.len().saturating_sub(1)];
                        view.messages.extend(message_lines(ran, &[]));
                        view.hold_write(sent, first, error.statement, total, history_sql, cx);
                        return;
                    }
                }
                match &result {
                    Ok(outcome) => view.messages.extend(message_lines(&outcome.steps, &sent)),
                    Err(error) => view.messages.extend(message_lines(&error.steps, &sent)),
                }
                if let Some(sql) = history_sql {
                    cx.emit(QueryRan {
                        sql,
                        elapsed_ms,
                        rows: result
                            .as_ref()
                            .ok()
                            .and_then(|outcome| outcome.result.as_ref())
                            .map(|set| set.rows.len()),
                        error: result.as_ref().err().map(ToString::to_string),
                    });
                }
                match result {
                    Ok(outcome) => {
                        let rows = outcome
                            .result
                            .as_ref()
                            .map(|set| (set.rows.len(), set.truncated));
                        view.status = Status::Done(outcome_text(
                            rows,
                            outcome.statements,
                            outcome.rows_affected,
                            outcome.elapsed.as_millis(),
                        ));
                        let sql = if total == 1 {
                            outcome.export_sql().map(str::to_owned)
                        } else {
                            None
                        };
                        view.show_result(outcome.result, cx);
                        view.export_sql = sql;
                    }
                    Err(error) if error.cancelled => view.status = Status::Cancelled,
                    Err(error) => view.status = Status::Failed(error.to_string()),
                }
                cx.notify();
            });
        }));
    }
}

impl QueryView {
    /// The server refused statement `statement` as a write in a read-only
    /// run: ask, or say the window is locked. Nothing was written, so the
    /// history records nothing yet.
    fn hold_write(
        &mut self,
        sent: Vec<String>,
        first: usize,
        statement: usize,
        total: usize,
        history_sql: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.show_result(None, cx);
        if self.guard() == WriteGuard::Locked {
            let skipped = sent[statement - first..]
                .iter()
                .map(|sql| MessageLine::not_run(sql));
            self.messages.extend(skipped);
        }
        self.status = match self.guard() {
            WriteGuard::Locked => Status::Locked { statement, total },
            WriteGuard::Confirm | WriteGuard::Allowed => Status::Confirm(PendingWrite {
                pieces: sent[statement - first..].to_vec(),
                statement,
                total,
                history_sql,
                unbounded: None,
            }),
        };
        if matches!(self.status, Status::Confirm(_)) {
            cx.emit(WriteHeld);
        }
        cx.notify();
    }

    /// The results area while a write waits for the modal, or after a
    /// locked window refused one.
    fn write_panel(&self, theme: Theme) -> Option<gpui::AnyElement> {
        let database = self.database.clone();
        let (heading, body) = match &self.status {
            Status::Confirm(pending) => (
                write_request(self.environment, &database, pending).title,
                "Nothing has been written. Run it or cancel in the dialog.".to_string(),
            ),
            Status::Locked { statement, total } => (
                writes_heading(*statement, *total, &database),
                format!(
                    "{database} is a production database, and this window is read-only. \
                     Nothing was written. Unlock writes with the lock in the toolbar, then run it again."
                ),
            ),
            _ => return None,
        };
        let panel = div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(heading),
            )
            .child(
                div()
                    .max_w(px(560.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(body),
            );
        Some(panel.into_any_element())
    }
}

impl EventEmitter<QueryRan> for QueryView {}
impl EventEmitter<SaveRequest> for QueryView {}
impl EventEmitter<WriteHeld> for QueryView {}
impl EventEmitter<RowLimitChosen> for QueryView {}

impl Render for QueryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let (line, column) = self.editor.read(cx).position();
        let running = matches!(self.status, Status::Running | Status::Cancelling);

        let status = match &self.status {
            Status::Idle => None,
            Status::Running => Some(("Running…".to_string(), theme.text_muted)),
            Status::Cancelling => Some(("Cancelling…".to_string(), theme.text_muted)),
            Status::Cancelled => Some(("Query cancelled".to_string(), theme.text_muted)),
            Status::Done(text) => Some((text.clone(), theme.text_muted)),
            Status::Failed(_) => Some(("Failed".to_string(), theme.danger)),
            Status::Confirm(_) => Some(("Waiting for confirmation".to_string(), theme.text)),
            Status::Locked { .. } => Some(("Read-only".to_string(), theme.danger)),
            Status::NotRun => Some(("Not run".to_string(), theme.text_muted)),
        };

        let menu = (self.run_menu && !running).then(|| self.run_menu(theme, cx));
        let limit_menu = self.limit_menu.then(|| self.limit_menu(theme, cx));
        let bar = div()
            .h(px(40.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .px(px(8.0))
            .bg(theme.surface_muted)
            .border_y_1()
            .border_color(theme.border)
            // While a run is going, the run button becomes Cancel.
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(if running {
                        Button::new(
                            "cancel-run",
                            format!("Cancel  {}", shortcut("⌘.", "Ctrl+.")),
                        )
                        .disabled(matches!(self.status, Status::Cancelling))
                        .on_click(cx.listener(|view, _, _, cx| view.cancel_run(cx)))
                        .join(Join::Left)
                    } else {
                        Button::new(
                            "run-current",
                            format!("Run current  {}", shortcut("⌘↵", "Ctrl+Enter")),
                        )
                        .primary()
                        .join(Join::Left)
                        .on_click(cx.listener(|view, _, _, cx| view.run(false, cx)))
                    })
                    // The split half: a menu with every way to run.
                    .child(
                        div()
                            .relative()
                            .debug_selector(|| "run-options".to_owned())
                            .child(
                                Button::new("run-options", "")
                                    .icon(IconKind::ChevronDown)
                                    .join(Join::Right)
                                    .when(!running, |button| button.primary())
                                    .disabled(running)
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.toggle_run_menu(cx)),
                                    ),
                            )
                            .children(menu),
                    ),
            )
            .child(div().w(px(1.0)).h(px(20.0)).bg(theme.border))
            .child(self.save_controls(theme, cx))
            .child(div().flex_1())
            .children(
                status.map(|(text, color)| div().text_size(px(12.0)).text_color(color).child(text)),
            )
            // The row limit, then design.md §15's caret readout, 11px muted.
            .child(
                div()
                    .relative()
                    .debug_selector(|| "row-limit".to_owned())
                    .child(
                        Button::new("row-limit", format!("Limit: {}", self.limit.label()))
                            .icon(IconKind::ChevronDown)
                            .on_click(cx.listener(|view, _, _, cx| view.toggle_limit_menu(cx))),
                    )
                    .children(limit_menu),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(format!("line {line}, column {column}")),
            );

        let results = match &self.status {
            Status::Confirm(_) | Status::Locked { .. } => self
                .write_panel(theme)
                .unwrap_or_else(|| div().into_any_element()),
            _ if self.pane == ResultsPane::Message => self.message_view(theme),
            _ if self.pane == ResultsPane::Chart => self.chart_view(theme, cx),
            Status::Failed(error) => div()
                .size_full()
                .p_4()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger)
                        .child("The query failed"),
                )
                .child(
                    div()
                        .font_family("Menlo")
                        .text_size(px(12.0))
                        .text_color(theme.text)
                        .child(error.clone()),
                )
                .into_any_element(),
            _ if self.results.read(cx).has_rows() => self.results.clone().into_any_element(),
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child(match &self.status {
                    Status::Running => "Running…",
                    Status::Cancelling => "Cancelling…",
                    Status::Cancelled => "Query cancelled.",
                    Status::Done(_) => "The statement returned no rows.",
                    Status::NotRun => "Not run. Nothing was written.",
                    _ => "Run a statement to see its rows here.",
                })
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(CONTEXT)
            .on_action(cx.listener(|view, _: &RunCurrent, _, cx| view.run(false, cx)))
            .on_action(cx.listener(|view, _: &RunAll, _, cx| view.run(true, cx)))
            .on_action(cx.listener(|view, _: &CancelRun, _, cx| view.cancel_run(cx)))
            .on_action(cx.listener(|view, _: &Save, window, cx| view.save(window, cx)))
            .on_action(cx.listener(|view, _: &FormatSql, _, cx| view.format_sql(cx)))
            .child(
                div()
                    .h(relative(0.4))
                    .min_h(px(120.0))
                    .flex_shrink_0()
                    .child(self.editor.clone()),
            )
            .child(bar)
            .child(div().flex_1().min_h(px(0.0)).child(results))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "select 1;\nselect 2;\nselect 3";

    #[test]
    fn run_current_takes_the_statement_under_the_caret() {
        assert_eq!(pieces_to_run(TEXT, 12..12, 12, false), ["select 2"]);
    }

    #[test]
    fn run_current_with_a_selection_runs_what_is_selected() {
        let start = TEXT.find("select 2").unwrap();
        assert_eq!(
            pieces_to_run(TEXT, start..TEXT.len(), 0, false),
            ["select 2", "select 3"]
        );
    }

    #[test]
    fn run_all_takes_every_statement() {
        assert_eq!(
            pieces_to_run(TEXT, 0..0, 0, true),
            ["select 1", "select 2", "select 3"]
        );
    }

    #[gpui::test]
    fn the_run_menu_runs_every_statement(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            bind_keys(cx);
            crate::ui::components::bind_text_field_keys(cx);
        });
        let (view, cx) = cx.add_window_view(|_, cx| {
            QueryView::new(
                Connection::unconnected(),
                Rc::new(Catalog::default()),
                Environment::Local,
                false,
                "billing".into(),
                cx,
            )
        });
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| view.set_text(TEXT, cx));
        });
        cx.run_until_parked();
        let chevron = cx
            .debug_bounds("run-options")
            .expect("the Run menu's chevron");
        cx.simulate_click(chevron.center(), gpui::Modifiers::none());
        cx.update(|_, cx| assert!(view.read(cx).run_menu));
        cx.run_until_parked();
        assert!(cx.debug_bounds("run-menu-current").is_some());
        let all = cx.debug_bounds("run-menu-all").expect("Run All Statements");
        cx.simulate_click(all.center(), gpui::Modifiers::none());
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert!(!view.run_menu);
            assert!(view.is_running());
        });
    }

    #[test]
    fn three_statements_make_three_lines_with_the_error_on_the_failed_one() {
        let step = |sql: &str, rows, rows_affected, error: Option<&str>| db::StatementOutcome {
            sql: sql.to_string(),
            rows,
            rows_affected,
            elapsed: std::time::Duration::from_millis(3),
            error: error.map(str::to_string),
        };
        let sent = [
            "select 1".to_string(),
            "update t set a = 1".to_string(),
            "selec 3".to_string(),
            "select 4".to_string(),
        ];
        let steps = [
            step("select 1", Some(1), 0, None),
            step("update t set a = 1", None, 2, None),
            step(
                "selec 3",
                None,
                0,
                Some("syntax error at or near \"selec\""),
            ),
        ];
        let lines = message_lines(&steps, &sent);
        let statuses: Vec<String> = lines.iter().map(MessageLine::status).collect();
        assert_eq!(
            statuses,
            [
                "1 row",
                "2 rows changed",
                "syntax error at or near \"selec\"",
                "Not run"
            ]
        );
        assert_eq!(lines[2].elapsed_ms, Some(3));
        assert_eq!(lines[3].elapsed_ms, None);
        assert_eq!(lines[3].sql, "select 4");
        // A statement that neither returns nor changes rows just ran.
        let lines = message_lines(&[step("create table x ()", None, 0, None)], &[]);
        assert_eq!(lines[0].status(), "OK");
    }

    #[test]
    fn row_limits_are_saved_as_row_counts() {
        for limit in RowLimit::ALL {
            assert_eq!(RowLimit::from_saved(limit.saved()), limit);
        }
        assert_eq!(RowLimit::None.saved(), 0);
        assert_eq!(RowLimit::None.rows(), usize::MAX);
        // An old or hand-edited value falls back to the default.
        assert_eq!(RowLimit::from_saved(42), RowLimit::Thousand);
    }

    #[gpui::test]
    fn the_limit_pop_up_picks_a_limit(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            bind_keys(cx);
            crate::ui::components::bind_text_field_keys(cx);
        });
        let (view, cx) = cx.add_window_view(|_, cx| {
            QueryView::new(
                Connection::unconnected(),
                Rc::new(Catalog::default()),
                Environment::Local,
                false,
                "billing".into(),
                cx,
            )
        });
        let chosen = Rc::new(std::cell::Cell::new(None));
        let seen = chosen.clone();
        cx.update(|window, cx| {
            window.activate_window();
            cx.subscribe(&view, move |_, event: &RowLimitChosen, _| {
                seen.set(Some(event.0))
            })
            .detach();
        });
        cx.run_until_parked();
        let button = cx.debug_bounds("row-limit").expect("the limit button");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        let hundred = cx
            .debug_bounds("limit 100 rows")
            .expect("the 100 rows choice");
        assert!(cx.debug_bounds("limit No limit").is_some());
        cx.simulate_click(hundred.center(), gpui::Modifiers::none());
        assert_eq!(chosen.get(), Some(RowLimit::Hundred));
        cx.update(|_, cx| {
            assert_eq!(view.read(cx).row_limit(), RowLimit::Hundred);
            assert!(!view.read(cx).limit_menu);
        });
    }

    #[gpui::test]
    fn a_long_result_pages_in_three_hundreds(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            QueryView::new(
                Connection::unconnected(),
                Rc::new(Catalog::default()),
                Environment::Local,
                false,
                "billing".into(),
                cx,
            )
        });
        let set = db::RowSet {
            columns: vec![db::Column {
                name: "n".into(),
                type_name: "int4".into(),
                sql_type: "int4".into(),
                primary_key: false,
            }],
            rows: (1..=1_500).map(|n| vec![Some(n.to_string())]).collect(),
            truncated: false,
        };
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.status = Status::Done("1,500 rows".into());
                view.show_result(Some(set), cx);
            })
        });
        let state = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                let view = view.read(cx);
                let first = view
                    .results
                    .read(cx)
                    .rows()
                    .and_then(|set| set.rows.first()?.first()?.clone());
                (view.summary(cx).to_string(), first)
            })
        };
        assert_eq!(state(cx), ("Rows 1–300 of 1,500".into(), Some("1".into())));
        cx.update(|_, cx| view.update(cx, |view, cx| view.turn_page(true, cx)));
        assert_eq!(
            state(cx),
            ("Rows 301–600 of 1,500".into(), Some("301".into()))
        );
        for _ in 0..5 {
            cx.update(|_, cx| view.update(cx, |view, cx| view.turn_page(true, cx)));
        }
        // Next stops at the last page; Prev goes back.
        assert_eq!(
            state(cx),
            ("Rows 1,201–1,500 of 1,500".into(), Some("1201".into()))
        );
        cx.update(|_, cx| view.update(cx, |view, cx| view.turn_page(false, cx)));
        assert_eq!(state(cx).0, "Rows 901–1,200 of 1,500");
    }

    #[gpui::test]
    fn cmd_i_beautifies_and_cmd_z_takes_it_back(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            bind_keys(cx);
            crate::ui::components::bind_code_editor_keys(cx);
        });
        let (view, cx) = cx.add_window_view(|_, cx| {
            QueryView::new(
                Connection::unconnected(),
                Rc::new(Catalog::default()),
                Environment::Local,
                false,
                "billing".into(),
                cx,
            )
        });
        let sql = "select id, name from customers where id > 1";
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| view.set_text(sql, cx));
            window.focus(&view.read(cx).editor.focus_handle(cx));
        });
        let text = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| view.read(cx).editor.read(cx).text().to_string())
        };
        cx.simulate_keystrokes("cmd-i");
        assert_eq!(
            text(cx),
            "SELECT\n  id,\n  name\nFROM customers\nWHERE id > 1"
        );
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(text(cx), sql);
    }

    #[gpui::test]
    fn the_chart_asks_for_a_y_axis_then_draws_the_picked_columns(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            QueryView::new(
                Connection::unconnected(),
                Rc::new(Catalog::default()),
                Environment::Local,
                false,
                "billing".into(),
                cx,
            )
        });
        let column = |name: &str| db::Column {
            name: name.into(),
            type_name: "text".into(),
            sql_type: "text".into(),
            primary_key: false,
        };
        let set = db::RowSet {
            columns: vec![column("total"), column("day"), column("orders")],
            rows: vec![
                vec![Some("7.5".into()), Some("mon".into()), Some("3".into())],
                vec![Some("x".into()), Some("tue".into()), Some("4".into())],
                vec![Some("9".into()), Some("wed".into()), None],
            ],
            truncated: false,
        };
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| {
                view.status = Status::Done("3 rows".into());
                view.show_result(Some(set), cx);
                view.set_results_pane(ResultsPane::Chart, cx);
            })
        });
        cx.run_until_parked();
        // X starts on the first column that isn't numbers; nothing is drawn
        // until a y-axis is picked.
        cx.update(|_, cx| assert_eq!(view.read(cx).chart_x, 1));
        assert!(cx.debug_bounds("chart-empty").is_some());
        assert!(
            cx.debug_bounds("chart-y day").is_none(),
            "day isn't a number"
        );

        let total = cx
            .debug_bounds("chart-y total")
            .expect("total can be a y-axis");
        cx.simulate_click(total.center(), gpui::Modifiers::none());
        let orders = cx
            .debug_bounds("chart-y orders")
            .expect("orders can be a y-axis");
        cx.simulate_click(orders.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).chart_ys, [0, 2]));
        // Drawn again, the plot replaces the prompt.
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(cx.debug_bounds("chart-plot").is_some());

        let bar = cx.debug_bounds("chart-kind Bar").expect("the Bar choice");
        cx.simulate_click(bar.center(), gpui::Modifiers::none());
        cx.update(|_, cx| assert_eq!(view.read(cx).chart_kind, ChartKind::Bar));
    }

    #[gpui::test]
    fn search_highlights_and_steps_through_every_page(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            QueryView::new(
                Connection::unconnected(),
                Rc::new(Catalog::default()),
                Environment::Local,
                false,
                "billing".into(),
                cx,
            )
        });
        let column = |name: &str| db::Column {
            name: name.into(),
            type_name: "text".into(),
            sql_type: "text".into(),
            primary_key: false,
        };
        // "Ada" in rows 5 and 650 (page 3), "ada" in a second column of row 5.
        let rows = (0..700)
            .map(|row| {
                let name = match row {
                    5 | 650 => "Ada".to_string(),
                    _ => format!("person {row}"),
                };
                let note = if row == 5 { "Grenada" } else { "-" };
                vec![Some(name), Some(note.to_string())]
            })
            .collect();
        let set = db::RowSet {
            columns: vec![column("name"), column("note")],
            rows,
            truncated: false,
        };
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| {
                view.status = Status::Done("700 rows".into());
                view.show_result(Some(set), cx);
                view.toggle_search(window, cx);
            })
        });
        // The field lives in the workspace footer; type into it directly.
        cx.update(|_, cx| {
            let field = view.read(cx).search.as_ref().unwrap().field.clone();
            field.update(cx, |field, cx| field.set_text("ADA", cx));
        });
        let state = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                let view = view.read(cx);
                (
                    view.match_label().unwrap(),
                    view.result_page,
                    view.results.read(cx).selected_cell(),
                )
            })
        };
        assert_eq!(state(cx), ("3 matches".to_string(), 0, None));
        // Next goes to the first; then on, across pages, and wraps.
        cx.update(|_, cx| view.update(cx, |view, cx| view.step_match(true, cx)));
        assert_eq!(state(cx), ("1 of 3".to_string(), 0, Some((5, 0))));
        cx.update(|_, cx| view.update(cx, |view, cx| view.step_match(true, cx)));
        assert_eq!(state(cx), ("2 of 3".to_string(), 0, Some((5, 1))));
        cx.update(|_, cx| view.update(cx, |view, cx| view.step_match(true, cx)));
        assert_eq!(state(cx), ("3 of 3".to_string(), 2, Some((50, 0))));
        cx.update(|_, cx| view.update(cx, |view, cx| view.step_match(true, cx)));
        assert_eq!(state(cx).0, "1 of 3");
        cx.update(|_, cx| view.update(cx, |view, cx| view.step_match(false, cx)));
        assert_eq!(state(cx), ("3 of 3".to_string(), 2, Some((50, 0))));
        // The button again closes the search.
        cx.update(|window, cx| view.update(cx, |view, cx| view.toggle_search(window, cx)));
        cx.update(|_, cx| assert!(view.read(cx).search.is_none()));
    }

    #[test]
    fn nothing_to_run_in_blank_text() {
        assert!(pieces_to_run("  -- x\n", 0..0, 2, false).is_empty());
    }

    #[test]
    fn the_history_records_what_was_sent() {
        let pieces = ["select 1".to_string(), "select 2\n".to_string()];
        assert_eq!(sent_text(&pieces), "select 1;\nselect 2;");
    }

    #[test]
    fn guarded_runs_start_read_only() {
        assert_eq!(first_access(WriteGuard::Allowed), Access::ReadWrite);
        assert_eq!(first_access(WriteGuard::Confirm), Access::ReadOnly);
        assert_eq!(first_access(WriteGuard::Locked), Access::ReadOnly);
    }

    #[test]
    fn the_confirmation_names_the_database_and_the_statement() {
        assert_eq!(
            writes_heading(1, 1, "billing"),
            "This statement writes to billing"
        );
        assert_eq!(
            writes_heading(2, 3, "billing"),
            "Statement 2 of 3 writes to billing"
        );
        let staging = confirm_text(Environment::Staging, "billing", true, 1);
        assert!(staging
            .starts_with("billing is a staging database. The statements before it ran read-only."));
        let production = confirm_text(Environment::Production, "billing", false, 2);
        assert!(production
            .starts_with("billing is a production database, unlocked in this window. Nothing"));
        assert!(production.ends_with("Running commits these 2 statements, in order."));
    }

    #[gpui::test]
    fn a_write_started_with_history_off_keeps_only_the_sql_to_run(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::settings::Settings {
                record_query_history: false,
                ..Default::default()
            });
            let view = cx.new(|cx| {
                QueryView::new(
                    Connection::unconnected(),
                    Rc::new(Catalog::default()),
                    Environment::Local,
                    false,
                    "billing".into(),
                    cx,
                )
            });
            view.update(cx, |view, cx| {
                view.set_text("delete from orders", cx);
                view.run(true, cx);
                let Status::Confirm(pending) = &view.status else {
                    panic!("the write still needs confirmation");
                };
                assert_eq!(pending.pieces, ["delete from orders"]);
                assert!(pending.history_sql.is_none());
            });
        });
    }

    #[test]
    fn the_write_modal_lists_every_statement_left() {
        let pending = PendingWrite {
            pieces: vec!["delete from invoices".to_string(), "select 1".to_string()],
            statement: 2,
            total: 3,
            history_sql: Some("select 0;\ndelete from invoices;\nselect 1;".to_string()),
            unbounded: None,
        };
        let request = write_request(Environment::Staging, "billing", &pending);
        assert_eq!(request.title, "Statement 2 of 3 writes to billing");
        assert_eq!(request.statements, pending.pieces);
        assert_eq!(request.verb, "Run on billing");
        assert!(request.message.contains("staging"));
    }

    #[test]
    fn a_write_to_every_row_names_its_table() {
        let pending = PendingWrite {
            pieces: vec!["delete from orders".to_string()],
            statement: 1,
            total: 1,
            history_sql: None,
            unbounded: unbounded_write("delete from orders"),
        };
        let request = write_request(Environment::Local, "shop", &pending);
        assert_eq!(request.title, "This deletes every row of orders");
        assert_eq!(request.verb, "Delete every row");
        assert!(
            request.message.contains("no WHERE clause"),
            "{}",
            request.message
        );
        assert!(
            request.message.contains("a local database"),
            "{}",
            request.message
        );
    }

    #[test]
    fn outcome_text_says_what_happened() {
        assert_eq!(outcome_text(Some((42, false)), 1, 0, 12), "42 rows · 12 ms");
        assert_eq!(outcome_text(Some((1, false)), 1, 0, 3), "1 row · 3 ms");
        assert_eq!(
            outcome_text(Some((1000, true)), 1, 0, 9),
            "First 1,000 rows · 9 ms"
        );
        assert_eq!(outcome_text(None, 1, 0, 2), "Statement ran · 2 ms");
        assert_eq!(outcome_text(None, 1, 1, 2), "1 row changed · 2 ms");
        assert_eq!(outcome_text(None, 1, 1_500, 2), "1,500 rows changed · 2 ms");
        assert_eq!(outcome_text(None, 3, 4, 2), "3 statements ran · 2 ms");
    }
}
