//! The index grid in a table tab's Index view.
//!
//! **+ Index** opens an editor under the grid (name, columns, unique, method,
//! condition); clicking an index selects it for **Drop Index…**. Either one
//! becomes a statement the workspace confirms first ([`AlterHeld`]), then
//! runs, and the indexes are read again. An index that backs a constraint (a
//! primary key, say) can't be dropped on its own, and the view says so.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, App, Context, Entity, EventEmitter, FontWeight, SharedString,
    Subscription, Task, Window,
};

use super::components::{Cancelled, Submitted};
use super::metadata_grid::{self, Cell, Column};
use super::structure::AlterHeld;
use super::tabs::TableRef;
use super::{Button, EmptyState, SearchField, TextField};
use crate::db::{
    self, create_index, drop_index, mysql_index, sqlite_index, Connection, Engine, IndexDraft,
    TableIndex,
};
use crate::theme::Theme;

/// The editor under the grid, for a new index.
struct IndexEditor {
    name: Entity<TextField>,
    columns: Entity<TextField>,
    method: Entity<TextField>,
    condition: Entity<TextField>,
    unique: bool,
    _subscriptions: Vec<Subscription>,
}

/// A change waiting for the person to confirm it.
struct Held {
    title: String,
    statements: Vec<String>,
}

const COLUMNS: [Column; 8] = [
    Column {
        label: "Index",
        width: 156.0,
    },
    Column {
        label: "Algorithm",
        width: 96.0,
    },
    Column {
        label: "Unique",
        width: 64.0,
    },
    Column {
        label: "Column",
        width: 132.0,
    },
    Column {
        label: "Condition",
        width: 140.0,
    },
    Column {
        label: "Include",
        width: 120.0,
    },
    Column {
        label: "Storage",
        width: 130.0,
    },
    Column {
        label: "Comment",
        width: 120.0,
    },
];

const MYSQL_COLUMNS: [Column; 5] = {
    let [name, algorithm, unique, column, _, _, _, comment] = COLUMNS;
    [name, algorithm, unique, column, comment]
};

pub(super) struct IndexView {
    table: TableRef,
    connection: Connection,
    search: Entity<SearchField>,
    result: Option<Result<Vec<TableIndex>, db::DbError>>,
    load: Option<Task<()>>,
    /// The index clicked, by name, for Drop Index….
    selected: Option<String>,
    editor: Option<IndexEditor>,
    held: Option<Held>,
    saving: Option<Task<()>>,
    error: Option<SharedString>,
    _search_observer: Subscription,
}

impl EventEmitter<AlterHeld> for IndexView {}

impl IndexView {
    pub(super) fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| SearchField::new("Search index", cx));
        let mut view = Self {
            table,
            connection,
            _search_observer: cx.observe(&search, |_, _, cx| cx.notify()),
            search,
            result: None,
            load: None,
            selected: None,
            editor: None,
            held: None,
            saving: None,
            error: None,
        };
        view.reload(cx);
        view
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        if self.load.is_some() {
            return;
        }
        let connection = self.connection.clone();
        let table = self.table.clone();
        if matches!(self.result, Some(Err(_))) {
            self.result = None;
        }
        self.load = Some(cx.spawn(async move |this, cx| {
            let result =
                db::run(async move { connection.table_indexes(&table.schema, &table.name).await })
                    .await;
            let _ = this.update(cx, |view, cx| {
                view.result = Some(result);
                view.load = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn indexes(&self) -> &[TableIndex] {
        match &self.result {
            Some(Ok(indexes)) => indexes,
            _ => &[],
        }
    }

    fn is_mysql(&self) -> bool {
        matches!(self.connection.engine(), Engine::MySql | Engine::MariaDb)
    }

    fn can_alter(&self) -> bool {
        self.connection.capabilities().alter_structure && self.saving.is_none()
    }

    /// Selects the index `name` for Drop Index….
    fn select(&mut self, name: String, cx: &mut Context<Self>) {
        self.selected = Some(name);
        self.error = None;
        cx.notify();
    }

    /// + Index: opens the editor for a new index.
    pub(super) fn add_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_alter() {
            return;
        }
        let field = |placeholder: &str, text: &str, cx: &mut Context<Self>| {
            let placeholder = SharedString::from(placeholder.to_owned());
            let text = text.to_owned();
            cx.new(|cx| TextField::new(placeholder, cx).with_text(text))
        };
        let name = field("From the columns", "", cx);
        let columns = field("customer_id, placed_at", "", cx);
        let method = field("btree", "btree", cx);
        let condition = field("None", "", cx);
        let mut _subscriptions = Vec::new();
        for field in [&name, &columns, &method, &condition] {
            _subscriptions.push(cx.observe(field, |_, _, cx| cx.notify()));
            _subscriptions.push(
                cx.subscribe_in(field, window, |view, _, _: &Submitted, _, cx| {
                    view.review_create(cx);
                }),
            );
            _subscriptions.push(
                cx.subscribe_in(field, window, |view, _, _: &Cancelled, _, cx| {
                    view.close_editor(cx);
                }),
            );
        }
        window.focus(&gpui::Focusable::focus_handle(columns.read(cx), cx));
        self.error = None;
        self.editor = Some(IndexEditor {
            name,
            columns,
            method,
            condition,
            unique: false,
            _subscriptions,
        });
        cx.notify();
    }

    pub(super) fn close_editor(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_none() {
            self.editor = None;
            self.error = None;
            cx.notify();
        }
    }

    /// The new index as the editor holds it.
    fn draft(&self, cx: &App) -> Option<IndexDraft> {
        let editor = self.editor.as_ref()?;
        let text = |field: &Entity<TextField>| field.read(cx).text().trim().to_string();
        let condition = text(&editor.condition);
        let method = text(&editor.method);
        Some(IndexDraft {
            name: text(&editor.name),
            columns: text(&editor.columns)
                .split(',')
                .map(|column| column.trim().to_string())
                .filter(|column| !column.is_empty())
                .collect(),
            unique: editor.unique,
            method: if method.is_empty() {
                "btree".into()
            } else {
                method
            },
            condition: (!condition.is_empty()).then_some(condition),
        })
    }

    /// Commit… in the editor: checks the new index and asks to create it.
    pub(super) fn review_create(&mut self, cx: &mut Context<Self>) {
        if !self.can_alter() {
            return;
        }
        let Some(draft) = self.draft(cx) else {
            return;
        };
        if draft.columns.is_empty() {
            self.error = Some("Enter one or more columns, separated by commas".into());
            cx.notify();
            return;
        }
        let schema = &self.table.schema;
        let table = &self.table.name;
        let statement = match self.connection.engine() {
            Engine::MySql | Engine::MariaDb => mysql_index::create_index(schema, table, &draft),
            Engine::Sqlite => sqlite_index::create_index(schema, table, &draft),
            _ => Ok(create_index(schema, table, &draft)),
        };
        let statement = match statement {
            Ok(statement) => statement,
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
                return;
            }
        };
        let name = draft.index_name(&self.table.name);
        self.hold(
            format!("Add index “{name}” to {}?", self.table.qualified()),
            vec![statement],
            cx,
        );
    }

    /// Drop Index…: asks to drop the selected index, or says why it can't.
    pub(super) fn review_drop(&mut self, cx: &mut Context<Self>) {
        if !self.can_alter() {
            return;
        }
        let Some(name) = self.selected.clone() else {
            return;
        };
        let Some(index) = self.indexes().iter().find(|index| index.name == name) else {
            return;
        };
        if let Some(constraint) = &index.constraint {
            self.error = Some(
                format!("{name} belongs to the constraint {constraint}; drop that instead").into(),
            );
            cx.notify();
            return;
        }
        let statement = match self.connection.engine() {
            Engine::MySql | Engine::MariaDb => {
                mysql_index::drop_index(&self.table.schema, &self.table.name, &name)
            }
            Engine::Sqlite => sqlite_index::drop_index(&self.table.schema, &name),
            _ => drop_index(&self.table.schema, &name),
        };
        self.hold(
            format!("Drop index “{name}” from {}?", self.table.qualified()),
            vec![statement],
            cx,
        );
    }

    fn hold(&mut self, title: String, statements: Vec<String>, cx: &mut Context<Self>) {
        self.error = None;
        self.held = Some(Held { title, statements });
        cx.emit(AlterHeld);
        cx.notify();
    }

    /// What the confirmation shows: its title and the statements.
    pub(super) fn held(&self) -> Option<(String, Vec<String>)> {
        let held = self.held.as_ref()?;
        Some((held.title.clone(), held.statements.clone()))
    }

    /// Runs the confirmed change; on success reads the indexes again.
    pub(super) fn alter(&mut self, cx: &mut Context<Self>) {
        let Some(held) = self.held.take() else {
            return;
        };
        if !self.can_alter() {
            return;
        }
        let connection = self.connection.clone();
        self.saving = Some(cx.spawn(async move |this, cx| {
            let result = db::run(async move { connection.run_ddl(&held.statements).await }).await;
            let _ = this.update(cx, |view, cx| {
                view.saving = None;
                match result {
                    Ok(()) => {
                        view.editor = None;
                        view.selected = None;
                        view.reload(cx);
                    }
                    Err(error) => {
                        let detail = match &error {
                            db::DbError::Failed(detail) => detail.clone(),
                            other => other.to_string(),
                        };
                        let message = if view.is_mysql() {
                            format!("Index change failed: {detail}")
                        } else {
                            format!("Nothing was changed: {detail}")
                        };
                        view.error = Some(message.into());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn editor_panel(&self, theme: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let editor = self.editor.as_ref()?;
        let saving = self.saving.is_some();
        let labelled = |text: &'static str, field: &Entity<TextField>, width: f32| {
            div()
                .w(px(width))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(text),
                )
                .child(field.clone())
        };
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_2()
                .p(px(8.0))
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.surface_muted)
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child("New index"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap_2()
                        .child(labelled("Columns", &editor.columns, 200.0))
                        .child(labelled("Name", &editor.name, 180.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child("Unique"),
                                )
                                .child(
                                    Button::new(
                                        "index-unique",
                                        if editor.unique { "Yes" } else { "No" },
                                    )
                                    .on_click(cx.listener(
                                        |view, _, _, cx| {
                                            if let Some(editor) = &mut view.editor {
                                                editor.unique = !editor.unique;
                                                cx.notify();
                                            }
                                        },
                                    )),
                                ),
                        )
                        .when(self.connection.engine() == Engine::Postgres, |row| {
                            row.child(labelled("Method", &editor.method, 90.0))
                                .child(labelled("Condition", &editor.condition, 180.0))
                        })
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(
                                    Button::new("index-cancel", "Cancel")
                                        .disabled(saving)
                                        .on_click(
                                            cx.listener(|view, _, _, cx| view.close_editor(cx)),
                                        ),
                                )
                                .child(
                                    Button::new(
                                        "index-commit",
                                        if saving { "Committing…" } else { "Commit…" },
                                    )
                                    .primary()
                                    .disabled(saving)
                                    .on_click(cx.listener(|view, _, _, cx| view.review_create(cx))),
                                ),
                        ),
                ),
        )
    }
}

impl Render for IndexView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = match &self.result {
            None => EmptyState::new("Loading indexes…"),
            Some(Err(error)) => {
                EmptyState::new("Couldn’t load Index").description(error.to_string())
            }
            Some(Ok(indexes)) => {
                let mut rows = rows(indexes, self.search.read(cx).text(cx));
                let columns: &'static [Column] = if self.is_mysql() {
                    // MySQL reports a comment, but no predicate, INCLUDE or storage parameters.
                    for row in &mut rows {
                        row.drain(4..7);
                    }
                    &MYSQL_COLUMNS
                } else {
                    &COLUMNS
                };
                let theme = Theme::default();
                let names: Vec<String> = rows
                    .iter()
                    .map(|row| row[0].clone().unwrap_or_default())
                    .collect();
                // Every line of the selected index is highlighted: the grid
                // takes one, so the first.
                let selected = self
                    .selected
                    .as_ref()
                    .and_then(|selected| names.iter().position(|name| name == selected));
                let view = cx.entity().downgrade();
                let on_row: metadata_grid::OnRow = Rc::new(move |row, _, cx| {
                    let Some(name) = names.get(row).cloned() else {
                        return;
                    };
                    let _ = view.update(cx, |view, cx| view.select(name, cx));
                });
                let busy = self.saving.is_some();
                let alter = self.connection.capabilities().alter_structure;
                let empty = if indexes.is_empty() {
                    "This table has no indexes"
                } else {
                    "No matching indexes"
                };
                return div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px(px(8.0))
                            .py(px(4.0))
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .text_size(px(12.0))
                                    .text_color(theme.danger)
                                    .children(self.error.clone().filter(|_| self.editor.is_none())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_2()
                                    .when(alter, |row| {
                                        row.child(
                                            Button::new("drop-index", "Drop Index…")
                                                .disabled(busy || self.selected.is_none())
                                                .on_click(cx.listener(|view, _, _, cx| {
                                                    view.review_drop(cx)
                                                })),
                                        )
                                        .child(
                                            Button::new("add-index", "+ Index")
                                                .disabled(busy)
                                                .on_click(cx.listener(|view, _, window, cx| {
                                                    view.add_index(window, cx)
                                                })),
                                        )
                                    })
                                    .child(div().w(px(192.0)).child(self.search.clone())),
                            ),
                    )
                    .child(metadata_grid::clickable_grid(
                        "index",
                        columns,
                        rows,
                        empty,
                        theme,
                        selected,
                        Some(on_row),
                    ))
                    .children(
                        self.error
                            .clone()
                            .filter(|_| self.editor.is_some())
                            .map(|error| {
                                div()
                                    .px(px(8.0))
                                    .pt(px(6.0))
                                    .text_size(px(12.0))
                                    .text_color(theme.danger)
                                    .child(error)
                            }),
                    )
                    .children(self.editor_panel(theme, cx))
                    .into_any_element();
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child(message)
            .when(self.result.is_some(), |body| {
                body.child(
                    Button::new("retry-index", "Retry")
                        .on_click(cx.listener(|view, _, _, cx| view.reload(cx))),
                )
            })
            .into_any_element()
    }
}

/// One line per index column, as the reference lists them; the index's own
/// properties sit on its first line. Indexes whose name doesn't match `query`
/// are left out.
fn rows(indexes: &[TableIndex], query: &str) -> Vec<Vec<Cell>> {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for index in indexes {
        if !query.is_empty() && !index.name.to_lowercase().contains(&query) {
            continue;
        }
        let extras = [
            index.condition.clone(),
            (!index.include.is_empty()).then(|| index.include.join(", ")),
            index.storage_parameters.clone(),
            index.comment.clone(),
        ];
        let mut columns: Vec<&str> = index.columns.iter().map(String::as_str).collect();
        if columns.is_empty() {
            columns.push("");
        }
        for (position, column) in columns.into_iter().enumerate() {
            let mut row = vec![
                Some(index.name.clone()),
                Some(index.algorithm.clone()),
                Some(if index.unique { "TRUE" } else { "FALSE" }.to_string()),
                (!column.is_empty()).then(|| column.to_string()),
            ];
            if position == 0 {
                row.extend(extras.iter().cloned());
            } else {
                row.extend([None, None, None, None]);
            }
            rows.push(row);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(name: &str, columns: &[&str]) -> TableIndex {
        TableIndex {
            name: name.into(),
            algorithm: "btree".into(),
            unique: name.ends_with("pkey"),
            columns: columns.iter().map(|column| column.to_string()).collect(),
            condition: None,
            include: Vec::new(),
            storage_parameters: None,
            comment: None,
            constraint: None,
        }
    }

    #[test]
    fn a_composite_index_lists_its_columns_on_separate_lines() {
        let rows = rows(
            &[
                index("orders_pkey", &["id"]),
                index("orders_tenant_idx", &["a", "b"]),
            ],
            "",
        );
        let shown: Vec<_> = rows
            .iter()
            .map(|row| (row[0].clone(), row[2].clone(), row[3].clone()))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    Some("orders_pkey".into()),
                    Some("TRUE".into()),
                    Some("id".into())
                ),
                (
                    Some("orders_tenant_idx".into()),
                    Some("FALSE".into()),
                    Some("a".into())
                ),
                (
                    Some("orders_tenant_idx".into()),
                    Some("FALSE".into()),
                    Some("b".into())
                ),
            ]
        );
    }

    #[test]
    fn a_partial_index_shows_its_condition_once() {
        let mut partial = index("orders_recent_idx", &["placed_at", "id"]);
        partial.condition = Some("(placed_at > now())".into());
        partial.include = vec!["total".into()];
        partial.storage_parameters = Some("fillfactor=70".into());
        let rows = rows(&[partial], "");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][4].as_deref(), Some("(placed_at > now())"));
        assert_eq!(rows[0][5].as_deref(), Some("total"));
        assert_eq!(rows[0][6].as_deref(), Some("fillfactor=70"));
        assert_eq!(rows[1][4..], [None, None, None, None]);
    }

    #[test]
    fn search_matches_index_names() {
        let indexes = [
            index("orders_pkey", &["id"]),
            index("orders_customer_idx", &["c"]),
        ];
        let names = |query| {
            rows(&indexes, query)
                .into_iter()
                .filter_map(|row| row[0].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(" CUSTOMER "), ["orders_customer_idx"]);
        assert_eq!(names("pkey"), ["orders_pkey"]);
        assert_eq!(names("missing"), Vec::<String>::new());
        assert_eq!(names(" ").len(), 2);
    }

    fn orders(cx: &mut gpui::TestAppContext) -> (Entity<IndexView>, &mut gpui::VisualTestContext) {
        cx.update(crate::ui::components::bind_text_field_keys);
        let (view, cx) = cx.add_window_view(|_, cx| {
            IndexView::new(
                TableRef::new("public", "orders"),
                Connection::unconnected(),
                cx,
            )
        });
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| {
                view.load = None;
                let mut key = index("orders_pkey", &["id"]);
                key.constraint = Some("orders_pkey".into());
                view.result = Some(Ok(vec![
                    key,
                    index("orders_customer_idx", &["customer_id"]),
                ]));
                cx.notify();
            });
        });
        (view, cx)
    }

    fn held_count(
        view: &Entity<IndexView>,
        cx: &mut gpui::VisualTestContext,
    ) -> Rc<std::cell::Cell<usize>> {
        let count = Rc::new(std::cell::Cell::new(0));
        let seen = count.clone();
        cx.update(|_, cx| {
            cx.subscribe(view, move |_, _: &AlterHeld, _| seen.set(seen.get() + 1))
                .detach()
        });
        count
    }

    #[gpui::test]
    fn mysql_previews_a_table_qualified_index_drop(cx: &mut gpui::TestAppContext) {
        let (view, cx) = orders(cx);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.connection = Connection::unconnected_mysql();
                view.select("orders_customer_idx".into(), cx);
                view.review_drop(cx);
                assert_eq!(
                    view.held().unwrap().1,
                    ["drop index `orders_customer_idx` on `public`.`orders`"]
                );
                assert!(view.saving.is_none());
            })
        });
    }

    #[gpui::test]
    fn dropping_asks_unless_the_index_backs_a_constraint(cx: &mut gpui::TestAppContext) {
        let (view, cx) = orders(cx);
        let held = held_count(&view, cx);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.select("orders_pkey".into(), cx);
                view.review_drop(cx);
            })
        });
        assert_eq!(held.get(), 0);
        assert_eq!(
            cx.update(|_, cx| view.read(cx).error.as_ref().map(|error| error.to_string())),
            Some("orders_pkey belongs to the constraint orders_pkey; drop that instead".into())
        );
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.select("orders_customer_idx".into(), cx);
                view.review_drop(cx);
            })
        });
        assert_eq!(held.get(), 1);
        assert_eq!(
            cx.update(|_, cx| view.read(cx).held()),
            Some((
                "Drop index “orders_customer_idx” from public.orders?".into(),
                vec!["drop index \"public\".\"orders_customer_idx\"".into()]
            ))
        );
    }

    #[gpui::test]
    fn plus_index_asks_to_create_it_on_the_typed_columns(cx: &mut gpui::TestAppContext) {
        let (view, cx) = orders(cx);
        let held = held_count(&view, cx);
        cx.update(|window, cx| view.update(cx, |view, cx| view.add_index(window, cx)));
        // The columns field has focus. Enter with none says what's missing.
        cx.simulate_keystrokes("enter");
        assert_eq!(held.get(), 0);
        cx.simulate_input("status, placed_at");
        cx.simulate_keystrokes("enter");
        assert_eq!(held.get(), 1);
        assert_eq!(
            cx.update(|_, cx| view.read(cx).held()),
            Some((
                "Add index “orders_status_placed_at_idx” to public.orders?".into(),
                vec![
                    "create index \"orders_status_placed_at_idx\" on \"public\".\"orders\" \
                     using \"btree\" (\"status\", \"placed_at\")"
                        .into()
                ]
            ))
        );
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(view.read(cx).editor.is_none()));
    }
}
