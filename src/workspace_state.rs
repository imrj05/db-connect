//! The workspace as it was left: window size and place, panel visibility and
//! widths, and each database's tabs.
//!
//! Restoring is meant to be safe: it never connects, runs, or writes
//! anything. Window bounds are used only if they still land on a display.
//! Tabs come back when you connect to the same server and database, and only
//! the tab in front reads its rows (see the workspace); a query tab's text
//! comes from the drafts.
//!
//! One `workspace.json` in the app's data folder, rewritten whole (beside the
//! old copy, then renamed over it) when something changes.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::storage::{data_dir, target_key, write_atomically};

const FILE_NAME: &str = "workspace.json";

/// How much of a saved window must still be on a display to put it back
/// there; less than this and it would be hard to grab, so it is centred.
const MIN_VISIBLE: f32 = 100.0;

/// A rectangle in screen points, free of GPUI types so placement is tested
/// without a window.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    fn overlap(&self, other: &Rect) -> (f32, f32) {
        let width = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let height = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        (width.max(0.0), height.max(0.0))
    }
}

/// How the window was shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    /// The windowed bounds, also kept while maximized or full screen.
    pub bounds: Rect,
    #[serde(default)]
    pub mode: WindowMode,
}

/// Where to put the window: the saved bounds when enough of them is on one of
/// `displays` (the one holding most of it), shrunk to fit that display and no smaller than `min`; `None`
/// when they're off every display (unplugged monitor), so the caller centres
/// a default window instead.
pub fn place_window(saved: &SavedWindow, displays: &[Rect], min: (f32, f32)) -> Option<Rect> {
    let bounds = saved.bounds;
    let display = displays
        .iter()
        .filter_map(|display| {
            let (width, height) = bounds.overlap(display);
            (width >= MIN_VISIBLE && height >= MIN_VISIBLE).then_some((display, width * height))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    let width = bounds.width.min(display.width).max(min.0);
    let height = bounds.height.min(display.height).max(min.1);
    // Pull it fully onto the display when it hangs off an edge.
    let x = bounds
        .x
        .min(display.x + display.width - width)
        .max(display.x);
    let y = bounds
        .y
        .min(display.y + display.height - height)
        .max(display.y);
    Some(Rect {
        x,
        y,
        width,
        height,
    })
}

/// A tab as saved. Query tabs are saved by number; their text is a draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedTab {
    Table { schema: String, name: String },
    Query { number: usize },
}

/// One database's tabs, in strip order, and the one in front.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTabs {
    pub tabs: Vec<SavedTab>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<SavedTab>,
}

/// How many tables per database keep their column widths; the least
/// recently resized are forgotten first.
pub const COLUMN_WIDTH_TABLES: usize = 200;

/// One table's resized columns, by column name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableWidths {
    pub schema: String,
    pub table: String,
    pub widths: BTreeMap<String, f32>,
}

/// One table's columns left out of the grid, by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableHidden {
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
}

fn yes() -> bool {
    true
}

// design.md §3. Older workspace files do not contain widths.
fn default_sidebar_width() -> f32 {
    240.0
}

fn default_inspector_width() -> f32 {
    250.0
}

/// Everything saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    #[serde(default = "yes")]
    pub sidebar_open: bool,
    #[serde(default)]
    pub inspector_open: bool,
    /// Preferred widths in points, even when hidden or constrained by the window.
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_inspector_width")]
    pub inspector_width: f32,
    /// `items`, `queries`, or `history`.
    #[serde(default)]
    pub sidebar_tab: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<SavedWindow>,
    /// By `user@host:port/database`.
    #[serde(default)]
    pub tabs: BTreeMap<String, SavedTabs>,
    /// Resized table columns, by `user@host:port/database`; least recently
    /// resized first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub column_widths: BTreeMap<String, Vec<TableWidths>>,
    /// The schema the sidebar tree is limited to, by
    /// `user@host:port/database`; absent lists every schema.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub schemas: BTreeMap<String, String>,
    /// Columns hidden from tables' grids, by `user@host:port/database`;
    /// least recently changed first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hidden_columns: BTreeMap<String, Vec<TableHidden>>,
    /// The query editor's row limit: 0 for none; absent is the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_row_limit: Option<usize>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            sidebar_open: true,
            inspector_open: false,
            sidebar_width: default_sidebar_width(),
            inspector_width: default_inspector_width(),
            sidebar_tab: String::new(),
            window: None,
            tabs: BTreeMap::new(),
            column_widths: BTreeMap::new(),
            schemas: BTreeMap::new(),
            hidden_columns: BTreeMap::new(),
            query_row_limit: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct WorkspaceState {
    layout: Layout,
    /// `None` keeps it in memory only (no data folder).
    path: Option<PathBuf>,
}

impl WorkspaceState {
    /// Reads the state in `dir`. A missing or unreadable file is a fresh start.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        let layout = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            layout,
            path: Some(path),
        }
    }

    pub fn open_default() -> Self {
        data_dir().map_or_else(Self::default, |dir| Self::open(&dir))
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// `server` / `database`'s tabs, if any were saved.
    pub fn tabs(&self, server: &str, database: &str) -> Option<&SavedTabs> {
        self.layout.tabs.get(&target_key(server, database))
    }

    /// Changes the layout and writes it if anything changed.
    pub fn update(&mut self, change: impl FnOnce(&mut Layout)) {
        let mut layout = self.layout.clone();
        change(&mut layout);
        if layout != self.layout {
            self.layout = layout;
            self.save();
        }
    }

    /// Replaces `server` / `database`'s tabs; no tabs removes the entry.
    pub fn set_tabs(&mut self, server: &str, database: &str, tabs: SavedTabs) {
        let key = target_key(server, database);
        self.update(|layout| {
            if tabs.tabs.is_empty() {
                layout.tabs.remove(&key);
            } else {
                layout.tabs.insert(key, tabs);
            }
        });
    }

    /// The schema chosen in `server` / `database`'s sidebar footer.
    pub fn schema(&self, server: &str, database: &str) -> Option<&str> {
        self.layout
            .schemas
            .get(&target_key(server, database))
            .map(String::as_str)
    }

    /// Limits `server` / `database`'s tree to `schema`, or lists every schema
    /// for `None`.
    pub fn set_schema(&mut self, server: &str, database: &str, schema: Option<&str>) {
        let key = target_key(server, database);
        self.update(|layout| match schema {
            Some(schema) => {
                layout.schemas.insert(key, schema.to_string());
            }
            None => {
                layout.schemas.remove(&key);
            }
        });
    }

    /// The widths saved for `schema.table` on `server` / `database`.
    pub fn column_widths(
        &self,
        server: &str,
        database: &str,
        schema: &str,
        table: &str,
    ) -> Option<&BTreeMap<String, f32>> {
        self.layout
            .column_widths
            .get(&target_key(server, database))?
            .iter()
            .find(|entry| entry.schema == schema && entry.table == table)
            .map(|entry| &entry.widths)
    }

    /// Replaces `schema.table`'s widths and makes it the most recently resized.
    /// No widths removes the entry.
    pub fn set_column_widths(
        &mut self,
        server: &str,
        database: &str,
        schema: &str,
        table: &str,
        widths: BTreeMap<String, f32>,
    ) {
        let key = target_key(server, database);
        self.update(|layout| {
            let tables = layout.column_widths.entry(key.clone()).or_default();
            tables.retain(|entry| !(entry.schema == schema && entry.table == table));
            if !widths.is_empty() {
                tables.push(TableWidths {
                    schema: schema.to_string(),
                    table: table.to_string(),
                    widths,
                });
            }
            let excess = tables.len().saturating_sub(COLUMN_WIDTH_TABLES);
            tables.drain(..excess);
            if tables.is_empty() {
                layout.column_widths.remove(&key);
            }
        });
    }

    /// The columns hidden from `schema.table`'s grid on `server` / `database`.
    pub fn hidden_columns(
        &self,
        server: &str,
        database: &str,
        schema: &str,
        table: &str,
    ) -> &[String] {
        self.layout
            .hidden_columns
            .get(&target_key(server, database))
            .and_then(|tables| {
                tables
                    .iter()
                    .find(|entry| entry.schema == schema && entry.table == table)
            })
            .map_or(&[], |entry| &entry.columns)
    }

    /// Replaces the columns hidden from `schema.table`'s grid; none removes
    /// the entry. As for widths, the oldest tables are forgotten first.
    pub fn set_hidden_columns(
        &mut self,
        server: &str,
        database: &str,
        schema: &str,
        table: &str,
        columns: Vec<String>,
    ) {
        let key = target_key(server, database);
        self.update(|layout| {
            let tables = layout.hidden_columns.entry(key.clone()).or_default();
            tables.retain(|entry| !(entry.schema == schema && entry.table == table));
            if !columns.is_empty() {
                tables.push(TableHidden {
                    schema: schema.to_string(),
                    table: table.to_string(),
                    columns,
                });
            }
            let excess = tables.len().saturating_sub(COLUMN_WIDTH_TABLES);
            tables.drain(..excess);
            if tables.is_empty() {
                layout.hidden_columns.remove(&key);
            }
        });
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Ok(text) = serde_json::to_string_pretty(&self.layout) {
            let _ = write_atomically(path, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = "me@localhost:5432";
    const MIN: (f32, f32) = (960.0, 600.0);

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn window(bounds: Rect) -> SavedWindow {
        SavedWindow {
            bounds,
            mode: WindowMode::Windowed,
        }
    }

    const LAPTOP: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 1512.0,
        height: 982.0,
    };

    #[test]
    fn a_window_on_a_display_goes_back_where_it_was() {
        let saved = window(rect(100.0, 80.0, 1200.0, 750.0));
        assert_eq!(place_window(&saved, &[LAPTOP], MIN), Some(saved.bounds));
    }

    #[test]
    fn a_window_on_an_unplugged_display_is_centred_instead() {
        // It was on a monitor to the right that is gone now.
        let saved = window(rect(1800.0, 100.0, 1200.0, 750.0));
        assert_eq!(place_window(&saved, &[LAPTOP], MIN), None);
    }

    #[test]
    fn a_window_mostly_on_a_second_display_stays_there() {
        let external = rect(1512.0, 0.0, 2560.0, 1440.0);
        let saved = window(rect(1400.0, 100.0, 1200.0, 750.0));
        let placed = place_window(&saved, &[LAPTOP, external], MIN).unwrap();
        // Most of it is on the external display, so it goes fully onto that.
        assert_eq!(placed.x, external.x);
        assert_eq!(placed.width, 1200.0);
    }

    #[test]
    fn a_window_bigger_than_its_display_shrinks_to_fit() {
        let saved = window(rect(0.0, 0.0, 3000.0, 2000.0));
        let placed = place_window(&saved, &[LAPTOP], MIN).unwrap();
        assert_eq!(placed, LAPTOP);
    }

    #[test]
    fn a_window_hanging_off_an_edge_is_pulled_on() {
        let saved = window(rect(900.0, 600.0, 1200.0, 750.0));
        let placed = place_window(&saved, &[LAPTOP], MIN).unwrap();
        assert_eq!(placed.x + placed.width, LAPTOP.width);
        assert_eq!(placed.y + placed.height, LAPTOP.height);
    }

    #[test]
    fn tabs_and_panels_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = WorkspaceState::open(dir.path());
        let table = SavedTab::Table {
            schema: "sales".to_string(),
            name: "orders".to_string(),
        };
        state.set_tabs(
            SERVER,
            "app",
            SavedTabs {
                tabs: vec![table.clone(), SavedTab::Query { number: 2 }],
                active: Some(table.clone()),
            },
        );
        state.update(|layout| {
            layout.inspector_open = true;
            layout.sidebar_tab = "history".to_string();
        });

        let reopened = WorkspaceState::open(dir.path());
        let tabs = reopened.tabs(SERVER, "app").unwrap();
        assert_eq!(tabs.tabs.len(), 2);
        assert_eq!(tabs.active, Some(table));
        assert!(reopened.layout().inspector_open);
        assert!(reopened.layout().sidebar_open);
        assert_eq!(reopened.layout().sidebar_tab, "history");
        assert!(reopened.tabs(SERVER, "other").is_none());
    }

    #[test]
    fn column_widths_survive_reopening_per_database_and_table() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = WorkspaceState::open(dir.path());
        let widths = BTreeMap::from([("note".to_string(), 480.0), ("id".to_string(), 60.0)]);
        state.set_column_widths(SERVER, "app", "sales", "orders", widths.clone());

        let reopened = WorkspaceState::open(dir.path());
        assert_eq!(
            reopened.column_widths(SERVER, "app", "sales", "orders"),
            Some(&widths)
        );
        assert!(reopened
            .column_widths(SERVER, "app", "hr", "orders")
            .is_none());
        assert!(reopened
            .column_widths(SERVER, "other", "sales", "orders")
            .is_none());
        // Restoring tabs and panels doesn't touch them, nor they the layout.
        assert!(reopened.tabs(SERVER, "app").is_none());
    }

    #[test]
    fn hidden_columns_are_saved_per_table() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = WorkspaceState::open(dir.path());
        let hidden = vec!["note".to_string(), "created_at".to_string()];
        state.set_hidden_columns(SERVER, "app", "sales", "orders", hidden.clone());

        let mut reopened = WorkspaceState::open(dir.path());
        assert_eq!(
            reopened.hidden_columns(SERVER, "app", "sales", "orders"),
            hidden
        );
        assert!(reopened
            .hidden_columns(SERVER, "app", "hr", "orders")
            .is_empty());
        assert!(reopened
            .hidden_columns(SERVER, "app", "sales", "items")
            .is_empty());
        assert!(reopened
            .hidden_columns(SERVER, "other", "sales", "orders")
            .is_empty());

        // Show all forgets the table.
        reopened.set_hidden_columns(SERVER, "app", "sales", "orders", Vec::new());
        assert!(WorkspaceState::open(dir.path())
            .layout()
            .hidden_columns
            .is_empty());
    }

    #[test]
    fn the_chosen_schema_is_saved_per_connection_and_database() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = WorkspaceState::open(dir.path());
        state.set_schema(SERVER, "app", Some("sales"));
        state.set_schema(SERVER, "other", Some("hr"));

        let mut reopened = WorkspaceState::open(dir.path());
        assert_eq!(reopened.schema(SERVER, "app"), Some("sales"));
        assert_eq!(reopened.schema(SERVER, "other"), Some("hr"));
        assert_eq!(reopened.schema("me@db.example:5432", "app"), None);

        // All Schemas forgets the choice.
        reopened.set_schema(SERVER, "app", None);
        let again = WorkspaceState::open(dir.path());
        assert_eq!(again.schema(SERVER, "app"), None);
        assert_eq!(again.schema(SERVER, "other"), Some("hr"));
    }

    #[test]
    fn the_least_recently_resized_tables_are_forgotten_first() {
        let mut state = WorkspaceState::default();
        let widths = BTreeMap::from([("id".to_string(), 60.0)]);
        for index in 0..COLUMN_WIDTH_TABLES {
            state.set_column_widths(SERVER, "app", "s", &format!("t{index}"), widths.clone());
        }
        // Resizing t0 again makes it the most recent.
        state.set_column_widths(SERVER, "app", "s", "t0", widths.clone());
        state.set_column_widths(SERVER, "app", "s", "new", widths.clone());
        assert!(state.column_widths(SERVER, "app", "s", "t1").is_none());
        assert!(state.column_widths(SERVER, "app", "s", "t0").is_some());
        assert!(state.column_widths(SERVER, "app", "s", "new").is_some());

        state.set_column_widths(SERVER, "app", "s", "new", BTreeMap::new());
        assert!(state.column_widths(SERVER, "app", "s", "new").is_none());
    }

    #[test]
    fn no_tabs_removes_the_entry() {
        let mut state = WorkspaceState::default();
        state.set_tabs(
            SERVER,
            "app",
            SavedTabs {
                tabs: vec![SavedTab::Query { number: 1 }],
                active: None,
            },
        );
        state.set_tabs(SERVER, "app", SavedTabs::default());
        assert!(state.tabs(SERVER, "app").is_none());
    }

    #[test]
    fn an_unreadable_file_is_a_fresh_start() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "{broken").unwrap();
        let state = WorkspaceState::open(dir.path());
        assert_eq!(state.layout(), &Layout::default());
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let layout: Layout = serde_json::from_str("{}").unwrap();
        assert!(layout.sidebar_open);
        assert!(!layout.inspector_open);
        assert_eq!(layout.sidebar_width, 240.0);
        assert_eq!(layout.inspector_width, 250.0);
    }

    #[test]
    fn older_workspace_files_keep_their_layout_and_get_default_widths() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(FILE_NAME),
            r#"{
                "sidebar_open": false,
                "inspector_open": true,
                "sidebar_tab": "history",
                "window": {"bounds": {"x": 8, "y": 16, "width": 1200, "height": 750}},
                "tabs": {"me@localhost:5432/app": {"tabs": [{"kind": "query", "number": 2}]}}
            }"#,
        )
        .unwrap();

        let state = WorkspaceState::open(dir.path());
        let layout = state.layout();
        assert!(!layout.sidebar_open);
        assert!(layout.inspector_open);
        assert_eq!(layout.sidebar_tab, "history");
        assert_eq!(layout.window, Some(window(rect(8.0, 16.0, 1200.0, 750.0))));
        assert_eq!(
            state.tabs(SERVER, "app").unwrap().tabs,
            [SavedTab::Query { number: 2 }]
        );
        assert_eq!(layout.sidebar_width, 240.0);
        assert_eq!(layout.inspector_width, 250.0);
    }

    #[test]
    fn panel_widths_survive_hiding_and_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = WorkspaceState::open(dir.path());
        state.update(|layout| {
            layout.sidebar_width = 310.0;
            layout.inspector_width = 300.0;
            layout.inspector_open = true;
        });
        state.update(|layout| {
            layout.sidebar_open = false;
            layout.inspector_open = false;
        });

        let mut reopened = WorkspaceState::open(dir.path());
        assert!(!reopened.layout().sidebar_open);
        assert!(!reopened.layout().inspector_open);
        reopened.update(|layout| {
            layout.sidebar_open = true;
            layout.inspector_open = true;
        });
        assert_eq!(reopened.layout().sidebar_width, 310.0);
        assert_eq!(reopened.layout().inspector_width, 300.0);
    }
}
