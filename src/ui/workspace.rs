//! The main window: toolbar, sidebar, the tabbed content area, and the
//! inspector (design.md §3).
//!
//! Each open table tab owns a [`TableView`] and each SQL query tab a
//! [`QueryView`]; both keep their state while another tab is in front.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    actions, canvas, div, prelude::*, px, rgba, App, Context, CursorStyle, ElementId, Entity,
    FontWeight, Global, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, SharedString, Subscription, Task, Window,
};

use super::checks::ChecksView;
use super::components::{Cancelled, Submitted};
use super::components::{EmptyState, IconButton};
use super::confirm::{self, ConfirmEvent, Confirmation, Request};
use super::connections::{describe, environment_color, profile_config, Target, CONNECT_TIMEOUT};
use super::create_table::{CreateTableEvent, CreateTableView};
use super::ddl::DdlView;
use super::explorer::OpenTable;
use super::export_sheet::{CurrentView, ExportClosed, ExportSheet};
use super::grid::{ColumnsHidden, ColumnsResized, CommitHeld, FollowKey, ResultGrid, TableView};
use super::history::History;
use super::indexes::IndexView;
use super::inspector::Inspector;
use super::palette::{Action, Command, CommandPalette, Group, Item, NewItem, Note, PaletteEvent};
use super::process_list::{kill_request, KillAsked, ProcessList, ProcessListClosed};
use super::query::{
    QueryRan, QueryView, ResultsPane, RowLimit, RowLimitChosen, SaveRequest, Saved, WriteHeld,
};
use super::query_history::{AskClear, OpenQuery, QueryHistory};
use super::saved_list::{SavedList, SavedListEvent};
use super::sidebar::{Sidebar, SidebarTab};
use super::structure::{AlterHeld, StructureView};
use super::tabs::{OpenTabs, Tab, TableRef};
use super::triggers::TriggersView;
use super::{
    Button, Explorer, FocusNext, FocusPrevious, SearchField, Select, SelectItem, TextField,
};
use crate::db::{self, Connection};
use crate::drafts::{Draft, Drafts};
use crate::export;
use crate::icons::IconKind;
use crate::profiles::{Environment, Profiles, WriteGuard};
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
        OpenPalette,
        OpenConnection,
        OpenExport,
        OpenDatabase,
        JumpToColumn,
        Reload
    ]
);

const CONTEXT: &str = "Workspace";

/// How long typing pauses before the query tabs' drafts are written.
const DRAFT_SAVE_DELAY: Duration = Duration::from_millis(500);

/// Room for the macOS traffic lights, which sit inside the toolbar.
const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 80.0 } else { 8.0 };

/// Monospace for anything that is data: names of servers, databases, tables.
/// Which palette is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteKind {
    /// ⌘P: tables, databases, queries and actions.
    Anything,
    /// ⌘K: this server's databases.
    Databases,
    /// ⌘⇧K: saved connections.
    Connections,
    /// ⌘L: the front grid's columns.
    Columns,
}

/// ⌘⇧K's list: every saved connection, grouped by environment as on the
/// Welcome window, the one this window shows marked.
fn connection_items(profiles: &Profiles, current: &Target) -> Vec<Item> {
    profiles
        .grouped()
        .into_iter()
        .flat_map(|(_, group)| group)
        .map(|profile| Item::profile(profile, Target::of_profile(profile).opens_as(current)))
        .collect()
}

/// ⌘P's list with the server's databases added, except the one this window
/// shows: opening it would only bring this window forward.
fn with_databases(mut items: Vec<Item>, names: &[String], current: &str) -> Vec<Item> {
    items.extend(
        names
            .iter()
            .filter(|name| *name != current)
            .map(|name| Item::database(name, false)),
    );
    items
}

/// The schema pop-up's first choice: the tree lists every schema.
const ALL_SCHEMAS: &str = "All Schemas";

const MONO: &str = "Menlo";
/// ⌘K: how long another database on the server gets to answer.
const DATABASE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// ⌘K's field, listing this server's databases.
const DATABASE_PICKER: &str = "Open a database on this server";

// Leave room for the grid and query editor even at the 960pt minimum window.
const MIN_CENTER_WIDTH: f32 = 440.0;
const MIN_PANEL_WIDTH: f32 = 200.0;

fn panel_budget(window_width: f32) -> f32 {
    (window_width - MIN_CENTER_WIDTH).max(0.0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidePanel {
    Sidebar,
    Inspector,
}

impl SidePanel {
    fn clamp_width(self, requested: f32, available: f32) -> f32 {
        let max = match self {
            Self::Sidebar => 360.0, // design.md §3
            Self::Inspector => 420.0,
        };
        requested
            .clamp(MIN_PANEL_WIDTH, max)
            .min(available.max(0.0))
    }

    fn resize_width(self, width: f32, delta_x: f32, other_width: f32, window_width: f32) -> f32 {
        let delta = match self {
            Self::Sidebar => delta_x,
            Self::Inspector => -delta_x,
        };
        self.clamp_width(width + delta, panel_budget(window_width) - other_width)
    }

    fn split(self, width: f32, other_width: f32) -> (f32, f32) {
        match self {
            Self::Sidebar => (width, other_width),
            Self::Inspector => (other_width, width),
        }
    }
}

fn fit_panels(window_width: f32, sidebar: Option<f32>, inspector: Option<f32>) -> (f32, f32) {
    let budget = panel_budget(window_width);
    // When the window shrinks, narrow the inspector first, but keep its minimum.
    let reserve = if inspector.is_some() {
        MIN_PANEL_WIDTH
    } else {
        0.0
    };
    let sidebar = sidebar.map_or(0.0, |width| {
        SidePanel::Sidebar.clamp_width(width, budget - reserve)
    });
    let inspector = inspector.map_or(0.0, |width| {
        SidePanel::Inspector.clamp_width(width, budget - sidebar)
    });
    (sidebar, inspector)
}

/// How often an idle connection is checked while keep-alive is on.
const KEEP_ALIVE_EVERY: Duration = Duration::from_secs(60);

/// Every minute, while Settings keeps connections alive, runs `select 1` so
/// the server and firewalls see traffic. A failure is left for the next read
/// (or Reconnect) to report.
fn keep_alive(connection: Connection, cx: &mut Context<Workspace>) -> Task<()> {
    cx.spawn(async move |_, cx| loop {
        cx.background_executor().timer(KEEP_ALIVE_EVERY).await;
        let on = cx
            .update(|cx| {
                cx.try_global::<crate::settings::Settings>()
                    .is_none_or(|settings| settings.keep_alive)
            })
            .unwrap_or(false);
        if on && !connection.is_closed() {
            let ping = connection.clone();
            let _ = db::run(async move { ping.reconnect().await }).await;
        }
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Link {
    Reconnecting,
    Reconnected,
    Failed(String),
}

struct PanelResize {
    panel: SidePanel,
    start_x: Pixels,
    start_width: f32,
    other_width: f32,
    width: f32,
}

impl PanelResize {
    fn changed_width(&self) -> Option<f32> {
        (self.width != self.start_width).then_some(self.width)
    }
}

/// Registers the workspace's keys; the rebindable ones come from Settings >
/// Keymap.
pub fn bind_keys(cx: &mut App) {
    let key = |id: &str| crate::keymap::keystroke_for(cx, id);
    let bindings = [
        KeyBinding::new(&key("toggle-sidebar"), ToggleSidebar, Some(CONTEXT)),
        KeyBinding::new(&key("toggle-inspector"), ToggleInspector, Some(CONTEXT)),
        KeyBinding::new(&key("close-tab"), CloseTab, Some(CONTEXT)),
        KeyBinding::new(&key("new-query"), NewQuery, Some(CONTEXT)),
        KeyBinding::new(&key("palette"), OpenPalette, Some(CONTEXT)),
        KeyBinding::new(&key("export"), OpenExport, Some(CONTEXT)),
        KeyBinding::new(&key("open-database"), OpenDatabase, Some(CONTEXT)),
        KeyBinding::new(&key("open-connection"), OpenConnection, Some(CONTEXT)),
        KeyBinding::new(&key("jump-to-column"), JumpToColumn, Some(CONTEXT)),
        KeyBinding::new(&key("reload"), Reload, Some(CONTEXT)),
        KeyBinding::new(&key("filters"), ShowFilters, Some(CONTEXT)),
        // ⌘[ / ⌘] as in Finder and Xcode; Alt+arrows as in browsers elsewhere.
        KeyBinding::new(shortcut("cmd-[", "alt-left"), GoBack, Some(CONTEXT)),
        KeyBinding::new(shortcut("cmd-]", "alt-right"), GoForward, Some(CONTEXT)),
    ];
    cx.bind_keys(bindings);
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

/// Picks this platform's keystroke, or how a shortcut is written in a tooltip.
fn shortcut(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// One in-memory copy of each file, shared by all connected windows.
#[derive(Clone)]
pub(crate) struct WorkspaceStores {
    pub(crate) state: Rc<RefCell<WorkspaceState>>,
    drafts: Rc<RefCell<Drafts>>,
    saved: Entity<SavedQueries>,
    log: Entity<QueryLog>,
}

impl Global for WorkspaceStores {}

impl WorkspaceStores {
    pub(crate) fn open(cx: &mut App) -> Self {
        if let Some(stores) = cx.try_global::<Self>() {
            return stores.clone();
        }
        let stores = Self {
            state: Rc::new(RefCell::new(WorkspaceState::open_default())),
            drafts: Rc::new(RefCell::new(Drafts::open_default())),
            saved: cx.new(|_| SavedQueries::open_default()),
            log: cx.new(|_| QueryLog::open_default()),
        };
        cx.set_global(stores.clone());
        stores
    }
}

#[derive(Clone)]
enum CloseTarget {
    Tab(Tab),
    Window,
    Disconnect,
}

/// Pending edits across the workspaces, gathered before quitting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PendingQuit {
    pub changes: usize,
    pub tables: usize,
    pub saving: bool,
}

/// What the confirmation modal asks about.
enum Subject {
    DiscardAndClose(CloseTarget),
    Quit,
    /// A query tab's held write.
    Write(Entity<QueryView>),
    /// A table tab's pending edits.
    Commit(Entity<TableView>),
    /// A column change in a table's Structure view.
    Alter(Entity<StructureView>),
    /// An index added or dropped in a table's Index view.
    AlterIndex(Entity<IndexView>),
    DeleteSaved(u64),
    ClearHistory,
    /// Ending a session from the Process List.
    Kill(i32),
    /// A database to create from ⌘K's New….
    CreateDatabase(String),
    /// The confirmed `CREATE TABLE` from the New Table dialog.
    CreateTable(Entity<CreateTableView>),
}

/// The confirmation modal while it is open.
struct Asking {
    modal: Entity<Confirmation>,
    subject: Subject,
    focus_return: Option<gpui::FocusHandle>,
    _subscription: Subscription,
}

struct TableTab {
    grid: Entity<TableView>,
    structure: Option<Entity<StructureView>>,
    indexes: Option<Entity<IndexView>>,
    ddl: Option<Entity<DdlView>>,
    /// The panel below the pane in front, when one is open.
    panel: Option<TablePanel>,
    pane: TablePane,
    _subscriptions: [Subscription; 5],
    /// Asks before a Structure edit runs.
    _structure_subscription: Option<Subscription>,
    /// Asks before an index is added or dropped.
    _index_subscription: Option<Subscription>,
}

/// A list that opens under a pane rather than replacing it.
#[derive(Clone)]
enum TablePanel {
    Checks(Entity<ChecksView>),
    Triggers(Entity<TriggersView>),
}

/// Which panel a footer button opens, and the pane it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelKind {
    Checks,
    Triggers,
}

impl PanelKind {
    fn pane(self) -> TablePane {
        match self {
            Self::Checks => TablePane::Index,
            Self::Triggers => TablePane::Structure,
        }
    }
}

/// Which of a table tab's three views is in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TablePane {
    Data,
    Structure,
    Index,
    Ddl,
}

pub struct Workspace {
    stores: WorkspaceStores,
    connection: Connection,
    target: Target,
    explorer: Entity<Explorer>,
    // Preferences initialize new windows. An open window keeps its own panels.
    sidebar_open: bool,
    inspector_open: bool,
    sidebar_width: f32,
    inspector_width: f32,
    panel_resize: Option<PanelResize>,
    sidebar_tab: SidebarTab,
    tabs: OpenTabs,
    /// Tables visited, for the navigation bar's back and forward.
    history: History,
    /// Both views keep their state until the table tab closes.
    tables: HashMap<TableRef, TableTab>,
    /// One view per open query tab, by query number, with the subscriptions
    /// that redraw the footer, record its runs, and save it.
    queries: HashMap<usize, (Entity<QueryView>, [Subscription; 5])>,
    saved_list: Entity<SavedList>,
    query_history: Entity<QueryHistory>,
    /// The number the next new query gets.
    next_query: usize,
    /// The `(server, database)` the tabs, drafts, saved queries, and runs belong to.
    scope: (String, String),
    /// The window's latest bounds, written after resizing pauses.
    window_bounds: SavedWindow,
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
    /// Which palette is open: ⌘P's, ⌘K's databases or ⌘⇧K's connections.
    palette_kind: PaletteKind,
    /// The footer's schema pop-up is open.
    schema_menu: bool,
    database_task: Option<Task<()>>,
    /// The export sheet while it is open.
    export: Option<(Entity<ExportSheet>, Subscription)>,
    /// The New Table dialog while it is open, and the events it raises.
    new_table: Option<(Entity<CreateTableView>, Subscription)>,
    processes: Option<(Entity<ProcessList>, [Subscription; 2])>,
    /// A reconnect under way, done, or failed.
    link: Option<Link>,
    link_task: Option<Task<()>>,
    /// Pings the server every minute while Settings keeps connections alive.
    _keep_alive: Task<()>,
    /// The confirmation modal while it asks, what it asks about, and where
    /// focus goes back to.
    confirmation: Option<Asking>,
    /// This window, for opening the modal from events that come without it.
    window: gpui::AnyWindowHandle,
    palette_return: Option<gpui::FocusHandle>,
    /// The inspector's field search; kept across rows and tabs.
    field_search: Entity<SearchField>,
    /// Each sidebar tab's search field: Items, Queries, History.
    sidebar_search: [Entity<SearchField>; 3],
    /// A field being edited in the inspector.
    field_editor: Option<FieldEditor>,
    /// design.md §10: a production window opens read-only; the toolbar lock
    /// opens writes for this window only, until it closes. Never saved.
    writes_unlocked: bool,
    /// The workspace's own focus, held when no control has it. Shortcuts are
    /// found along the path from the focused element up, so without a focused
    /// element inside the workspace, ⌘P, ⌘T and the rest would do nothing.
    focus: gpui::FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub(crate) fn new(
        stores: WorkspaceStores,
        connection: Connection,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let connection_for_ping = connection.clone();
        let explorer = cx.new(|cx| Explorer::new(connection.clone(), cx));
        // The tree opens limited to the schema chosen last time here.
        let only = stores
            .state
            .borrow()
            .schema(&target.server(), &target.database)
            .map(str::to_string);
        explorer.update(cx, |explorer, cx| explorer.show_only(only, cx));
        let field_search = cx.new(|cx| SearchField::new("Search fields", cx));
        let sidebar_search = [
            cx.new(|cx| SearchField::new("Search tables and functions", cx)),
            cx.new(|cx| SearchField::new("Search saved queries", cx)),
            cx.new(|cx| SearchField::new("Search history", cx)),
        ];
        let focus = cx.focus_handle();
        window.focus(&focus);
        let scope = (target.server(), target.database.clone());
        let query_history = cx.new(|cx| QueryHistory::new(stores.log.clone(), scope.clone(), cx));
        let saved_list = cx.new(|cx| SavedList::new(stores.saved.clone(), scope.clone(), cx));

        let workspace = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    if !workspace.can_close(&CloseTarget::Window, window, cx) {
                        return false;
                    }
                    workspace.save_before_close(window, cx);
                    true
                })
                .unwrap_or(true)
        });

        let handle = window.window_handle();
        let _subscriptions = vec![
            // The field list filters as you type.
            cx.observe(&field_search, |_, _, cx| cx.notify()),
            // The footer's schema pop-up lists the schemas once they are read.
            cx.observe(&explorer, |_, _, cx| cx.notify()),
            // Each tab's list narrows as its search is typed.
            cx.observe(&sidebar_search[0], |workspace, field, cx| {
                let query = field.read(cx).text(cx).to_string();
                workspace
                    .explorer
                    .update(cx, |explorer, cx| explorer.set_query(&query, cx));
            }),
            cx.observe(&sidebar_search[1], |workspace, field, cx| {
                let query = field.read(cx).text(cx).to_string();
                workspace
                    .saved_list
                    .update(cx, |list, cx| list.set_query(&query, cx));
            }),
            cx.observe(&sidebar_search[2], |workspace, field, cx| {
                let query = field.read(cx).text(cx).to_string();
                workspace
                    .query_history
                    .update(cx, |history, cx| history.set_query(&query, cx));
            }),
            cx.subscribe(&explorer, |workspace, _, open: &OpenTable, cx| {
                if open.keep {
                    workspace.visit(open.table.clone(), cx);
                    workspace.tabs.keep(&Tab::Table(open.table.clone()));
                } else {
                    workspace.preview(open.table.clone(), cx);
                }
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
                    SavedListEvent::AskDelete(id) => {
                        let request = workspace
                            .saved_list
                            .read(cx)
                            .get(*id, cx)
                            .map(super::saved_list::delete_request);
                        if let Some(request) = request {
                            workspace.ask(request, Subject::DeleteSaved(*id), window, cx);
                        }
                    }
                    SavedListEvent::Deleted(id) => workspace.unlink_saved(*id, cx),
                },
            ),
            cx.subscribe_in(
                &query_history,
                window,
                |workspace, history, _: &AskClear, window, cx| {
                    let request = history.read(cx).clear_request();
                    workspace.ask(request, Subject::ClearHistory, window, cx);
                },
            ),
            cx.on_app_quit(move |workspace, cx| {
                workspace.flush(cx);
                // Don't let background windows overwrite the active window's size
                // and placement merely because their quit callback runs later.
                if cx.active_window() == Some(handle) {
                    workspace.save_window();
                }
                async {}
            }),
            cx.observe_window_activation(window, |workspace, window, cx| {
                if !window.is_window_active() {
                    workspace.finish_panel_resize(cx);
                }
            }),
            // Moving or resizing is saved once it settles.
            cx.observe_window_bounds(window, |workspace, window, cx| {
                workspace.window_bounds = saved_window(window);
                workspace.window_save = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DRAFT_SAVE_DELAY).await;
                    let _ = this.update(cx, |workspace, _| workspace.save_window());
                }));
            }),
        ];

        let (sidebar_open, inspector_open, sidebar_width, inspector_width, sidebar_tab) = {
            let state = stores.state.borrow();
            let layout = state.layout();
            (
                layout.sidebar_open,
                layout.inspector_open,
                layout.sidebar_width,
                layout.inspector_width,
                SidebarTab::from_key(&layout.sidebar_tab),
            )
        };
        let mut workspace = Self {
            stores,
            connection,
            target,
            explorer,
            sidebar_open,
            inspector_open,
            sidebar_width,
            inspector_width,
            panel_resize: None,
            sidebar_tab,
            tabs: OpenTabs::default(),
            history: History::default(),
            tables: HashMap::new(),
            queries: HashMap::new(),
            next_query: 1,
            scope,
            window_bounds: saved_window(window),
            window_save: None,
            draft_save: None,
            catalog: Rc::new(Catalog::new()),
            catalog_load: None,
            catalog_loaded: false,
            palette: None,
            palette_kind: PaletteKind::Anything,
            schema_menu: false,
            database_task: None,
            palette_return: None,
            export: None,
            new_table: None,
            processes: None,
            link: None,
            link_task: None,
            _keep_alive: keep_alive(connection_for_ping, cx),
            confirmation: None,
            window: handle,
            query_history,
            saved_list,
            field_search,
            sidebar_search,
            field_editor: None,
            writes_unlocked: false,
            focus,
            _subscriptions,
        };
        workspace.restore_tabs(cx);
        workspace.load_catalog(cx);
        // Development only: DB_CONNECT_OPEN_TABLE=schema.table opens one table
        // on launch, for looking at the grid without clicking through.
        #[cfg(debug_assertions)]
        #[cfg(debug_assertions)]
        if let Ok(name) = std::env::var("DB_CONNECT_OPEN_TABLE") {
            let (schema, table) = name.split_once('.').unwrap_or(("main", &name));
            workspace.open_table(TableRef::new(schema, table), cx);
        }
        workspace
    }

    pub(crate) fn target(&self) -> &Target {
        &self.target
    }

    fn open_connection(cx: &mut App) {
        if let Err(error) = crate::app::show_welcome(cx) {
            eprintln!("Failed to open the Welcome window: {error:#}");
        }
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_close(&CloseTarget::Disconnect, window, cx) {
            self.finish_close(CloseTarget::Disconnect, window, cx);
        }
    }

    fn save_before_close(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.window_bounds = saved_window(window);
        self.flush(cx);
        self.save_window();
    }

    fn can_close(
        &mut self,
        target: &CloseTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.confirmation.is_some() {
            return false;
        }
        self.keep_field_edit(cx);
        let mut pending = 0;
        let mut saving = false;
        for (table, tab) in &self.tables {
            if let CloseTarget::Tab(only) = target {
                if only.as_table() != Some(table) {
                    continue;
                }
            }
            let grid = tab.grid.read(cx);
            let results = grid.results().clone();
            saving |= grid.is_saving();
            results.update(cx, |results, cx| results.keep_edit(cx));
            pending += tab.grid.read(cx).pending_count(cx);
        }
        if pending == 0 && !saving {
            return true;
        }
        let action = match target {
            CloseTarget::Tab(tab) => format!("close {}", tab.label()),
            CloseTarget::Window => "close this window".to_string(),
            CloseTarget::Disconnect => "disconnect".to_string(),
        };
        let changes = if pending == 1 { "change" } else { "changes" };
        let request = Request {
            title: if saving {
                "Commit in progress".into()
            } else {
                format!("Discard changes and {action}?")
            },
            message: if saving {
                format!("Wait for the commit to finish before you {action}.")
            } else {
                format!("{pending} pending {changes} will be lost. Cancel to keep editing.")
            },
            statements: Vec::new(),
            verb: "Discard changes".into(),
            copy: false,
            blocked: saving.then(|| "Committing…".into()),
        };
        self.ask(
            request,
            Subject::DiscardAndClose(target.clone()),
            window,
            cx,
        );
        false
    }

    /// Counts pending edits for the app-wide Quit prompt, folding an open
    /// grid or inspector editor into the count first.
    pub(crate) fn pending_for_quit(&mut self, cx: &mut Context<Self>) -> PendingQuit {
        self.keep_field_edit(cx);
        let mut pending = PendingQuit::default();
        for tab in self.tables.values() {
            pending.saving |= tab.grid.read(cx).is_saving();
            let results = tab.grid.read(cx).results().clone();
            results.update(cx, |results, cx| results.keep_edit(cx));
            let changes = tab.grid.read(cx).pending_count(cx);
            if changes > 0 {
                pending.changes += changes;
                pending.tables += 1;
            }
        }
        pending
    }

    /// Drops pending edits in every table before quitting, after confirmation.
    pub(crate) fn discard_for_quit(&mut self, cx: &mut Context<Self>) {
        self.field_editor = None;
        for tab in self.tables.values() {
            let results = tab.grid.read(cx).results().clone();
            results.update(cx, |results, cx| results.discard_edits(cx));
        }
        cx.notify();
    }

    /// Asks before quitting with pending edits anywhere in the app.
    pub(crate) fn ask_quit(
        &mut self,
        pending: PendingQuit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changes = if pending.changes == 1 {
            "change"
        } else {
            "changes"
        };
        let tables = if pending.tables == 1 {
            "table"
        } else {
            "tables"
        };
        let request = Request {
            title: if pending.saving {
                "Commit in progress".into()
            } else {
                "Discard changes and quit?".into()
            },
            message: if pending.saving {
                "Wait for the commit to finish before you quit.".into()
            } else {
                format!(
                    "{} pending {changes} in {} {tables} will be lost. Cancel to keep editing.",
                    pending.changes, pending.tables
                )
            },
            statements: Vec::new(),
            verb: if pending.saving {
                "Quit".into()
            } else {
                "Discard and quit".into()
            },
            copy: false,
            blocked: pending.saving.then(|| "Committing…".into()),
        };
        self.ask(request, Subject::Quit, window, cx);
    }

    fn finish_close(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<Self>) {
        if let CloseTarget::Tab(tab) = target {
            let index = self.tabs.iter().position(|open| *open == tab);
            if let Some(index) = index {
                self.tabs.close(index);
                self.tabs_changed(cx);
            }
            return;
        }
        self.save_before_close(window, cx);
        if matches!(target, CloseTarget::Disconnect) {
            Self::open_connection(cx);
        }
        window.remove_window();
    }

    /// The last keystrokes and window bounds may still be waiting for a save.
    fn flush(&mut self, cx: &mut Context<Self>) {
        self.draft_save = None;
        self.window_save = None;
        self.finish_panel_resize(cx);
        self.save_drafts(cx);
        self.save_tabs(cx);
    }

    /// Opens `table` as a visit, recorded for back / forward.
    fn visit(&mut self, table: TableRef, cx: &mut Context<Self>) {
        self.history.visit(table.clone());
        self.open_table(table, cx);
    }

    /// A single click in the tree: shows `table` in the preview tab, in place
    /// of the table there, unless it already has a tab. A preview with
    /// pending edits was kept when they were made, so none is lost.
    fn preview(&mut self, table: TableRef, cx: &mut Context<Self>) {
        self.history.visit(table.clone());
        self.add_table(table.clone(), cx);
        self.tabs.preview(Tab::Table(table));
        self.tabs_changed(cx);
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
        self.add_table(table.clone(), cx);
        self.tabs.open(Tab::Table(table));
        self.tabs_changed(cx);
    }

    /// Opens the table a foreign key refers to, in a tab of its own, showing
    /// only the referenced row (`id = 2`), with that filter in its bar.
    fn follow_key(&mut self, follow: FollowKey, cx: &mut Context<Self>) {
        let table = follow.table();
        self.history.visit(table.clone());
        self.add_table(table.clone(), cx);
        if let Some(tab) = self.tables.get_mut(&table) {
            tab.pane = TablePane::Data;
            // Read filtered before the tab comes forward, so the whole table
            // is never read first.
            tab.grid
                .clone()
                .update(cx, |grid, cx| grid.show_where(vec![follow.condition()], cx));
        }
        self.tabs.open(Tab::Table(table.clone()));
        self.tabs.keep(&Tab::Table(table));
        self.tabs_changed(cx);
    }

    /// Makes sure `table` has a view. Its rows are read when its tab first
    /// comes to the front (`tabs_changed`).
    fn add_table(&mut self, table: TableRef, cx: &mut Context<Self>) {
        if let std::collections::hash_map::Entry::Vacant(entry) = self.tables.entry(table.clone()) {
            let grid = cx.new(|cx| {
                TableView::new(
                    table.clone(),
                    self.connection.clone(),
                    self.target.environment,
                    self.writes_unlocked,
                    // For messages: a file goes by its name.
                    self.target.database_label(),
                    cx,
                )
            });
            // ⌘S on staging, or on unlocked production, asks first; ask once
            // the event is over and the window is free.
            let committing = cx.subscribe(&grid, |workspace, grid, _: &CommitHeld, cx| {
                let this = cx.entity().downgrade();
                let handle = workspace.window;
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = this.update(cx, |workspace, cx| {
                            if let Some(request) = grid.read(cx).commit_request(cx) {
                                workspace.ask(request, Subject::Commit(grid), window, cx);
                            }
                        });
                    });
                });
            });
            // The footer shows the grid's count and selection; an edit keeps
            // a preview tab, so the next single click can't replace it.
            let kept = Tab::Table(table.clone());
            let observing = cx.observe(&grid, move |workspace, grid, cx| {
                if grid.read(cx).pending_count(cx) > 0 {
                    workspace.tabs.keep(&kept);
                }
                cx.notify();
            });
            // Hidden columns stay hidden: restored before the first read,
            // saved each time the checklist changes.
            let (server, database) = self.scope.clone();
            let hidden = self
                .stores
                .state
                .borrow()
                .hidden_columns(&server, &database, &table.schema, &table.name)
                .to_vec();
            grid.update(cx, |view, _| view.restore_hidden(hidden));
            let hiding_table = table.clone();
            let hiding = cx.subscribe(&grid, move |workspace, _, event: &ColumnsHidden, _| {
                workspace.stores.state.borrow_mut().set_hidden_columns(
                    &server,
                    &database,
                    &hiding_table.schema,
                    &hiding_table.name,
                    event.0.clone(),
                );
            });
            // Columns come back at the widths they were left at, and are
            // saved each time a resize finishes.
            let results = grid.read(cx).results().clone();
            let (server, database) = self.scope.clone();
            let saved = self
                .stores
                .state
                .borrow()
                .column_widths(&server, &database, &table.schema, &table.name)
                .map(|widths| widths.clone().into_iter().collect());
            if let Some(widths) = saved {
                results.update(cx, |results, cx| results.set_resized_widths(widths, cx));
            }
            let saving = cx.subscribe(&results, move |workspace, _, event: &ColumnsResized, _| {
                workspace.stores.state.borrow_mut().set_column_widths(
                    &server,
                    &database,
                    &table.schema,
                    &table.name,
                    event
                        .0
                        .iter()
                        .map(|(name, width)| (name.clone(), *width))
                        .collect(),
                );
            });
            // A foreign-key cell's → opens the row it refers to.
            let following = cx.subscribe(&results, |workspace, _, follow: &FollowKey, cx| {
                workspace.follow_key(follow.clone(), cx)
            });
            entry.insert(TableTab {
                grid,
                structure: None,
                indexes: None,
                ddl: None,
                panel: None,
                pane: TablePane::Data,
                _subscriptions: [observing, saving, committing, following, hiding],
                _structure_subscription: None,
                _index_subscription: None,
            });
        }
    }

    /// Reads every table's columns for completion and hands them to the open
    /// query tabs. A failure leaves completion with keywords and functions.
    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        let connection = self.connection.clone();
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
        let query = self.add_query(self.next_query, sql, cx);
        query.read(cx).focus_editor(window, cx);
        self.tabs_changed(cx);
    }

    /// Opens query tab `number` with `sql` in its editor, in front. The caller
    /// calls `tabs_changed` once it has opened all it means to.
    fn add_query(
        &mut self,
        number: usize,
        sql: Option<String>,
        cx: &mut Context<Self>,
    ) -> Entity<QueryView> {
        self.next_query = self.next_query.max(number + 1);
        let limit = self
            .stores
            .state
            .borrow()
            .layout()
            .query_row_limit
            .map_or_else(RowLimit::default, RowLimit::from_saved);
        let query = cx.new(|cx| {
            let mut query = QueryView::new(
                self.connection.clone(),
                self.catalog.clone(),
                self.target.environment,
                self.writes_unlocked,
                self.target.database_label(),
                cx,
            );
            if let Some(sql) = sql {
                query.set_text(sql, cx);
            }
            query.set_row_limit(limit, cx);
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
        // The run that held the write comes back without the window; ask once
        // the event is over and the window is free.
        let holding = cx.subscribe(&query, |workspace, query, _: &WriteHeld, cx| {
            let this = cx.entity().downgrade();
            let handle = workspace.window;
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |workspace, cx| workspace.ask_write(query, window, cx));
                });
            });
        });
        // One limit for every query tab, kept between launches.
        let limiting = cx.subscribe(&query, |workspace, _, chosen: &RowLimitChosen, cx| {
            let limit = chosen.0;
            workspace
                .stores
                .state
                .borrow_mut()
                .update(|layout| layout.query_row_limit = Some(limit.saved()));
            let queries: Vec<_> = workspace.queries.values().map(|(q, _)| q.clone()).collect();
            for query in queries {
                query.update(cx, |query, cx| query.set_row_limit(limit, cx));
            }
        });
        self.queries.insert(
            number,
            (
                query.clone(),
                [observing, recording, saving, holding, limiting],
            ),
        );
        self.tabs.open(Tab::Query(number));
        query
    }

    /// Reopens this target's tabs as they were left, in order, with the same one
    /// in front. Nothing runs; only the front tab, if it is a table, reads
    /// its rows. Query tabs come from the drafts, so one left blank (no
    /// draft) stays closed; drafts the layout doesn't list go at the end.
    fn restore_tabs(&mut self, cx: &mut Context<Self>) {
        let (server, database) = &self.scope;
        let drafts = self.stores.drafts.borrow().get(server, database).to_vec();
        let layout = self
            .stores
            .state
            .borrow()
            .tabs(server, database)
            .cloned()
            .unwrap_or_default();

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
                    self.add_table(table.clone(), cx);
                    self.tabs.open(Tab::Table(table));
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
        let query = self.add_query(number, Some(sql), cx);
        // Link only if the saved query still exists; compare edits to saved text.
        let saved = saved.and_then(|id| self.saved_query(id, cx));
        query.update(cx, |query, cx| query.set_saved(saved, cx));
    }

    /// Writes only this database's tabs, leaving other windows' preferences alone.
    fn save_tabs(&self, cx: &App) {
        let (server, database) = &self.scope;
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
        self.stores
            .state
            .borrow_mut()
            .set_tabs(server, database, tabs);
    }

    fn save_window(&self) {
        self.stores.state.borrow_mut().update(|layout| {
            layout.window = Some(self.window_bounds);
        });
    }

    /// Saves the drafts once typing has paused for [`DRAFT_SAVE_DELAY`].
    fn schedule_draft_save(&mut self, cx: &mut Context<Self>) {
        // Replacing the task cancels the one before, so only the pause saves.
        self.draft_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DRAFT_SAVE_DELAY).await;
            let _ = this.update(cx, |workspace, cx| workspace.save_drafts(cx));
        }));
    }

    /// Writes the open query tabs' text as this connection's drafts.
    fn save_drafts(&self, cx: &App) {
        let (server, database) = &self.scope;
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
        self.stores
            .drafts
            .borrow_mut()
            .set(server, database, drafts);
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
            SaveRequest::New { name, sql } => Some(Saved {
                id: self
                    .saved_list
                    .update(cx, |list, cx| list.add(name, sql, cx)),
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
                    Some(Saved {
                        id: self
                            .saved_list
                            .update(cx, |list, cx| list.add(&name, sql, cx)),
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

        let Some(saved) = self.saved_query(id, cx) else {
            return;
        };
        let query = self.add_query(self.next_query, Some(saved.sql.clone()), cx);
        query.update(cx, |query, cx| query.set_saved(Some(saved), cx));
        query.read(cx).focus_editor(window, cx);
        self.tabs_changed(cx);
    }

    fn saved_query(&self, id: u64, cx: &App) -> Option<Saved> {
        let saved = self.saved_list.read(cx).get(id, cx)?;
        Some(Saved {
            id,
            name: saved.name.clone(),
            sql: saved.sql.clone(),
        })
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

    /// The tab has unsaved SQL or pending row edits.
    fn tab_modified(&self, tab: &Tab, cx: &App) -> bool {
        match tab {
            Tab::Query(number) => self
                .queries
                .get(number)
                .is_some_and(|(query, _)| query.read(cx).is_modified(cx)),
            Tab::Table(table) => self
                .tables
                .get(table)
                .is_some_and(|tab| tab.grid.read(cx).pending_count(cx) > 0),
        }
    }

    /// Adds a finished run to the history, with the connection it ran on.
    fn record_run(&mut self, ran: &QueryRan, cx: &mut Context<Self>) {
        // Recording may have been switched off while the query was running.
        if !crate::settings::current(cx).record_query_history {
            return;
        }
        let (server, database) = &self.scope;
        let record = QueryRecord {
            sql: ran.sql.clone(),
            server: server.clone(),
            database: database.clone(),
            ran_at: now(),
            elapsed_ms: ran.elapsed_ms,
            rows: ran.rows,
            error: ran.error.clone(),
        };
        self.stores.log.update(cx, |log, cx| {
            log.push(record);
            cx.notify();
        });
    }

    /// Keeps the tree's highlight on the table in front, and drops the views
    /// of tabs that closed (which cancels any read or run still going).
    fn tabs_changed(&mut self, cx: &mut Context<Self>) {
        let tabs = &self.tabs;
        self.tables
            .retain(|table, _| tabs.contains(&Tab::Table(table.clone())));
        self.queries
            .retain(|number, _| tabs.contains(&Tab::Query(*number)));
        // A closed query tab takes its draft with it.
        self.save_drafts(cx);
        self.save_tabs(cx);
        if let Some(pane) = self.active_table().map(|tab| tab.pane) {
            self.reload_pane(pane, cx);
        }
        let selected = self.tabs.active().and_then(Tab::as_table).cloned();
        self.explorer
            .update(cx, |explorer, cx| explorer.set_selected(selected, cx));
        cx.notify();
    }

    /// ⌘P: opens the palette with what makes sense right now, or closes it.
    /// ⌘K (design.md §11): the palette lists this server's databases;
    /// choosing one opens it in its own window, with the same user, password,
    /// TLS mode and environment, or brings forward the window it's open in.
    fn toggle_database_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_palette_of(PaletteKind::Databases, window, cx) {
            return;
        }
        // A file is one database; there is nothing to switch to.
        if !self.connection.capabilities().databases {
            return;
        }
        let current = self.target.database.clone();
        let palette = cx.new(|cx| {
            CommandPalette::new(
                Vec::new(),
                Some(Note::new(Group::Databases, "Loading databases…")),
                DATABASE_PICKER,
                cx,
            )
            .with_new_item(NewItem {
                listing: DATABASE_PICKER.to_string(),
                naming: "Name of the new database".to_string(),
                hint: "Press Enter to create it on this server and open it.".to_string(),
            })
        });
        let subscription = cx.subscribe_in(
            &palette,
            window,
            |workspace, _, event: &PaletteEvent, window, cx| match event {
                PaletteEvent::Dismissed => workspace.close_palette(window, cx),
                PaletteEvent::Chosen(Command::OpenDatabase(name)) => {
                    workspace.open_database(name.clone(), window, cx)
                }
                PaletteEvent::Chosen(_) => {}
                PaletteEvent::Create(name) => workspace.create_database(name.clone(), window, cx),
            },
        );
        self.palette_return = window.focused(cx);
        window.focus(&gpui::Focusable::focus_handle(&palette, cx));
        self.palette = Some((palette.clone(), subscription));
        self.palette_kind = PaletteKind::Databases;

        let connection = self.connection.clone();
        let palette = palette.downgrade();
        self.database_task = Some(cx.spawn(async move |_, cx| {
            let listed = db::run(async move { connection.databases().await }).await;
            let _ = palette.update(cx, |palette, cx| match listed {
                Ok(names) => {
                    let items = names
                        .iter()
                        .map(|name| Item::database(name, *name == current))
                        .collect();
                    palette.set_note(None, cx);
                    palette.set_items(items, cx);
                }
                Err(error) => palette.set_note(
                    Some(Note::error(
                        Group::Databases,
                        format!("Couldn't list the databases: {error}"),
                    )),
                    cx,
                ),
            });
        }));
        cx.notify();
    }

    /// ⌘K's New…: creates database `name` and opens it. Creating writes to
    /// the server, so it follows the environment: a local connection goes
    /// ahead, staging and unlocked production ask first, and locked
    /// production refuses.
    fn create_database(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let statement = db::create_database_statement_for(self.connection.engine(), &name) + ";";
        match self.target.environment.write_guard(self.writes_unlocked) {
            WriteGuard::Allowed => self.run_create_database(name, cx),
            WriteGuard::Locked => self.set_picker_note(
                Some(Note::error(
                    Group::Databases,
                    "Production is locked: unlock writes to create a database.",
                )),
                cx,
            ),
            WriteGuard::Confirm => {
                let environment = self.target.environment.label().to_lowercase();
                let request = Request {
                    title: format!("Create database {name}?"),
                    message: format!(
                        "This is a {environment} server. Creating runs this statement, then \
                         opens {name} in a new window."
                    ),
                    statements: vec![statement],
                    verb: "Create database".to_string(),
                    copy: true,
                    blocked: None,
                };
                self.ask(request, Subject::CreateDatabase(name), window, cx);
            }
        }
    }

    /// Runs `CREATE DATABASE`, then opens the new database as ⌘K would.
    fn run_create_database(&mut self, name: String, cx: &mut Context<Self>) {
        self.set_picker_note(
            Some(Note::new(Group::Databases, format!("Creating {name}…"))),
            cx,
        );
        let connection = self.connection.clone();
        let database = name.clone();
        let handle = self.window;
        self.database_task = Some(cx.spawn(async move |this, cx| {
            let created = db::run(async move { connection.create_database(&database).await }).await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |workspace, cx| match created {
                    Ok(()) => workspace.open_database(name, window, cx),
                    Err(error) => {
                        // Asking closed the picker: bring it back to say why.
                        if workspace.palette.is_none() {
                            workspace.toggle_database_picker(window, cx);
                        }
                        workspace.set_picker_note(
                            Some(Note::error(
                                Group::Databases,
                                format!("Couldn't create {name}: {error}"),
                            )),
                            cx,
                        );
                    }
                });
            });
        }));
    }

    /// Opens database `name` from the picker. The picker stays up, saying
    /// so, until the window opens; a refusal shows there.
    fn open_database(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if name == self.target.database {
            self.close_palette(window, cx);
            return;
        }
        let target = Target {
            engine: crate::db::Engine::Postgres,
            database: name.clone(),
            ..self.target.clone()
        };
        let note = |text: String, error: bool| {
            Some(if error {
                Note::error(Group::Databases, text)
            } else {
                Note::new(Group::Databases, text)
            })
        };
        match crate::app::focus_workspace_except(&target, Some(self.window), cx) {
            Ok(true) => {
                self.close_palette(window, cx);
                return;
            }
            Ok(false) => {}
            Err(error) => {
                self.set_picker_note(note(error.to_string(), true), cx);
                return;
            }
        }
        self.set_picker_note(note(format!("Opening {name}…"), false), cx);
        let connection = self.connection.clone();
        let database = name.clone();
        self.database_task = Some(cx.spawn_in(window, async move |this, cx| {
            let opened = db::run(async move {
                connection
                    .connect_to(&database, DATABASE_CONNECT_TIMEOUT)
                    .await
            })
            .await;
            let _ = this.update_in(cx, |workspace, window, cx| match opened {
                Ok(connection) => {
                    workspace.close_palette(window, cx);
                    // After this update: opening reads every workspace, this one too.
                    cx.defer(move |cx| {
                        if let Err(error) = crate::app::open_workspace(target, connection, cx) {
                            eprintln!("Failed to open the database window: {error:#}");
                        }
                    });
                }
                Err(error) => workspace
                    .set_picker_note(note(format!("Couldn't open {name}: {error}"), true), cx),
            });
        }));
    }

    /// ⌘L: the front grid's columns, filtering as you type; choosing one
    /// selects it in the current row and scrolls it into view.
    fn toggle_column_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_palette_of(PaletteKind::Columns, window, cx) {
            return;
        }
        let Some(results) = self.active_results(cx) else {
            return;
        };
        let items: Vec<Item> = results
            .read(cx)
            .column_names()
            .iter()
            .enumerate()
            .map(|(index, (name, type_name))| Item::column(index, name, type_name))
            .collect();
        if items.is_empty() {
            return;
        }
        let palette = cx.new(|cx| CommandPalette::new(items, None, "Jump to a column", cx));
        let subscription = cx.subscribe_in(
            &palette,
            window,
            |workspace, _, event: &PaletteEvent, window, cx| match event {
                PaletteEvent::Dismissed => workspace.close_palette(window, cx),
                PaletteEvent::Chosen(Command::ShowColumn(index)) => {
                    workspace.close_palette(window, cx);
                    workspace.show_column(*index, window, cx);
                }
                PaletteEvent::Chosen(_) | PaletteEvent::Create(_) => {}
            },
        );
        self.palette_return = window.focused(cx);
        window.focus(&gpui::Focusable::focus_handle(&palette, cx));
        self.palette = Some((palette, subscription));
        self.palette_kind = PaletteKind::Columns;
        cx.notify();
    }

    /// Selects column `index` of the grid in front and focuses the grid, so
    /// the arrows carry on from there.
    fn show_column(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(results) = self.active_results(cx) {
            results.update(cx, |results, cx| results.jump_to_column(index, cx));
            window.focus(&results.read(cx).focus_handle().clone());
        }
    }

    /// ⌘⇧K: the saved connections, each with its environment's colour.
    /// Choosing one opens it in a window of its own, or brings forward the
    /// window it's already open in.
    fn toggle_connection_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_palette_of(PaletteKind::Connections, window, cx) {
            return;
        }
        let profiles = Profiles::open_default();
        let items = connection_items(&profiles, &self.target);
        let note = items
            .is_empty()
            .then(|| Note::new(Group::Connections, "No saved connections yet"));
        let palette = cx.new(|cx| CommandPalette::new(items, note, "Open a saved connection", cx));
        let subscription = cx.subscribe_in(
            &palette,
            window,
            |workspace, _, event: &PaletteEvent, window, cx| match event {
                PaletteEvent::Dismissed => workspace.close_palette(window, cx),
                PaletteEvent::Chosen(Command::OpenProfile(id)) => {
                    workspace.open_profile(*id, window, cx)
                }
                PaletteEvent::Chosen(_) | PaletteEvent::Create(_) => {}
            },
        );
        self.palette_return = window.focused(cx);
        window.focus(&gpui::Focusable::focus_handle(&palette, cx));
        self.palette = Some((palette, subscription));
        self.palette_kind = PaletteKind::Connections;
        cx.notify();
    }

    /// Opens saved connection `id`: this window if it's this one, the window
    /// it's open in, or a new one once it connects with the saved password.
    /// The palette stays up to say it's connecting, or why it couldn't.
    fn open_profile(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = Profiles::open_default().get(id).cloned() else {
            self.close_palette(window, cx);
            return;
        };
        let target = Target::of_profile(&profile);
        let note = |text: String, error: bool| {
            Some(if error {
                Note::error(Group::Connections, text)
            } else {
                Note::new(Group::Connections, text)
            })
        };
        if target.same_database(&self.target) {
            // One window per database: this one, unless the profile would
            // open it under another environment or TLS mode.
            if target.opens_as(&self.target) {
                self.close_palette(window, cx);
            } else {
                self.set_picker_note(
                    note(
                        "Open here with other settings; disconnect first".to_string(),
                        true,
                    ),
                    cx,
                );
            }
            return;
        }
        match crate::app::focus_workspace_except(&target, Some(self.window), cx) {
            Ok(true) => {
                self.close_palette(window, cx);
                return;
            }
            Ok(false) => {}
            Err(error) => {
                self.set_picker_note(note(error.to_string(), true), cx);
                return;
            }
        }
        let config = match profile_config(&profile, crate::secrets::default_store().as_ref()) {
            Ok(config) => config,
            Err(error) => {
                self.set_picker_note(note(error, true), cx);
                return;
            }
        };
        self.set_picker_note(note(format!("Connecting to {}…", profile.name), false), cx);
        let had_password = !config.password.is_empty();
        let name = profile.name.clone();
        self.database_task = Some(cx.spawn_in(window, async move |this, cx| {
            let connected =
                db::run(async move { Connection::connect(config, CONNECT_TIMEOUT).await }).await;
            let _ = this.update_in(cx, |workspace, window, cx| match connected {
                Ok(connection) => {
                    workspace.close_palette(window, cx);
                    cx.defer(move |cx| {
                        if let Err(error) = crate::app::open_workspace(target, connection, cx) {
                            eprintln!("Failed to open the connection's window: {error:#}");
                        }
                    });
                }
                Err(error) => workspace.set_picker_note(
                    note(
                        format!(
                            "Couldn't connect to {name}: {}",
                            describe(error, had_password)
                        ),
                        true,
                    ),
                    cx,
                ),
            });
        }));
    }

    fn set_picker_note(&mut self, note: Option<Note>, cx: &mut Context<Self>) {
        if let Some((palette, _)) = &self.palette {
            palette.update(cx, |palette, cx| palette.set_note(note, cx));
        }
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_palette_of(PaletteKind::Anything, window, cx) {
            return;
        }
        let mut items: Vec<Item> = self
            .catalog
            .tables()
            .iter()
            .map(|entry| Item::table(TableRef::new(&entry.schema, &entry.name)))
            .collect();
        items.extend(
            self.saved_list
                .read(cx)
                .in_scope(cx)
                .into_iter()
                .map(|query| Item::saved(query.id, &query.name, &query.sql)),
        );
        items.extend(self.available_actions(cx).into_iter().map(Item::action));

        let note = (!self.catalog_loaded).then(|| Note::new(Group::Tables, "Loading tables…"));
        let palette = cx.new(|cx| {
            CommandPalette::new(
                items.clone(),
                note,
                "Search tables, databases, queries, and actions",
                cx,
            )
        });
        let subscription = cx.subscribe_in(
            &palette,
            window,
            |workspace, _, event: &PaletteEvent, window, cx| match event {
                PaletteEvent::Dismissed => workspace.close_palette(window, cx),
                // Opening another database takes a moment and can fail: the
                // palette stays up and says so, as ⌘K's does.
                PaletteEvent::Chosen(Command::OpenDatabase(name)) => {
                    workspace.open_database(name.clone(), window, cx)
                }
                PaletteEvent::Chosen(command) => {
                    let command = command.clone();
                    workspace.close_palette(window, cx);
                    workspace.run_command(command, window, cx);
                }
                PaletteEvent::Create(_) => {}
            },
        );
        self.palette_return = window.focused(cx);
        window.focus(&gpui::Focusable::focus_handle(&palette, cx));
        self.palette = Some((palette.clone(), subscription));

        // The server's other databases join the list once read; if they
        // can't be read, the rest of the list is still there.
        let connection = self.connection.clone();
        let current = self.target.database.clone();
        let palette = palette.downgrade();
        self.database_task = Some(cx.spawn(async move |_, cx| {
            let Ok(names) = db::run(async move { connection.databases().await }).await else {
                return;
            };
            let _ = palette.update(cx, |palette, cx| {
                palette.set_items(with_databases(items, &names, &current), cx)
            });
        }));
        cx.notify();
    }

    /// Actions that would do something now; the rest aren't offered.
    fn available_actions(&self, cx: &App) -> Vec<Action> {
        let query_tab = self.active_query().is_some();
        let table_tab = self.active_grid().is_some();
        let mut actions = vec![Action::NewQuery];
        if query_tab {
            actions.extend([
                Action::RunCurrent,
                Action::RunAll,
                Action::SaveQuery,
                Action::FormatSql,
            ]);
        }
        if table_tab {
            actions.extend([Action::ShowFilters, Action::ChooseColumns]);
        }
        if self
            .active_results(cx)
            .is_some_and(|results| !results.read(cx).column_names().is_empty())
        {
            actions.push(Action::JumpToColumn);
        }
        let busy = self
            .active_query()
            .is_some_and(|query| query.read(cx).is_running())
            || self
                .active_grid()
                .is_some_and(|grid| grid.read(cx).is_loading());
        if busy {
            actions.push(Action::CancelQuery);
        }
        if self.active_results(cx).is_some_and(|results| {
            results.read(cx).has_selection() && !results.read(cx).viewer_open()
        }) {
            actions.push(Action::ViewCell);
        }
        if self
            .active_results(cx)
            .is_some_and(|results| results.read(cx).has_selection())
        {
            actions.push(Action::CopyRowsAsCsv);
        }
        if self.active_results(cx).is_some_and(|results| {
            let results = results.read(cx);
            results.has_selection() && results.pending_count().is_some()
        }) {
            actions.extend([Action::SetNull, Action::SetDefault]);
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
            Action::Export,
            Action::ToggleSidebar,
            Action::ToggleInspector,
            Action::ShowItems,
            Action::ShowQueries,
            Action::ShowHistory,
        ]);
        if self.target.environment == Environment::Production {
            actions.push(if self.writes_unlocked {
                Action::LockWrites
            } else {
                Action::UnlockWrites
            });
        }
        let has = self.connection.capabilities();
        if has.databases {
            actions.push(Action::OpenDatabase);
        }
        actions.push(Action::OpenConnection);
        if has.sessions {
            actions.push(Action::ProcessList);
        }
        if matches!(self.tabs.active(), Some(Tab::Table(_))) {
            actions.push(Action::Reload);
        }
        actions.push(Action::Reconnect);
        actions.push(Action::Disconnect);
        actions
    }

    /// The view in front, as the export sheet's "Current view".
    fn current_view(&self, cx: &App) -> Option<CurrentView> {
        if let Some(grid) = self.active_grid() {
            let (table, conditions, sort) = grid.read(cx).view();
            let mut detail = match conditions.len() {
                0 => "Every row".to_string(),
                1 => "Rows matching 1 filter".to_string(),
                count => format!("Rows matching {count} filters"),
            };
            if let Some(sort) = &sort {
                let arrow = match sort.direction {
                    db::SortDirection::Ascending => "↑",
                    db::SortDirection::Descending => "↓",
                };
                detail.push_str(&format!(", sorted by {} {arrow}", sort.column));
            }
            return Some(CurrentView {
                label: table.qualified(),
                detail,
                export_sql: None,
                item: export::Item::Table {
                    source: export::Source::new(&table.schema, &table.name),
                    conditions,
                    sort,
                },
            });
        }
        let tab = self.tabs.active()?;
        let query = self.active_query()?;
        // Every row read, not just the page on screen.
        let rows = query.read(cx).result_rows()?.clone();
        let label = self.tab_label(tab, cx);
        let shown = super::grid::thousands(rows.rows.len());
        let detail = if rows.truncated {
            format!("The first {shown} rows of its results, as shown")
        } else {
            format!("Its {shown} result rows, as shown")
        };
        Some(CurrentView {
            export_sql: query.read(cx).export_sql().map(str::to_owned),
            item: export::Item::Rows {
                source: export::Source::rows(&label),
                rows,
            },
            label,
            detail,
        })
    }

    fn open_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.export.is_some() {
            return;
        }
        if self.palette.is_some() {
            self.close_palette(window, cx);
        }
        let tables = self
            .catalog
            .tables()
            .iter()
            .map(|entry| (entry.schema.clone(), entry.name.clone()))
            .collect();
        let current = self.current_view(cx);
        let connection = self.connection.clone();
        let database = self.target.database.clone();
        let loading = !self.catalog_loaded;
        let sheet =
            cx.new(|cx| ExportSheet::new(connection, database, current, tables, loading, cx));
        let subscription = cx.subscribe_in(
            &sheet,
            window,
            |workspace, _, _: &ExportClosed, window, cx| {
                workspace.export = None;
                if let Some(focus) = workspace.palette_return.take() {
                    window.focus(&focus);
                }
                cx.notify();
            },
        );
        self.palette_return = window.focused(cx);
        window.focus(&gpui::Focusable::focus_handle(&sheet, cx));
        self.export = Some((sheet, subscription));
        cx.notify();
    }

    /// The Process List sheet: the server's sessions, to see or kill.
    /// ⌘R: reads the table tab in front again, whichever pane shows.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = self.active_table().map(|tab| tab.pane) else {
            return;
        };
        if pane == TablePane::Data {
            if let Some(grid) = self.active_grid().cloned() {
                grid.update(cx, |grid, cx| grid.reload(cx));
            }
        }
        self.reload_pane(pane, cx);
    }

    /// Connection > Reconnect: checks the server answers, then reads the
    /// tree, completion's catalog and the tab in front again. Tabs stay open.
    fn reconnect(&mut self, cx: &mut Context<Self>) {
        let connection = self.connection.clone();
        self.link = Some(Link::Reconnecting);
        self.link_task = Some(cx.spawn(async move |this, cx| {
            let result = db::run(async move { connection.reconnect().await }).await;
            let ok = result.is_ok();
            let _ = this.update(cx, |workspace, cx| {
                match result {
                    Ok(()) => {
                        workspace.link = Some(Link::Reconnected);
                        workspace
                            .explorer
                            .update(cx, |explorer, cx| explorer.refresh(cx));
                        workspace.load_catalog(cx);
                        workspace.reload(cx);
                    }
                    Err(error) => workspace.link = Some(Link::Failed(error.to_string())),
                }
                cx.notify();
            });
            if ok {
                // "Reconnected" says so for a moment, then goes.
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |workspace, cx| {
                    if workspace.link == Some(Link::Reconnected) {
                        workspace.link = None;
                        cx.notify();
                    }
                });
            }
        }));
        cx.notify();
    }

    /// What the toolbar says about a reconnect, while there is something to say.
    fn link_status(&self, theme: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let link = self.link.as_ref()?;
        let (text, color): (SharedString, _) = match link {
            Link::Reconnecting => ("Reconnecting…".into(), theme.text_muted),
            Link::Reconnected => ("Reconnected".into(), theme.text_muted),
            Link::Failed(error) => (format!("Couldn't reconnect: {error}").into(), theme.danger),
        };
        let failed = matches!(link, Link::Failed(_));
        Some(
            div()
                .debug_selector(|| "link-status".to_owned())
                .flex()
                .items_center()
                .gap_2()
                .max_w(px(360.0))
                .child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(color)
                        .child(text),
                )
                .when(failed, |status| {
                    status.child(
                        Button::new("reconnect-retry", "Reconnect")
                            .on_click(cx.listener(|workspace, _, _, cx| workspace.reconnect(cx))),
                    )
                }),
        )
    }

    fn open_process_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.processes.is_some() || !self.connection.capabilities().sessions {
            return;
        }
        if self.palette.is_some() {
            self.close_palette(window, cx);
        }
        let connection = self.connection.clone();
        let database = self.target.database.clone();
        let list = cx.new(|cx| ProcessList::new(connection, database, cx));
        let closing = cx.subscribe_in(
            &list,
            window,
            |workspace, _, _: &ProcessListClosed, window, cx| {
                workspace.processes = None;
                if let Some(focus) = workspace.palette_return.take() {
                    window.focus(&focus);
                }
                cx.notify();
            },
        );
        let killing = cx.subscribe_in(
            &list,
            window,
            |workspace, _, asked: &KillAsked, window, cx| {
                let request = kill_request(&asked.0, &workspace.target.database);
                workspace.ask(request, Subject::Kill(asked.0.pid), window, cx);
            },
        );
        self.palette_return = window.focused(cx);
        window.focus(&gpui::Focusable::focus_handle(&list, cx));
        self.processes = Some((list, [closing, killing]));
        cx.notify();
    }

    /// Asks before a held write runs; a cancel leaves the tab saying so.
    fn ask_write(&mut self, query: Entity<QueryView>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = query.read(cx).write_request() {
            self.ask(request, Subject::Write(query), window, cx);
        }
    }

    /// Opens the New Table dialog for the schema the tree is limited to, or the
    /// engine's own (a MySQL connection's database, `main` for SQLite).
    fn open_new_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_table.is_some() || !self.connection.capabilities().alter_structure {
            return;
        }
        let schema = self
            .explorer
            .read(cx)
            .only()
            .map(str::to_string)
            .unwrap_or_else(|| match self.connection.engine() {
                db::Engine::Sqlite => db::sqlite::MAIN.to_string(),
                db::Engine::MySql | db::Engine::MariaDb => self.target.database.clone(),
                _ => "public".to_string(),
            });
        let view = cx.new(|cx| CreateTableView::new(self.connection.clone(), &schema, cx));
        let subscription = cx.subscribe_in(
            &view,
            window,
            |workspace, view, event: &CreateTableEvent, window, cx| match event {
                CreateTableEvent::Held => {
                    let Some((title, statements)) = view.read(cx).held() else {
                        return;
                    };
                    if let Some(request) = workspace.ddl_request(title, statements, "Create table")
                    {
                        let view = view.clone();
                        workspace.ask(request, Subject::CreateTable(view), window, cx);
                    }
                }
                CreateTableEvent::Created(table) => {
                    workspace.new_table = None;
                    workspace
                        .explorer
                        .update(cx, |explorer, cx| explorer.refresh(cx));
                    workspace.visit(table.clone(), cx);
                    window.focus(&workspace.focus);
                    cx.notify();
                }
                CreateTableEvent::Dismissed => {
                    workspace.new_table = None;
                    window.focus(&workspace.focus);
                    cx.notify();
                }
            },
        );
        self.new_table = Some((view, subscription));
        cx.notify();
    }

    /// Opens the confirmation modal (design.md §9) over the window. Whatever
    /// it already asked is cancelled first; nothing is ever confirmed unseen.
    /// What the confirmation shows before a Structure edit runs. Changing a
    /// table always asks, wherever it is; a locked production window shows
    /// the statements without letting them run.
    fn alter_request(&self, view: &Entity<StructureView>, cx: &App) -> Option<Request> {
        let (title, statements) = view.read(cx).held()?;
        self.ddl_request(title, statements, "Commit")
    }

    /// The confirmation for a change to a table's definition: `title`, and
    /// `statements` as they will run, confirmed with `verb`.
    fn ddl_request(&self, title: String, statements: Vec<String>, verb: &str) -> Option<Request> {
        let statements: Vec<String> = statements
            .into_iter()
            .map(|statement| statement + ";")
            .collect();
        if statements.is_empty() {
            return None;
        }
        let database = &self.target.database;
        let environment = self.target.environment;
        let what = match environment {
            Environment::Production => format!("{database} is a production database."),
            other => format!("{database} is a {} database.", other.label().to_lowercase()),
        };
        let running = match statements.len() {
            1 => "this statement".to_string(),
            count => format!("these {count} statements in one transaction"),
        };
        Some(Request {
            title,
            message: if matches!(
                self.connection.engine(),
                db::Engine::MySql | db::Engine::MariaDb
            ) {
                format!("{what} This schema change commits immediately and cannot be rolled back.")
            } else {
                format!("{what} Nothing has changed yet. Committing runs {running}.")
            },
            statements,
            verb: format!("{verb} on {database}"),
            copy: true,
            blocked: (environment.write_guard(self.writes_unlocked) == WriteGuard::Locked)
                .then(|| "Production is locked: unlock writes to commit".to_string()),
        })
    }

    fn ask(
        &mut self,
        request: Request,
        subject: Subject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_return = match self.confirmation.take() {
            Some(asking) => {
                self.answer(asking.subject, ConfirmEvent::Cancelled, window, cx);
                asking.focus_return
            }
            None => window.focused(cx),
        };
        if self.palette.is_some() {
            self.palette = None;
            self.palette_return = None;
            self.palette_kind = PaletteKind::Anything;
            self.database_task = None;
        }
        let modal = cx.new(|cx| Confirmation::new(request, cx));
        let subscription = cx.subscribe_in(
            &modal,
            window,
            |workspace, _, answer: &ConfirmEvent, window, cx| {
                if let Some(asking) = workspace.confirmation.take() {
                    workspace.answer(asking.subject, *answer, window, cx);
                    if let Some(focus) = asking.focus_return {
                        window.focus(&focus);
                    }
                }
                cx.notify();
            },
        );
        window.focus(&gpui::Focusable::focus_handle(&modal, cx));
        self.confirmation = Some(Asking {
            modal,
            subject,
            focus_return,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn answer(
        &mut self,
        subject: Subject,
        answer: ConfirmEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let confirmed = answer == ConfirmEvent::Confirmed;
        match subject {
            Subject::DiscardAndClose(target) if confirmed => self.finish_close(target, window, cx),
            Subject::DiscardAndClose(_) => {}
            Subject::Quit if confirmed => {
                self.discard_for_quit(cx);
                crate::app::finish_quit(cx, Some(self.window));
            }
            Subject::Quit => {}
            Subject::Write(query) => query.update(cx, |query, cx| {
                if confirmed {
                    query.confirm_write(cx)
                } else {
                    query.decline_write(cx)
                }
            }),
            Subject::Commit(grid) if confirmed => grid.update(cx, TableView::commit),
            Subject::Commit(_) => {}
            Subject::Alter(view) if confirmed => view.update(cx, StructureView::alter),
            Subject::Alter(_) => {}
            Subject::AlterIndex(view) if confirmed => view.update(cx, IndexView::alter),
            Subject::AlterIndex(_) => {}
            Subject::DeleteSaved(id) if confirmed => {
                self.saved_list.update(cx, |list, cx| list.delete(id, cx));
            }
            Subject::ClearHistory if confirmed => {
                self.query_history
                    .update(cx, |history, cx| history.clear(cx));
            }
            Subject::DeleteSaved(_) | Subject::ClearHistory => {}
            Subject::Kill(pid) if confirmed => {
                if let Some((list, _)) = &self.processes {
                    list.update(cx, |list, cx| list.kill(pid, cx));
                }
            }
            Subject::Kill(_) => {}
            Subject::CreateDatabase(name) if confirmed => self.run_create_database(name, cx),
            Subject::CreateDatabase(_) => {}
            Subject::CreateTable(view) if confirmed => {
                view.update(cx, CreateTableView::create);
            }
            // Back to the dialog with the definition as it was.
            Subject::CreateTable(view) => view.update(cx, CreateTableView::cancelled),
        }
    }

    /// Closes the open palette. True if it was a `kind` palette, so the key
    /// that opens one closes it; another kind gives way to the new one.
    fn close_palette_of(
        &mut self,
        kind: PaletteKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.palette.is_none() {
            return false;
        }
        let same = self.palette_kind == kind;
        self.close_palette(window, cx);
        same
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.palette_kind = PaletteKind::Anything;
        self.database_task = None;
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
            Command::OpenDatabase(name) => self.open_database(name, window, cx),
            Command::OpenProfile(id) => self.open_profile(id, window, cx),
            Command::ShowColumn(index) => self.show_column(index, window, cx),
        }
    }

    fn run_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::NewQuery => self.open_query(None, window, cx),
            Action::CloseTab => {
                if let Some(tab) = self.tabs.active().cloned() {
                    if self.can_close(&CloseTarget::Tab(tab), window, cx) {
                        self.tabs.close_active();
                        self.tabs_changed(cx);
                    }
                }
            }
            Action::ToggleSidebar => self.toggle_sidebar(cx),
            Action::ToggleInspector => self.toggle_inspector(cx),
            Action::ShowFilters => self.show_filters(window, cx),
            Action::ChooseColumns => {
                if let Some(grid) = self.active_grid() {
                    grid.update(cx, |view, cx| view.open_columns_menu(cx));
                }
            }
            Action::Export => self.open_export(window, cx),
            Action::ViewCell => {
                if let Some(results) = self.active_results(cx) {
                    results.update(cx, |results, cx| results.toggle_viewer(cx));
                    // Back on the grid, so the arrows move the viewer and Esc closes it.
                    window.focus(results.read(cx).focus_handle());
                }
            }
            Action::CopyRowsAsCsv => {
                if let Some(results) = self.active_results(cx) {
                    results.update(cx, |results, cx| results.copy_rows_as_csv(cx));
                }
            }
            Action::SetNull | Action::SetDefault => {
                if let Some(results) = self.active_results(cx) {
                    results.update(cx, |results, cx| match action {
                        Action::SetNull => results.set_null(window, cx),
                        _ => results.set_default(window, cx),
                    });
                    window.focus(results.read(cx).focus_handle());
                }
            }
            Action::GoBack => self.go_back(cx),
            Action::GoForward => self.go_forward(cx),
            Action::CancelQuery => {
                if let Some(query) = self.active_query().cloned() {
                    query.update(cx, |query, cx| query.cancel_run(cx));
                } else if let Some(grid) = self.active_grid().cloned() {
                    grid.update(cx, |grid, cx| grid.cancel_load(cx));
                }
            }
            Action::RunCurrent | Action::RunAll | Action::SaveQuery | Action::FormatSql => {
                if let Some(query) = self.active_query().cloned() {
                    query.update(cx, |query, cx| match action {
                        Action::SaveQuery => query.save(window, cx),
                        Action::FormatSql => query.format_sql(cx),
                        _ => query.run(action == Action::RunAll, cx),
                    });
                }
            }
            Action::ShowItems => self.show_sidebar_tab(SidebarTab::Items, cx),
            Action::ShowQueries => self.show_sidebar_tab(SidebarTab::Queries, cx),
            Action::ShowHistory => self.show_sidebar_tab(SidebarTab::History, cx),
            Action::UnlockWrites => self.set_writes_unlocked(true, cx),
            Action::LockWrites => self.set_writes_unlocked(false, cx),
            Action::OpenDatabase => self.toggle_database_picker(window, cx),
            Action::OpenConnection => self.toggle_connection_picker(window, cx),
            Action::JumpToColumn => self.toggle_column_picker(window, cx),
            Action::ProcessList => self.open_process_list(window, cx),
            Action::Reload => self.reload(cx),
            Action::Reconnect => self.reconnect(cx),
            Action::Disconnect => self.disconnect(window, cx),
        }
    }

    /// Opens or closes this window's production lock, for every query tab.
    fn set_writes_unlocked(&mut self, unlocked: bool, cx: &mut Context<Self>) {
        if self.target.environment != Environment::Production {
            return;
        }
        self.writes_unlocked = unlocked;
        // Locking withdraws a write that was asking; the tab says it's locked.
        if !unlocked
            && matches!(
                self.confirmation.as_ref().map(|asking| &asking.subject),
                Some(
                    Subject::Write(_)
                        | Subject::Commit(_)
                        | Subject::Alter(_)
                        | Subject::AlterIndex(_)
                )
            )
        {
            self.confirmation = None;
        }
        for (query, _) in self.queries.values() {
            query.update(cx, |query, cx| query.set_unlocked(unlocked, cx));
        }
        for table in self.tables.values() {
            table
                .grid
                .update(cx, |grid, cx| grid.set_unlocked(unlocked, cx));
        }
        cx.notify();
    }

    fn show_sidebar_tab(&mut self, tab: SidebarTab, cx: &mut Context<Self>) {
        let opening = !self.sidebar_open;
        let switching = self.sidebar_tab != tab;
        self.sidebar_open = true;
        self.sidebar_tab = tab;
        self.stores.state.borrow_mut().update(|layout| {
            if opening {
                layout.sidebar_open = true;
            }
            if switching {
                layout.sidebar_tab = tab.key().to_string();
            }
        });
        cx.notify();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.finish_panel_resize(cx);
        self.sidebar_open = !self.sidebar_open;
        self.stores.state.borrow_mut().update(|layout| {
            layout.sidebar_open = self.sidebar_open;
        });
        cx.notify();
    }

    fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        self.finish_panel_resize(cx);
        self.inspector_open = !self.inspector_open;
        self.stores.state.borrow_mut().update(|layout| {
            layout.inspector_open = self.inspector_open;
        });
        cx.notify();
    }

    fn panel_widths(&self, window: &Window) -> (f32, f32) {
        let mut sidebar = self.sidebar_width;
        let mut inspector = self.inspector_width;
        if let Some(resize) = &self.panel_resize {
            if let Some(width) = resize.changed_width() {
                (sidebar, inspector) = resize.panel.split(width, resize.other_width);
            }
        }
        fit_panels(
            f32::from(window.viewport_size().width),
            self.sidebar_open.then_some(sidebar),
            self.inspector_open.then_some(inspector),
        )
    }

    fn move_panel_resize(&mut self, x: Pixels, window: &Window, cx: &mut Context<Self>) {
        if let Some(resize) = &mut self.panel_resize {
            let width = resize.panel.resize_width(
                resize.start_width,
                f32::from(x - resize.start_x),
                resize.other_width,
                f32::from(window.viewport_size().width),
            );
            if width != resize.width {
                resize.width = width;
                cx.notify();
            }
        }
    }

    fn save_panel_widths(&mut self, panel: SidePanel, width: f32, other_width: f32) {
        let (sidebar, inspector) = panel.split(width, other_width);
        // Preserve hidden panes. For visible panes, keep the resulting split so
        // a previously constrained pane doesn't fill space opened by a drag.
        let sidebar_changed = self.sidebar_open && self.sidebar_width != sidebar;
        let inspector_changed = self.inspector_open && self.inspector_width != inspector;
        self.stores.state.borrow_mut().update(|layout| {
            if sidebar_changed {
                self.sidebar_width = sidebar;
                layout.sidebar_width = sidebar;
            }
            if inspector_changed {
                self.inspector_width = inspector;
                layout.inspector_width = inspector;
            }
        });
    }

    fn finish_panel_resize(&mut self, cx: &mut Context<Self>) {
        if let Some(resize) = self.panel_resize.take() {
            // Only persist the completed drag, never every mouse move or a click.
            if let Some(width) = resize.changed_width() {
                self.save_panel_widths(resize.panel, width, resize.other_width);
            }
            cx.notify();
        }
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().nth(index).cloned() else {
            return;
        };
        let target = CloseTarget::Tab(tab);
        if self.can_close(&target, window, cx) {
            self.finish_close(target, window, cx);
        }
    }

    fn toolbar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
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
            .children(self.link_status(theme, cx))
            .when(
                self.target.environment == Environment::Production,
                |toolbar| {
                    let unlocked = self.writes_unlocked;
                    toolbar.child(
                        IconButton::new(
                            "production-lock",
                            if unlocked {
                                IconKind::LockOpen
                            } else {
                                IconKind::LockClosed
                            },
                            if unlocked {
                                "Lock writes in this window"
                            } else {
                                "Unlock writes in this window"
                            },
                        )
                        .active(unlocked)
                        .on_click(cx.listener(
                            move |workspace, _, _, cx| workspace.set_writes_unlocked(!unlocked, cx),
                        )),
                    )
                },
            )
            .child(
                IconButton::new("open-export", IconKind::ArrowUpTray, "Export")
                    .shortcut(shortcut("⇧⌘E", "Ctrl+Shift+E"))
                    .active(self.export.is_some())
                    .on_click(
                        cx.listener(|workspace, _, window, cx| workspace.open_export(window, cx)),
                    ),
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
            .child(
                IconButton::new("open-connection", IconKind::CircleStack, "Open Connection")
                    .shortcut(shortcut("⇧⌘K", "Ctrl+Shift+K"))
                    .on_click(|_, _, cx| Self::open_connection(cx)),
            )
            .child(
                Button::new("disconnect", "Disconnect").on_click(
                    cx.listener(|workspace, _, window, cx| workspace.disconnect(window, cx)),
                ),
            )
            .child(inspector_toggle)
    }

    /// design.md §7 env pill: the environment in a word and a colour, then
    /// where this window points, in full. Production fills the whole bar
    /// (design.md §10), so it can't be mistaken for anything else.
    fn environment_bar(&self, theme: Theme, cx: &App) -> impl IntoElement {
        let target = &self.target;
        let environment = target.environment;
        let production = environment == Environment::Production;
        let mut parts = vec![self.connection.engine().label().to_string()];
        if target.engine.capabilities().server {
            // A saved connection goes by its name.
            parts.push(target.name.clone().unwrap_or_else(|| target.server()));
            parts.push(target.database.clone());
        } else {
            // A file: its name, and the connection's when it has one.
            let file = target.database_label();
            parts.extend(target.name.clone().filter(|name| *name != file));
            parts.push(file);
        }
        match self.tabs.active() {
            Some(Tab::Table(table)) => parts.push(table.qualified()),
            Some(tab @ Tab::Query(_)) => parts.push(self.tab_label(tab, cx)),
            None => {}
        }
        let dot = if production {
            theme.accent_text
        } else {
            environment_color(theme, environment)
        };
        let color = if production {
            theme.accent_text
        } else {
            theme.text
        };
        let (background, border) = match target.color {
            _ if production => (theme.env_prod, theme.env_prod),
            // A picked colour tints the bar and rings it.
            Some(swatch) => (rgba(swatch.rgb() << 8 | 0x14), gpui::rgb(swatch.rgb())),
            None => (theme.surface, theme.border),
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
            .rounded(px(8.0))
            .border_1()
            .border_color(border)
            .bg(background)
            // The word first: colour is never the only signal (design.md §2).
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().size(px(6.0)).rounded_full().bg(dot))
                    .child(
                        div()
                            .font_family(MONO)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(dot)
                            .child(environment.word()),
                    ),
            )
            // Production says whether this window can write, in words.
            .when(production, |bar| {
                bar.child(
                    div()
                        .flex_shrink_0()
                        .px(px(5.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(theme.accent_text)
                        .font_family(MONO)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.accent_text)
                        .child(if self.writes_unlocked {
                            "WRITES UNLOCKED"
                        } else {
                            "READ-ONLY"
                        }),
                )
            })
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .font_family(MONO)
                    .text_size(px(12.0))
                    .text_color(color)
                    .child(parts.join(" : ")),
            )
    }

    /// Back / forward and a breadcrumb of the object in front.
    fn navigation_bar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let crumb: Vec<(SharedString, bool)> = match self.tabs.active() {
            Some(Tab::Table(table)) => vec![
                (table.schema.clone().into(), false),
                (table.name.clone().into(), true),
            ],
            Some(tab @ Tab::Query(_)) => vec![
                (self.target.database_label().into(), false),
                (self.tab_label(tab, cx).into(), true),
            ],
            None => vec![(self.target.database_label().into(), true)],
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
                    // A double-click keeps a preview tab.
                    cx.listener(move |workspace, event: &gpui::ClickEvent, _, cx| {
                        match &tab {
                            Tab::Table(table) => workspace.visit(table.clone(), cx),
                            Tab::Query(_) => {
                                workspace.tabs.open(tab.clone());
                                workspace.tabs_changed(cx);
                            }
                        }
                        if event.click_count() >= 2 {
                            workspace.tabs.keep(&tab);
                            cx.notify();
                        }
                    })
                })
                // design.md §9: the unsaved dot. The close tooltip also names
                // the unsaved state, even when Structure hides Data's edit bar.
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
                        // A preview tab's title is italic until it is kept.
                        .when(self.tabs.is_preview(index), |title| title.italic())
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
                    .on_click(cx.listener(move |workspace, _, window, cx| {
                        // Otherwise the tab underneath gets the click too.
                        cx.stop_propagation();
                        workspace.close_tab(index, window, cx);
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
            .child(
                div().h_full().flex().items_center().px(px(2.0)).child(
                    IconButton::new("new-query", IconKind::Plus, "New SQL query")
                        .shortcut(shortcut("⌘T", "Ctrl+T"))
                        .on_click(cx.listener(|workspace, _, window, cx| {
                            workspace.open_query(None, window, cx)
                        })),
                ),
            )
    }

    fn content(&self) -> impl IntoElement {
        let view = match self.tabs.active() {
            Some(Tab::Table(table)) => self.tables.get(table).and_then(|tab| match tab.pane {
                TablePane::Structure => tab.structure.clone().map(Entity::into_any_element),
                TablePane::Index => tab.indexes.clone().map(Entity::into_any_element),
                TablePane::Ddl => tab.ddl.clone().map(Entity::into_any_element),
                TablePane::Data => Some(tab.grid.clone().into_any_element()),
            }),
            Some(Tab::Query(number)) => self
                .queries
                .get(number)
                .map(|(query, _)| query.clone().into_any_element()),
            None => None,
        };
        let panel = self.active_panel().map(|panel| {
            let panel = match panel {
                TablePanel::Checks(view) => view.clone().into_any_element(),
                TablePanel::Triggers(view) => view.clone().into_any_element(),
            };
            div()
                .id("table-panel")
                .h(px(280.0))
                .flex_shrink_0()
                .border_t_1()
                .border_color(Theme::default().border)
                .child(panel)
        });
        if let Some(view) = view {
            return div()
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .child(view)
                .children(panel)
                .into_any_element();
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
        if let Some(query) = self.active_query().cloned() {
            let summary = query.read(cx).summary(cx);
            let current = query.read(cx).results_pane();
            // The same switch as a table's Data / Structure, for the results.
            let switch = |label: &'static str, pane: ResultsPane| {
                let active = pane == current;
                let query = query.clone();
                div()
                    .id(label)
                    .debug_selector(move || format!("results-{label}"))
                    .h_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .tab_index(0)
                    .cursor_pointer()
                    .border_t_2()
                    .border_color(if active {
                        theme.accent
                    } else {
                        rgba(0x00000000)
                    })
                    .hover(move |style| style.bg(theme.hover))
                    .focus(move |style| style.bg(theme.selection_muted))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active { theme.text } else { theme.text_muted })
                    .on_click(move |_, _, cx| {
                        query.update(cx, |query, cx| query.set_results_pane(pane, cx))
                    })
                    .child(label)
            };
            return div()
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
                        .child(switch("Data", ResultsPane::Data))
                        .child(switch("Message", ResultsPane::Message))
                        .child(switch("Chart", ResultsPane::Chart)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .px(px(4.0))
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(summary),
                        )
                        .children(QueryView::search_controls(&query, cx))
                        .children(QueryView::pager(&query, cx)),
                )
                .into_any_element();
        }

        let grid = self.active_grid();
        let summary = grid
            .map(|grid| grid.read(cx).summary(cx))
            .unwrap_or_default();
        let filters = grid.map_or(0, |grid| grid.read(cx).filter_count());
        let pager = grid.and_then(|grid| TableView::pager(grid, cx));
        let filters_label = match filters {
            0 => "Filters".to_string(),
            count => format!("Filters ({count})"),
        };
        let hidden = grid.map_or(0, |grid| grid.read(cx).hidden_count());
        let columns_label = match hidden {
            0 => "Columns".to_string(),
            count => format!("Columns ({count} hidden)"),
        };

        let pane = self.active_table().map_or(TablePane::Data, |tab| tab.pane);
        let segment = |label: &'static str, target: TablePane| {
            let active = target == pane;
            div()
                .id(label)
                .debug_selector(|| label.to_owned())
                .h_full()
                .px(px(8.0))
                .flex()
                .items_center()
                .tab_index(0)
                .cursor_pointer()
                .border_t_2()
                .border_color(if active {
                    theme.accent
                } else {
                    rgba(0x00000000)
                })
                .hover(move |style| style.bg(theme.hover))
                .focus(move |style| style.bg(theme.selection_muted))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active { theme.text } else { theme.text_muted })
                .on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.set_pane(target, window, cx);
                }))
                .child(label)
        };

        // A panel's button toggles it, and shows as active while it is open.
        let panel_open = self.active_panel().is_some();
        let panel_button = |label: &'static str, kind: PanelKind| {
            let active = panel_open && kind.pane() == pane;
            div()
                .id(label)
                .debug_selector(|| label.to_owned())
                .h_full()
                .px(px(8.0))
                .flex()
                .items_center()
                .tab_index(0)
                .cursor_pointer()
                .border_t_2()
                .border_color(if active {
                    theme.accent
                } else {
                    rgba(0x00000000)
                })
                .hover(move |style| style.bg(theme.hover))
                .focus(move |style| style.bg(theme.selection_muted))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active { theme.text } else { theme.text_muted })
                .on_click(cx.listener(move |workspace, _, _, cx| {
                    workspace.toggle_panel(kind, cx);
                }))
                .child(label)
        };

        let ddl_button = || {
            let active = pane == TablePane::Ddl;
            div()
                .id("DDL")
                .debug_selector(|| "DDL".to_owned())
                .h_full()
                .px(px(8.0))
                .flex()
                .items_center()
                .tab_index(0)
                .cursor_pointer()
                .border_t_2()
                .border_color(if active {
                    theme.accent
                } else {
                    rgba(0x00000000)
                })
                .hover(move |style| style.bg(theme.hover))
                .focus(move |style| style.bg(theme.selection_muted))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active { theme.text } else { theme.text_muted })
                .on_click(cx.listener(|workspace, _, window, cx| {
                    workspace.set_pane(TablePane::Ddl, window, cx);
                }))
                .child("DDL")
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
                    .child(segment("Data", TablePane::Data))
                    .child(segment("Structure", TablePane::Structure))
                    .child(segment("Index", TablePane::Index))
                    .when(pane == TablePane::Structure, |bar| {
                        bar.child(panel_button("Triggers", PanelKind::Triggers))
                    })
                    .when(pane == TablePane::Index, |bar| {
                        bar.child(panel_button("Checks", PanelKind::Checks))
                    })
                    .child(ddl_button()),
            )
            .when(grid.is_some(), |footer| {
                footer.child(
                    div()
                        .flex()
                        .min_w(px(0.0))
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(summary),
                        )
                        .children(pager)
                        .child(
                            Button::new("grid-columns", columns_label).on_click(cx.listener(
                                |workspace, _, _, cx| {
                                    if let Some(grid) = workspace.active_grid() {
                                        grid.update(cx, |view, cx| view.open_columns_menu(cx));
                                    }
                                },
                            )),
                        )
                        .child(
                            Button::new("grid-filters", filters_label).on_click(cx.listener(
                                |workspace, _, window, cx| workspace.show_filters(window, cx),
                            )),
                        ),
                )
            })
            .into_any_element()
    }

    fn set_pane(&mut self, pane: TablePane, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.tabs.active().and_then(Tab::as_table).cloned() else {
            return;
        };
        let Some(tab) = self.tables.get_mut(&table) else {
            return;
        };
        if tab.pane == pane {
            return;
        }
        tab.pane = pane;
        // A panel belongs to the pane it opened under.
        let keeps_panel = matches!(
            (pane, &tab.panel),
            (TablePane::Index, Some(TablePanel::Checks(_)))
                | (TablePane::Structure, Some(TablePanel::Triggers(_)))
        );
        if !keeps_panel {
            tab.panel = None;
        }
        match pane {
            TablePane::Structure => {
                if let Some(view) = &tab.structure {
                    view.update(cx, |view, cx| view.reload(cx));
                } else {
                    let view = cx.new(|cx| StructureView::new(table, self.connection.clone(), cx));
                    tab._structure_subscription =
                        Some(cx.subscribe(&view, |workspace, view, _: &AlterHeld, cx| {
                            let this = cx.entity().downgrade();
                            let handle = workspace.window;
                            cx.defer(move |cx| {
                                let _ = handle.update(cx, |_, window, cx| {
                                    let _ = this.update(cx, |workspace, cx| {
                                        if let Some(request) = workspace.alter_request(&view, cx) {
                                            workspace.ask(
                                                request,
                                                Subject::Alter(view),
                                                window,
                                                cx,
                                            );
                                        }
                                    });
                                });
                            });
                        }));
                    tab.structure = Some(view);
                }
                self.keep_field_edit(cx);
            }
            TablePane::Index => {
                if let Some(view) = &tab.indexes {
                    view.update(cx, |view, cx| view.reload(cx));
                } else {
                    let view = cx.new(|cx| IndexView::new(table, self.connection.clone(), cx));
                    tab._index_subscription =
                        Some(cx.subscribe(&view, |workspace, view, _: &AlterHeld, cx| {
                            let this = cx.entity().downgrade();
                            let handle = workspace.window;
                            cx.defer(move |cx| {
                                let _ = handle.update(cx, |_, window, cx| {
                                    let _ = this.update(cx, |workspace, cx| {
                                        let request =
                                            view.read(cx).held().and_then(|(title, statements)| {
                                                workspace.ddl_request(title, statements, "Commit")
                                            });
                                        if let Some(request) = request {
                                            workspace.ask(
                                                request,
                                                Subject::AlterIndex(view),
                                                window,
                                                cx,
                                            );
                                        }
                                    });
                                });
                            });
                        }));
                    tab.indexes = Some(view);
                }
                self.keep_field_edit(cx);
            }
            TablePane::Ddl => {
                if let Some(view) = &tab.ddl {
                    view.update(cx, |view, cx| view.reload(cx));
                } else {
                    tab.ddl = Some(cx.new(|cx| DdlView::new(table, self.connection.clone(), cx)));
                }
                self.keep_field_edit(cx);
            }
            TablePane::Data => {
                // Focus the grid so Data's shortcuts (e.g. Commit) work again.
                let results = tab.grid.read(cx).results().read(cx);
                if results.rows().is_some() {
                    window.focus(results.focus_handle());
                }
            }
        }
        cx.notify();
    }

    /// Reads the pane in front again, as it does when its tab comes to front.
    fn reload_pane(&mut self, pane: TablePane, cx: &mut Context<Self>) {
        match pane {
            TablePane::Data => {
                if let Some(grid) = self.active_grid().cloned() {
                    grid.update(cx, |grid, cx| grid.ensure_loaded(cx));
                }
            }
            TablePane::Structure => {
                if let Some(view) = self.active_structure().cloned() {
                    view.update(cx, |view, cx| view.reload(cx));
                }
            }
            TablePane::Index => {
                if let Some(view) = self.active_index().cloned() {
                    view.update(cx, |view, cx| view.reload(cx));
                }
            }
            TablePane::Ddl => {
                if let Some(view) = self.active_ddl().cloned() {
                    view.update(cx, |view, cx| view.reload(cx));
                }
            }
        }
        match self.active_panel().cloned() {
            Some(TablePanel::Checks(view)) => view.update(cx, |view, cx| view.reload(cx)),
            Some(TablePanel::Triggers(view)) => view.update(cx, |view, cx| view.reload(cx)),
            None => {}
        }
    }

    /// Opens the panel `kind` under its pane, or closes it when it is open.
    fn toggle_panel(&mut self, kind: PanelKind, cx: &mut Context<Self>) {
        let Some(table) = self.tabs.active().and_then(Tab::as_table).cloned() else {
            return;
        };
        let Some(tab) = self.tables.get_mut(&table) else {
            return;
        };
        if matches!(
            (kind, &mut tab.panel),
            (PanelKind::Checks, Some(TablePanel::Checks(_)))
                | (PanelKind::Triggers, Some(TablePanel::Triggers(_)))
        ) {
            tab.panel = None;
            cx.notify();
            return;
        }
        tab.pane = kind.pane();
        tab.panel = Some(match kind {
            PanelKind::Checks => match tab.panel.take() {
                Some(TablePanel::Checks(view)) => {
                    view.update(cx, |view, cx| view.reload(cx));
                    TablePanel::Checks(view)
                }
                _ => TablePanel::Checks(
                    cx.new(|cx| ChecksView::new(table, self.connection.clone(), cx)),
                ),
            },
            PanelKind::Triggers => match tab.panel.take() {
                Some(TablePanel::Triggers(view)) => {
                    view.update(cx, |view, cx| view.reload(cx));
                    TablePanel::Triggers(view)
                }
                _ => TablePanel::Triggers(
                    cx.new(|cx| TriggersView::new(table, self.connection.clone(), cx)),
                ),
            },
        });
        cx.notify();
    }

    fn active_table(&self) -> Option<&TableTab> {
        self.tabs
            .active()
            .and_then(Tab::as_table)
            .and_then(|table| self.tables.get(table))
    }

    fn active_structure(&self) -> Option<&Entity<StructureView>> {
        self.active_table()
            .filter(|tab| tab.pane == TablePane::Structure)
            .and_then(|tab| tab.structure.as_ref())
    }

    fn active_index(&self) -> Option<&Entity<IndexView>> {
        self.active_table()
            .filter(|tab| tab.pane == TablePane::Index)
            .and_then(|tab| tab.indexes.as_ref())
    }

    fn active_ddl(&self) -> Option<&Entity<DdlView>> {
        self.active_table()
            .filter(|tab| tab.pane == TablePane::Ddl)
            .and_then(|tab| tab.ddl.as_ref())
    }

    /// The panel under the pane in front, when one is open for that pane.
    fn active_panel(&self) -> Option<&TablePanel> {
        let tab = self.active_table()?;
        tab.panel.as_ref().filter(|panel| match panel {
            TablePanel::Checks(_) => tab.pane == TablePane::Index,
            TablePanel::Triggers(_) => tab.pane == TablePane::Structure,
        })
    }

    fn active_grid(&self) -> Option<&Entity<TableView>> {
        self.active_table()
            .filter(|tab| tab.pane == TablePane::Data)
            .map(|tab| &tab.grid)
    }

    /// The grid in front: a table's rows or a query's results.
    fn active_results(&self, cx: &App) -> Option<Entity<ResultGrid>> {
        if let Some(grid) = self.active_grid() {
            return Some(grid.read(cx).results().clone());
        }
        self.active_query()
            .map(|query| query.read(cx).results().clone())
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

    /// Opens an editor in the inspector's field for `column`, holding the
    /// value the rows described share (empty when they differ).
    fn edit_field(&mut self, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(results) = self.active_results(cx) else {
            return;
        };
        self.finish_field_edit(true, window, cx);
        let Some(details) = results.read(cx).details() else {
            return;
        };
        let Some(field) = details.fields.get(column) else {
            return;
        };
        let rows = details.indices.clone();
        let several = field.distinct > 1;
        let initial = match (&field.value, several) {
            (Some(text), false) => text.clone(),
            _ => String::new(),
        };
        if !results.update(cx, |grid, cx| {
            grid.select_column(column, cx);
            grid.may_edit_rows(&rows, cx)
        }) {
            return;
        }
        let editor = cx.new(|cx| {
            let mut editor = TextField::new(if several { "Multiple values" } else { "" }, cx)
                .with_text(initial.clone());
            editor.select_all_text(cx);
            editor
        });
        let focus = gpui::Focusable::focus_handle(editor.read(cx), cx);
        let _subscriptions = vec![
            cx.subscribe_in(
                &editor,
                window,
                |workspace, _, _: &Submitted, window, cx| {
                    workspace.finish_field_edit(true, window, cx);
                },
            ),
            cx.subscribe_in(
                &editor,
                window,
                |workspace, _, _: &Cancelled, window, cx| {
                    workspace.finish_field_edit(false, window, cx);
                },
            ),
            // Clicking elsewhere keeps what was typed, as in the grid.
            cx.on_blur(&focus, window, |workspace, _, cx| {
                workspace.keep_field_edit(cx);
            }),
        ];
        window.focus(&focus);
        self.field_editor = Some(FieldEditor {
            results,
            rows,
            column,
            initial,
            editor,
            _subscriptions,
        });
        cx.notify();
    }

    /// Closes the inspector's editor, keeping its value or not, and gives the
    /// grid its focus back.
    fn finish_field_edit(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let results = self
            .field_editor
            .as_ref()
            .map(|editor| editor.results.clone());
        if keep {
            self.keep_field_edit(cx);
        } else if self.field_editor.take().is_some() {
            cx.notify();
        }
        if let Some(results) = results {
            window.focus(&results.read(cx).focus_handle().clone());
        }
    }

    /// Closes the inspector's editor and keeps a changed value as a pending
    /// edit of each row it described.
    fn keep_field_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.field_editor.take() else {
            return;
        };
        let text = editor.editor.read(cx).text().to_string();
        if text != editor.initial {
            editor.results.update(cx, |grid, cx| {
                grid.set_text_at(&editor.rows, editor.column, &text, cx);
            });
        }
        cx.notify();
    }

    fn inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // The rows in front: a table's, or a query's results.
        let grid = match (self.active_grid(), self.active_query()) {
            (Some(table), _) => Some(table.read(cx).results().clone()),
            (_, Some(query)) => Some(query.read(cx).results().clone()),
            _ => None,
        };
        let details = grid.as_ref().and_then(|grid| grid.read(cx).details());
        // The editor shows only on the grid it was opened for.
        let editor = self
            .field_editor
            .as_ref()
            .filter(|editor| Some(&editor.results) == grid.as_ref())
            .map(|editor| (editor.column, editor.editor.clone()));
        let workspace = cx.entity().downgrade();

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
        .editing(editor, move |column, window, cx| {
            workspace
                .update(cx, |workspace, cx| workspace.edit_field(column, window, cx))
                .ok();
        })
    }

    fn sidebar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.sidebar_tab {
            SidebarTab::Items => self.explorer.clone().into_any_element(),
            SidebarTab::Queries => self.saved_list.clone().into_any_element(),
            SidebarTab::History => self.query_history.clone().into_any_element(),
        };

        let dot = environment_color(theme, self.target.environment);
        let label = self.target.database_label();
        // design.md §11: ⌘K's visible control. Click the database to open
        // another one on this server.
        let database =
            div()
                .id("open-database")
                .flex()
                .items_center()
                .gap_2()
                .min_w(px(0.0))
                .px(px(6.0))
                .py(px(3.0))
                .ml(px(-6.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |style| style.bg(theme.sidebar_hover))
                .tooltip(|_, cx| {
                    super::components::Tooltip::view(
                        "Open Database…".into(),
                        Some(shortcut("⌘K", "Ctrl+K").into()),
                        cx,
                    )
                })
                .on_click(cx.listener(|workspace, _, window, cx| {
                    workspace.toggle_database_picker(window, cx)
                }))
                .child(div().size(px(6.0)).flex_shrink_0().rounded_full().bg(dot))
                .child(
                    div()
                        .truncate()
                        .font_family(MONO)
                        .text_size(px(12.0))
                        .text_color(theme.sidebar_text_muted)
                        .child(label),
                );
        let footer = div()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(database)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    // design.md §7: a table is defined without typing SQL, from
                    // the tree it will appear in.
                    .when(
                        self.sidebar_tab == SidebarTab::Items
                            && self.connection.capabilities().alter_structure,
                        |row| {
                            row.child(
                                IconButton::new("new-table", IconKind::Plus, "New table").on_click(
                                    cx.listener(|workspace, _, window, cx| {
                                        workspace.open_new_table(window, cx)
                                    }),
                                ),
                            )
                        },
                    )
                    .child(self.schema_picker(theme, cx)),
            );

        let search = self.sidebar_search[match self.sidebar_tab {
            SidebarTab::Items => 0,
            SidebarTab::Queries => 1,
            SidebarTab::History => 2,
        }]
        .clone();

        Sidebar::new(
            self.sidebar_tab,
            cx.listener(|workspace, tab: &SidebarTab, _, cx| {
                workspace.show_sidebar_tab(*tab, cx);
            }),
            body,
            footer,
        )
        .search(search)
    }
}

impl Workspace {
    /// The footer's schema pop-up: All Schemas, then each schema. The tree
    /// lists only the one chosen, and the choice is kept for this database.
    fn schema_picker(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let explorer = self.explorer.read(cx);
        let current = explorer.only().map(str::to_string);
        let schemas = explorer.schemas().map(<[String]>::to_vec);
        let label = current.clone().unwrap_or_else(|| ALL_SCHEMAS.to_string());

        let menu = (self.schema_menu)
            .then_some(schemas)
            .flatten()
            .map(|schemas| {
                let choices = std::iter::once(None).chain(schemas.into_iter().map(Some));
                let list = Select::new("schema-menu")
                    .min_width(160.0)
                    .max_height(320.0)
                    .on_dismiss(cx.listener(|workspace, _, _, cx| {
                        workspace.schema_menu = false;
                        cx.notify();
                    }))
                    .items(choices.enumerate().map(|(index, schema)| {
                        let text = schema.clone().unwrap_or_else(|| ALL_SCHEMAS.to_string());
                        SelectItem::new(
                            ElementId::Name(format!("schema-choice-{index}").into()),
                            text.clone(),
                        )
                        .current(schema == current)
                        .debug(format!("schema-choice {text}"))
                        .on_click(cx.listener(
                            move |workspace, _, _, cx| workspace.choose_schema(schema.clone(), cx),
                        ))
                    }));
                // Opens upward from the footer, kept inside the window.
                div().absolute().bottom(px(28.0)).right_0().child(
                    gpui::deferred(
                        gpui::anchored()
                            .anchor(gpui::Corner::BottomRight)
                            .snap_to_window_with_margin(px(8.0))
                            .child(list),
                    )
                    .with_priority(1),
                )
            });

        let trigger = div()
            .id("schema-picker")
            .debug_selector(|| "schema-picker".to_owned())
            .max_w(px(120.0))
            .flex()
            .items_center()
            .gap_1()
            .px(px(6.0))
            .py(px(3.0))
            .mr(px(-6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .text_size(px(12.0))
            .text_color(theme.sidebar_text_muted)
            .hover(move |style| style.bg(theme.sidebar_hover))
            .tooltip(|_, cx| super::components::Tooltip::view("Show Schema".into(), None, cx))
            .on_click(cx.listener(|workspace, _, _, cx| {
                workspace.schema_menu = !workspace.schema_menu;
                cx.notify();
            }))
            .child(div().min_w(px(0.0)).truncate().child(label))
            .child(
                gpui::svg()
                    .path(IconKind::ChevronUpDown.path(crate::icons::IconTone::Muted))
                    .size(px(12.0))
                    .text_color(theme.sidebar_text_muted)
                    .flex_shrink_0(),
            );

        // The list sits beside the trigger, not in it, so choosing an item
        // isn't also a click on the trigger.
        div()
            .relative()
            .flex_shrink_0()
            .child(trigger)
            .children(menu)
    }

    /// Limits the tree to `schema` (all for `None`) and keeps the choice for
    /// this connection and database.
    fn choose_schema(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        self.schema_menu = false;
        let (server, database) = &self.scope;
        self.stores
            .state
            .borrow_mut()
            .set_schema(server, database, schema.as_deref());
        self.explorer
            .update(cx, |explorer, cx| explorer.show_only(schema, cx));
        cx.notify();
    }

    fn side_panel(
        &self,
        panel: SidePanel,
        (width, other_width): (f32, f32),
        body: impl IntoElement,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = match panel {
            SidePanel::Sidebar => "resize-sidebar",
            SidePanel::Inspector => "resize-inspector",
        };
        let active = self
            .panel_resize
            .as_ref()
            .is_some_and(|resize| resize.panel == panel);
        let handle = div()
            .id(id)
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(8.0))
            .when(panel == SidePanel::Sidebar, |handle| handle.right_0())
            .when(panel == SidePanel::Inspector, |handle| handle.left_0())
            .cursor(CursorStyle::ResizeLeftRight)
            .tab_index(0)
            .border_2()
            .border_color(rgba(0x00000000))
            .hover(move |style| style.bg(theme.selection_muted))
            .focus(move |style| style.border_color(theme.focus_ring))
            .when(active, |handle| handle.bg(theme.selection_muted))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    workspace.panel_resize = Some(PanelResize {
                        panel,
                        start_x: event.position.x,
                        start_width: width,
                        other_width,
                        width,
                    });
                    cx.notify();
                }),
            )
            .on_key_down(
                cx.listener(move |workspace, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.modifiers.modified() || workspace.panel_resize.is_some() {
                        return;
                    }
                    let delta = match event.keystroke.key.as_str() {
                        "left" => -16.0,
                        "right" => 16.0,
                        _ => return,
                    };
                    let resized = panel.resize_width(
                        width,
                        delta,
                        other_width,
                        f32::from(window.viewport_size().width),
                    );
                    if resized != width {
                        workspace.save_panel_widths(panel, resized, other_width);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            );

        div()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .relative()
            .child(body)
            .child(handle)
    }

    // Capture movement and release even when the pointer leaves the divider.
    // The canvas only registers window listeners; it doesn't paint or hit-test.
    fn panel_resize_capture(cx: &mut Context<Self>) -> impl IntoElement {
        let moved = cx.listener(|workspace, event: &MouseMoveEvent, window, cx| {
            if workspace.panel_resize.is_some() {
                if event.dragging() {
                    workspace.move_panel_resize(event.position.x, window, cx);
                    cx.stop_propagation();
                } else {
                    workspace.finish_panel_resize(cx);
                }
            }
        });
        let released = cx.listener(|workspace, event: &MouseUpEvent, window, cx| {
            if event.button == MouseButton::Left && workspace.panel_resize.is_some() {
                workspace.move_panel_resize(event.position.x, window, cx);
                workspace.finish_panel_resize(cx);
                cx.stop_propagation();
            }
        });
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |event, phase, window, cx| {
                    if phase.capture() {
                        moved(event, window, cx);
                    }
                });
                window.on_mouse_event(move |event, phase, window, cx| {
                    if phase.capture() {
                        released(event, window, cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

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

impl Drop for Workspace {
    fn drop(&mut self) {
        let connection = self.connection.clone();
        db::spawn(async move { connection.close().await });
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

        let theme = Theme::default();
        let has_tab = self.tabs.active().is_some();
        let (sidebar_width, inspector_width) = self.panel_widths(window);

        let main = div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex()
            .flex_col()
            .child(self.navigation_bar(theme, cx))
            .child(self.tab_strip(theme, cx))
            .child(self.content())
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
            .on_action(cx.listener(|workspace, _: &Reload, _, cx| workspace.reload(cx)))
            .on_action(cx.listener(|workspace, _: &OpenPalette, window, cx| {
                workspace.toggle_palette(window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &OpenExport, window, cx| {
                workspace.open_export(window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &OpenDatabase, window, cx| {
                workspace.toggle_database_picker(window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &OpenConnection, window, cx| {
                workspace.toggle_connection_picker(window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &JumpToColumn, window, cx| {
                workspace.toggle_column_picker(window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &NewQuery, window, cx| {
                workspace.open_query(None, window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &CloseTab, window, cx| {
                workspace.run_action(Action::CloseTab, window, cx);
            }))
            .child(Self::panel_resize_capture(cx))
            .child(self.toolbar(theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .when(self.sidebar_open, |row| {
                        let sidebar = self.sidebar(theme, cx);
                        row.child(self.side_panel(
                            SidePanel::Sidebar,
                            (sidebar_width, inspector_width),
                            sidebar,
                            theme,
                            cx,
                        ))
                    })
                    .child(main)
                    .when(self.inspector_open, |row| {
                        let inspector = self.inspector(cx);
                        row.child(self.side_panel(
                            SidePanel::Inspector,
                            (inspector_width, sidebar_width),
                            inspector,
                            theme,
                            cx,
                        ))
                    }),
            )
            .when_some(self.palette.as_ref(), |root, (palette, _)| {
                root.child(self.palette_overlay(palette.clone(), cx))
            })
            .when_some(self.export.as_ref(), |root, (sheet, _)| {
                // A sheet: the workspace behind it takes no clicks.
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .justify_center()
                        .pt(px(56.0))
                        .bg(theme.overlay_scrim)
                        .occlude()
                        .child(sheet.clone()),
                )
            })
            .when_some(self.new_table.as_ref(), |root, (dialog, _)| {
                root.child(dialog.clone())
            })
            .when_some(self.processes.as_ref(), |root, (list, _)| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .justify_center()
                        .pt(px(56.0))
                        .bg(theme.overlay_scrim)
                        .occlude()
                        .child(list.clone()),
                )
            })
            .when_some(self.confirmation.as_ref(), |root, asking| {
                root.child(confirm::overlay(asking.modal.clone()))
            })
            .when(self.panel_resize.is_some(), |root| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::ResizeLeftRight),
                )
            })
    }
}

/// The inspector's editor: which rows and column it edits, in which grid,
/// and the value it opened with.
struct FieldEditor {
    results: Entity<ResultGrid>,
    rows: Vec<usize>,
    column: usize,
    initial: String,
    editor: Entity<TextField>,
    _subscriptions: Vec<Subscription>,
}

#[cfg(test)]
mod window_tests {
    use super::*;
    use crate::{
        app::{focus_workspace, open_workspace},
        db::{ConnectionConfig, TlsMode},
        profiles::{Environment, Profiles},
        secrets::MemorySecrets,
        ui::ConnectionForm,
    };

    fn test_workspace<'a>(
        cx: &'a mut gpui::TestAppContext,
        dir: &tempfile::TempDir,
    ) -> (Entity<Workspace>, &'a mut gpui::VisualTestContext) {
        cx.add_window_view(|window, cx| {
            let stores = WorkspaceStores {
                state: Rc::new(RefCell::new(WorkspaceState::open(dir.path()))),
                drafts: Rc::new(RefCell::new(Drafts::open(dir.path()))),
                saved: cx.new(|_| SavedQueries::open(dir.path())),
                log: cx.new(|_| QueryLog::open(dir.path())),
            };
            let target = Target {
                engine: crate::db::Engine::Postgres,
                host: "localhost".into(),
                port: 5432,
                database: "test".into(),
                user: "test".into(),
                tls_mode: TlsMode::Disable,
                environment: Environment::Local,
                name: None,
                color: None,
            };
            Workspace::new(stores, Connection::unconnected(), target, window, cx)
        })
    }

    #[gpui::test]
    fn the_sidebar_search_fills_the_sidebar_on_every_tab(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| cx.set_global(crate::settings::Settings::default()));
        let (view, cx) = test_workspace(cx, &dir);
        for tab in SidebarTab::ALL {
            view.update(cx, |view, cx| view.show_sidebar_tab(tab, cx));
            cx.run_until_parked();
            let bounds = cx
                .debug_bounds("search-field")
                .expect("the search field is drawn");
            let width = f32::from(bounds.size.width);
            assert!(width > 180.0, "{tab:?}: the search field is {width} wide");
        }
        let _ = view;
    }

    #[gpui::test]
    fn disabling_history_skips_new_runs_in_memory_and_on_disk(cx: &mut gpui::TestAppContext) {
        use crate::settings::{update_settings, Settings};

        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| cx.set_global(Settings::default()));
        let (view, cx) = test_workspace(cx, &dir);
        view.update(cx, |view, cx| {
            let run = |sql: &str| QueryRan {
                sql: sql.into(),
                elapsed_ms: 1,
                rows: Some(1),
                error: None,
            };
            view.record_run(&run("select 1"), cx);
            update_settings(cx, |settings| settings.record_query_history = false);
            view.record_run(&run("select 2"), cx);
            assert_eq!(view.stores.log.read(cx).records().len(), 1);

            update_settings(cx, |settings| settings.record_query_history = true);
            view.record_run(&run("select 3"), cx);
            let records = view.stores.log.read(cx).records();
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].sql, "select 3");
            assert_eq!(records[1].sql, "select 1");
            assert_eq!(QueryLog::open(dir.path()).records(), records);
        });
    }

    fn edit_active_table(view: &mut Workspace, cx: &mut Context<Workspace>) {
        let grid = view.active_grid().unwrap().clone();
        grid.update(cx, |grid, cx| {
            grid.show_test_page(
                db::RowSet {
                    columns: vec![db::Column {
                        name: "id".into(),
                        type_name: "integer".into(),
                        sql_type: "integer".into(),
                        primary_key: true,
                    }],
                    rows: vec![vec![Some("1".into())]],
                    truncated: false,
                },
                cx,
            );
            grid.results()
                .update(cx, |results, cx| results.set_text_at(&[0], 0, "2", cx));
        });
    }

    fn workspace_window(
        cx: &mut gpui::TestAppContext,
        dir: &std::path::Path,
        database: &str,
    ) -> gpui::WindowHandle<Workspace> {
        let dir = dir.to_path_buf();
        let database = database.to_string();
        cx.add_window(move |window, cx| {
            let stores = WorkspaceStores {
                state: Rc::new(RefCell::new(WorkspaceState::open(&dir))),
                drafts: Rc::new(RefCell::new(Drafts::open(&dir))),
                saved: cx.new(|_| SavedQueries::open(&dir)),
                log: cx.new(|_| QueryLog::open(&dir)),
            };
            let target = Target {
                engine: crate::db::Engine::Postgres,
                host: "localhost".into(),
                port: 5432,
                database,
                user: "test".into(),
                tls_mode: TlsMode::Disable,
                environment: Environment::Local,
                name: None,
                color: None,
            };
            Workspace::new(stores, Connection::unconnected(), target, window, cx)
        })
    }

    #[gpui::test]
    fn app_quit_collects_pending_edits_from_every_workspace(cx: &mut gpui::TestAppContext) {
        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        let first = workspace_window(cx, dir1.path(), "one");
        let second = workspace_window(cx, dir2.path(), "two");
        let pending = |handle: &gpui::WindowHandle<Workspace>, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                handle
                    .read(cx)
                    .unwrap()
                    .tables
                    .values()
                    .map(|tab| tab.grid.read(cx).pending_count(cx))
                    .sum::<usize>()
            })
        };
        let find_prompt = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                [first, second].into_iter().find_map(|handle| {
                    handle.read(cx).ok().and_then(|workspace| {
                        workspace
                            .confirmation
                            .as_ref()
                            .map(|asking| asking.modal.clone())
                    })
                })
            })
        };
        let answer =
            |prompt: Entity<Confirmation>, answer: ConfirmEvent, cx: &mut gpui::TestAppContext| {
                cx.update(|cx| prompt.update(cx, |_, cx| cx.emit(answer)));
                cx.run_until_parked();
            };

        // An edit in one workspace prompts even while another is active.
        second
            .update(cx, |view, _window, cx| {
                view.open_table(TableRef::new("public", "orders"), cx);
                edit_active_table(view, cx);
            })
            .unwrap();
        cx.run_until_parked();
        first
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.update(crate::app::request_quit);
        let prompt = find_prompt(cx).expect("quitting asks about pending edits");
        answer(prompt, ConfirmEvent::Cancelled, cx);
        assert_eq!(pending(&first, cx), 0);
        assert_eq!(pending(&second, cx), 1);

        // Confirming discards edits in every workspace, not only the active one.
        first
            .update(cx, |view, _window, cx| {
                view.open_table(TableRef::new("public", "orders"), cx);
                edit_active_table(view, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.update(crate::app::request_quit);
        let prompt = find_prompt(cx).expect("quitting asks with edits in both workspaces");
        answer(prompt, ConfirmEvent::Confirmed, cx);
        assert_eq!(pending(&first, cx), 0);
        assert_eq!(pending(&second, cx), 0);
        assert!(find_prompt(cx).is_none());
    }

    #[gpui::test]
    fn quitting_with_no_pending_edits_does_not_ask(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let handle = workspace_window(cx, dir.path(), "one");
        cx.update(crate::app::request_quit);
        cx.update(|cx| assert!(handle.read(cx).unwrap().confirmation.is_none()));
    }

    #[gpui::test]
    fn closing_checks_only_the_affected_tables_and_cancel_preserves_edits(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (view, cx) = test_workspace(cx, &dir);
        let orders = TableRef::new("public", "orders");
        view.update(cx, |view, cx| {
            view.open_table(orders.clone(), cx);
            edit_active_table(view, cx);
            view.open_table(TableRef::new("public", "customers"), cx);
        });
        let answer = |cx: &mut gpui::VisualTestContext, answer: ConfirmEvent| {
            cx.update(|_, cx| {
                let modal = view.read(cx).confirmation.as_ref().unwrap().modal.clone();
                modal.update(cx, |_, cx| cx.emit(answer));
            });
        };
        view.update_in(cx, |view, window, cx| view.disconnect(window, cx));
        answer(cx, ConfirmEvent::Cancelled);
        view.update_in(cx, |view, window, cx| {
            assert!(!view.can_close(&CloseTarget::Window, window, cx));
        });
        answer(cx, ConfirmEvent::Cancelled);
        view.update_in(cx, |view, window, cx| {
            view.run_action(Action::CloseTab, window, cx);
            assert!(view.confirmation.is_none(), "the clean tab closes directly");
            assert_eq!(view.tabs.active().and_then(Tab::as_table), Some(&orders));
            view.run_action(Action::CloseTab, window, cx);
        });
        answer(cx, ConfirmEvent::Cancelled);
        view.update_in(cx, |view, window, cx| {
            assert_eq!(view.active_grid().unwrap().read(cx).pending_count(cx), 1);
            view.open_table(TableRef::new("public", "customers"), cx);
            view.close_tab(0, window, cx);
        });
        answer(cx, ConfirmEvent::Confirmed);
        cx.update(|_, cx| {
            assert!(!view.read(cx).tables.contains_key(&orders));
            assert_eq!(view.read(cx).tabs.iter().count(), 1);
        });
    }

    #[gpui::test]
    fn reload_is_offered_for_a_table_and_keeps_pending_edits(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::bind_grid_keys);
        let dir = tempfile::tempdir().unwrap();
        let (view, cx) = test_workspace(cx, &dir);
        let offered = |view: &Entity<Workspace>, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| view.read(cx).available_actions(cx))
        };
        // Reconnect is always there; Reload needs a table in front.
        let actions = offered(&view, cx);
        assert!(actions.contains(&Action::Reconnect));
        assert!(!actions.contains(&Action::Reload));

        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.preview(TableRef::new("public", "orders"), cx)
            })
        });
        assert!(offered(&view, cx).contains(&Action::Reload));

        view.update(cx, edit_active_table);
        cx.run_until_parked();
        // ⌘R with an edit pending leaves the page and the edit as they are.
        cx.update(|_, cx| view.update(cx, |view, cx| view.reload(cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let grid = view.read(cx).active_grid().unwrap().clone();
            let grid = grid.read(cx);
            assert_eq!(grid.pending_count(cx), 1);
            assert!(!grid.is_loading());
        });
    }

    #[gpui::test]
    fn single_clicks_share_a_preview_tab_until_an_edit_keeps_it(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::bind_grid_keys);
        let dir = tempfile::tempdir().unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let stores = WorkspaceStores {
                state: Rc::new(RefCell::new(WorkspaceState::open(dir.path()))),
                drafts: Rc::new(RefCell::new(Drafts::open(dir.path()))),
                saved: cx.new(|_| SavedQueries::open(dir.path())),
                log: cx.new(|_| QueryLog::open(dir.path())),
            };
            let target = Target {
                engine: crate::db::Engine::Postgres,
                host: "localhost".into(),
                port: 5432,
                database: "test".into(),
                user: "test".into(),
                tls_mode: TlsMode::Disable,
                environment: Environment::Local,
                name: None,
                color: None,
            };
            Workspace::new(stores, Connection::unconnected(), target, window, cx)
        });
        let table = |name: &str| TableRef::new("public", name);
        let open = |view: &Entity<Workspace>, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                let view = view.read(cx);
                let names: Vec<String> = view.tabs.iter().map(|tab| tab.label()).collect();
                let preview = view.tabs.previewed().map(|tab| tab.label());
                (names, preview, view.tables.len())
            })
        };

        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.preview(table("orders"), cx);
                view.preview(table("customers"), cx);
            })
        });
        // One tab, and the replaced table's view went with it.
        assert_eq!(
            open(&view, cx),
            (vec!["customers".into()], Some("customers".into()), 1)
        );

        // An edit in the previewed table keeps its tab.
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let grid = view.active_grid().unwrap().clone();
                grid.update(cx, |grid, cx| {
                    grid.show_test_page(
                        db::RowSet {
                            columns: vec![db::Column {
                                name: "id".into(),
                                type_name: "integer".into(),
                                sql_type: "integer".into(),
                                primary_key: true,
                            }],
                            rows: vec![vec![Some("1".into())]],
                            truncated: false,
                        },
                        cx,
                    );
                    grid.results()
                        .update(cx, |results, cx| results.set_text_at(&[0], 0, "2", cx));
                });
            })
        });
        cx.run_until_parked();
        assert_eq!(open(&view, cx).1, None, "the edit kept the tab");
        cx.update(|_, cx| view.update(cx, |view, cx| view.preview(table("items"), cx)));
        assert_eq!(
            open(&view, cx),
            (
                vec!["customers".into(), "items".into()],
                Some("items".into()),
                2
            )
        );
    }

    #[gpui::test]
    fn the_footer_preserves_pending_data_edits_and_restores_commit_shortcut(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::ui::bind_grid_keys);
        let dir = tempfile::tempdir().unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let stores = WorkspaceStores {
                state: Rc::new(RefCell::new(WorkspaceState::open(dir.path()))),
                drafts: Rc::new(RefCell::new(Drafts::open(dir.path()))),
                saved: cx.new(|_| SavedQueries::open(dir.path())),
                log: cx.new(|_| QueryLog::open(dir.path())),
            };
            let target = Target {
                engine: crate::db::Engine::Postgres,
                host: "localhost".into(),
                port: 5432,
                database: "test".into(),
                user: "test".into(),
                tls_mode: TlsMode::Disable,
                environment: Environment::Staging,
                name: None,
                color: None,
            };
            Workspace::new(stores, Connection::unconnected(), target, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.0), px(750.0)));
        let orders = TableRef::new("public", "orders");
        let customers = TableRef::new("public", "customers");
        let grid = cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| {
                view.open_table(orders.clone(), cx);
                let grid = view.active_grid().unwrap().clone();
                grid.update(cx, |grid, cx| {
                    grid.show_test_page(
                        db::RowSet {
                            columns: vec![db::Column {
                                name: "id".into(),
                                type_name: "integer".into(),
                                sql_type: "integer".into(),
                                primary_key: true,
                            }],
                            rows: vec![vec![Some("1".into())]],
                            truncated: false,
                        },
                        cx,
                    );
                    grid.results()
                        .update(cx, |results, cx| results.set_text_at(&[0], 0, "2", cx));
                });
                assert_eq!(grid.read(cx).pending_count(cx), 1);
                grid
            })
        });
        cx.run_until_parked();
        let bounds = cx.debug_bounds("Structure").unwrap();
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(view.active_table().unwrap().pane, TablePane::Structure);
            assert!(view.active_results(cx).is_none());
            assert!(view.current_view(cx).is_none());
            assert!(view.tab_modified(&Tab::Table(orders.clone()), cx));
        });

        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.open_table(customers, cx);
                assert!(view.active_grid().is_some());
                view.open_table(orders, cx);
                assert_eq!(view.active_table().unwrap().pane, TablePane::Structure);
            })
        });
        // Index is a third pane, and returning to Data keeps the same edits.
        cx.run_until_parked();
        let bounds = cx.debug_bounds("Index").unwrap();
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(view.active_table().unwrap().pane, TablePane::Index);
            assert!(view.active_index().is_some());
            assert!(view.active_results(cx).is_none());
        });

        // DDL is the fourth pane; it is built the first time it is shown.
        view.update_in(cx, |view, window, cx| {
            view.set_pane(TablePane::Ddl, window, cx)
        });
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(view.active_table().unwrap().pane, TablePane::Ddl);
            assert!(view.active_ddl().is_some());
            assert!(view.active_results(cx).is_none());
        });

        let bounds = cx.debug_bounds("Data").unwrap();
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(view.read(cx).active_grid(), Some(&grid));
            assert_eq!(grid.read(cx).pending_count(cx), 1);
        });
        cx.simulate_keystrokes(shortcut("cmd-s", "ctrl-s"));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(matches!(
                &view.read(cx).confirmation,
                Some(Asking { subject: Subject::Commit(tab), .. }) if tab == &grid
            ));
        });
    }

    #[gpui::test]
    #[ignore = "requires the disposable SCRAM PostgreSQL fixture (including the postgres database)"]
    fn two_live_workspaces_keep_their_drafts_separate(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            let stores = WorkspaceStores {
                state: Rc::new(RefCell::new(WorkspaceState::open(dir.path()))),
                drafts: Rc::new(RefCell::new(Drafts::open(dir.path()))),
                saved: cx.new(|_| SavedQueries::open(dir.path())),
                log: cx.new(|_| QueryLog::open(dir.path())),
            };
            cx.set_global(stores);
        });
        cx.add_window(|_, cx| {
            ConnectionForm::with_stores(Profiles::default(), Rc::new(MemorySecrets::default()), cx)
        });

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let connect = |config| {
            runtime
                .block_on(Connection::connect(config, Duration::from_secs(5)))
                .unwrap()
        };
        let env = |var, default: &str| std::env::var(var).unwrap_or_else(|_| default.into());
        let mut targets = Vec::new();
        for (database, sql) in [
            (env("DB_NAME", "db_connect_test"), "select 'first'"),
            ("postgres".into(), "select 'second'"),
        ] {
            let config = ConnectionConfig {
                host: env("DB_HOST", "127.0.0.1"),
                port: env("DB_PORT", "5432").parse().unwrap(),
                database,
                user: env("DB_USER", "db_connect"),
                password: env("DB_PASSWORD", "db_connect"),
                tls_mode: TlsMode::Disable,
                extras: Default::default(),
            };
            let target = Target {
                engine: crate::db::Engine::Postgres,
                host: config.host.clone(),
                port: config.port,
                database: config.database.clone(),
                user: config.user.clone(),
                tls_mode: config.tls_mode,
                environment: Environment::Local,
                name: None,
                color: None,
            };
            let connection = connect(config.clone());
            cx.update(|cx| {
                assert!(!focus_workspace(&target, cx).unwrap());
                open_workspace(target.clone(), connection, cx).unwrap();
                let count = cx.windows().len();
                assert!(focus_workspace(&target, cx).unwrap());
                assert_eq!(cx.windows().len(), count);
            });
            let handle = cx.update(|cx| {
                cx.windows()
                    .into_iter()
                    .filter_map(|window| window.downcast::<Workspace>())
                    .find(|handle| handle.read(cx).is_ok_and(|view| view.target == target))
                    .unwrap()
            });
            handle
                .update(cx, |view, window, cx| {
                    view.open_query(Some(sql.into()), window, cx)
                })
                .unwrap();
            targets.push((target, handle, sql, config));
        }
        assert_eq!(cx.update(|app| app.windows().len()), 3); // Welcome stayed open.

        for (_, handle, _, _) in &targets {
            handle
                .update(cx, |view, window, cx| view.disconnect(window, cx))
                .unwrap();
        }
        assert_eq!(cx.update(|app| app.windows().len()), 1);
        let drafts = Drafts::open(dir.path());
        let state = WorkspaceState::open(dir.path());
        for (target, _, sql, config) in targets {
            let server = target.server();
            let entries = drafts.get(&server, &target.database);
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].sql, sql);
            assert_eq!(
                state.tabs(&server, &target.database).unwrap().tabs,
                [SavedTab::Query { number: 1 }]
            );

            let connection = connect(config);
            cx.update(|cx| {
                open_workspace(target.clone(), connection, cx).unwrap();
                let handle = cx
                    .windows()
                    .into_iter()
                    .filter_map(|window| window.downcast::<Workspace>())
                    .find(|handle| handle.read(cx).is_ok_and(|view| view.target == target))
                    .unwrap();
                let query = handle.read(cx).unwrap().queries[&1].0.read(cx);
                assert_eq!(query.text(cx), sql);
                assert!(
                    query.summary(cx).is_empty(),
                    "a restored draft must not run"
                );
                handle
                    .update(cx, |view, window, cx| view.disconnect(window, cx))
                    .unwrap();
            });
        }
    }

    #[gpui::test]
    fn the_footer_schema_pop_up_limits_the_tree_and_is_kept_per_database(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let state = Rc::new(RefCell::new(WorkspaceState::open(dir.path())));
        let (view, cx) = cx.add_window_view(|window, cx| {
            let stores = WorkspaceStores {
                state: state.clone(),
                drafts: Rc::new(RefCell::new(Drafts::open(dir.path()))),
                saved: cx.new(|_| SavedQueries::open(dir.path())),
                log: cx.new(|_| QueryLog::open(dir.path())),
            };
            let target = Target {
                engine: crate::db::Engine::Postgres,
                host: "localhost".into(),
                port: 5432,
                database: "test".into(),
                user: "test".into(),
                tls_mode: TlsMode::Disable,
                environment: Environment::Local,
                name: None,
                color: None,
            };
            Workspace::new(stores, Connection::unconnected(), target, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.0), px(750.0)));
        // The unconnected pool's own schema read fails first.
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| {
                view.explorer.update(cx, |explorer, cx| {
                    explorer.set_test_schemas(vec!["public".into(), "sales".into()], cx)
                })
            })
        });
        cx.run_until_parked();

        let only = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| view.read(cx).explorer.read(cx).only().map(str::to_string))
        };
        assert_eq!(only(cx), None);
        assert!(cx.debug_bounds("schema-choice sales").is_none());

        let picker = cx.debug_bounds("schema-picker").unwrap();
        cx.simulate_click(picker.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(
            cx.update(|_, cx| view.read(cx).schema_menu),
            "the click opened the list"
        );
        let sales = cx.debug_bounds("schema-choice sales").unwrap();
        // The list opens upward, above the footer.
        assert!(sales.bottom() <= picker.top());
        cx.simulate_click(sales.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(only(cx), Some("sales".into()));
        assert!(
            !cx.update(|_, cx| view.read(cx).schema_menu),
            "the list closed"
        );
        assert_eq!(
            state.borrow().schema("test@localhost:5432", "test"),
            Some("sales")
        );

        // Clicking away closes the list and changes nothing.
        cx.simulate_click(picker.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("schema-choice All Schemas").is_some());
        cx.simulate_click(
            gpui::point(px(700.0), px(300.0)),
            gpui::Modifiers::default(),
        );
        cx.run_until_parked();
        assert!(!cx.update(|_, cx| view.read(cx).schema_menu));
        assert_eq!(only(cx), Some("sales".into()));

        // All Schemas lists every schema again and forgets the choice.
        cx.simulate_click(picker.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        let all = cx.debug_bounds("schema-choice All Schemas").unwrap();
        cx.simulate_click(all.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(only(cx), None);
        assert_eq!(state.borrow().schema("test@localhost:5432", "test"), None);
    }
}

#[cfg(test)]
mod panel_sizing_tests {
    use super::*;

    #[test]
    fn the_connection_picker_lists_profiles_by_environment_with_their_colour() {
        let dir = tempfile::tempdir().unwrap();
        let mut profiles = Profiles::open(dir.path());
        let draft = |name: &str, environment: Environment, database: &str| crate::profiles::Draft {
            name: name.into(),
            environment,
            host: "localhost".into(),
            port: 5432,
            database: database.into(),
            user: "me".into(),
            tls_mode: crate::db::TlsMode::Disable,
            save_password: false,
            options: Default::default(),
        };
        let prod = profiles.add(draft("Billing prod", Environment::Production, "billing"));
        let local = profiles.add(draft("Scratch", Environment::Local, "scratch"));
        // The same database under another environment isn't this window.
        let staging = profiles.add(draft("Billing staging", Environment::Staging, "billing"));
        let here = Target {
            engine: crate::db::Engine::Postgres,
            user: "me".into(),
            host: "localhost".into(),
            port: 5432,
            database: "billing".into(),
            tls_mode: crate::db::TlsMode::Disable,
            environment: Environment::Production,
            name: None,
            color: None,
        };

        let items = connection_items(&profiles, &here);
        let listed: Vec<(&str, &str, Option<Environment>, &Command)> = items
            .iter()
            .map(|item| {
                (
                    item.label.as_str(),
                    item.context.as_str(),
                    item.environment,
                    &item.command,
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                // Local first, production last, as on the Welcome window.
                (
                    "Scratch",
                    "scratch on localhost",
                    Some(Environment::Local),
                    &Command::OpenProfile(local)
                ),
                (
                    "Billing staging",
                    "billing on localhost",
                    Some(Environment::Staging),
                    &Command::OpenProfile(staging)
                ),
                (
                    "Billing prod",
                    "This window",
                    Some(Environment::Production),
                    &Command::OpenProfile(prod)
                ),
            ]
        );
        assert!(items.iter().all(|item| item.group == Group::Connections));
    }

    #[test]
    fn a_profile_points_at_its_database_and_reads_no_password_it_doesnt_keep() {
        let profile = crate::profiles::Profile {
            id: 3,
            name: "Billing".into(),
            environment: Environment::Staging,
            host: "db.test".into(),
            port: 5433,
            database: "billing".into(),
            user: "app".into(),
            tls_mode: crate::db::TlsMode::Disable,
            save_password: false,
            options: Default::default(),
        };
        let target = Target::of_profile(&profile);
        assert_eq!(target.server(), "app@db.test:5433");
        assert_eq!(target.name.as_deref(), Some("Billing"));
        let other_database = Target {
            engine: crate::db::Engine::Postgres,
            database: "analytics".into(),
            ..target.clone()
        };
        assert!(!target.same_database(&other_database));
        assert!(target.same_database(&Target {
            name: None,
            ..target.clone()
        }));

        // A store that fails proves the password isn't asked for.
        struct Broken;
        impl crate::secrets::Secrets for Broken {
            fn get(&self, _: &str) -> Result<Option<String>, String> {
                Err("locked".into())
            }
            fn set(&self, _: &str, _: &str) -> Result<(), String> {
                Err("locked".into())
            }
            fn delete(&self, _: &str) -> Result<(), String> {
                Err("locked".into())
            }
        }
        let config = profile_config(&profile, &Broken).unwrap();
        assert_eq!((config.port, config.password.as_str()), (5433, ""));
        let keeps = crate::profiles::Profile {
            save_password: true,
            options: Default::default(),
            ..profile
        };
        assert!(profile_config(&keeps, &Broken)
            .unwrap_err()
            .contains("Couldn't read the saved password"));
    }

    #[test]
    fn open_anything_adds_the_other_databases() {
        let items = vec![Item::action(Action::NewQuery)];
        let names = ["analytics".to_string(), "billing".to_string()];
        let listed = with_databases(items, &names, "billing");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[1].label, "analytics");
        assert_eq!(listed[1].command, Command::OpenDatabase("analytics".into()));
    }

    #[test]
    fn maximum_panel_widths_leave_reading_room_at_the_minimum_window_size() {
        let window = 960.0;
        let (sidebar, inspector) = fit_panels(window, Some(360.0), Some(420.0));
        assert_eq!((sidebar, inspector), (320.0, 200.0));
        assert_eq!(window - sidebar - inspector, MIN_CENTER_WIDTH);
    }

    #[test]
    fn a_hidden_panel_uses_no_space_and_a_wider_window_recovers_preferred_widths() {
        assert_eq!(fit_panels(960.0, Some(360.0), None), (360.0, 0.0));
        assert_eq!(fit_panels(960.0, None, Some(420.0)), (0.0, 420.0));
        assert_eq!(fit_panels(1220.0, Some(360.0), Some(420.0)), (360.0, 420.0));
    }

    #[test]
    fn saved_widths_outside_panel_limits_are_clamped() {
        assert_eq!(fit_panels(1400.0, Some(-1.0), Some(1000.0)), (200.0, 420.0));
        assert_eq!(fit_panels(1400.0, Some(1000.0), Some(-1.0)), (360.0, 200.0));
    }

    #[test]
    fn opposite_arrow_presses_restore_a_constrained_split() {
        let window = 960.0;
        let original = fit_panels(window, Some(360.0), Some(420.0));
        let (sidebar, inspector) = original;
        let panel = SidePanel::Sidebar;
        let left = panel.resize_width(sidebar, -16.0, inspector, window);
        let (sidebar, inspector) = panel.split(left, inspector);
        let (sidebar, inspector) = fit_panels(window, Some(sidebar), Some(inspector));
        assert_eq!(inspector, original.1);
        let right = panel.resize_width(sidebar, 16.0, inspector, window);
        assert_eq!(panel.split(right, inspector), original);
    }

    #[test]
    fn dragging_respects_each_edge_and_the_other_panels_width() {
        let resized = |panel: SidePanel, delta| panel.resize_width(250.0, delta, 240.0, 960.0);
        assert_eq!(resized(SidePanel::Sidebar, 16.0), 266.0);
        assert_eq!(resized(SidePanel::Inspector, 16.0), 234.0);
        assert_eq!(resized(SidePanel::Sidebar, 150.0), 280.0);
        assert_eq!(resized(SidePanel::Inspector, -150.0), 280.0);
        assert_eq!(resized(SidePanel::Sidebar, -150.0), 200.0);
        assert_eq!(resized(SidePanel::Inspector, 150.0), 200.0);
    }
}
