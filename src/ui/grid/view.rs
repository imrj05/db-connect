//! One table's tab: its filter bar over a [`ResultGrid`] of its rows.
//!
//! With pending edits a bar above the footer counts them, with Review,
//! Discard (⌘⇧⌫) and Commit (⌘S). Review shows the exact statements a commit
//! runs, values written in, with Copy, in the confirmation modal; on any
//! connection, and even when locked, where it can't commit. How a commit goes depends on the connection's
//! environment: local writes at once, staging and an unlocked production
//! window ask first ([`CommitHeld`]; the workspace shows the confirmation),
//! and a locked production window can't commit. All of a commit's statements
//! run in one transaction; when it fails, nothing is written, the edits stay,
//! and the bar says why. While edits are pending, sorting, filtering, and
//! paging are refused, because new rows would drop them.

use crate::ui::query::shortcut;
use std::rc::Rc;

use gpui::{
    actions, anchored, deferred, div, prelude::*, px, App, Context, Entity, EventEmitter,
    KeyBinding, SharedString, Subscription, Task, Window,
};

use super::filters::{ApplyFilters, FilterBar};
use super::model::thousands;
use super::result::{ResultGrid, SortColumn};
use crate::db::{self, Column, Condition, Connection, Sort, SortDirection, TablePage};
use crate::profiles::{Environment, WriteGuard};
use crate::theme::Theme;
use crate::ui::components::{Button, Checkbox};
use crate::ui::confirm::Request;
use crate::ui::tabs::TableRef;

actions!(
    table_view,
    [CommitEdits, DiscardEdits, AddRow, CancelLoad, ChooseColumns]
);

const CONTEXT: &str = "TableView";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-s", CommitEdits, Some(CONTEXT)),
        KeyBinding::new("secondary-shift-backspace", DiscardEdits, Some(CONTEXT)),
        KeyBinding::new("secondary-i", AddRow, Some(CONTEXT)),
        KeyBinding::new("secondary-.", CancelLoad, Some(CONTEXT)),
        KeyBinding::new("alt-secondary-f", ChooseColumns, Some(CONTEXT)),
    ]);
}

/// The columns shown changed: every hidden column's name, for saving.
pub struct ColumnsHidden(pub Vec<String>);

/// `hidden` with `name` shown again (`show`) or hidden.
fn toggled(hidden: &[String], name: &str, show: bool) -> Vec<String> {
    let mut hidden: Vec<String> = hidden.iter().filter(|h| *h != name).cloned().collect();
    if !show {
        hidden.push(name.to_string());
    }
    hidden
}

/// Hide all: every column but the primary key, which is always shown.
fn all_but_key(columns: &[Column]) -> Vec<String> {
    columns
        .iter()
        .filter(|column| !column.primary_key)
        .map(|column| column.name.clone())
        .collect()
}

/// A commit waits for the person to confirm it, or they asked to review
/// it; the workspace shows the confirmation.
pub struct CommitHeld;

/// Said instead of sorting, filtering or paging over pending edits.
const PENDING_FIRST: &str = "Commit or discard your changes first";

/// Rows per table page, also the cap for SQL query results.
pub const ROW_LIMIT: usize = 1_000;

#[derive(Clone, Default)]
struct PageRequest {
    conditions: Vec<Condition>,
    sort: Option<Sort>,
    offset: usize,
}

impl PageRequest {
    fn with_filters(mut self, conditions: Vec<Condition>) -> Self {
        self.conditions = conditions;
        self.offset = 0;
        self
    }

    fn with_sort(mut self, column: &str) -> Self {
        let direction = match &self.sort {
            Some(sort) if sort.column == column => match sort.direction {
                SortDirection::Ascending => SortDirection::Descending,
                SortDirection::Descending => SortDirection::Ascending,
            },
            _ => SortDirection::Ascending,
        };
        self.sort = Some(Sort {
            column: column.to_owned(),
            direction,
        });
        self.offset = 0;
        self
    }

    fn page_number(&self) -> usize {
        self.offset / ROW_LIMIT + 1
    }

    fn resolve(
        mut self,
        result: Result<TablePage, db::DbError>,
    ) -> Result<(VisiblePage, TablePage), FailedRead> {
        match result {
            Ok(page) if page.pageable && self.offset > 0 && page.rows.rows.is_empty() => {
                // Rows may have been deleted since the previous request.
                let message = format!(
                    "Page {} has no rows now. The table may have changed.",
                    thousands(self.page_number())
                );
                Err(FailedRead {
                    request: self,
                    message,
                    retryable: true,
                    cancelled: false,
                })
            }
            Ok(page) => {
                // If the scan lost its key, the server returned the first page.
                if !page.pageable {
                    self.offset = 0;
                }
                let visible = VisiblePage {
                    request: self,
                    pageable: page.pageable,
                    has_more: page.rows.truncated,
                };
                Ok((visible, page))
            }
            Err(error) => Err(FailedRead {
                request: self,
                retryable: !matches!(error, db::DbError::UnsupportedSort(_)),
                cancelled: matches!(error, db::DbError::Cancelled),
                message: error.to_string(),
            }),
        }
    }
}

struct FailedRead {
    request: PageRequest,
    message: String,
    retryable: bool,
    /// Stopped by the person, not by a failure: said without alarm.
    cancelled: bool,
}

/// What a table tab says after ⌘. stops its read.
const LOAD_CANCELLED: &str = "Loading cancelled";

struct VisiblePage {
    request: PageRequest,
    pageable: bool,
    has_more: bool,
}

#[derive(Clone, Copy)]
enum Turn {
    Prev,
    Next,
}

impl VisiblePage {
    fn target_offset(&self, turn: Turn, busy: bool) -> Option<usize> {
        if busy || !self.pageable {
            return None;
        }
        match turn {
            Turn::Prev => self.request.offset.checked_sub(ROW_LIMIT),
            Turn::Next if self.has_more => self.request.offset.checked_add(ROW_LIMIT),
            Turn::Next => None,
        }
    }
}

enum State {
    /// Opened without reading yet: a restored tab that isn't in front.
    Waiting,
    Loading(Rc<PageRequest>),
    Ready,
    Failed(FailedRead),
}

pub struct TableView {
    table: TableRef,
    connection: Connection,
    state: State,
    /// The page on screen, unchanged while a different request is loading or fails.
    page: Option<VisiblePage>,
    /// The table's size, once counted; read again by ⌘R.
    total: Option<db::RowCount>,
    _count_task: Option<Task<()>>,
    results: Entity<ResultGrid>,
    filters: Entity<FilterBar>,
    /// The handle stops the server read; dropping the task stops UI delivery.
    load_handle: Option<db::ReadHandle>,
    load_task: Option<Task<()>>,
    /// The connection's environment and whether this window's production
    /// lock is open: together, how a commit is guarded.
    environment: Environment,
    unlocked: bool,
    /// The database's name, for the confirmation.
    database: String,
    /// A commit on its way to the server.
    saving: Option<Task<()>>,
    /// Why the last commit wrote nothing.
    commit_error: Option<String>,
    /// Reads the table's foreign keys, once, with the first page.
    keys_load: Option<Task<()>>,
    /// Columns left out of the SELECT; saved per table by the workspace.
    hidden: Vec<String>,
    /// Every column the table has, from the last page read.
    all_columns: Vec<Column>,
    /// The Columns checklist is open.
    columns_menu: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CommitHeld> for TableView {}
impl EventEmitter<ColumnsHidden> for TableView {}

impl TableView {
    /// A tab for `table`. It reads nothing until [`Self::ensure_loaded`], so
    /// tabs restored behind the front one cost the database nothing.
    pub fn new(
        table: TableRef,
        connection: Connection,
        environment: Environment,
        unlocked: bool,
        database: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let filters = cx.new(|_| FilterBar::new());
        let results = cx.new(ResultGrid::new);
        let _subscriptions = vec![
            cx.subscribe(&filters, |view, _, event: &ApplyFilters, cx| {
                let request = view.current_request();
                if request.conditions != event.0 && view.allow_new_rows(cx) {
                    view.load(request.with_filters(event.0.clone()), cx);
                }
            }),
            cx.subscribe(&results, |view, _, event: &SortColumn, cx| {
                if view.allow_new_rows(cx) {
                    view.load(view.current_request().with_sort(&event.0), cx);
                }
            }),
            // The footer and inspector follow the grid's selection.
            cx.observe(&results, |_, _, cx| cx.notify()),
        ];
        Self {
            table,
            connection,
            state: State::Waiting,
            page: None,
            total: None,
            _count_task: None,
            results,
            filters,
            load_handle: None,
            load_task: None,
            environment,
            unlocked,
            database,
            saving: None,
            commit_error: None,
            keys_load: None,
            hidden: Vec::new(),
            all_columns: Vec::new(),
            columns_menu: false,
            _subscriptions,
        }
    }

    /// Whether new rows may replace the shown ones; with pending edits they
    /// may not, and the footer says so.
    fn allow_new_rows(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pending_count(cx) == 0 {
            return true;
        }
        self.results
            .update(cx, |grid, cx| grid.set_notice(PENDING_FIRST, cx));
        false
    }

    pub(crate) fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    /// How many cells have pending edits.
    pub fn pending_count(&self, cx: &App) -> usize {
        self.results.read(cx).pending_count().unwrap_or(0)
    }

    fn guard(&self) -> WriteGuard {
        self.environment.write_guard(self.unlocked)
    }

    /// The workspace keeps this window's production lock current.
    pub fn set_unlocked(&mut self, unlocked: bool, cx: &mut Context<Self>) {
        self.unlocked = unlocked;
        cx.notify();
    }

    /// ⌘S: commits now, asks first ([`CommitHeld`]), or says the window is
    /// locked. An open editor's value counts.
    pub fn request_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.results
            .update(cx, |grid, cx| grid.close_editor(window, cx));
        if self.pending_count(cx) == 0 || self.saving.is_some() {
            return;
        }
        match self.guard() {
            WriteGuard::Allowed => self.commit(cx),
            WriteGuard::Confirm => cx.emit(CommitHeld),
            WriteGuard::Locked => self.results.update(cx, |grid, cx| {
                grid.set_notice("Production is locked: unlock writes to commit", cx)
            }),
        }
    }

    /// Review: shows what a commit would run, in the confirmation, whatever
    /// the environment. An open editor's value counts.
    pub fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.results
            .update(cx, |grid, cx| grid.close_editor(window, cx));
        if self.pending_count(cx) > 0 && self.saving.is_none() {
            cx.emit(CommitHeld);
        }
    }

    /// What the confirmation shows before a commit: every statement, with
    /// its values written in, and Copy. A locked window shows it without
    /// letting it commit.
    pub fn commit_request(&self, cx: &App) -> Option<Request> {
        let (table, changes) = self.results.read(cx).pending_changes()?;
        let rows = changes.rows();
        let database = &self.database;
        let what = match self.environment {
            Environment::Production => {
                format!("{database} is a production database, unlocked in this window.")
            }
            other => format!("{database} is a {} database.", other.label().to_lowercase()),
        };
        let statements: Vec<String> = changes
            .statements_for(self.connection.engine(), &table.schema, &table.name)
            .iter()
            .map(db::preview)
            .collect();
        // One delete covers every row it removes: count statements, not rows.
        let running = match statements.len() {
            1 => "this statement".to_string(),
            count => format!("these {count} statements in one transaction"),
        };
        Some(Request {
            title: format!(
                "Save {} {} of {} to {database}?",
                thousands(rows),
                if rows == 1 { "row" } else { "rows" },
                table.qualified()
            ),
            message: format!("{what} Nothing has been written yet. Committing runs {running}."),
            statements,
            verb: format!("Commit to {database}"),
            copy: true,
            blocked: (self.guard() == WriteGuard::Locked)
                .then(|| "Production is locked: unlock writes to commit".to_string()),
        })
    }

    /// Writes the pending edits in one transaction, then reads the page
    /// again. On failure nothing was written and the edits stay.
    pub fn commit(&mut self, cx: &mut Context<Self>) {
        let Some((table, changes)) = self.results.read(cx).pending_changes() else {
            return;
        };
        if self.saving.is_some() {
            return;
        }
        self.commit_error = None;
        let connection = self.connection.clone();
        self.results.update(cx, |grid, cx| {
            grid.committing = true;
            cx.notify();
        });
        self.saving = Some(cx.spawn(async move |this, cx| {
            let result = db::run(async move {
                connection
                    .write_changes(&table.schema, &table.name, &changes)
                    .await
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                view.saving = None;
                view.results
                    .update(cx, |grid, cx| grid.finish_commit(result.is_ok(), cx));
                match result {
                    Ok(_) => view.load(view.current_request(), cx),
                    Err(error) => view.commit_error = Some(commit_error_text(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// ⌘I or + Row: an empty row after the others, to fill in and commit.
    pub fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving.is_some() || !self.connection.capabilities().edit_rows {
            return;
        }
        self.results.update(cx, |grid, cx| grid.add_row(window, cx));
    }

    /// ⌘⇧⌫: drops every pending edit.
    pub fn discard(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        self.commit_error = None;
        self.results.update(cx, |grid, cx| grid.discard_edits(cx));
        cx.notify();
    }

    /// The bar above the footer while edits are pending.
    fn pending_bar(&self, theme: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let count = self.pending_count(cx);
        if count == 0 {
            return None;
        }
        let saving = self.saving.is_some();
        let locked = self.guard() == WriteGuard::Locked;
        let status = match (&self.commit_error, saving) {
            (_, true) => "Committing…".to_string(),
            (Some(error), false) => error.clone(),
            (None, false) => format!(
                "{} {}",
                thousands(count),
                if count == 1 { "change" } else { "changes" }
            ),
        };
        Some(
            div()
                .flex_shrink_0()
                .h(px(32.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap_2()
                .bg(theme.surface_muted)
                .border_t_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex_shrink_0()
                        .size(px(8.0))
                        .rounded_full()
                        .bg(theme.env_staging),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(if self.commit_error.is_some() && !saving {
                            theme.danger
                        } else {
                            theme.text
                        })
                        .child(status),
                )
                .when(locked, |bar| {
                    bar.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child("Locked: unlock writes to commit"),
                    )
                })
                .child(
                    Button::new("review-edits", "Review")
                        .disabled(saving)
                        .on_click(cx.listener(|view, _, window, cx| view.review(window, cx))),
                )
                .child(
                    Button::new("discard-edits", "Discard")
                        .disabled(saving)
                        .on_click(cx.listener(|view, _, _, cx| view.discard(cx))),
                )
                .child(
                    Button::new("commit-edits", "Commit")
                        .primary()
                        .disabled(saving || locked)
                        .on_click(
                            cx.listener(|view, _, window, cx| view.request_commit(window, cx)),
                        ),
                ),
        )
    }

    #[cfg(test)]
    pub(crate) fn show_test_page(&mut self, rows: db::RowSet, cx: &mut Context<Self>) {
        let request = Rc::new(PageRequest::default());
        self.state = State::Loading(request.clone());
        self.finish_load(
            request,
            Ok(TablePage {
                columns: rows.columns.clone(),
                rows,
                pageable: true,
            }),
            cx,
        );
    }

    /// The columns left out, as restored or chosen.
    #[cfg(test)]
    pub fn hidden_columns(&self) -> &[String] {
        &self.hidden
    }

    /// How many columns the grid leaves out, for the footer's button. Key
    /// columns are always shown, whatever was saved.
    pub fn hidden_count(&self) -> usize {
        self.all_columns
            .iter()
            .filter(|column| !column.primary_key && self.hidden.contains(&column.name))
            .count()
    }

    /// Restores the columns hidden last time, before the first read.
    pub fn restore_hidden(&mut self, hidden: Vec<String>) {
        self.hidden = hidden;
    }

    /// The Columns checklist is open.
    #[cfg(test)]
    pub fn columns_menu_open(&self) -> bool {
        self.columns_menu
    }

    /// ⌥⌘F: opens or closes the checklist, once the columns are known.
    pub fn toggle_columns_menu(&mut self, cx: &mut Context<Self>) {
        self.columns_menu = !self.columns_menu && !self.all_columns.is_empty();
        cx.notify();
    }

    /// The footer's Columns button. It only opens: a click outside the
    /// checklist, the button included, has already closed it.
    pub fn open_columns_menu(&mut self, cx: &mut Context<Self>) {
        self.columns_menu = !self.all_columns.is_empty();
        cx.notify();
    }

    /// Shows only the columns not in `hidden`, reading the page again.
    /// Pending edits keep the rows on screen, as for a new filter.
    pub fn set_hidden(&mut self, hidden: Vec<String>, cx: &mut Context<Self>) {
        if hidden == self.hidden || !self.allow_new_rows(cx) {
            return;
        }
        self.hidden = hidden;
        cx.emit(ColumnsHidden(self.hidden.clone()));
        let request = self.current_request();
        self.load(request, cx);
        cx.notify();
    }

    /// Show or hide one column by name; key columns always stay.
    pub fn set_column_shown(&mut self, name: &str, show: bool, cx: &mut Context<Self>) {
        let hidden = toggled(&self.hidden, name, show);
        self.set_hidden(hidden, cx);
    }

    /// The checklist: Show all and Hide all, then a box per column. Key
    /// columns stay ticked: rows are written back by them.
    fn columns_menu(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self
            .all_columns
            .iter()
            .filter(|column| column.primary_key || !self.hidden.contains(&column.name))
            .count();
        let header =
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px(px(8.0))
                .pb(px(6.0))
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(format!("{shown} of {} shown", self.all_columns.len())),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(Button::new("columns-show-all", "Show all").on_click(
                            cx.listener(|view, _, _, cx| view.set_hidden(Vec::new(), cx)),
                        ))
                        .child(
                            Button::new("columns-hide-all", "Hide all").on_click(cx.listener(
                                |view, _, _, cx| {
                                    let hidden = all_but_key(&view.all_columns);
                                    view.set_hidden(hidden, cx);
                                },
                            )),
                        ),
                );
        let list = div()
            .id("columns-menu-list")
            .max_h(px(320.0))
            .overflow_y_scroll()
            .pt(px(4.0))
            .flex()
            .flex_col()
            .children(self.all_columns.iter().enumerate().map(|(index, column)| {
                let name = column.name.clone();
                let showing = column.primary_key || !self.hidden.contains(&column.name);
                let selector = format!("column-shown {}", column.name);
                div()
                    .id(("column-shown-row", index))
                    .debug_selector(move || selector.clone())
                    .px(px(8.0))
                    .py(px(2.0))
                    .child(
                        Checkbox::new(("column-shown", index), showing, column.name.clone())
                            .mono()
                            .disabled(column.primary_key)
                            .when(!column.primary_key, |checkbox| {
                                checkbox.on_click(cx.listener(move |view, _, _, cx| {
                                    view.set_column_shown(&name, !showing, cx);
                                }))
                            }),
                    )
            }));
        let menu = div()
            .id("columns-menu")
            .debug_selector(|| "columns-menu".to_owned())
            .w(px(240.0))
            .py(px(8.0))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(6.0))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                view.columns_menu = false;
                cx.notify();
            }))
            .child(header)
            .child(list);
        // Opens upward from the footer's Columns button, inside the window.
        div().absolute().bottom(px(4.0)).right(px(8.0)).child(
            deferred(
                anchored()
                    .anchor(gpui::Corner::BottomRight)
                    .snap_to_window_with_margin(px(8.0))
                    .child(menu),
            )
            .with_priority(1),
        )
    }

    /// Reads which columns are one-column foreign keys, the first time rows
    /// are read; without them (an error, a view) cells simply have no →.
    fn load_keys(&mut self, cx: &mut Context<Self>) {
        if self.keys_load.is_some() {
            return;
        }
        let connection = self.connection.clone();
        let table = self.table.clone();
        let results = self.results.downgrade();
        self.keys_load = Some(cx.spawn(async move |_, cx| {
            let keys =
                db::run(async move { connection.foreign_keys(&table.schema, &table.name).await })
                    .await;
            if let Ok(keys) = keys {
                let _ = results.update(cx, |grid, cx| grid.set_foreign_keys(keys, cx));
            }
        }));
    }

    /// Shows only the rows matching `conditions`, with them in the filter
    /// bar, such as a followed foreign key's `id = 2`. Pending edits keep the
    /// rows on screen, as for any new filter.
    pub fn show_where(&mut self, conditions: Vec<Condition>, cx: &mut Context<Self>) {
        let request = if matches!(self.state, State::Waiting) {
            PageRequest::default()
        } else if self.allow_new_rows(cx) {
            self.current_request()
        } else {
            return;
        };
        self.filters
            .update(cx, |bar, cx| bar.show(conditions.clone(), cx));
        self.load(request.with_filters(conditions), cx);
    }

    /// Reads the rows the first time the tab is shown.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, State::Waiting) {
            self.load(PageRequest::default(), cx);
        }
    }

    /// ⌘R: reads the page on screen again, with its filters and sort, or the
    /// read that failed. Pending edits keep it from replacing their rows.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.allow_new_rows(cx) {
            return;
        }
        self.total = None;
        let request = match &self.state {
            State::Failed(failure) => failure.request.clone(),
            State::Loading(request) => (**request).clone(),
            _ => self
                .page
                .as_ref()
                .map(|page| page.request.clone())
                .unwrap_or_default(),
        };
        self.load(request, cx);
    }

    /// The table and, for the page on screen, its filters and sort: what
    /// "Current view" exports.
    pub fn view(&self) -> (TableRef, Vec<Condition>, Option<Sort>) {
        let request = self.page.as_ref().map(|page| &page.request);
        (
            self.table.clone(),
            request.map_or_else(Vec::new, |request| request.conditions.clone()),
            request.and_then(|request| request.sort.clone()),
        )
    }

    pub fn results(&self) -> &Entity<ResultGrid> {
        &self.results
    }

    /// Compose sort and filter edits made during a read, but never carry a
    /// failed request into a different action. Only Retry repeats a failure.
    fn current_request(&self) -> PageRequest {
        match &self.state {
            State::Loading(request) => request.as_ref().clone(),
            _ => self
                .page
                .as_ref()
                .map_or_else(PageRequest::default, |page| page.request.clone()),
        }
    }

    fn load(&mut self, request: PageRequest, cx: &mut Context<Self>) {
        self.load_handle = None;
        self.load_task = None;
        self.load_keys(cx);

        let applying = self
            .page
            .as_ref()
            .map_or(&[][..], |page| &page.request.conditions)
            != request.conditions;
        self.filters
            .update(cx, |bar, cx| bar.set_applying(applying, cx));

        let connection = self.connection.clone();
        let schema = self.table.schema.clone();
        let name = self.table.name.clone();
        let hidden = self.hidden.clone();
        let pending = Rc::new(request.clone());
        self.state = State::Loading(pending.clone());
        let (handle, cancellation) = db::cancellable_read();
        self.load_handle = Some(handle);
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = db::run(async move {
                let page = db::PageRequest {
                    conditions: &request.conditions,
                    sort: request.sort.as_ref(),
                    offset: request.offset,
                    limit: ROW_LIMIT,
                    hidden: &hidden,
                };
                connection
                    .table_page_showing(&schema, &name, page, cancellation)
                    .await
            })
            .await;
            // A closed tab no longer needs the result.
            let _ = this.update(cx, |view, cx| view.finish_load(pending, result, cx));
        }));
        cx.notify();
    }

    fn finish_load(
        &mut self,
        request: Rc<PageRequest>,
        result: Result<TablePage, db::DbError>,
        cx: &mut Context<Self>,
    ) {
        if !matches!(&self.state, State::Loading(active) if Rc::ptr_eq(active, &request)) {
            return;
        }
        self.state = State::Ready;
        self.load_handle = None;
        self.filters
            .update(cx, |bar, cx| bar.set_applying(false, cx));
        match Rc::unwrap_or_clone(request).resolve(result) {
            Ok((page, read)) => {
                let TablePage { rows, columns, .. } = read;
                // Filters may use a hidden column too.
                self.all_columns = columns.clone();
                self.filters.update(cx, |bar, cx| {
                    bar.set_columns(columns, cx);
                    bar.set_applied(page.request.conditions.clone(), cx);
                });
                let empty = if page.request.conditions.is_empty() {
                    "This table has no rows."
                } else {
                    "No rows match these filters."
                };
                let editable = (page.pageable && self.connection.capabilities().edit_rows)
                    .then(|| self.table.clone());
                let first = page.request.offset + 1;
                let unfiltered = page.request.conditions.is_empty();
                self.results.update(cx, |grid, cx| {
                    grid.set_first_row(first, cx);
                    grid.set_empty_text(empty, cx);
                    grid.set_table_rows(rows, page.request.sort.clone(), cx);
                    grid.set_editable(editable, cx);
                });
                self.page = Some(page);
                if unfiltered && self.total.is_none() {
                    self.count_rows(cx);
                }
            }
            Err(failure) => self.state = State::Failed(failure),
        }
        cx.notify();
    }

    /// Reads the table's size for the footer, once per load of the tab.
    fn count_rows(&mut self, cx: &mut Context<Self>) {
        let connection = self.connection.clone();
        let (schema, name) = (self.table.schema.clone(), self.table.name.clone());
        let above = crate::settings::current(cx).count_estimate_above;
        self._count_task = Some(cx.spawn(async move |this, cx| {
            let counted =
                db::run(async move { connection.row_count(&schema, &name, above).await }).await;
            let _ = this.update(cx, |view, cx| {
                // A count that failed (or was too slow) just isn't shown.
                view.total = counted.ok();
                cx.notify();
            });
        }));
    }

    /// Whether rows are being read.
    pub fn is_loading(&self) -> bool {
        matches!(self.state, State::Loading(_))
    }

    /// ⌘. or Cancel: stops the read on the server at once. Rows already shown
    /// stay; the tab says the read was cancelled, with Retry.
    pub fn cancel_load(&mut self, cx: &mut Context<Self>) {
        let State::Loading(request) = &self.state else {
            return;
        };
        let request = request.as_ref().clone();
        if let Some(handle) = self.load_handle.take() {
            handle.cancel();
        }
        self.load_task = None;
        self.filters
            .update(cx, |bar, cx| bar.set_applying(false, cx));
        self.state = State::Failed(FailedRead {
            request,
            message: format!("{LOAD_CANCELLED}."),
            retryable: true,
            cancelled: true,
        });
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if let State::Failed(failure) = &self.state {
            self.load(failure.request.clone(), cx);
        }
    }

    fn turn_page(&mut self, turn: Turn, cx: &mut Context<Self>) {
        if !self.allow_new_rows(cx) {
            return;
        }
        let Some(page) = &self.page else {
            return;
        };
        if let Some(offset) = page.target_offset(turn, matches!(self.state, State::Loading(_))) {
            self.load(
                PageRequest {
                    offset,
                    ..page.request.clone()
                },
                cx,
            );
        }
    }

    /// ⌘F: opens the filter bar on the selected cell's column, or focuses it.
    pub fn show_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let column = self.results.read(cx).selected_column();
        self.filters
            .update(cx, |bar, cx| bar.open(column, window, cx));
    }

    /// How many filters the shown rows were read with.
    pub fn filter_count(&self) -> usize {
        self.page
            .as_ref()
            .map_or(0, |page| page.request.conditions.len())
    }

    /// The visible page, its row count or selection, and the read status.
    pub fn summary(&self, cx: &App) -> SharedString {
        let Some(page) = &self.page else {
            return match &self.state {
                State::Waiting | State::Ready => "",
                State::Loading(_) => "Loading rows…",
                State::Failed(failure) if failure.cancelled => LOAD_CANCELLED,
                State::Failed(_) => "Could not load rows",
            }
            .into();
        };
        let count = self
            .results
            .read(cx)
            .page_summary(page.pageable)
            .unwrap_or_default();
        let mut summary = format!("Page {} · {count}", thousands(page.request.page_number()));
        // The table's size, while no filter narrows the rows.
        if page.request.conditions.is_empty() {
            match self.total {
                Some(db::RowCount::Exact(total)) => {
                    summary.push_str(&format!(" of {}", thousands(total as usize)))
                }
                Some(db::RowCount::Estimated(total)) => {
                    summary.push_str(&format!(" of about {}", thousands(total as usize)))
                }
                None => {}
            }
        }
        if !page.pageable {
            summary.push_str(" · No usable primary key");
        }
        if matches!(self.state, State::Loading(_)) {
            summary.push_str(" · Loading…");
        }
        summary.into()
    }

    pub fn pager(view: &Entity<Self>, cx: &App) -> Option<impl IntoElement> {
        let table = view.read(cx);
        let page = table.page.as_ref().filter(|page| page.pageable)?;
        let busy = matches!(table.state, State::Loading(_));
        let button = |id, label, turn| {
            let view = view.downgrade();
            Button::new(id, label)
                .disabled(page.target_offset(turn, busy).is_none())
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |table, cx| table.turn_page(turn, cx));
                })
        };
        let add = table.connection.capabilities().edit_rows.then(|| {
            let view = view.downgrade();
            Button::new("add-row", "+ Row")
                .disabled(table.saving.is_some())
                .on_click(move |_, window, cx| {
                    let _ = view.update(cx, |table, cx| table.add_row(window, cx));
                })
        });
        let cancel = busy.then(|| {
            let view = view.downgrade();
            Button::new(
                "cancel-load",
                format!("Cancel  {}", shortcut("⌘.", "Ctrl+.")),
            )
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |table, cx| table.cancel_load(cx));
            })
        });
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .gap_1()
                .children(cancel)
                .children(add)
                .child(button("page-prev", "Prev", Turn::Prev))
                .child(button("page-next", "Next", Turn::Next)),
        )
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
        let root = div().size_full().flex().flex_col().bg(theme.surface);
        let pending = self.pending_bar(theme, cx);
        let columns_menu = self
            .columns_menu
            .then(|| self.columns_menu(theme, cx).into_any_element());
        let retry = || {
            Button::new("retry-rows", "Retry")
                .on_click(cx.listener(|view, _, _, cx| view.retry(cx)))
        };

        let failure = match &self.state {
            State::Failed(failure) => Some(failure),
            _ => None,
        };
        if self.page.is_none() {
            return match failure {
                Some(failure) => root.child(
                    Self::message(theme, failure.message.clone())
                        .when(failure.retryable, |message| message.child(retry())),
                ),
                None => root.child(
                    Self::message(theme, format!("Loading {}…", self.table.qualified())).when(
                        self.is_loading(),
                        |message| {
                            message.child(
                                Button::new(
                                    "cancel-first-load",
                                    format!("Cancel  {}", shortcut("⌘.", "Ctrl+.")),
                                )
                                .on_click(cx.listener(|view, _, _, cx| view.cancel_load(cx))),
                            )
                        },
                    ),
                ),
            };
        };
        root.key_context(CONTEXT)
            .on_action(
                cx.listener(|view, _: &CommitEdits, window, cx| view.request_commit(window, cx)),
            )
            .on_action(cx.listener(|view, _: &DiscardEdits, _, cx| view.discard(cx)))
            .on_action(cx.listener(|view, _: &AddRow, window, cx| view.add_row(window, cx)))
            .on_action(cx.listener(|view, _: &CancelLoad, _, cx| view.cancel_load(cx)))
            .on_action(cx.listener(|view, _: &ChooseColumns, _, cx| view.toggle_columns_menu(cx)))
            .relative()
            .children(columns_menu)
            .child(self.filters.clone())
            .when_some(failure, |root, failure| {
                let recover_at_first = failure.request.offset > 0;
                root.child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(8.0))
                        .py(px(4.0))
                        .bg(theme.surface_muted)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .text_color(if failure.cancelled {
                                    theme.text_muted
                                } else {
                                    theme.danger
                                })
                                .child(failure.message.clone()),
                        )
                        .when(failure.retryable, |banner| banner.child(retry()))
                        .when(recover_at_first, |banner| {
                            banner.child(Button::new("first-page", "Reload first page").on_click(
                                cx.listener(|view, _, _, cx| {
                                    view.load(
                                        PageRequest {
                                            offset: 0,
                                            ..view.current_request()
                                        },
                                        cx,
                                    );
                                }),
                            ))
                        }),
                )
            })
            .child(div().flex_1().min_h(px(0.0)).child(self.results.clone()))
            .children(pending)
    }
}

/// Why a commit wrote nothing, in the bar. A server error is the server's
/// own message, not a connection failure.
fn commit_error_text(error: &db::DbError) -> String {
    match error {
        db::DbError::Failed(detail) => format!("Nothing was saved: {detail}"),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Operator, RowSet};

    fn filter() -> Condition {
        Condition {
            column: "id".into(),
            operator: Operator::Greater,
            value: "100".into(),
        }
    }

    fn empty(pageable: bool) -> TablePage {
        TablePage {
            columns: Vec::new(),
            rows: RowSet {
                columns: Vec::new(),
                rows: Vec::new(),
                truncated: false,
            },
            pageable,
        }
    }

    #[test]
    fn toggling_a_column_adds_or_removes_only_its_name() {
        let hidden = vec!["email".to_string()];
        assert_eq!(toggled(&hidden, "note", false), ["email", "note"]);
        assert_eq!(toggled(&hidden, "email", true), Vec::<String>::new());
        // Hiding twice keeps one entry.
        assert_eq!(toggled(&hidden, "email", false), ["email"]);
    }

    #[test]
    fn hide_all_keeps_the_primary_key() {
        let column = |name: &str, primary_key| db::Column {
            name: name.into(),
            type_name: "text".into(),
            sql_type: "text".into(),
            primary_key,
        };
        let columns = [
            column("id", true),
            column("name", false),
            column("email", false),
        ];
        assert_eq!(all_but_key(&columns), ["name", "email"]);
    }

    #[gpui::test]
    fn the_columns_checklist_hides_and_shows_columns(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            super::super::bind_keys(cx);
            crate::ui::components::bind_text_field_keys(cx);
        });
        let (view, cx) = cx.add_window_view(|_, cx| {
            TableView::new(
                TableRef::new("public", "customers"),
                Connection::unconnected(),
                Environment::Local,
                false,
                "billing".into(),
                cx,
            )
        });
        let column = |name: &str, primary_key| db::Column {
            name: name.into(),
            type_name: "text".into(),
            sql_type: "text".into(),
            primary_key,
        };
        let rows = RowSet {
            columns: vec![
                column("id", true),
                column("name", false),
                column("email", false),
            ],
            rows: vec![vec![
                Some("1".into()),
                Some("Ada".into()),
                Some("a@x".into()),
            ]],
            truncated: false,
        };
        let saved = Rc::new(std::cell::RefCell::new(Vec::<Vec<String>>::new()));
        let seen = saved.clone();
        cx.update(|window, cx| {
            cx.subscribe(&view, move |_, event: &ColumnsHidden, _| {
                seen.borrow_mut().push(event.0.clone())
            })
            .detach();
            window.activate_window();
            view.update(cx, |view, cx| view.show_test_page(rows, cx));
            window.focus(view.read(cx).results.read(cx).focus_handle());
        });
        cx.run_until_parked();

        // ⌥⌘F opens the checklist; it lists every column.
        cx.simulate_keystrokes("alt-cmd-f");
        cx.update(|_, cx| assert!(view.read(cx).columns_menu_open()));
        cx.run_until_parked();
        let email = cx
            .debug_bounds("column-shown email")
            .expect("a box for email");
        assert!(cx.debug_bounds("column-shown id").is_some());

        // Unticking email hides it, and the choice is handed on for saving.
        cx.simulate_click(email.center(), gpui::Modifiers::none());
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(view.hidden_columns(), ["email"]);
            assert_eq!(view.hidden_count(), 1);
            // Its read leaves the column out.
            assert!(matches!(view.state, State::Loading(_)));
        });
        assert_eq!(saved.borrow().last().unwrap(), &["email"]);

        // Hide all keeps the key; Show all brings everything back.
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.state = State::Ready;
                let hidden = all_but_key(&view.all_columns);
                view.set_hidden(hidden, cx);
            })
        });
        cx.update(|_, cx| assert_eq!(view.read(cx).hidden_columns(), ["name", "email"]));
        cx.update(|_, cx| view.update(cx, |view, cx| view.set_hidden(Vec::new(), cx)));
        cx.update(|_, cx| assert_eq!(view.read(cx).hidden_count(), 0));
        assert_eq!(saved.borrow().len(), 3);
        assert!(saved.borrow().last().unwrap().is_empty());

        // ⌥⌘F again closes it.
        cx.simulate_keystrokes("alt-cmd-f");
        cx.update(|_, cx| assert!(!view.read(cx).columns_menu_open()));
    }

    #[test]
    fn sorting_resets_the_offset_and_toggles_only_the_same_column() {
        let initial = PageRequest {
            conditions: vec![filter()],
            offset: ROW_LIMIT,
            ..Default::default()
        };
        let first = initial.with_sort("id");
        assert_eq!(first.offset, 0);
        assert_eq!(first.conditions, [filter()]);
        assert_eq!(
            first.sort.as_ref().unwrap().direction,
            SortDirection::Ascending
        );
        let second = first.with_sort("id");
        assert_eq!(
            second.sort.as_ref().unwrap().direction,
            SortDirection::Descending
        );
        assert_eq!(
            second.with_sort("name").sort.unwrap().direction,
            SortDirection::Ascending
        );
    }

    #[test]
    fn applying_filters_resets_the_offset_without_changing_sort() {
        let mut request = PageRequest::default().with_sort("id");
        request.offset = ROW_LIMIT;
        let filtered = request.clone().with_filters(vec![filter()]);
        assert_eq!(filtered.offset, 0);
        assert_eq!(filtered.sort, request.sort);
    }

    #[test]
    fn page_turns_respect_bounds_lookahead_and_in_flight_reads() {
        let mut page = VisiblePage {
            request: PageRequest::default(),
            pageable: true,
            has_more: true,
        };
        assert_eq!(page.target_offset(Turn::Prev, false), None);
        assert_eq!(page.target_offset(Turn::Next, false), Some(ROW_LIMIT));
        assert_eq!(page.target_offset(Turn::Next, true), None);
        page.request.offset = ROW_LIMIT;
        page.has_more = false;
        assert_eq!(page.target_offset(Turn::Next, false), None);
        assert_eq!(page.target_offset(Turn::Prev, false), Some(0));
        assert_eq!(page.target_offset(Turn::Prev, true), None);
    }

    #[test]
    fn an_empty_later_page_keeps_the_attempt_for_retry() {
        let mut request = PageRequest::default()
            .with_sort("id")
            .with_filters(vec![filter()]);
        request.offset = ROW_LIMIT;
        let Err(failure) = request.clone().resolve(Ok(empty(true))) else {
            panic!("an empty later page must not replace the visible rows");
        };
        assert_eq!(failure.request.offset, request.offset);
        assert_eq!(failure.request.conditions, request.conditions);
        assert_eq!(failure.request.sort, request.sort);
        assert!(failure.message.contains("Page 2"));
    }

    #[test]
    fn the_first_page_can_be_empty() {
        assert!(PageRequest::default().resolve(Ok(empty(true))).is_ok());
    }

    #[test]
    fn a_keyless_read_is_always_a_first_page_preview() {
        let request = PageRequest {
            offset: ROW_LIMIT,
            ..Default::default()
        };
        let mut response = empty(false);
        response.rows.truncated = true;
        let Ok((page, _)) = request.resolve(Ok(response)) else {
            panic!("a keyless read returns a preview at offset zero");
        };
        assert_eq!(page.request.page_number(), 1);
        assert_eq!(page.target_offset(Turn::Next, false), None);
    }

    /// A `customers` tab in `environment`, showing three rows, with the
    /// grid focused. `unlocked` is the window's production lock.
    fn customers_tab(
        cx: &mut gpui::TestAppContext,
        environment: Environment,
        unlocked: bool,
    ) -> (Entity<TableView>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            super::super::bind_keys(cx);
            crate::ui::components::bind_text_field_keys(cx);
        });
        let (view, cx) = cx.add_window_view(|_, cx| {
            TableView::new(
                TableRef::new("public", "customers"),
                Connection::unconnected(),
                environment,
                unlocked,
                "billing".into(),
                cx,
            )
        });
        let column = |name: &str, sql_type: &str, primary_key| db::Column {
            name: name.into(),
            type_name: sql_type.into(),
            sql_type: sql_type.into(),
            primary_key,
        };
        let rows = RowSet {
            columns: vec![column("id", "integer", true), column("name", "text", false)],
            rows: (1..=3)
                .map(|id| vec![Some(id.to_string()), Some(format!("Name {id}"))])
                .collect(),
            truncated: false,
        };
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| {
                view.state = State::Ready;
                view.page = Some(VisiblePage {
                    request: PageRequest::default(),
                    pageable: true,
                    has_more: false,
                });
                let table = view.table.clone();
                view.results.update(cx, |grid, cx| {
                    grid.set_table_rows(rows, None, cx);
                    grid.set_editable(Some(table), cx);
                });
            });
            window.focus(view.read(cx).results.read(cx).focus_handle());
        });
        cx.run_until_parked();
        // Row 1's name becomes "Ada".
        cx.simulate_keystrokes("down right enter");
        cx.simulate_input("Ada");
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| assert_eq!(view.read(cx).pending_count(cx), 1));
        (view, cx)
    }

    fn held(
        view: &Entity<TableView>,
        cx: &mut gpui::VisualTestContext,
    ) -> Rc<std::cell::Cell<usize>> {
        let count = Rc::new(std::cell::Cell::new(0));
        let seen = count.clone();
        cx.update(|_, cx| {
            cx.subscribe(view, move |_, _: &CommitHeld, _| seen.set(seen.get() + 1))
                .detach()
        });
        count
    }

    fn notice(view: &Entity<TableView>, cx: &mut gpui::VisualTestContext) -> String {
        cx.update(|_, cx| view.read(cx).summary(cx).to_string())
    }

    #[gpui::test]
    fn a_sqlite_edit_is_reviewed_with_sqlites_own_statement(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        std::fs::File::create(&path).unwrap();
        let mut config = db::ConnectionConfig {
            host: String::new(),
            port: 0,
            database: path.display().to_string(),
            user: String::new(),
            password: String::new(),
            tls_mode: db::TlsMode::Disable,
            extras: Default::default(),
        };
        config.extras.engine = db::Engine::Sqlite;
        // The review reads nothing: a runtime of the test's own is enough.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let connection = runtime
            .block_on(Connection::connect(
                config,
                std::time::Duration::from_secs(5),
            ))
            .unwrap();
        assert!(connection.capabilities().edit_rows);

        cx.update(|cx| {
            super::super::bind_keys(cx);
            crate::ui::components::bind_text_field_keys(cx);
        });
        let (view, cx) = cx.add_window_view(|_, cx| {
            TableView::new(
                TableRef::new("main", "notes"),
                connection,
                Environment::Staging,
                false,
                "notes.db".into(),
                cx,
            )
        });
        let column = |name: &str, primary_key| db::Column {
            name: name.into(),
            type_name: String::new(),
            sql_type: String::new(),
            primary_key,
        };
        // As SQLite's page reads a table without a key: `rowid` first.
        let rows = RowSet {
            columns: vec![column("rowid", true), column("body", false)],
            rows: (1..=2)
                .map(|id| vec![Some(id.to_string()), Some(format!("note {id}"))])
                .collect(),
            truncated: false,
        };
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| {
                view.state = State::Ready;
                view.page = Some(VisiblePage {
                    request: PageRequest::default(),
                    pageable: true,
                    has_more: false,
                });
                let table = view.table.clone();
                view.results.update(cx, |grid, cx| {
                    grid.set_table_rows(rows, None, cx);
                    grid.set_editable(Some(table), cx);
                });
            });
            window.focus(view.read(cx).results.read(cx).focus_handle());
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("down right enter");
        cx.simulate_input("It's mine");
        cx.simulate_keystrokes("enter");
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(request.title, "Save 1 row of main.notes to notes.db?");
        assert_eq!(
            request.statements,
            ["update \"main\".\"notes\" set \"body\" = 'It''s mine' where \"rowid\" = '1';"]
        );
    }

    #[gpui::test]
    fn staging_asks_with_every_statement_before_committing(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        let held = held(&view, cx);
        cx.simulate_keystrokes("cmd-s");
        assert_eq!(held.get(), 1);
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(request.title, "Save 1 row of public.customers to billing?");
        assert_eq!(request.verb, "Commit to billing");
        assert_eq!(
            request.message,
            "billing is a staging database. Nothing has been written yet. \
             Committing runs this statement."
        );
        assert_eq!(
            request.statements,
            ["update \"public\".\"customers\" set \"name\" = 'Ada'::text where \"id\" = '1'::integer;"]
        );
        // Asking wrote nothing: the edit is still pending.
        cx.update(|_, cx| assert_eq!(view.read(cx).pending_count(cx), 1));
    }

    #[gpui::test]
    fn the_editors_value_counts_when_committing_from_it(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        let held = held(&view, cx);
        // ⌘S while still typing in row 2: that value is part of the commit.
        cx.simulate_keystrokes("down enter");
        cx.simulate_input("Grace");
        cx.simulate_keystrokes("cmd-s");
        assert_eq!(held.get(), 1);
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(view.pending_count(cx), 2);
            assert_eq!(view.commit_request(cx).unwrap().statements.len(), 2);
        });
    }

    #[gpui::test]
    fn locked_production_refuses_and_unlocked_production_asks(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Production, false);
        let held = held(&view, cx);
        cx.simulate_keystrokes("cmd-s");
        assert_eq!(held.get(), 0);
        assert!(
            notice(&view, cx).ends_with("Production is locked: unlock writes to commit"),
            "{}",
            notice(&view, cx)
        );
        cx.update(|_, cx| view.update(cx, |view, cx| view.set_unlocked(true, cx)));
        cx.simulate_keystrokes("cmd-s");
        assert_eq!(held.get(), 1);
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert!(request
            .message
            .starts_with("billing is a production database, unlocked in this window."));
    }

    #[gpui::test]
    fn pending_edits_refuse_new_rows_until_discarded(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        let loading = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| matches!(view.read(cx).state, State::Loading(_)))
        };
        // Sorting would replace the rows, and with them the edit.
        cx.update(|_, cx| {
            let results = view.read(cx).results.clone();
            results.update(cx, |_, cx| cx.emit(SortColumn("name".into())));
        });
        assert!(!loading(cx));
        assert!(notice(&view, cx).ends_with(PENDING_FIRST));
        cx.update(|_, cx| view.update(cx, |view, cx| view.turn_page(Turn::Next, cx)));
        assert!(!loading(cx));

        // ⌘⇧⌫ drops the edit; then sorting reads again.
        cx.simulate_keystrokes("cmd-shift-backspace");
        cx.update(|_, cx| assert_eq!(view.read(cx).pending_count(cx), 0));
        assert!(
            !notice(&view, cx).contains(PENDING_FIRST),
            "the notice goes too"
        );
        cx.update(|_, cx| {
            let results = view.read(cx).results.clone();
            results.update(cx, |_, cx| cx.emit(SortColumn("name".into())));
        });
        assert!(loading(cx));
    }

    #[gpui::test]
    fn review_shows_the_statements_anywhere_but_locked_cannot_commit(
        cx: &mut gpui::TestAppContext,
    ) {
        // A local connection commits on ⌘S without asking; Review still shows it.
        let (view, cx) = customers_tab(cx, Environment::Local, false);
        let held = held(&view, cx);
        cx.update(|window, cx| view.update(cx, |view, cx| view.review(window, cx)));
        assert_eq!(held.get(), 1);
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert!(request.copy);
        assert_eq!(request.blocked, None);
        let commit = cx.update(|_, cx| view.read(cx).results.read(cx).pending_changes().unwrap());
        assert_eq!(
            request.statements,
            commit
                .1
                .statements("public", "customers")
                .iter()
                .map(db::preview)
                .collect::<Vec<_>>(),
            "the review shows exactly what the commit sends"
        );
    }

    #[gpui::test]
    fn a_locked_window_reviews_without_committing(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Production, false);
        let held = held(&view, cx);
        cx.update(|window, cx| view.update(cx, |view, cx| view.review(window, cx)));
        assert_eq!(held.get(), 1);
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(
            request.blocked.as_deref(),
            Some("Production is locked: unlock writes to commit")
        );
    }

    #[gpui::test]
    fn command_i_adds_a_row_that_commits_as_an_insert(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        // ⌘I: a fourth row, editing `name` (the key fills itself in).
        cx.simulate_keystrokes("cmd-i");
        cx.simulate_input("Edsger");
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            let view = view.read(cx);
            let grid = view.results.read(cx);
            assert_eq!(view.pending_count(cx), 2, "the edit and the new row");
            assert_eq!(
                grid.summary().as_deref(),
                Some("Row 4 of 4"),
                "the new row counts"
            );
            let details = grid.details().unwrap();
            assert_eq!(details.fields[0].value, None, "id takes its default");
            assert_eq!(details.fields[1].value.as_deref(), Some("Edsger"));
        });
        // A second, untouched row: every column takes its default.
        cx.simulate_keystrokes("cmd-i escape");
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(request.title, "Save 3 rows of public.customers to billing?");
        assert_eq!(
            request.statements,
            [
                "update \"public\".\"customers\" set \"name\" = 'Ada'::text where \"id\" = '1'::integer;",
                "insert into \"public\".\"customers\" (\"name\") values ('Edsger'::text);",
                "insert into \"public\".\"customers\" default values;",
            ]
        );
        // Discard drops the new rows too.
        cx.simulate_keystrokes("cmd-shift-backspace");
        cx.update(|_, cx| {
            let view = view.read(cx);
            let grid = view.results.read(cx);
            assert_eq!(view.pending_count(cx), 0);
            // The selection was on a row that is gone: nothing is selected.
            assert_eq!(grid.summary().as_deref(), Some("3 rows"));
            assert!(grid.details().is_none());
        });
    }

    #[gpui::test]
    fn delete_marks_rows_that_commit_as_one_delete(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        // Row 1 has the "Ada" edit. Select rows 2 and 3 with Space and delete.
        cx.simulate_keystrokes("down space down space backspace");
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(
            request.statements,
            [
                "update \"public\".\"customers\" set \"name\" = 'Ada'::text where \"id\" = '1'::integer;",
                "delete from \"public\".\"customers\" where \"id\" in ('2'::integer, '3'::integer);",
            ]
        );
        assert_eq!(request.title, "Save 3 rows of public.customers to billing?");

        // A row to delete can't be edited; Enter says how to keep it.
        cx.simulate_keystrokes("escape enter");
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert!(!view.results.read(cx).is_editing());
            assert!(view
                .summary(cx)
                .ends_with("This row will be deleted: press Delete to keep it"));
        });

        // Delete again on row 3 keeps it; on row 1, the edit goes with it.
        cx.simulate_keystrokes("delete up up delete");
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(
            request.statements,
            [
                "delete from \"public\".\"customers\" where \"id\" in ('1'::integer, '2'::integer);",
            ]
        );
        // Two rows, one statement.
        assert_eq!(request.title, "Save 2 rows of public.customers to billing?");
        assert!(request.message.ends_with("Committing runs this statement."));
    }

    #[gpui::test]
    fn delete_on_an_added_row_removes_it(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        cx.simulate_keystrokes("cmd-i escape");
        cx.update(|_, cx| assert_eq!(view.read(cx).pending_count(cx), 2));
        cx.simulate_keystrokes("delete");
        cx.update(|_, cx| {
            let view = view.read(cx);
            let grid = view.results.read(cx);
            assert_eq!(view.pending_count(cx), 1, "only the Ada edit is left");
            // The selection moves to the last row that is still there.
            assert_eq!(grid.summary().as_deref(), Some("Row 3 of 3"));
        });
    }

    #[gpui::test]
    fn option_backspace_sets_null_and_shift_sets_the_default(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        // Row 1's name (now "Ada") becomes NULL; row 2's takes its default.
        cx.simulate_keystrokes("alt-backspace down alt-shift-backspace");
        // Enter and Enter again on the NULL keeps it NULL, not an empty string.
        cx.simulate_keystrokes("up enter enter");
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(
            request.statements,
            [
                "update \"public\".\"customers\" set \"name\" = null where \"id\" = '1'::integer;",
                "update \"public\".\"customers\" set \"name\" = default where \"id\" = '2'::integer;",
            ]
        );

        // With rows selected, that column of each; rows to delete are skipped.
        cx.simulate_keystrokes("down down delete up space up space down down space");
        cx.simulate_keystrokes("alt-backspace");
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(
            request.statements,
            [
                "update \"public\".\"customers\" set \"name\" = null where \"id\" = '1'::integer;",
                "update \"public\".\"customers\" set \"name\" = null where \"id\" = '2'::integer;",
                "delete from \"public\".\"customers\" where \"id\" in ('3'::integer);",
            ]
        );
    }

    #[gpui::test]
    fn null_and_default_are_refused_on_rows_to_delete(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        cx.simulate_keystrokes("delete alt-shift-backspace");
        assert!(notice(&view, cx).ends_with("This row will be deleted: press Delete to keep it"));
        cx.update(|_, cx| assert_eq!(view.read(cx).pending_count(cx), 1));
    }

    #[gpui::test]
    fn an_inspector_edit_and_a_grid_edit_of_a_cell_are_one_change(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        let results = cx.update(|_, cx| view.read(cx).results.clone());
        // Row 1's name has the grid's "Ada"; the inspector types over it.
        cx.update(|_, cx| {
            let details = results.read(cx).details().unwrap();
            assert_eq!(details.indices, [0]);
            assert!(details.editable && details.fields[1].pending);
            assert!(!details.fields[0].pending);
            results.update(cx, |grid, cx| grid.set_text_at(&[0], 1, "Lovelace", cx));
        });
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(
            request.statements,
            ["update \"public\".\"customers\" set \"name\" = 'Lovelace'::text where \"id\" = '1'::integer;"]
        );
        cx.update(|_, cx| assert_eq!(view.read(cx).pending_count(cx), 1));

        // Back to the value read: no change left, as in the grid.
        cx.update(|_, cx| results.update(cx, |grid, cx| grid.set_text_at(&[0], 1, "Name 1", cx)));
        cx.update(|_, cx| assert_eq!(view.read(cx).pending_count(cx), 0));
    }

    #[gpui::test]
    fn an_inspector_edit_of_several_rows_skips_rows_to_delete(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        let results = cx.update(|_, cx| view.read(cx).results.clone());
        // Rows 2 and 3 selected; row 3 marked for deletion first.
        cx.simulate_keystrokes("down down delete up space down space");
        cx.update(|_, cx| {
            let rows = results.read(cx).details().unwrap().indices;
            assert_eq!(rows, [1, 2]);
            results.update(cx, |grid, cx| {
                assert!(grid.may_edit_rows(&rows, cx));
                grid.set_text_at(&rows, 1, "Same", cx);
                assert!(!grid.may_edit_rows(&[2], cx), "only a row to delete");
            });
        });
        assert!(notice(&view, cx).ends_with("This row will be deleted: press Delete to keep it"));
        let request = cx.update(|_, cx| view.read(cx).commit_request(cx).unwrap());
        assert_eq!(
            request.statements,
            [
                "update \"public\".\"customers\" set \"name\" = 'Ada'::text where \"id\" = '1'::integer;",
                "update \"public\".\"customers\" set \"name\" = 'Same'::text where \"id\" = '2'::integer;",
                "delete from \"public\".\"customers\" where \"id\" in ('3'::integer);",
            ]
        );
    }

    #[gpui::test]
    fn command_period_cancels_a_load_and_keeps_the_rows(cx: &mut gpui::TestAppContext) {
        let (view, cx) = customers_tab(cx, Environment::Staging, false);
        // Drop the Ada edit, then start reading the next page.
        cx.simulate_keystrokes("cmd-shift-backspace");
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let request = PageRequest {
                    offset: ROW_LIMIT,
                    ..view.current_request()
                };
                view.load(request, cx);
            })
        });
        cx.update(|_, cx| assert!(view.read(cx).is_loading()));
        cx.simulate_keystrokes("cmd-.");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert!(!view.is_loading());
            let State::Failed(failure) = &view.state else {
                panic!("not cancelled");
            };
            assert!(failure.cancelled && failure.retryable);
            assert_eq!(failure.message, "Loading cancelled.");
            assert_eq!(
                failure.request.offset, ROW_LIMIT,
                "Retry reads that page again"
            );
            // The rows on screen stay.
            assert_eq!(view.page.as_ref().unwrap().request.offset, 0);
            assert_eq!(
                view.results.read(cx).summary().as_deref(),
                Some("Row 1 of 3")
            );
        });
        // ⌘. with nothing loading does nothing.
        cx.simulate_keystrokes("cmd-.");
        cx.update(|_, cx| assert!(matches!(view.read(cx).state, State::Failed(_))));
    }
}
