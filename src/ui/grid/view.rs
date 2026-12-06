//! One table's tab: its filter bar over a [`ResultGrid`] of its rows.

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, Context, Entity, SharedString, Subscription, Task, Window};

use super::filters::{ApplyFilters, FilterBar};
use super::model::thousands;
use super::result::{ResultGrid, SortColumn};
use crate::db::{self, Condition, Connection, RowSet, Sort, SortDirection, TablePage};
use crate::theme::Theme;
use crate::ui::components::Button;
use crate::ui::tabs::TableRef;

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
    ) -> Result<(VisiblePage, RowSet), FailedRead> {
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
                Ok((visible, page.rows))
            }
            Err(error) => Err(FailedRead {
                request: self,
                retryable: !matches!(error, db::DbError::UnsupportedSort(_)),
                message: error.to_string(),
            }),
        }
    }
}

struct FailedRead {
    request: PageRequest,
    message: String,
    retryable: bool,
}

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
    results: Entity<ResultGrid>,
    filters: Entity<FilterBar>,
    /// The handle stops the server read; dropping the task stops UI delivery.
    load_handle: Option<db::ReadHandle>,
    load_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl TableView {
    /// A tab for `table`. It reads nothing until [`Self::ensure_loaded`], so
    /// tabs restored behind the front one cost the database nothing.
    pub fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let filters = cx.new(|_| FilterBar::new());
        let results = cx.new(ResultGrid::new);
        let _subscriptions = vec![
            cx.subscribe(&filters, |view, _, event: &ApplyFilters, cx| {
                let request = view.current_request();
                if request.conditions != event.0 {
                    view.load(request.with_filters(event.0.clone()), cx);
                }
            }),
            cx.subscribe(&results, |view, _, event: &SortColumn, cx| {
                view.load(view.current_request().with_sort(&event.0), cx);
            }),
            // The footer and inspector follow the grid's selection.
            cx.observe(&results, |_, _, cx| cx.notify()),
        ];
        Self {
            table,
            connection,
            state: State::Waiting,
            page: None,
            results,
            filters,
            load_handle: None,
            load_task: None,
            _subscriptions,
        }
    }

    /// Reads the rows the first time the tab is shown.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, State::Waiting) {
            self.load(PageRequest::default(), cx);
        }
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
        let pending = Rc::new(request.clone());
        self.state = State::Loading(pending.clone());
        let (handle, cancellation) = db::cancellable_read();
        self.load_handle = Some(handle);
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = db::run(async move {
                connection
                    .table_page(
                        &schema,
                        &name,
                        &request.conditions,
                        request.sort.as_ref(),
                        request.offset,
                        ROW_LIMIT,
                        cancellation,
                    )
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
            Ok((page, rows)) => {
                self.filters.update(cx, |bar, cx| {
                    bar.set_columns(rows.columns.clone(), cx);
                    bar.set_applied(page.request.conditions.clone(), cx);
                });
                let empty = if page.request.conditions.is_empty() {
                    "This table has no rows."
                } else {
                    "No rows match these filters."
                };
                let editable = page.pageable.then(|| self.table.clone());
                self.results.update(cx, |grid, cx| {
                    grid.set_empty_text(empty, cx);
                    grid.set_table_rows(rows, page.request.sort.clone(), cx);
                    grid.set_editable(editable, cx);
                });
                self.page = Some(page);
            }
            Err(failure) => self.state = State::Failed(failure),
        }
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if let State::Failed(failure) = &self.state {
            self.load(failure.request.clone(), cx);
        }
    }

    fn turn_page(&mut self, turn: Turn, cx: &mut Context<Self>) {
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
            return match self.state {
                State::Waiting | State::Ready => "",
                State::Loading(_) => "Loading rows…",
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
        Some(
            div()
                .flex()
                .flex_shrink_0()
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
                None => root.child(Self::message(
                    theme,
                    format!("Loading {}…", self.table.qualified()),
                )),
            };
        };
        root.child(self.filters.clone())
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
                                .text_color(theme.danger)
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Operator;

    fn filter() -> Condition {
        Condition {
            column: "id".into(),
            operator: Operator::Greater,
            value: "100".into(),
        }
    }

    fn empty(pageable: bool) -> TablePage {
        TablePage {
            rows: RowSet {
                columns: Vec::new(),
                rows: Vec::new(),
                truncated: false,
            },
            pageable,
        }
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
}
