//! One table's tab: its filter bar over a [`ResultGrid`] of its rows.

use gpui::{div, prelude::*, px, App, Context, Entity, SharedString, Subscription, Task, Window};

use super::filters::{ApplyFilters, FilterBar};
use super::result::ResultGrid;
use crate::db::{self, Connection};
use crate::theme::Theme;
use crate::ui::components::Button;
use crate::ui::tabs::TableRef;

/// design.md §8: the result cap. Reading more needs paging (not built yet).
pub const ROW_LIMIT: usize = 1_000;

enum State {
    /// Opened without reading yet: a restored tab that isn't in front.
    Waiting,
    Loading,
    Ready,
    Failed(String),
}

pub struct TableView {
    table: TableRef,
    connection: Connection,
    state: State,
    results: Entity<ResultGrid>,
    filters: Entity<FilterBar>,
    /// Re-reading with new filters: the old rows stay up until the new ones
    /// arrive, so the grid doesn't flash empty on every Apply.
    refreshing: bool,
    /// Dropping the view cancels a read still in flight.
    _load: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl TableView {
    /// A tab for `table`. It reads nothing until [`Self::ensure_loaded`], so
    /// tabs restored behind the front one cost the database nothing.
    pub fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let filters = cx.new(|_| FilterBar::new());
        let results = cx.new(ResultGrid::new);
        let _subscriptions = vec![
            cx.subscribe(&filters, |view, _, _: &ApplyFilters, cx| view.load(cx)),
            // The footer and inspector follow the grid's selection.
            cx.observe(&results, |_, _, cx| cx.notify()),
        ];
        Self {
            table,
            connection,
            state: State::Waiting,
            results,
            filters,
            refreshing: false,
            _load: None,
            _subscriptions,
        }
    }

    /// Reads the rows the first time the tab is shown.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, State::Waiting) {
            self.load(cx);
        }
    }

    pub fn results(&self) -> &Entity<ResultGrid> {
        &self.results
    }

    /// Reads the rows with the filters last applied. Starting another read
    /// drops this one's task, so a slow, older answer can never replace a
    /// newer one.
    fn load(&mut self, cx: &mut Context<Self>) {
        let conditions = self.filters.read(cx).applied().to_vec();
        let filtered = !conditions.is_empty();
        if matches!(self.state, State::Ready) {
            self.refreshing = true;
        } else {
            self.state = State::Loading;
        }
        cx.notify();

        let connection = self.connection.clone();
        let schema = self.table.schema.clone();
        let name = self.table.name.clone();
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = db::run(async move {
                connection
                    .rows(&schema, &name, &conditions, ROW_LIMIT)
                    .await
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                view.refreshing = false;
                match result {
                    Ok(set) => {
                        let columns = set.columns.clone();
                        view.filters.update(cx, |bar, cx| {
                            bar.set_columns(columns, cx);
                            bar.set_error(None, cx);
                        });
                        let empty = if filtered {
                            "No rows match these filters."
                        } else {
                            "This table has no rows."
                        };
                        view.results.update(cx, |grid, cx| {
                            grid.set_empty_text(empty, cx);
                            grid.set_rows(set, cx);
                        });
                        view.state = State::Ready;
                    }
                    // A filter the server refused (say, letters for a number)
                    // is reported on the filter bar; the rows stay as they were.
                    Err(error) if filtered && matches!(view.state, State::Ready) => {
                        let message = error.to_string();
                        view.filters
                            .update(cx, |bar, cx| bar.set_error(Some(message), cx));
                    }
                    Err(error) => view.state = State::Failed(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    /// ⌘F: opens the filter bar on the selected cell's column, or focuses it.
    pub fn show_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let column = self.results.read(cx).selected_column();
        self.filters
            .update(cx, |bar, cx| bar.open(column, window, cx));
    }

    /// How many filters the shown rows were read with.
    pub fn filter_count(&self, cx: &App) -> usize {
        self.filters.read(cx).applied_count()
    }

    /// The grid footer's text: row count, limit, and selection.
    pub fn summary(&self, cx: &App) -> SharedString {
        match &self.state {
            State::Waiting => "".into(),
            State::Loading => "Loading rows…".into(),
            State::Ready if self.refreshing => "Loading rows…".into(),
            State::Failed(_) => "Could not load rows".into(),
            State::Ready => self.results.read(cx).summary().unwrap_or_default().into(),
        }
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

        match &self.state {
            // design.md §10: say what is loading.
            State::Waiting | State::Loading => root.child(Self::message(
                theme,
                format!("Loading {}…", self.table.qualified()),
            )),
            State::Failed(error) => root.child(
                Self::message(theme, error.clone()).child(
                    Button::new("retry-rows", "Try again")
                        .on_click(cx.listener(|view, _, _, cx| view.load(cx))),
                ),
            ),
            State::Ready => root
                .child(self.filters.clone())
                .child(div().flex_1().min_h(px(0.0)).child(self.results.clone())),
        }
    }
}
