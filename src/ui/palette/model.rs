//! What the command palette offers and how a query picks from it: plain data
//! and a fuzzy matcher, tested without a window.

use crate::icons::IconKind;
use crate::profiles::{Environment, Profile};
use crate::ui::tabs::TableRef;

/// Something the palette can do, carried out by the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewQuery,
    CloseTab,
    ToggleSidebar,
    ToggleInspector,
    ShowFilters,
    /// ⌥⌘F: the Columns checklist of the table in front.
    ChooseColumns,
    /// The selected cell's whole value, in the cell viewer.
    ViewCell,
    CopyRowsAsCsv,
    /// The selected cell, or that column of the selected rows, as a pending edit.
    SetNull,
    SetDefault,
    /// The export sheet.
    Export,
    GoBack,
    GoForward,
    RunCurrent,
    RunAll,
    /// Stops the front tab's running query or loading rows.
    CancelQuery,
    SaveQuery,
    /// ⌘I: lays out the front query tab's SQL.
    FormatSql,
    ShowItems,
    ShowQueries,
    ShowHistory,
    /// Production only: let this window write, or stop it writing.
    UnlockWrites,
    LockWrites,
    /// ⌘K: another database on this server.
    OpenDatabase,
    /// ⌘⇧K: another saved connection.
    OpenConnection,
    /// ⌘L: a column of the grid in front.
    JumpToColumn,
    /// The server's sessions, to see or kill.
    ProcessList,
    /// ⌘R: reads the tab in front again.
    Reload,
    /// Checks the server answers, then reads the tree and the tab again.
    Reconnect,
    Disconnect,
}

impl Action {
    /// The name shown, phrased as a command.
    pub fn label(self) -> &'static str {
        match self {
            Self::NewQuery => "New SQL Query",
            Self::CloseTab => "Close Tab",
            Self::ToggleSidebar => "Toggle Sidebar",
            Self::ToggleInspector => "Toggle Inspector",
            Self::ShowFilters => "Filter Rows",
            Self::ChooseColumns => "Show or Hide Columns…",
            Self::ViewCell => "Show Cell Value",
            Self::CopyRowsAsCsv => "Copy Rows as CSV",
            Self::SetNull => "Set Cell to NULL",
            Self::SetDefault => "Set Cell to Default",
            Self::Export => "Export…",
            Self::GoBack => "Go Back",
            Self::GoForward => "Go Forward",
            Self::RunCurrent => "Run Current Statement",
            Self::RunAll => "Run All Statements",
            Self::CancelQuery => "Cancel Query",
            Self::SaveQuery => "Save Query",
            Self::FormatSql => "Beautify SQL",
            Self::ShowItems => "Show Items",
            Self::ShowQueries => "Show Saved Queries",
            Self::ShowHistory => "Show Query History",
            Self::UnlockWrites => "Unlock Writes in This Window",
            Self::LockWrites => "Lock Writes (Read-Only)",
            Self::OpenDatabase => "Open Database…",
            Self::OpenConnection => "Open Connection…",
            Self::JumpToColumn => "Jump to Column…",
            Self::ProcessList => "Show Process List",
            Self::Reload => "Reload",
            Self::Reconnect => "Reconnect",
            Self::Disconnect => "Disconnect",
        }
    }

    /// The key that does the same, as a tooltip writes it; empty for none.
    pub fn shortcut(self) -> &'static str {
        let mac = cfg!(target_os = "macos");
        match self {
            Self::NewQuery => pick(mac, "⌘T", "Ctrl+T"),
            Self::CloseTab => pick(mac, "⌘W", "Ctrl+W"),
            Self::ToggleSidebar => pick(mac, "⌥⌘S", "Ctrl+Alt+S"),
            Self::ToggleInspector => pick(mac, "⌥⌘I", "Ctrl+Alt+I"),
            Self::ShowFilters => pick(mac, "⌘F", "Ctrl+F"),
            Self::ChooseColumns => pick(mac, "⌥⌘F", "Ctrl+Alt+F"),
            Self::ViewCell => pick(mac, "⌘Y", "Ctrl+Y"),
            Self::CopyRowsAsCsv => pick(mac, "⇧⌘C", "Ctrl+Shift+C"),
            Self::SetNull => pick(mac, "⌥⌫", "Alt+Backspace"),
            Self::SetDefault => pick(mac, "⌥⇧⌫", "Alt+Shift+Backspace"),
            Self::Export => pick(mac, "⇧⌘E", "Ctrl+Shift+E"),
            Self::GoBack => pick(mac, "⌘[", "Alt+Left"),
            Self::GoForward => pick(mac, "⌘]", "Alt+Right"),
            Self::RunCurrent => pick(mac, "⌘↵", "Ctrl+Enter"),
            Self::RunAll => pick(mac, "⇧⌘↵", "Ctrl+Shift+Enter"),
            Self::CancelQuery => pick(mac, "⌘.", "Ctrl+."),
            Self::SaveQuery => pick(mac, "⌘S", "Ctrl+S"),
            Self::FormatSql => pick(mac, "⌘I", "Ctrl+I"),
            Self::OpenDatabase => pick(mac, "⌘K", "Ctrl+K"),
            Self::OpenConnection => pick(mac, "⇧⌘K", "Ctrl+Shift+K"),
            Self::JumpToColumn => pick(mac, "⌘L", "Ctrl+L"),
            Self::Reload => pick(mac, "⌘R", "Ctrl+R"),
            Self::ShowItems
            | Self::ShowQueries
            | Self::ShowHistory
            | Self::UnlockWrites
            | Self::LockWrites
            | Self::ProcessList
            | Self::Reconnect
            | Self::Disconnect => "",
        }
    }
}

fn pick(mac: bool, mac_keys: &'static str, other: &'static str) -> &'static str {
    if mac {
        mac_keys
    } else {
        other
    }
}

/// What choosing a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    OpenTable(TableRef),
    OpenSaved(u64),
    Run(Action),
    /// ⌘K's choice: a database on the same server, by name.
    OpenDatabase(String),
    /// ⌘⇧K's choice: a saved connection, by profile id.
    OpenProfile(u64),
    /// ⌘L's choice: the front grid's column, by position.
    ShowColumn(usize),
}

/// design.md §9: results are grouped tables, then databases, then queries,
/// then actions. ⌘K's picker lists only databases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// Only in ⌘⇧K's picker: saved connections.
    Connections,
    /// Only in ⌘L's picker: the front grid's columns.
    Columns,
    Tables,
    /// The server's other databases, opened in a window of their own.
    Databases,
    Queries,
    Actions,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connections => "Connections",
            Self::Columns => "Columns",
            Self::Databases => "Databases",
            Self::Tables => "Tables",
            Self::Queries => "Saved Queries",
            Self::Actions => "Actions",
        }
    }

    /// How many of the group's matches are listed.
    fn limit(self) -> usize {
        match self {
            Self::Connections => 500,
            Self::Columns => 2_000,
            Self::Databases => 500,
            Self::Tables => 50,
            Self::Queries => 20,
            Self::Actions => 20,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub group: Group,
    pub label: String,
    /// The schema of a table, the first line of a saved query.
    pub context: String,
    pub shortcut: &'static str,
    pub icon: IconKind,
    /// A saved connection's environment: its row shows that colour.
    pub environment: Option<Environment>,
    pub command: Command,
}

impl Item {
    pub fn table(table: TableRef) -> Self {
        Self {
            group: Group::Tables,
            label: table.name.clone(),
            context: table.schema.clone(),
            shortcut: "",
            icon: IconKind::TableCells,
            environment: None,
            command: Command::OpenTable(table),
        }
    }

    pub fn saved(id: u64, name: &str, sql: &str) -> Self {
        let first_line = sql
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("");
        Self {
            group: Group::Queries,
            label: name.to_string(),
            context: first_line.to_string(),
            shortcut: "",
            icon: IconKind::CodeBracket,
            environment: None,
            command: Command::OpenSaved(id),
        }
    }

    /// A database on the server; `current` is the one this window shows.
    pub fn database(name: &str, current: bool) -> Self {
        Self {
            group: Group::Databases,
            label: name.to_string(),
            context: if current { "This window" } else { "" }.to_string(),
            shortcut: "",
            icon: IconKind::CircleStack,
            environment: None,
            command: Command::OpenDatabase(name.to_string()),
        }
    }

    /// A saved connection, `database on host` after its name; `current` is
    /// the one this window shows.
    pub fn profile(profile: &Profile, current: bool) -> Self {
        Self {
            group: Group::Connections,
            label: profile.name.clone(),
            context: if current {
                "This window".to_string()
            } else {
                format!("{} on {}", profile.database, profile.host)
            },
            shortcut: "",
            icon: IconKind::CircleStack,
            environment: Some(profile.environment),
            command: Command::OpenProfile(profile.id),
        }
    }

    /// Column `index` of the grid in front, with its type after the name.
    pub fn column(index: usize, name: &str, type_name: &str) -> Self {
        Self {
            group: Group::Columns,
            label: name.to_string(),
            context: type_name.to_string(),
            shortcut: "",
            icon: IconKind::ViewColumns,
            environment: None,
            command: Command::ShowColumn(index),
        }
    }

    pub fn action(action: Action) -> Self {
        Self {
            group: Group::Actions,
            label: action.label().to_string(),
            context: String::new(),
            shortcut: action.shortcut(),
            icon: IconKind::Bolt,
            environment: None,
            command: Command::Run(action),
        }
    }
}

/// A query matched against some text: how well, and which bytes matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    /// Byte offsets of the matched characters, for bolding them.
    pub positions: Vec<usize>,
}

/// Matches `query`'s characters, in order, anywhere in `text`, ignoring case
/// and spaces in the query. Matches at word starts, at the beginning, and in
/// runs score higher, so `so` prefers `sales.orders` over `costs`.
pub fn fuzzy_match(query: &str, text: &str) -> Option<Match> {
    let needle: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if needle.is_empty() {
        return Some(Match {
            score: 0,
            positions: Vec::new(),
        });
    }
    let haystack: Vec<(usize, char)> = text.char_indices().collect();
    let lower: Vec<char> = haystack
        .iter()
        .map(|(_, c)| c.to_lowercase().next().unwrap_or(*c))
        .collect();

    // Greedy from each place the first character occurs; keep the best.
    let mut best: Option<Match> = None;
    for start in (0..lower.len()).filter(|&index| lower[index] == needle[0]) {
        let Some(indices) = greedy(&lower, &needle, start) else {
            break; // No later start can match all of it either.
        };
        let score = score(&haystack, &indices);
        if best.as_ref().is_none_or(|best| score > best.score) {
            best = Some(Match {
                score,
                positions: indices.iter().map(|&index| haystack[index].0).collect(),
            });
        }
    }
    best
}

fn greedy(lower: &[char], needle: &[char], start: usize) -> Option<Vec<usize>> {
    let mut indices = Vec::with_capacity(needle.len());
    let mut from = start;
    for &wanted in needle {
        let found = (from..lower.len()).find(|&index| lower[index] == wanted)?;
        indices.push(found);
        from = found + 1;
    }
    Some(indices)
}

fn is_word_start(haystack: &[(usize, char)], index: usize) -> bool {
    if index == 0 {
        return true;
    }
    let previous = haystack[index - 1].1;
    let current = haystack[index].1;
    !previous.is_alphanumeric() || (previous.is_lowercase() && current.is_uppercase())
}

fn score(haystack: &[(usize, char)], indices: &[usize]) -> i32 {
    let mut score = 0;
    for (position, &index) in indices.iter().enumerate() {
        score += 1;
        if is_word_start(haystack, index) {
            score += 8;
        }
        if position > 0 {
            let gap = index - indices[position - 1] - 1;
            if gap == 0 {
                score += 5;
            } else {
                score -= gap.min(5) as i32;
            }
        }
    }
    if indices.first() == Some(&0) {
        score += 10;
    }
    // The whole name typed out: `orders` is exactly what was asked for.
    if indices.len() == haystack.len() {
        score += 25;
    }
    // Shorter texts win ties: `orders` before `order_summary`.
    score - (haystack.len() as i32 / 8)
}

/// A row in the results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// Into the items given to [`filter`].
    pub item: usize,
    /// Byte offsets into the item's label to bold.
    pub positions: Vec<usize>,
    pub score: i32,
}

/// The hit to highlight first: the best match anywhere, so Enter after
/// `run` runs the statement rather than opening a table that merely
/// contains r, u, n. Ties go to the earlier row; an empty query starts at the
/// top.
pub fn best(hits: &[Hit]) -> usize {
    hits.iter()
        .enumerate()
        .rev()
        .max_by_key(|(_, hit)| hit.score)
        .map_or(0, |(index, _)| index)
}

/// The items matching `query`, grouped (tables, queries, actions) and, within
/// a group, best match first. An empty query lists everything in its given
/// order. Each group is capped so a big database doesn't bury the actions.
pub fn filter(items: &[Item], query: &str) -> Vec<Hit> {
    let mut scored: Vec<(Group, i32, usize, Vec<usize>)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let on_label = fuzzy_match(query, &item.label);
            // A table also matches as `schema.name`, so `sales ord` finds
            // sales.orders; that match bolds nothing in the label.
            let on_qualified = (item.group == Group::Tables)
                .then(|| fuzzy_match(query, &format!("{}.{}", item.context, item.label)))
                .flatten()
                .map(|found| Match {
                    score: found.score - 2,
                    positions: Vec::new(),
                });
            let best = match (on_label, on_qualified) {
                (Some(a), Some(b)) => Some(if a.score >= b.score { a } else { b }),
                (a, b) => a.or(b),
            }?;
            Some((item.group, best.score, index, best.positions))
        })
        .collect();

    // Stable: equal scores keep the given order.
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));

    let mut hits = Vec::new();
    let mut taken = 0;
    let mut group = None;
    for (item_group, score, item, positions) in scored {
        if group != Some(item_group) {
            group = Some(item_group);
            taken = 0;
        }
        if taken < item_group.limit() {
            hits.push(Hit {
                item,
                positions,
                score,
            });
            taken += 1;
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_list_ranks_tables_databases_queries_and_commands() {
        let items = vec![
            Item::action(Action::OpenDatabase),
            Item::saved(
                7,
                "Orders by month",
                "select date_trunc('month', placed_at)",
            ),
            Item::database("orders_archive", false),
            Item::table(TableRef::new("public", "order_items")),
            Item::table(TableRef::new("public", "orders")),
            Item::action(Action::NewQuery),
        ];
        let hits = filter(&items, "ord");
        let listed: Vec<(Group, &str, &str)> = hits
            .iter()
            .map(|hit| {
                let item = &items[hit.item];
                (item.group, item.label.as_str(), item.shortcut)
            })
            .collect();
        let mac = cfg!(target_os = "macos");
        assert_eq!(
            listed,
            [
                // Grouped in this order, the closer name first in a group.
                (Group::Tables, "orders", ""),
                (Group::Tables, "order_items", ""),
                (Group::Databases, "orders_archive", ""),
                (Group::Queries, "Orders by month", ""),
            ]
        );
        // A command keeps its shortcut, shown at the row's end.
        let hits = filter(&items, "open db");
        assert_eq!(hits.len(), 1);
        let open = &items[hits[0].item];
        assert_eq!(
            (open.group, open.label.as_str(), open.shortcut),
            (
                Group::Actions,
                "Open Database…",
                if mac { "⌘K" } else { "Ctrl+K" }
            )
        );
        // Each kind has its own icon.
        let icons: Vec<IconKind> = [0, 1, 2, 4].iter().map(|&i| items[i].icon).collect();
        assert_eq!(
            icons,
            [
                IconKind::Bolt,
                IconKind::CodeBracket,
                IconKind::CircleStack,
                IconKind::TableCells
            ]
        );
        // Enter goes to the best match anywhere: the table named exactly.
        let exact = filter(&items, "orders");
        assert_eq!(items[exact[best(&exact)].item].label, "orders");
    }

    #[test]
    fn columns_filter_by_name_and_jump_by_position() {
        let items = vec![
            Item::column(0, "id", "int4"),
            Item::column(1, "customer_id", "int4"),
            Item::column(2, "placed_at", "timestamptz"),
        ];
        assert_eq!(items[2].context, "timestamptz");
        let hits = filter(&items, "cust");
        assert_eq!(hits.len(), 1);
        assert_eq!(items[hits[0].item].command, Command::ShowColumn(1));
        // An empty query lists them in grid order.
        let all: Vec<usize> = filter(&items, "").iter().map(|hit| hit.item).collect();
        assert_eq!(all, [0, 1, 2]);
    }

    #[test]
    fn databases_match_by_name_and_mark_this_window() {
        let items = vec![
            Item::database("analytics", false),
            Item::database("billing", true),
            Item::database("postgres", false),
        ];
        assert_eq!(items[1].context, "This window");
        assert_eq!(items[0].context, "");
        assert_eq!(
            items[1].command,
            Command::OpenDatabase("billing".to_string())
        );
        let hits = filter(&items, "bil");
        assert_eq!(hits.len(), 1);
        assert_eq!(items[hits[0].item].label, "billing");
        // An empty query lists them all, in the server's order.
        let all: Vec<usize> = filter(&items, "").iter().map(|hit| hit.item).collect();
        assert_eq!(all, [0, 1, 2]);
        assert_eq!(Action::OpenDatabase.label(), "Open Database…");
    }

    fn labels<'a>(items: &'a [Item], hits: &[Hit]) -> Vec<&'a str> {
        hits.iter()
            .map(|hit| items[hit.item].label.as_str())
            .collect()
    }

    fn items() -> Vec<Item> {
        vec![
            Item::action(Action::ToggleSidebar),
            Item::table(TableRef::new("sales", "order_summary")),
            Item::table(TableRef::new("sales", "orders")),
            Item::table(TableRef::new("hr", "employees")),
            Item::saved(1, "Recent orders", "select *\nfrom sales.orders"),
            Item::action(Action::NewQuery),
        ]
    }

    #[test]
    fn matches_characters_in_order_ignoring_case() {
        assert!(fuzzy_match("ORD", "orders").is_some());
        assert!(fuzzy_match("dro", "orders").is_none());
        assert_eq!(fuzzy_match("ord", "orders").unwrap().positions, [0, 1, 2]);
    }

    #[test]
    fn word_starts_beat_scattered_letters() {
        let starts = fuzzy_match("ts", "toggle sidebar").unwrap();
        let scattered = fuzzy_match("ts", "costs").unwrap();
        assert!(starts.score > scattered.score);
        assert_eq!(starts.positions, [0, 7]);
    }

    #[test]
    fn positions_are_byte_offsets() {
        let found = fuzzy_match("e", "café_e").unwrap();
        // "é" is two bytes, so the plain "e" after "_" sits at byte 6.
        assert_eq!(found.positions, [6]);
    }

    #[test]
    fn an_empty_query_lists_everything_grouped() {
        let items = items();
        assert_eq!(
            labels(&items, &filter(&items, "")),
            [
                "order_summary",
                "orders",
                "employees",
                "Recent orders",
                "Toggle Sidebar",
                "New SQL Query"
            ]
        );
    }

    #[test]
    fn the_closest_name_comes_first_within_its_group() {
        let items = items();
        let hits = filter(&items, "orders");
        assert_eq!(
            labels(&items, &hits),
            ["orders", "order_summary", "Recent orders"]
        );
    }

    #[test]
    fn tables_match_on_schema_and_name() {
        let items = items();
        assert_eq!(labels(&items, &filter(&items, "hr emp")), ["employees"]);
        // A match on `schema.name` bolds nothing in the label.
        assert!(filter(&items, "hr emp")[0].positions.is_empty());
    }

    #[test]
    fn actions_are_found_by_their_words() {
        let items = items();
        assert_eq!(labels(&items, &filter(&items, "new q")), ["New SQL Query"]);
        assert_eq!(
            labels(&items, &filter(&items, "tog side")),
            ["Toggle Sidebar"]
        );
    }

    #[test]
    fn the_best_match_is_highlighted_whatever_its_group() {
        let mut items = items();
        items.push(Item::table(TableRef::new("hr", "department_headcount")));
        items.push(Item::action(Action::RunCurrent));
        let hits = filter(&items, "run");
        // The table comes first (groups keep their order) but the action is
        // the one highlighted.
        assert_eq!(items[hits[0].item].label, "department_headcount");
        assert_eq!(items[hits[best(&hits)].item].label, "Run Current Statement");
        assert_eq!(best(&filter(&items, "")), 0);
    }

    #[test]
    fn each_group_is_capped() {
        let items: Vec<Item> = (0..80)
            .map(|index| Item::table(TableRef::new("s", format!("t{index}"))))
            .collect();
        assert_eq!(filter(&items, "").len(), Group::Tables.limit());
    }
}
