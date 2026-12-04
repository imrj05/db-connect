//! The schema tree shown in the sidebar.
//!
//! Holds a clone of the form's connection, so it can load metadata without
//! owning the connection's lifecycle: the form closes the pool, and this view
//! only mirrors what is reachable.

use std::collections::{HashMap, HashSet};

use gpui::{div, prelude::*, px, Context, ElementId, Entity, EventEmitter, Window};

use super::components::{EmptyState, ListRow};
use super::tabs::TableRef;
use super::ConnectionForm;
use crate::db::{self, Connection, Table, TableKind};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;

/// A table row was clicked: open it in a tab.
pub struct OpenTable(pub TableRef);

/// A value that arrives asynchronously.
enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

pub struct Explorer {
    form: Entity<ConnectionForm>,
    connection: Option<Connection>,
    schemas: Load<Vec<String>>,
    expanded: HashSet<String>,
    tables: HashMap<String, Load<Vec<Table>>>,
    /// Bumped whenever the connection attaches or detaches. A load started under
    /// an older generation belongs to a connection that is gone, so its result
    /// is dropped instead of overwriting the current tree.
    generation: u64,
    /// The table in front in the tab strip, highlighted in the tree.
    selected: Option<TableRef>,
}

impl EventEmitter<OpenTable> for Explorer {}

impl Explorer {
    pub fn new(form: Entity<ConnectionForm>, cx: &mut Context<Self>) -> Self {
        cx.observe(&form, |explorer, _, cx| explorer.refresh(cx))
            .detach();

        Self {
            form,
            connection: None,
            schemas: Load::Idle,
            expanded: HashSet::new(),
            tables: HashMap::new(),
            generation: 0,
            selected: None,
        }
    }

    /// Highlights the table that is in front, or none.
    pub fn set_selected(&mut self, table: Option<TableRef>, cx: &mut Context<Self>) {
        if self.selected != table {
            self.selected = table;
            cx.notify();
        }
    }

    /// Mirrors the form: attaches when it connects, clears when it disconnects.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let connection = self.form.read(cx).connection().cloned();

        match (connection, self.connection.is_some()) {
            (Some(connection), false) => {
                self.generation += 1;
                self.connection = Some(connection);
                self.load_schemas(cx);
            }
            (None, true) => {
                self.generation += 1;
                self.connection = None;
                self.schemas = Load::Idle;
                self.expanded.clear();
                self.tables.clear();
                cx.notify();
            }
            _ => {}
        }
    }

    fn load_schemas(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = self.connection.clone() else {
            return;
        };

        let generation = self.generation;
        self.schemas = Load::Loading;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = db::run(async move { connection.schemas().await }).await;

            let _ = this.update(cx, |explorer, cx| {
                if explorer.generation != generation {
                    return;
                }
                explorer.schemas = match result {
                    Ok(schemas) => Load::Ready(schemas),
                    Err(error) => Load::Failed(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle(&mut self, schema: &str, cx: &mut Context<Self>) {
        if self.expanded.remove(schema) {
            cx.notify();
            return;
        }

        self.expanded.insert(schema.to_string());
        if !matches!(self.tables.get(schema), Some(Load::Ready(_))) {
            self.load_tables(schema, cx);
        }
        cx.notify();
    }

    fn load_tables(&mut self, schema: &str, cx: &mut Context<Self>) {
        let Some(connection) = self.connection.clone() else {
            return;
        };

        let name = schema.to_string();
        let lookup = name.clone();
        let generation = self.generation;
        self.tables.insert(name.clone(), Load::Loading);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = db::run(async move { connection.tables(&name).await }).await;

            let _ = this.update(cx, move |explorer, cx| {
                if explorer.generation != generation {
                    return;
                }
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
        let chevron = if self.expanded.contains(schema) {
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

    fn tables(&self, schema: &str, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        // design.md §3: the tree indents 16px per level.
        let mut column = div().flex().flex_col().pl(px(16.0));

        match self.tables.get(schema) {
            Some(Load::Failed(message)) => {
                column = column.child(note(message, theme.sidebar_danger));
            }
            Some(Load::Ready(tables)) if tables.is_empty() => {
                column = column.child(note("No tables", theme.sidebar_text_muted));
            }
            Some(Load::Ready(tables)) => {
                for table in tables {
                    let target = TableRef::new(&table.schema, &table.name);
                    let selected = self.selected.as_ref() == Some(&target);
                    let mut row = ListRow::new(
                        ElementId::Name(format!("table-{}-{}", table.schema, table.name).into()),
                        table.name.clone(),
                    )
                    .icon(IconKind::TableCells.path(IconTone::Muted))
                    .on_sidebar()
                    .selected(selected)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OpenTable(target.clone()));
                    }));

                    if table.kind == TableKind::View {
                        row = row.detail("view");
                    }

                    column = column.child(row);
                }
            }
            _ => {
                column = column.child(note("Loading tables…", theme.sidebar_text_muted));
            }
        }

        column
    }
}

fn note(text: &str, color: gpui::Rgba) -> impl IntoElement {
    div()
        .px(px(8.0))
        .py(px(4.0))
        .text_size(px(12.0))
        .text_color(color)
        .child(text.to_string())
}

impl Render for Explorer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let mut column = div().flex().flex_col();

        match &self.schemas {
            Load::Idle => {
                column = column.child(
                    EmptyState::new("Not connected")
                        .description("Connect to browse schemas.")
                        .on_sidebar(),
                );
            }
            Load::Loading => {
                column = column.child(note("Loading schemas…", theme.sidebar_text_muted));
            }
            Load::Failed(message) => {
                column = column.child(note(message, theme.sidebar_danger));
            }
            Load::Ready(schemas) if schemas.is_empty() => {
                column = column.child(EmptyState::new("No schemas").on_sidebar());
            }
            Load::Ready(schemas) => {
                for schema in schemas {
                    column = column.child(self.schema_row(schema, cx));

                    if self.expanded.contains(schema) {
                        column = column.child(self.tables(schema, theme, cx));
                    }
                }
            }
        }

        column
    }
}
