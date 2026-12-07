//! The schema tree shown in the sidebar.
//!
//! A schema lists its tables, views and materialized views (each with its own
//! icon), then a Functions group. A relation's chevron shows its columns with
//! their types, the primary key marked. A single click shows a relation in
//! the preview tab, a double-click keeps it in a tab of its own. Each level
//! is read the first time it is opened.
//!
//! With one schema chosen in the sidebar footer, only that schema's objects
//! are listed, one level up, without its row. A sidebar search lists only the
//! relations and functions whose names match, with their groups open.
//!
//! Uses the workspace's connection to load metadata; the workspace closes the pool.

use std::collections::{HashMap, HashSet};

use gpui::{div, prelude::*, px, Context, ElementId, EventEmitter, Task, Window};

use super::components::{EmptyState, ListRow};
use super::sidebar::matches;
use super::tabs::TableRef;
use crate::db::{self, Column, Connection, Function, Table, TableKind};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;

/// A table row was clicked: show it in the preview tab, or with a
/// double-click (`keep`) in a tab of its own.
pub struct OpenTable {
    pub table: TableRef,
    pub keep: bool,
}

/// A value that arrives asynchronously.
enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

pub struct Explorer {
    connection: Connection,
    schemas: Load<Vec<String>>,
    _schemas_load: Task<()>,
    expanded: HashSet<String>,
    tables: HashMap<String, Load<Vec<Table>>>,
    functions: HashMap<String, Load<Vec<Function>>>,
    /// Schemas whose Functions group is open.
    functions_open: HashSet<String>,
    /// Relations whose columns are shown, and the columns read.
    columns_open: HashSet<TableRef>,
    columns: HashMap<TableRef, Load<Vec<Column>>>,
    /// The table in front in the tab strip, highlighted in the tree.
    selected: Option<TableRef>,
    /// The schema chosen in the footer; `None` lists them all.
    only: Option<String>,
    /// The sidebar search; blank lists everything.
    query: String,
}

/// What the tree lists: every schema, or the one chosen (`Some`) when it
/// exists. A chosen schema that is gone (dropped, renamed) lists them all.
fn shown<'a>(schemas: &'a [String], only: Option<&str>) -> Result<&'a str, &'a [String]> {
    match only.and_then(|only| schemas.iter().find(|schema| *schema == only)) {
        Some(schema) => Ok(schema),
        None => Err(schemas),
    }
}

impl EventEmitter<OpenTable> for Explorer {}

impl Explorer {
    pub fn new(connection: Connection, cx: &mut Context<Self>) -> Self {
        let mut explorer = Self {
            connection,
            schemas: Load::Loading,
            _schemas_load: Task::ready(()),
            expanded: HashSet::new(),
            tables: HashMap::new(),
            functions: HashMap::new(),
            functions_open: HashSet::new(),
            columns_open: HashSet::new(),
            columns: HashMap::new(),
            selected: None,
            only: None,
            query: String::new(),
        };
        explorer.load_schemas(cx);
        explorer
    }

    fn load_schemas(&mut self, cx: &mut Context<Self>) {
        let pool = self.connection.clone();
        self._schemas_load = cx.spawn(async move |this, cx| {
            let result = db::run(async move { pool.schemas().await }).await;

            let _ = this.update(cx, |explorer, cx| {
                explorer.schemas = match result {
                    Ok(schemas) => Load::Ready(schemas),
                    Err(error) => Load::Failed(error.to_string()),
                };
                // A search typed while the schemas loaded reads them now.
                explorer.load_searched(cx);
                cx.notify();
            });
        });
    }

    /// Reads the tree again, keeping what is open: after a reconnect, or a
    /// change made elsewhere.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.schemas = Load::Loading;
        self.tables.clear();
        self.functions.clear();
        self.columns.clear();
        self.load_schemas(cx);
        let open: Vec<String> = self
            .expanded
            .iter()
            .cloned()
            .chain(self.only.clone())
            .collect();
        for schema in open {
            self.load_schema(&schema, cx);
        }
        for table in self.columns_open.clone() {
            self.load_columns(table, cx);
        }
        cx.notify();
    }

    /// The schemas read, once they are.
    pub fn schemas(&self) -> Option<&[String]> {
        match &self.schemas {
            Load::Ready(schemas) => Some(schemas),
            _ => None,
        }
    }

    /// Stands in for the schemas read from a server.
    #[cfg(test)]
    pub fn set_test_schemas(&mut self, schemas: Vec<String>, cx: &mut Context<Self>) {
        // Dropping the real read cancels it, so it can't land afterwards.
        self._schemas_load = Task::ready(());
        self.schemas = Load::Ready(schemas);
        cx.notify();
    }

    /// The schema the tree is limited to, if any.
    pub fn only(&self) -> Option<&str> {
        self.only.as_deref()
    }

    /// Lists only `schema`'s objects, or every schema for `None`. The chosen
    /// schema's tables and functions are read if they aren't yet.
    pub fn show_only(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        if let Some(schema) = &schema {
            self.load_schema(schema, cx);
        }
        self.only = schema;
        cx.notify();
    }

    /// Lists only the relations and functions whose names match `query`; a
    /// search reads every shown schema's tables and functions.
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.query == query {
            return;
        }
        self.query = query.to_string();
        self.load_searched(cx);
        cx.notify();
    }

    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn load_searched(&mut self, cx: &mut Context<Self>) {
        if !self.searching() {
            return;
        }
        let Load::Ready(schemas) = &self.schemas else {
            return;
        };
        let schemas: Vec<String> = match shown(schemas, self.only.as_deref()) {
            Ok(schema) => vec![schema.to_string()],
            Err(schemas) => schemas.to_vec(),
        };
        for schema in schemas {
            self.load_schema(&schema, cx);
        }
    }

    /// Whether a search finds anything in `schema`: `None` until both its
    /// tables and functions are read (or failed, which shows).
    fn found_in(&self, schema: &str) -> Option<bool> {
        let tables = match self.tables.get(schema)? {
            Load::Ready(tables) => tables.iter().any(|table| self.finds(&table.name)),
            Load::Failed(_) => true,
            Load::Loading => return None,
        };
        let functions = match self.functions.get(schema)? {
            Load::Ready(functions) => functions.iter().any(|function| self.finds(&function.name)),
            Load::Failed(_) => true,
            Load::Loading => return None,
        };
        Some(tables || functions)
    }

    fn finds(&self, name: &str) -> bool {
        matches(&self.query, &[name])
    }

    fn load_schema(&mut self, schema: &str, cx: &mut Context<Self>) {
        if !matches!(
            self.tables.get(schema),
            Some(Load::Ready(_) | Load::Loading)
        ) {
            self.load_tables(schema, cx);
        }
        if !matches!(
            self.functions.get(schema),
            Some(Load::Ready(_) | Load::Loading)
        ) {
            self.load_functions(schema, cx);
        }
    }

    /// Highlights the table that is in front, or none.
    pub fn set_selected(&mut self, table: Option<TableRef>, cx: &mut Context<Self>) {
        if self.selected != table {
            self.selected = table;
            cx.notify();
        }
    }

    fn toggle(&mut self, schema: &str, cx: &mut Context<Self>) {
        if self.expanded.remove(schema) {
            cx.notify();
            return;
        }

        self.expanded.insert(schema.to_string());
        self.load_schema(schema, cx);
        cx.notify();
    }

    fn toggle_functions(&mut self, schema: &str, cx: &mut Context<Self>) {
        if !self.functions_open.remove(schema) {
            self.functions_open.insert(schema.to_string());
        }
        cx.notify();
    }

    /// Shows or hides `table`'s columns, reading them the first time.
    fn toggle_columns(&mut self, table: TableRef, cx: &mut Context<Self>) {
        if self.columns_open.remove(&table) {
            cx.notify();
            return;
        }
        self.columns_open.insert(table.clone());
        if !matches!(
            self.columns.get(&table),
            Some(Load::Ready(_) | Load::Loading)
        ) {
            self.load_columns(table, cx);
        }
        cx.notify();
    }

    fn load_columns(&mut self, table: TableRef, cx: &mut Context<Self>) {
        self.columns.insert(table.clone(), Load::Loading);
        let connection = self.connection.clone();
        cx.spawn(async move |this, cx| {
            let read = table.clone();
            let result =
                db::run(async move { connection.columns(&read.schema, &read.name).await }).await;
            let _ = this.update(cx, move |explorer, cx| {
                explorer.columns.insert(
                    table,
                    match result {
                        Ok(columns) => Load::Ready(columns),
                        Err(error) => Load::Failed(error.to_string()),
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn load_functions(&mut self, schema: &str, cx: &mut Context<Self>) {
        let connection = self.connection.clone();
        let name = schema.to_string();
        let lookup = name.clone();
        self.functions.insert(name.clone(), Load::Loading);
        cx.spawn(async move |this, cx| {
            let result = db::run(async move { connection.functions(&name).await }).await;
            let _ = this.update(cx, move |explorer, cx| {
                explorer.functions.insert(
                    lookup,
                    match result {
                        Ok(functions) => Load::Ready(functions),
                        Err(error) => Load::Failed(error.to_string()),
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn load_tables(&mut self, schema: &str, cx: &mut Context<Self>) {
        let connection = self.connection.clone();
        let name = schema.to_string();
        let lookup = name.clone();
        self.tables.insert(name.clone(), Load::Loading);

        cx.spawn(async move |this, cx| {
            let result = db::run(async move { connection.tables(&name).await }).await;

            let _ = this.update(cx, move |explorer, cx| {
                explorer.tables.insert(
                    lookup,
                    match result {
                        Ok(tables) => Load::Ready(tables),
                        Err(error) => Load::Failed(error.to_string()),
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn schema_row(&self, schema: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let name = schema.to_string();
        let chevron = if self.expanded.contains(schema) || self.searching() {
            IconKind::ChevronDown
        } else {
            IconKind::ChevronRight
        };

        ListRow::new(
            ElementId::Name(format!("schema-{schema}").into()),
            schema.to_string(),
        )
        .icon(chevron.path(IconTone::Muted))
        .on_sidebar()
        .on_click(cx.listener(move |explorer, _, _, cx| explorer.toggle(&name, cx)))
    }

    /// `schema`'s objects, indented under its row unless it is listed alone.
    fn tables(
        &self,
        schema: &str,
        indent: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // design.md §3: the tree indents 16px per level.
        let mut column = div()
            .flex()
            .flex_col()
            .pl(px(if indent { 16.0 } else { 0.0 }));

        match self.tables.get(schema) {
            Some(Load::Failed(message)) => {
                column = column.child(note(message, theme.sidebar_danger));
            }
            Some(Load::Ready(tables)) if tables.is_empty() => {
                column = column.child(note("No tables", theme.sidebar_text_muted));
            }
            Some(Load::Ready(tables)) => {
                for table in tables.iter().filter(|table| self.finds(&table.name)) {
                    let target = TableRef::new(&table.schema, &table.name);
                    let selected = self.selected.as_ref() == Some(&target);
                    let open = self.columns_open.contains(&target);
                    let (icon, detail) = match table.kind {
                        TableKind::BaseTable => (IconKind::TableCells, None),
                        TableKind::View => (IconKind::Eye, Some("view")),
                        TableKind::MaterializedView => {
                            (IconKind::Square3Stack3d, Some("materialized"))
                        }
                    };
                    let toggled = target.clone();
                    let opened = target.clone();
                    let explorer = cx.entity().downgrade();
                    let mut row = ListRow::new(
                        ElementId::Name(format!("table-{}-{}", table.schema, table.name).into()),
                        table.name.clone(),
                    )
                    .disclosure(open, move |_, cx| {
                        let _ = explorer.update(cx, |explorer, cx| {
                            explorer.toggle_columns(toggled.clone(), cx)
                        });
                    })
                    .icon(icon.path(IconTone::Muted))
                    .on_sidebar()
                    .selected(selected)
                    // The first click of a double-click previews; the second
                    // keeps the same tab.
                    .on_click(cx.listener(
                        move |_, event: &gpui::ClickEvent, _, cx| {
                            cx.emit(OpenTable {
                                table: opened.clone(),
                                keep: event.click_count() >= 2,
                            });
                        },
                    ));
                    if let Some(detail) = detail {
                        row = row.detail(detail);
                    }
                    column = column.child(row);
                    if open {
                        column = column.child(self.columns_of(&target, theme));
                    }
                }
            }
            _ => {
                column = column.child(note("Loading tables…", theme.sidebar_text_muted));
            }
        }

        column.children(self.functions_group(schema, theme, cx))
    }

    /// A relation's columns, each with its type; the primary key has a key.
    fn columns_of(&self, table: &TableRef, theme: Theme) -> impl IntoElement {
        let mut list = div().flex().flex_col().pl(px(24.0));
        match self.columns.get(table) {
            Some(Load::Ready(columns)) if columns.is_empty() => {
                list = list.child(note("No columns", theme.sidebar_text_muted));
            }
            Some(Load::Ready(columns)) => {
                for column in columns {
                    let mut row = ListRow::new(
                        ElementId::Name(
                            format!("column-{}-{}-{}", table.schema, table.name, column.name)
                                .into(),
                        ),
                        column.name.clone(),
                    )
                    .detail(short(&column.sql_type))
                    .on_sidebar();
                    if column.primary_key {
                        row = row.icon(IconKind::Key.path(IconTone::Muted));
                        list = list.child(row);
                    } else {
                        // Names line up with the key column's, after its icon.
                        list = list.child(div().pl(px(24.0)).child(row));
                    }
                }
            }
            Some(Load::Failed(message)) => {
                list = list.child(note(message, theme.sidebar_danger));
            }
            _ => list = list.child(note("Loading columns…", theme.sidebar_text_muted)),
        }
        list
    }

    /// The schema's Functions group: a closed row with a count, and the
    /// functions with their arguments when open. Left out when there are none.
    fn functions_group(
        &self,
        schema: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let Some(Load::Ready(functions)) = self.functions.get(schema) else {
            return match self.functions.get(schema) {
                Some(Load::Failed(message)) => {
                    Some(div().child(note(message, theme.sidebar_danger)))
                }
                _ => None,
            };
        };
        let functions: Vec<Function> = functions
            .iter()
            .filter(|function| self.finds(&function.name))
            .cloned()
            .collect();
        if functions.is_empty() {
            return None;
        }
        let functions = &functions[..];
        let open = self.functions_open.contains(schema) || self.searching();
        let toggled = schema.to_string();
        let explorer = cx.entity().downgrade();
        let header = ListRow::new(
            ElementId::Name(format!("functions-{schema}").into()),
            "Functions",
        )
        .disclosure(open, move |_, cx| {
            let _ = explorer.update(cx, |explorer, cx| explorer.toggle_functions(&toggled, cx));
        })
        .detail(functions.len().to_string())
        .on_sidebar()
        .on_click({
            let toggled = schema.to_string();
            cx.listener(move |explorer, _, _, cx| explorer.toggle_functions(&toggled, cx))
        });
        let mut group = div().flex().flex_col().child(header);
        if open {
            let mut list = div().flex().flex_col().pl(px(24.0));
            for function in functions {
                let mut row = ListRow::new(
                    ElementId::Name(
                        format!(
                            "function-{}-{}({})",
                            function.schema, function.name, function.arguments
                        )
                        .into(),
                    ),
                    function.name.clone(),
                )
                .icon(IconKind::Variable.path(IconTone::Muted))
                .on_sidebar();
                // The sidebar is narrow: arguments show only to tell
                // overloads of one name apart.
                if overloaded(functions, &function.name) {
                    row = row.detail(cut(&format!("({})", function.arguments), ARGUMENT_CHARS));
                }
                list = list.child(row);
            }
            group = group.child(list);
        }
        Some(group)
    }
}

/// The longest detail a tree row shows: it never shrinks, so a long one
/// would squeeze the name out.
const DETAIL_CHARS: usize = 24;

/// A function's arguments get less: its name is what tells functions apart.
const ARGUMENT_CHARS: usize = 12;

/// Whether more than one of `functions` is called `name`.
fn overloaded(functions: &[Function], name: &str) -> bool {
    functions
        .iter()
        .filter(|function| function.name == name)
        .nth(1)
        .is_some()
}

/// `text`, cut to [`DETAIL_CHARS`] with an ellipsis.
fn short(text: &str) -> String {
    cut(text, DETAIL_CHARS)
}

/// `text`, cut to `limit` characters with an ellipsis.
fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit - 1).collect();
    format!("{}…", kept.trim_end())
}

fn note(text: &str, color: gpui::Rgba) -> impl IntoElement {
    div()
        .px(px(8.0))
        .py(px(4.0))
        .text_size(px(12.0))
        .text_color(color)
        .child(text.to_string())
}

fn no_matches(theme: Theme) -> impl IntoElement {
    note("No matching tables or functions", theme.sidebar_text_muted)
}

impl Render for Explorer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let mut column = div().flex().flex_col();

        match &self.schemas {
            Load::Loading => {
                column = column.child(note("Loading schemas…", theme.sidebar_text_muted));
            }
            Load::Failed(message) => {
                column = column.child(note(message, theme.sidebar_danger));
            }
            Load::Ready(schemas) if schemas.is_empty() => {
                column = column.child(EmptyState::new("No schemas").on_sidebar());
            }
            Load::Ready(schemas) => match shown(schemas, self.only.as_deref()) {
                Ok(schema) if self.searching() && self.found_in(schema) == Some(false) => {
                    column = column.child(no_matches(theme));
                }
                Ok(schema) => {
                    column = column.child(self.tables(schema, false, theme, cx));
                }
                Err(schemas) if self.searching() => {
                    // Schemas still being read show, so the list doesn't jump
                    // as results arrive one schema at a time.
                    let found: Vec<&String> = schemas
                        .iter()
                        .filter(|schema| self.found_in(schema) != Some(false))
                        .collect();
                    if found.is_empty() {
                        column = column.child(no_matches(theme));
                    }
                    for schema in found {
                        column = column.child(self.schema_row(schema, cx));
                        column = column.child(self.tables(schema, true, theme, cx));
                    }
                }
                Err(schemas) => {
                    for schema in schemas {
                        column = column.child(self.schema_row(schema, cx));

                        if self.expanded.contains(schema) {
                            column = column.child(self.tables(schema, true, theme, cx));
                        }
                    }
                }
            },
        }

        column
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_schema_is_listed_alone_and_a_missing_one_lists_them_all() {
        let schemas = vec!["public".to_string(), "sales".to_string()];
        assert_eq!(shown(&schemas, Some("sales")), Ok("sales"));
        assert_eq!(shown(&schemas, None), Err(&schemas[..]));
        assert_eq!(shown(&schemas, Some("gone")), Err(&schemas[..]));
    }

    #[test]
    fn long_details_are_cut_with_an_ellipsis() {
        assert_eq!(short("integer"), "integer");
        assert_eq!(short(&"x".repeat(DETAIL_CHARS)), "x".repeat(DETAIL_CHARS));
        let cut = short("(customer integer, since timestamp with time zone)");
        assert_eq!(cut, "(customer integer, sinc…");
        assert_eq!(cut.chars().count(), DETAIL_CHARS);
        assert_eq!(
            super::cut("(customer integer)", ARGUMENT_CHARS),
            "(customer i…"
        );
        assert_eq!(super::cut("()", ARGUMENT_CHARS), "()");
    }

    #[test]
    fn arguments_show_only_for_overloads() {
        let function = |name: &str, arguments: &str| Function {
            schema: "public".into(),
            name: name.into(),
            arguments: arguments.into(),
            result: Some("bigint".into()),
        };
        let functions = [
            function("order_count", "customer integer"),
            function("total", "integer"),
            function("total", "integer, date"),
        ];
        assert!(!overloaded(&functions, "order_count"));
        assert!(overloaded(&functions, "total"));
    }
}
