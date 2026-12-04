//! The main window: toolbar, sidebar, the tabbed content area, and the
//! inspector (design.md §3).
//!
//! Each open table tab owns a [`TableView`] and each SQL query tab a
//! [`QueryView`]; both keep their state while another tab is in front.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    actions, div, prelude::*, px, rgba, App, Context, ElementId, Entity, FontWeight, KeyBinding,
    SharedString, Subscription, Task, Window,
};

use super::components::{EmptyState, IconButton};
use super::explorer::OpenTable;
use super::grid::TableView;
use super::history::History;
use super::inspector::Inspector;
use super::palette::{Action, Command, CommandPalette, Item, PaletteEvent};
use super::query::{QueryRan, QueryView, SaveRequest, Saved};
use super::query_history::{OpenQuery, QueryHistory};
use super::saved_list::{SavedList, SavedListEvent};
use super::sidebar::{Sidebar, SidebarTab};
use super::tabs::{OpenTabs, Tab, TableRef};
use super::{Button, ConnectionForm, Explorer, FocusNext, FocusPrevious, Gallery, TextField};
use crate::db;
use crate::drafts::{Draft, Drafts};
use crate::icons::IconKind;
use crate::query_log::{now, QueryLog, QueryRecord};
use crate::saved_queries::SavedQueries;
use crate::sql::Catalog;
use crate::theme::Theme;
use crate::workspace_state::{Rect, SavedTab, SavedTabs, SavedWindow, WindowMode, WorkspaceState};

actions!(
    workspace,
    [
        ToggleSidebar,
        ToggleInspector,
        CloseTab,
        ShowFilters,
        GoBack,
        GoForward,
        NewQuery,
        OpenPalette
    ]
);

const CONTEXT: &str = "Workspace";

/// How long typing pauses before the query tabs' drafts are written.
const DRAFT_SAVE_DELAY: Duration = Duration::from_millis(500);

/// Room for the macOS traffic lights, which sit inside the toolbar.
const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 80.0 } else { 8.0 };

/// Monospace for anything that is data: names of servers, databases, tables.
const MONO: &str = "Menlo";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-secondary-s", ToggleSidebar, Some(CONTEXT)),
        KeyBinding::new("alt-secondary-i", ToggleInspector, Some(CONTEXT)),
        KeyBinding::new("secondary-w", CloseTab, Some(CONTEXT)),
        KeyBinding::new("secondary-t", NewQuery, Some(CONTEXT)),
        // design.md §11: ⌘P opens anything; ⌘K stays for "open database".
        KeyBinding::new("secondary-p", OpenPalette, Some(CONTEXT)),
        KeyBinding::new("secondary-f", ShowFilters, Some(CONTEXT)),
        // ⌘[ / ⌘] as in Finder and Xcode; Alt+arrows as in browsers elsewhere.
        KeyBinding::new(shortcut("cmd-[", "alt-left"), GoBack, Some(CONTEXT)),
        KeyBinding::new(shortcut("cmd-]", "alt-right"), GoForward, Some(CONTEXT)),
    ]);
}

/// The window's bounds as saved. Full screen is saved as windowed: opening
/// straight into its own Space is more surprise than restore.
fn saved_window(window: &Window) -> SavedWindow {
    let (bounds, mode) = match window.window_bounds() {
        gpui::WindowBounds::Windowed(bounds) => (bounds, WindowMode::Windowed),
        gpui::WindowBounds::Maximized(bounds) => (bounds, WindowMode::Maximized),
        gpui::WindowBounds::Fullscreen(bounds) => (bounds, WindowMode::Windowed),
    };
    SavedWindow {
        bounds: Rect {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        },
        mode,
    }
}

/// Which runs the History tab lists: the connected server and database's.
fn history_scope(connections: &ConnectionForm) -> Option<(String, String)> {
    connections
        .target()
        .map(|target| (target.server(), target.database.clone()))
}

/// Picks this platform's keystroke, or how a shortcut is written in a tooltip.
fn shortcut(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

pub struct Workspace {
    gallery: Option<Entity<Gallery>>,
    connections: Entity<ConnectionForm>,
    explorer: Entity<Explorer>,
    sidebar_open: bool,
    inspector_open: bool,
    sidebar_tab: SidebarTab,
    tabs: OpenTabs,
    /// Tables visited, for the navigation bar's back and forward.
    history: History,
    /// One grid per open tab, kept while the tab is open so switching back
    /// shows the same rows and selection without reading them again.
    grids: HashMap<TableRef, (Entity<TableView>, Subscription)>,
    /// One view per open query tab, by query number, with the subscriptions
    /// that redraw the footer, record its runs, and save it.
    queries: HashMap<usize, (Entity<QueryView>, [Subscription; 3])>,
    /// The sidebar's Queries tab, which owns the saved queries on disk.
    saved_list: Entity<SavedList>,
    /// The sidebar's History tab, which owns the history on disk.
    query_history: Entity<QueryHistory>,
    /// The number the next new query gets.
    next_query: usize,
    /// Query tabs' text, kept between launches per server and database.
    drafts: Drafts,
    /// The `(server, database)` the open tabs and drafts belong to; set while
    /// connected. Kept apart from the form, whose target is already gone by
    /// the time a disconnect is seen.
    scope: Option<(String, String)>,
    /// Panels, window, and each database's tabs, as last left.
    state: WorkspaceState,
    /// The window's latest bounds, written after resizing pauses.
    window_bounds: Option<SavedWindow>,
    window_save: Option<Task<()>>,
    /// A pending write, pushed back by each edit.
    draft_save: Option<Task<()>>,
    /// Tables and columns for completion, loaded once per connection. Empty
    /// until it arrives (completion then offers keywords and functions).
    catalog: Rc<Catalog>,
    catalog_load: Option<Task<()>>,
    /// The catalog's read finished (or failed); until then the palette says
    /// tables are loading.
    catalog_loaded: bool,
    /// The command palette while it is open, and where focus goes back to.
    palette: Option<(Entity<CommandPalette>, Subscription)>,
    palette_return: Option<gpui::FocusHandle>,
    /// The inspector's field search; kept across rows and tabs.
    field_search: Entity<TextField>,
    /// The workspace's own focus, held when no control has it. Shortcuts are
    /// found along the path from the focused element up, so without a focused
    /// element inside the workspace, ⌘P, ⌘T and the rest would do nothing.
    focus: gpui::FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(state: WorkspaceState, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let connections = cx.new(|cx| ConnectionForm::new(cx));

        #[cfg(debug_assertions)]
        connections.update(cx, |form, cx| form.prepare_for_development(cx));

        let explorer = cx.new(|cx| Explorer::new(connections.clone(), cx));
        // Pick up a connection that already exists, before any notification.
        let _ = explorer.update(cx, |explorer, cx| explorer.refresh(cx));

        let field_search = cx.new(|cx| TextField::new("Search fields", cx));
        let focus = cx.focus_handle();
        window.focus(&focus);
        let query_history = cx.new(|cx| QueryHistory::new(QueryLog::open_default(), cx));
        let scope = history_scope(connections.read(cx));
        query_history.update(cx, |history, cx| history.set_scope(scope.clone(), cx));
        let saved_list = cx.new(|cx| SavedList::new(SavedQueries::open_default(), cx));
        saved_list.update(cx, |list, cx| list.set_scope(scope, cx));

        let _subscriptions = vec![
            // The field list filters as you type.
            cx.observe(&field_search, |_, _, cx| cx.notify()),
            cx.subscribe(&explorer, |workspace, _, OpenTable(table), cx| {
                workspace.visit(table.clone(), cx);
            }),
            cx.subscribe_in(
                &query_history,
                window,
                |workspace, _, OpenQuery(sql), window, cx| {
                    workspace.open_query(Some(sql.clone()), window, cx)
                },
            ),
            cx.subscribe_in(
                &saved_list,
                window,
                |workspace, _, event: &SavedListEvent, window, cx| match event {
                    SavedListEvent::Open(id) => workspace.open_saved(*id, window, cx),
                    SavedListEvent::Deleted(id) => workspace.unlink_saved(*id, cx),
                },
            ),
            // Tabs belong to the connection: they close when it does.
            cx.observe(&connections, |workspace, connections, cx| {
                let scope = history_scope(connections.read(cx));
                workspace
                    .query_history
                    .update(cx, |history, cx| history.set_scope(scope.clone(), cx));
                workspace
                    .saved_list
                    .update(cx, |list, cx| list.set_scope(scope.clone(), cx));
                match (&workspace.scope, scope) {
                    // Just connected: bring this database's tabs back.
                    (None, Some(scope)) => workspace.restore_tabs(scope, cx),
                    // Just disconnected: keep the tabs and their text before
                    // they close.
                    (Some(_), None) => {
                        workspace.save_drafts(cx);
                        workspace.save_layout(cx);
                        workspace.scope = None;
                        workspace.draft_save = None;
                    }
                    _ => {}
                }
                if connections.read(cx).target().is_none() {
                    workspace.tabs.clear();
                    workspace.history.clear();
                    workspace.catalog = Rc::new(Catalog::new());
                    // Dropping the task cancels a load for the old connection.
                    workspace.catalog_load = None;
                    workspace.catalog_loaded = false;
                    workspace.tabs_changed(cx);
                } else if workspace.catalog_load.is_none() {
                    workspace.load_catalog(cx);
                }
                cx.notify();
            }),
            // The last keystrokes may still be waiting for the save delay.
            cx.on_app_quit(|workspace, cx| {
                workspace.save_drafts(cx);
                workspace.save_window();
                async {}
            }),
            // Moving or resizing is saved once it settles.
            cx.observe_window_bounds(window, |workspace, window, cx| {
                workspace.window_bounds = Some(saved_window(window));
                workspace.window_save = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DRAFT_SAVE_DELAY).await;
                    let _ = this.update(cx, |workspace, _| workspace.save_window());
                }));
            }),
        ];

        Self {
            gallery: std::env::var_os("DB_CONNECT_GALLERY")
                .is_some()
                .then(|| cx.new(|cx| Gallery::new(cx))),
            connections,
            explorer,
            sidebar_open: state.layout().sidebar_open,
            inspector_open: state.layout().inspector_open,
            sidebar_tab: SidebarTab::from_key(&state.layout().sidebar_tab),
            tabs: OpenTabs::default(),
            history: History::default(),
            grids: HashMap::new(),
            queries: HashMap::new(),
            next_query: 1,
            drafts: Drafts::open_default(),
            scope: None,
            state,
            window_bounds: None,
            window_save: None,
            draft_save: None,
            catalog: Rc::new(Catalog::new()),
            catalog_load: None,
            catalog_loaded: false,
            palette: None,
            palette_return: None,
            query_history,
            saved_list,
            field_search,
            focus,
            _subscriptions,
        }
    }

    /// Opens `table` as a visit, recorded for back / forward.
    fn visit(&mut self, table: TableRef, cx: &mut Context<Self>) {
        self.history.visit(table.clone());
        self.open_table(table, cx);
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(table) = self.history.back().cloned() {
            self.open_table(table, cx);
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(table) = self.history.forward().cloned() {
            self.open_table(table, cx);
        }
    }

    /// Brings `table` to the front, opening a tab (and reading its rows) if it
    /// has none. Not a visit by itself: back / forward call this directly.
    fn open_table(&mut self, table: TableRef, cx: &mut Context<Self>) {
        if self.add_table(table.clone(), cx) {
            self.tabs.open(Tab::Table(table));
            self.tabs_changed(cx);
        }
    }

    /// Makes sure `table` has a view. Its rows are read when its tab first
    /// comes to the front (`tabs_changed`). False when not connected.
    fn add_table(&mut self, table: TableRef, cx: &mut Context<Self>) -> bool {
        let Some(connection) = self.connections.read(cx).connection().cloned() else {
            return false;
        };
        if let std::collections::hash_map::Entry::Vacant(entry) = self.grids.entry(table.clone()) {
            let grid = cx.new(|cx| TableView::new(table, connection, cx));
            // The footer shows the grid's count and selection.
            let observing = cx.observe(&grid, |_, _, cx| cx.notify());
            entry.insert((grid, observing));
        }
        true
    }

    /// Reads every table's columns for completion and hands them to the open
    /// query tabs. A failure leaves completion with keywords and functions.
    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = self.connections.read(cx).connection().cloned() else {
            return;
        };
        self.catalog_load = Some(cx.spawn(async move |this, cx| {
            let loaded = db::run(async move {
                let tables = connection.catalog().await?;
                // Without it every table is inserted qualified, which still works.
                let search_path = connection.search_path().await.unwrap_or_default();
                Ok::<_, db::DbError>((tables, search_path))
            })
            .await;
            let Ok((tables, search_path)) = loaded else {
                let _ = this.update(cx, |workspace, _| workspace.catalog_loaded = true);
                return;
            };
            let mut catalog = Catalog::new();
            catalog.set_search_path(search_path);
            for table in tables {
                catalog.insert(table.schema, table.table, table.columns);
            }
            let catalog = Rc::new(catalog);
            let _ = this.update(cx, |workspace, cx| {
                workspace.catalog_loaded = true;
                workspace.catalog = catalog.clone();
                for (query, _) in workspace.queries.values() {
                    query.update(cx, |query, cx| query.set_catalog(catalog.clone(), cx));
                }
            });
        }));
    }

    /// ⌘T: opens a new SQL query tab, with `sql` from the history if given,
    /// and puts the caret in its editor.
    fn open_query(&mut self, sql: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let number = self.next_query;
        if let Some(query) = self.add_query(number, sql, cx) {
            query.read(cx).focus_editor(window, cx);
            self.tabs_changed(cx);
        }
    }

    /// Opens query tab `number` with `sql` in its editor, in front. The caller
    /// calls `tabs_changed` once it has opened all it means to.
    fn add_query(
        &mut self,
        number: usize,
        sql: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<Entity<QueryView>> {
        let connection = self.connections.read(cx).connection().cloned()?;
        self.next_query = self.next_query.max(number + 1);
        let query = cx.new(|cx| {
            let mut query = QueryView::new(connection, self.catalog.clone(), cx);
            if let Some(sql) = sql {
                query.set_text(sql, cx);
            }
            query
        });
        // Every change redraws the footer and, after a pause, saves drafts.
        let observing = cx.observe(&query, |workspace, _, cx| {
            workspace.schedule_draft_save(cx);
            cx.notify();
        });
        let recording = cx.subscribe(&query, |workspace, _, ran: &QueryRan, cx| {
            workspace.record_run(ran, cx);
        });
        let saving = cx.subscribe(&query, |workspace, query, request: &SaveRequest, cx| {
            workspace.save_query(query, request, cx);
        });
        self.queries
            .insert(number, (query.clone(), [observing, recording, saving]));
        self.tabs.open(Tab::Query(number));
        Some(query)
    }

    /// Reopens `scope`'s tabs as they were left, in order, with the same one
    /// in front. Nothing runs; only the front tab, if it is a table, reads
    /// its rows. Query tabs come from the drafts, so one left blank (no
    /// draft) stays closed; drafts the layout doesn't list go at the end.
    fn restore_tabs(&mut self, scope: (String, String), cx: &mut Context<Self>) {
        let drafts = self.drafts.get(&scope.0, &scope.1).to_vec();
        let layout = self
            .state
            .tabs(&scope.0, &scope.1)
            .cloned()
            .unwrap_or_default();
        self.scope = Some(scope);

        let mut queries: Vec<Draft> = Vec::new();
        let mut order: Vec<Tab> = Vec::new();
        for tab in &layout.tabs {
            match tab {
                SavedTab::Table { schema, name } => {
                    order.push(Tab::Table(TableRef::new(schema, name)))
                }
                SavedTab::Query { number } => {
                    if let Some(draft) = drafts.iter().find(|draft| draft.number == *number) {
                        order.push(Tab::Query(*number));
                        queries.push(draft.clone());
                    }
                }
            }
        }
        for draft in &drafts {
            if !queries.iter().any(|query| query.number == draft.number) {
                order.push(Tab::Query(draft.number));
                queries.push(draft.clone());
            }
        }

        for tab in order {
            match tab {
                Tab::Table(table) => {
                    if self.add_table(table.clone(), cx) {
                        self.tabs.open(Tab::Table(table));
                    }
                }
                Tab::Query(number) => {
                    if let Some(draft) = queries.iter().find(|draft| draft.number == number) {
                        self.restore_query(draft.clone(), cx);
                    }
                }
            }
        }

        let active = layout.active.map(|tab| match tab {
            SavedTab::Table { schema, name } => Tab::Table(TableRef::new(schema, name)),
            SavedTab::Query { number } => Tab::Query(number),
        });
        if let Some(index) =
            active.and_then(|active| self.tabs.iter().position(|tab| *tab == active))
        {
            self.tabs.activate(index);
        }
        self.tabs_changed(cx);
    }

    /// Reopens one query tab from its draft, linked to its saved query if
    /// that still exists.
    fn restore_query(&mut self, draft: Draft, cx: &mut Context<Self>) {
        let Draft { number, sql, saved } = draft;
        {
            let Some(query) = self.add_query(number, Some(sql), cx) else {
                return;
            };
            // Linked again only if the saved query still exists; its saved
            // text is the baseline, so edits made before quitting show as such.
            let saved = saved.and_then(|id| {
                self.saved_list.read(cx).get(id).map(|saved| Saved {
                    id,
                    name: saved.name.clone(),
                    sql: saved.sql.clone(),
                })
            });
            query.update(cx, |query, cx| query.set_saved(saved, cx));
        }
    }

    /// Writes the panels and, while connected, this database's tabs.
    fn save_layout(&mut self, cx: &App) {
        let sidebar_open = self.sidebar_open;
        let inspector_open = self.inspector_open;
        let sidebar_tab = self.sidebar_tab.key().to_string();
        self.state.update(|layout| {
            layout.sidebar_open = sidebar_open;
            layout.inspector_open = inspector_open;
            layout.sidebar_tab = sidebar_tab;
        });

        let Some((server, database)) = &self.scope else {
            return;
        };
        let saved = |tab: &Tab| match tab {
            Tab::Table(table) => Some(SavedTab::Table {
                schema: table.schema.clone(),
                name: table.name.clone(),
            }),
            // A blank query has no draft, so it isn't restored either.
            Tab::Query(number) => self
                .queries
                .get(number)
                .filter(|(query, _)| !query.read(cx).text(cx).trim().is_empty())
                .map(|_| SavedTab::Query { number: *number }),
        };
        let tabs = SavedTabs {
            tabs: self.tabs.iter().filter_map(saved).collect(),
            active: self.tabs.active().and_then(saved),
        };
        self.state.set_tabs(server, database, tabs);
    }

    fn save_window(&mut self) {
        if let Some(window) = self.window_bounds {
            self.state.update(|layout| layout.window = Some(window));
        }
    }

    /// Saves the drafts once typing has paused for [`DRAFT_SAVE_DELAY`].
    fn schedule_draft_save(&mut self, cx: &mut Context<Self>) {
        if self.scope.is_none() {
            return;
        }
        // Replacing the task cancels the one before, so only the pause saves.
        self.draft_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DRAFT_SAVE_DELAY).await;
            let _ = this.update(cx, |workspace, cx| workspace.save_drafts(cx));
        }));
    }

    /// Writes the open query tabs' text as this connection's drafts.
    fn save_drafts(&mut self, cx: &mut Context<Self>) {
        let Some((server, database)) = &self.scope else {
            return;
        };
        let mut drafts: Vec<Draft> = self
            .queries
            .iter()
            .map(|(number, (query, _))| {
                let query = query.read(cx);
                Draft {
                    number: *number,
                    sql: query.text(cx).to_string(),
                    saved: query.saved().map(|saved| saved.id),
                }
            })
            .collect();
        drafts.sort_by_key(|draft| draft.number);
        self.drafts.set(server, database, drafts);
    }

    /// Carries out a query tab's ⌘S or rename against the saved queries.
    fn save_query(
        &mut self,
        query: Entity<QueryView>,
        request: &SaveRequest,
        cx: &mut Context<Self>,
    ) {
        let current = query.read(cx).saved().cloned();
        let saved = match request {
            SaveRequest::New { name, sql } => self
                .saved_list
                .update(cx, |list, cx| list.add(name, sql, cx))
                .map(|id| Saved {
                    id,
                    name: name.clone(),
                    sql: sql.clone(),
                }),
            SaveRequest::Update { id, sql } => {
                let updated = self
                    .saved_list
                    .update(cx, |list, cx| list.update_sql(*id, sql, cx));
                let name = current.map_or_else(String::new, |saved| saved.name);
                if updated {
                    Some(Saved {
                        id: *id,
                        name,
                        sql: sql.clone(),
                    })
                } else {
                    // Deleted from the sidebar meanwhile: save it again.
                    self.saved_list
                        .update(cx, |list, cx| list.add(&name, sql, cx))
                        .map(|id| Saved {
                            id,
                            name,
                            sql: sql.clone(),
                        })
                }
            }
            SaveRequest::Rename { id, name } => {
                let renamed = self
                    .saved_list
                    .update(cx, |list, cx| list.rename(*id, name, cx));
                current.map(|saved| Saved {
                    name: if renamed { name.clone() } else { saved.name },
                    ..saved
                })
            }
        };
        if saved.is_some() {
            query.update(cx, |query, cx| query.set_saved(saved, cx));
        }
        self.save_drafts(cx);
    }

    /// Brings saved query `id` to the front: its tab if one is open,
    /// otherwise a new tab with its text, not run.
    fn open_saved(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.queries.iter().find_map(|(number, (query, _))| {
            (query.read(cx).saved().map(|saved| saved.id) == Some(id))
                .then_some((*number, query.clone()))
        });
        if let Some((number, query)) = open {
            self.tabs.open(Tab::Query(number));
            query.read(cx).focus_editor(window, cx);
            self.tabs_changed(cx);
            return;
        }

        let Some(saved) = self.saved_list.read(cx).get(id).map(|saved| Saved {
            id,
            name: saved.name.clone(),
            sql: saved.sql.clone(),
        }) else {
            return;
        };
        let number = self.next_query;
        if let Some(query) = self.add_query(number, Some(saved.sql.clone()), cx) {
            query.update(cx, |query, cx| query.set_saved(Some(saved), cx));
            query.read(cx).focus_editor(window, cx);
            self.tabs_changed(cx);
        }
    }

    /// A saved query was deleted: tabs showing it keep their text, unsaved.
    fn unlink_saved(&mut self, id: u64, cx: &mut Context<Self>) {
        for (query, _) in self.queries.values() {
            if query.read(cx).saved().map(|saved| saved.id) == Some(id) {
                query.update(cx, |query, cx| query.set_saved(None, cx));
            }
        }
        self.save_drafts(cx);
    }

    /// A tab's title: a saved query's name, otherwise its own label.
    fn tab_label(&self, tab: &Tab, cx: &App) -> String {
        match tab {
            Tab::Query(number) => self
                .queries
                .get(number)
                .and_then(|(query, _)| query.read(cx).saved().map(|saved| saved.name.clone()))
                .unwrap_or_else(|| tab.label()),
            Tab::Table(_) => tab.label(),
        }
    }

    /// The query in `tab` has edits it hasn't saved.
    fn tab_modified(&self, tab: &Tab, cx: &App) -> bool {
        match tab {
            Tab::Query(number) => self
                .queries
                .get(number)
                .is_some_and(|(query, _)| query.read(cx).is_modified(cx)),
            Tab::Table(_) => false,
        }
    }

    /// Adds a finished run to the history, with the connection it ran on.
    fn record_run(&mut self, ran: &QueryRan, cx: &mut Context<Self>) {
        let Some(target) = self.connections.read(cx).target() else {
            return;
        };
        let record = QueryRecord {
            sql: ran.sql.clone(),
            server: target.server(),
            database: target.database.clone(),
            ran_at: now(),
            elapsed_ms: ran.elapsed_ms,
            rows: ran.rows,
            error: ran.error.clone(),
        };
        self.query_history
            .update(cx, |history, cx| history.record(record, cx));
    }

    /// Keeps the tree's highlight on the table in front, and drops the views
    /// of tabs that closed (which cancels any read or run still going).
    fn tabs_changed(&mut self, cx: &mut Context<Self>) {
        let tabs = &self.tabs;
        self.grids
            .retain(|table, _| tabs.contains(&Tab::Table(table.clone())));
        self.queries
            .retain(|number, _| tabs.contains(&Tab::Query(*number)));
        // A closed query tab takes its draft with it.
        self.save_drafts(cx);
        self.save_layout(cx);
        // A table's rows are read the first time its tab is in front.
        if let Some(grid) = self.active_grid().cloned() {
            grid.update(cx, |grid, cx| grid.ensure_loaded(cx));
        }
        let selected = self.tabs.active().and_then(Tab::as_table).cloned();
        self.explorer
            .update(cx, |explorer, cx| explorer.set_selected(selected, cx));
        cx.notify();
    }

    /// ⌘P: opens the palette with what makes sense right now, or closes it.
    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        let connected = self.connections.read(cx).target().is_some();

        let mut items: Vec<Item> = Vec::new();
        if connected {
            items.extend(
                self.catalog
                    .tables()
                    .iter()
                    .map(|entry| Item::table(TableRef::new(&entry.schema, &entry.name))),
            );
            items.extend(
                self.saved_list
                    .read(cx)
                    .in_scope()
                    .into_iter()
                    .map(|query| Item::saved(query.id, &query.name, &query.sql)),
            );
        }
        items.extend(
            self.available_actions(connected)
                .into_iter()
                .map(Item::action),
        );

        let tables_loading = connected && !self.catalog_loaded;
        let palette = cx.new(|cx| CommandPalette::new(items, tables_loading, cx));
        let subscription = cx.subscribe_in(
            &palette,
            window,
            |workspace, _, event: &PaletteEvent, window, cx| match event {
                PaletteEvent::Dismissed => workspace.close_palette(window, cx),
                PaletteEvent::Chosen(command) => {
                    let command = command.clone();
                    workspace.close_palette(window, cx);
                    workspace.run_command(command, window, cx);
                }
            },
        );
        self.palette_return = window.focused(cx);
        window.focus(&gpui::Focusable::focus_handle(&palette, cx));
        self.palette = Some((palette, subscription));
        cx.notify();
    }

    /// Actions that would do something now; the rest aren't offered.
    fn available_actions(&self, connected: bool) -> Vec<Action> {
        let query_tab = self.active_query().is_some();
        let table_tab = self.active_grid().is_some();
        let mut actions = Vec::new();
        if connected {
            actions.push(Action::NewQuery);
        }
        if query_tab {
            actions.extend([Action::RunCurrent, Action::RunAll, Action::SaveQuery]);
        }
        if table_tab {
            actions.push(Action::ShowFilters);
        }
        if self.tabs.active().is_some() {
            actions.push(Action::CloseTab);
        }
        if self.history.can_go_back() {
            actions.push(Action::GoBack);
        }
        if self.history.can_go_forward() {
            actions.push(Action::GoForward);
        }
        actions.extend([
            Action::ToggleSidebar,
            Action::ToggleInspector,
            Action::ShowItems,
            Action::ShowQueries,
            Action::ShowHistory,
        ]);
        if connected {
            actions.push(Action::Disconnect);
        }
        actions
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        if let Some(focus) = self.palette_return.take() {
            window.focus(&focus);
        }
        cx.notify();
    }

    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::OpenTable(table) => self.visit(table, cx),
            Command::OpenSaved(id) => self.open_saved(id, window, cx),
            Command::Run(action) => self.run_action(action, window, cx),
        }
    }

    fn run_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::NewQuery => self.open_query(None, window, cx),
            Action::CloseTab => {
                self.tabs.close_active();
                self.tabs_changed(cx);
            }
            Action::ToggleSidebar => self.toggle_sidebar(cx),
            Action::ToggleInspector => self.toggle_inspector(cx),
            Action::ShowFilters => self.show_filters(window, cx),
            Action::GoBack => self.go_back(cx),
            Action::GoForward => self.go_forward(cx),
            Action::RunCurrent | Action::RunAll | Action::SaveQuery => {
                if let Some(query) = self.active_query().cloned() {
                    query.update(cx, |query, cx| match action {
                        Action::SaveQuery => query.save(window, cx),
                        _ => query.run(action == Action::RunAll, cx),
                    });
                }
            }
            Action::ShowItems => self.show_sidebar_tab(SidebarTab::Items, cx),
            Action::ShowQueries => self.show_sidebar_tab(SidebarTab::Queries, cx),
            Action::ShowHistory => self.show_sidebar_tab(SidebarTab::History, cx),
            Action::Disconnect => self.connections.update(cx, |form, cx| form.disconnect(cx)),
        }
    }

    fn show_sidebar_tab(&mut self, tab: SidebarTab, cx: &mut Context<Self>) {
        self.sidebar_open = true;
        self.sidebar_tab = tab;
        self.save_layout(cx);
        cx.notify();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        self.save_layout(cx);
        cx.notify();
    }

    fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector_open = !self.inspector_open;
        self.save_layout(cx);
        cx.notify();
    }

    fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.tabs.close(index);
        self.tabs_changed(cx);
    }

    fn toolbar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.connections.read(cx).target().is_some();

        let sidebar_toggle = IconButton::new(
            "toggle-sidebar",
            IconKind::PanelLeft,
            if self.sidebar_open {
                "Hide sidebar"
            } else {
                "Show sidebar"
            },
        )
        .shortcut(shortcut("⌥⌘S", "Ctrl+Alt+S"))
        .active(self.sidebar_open)
        .on_click(cx.listener(|workspace, _, _, cx| workspace.toggle_sidebar(cx)));

        let inspector_toggle = IconButton::new(
            "toggle-inspector",
            IconKind::PanelRight,
            if self.inspector_open {
                "Hide inspector"
            } else {
                "Show inspector"
            },
        )
        .shortcut(shortcut("⌥⌘I", "Ctrl+Alt+I"))
        .active(self.inspector_open)
        .on_click(cx.listener(|workspace, _, _, cx| workspace.toggle_inspector(cx)));

        div()
            .h(px(44.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .pl(px(TRAFFIC_LIGHT_INSET))
            .pr(px(8.0))
            .bg(theme.surface_muted)
            .border_b_1()
            .border_color(theme.border)
            .child(sidebar_toggle)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(self.environment_bar(theme, cx)),
            )
            .child(
                IconButton::new("open-palette", IconKind::MagnifyingGlass, "Open anything")
                    .shortcut(shortcut("⌘P", "Ctrl+P"))
                    .active(self.palette.is_some())
                    .on_click(
                        cx.listener(|workspace, _, window, cx| {
                            workspace.toggle_palette(window, cx)
                        }),
                    ),
            )
            .when(connected, |toolbar| {
                toolbar.child(
                    Button::new("disconnect", "Disconnect").on_click(cx.listener(
                        |workspace, _, _, cx| {
                            workspace
                                .connections
                                .update(cx, |form, cx| form.disconnect(cx));
                        },
                    )),
                )
            })
            .child(inspector_toggle)
    }

    /// design.md §7 env pill: where this window points, in full.
    ///
    /// Connections carry no environment yet (that comes with saved profiles), so
    /// the bar is neutral and has no environment word rather than guessing one.
    fn environment_bar(&self, theme: Theme, cx: &App) -> impl IntoElement {
        let target = self.connections.read(cx).target();

        let (dot, text, color): (_, SharedString, _) = match target {
            None => (theme.text_subtle, "Not connected".into(), theme.text_muted),
            Some(target) => {
                let mut parts = vec![
                    "PostgreSQL".to_string(),
                    target.server(),
                    target.database.clone(),
                ];
                match self.tabs.active() {
                    Some(Tab::Table(table)) => parts.push(table.qualified()),
                    Some(tab @ Tab::Query(_)) => parts.push(self.tab_label(tab, cx)),
                    None => {}
                }
                (theme.env_local, parts.join(" : ").into(), theme.text)
            }
        };

        div()
            .h(px(28.0))
            .mx_auto()
            .max_w(px(640.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(div().size(px(6.0)).flex_shrink_0().rounded_full().bg(dot))
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .font_family(MONO)
                    .text_size(px(12.0))
                    .text_color(color)
                    .child(text),
            )
    }

    /// Back / forward and a breadcrumb of the object in front.
    fn navigation_bar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let target = self.connections.read(cx).target();

        let crumb: Vec<(SharedString, bool)> = match (target, self.tabs.active()) {
            (_, Some(Tab::Table(table))) => vec![
                (table.schema.clone().into(), false),
                (table.name.clone().into(), true),
            ],
            (Some(target), Some(tab @ Tab::Query(_))) => vec![
                (target.database.clone().into(), false),
                (self.tab_label(tab, cx).into(), true),
            ],
            (None, Some(tab)) => vec![(self.tab_label(tab, cx).into(), true)],
            (Some(target), None) => vec![(target.database.clone().into(), true)],
            (None, None) => vec![("Not connected".into(), false)],
        };

        let mut breadcrumb = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap_1()
            .font_family(MONO)
            .text_size(px(12.0));
        for (index, (part, current)) in crumb.into_iter().enumerate() {
            if index > 0 {
                breadcrumb = breadcrumb.child(div().text_color(theme.text_subtle).child("›"));
            }
            breadcrumb = breadcrumb.child(
                div()
                    .truncate()
                    .text_color(if current {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .child(part),
            );
        }

        div()
            .h(px(28.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .px(px(4.0))
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.border_subtle)
            .child(
                IconButton::new("nav-back", IconKind::ChevronLeft, "Back")
                    .shortcut(shortcut("⌘[", "Alt+Left"))
                    .disabled(!self.history.can_go_back())
                    .on_click(cx.listener(|workspace, _, _, cx| workspace.go_back(cx))),
            )
            .child(
                IconButton::new("nav-forward", IconKind::ChevronRight, "Forward")
                    .shortcut(shortcut("⌘]", "Alt+Right"))
                    .disabled(!self.history.can_go_forward())
                    .on_click(cx.listener(|workspace, _, _, cx| workspace.go_forward(cx))),
            )
            .child(breadcrumb)
    }

    fn tab_strip(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.tabs.active_index();

        let tabs = self.tabs.iter().enumerate().map(|(index, tab)| {
            let is_active = active == Some(index);
            let key = tab.key();
            let label = self.tab_label(tab, cx);
            let modified = self.tab_modified(tab, cx);

            div()
                .id(ElementId::Name(format!("tab-{key}").into()))
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .pl(px(12.0))
                .pr(px(2.0))
                .relative()
                .border_r_1()
                .border_color(theme.border_subtle)
                // An element has one border colour, so the active underline is
                // its own 2px bar along the bottom edge.
                .when(is_active, |tab| {
                    tab.bg(theme.canvas).child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(2.0))
                            .bg(theme.accent),
                    )
                })
                .when(!is_active, |tab| {
                    tab.hover(move |style| style.bg(theme.hover))
                })
                .on_click({
                    let tab = tab.clone();
                    // A table tab is a visit for back / forward; a query isn't.
                    cx.listener(move |workspace, _, _, cx| match &tab {
                        Tab::Table(table) => workspace.visit(table.clone(), cx),
                        Tab::Query(_) => {
                            workspace.tabs.open(tab.clone());
                            workspace.tabs_changed(cx);
                        }
                    })
                })
                // design.md §9: the unsaved dot, amber. The run bar also says
                // "Edited", so the state isn't colour alone.
                .when(modified, |tab| {
                    tab.child(
                        div()
                            .size(px(6.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(theme.env_staging),
                    )
                })
                .child(
                    div()
                        .max_w(px(180.0))
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_active {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .child(label.clone()),
                )
                .child(
                    IconButton::new(
                        ElementId::Name(format!("close-tab-{key}").into()),
                        IconKind::XMark,
                        if modified {
                            format!("Close {label} (edited, not saved)")
                        } else {
                            format!("Close {label}")
                        },
                    )
                    .shortcut(if is_active {
                        shortcut("⌘W", "Ctrl+W")
                    } else {
                        ""
                    })
                    .on_click(cx.listener(move |workspace, _, _, cx| {
                        // Otherwise the tab underneath gets the click too.
                        cx.stop_propagation();
                        workspace.close_tab(index, cx);
                    })),
                )
        });

        div()
            .id("tab-strip")
            .h(px(32.0))
            .flex_shrink_0()
            .flex()
            // design.md §3: scrolls horizontally, never squeezes.
            .overflow_x_scroll()
            .bg(theme.surface_muted)
            .border_b_1()
            .border_color(theme.border)
            .children(tabs)
            .when(self.connections.read(cx).target().is_some(), |strip| {
                strip.child(
                    div().h_full().flex().items_center().px(px(2.0)).child(
                        IconButton::new("new-query", IconKind::Plus, "New SQL query")
                            .shortcut(shortcut("⌘T", "Ctrl+T"))
                            .on_click(cx.listener(|workspace, _, window, cx| {
                                workspace.open_query(None, window, cx)
                            })),
                    ),
                )
            })
    }

    fn content(&self, cx: &App) -> impl IntoElement {
        let connected = self.connections.read(cx).target().is_some();

        if !connected {
            // Until the welcome window exists (design.md §3), connecting happens here.
            return div()
                .flex_1()
                .min_h(px(0.0))
                .child(self.connections.clone())
                .into_any_element();
        }

        let view = match self.tabs.active() {
            Some(Tab::Table(table)) => self
                .grids
                .get(table)
                .map(|(grid, _)| grid.clone().into_any_element()),
            Some(Tab::Query(number)) => self
                .queries
                .get(number)
                .map(|(query, _)| query.clone().into_any_element()),
            None => None,
        };
        if let Some(view) = view {
            return div().flex_1().min_h(px(0.0)).child(view).into_any_element();
        }

        let empty = EmptyState::new("No table open").description(format!(
            "Pick a table under Items, or press {} for a SQL query.",
            shortcut("⌘T", "Ctrl+T")
        ));

        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .items_center()
            .justify_center()
            .p_8()
            .child(empty)
            .into_any_element()
    }

    /// design.md §3: view switch on the left, counts on the right.
    fn grid_footer(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(query) = self.active_query() {
            let summary = query.read(cx).summary(cx);
            return div()
                .h(px(32.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .px(px(12.0))
                .bg(theme.surface_muted)
                .border_t_1()
                .border_color(theme.border)
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(summary)
                .into_any_element();
        }

        let grid = self.active_grid();
        let summary = grid
            .map(|grid| grid.read(cx).summary(cx))
            .unwrap_or_default();
        let filters = grid.map_or(0, |grid| grid.read(cx).filter_count(cx));
        let filters_label = match filters {
            0 => "Filters".to_string(),
            count => format!("Filters ({count})"),
        };

        let segment = |label: &'static str, active: bool| {
            div()
                .h_full()
                .px(px(8.0))
                .flex()
                .items_center()
                .border_t_2()
                .border_color(if active {
                    theme.accent
                } else {
                    rgba(0x00000000)
                })
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active {
                    theme.text
                } else {
                    theme.text_subtle
                })
                .child(label)
        };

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
            .child(
                div()
                    .h_full()
                    .flex()
                    .child(segment("Data", true))
                    .child(segment("Structure", false)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(summary),
                    )
                    .child(Button::new("grid-filters", filters_label).on_click(
                        cx.listener(|workspace, _, window, cx| workspace.show_filters(window, cx)),
                    )),
            )
            .into_any_element()
    }

    fn active_grid(&self) -> Option<&Entity<TableView>> {
        self.tabs
            .active()
            .and_then(Tab::as_table)
            .and_then(|table| self.grids.get(table))
            .map(|(grid, _)| grid)
    }

    fn active_query(&self) -> Option<&Entity<QueryView>> {
        match self.tabs.active() {
            Some(Tab::Query(number)) => self.queries.get(number).map(|(query, _)| query),
            _ => None,
        }
    }

    fn show_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(grid) = self.active_grid().cloned() {
            grid.update(cx, |grid, cx| grid.show_filters(window, cx));
        }
    }

    fn inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // The rows in front: a table's, or a query's results.
        let grid = match (self.active_grid(), self.active_query()) {
            (Some(table), _) => Some(table.read(cx).results().clone()),
            (_, Some(query)) => Some(query.read(cx).results().clone()),
            _ => None,
        };
        let details = grid.as_ref().and_then(|grid| grid.read(cx).details());

        Inspector::new(
            details,
            self.field_search.clone(),
            move |column, window, cx| {
                // Clicking a field selects its cell, and focuses the grid so ⌘C
                // copies it and the arrow keys carry on from there.
                if let Some(grid) = &grid {
                    grid.update(cx, |grid, cx| grid.select_column(column, cx));
                    window.focus(&grid.read(cx).focus_handle().clone());
                }
            },
        )
    }

    fn sidebar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.sidebar_tab {
            SidebarTab::Items => self.explorer.clone().into_any_element(),
            SidebarTab::Queries => self.saved_list.clone().into_any_element(),
            SidebarTab::History => self.query_history.clone().into_any_element(),
        };

        let target = self.connections.read(cx).target();
        let (dot, label): (_, SharedString) = match target {
            Some(target) => (theme.env_local, target.database.clone().into()),
            None => (theme.text_subtle, "Not connected".into()),
        };
        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w(px(0.0))
            .child(div().size(px(6.0)).flex_shrink_0().rounded_full().bg(dot))
            .child(
                div()
                    .truncate()
                    .font_family(MONO)
                    .text_size(px(12.0))
                    .text_color(theme.sidebar_text_muted)
                    .child(label),
            );

        Sidebar::new(
            self.sidebar_tab,
            cx.listener(|workspace, tab: &SidebarTab, _, cx| {
                workspace.sidebar_tab = *tab;
                workspace.save_layout(cx);
                cx.notify();
            }),
            body,
            footer,
        )
    }
}

impl Workspace {
    /// The palette over the window, near the top; a click outside closes it.
    fn palette_overlay(
        &self,
        palette: Entity<CommandPalette>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .pt(px(72.0))
            .occlude()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|workspace, _, window, cx| workspace.close_palette(window, cx)),
            )
            .child(
                div()
                    .h_auto()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(palette),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Focus that went nowhere (a click on a tab, a closed overlay, a
        // removed view) comes back here, so the shortcuts keep working.
        if window.focused(cx).is_none() {
            window.focus(&self.focus);
        }
        // Tab moves focus even when nothing is focused yet.
        let root = div()
            .size_full()
            .relative()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &FocusNext, window, _| window.focus_next())
            .on_action(|_: &FocusPrevious, window, _| window.focus_prev());

        if let Some(gallery) = self.gallery.clone() {
            return root.child(gallery);
        }

        let theme = Theme::default();
        let has_tab = self.tabs.active().is_some();

        let main = div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex()
            .flex_col()
            .child(self.navigation_bar(theme, cx))
            .child(self.tab_strip(theme, cx))
            .child(self.content(cx))
            .when(has_tab, |main| main.child(self.grid_footer(theme, cx)));

        root.flex()
            .flex_col()
            .bg(theme.canvas)
            .text_color(theme.text)
            .on_action(
                cx.listener(|workspace, _: &ToggleSidebar, _, cx| workspace.toggle_sidebar(cx)),
            )
            .on_action(
                cx.listener(|workspace, _: &ToggleInspector, _, cx| workspace.toggle_inspector(cx)),
            )
            .on_action(cx.listener(|workspace, _: &GoBack, _, cx| workspace.go_back(cx)))
            .on_action(cx.listener(|workspace, _: &GoForward, _, cx| workspace.go_forward(cx)))
            .on_action(cx.listener(|workspace, _: &ShowFilters, window, cx| {
                workspace.show_filters(window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &OpenPalette, window, cx| {
                workspace.toggle_palette(window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &NewQuery, window, cx| {
                workspace.open_query(None, window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &CloseTab, _, cx| {
                workspace.tabs.close_active();
                workspace.tabs_changed(cx);
            }))
            .child(self.toolbar(theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .when(self.sidebar_open, |row| row.child(self.sidebar(theme, cx)))
                    .child(main)
                    .when(self.inspector_open, |row| row.child(self.inspector(cx))),
            )
            .when_some(self.palette.as_ref(), |root, (palette, _)| {
                root.child(self.palette_overlay(palette.clone(), cx))
            })
    }
}
