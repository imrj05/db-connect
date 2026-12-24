//! The column grid in a table tab's Structure view.
//!
//! Clicking a column opens an editor under the grid (name, type, nullable,
//! default, comment), and **+ Column** opens it empty. **Commit…** turns the
//! edit into `ALTER TABLE` statements and asks the workspace to confirm them
//! ([`AlterHeld`]); confirming runs the reviewed SQL and reads the
//! columns again. Nothing changes on the server before that.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, Context, Entity, EventEmitter, FontWeight, SharedString, Subscription,
    Task, Window,
};

use super::components::{Cancelled, Submitted};
use super::metadata_grid::{self, Cell, Column};
use super::tabs::TableRef;
use super::{Button, EmptyState, SearchField, TextField};
use crate::db::{self, alter_column, ColumnDraft, Connection, StructureColumn};
use crate::theme::Theme;

/// The column edit is ready: the workspace asks before running it.
pub struct AlterHeld;

enum Change {
    Sql(Vec<String>),
    Sqlite(db::sqlite_alter::Plan),
}

/// The editor under the grid, for one column or a new one.
struct ColumnEditor {
    /// The column as read; `None` for a new column.
    original: Option<StructureColumn>,
    held: Option<(String, Change)>,
    planning: Option<Task<()>>,
    name: Entity<TextField>,
    type_name: Entity<TextField>,
    default: Entity<TextField>,
    comment: Entity<TextField>,
    nullable: bool,
    _subscriptions: Vec<Subscription>,
}

const COLUMNS: [Column; 7] = [
    Column {
        label: "Column",
        width: 126.0,
    },
    Column {
        label: "Type",
        width: 142.0,
    },
    Column {
        label: "Nullable",
        width: 68.0,
    },
    Column {
        label: "Check",
        width: 154.0,
    },
    Column {
        label: "Default",
        width: 148.0,
    },
    Column {
        label: "Foreign key",
        width: 144.0,
    },
    Column {
        label: "Comment",
        width: 148.0,
    },
];
const MONO: &str = "Menlo";

pub(super) struct StructureView {
    table: TableRef,
    connection: Connection,
    search: Entity<SearchField>,
    result: Option<Result<Vec<StructureColumn>, db::DbError>>,
    load: Option<Task<()>>,
    editor: Option<ColumnEditor>,
    /// The confirmed statements on their way to the server.
    saving: Option<Task<()>>,
    /// Why the editor can't commit, or why the server refused.
    error: Option<SharedString>,
    _search_observer: Subscription,
}

impl EventEmitter<AlterHeld> for StructureView {}

impl StructureView {
    pub(super) fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| SearchField::new("Search columns", cx));
        let mut view = Self {
            table,
            connection,
            _search_observer: cx.observe(&search, |_, _, cx| cx.notify()),
            search,
            result: None,
            load: None,
            editor: None,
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
                db::run(
                    async move { connection.table_structure(&table.schema, &table.name).await },
                )
                .await;
            let _ = this.update(cx, |view, cx| {
                view.result = Some(result);
                view.load = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Opens the editor on the column `name`, or empty for a new column.
    pub(super) fn edit_column(
        &mut self,
        name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving.is_some() || !self.connection.capabilities().alter_structure {
            return;
        }
        let original = match name {
            None => None,
            Some(name) => {
                let Some(Ok(columns)) = &self.result else {
                    return;
                };
                let Some(column) = columns.iter().find(|column| column.name == name) else {
                    return;
                };
                Some(column.clone())
            }
        };
        let draft = original
            .as_ref()
            .map(ColumnDraft::from)
            .unwrap_or(ColumnDraft {
                nullable: true,
                ..ColumnDraft::default()
            });
        let field = |placeholder: &str, text: String, cx: &mut Context<Self>| {
            cx.new(|cx| {
                TextField::new(SharedString::from(placeholder.to_owned()), cx).with_text(text)
            })
        };
        let name = field("Name", draft.name.clone(), cx);
        let type_name = field("Type, e.g. text", draft.type_name.clone(), cx);
        let default = field("No default", draft.default.clone().unwrap_or_default(), cx);
        let comment = field("No comment", draft.comment.clone().unwrap_or_default(), cx);
        let mut _subscriptions = Vec::new();
        for field in [&name, &type_name, &default, &comment] {
            _subscriptions.push(cx.observe(field, |_, _, cx| cx.notify()));
            _subscriptions.push(
                cx.subscribe_in(field, window, |view, _, _: &Submitted, _, cx| {
                    view.review(cx);
                }),
            );
            _subscriptions.push(
                cx.subscribe_in(field, window, |view, _, _: &Cancelled, _, cx| {
                    view.close_editor(cx);
                }),
            );
        }
        let focus = gpui::Focusable::focus_handle(name.read(cx), cx);
        window.focus(&focus);
        self.error = None;
        self.editor = Some(ColumnEditor {
            original,
            held: None,
            planning: None,
            name,
            type_name,
            default,
            comment,
            nullable: draft.nullable,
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

    /// The column as the editor holds it. An empty default or comment is none.
    fn draft(&self, cx: &gpui::App) -> Option<ColumnDraft> {
        let editor = self.editor.as_ref()?;
        let text = |field: &Entity<TextField>| field.read(cx).text().to_string();
        let optional = |field: &Entity<TextField>| {
            let text = text(field);
            (!text.trim().is_empty()).then_some(text)
        };
        Some(ColumnDraft {
            name: text(&editor.name),
            type_name: text(&editor.type_name),
            nullable: editor.nullable,
            default: optional(&editor.default),
            comment: optional(&editor.comment),
        })
    }

    /// The statements the editor's change runs; empty when nothing changed.
    fn statements(&self, cx: &gpui::App) -> Result<Vec<String>, String> {
        let (Some(editor), Some(draft)) = (&self.editor, self.draft(cx)) else {
            return Ok(Vec::new());
        };
        let before = editor.original.as_ref();
        if self.is_mysql() {
            return db::mysql_alter::alter_column(
                &self.table.schema,
                &self.table.name,
                before,
                &draft,
            );
        }
        Ok(alter_column(
            &self.table.schema,
            &self.table.name,
            before.map(ColumnDraft::from).as_ref(),
            &draft,
        ))
    }

    fn is_mysql(&self) -> bool {
        matches!(
            self.connection.engine(),
            db::Engine::MySql | db::Engine::MariaDb
        )
    }

    pub(super) fn held(&self) -> Option<(String, Vec<String>)> {
        let (title, change) = self.editor.as_ref()?.held.as_ref()?;
        let sql = match change {
            Change::Sql(sql) => sql.clone(),
            Change::Sqlite(plan) => plan.statements().to_vec(),
        };
        Some((title.clone(), sql))
    }

    fn plan_sqlite(&mut self, title: String, after: Option<ColumnDraft>, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let before = editor.original.as_ref().map(ColumnDraft::from);
        let table = self.table.name.clone();
        let connection = self.connection.clone();
        self.error = None;
        editor.held = None;
        // Closing or replacing this editor also drops its pending preview.
        editor.planning = Some(cx.spawn(async move |this, cx| {
            let expected = after.clone();
            let result = db::run(async move {
                connection
                    .sqlite_column_plan(&table, before.as_ref(), after.as_ref())
                    .await
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                let changed = expected.is_some() && view.draft(cx) != expected;
                let Some(editor) = &mut view.editor else {
                    return;
                };
                editor.planning = None;
                match result {
                    _ if changed => view.error = Some("Draft changed. Review again.".into()),
                    Err(error) => view.error = Some(alter_error(&error).into()),
                    Ok(plan) if plan.statements().is_empty() => {
                        view.error = Some("Nothing has changed".into());
                    }
                    Ok(plan) => {
                        editor.held = Some((title, Change::Sqlite(plan)));
                        cx.emit(AlterHeld);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn review_drop(&mut self, cx: &mut Context<Self>) {
        let sqlite = self.connection.engine() == db::Engine::Sqlite;
        if (!self.is_mysql() && !sqlite) || self.saving.is_some() {
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some(column) = &editor.original else {
            return;
        };
        let title = format!(
            "Drop column “{}” and its data from {}?",
            column.name,
            self.table.qualified()
        );
        if sqlite {
            self.plan_sqlite(title, None, cx);
            return;
        }
        let sql = db::mysql_alter::drop_column(&self.table.schema, &self.table.name, &column.name);
        editor.held = Some((title, Change::Sql(vec![sql])));
        self.error = None;
        cx.emit(AlterHeld);
        cx.notify();
    }

    /// The confirmation's title: what the statements do, and to which table.
    pub(super) fn alter_title(&self, cx: &gpui::App) -> Option<String> {
        let editor = self.editor.as_ref()?;
        let draft = self.draft(cx)?;
        Some(match &editor.original {
            None => format!("Add column “{}” to {}?", draft.name, self.table.qualified()),
            Some(original) => format!(
                "Change column “{}” of {}?",
                original.name,
                self.table.qualified()
            ),
        })
    }

    /// Commit…: checks the edit and asks the workspace to confirm it.
    pub(super) fn review(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft(cx) else {
            return;
        };
        if self.saving.is_some() || !self.connection.capabilities().alter_structure {
            return;
        }
        let statements = if draft.name.trim().is_empty() {
            Err("Enter a column name".into())
        } else if draft.type_name.trim().is_empty() {
            Err("Enter a type".into())
        } else if self.connection.engine() == db::Engine::Sqlite {
            let title = self.alter_title(cx).expect("the editor has a draft");
            self.plan_sqlite(title, Some(draft), cx);
            return;
        } else {
            self.statements(cx)
        };
        match statements {
            Err(problem) => self.error = Some(problem.into()),
            Ok(sql) if sql.is_empty() => self.error = Some("Nothing has changed".into()),
            Ok(sql) => {
                let title = self.alter_title(cx).expect("the editor has a draft");
                self.editor.as_mut().unwrap().held = Some((title, Change::Sql(sql)));
                self.error = None;
                cx.emit(AlterHeld);
            }
        }
        cx.notify();
    }

    /// Runs exactly the confirmed statements; on success closes
    /// the editor and reads the columns again, on failure keeps it open and
    /// says why.
    pub(super) fn alter(&mut self, cx: &mut Context<Self>) {
        let Some((_, change)) = self.editor.as_mut().and_then(|editor| editor.held.take()) else {
            return;
        };
        if self.saving.is_some() {
            return;
        }
        let connection = self.connection.clone();
        self.error = None;
        self.saving = Some(cx.spawn(async move |this, cx| {
            let result = db::run(async move {
                match change {
                    Change::Sql(statements) => connection.run_ddl(&statements).await,
                    Change::Sqlite(plan) => connection.apply_sqlite_plan(plan).await,
                }
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                view.saving = None;
                match result {
                    Ok(()) => {
                        view.editor = None;
                        view.reload(cx);
                    }
                    Err(error) => {
                        let detail = alter_error(&error);
                        let message = if view.is_mysql() {
                            format!("Could not confirm the change. Refresh Structure: {detail}")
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
        let label = |text: &'static str| {
            div()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(text)
        };
        let labelled = |text: &'static str, field: &Entity<TextField>, width: f32| {
            div()
                .w(px(width))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(label(text))
                .child(field.clone())
        };
        let title = match &editor.original {
            None => "New column".to_string(),
            Some(original) => format!("Edit column “{}”", original.name),
        };
        let sqlite = self.connection.engine() == db::Engine::Sqlite;
        let planning = editor.planning.is_some();
        let unchanged = if sqlite {
            self.draft(cx) == editor.original.as_ref().map(ColumnDraft::from)
        } else {
            self.statements(cx).is_ok_and(|sql| sql.is_empty())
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
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.0))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(title),
                        )
                        .children(
                            self.error
                                .clone()
                                .map(|error| div().text_color(theme.danger).child(error)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap_2()
                        .child(labelled("Name", &editor.name, 150.0))
                        .child(labelled("Type", &editor.type_name, 150.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(label("Nullable"))
                                .child(
                                    Button::new(
                                        "column-nullable",
                                        if editor.nullable { "Yes" } else { "No" },
                                    )
                                    .on_click(cx.listener(
                                        |view, _, _, cx| {
                                            if let Some(editor) = &mut view.editor {
                                                editor.nullable = !editor.nullable;
                                                cx.notify();
                                            }
                                        },
                                    )),
                                ),
                        )
                        .child(labelled("Default", &editor.default, 150.0))
                        .when(!sqlite, |row| {
                            row.child(labelled("Comment", &editor.comment, 180.0))
                        })
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(
                                    Button::new("column-cancel", "Cancel")
                                        .disabled(saving)
                                        .on_click(
                                            cx.listener(|view, _, _, cx| view.close_editor(cx)),
                                        ),
                                )
                                .when(
                                    (self.is_mysql() || sqlite) && editor.original.is_some(),
                                    |row| {
                                        row.child(
                                            Button::new("column-drop", "Drop column…")
                                                .danger()
                                                .disabled(saving || planning)
                                                .on_click(cx.listener(|view, _, _, cx| {
                                                    view.review_drop(cx)
                                                })),
                                        )
                                    },
                                )
                                .child(
                                    Button::new(
                                        "column-commit",
                                        if saving {
                                            "Committing…"
                                        } else if planning {
                                            "Checking…"
                                        } else {
                                            "Commit…"
                                        },
                                    )
                                    .primary()
                                    .disabled(saving || planning || unchanged)
                                    .on_click(cx.listener(|view, _, _, cx| view.review(cx))),
                                ),
                        ),
                ),
        )
    }

    fn grid(
        &self,
        columns: &[StructureColumn],
        query: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let chip = |name: &str| {
            div()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(theme.selection_muted)
                .text_color(theme.accent)
                .font_family(MONO)
                .whitespace_normal()
                .child(name.to_owned())
        };
        let keys = primary_key(columns);
        let empty = if columns.is_empty() {
            "No columns available"
        } else {
            "No matching columns"
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px(px(8.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .text_size(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .min_w(px(0.0))
                            .items_center()
                            .gap_2()
                            .text_color(theme.text_muted)
                            .when(keys.is_empty(), |keys| keys.child("No primary key"))
                            .when(!keys.is_empty(), |row| {
                                row.child("Primary key")
                                    .children(keys.into_iter().map(chip))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_2()
                            .when(self.connection.capabilities().alter_structure, |row| {
                                row.child(
                                    Button::new("add-column", "+ Column")
                                        .disabled(self.saving.is_some())
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            view.edit_column(None, window, cx)
                                        })),
                                )
                            })
                            .child(div().w(px(192.0)).child(self.search.clone())),
                    ),
            )
            .child({
                let names: Vec<String> = matching_columns(columns, query)
                    .map(|column| column.name.clone())
                    .collect();
                let selected = self
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.original.as_ref())
                    .and_then(|original| names.iter().position(|name| *name == original.name));
                let view = cx.entity().downgrade();
                let on_row: metadata_grid::OnRow = Rc::new(move |index, window, cx| {
                    let Some(name) = names.get(index).cloned() else {
                        return;
                    };
                    let _ = view.update(cx, |view, cx| view.edit_column(Some(&name), window, cx));
                });
                metadata_grid::clickable_grid(
                    "structure",
                    &COLUMNS,
                    rows(columns, query),
                    empty,
                    theme,
                    selected,
                    Some(on_row),
                )
            })
            .children(self.editor_panel(theme, cx))
    }
}

impl Render for StructureView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = match &self.result {
            None => EmptyState::new("Loading columns…"),
            Some(Err(error)) => {
                EmptyState::new("Couldn’t load Structure").description(error.to_string())
            }
            Some(Ok(columns)) => {
                let columns = columns.clone();
                let query = self.search.read(cx).text(cx).to_string();
                return self
                    .grid(&columns, &query, Theme::default(), cx)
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
                    Button::new("retry-structure", "Retry")
                        .on_click(cx.listener(|view, _, _, cx| view.reload(cx))),
                )
            })
            .into_any_element()
    }
}

/// A refusal from the server is its own message, not a connection failure.
fn alter_error(error: &db::DbError) -> String {
    match error {
        db::DbError::Failed(detail) => detail.clone(),
        other => other.to_string(),
    }
}

fn primary_key(columns: &[StructureColumn]) -> Vec<&str> {
    let mut keys = columns
        .iter()
        .filter_map(|column| Some((column.key_position?, column.name.as_str())))
        .collect::<Vec<_>>();
    keys.sort_unstable_by_key(|&(position, _)| position);
    keys.into_iter().map(|(_, name)| name).collect()
}

fn matching_columns<'a>(
    columns: &'a [StructureColumn],
    query: &str,
) -> impl Iterator<Item = &'a StructureColumn> {
    let query = query.trim().to_lowercase();
    columns
        .iter()
        .filter(move |column| query.is_empty() || column.name.to_lowercase().contains(&query))
}

fn rows(columns: &[StructureColumn], query: &str) -> Vec<Vec<Cell>> {
    matching_columns(columns, query)
        .map(|column| {
            let checks = column.checks.join("; ");
            let keys = column.foreign_keys.join("; ");
            vec![
                Some(column.name.clone()),
                Some(column.type_name.clone()),
                Some(if column.nullable { "Yes" } else { "No" }.to_string()),
                (!checks.is_empty()).then_some(checks),
                column.default.clone(),
                (!keys.is_empty()).then_some(keys),
                column.comment.clone(),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, key_position: Option<i32>) -> StructureColumn {
        StructureColumn {
            mysql_attributes: None,
            name: name.into(),
            type_name: "integer".into(),
            nullable: false,
            default: None,
            key_position,
            foreign_keys: Vec::new(),
            checks: Vec::new(),
            comment: None,
        }
    }

    #[test]
    fn search_matches_column_names_without_reordering_them() {
        let columns = [
            column("customer_id", None),
            column("total", None),
            column("OrderID", None),
        ];
        let names = matching_columns(&columns, " ID ")
            .map(|column| column.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["customer_id", "OrderID"]);
        assert_eq!(matching_columns(&columns, "missing").count(), 0);
        assert_eq!(matching_columns(&columns, " ").count(), 3);
    }

    #[test]
    fn key_chips_use_declared_key_order_not_column_order() {
        let columns = [
            column("id", Some(2)),
            column("total", None),
            column("tenant_id", Some(1)),
        ];
        assert_eq!(primary_key(&columns), ["tenant_id", "id"]);
    }

    #[test]
    fn a_row_names_every_definition_and_dashes_the_empty_ones() {
        let mut order = column("customer_id", None);
        order.foreign_keys = vec!["public.customers.id".into()];
        order.comment = Some("Who placed it".into());
        let rows = rows(&[order], "");
        assert_eq!(rows[0][3], None, "no check");
        assert_eq!(rows[0][5].as_deref(), Some("public.customers.id"));
        assert_eq!(rows[0][6].as_deref(), Some("Who placed it"));
    }

    fn orders(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<StructureView>, &mut gpui::VisualTestContext) {
        cx.update(crate::ui::components::bind_text_field_keys);
        let (view, cx) = cx.add_window_view(|_, cx| {
            StructureView::new(
                TableRef::new("public", "orders"),
                Connection::unconnected(),
                cx,
            )
        });
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| {
                // Whatever the unconnected read says, these are the columns.
                view.load = None;
                let mut total = column("total", None);
                total.type_name = "numeric(12,2)".into();
                total.nullable = true;
                view.result = Some(Ok(vec![column("id", Some(1)), total]));
                cx.notify();
            });
        });
        (view, cx)
    }

    fn held(
        view: &Entity<StructureView>,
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
    fn sqlite_previews_before_applying_a_column_change(cx: &mut gpui::TestAppContext) {
        use std::time::{Duration, Instant};
        let file = tempfile::NamedTempFile::new().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let config = db::ConnectionConfig {
            database: file.path().display().to_string(),
            host: String::new(),
            port: 0,
            user: String::new(),
            password: String::new(),
            tls_mode: db::TlsMode::Disable,
            extras: db::ConnectExtras {
                engine: db::Engine::Sqlite,
                ..Default::default()
            },
        };
        let connection = runtime
            .block_on(Connection::connect(config, Duration::from_secs(5)))
            .unwrap();
        runtime
            .block_on(connection.execute("create table orders(id integer primary key, total real)"))
            .unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| {
            StructureView::new(TableRef::new("main", "orders"), connection.clone(), cx)
        });
        let requests = held(&view, cx);
        let wait = |cx: &mut gpui::VisualTestContext| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                cx.run_until_parked();
                if cx.update(|_, cx| {
                    let view = view.read(cx);
                    view.load.is_none()
                        && view.saving.is_none()
                        && view.editor.as_ref().is_none_or(|e| e.planning.is_none())
                }) {
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(cx);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.edit_column(Some("total"), window, cx);
                view.editor
                    .as_ref()
                    .unwrap()
                    .name
                    .update(cx, |field, cx| field.set_text("amount", cx));
                view.review(cx);
            })
        });
        wait(cx);
        assert_eq!(requests.get(), 1);
        let columns = || {
            runtime
                .block_on(connection.table_structure("main", "orders"))
                .unwrap()
        };
        assert_eq!(columns()[1].name, "total");
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                assert_eq!(
                    view.held().unwrap().1,
                    [r#"ALTER TABLE main."orders" RENAME COLUMN "total" TO "amount""#]
                );
                view.alter(cx);
            })
        });
        wait(cx);
        assert_eq!(columns()[1].name, "amount");
    }

    #[gpui::test]
    fn mysql_previews_the_original_drop_target_not_an_unsaved_rename(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx) = orders(cx);
        let requests = held(&view, cx);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.connection = Connection::unconnected_mysql();
                view.edit_column(Some("total"), window, cx);
                let editor = view.editor.as_ref().unwrap();
                editor
                    .name
                    .update(cx, |field, cx| field.set_text("amount", cx));
                view.review_drop(cx);
                let (title, sql) = view.held().unwrap();
                assert!(title.contains("total"));
                assert_eq!(sql, ["alter table `public`.`orders` drop column `total`"]);
                assert!(view.saving.is_none());
            })
        });
        assert_eq!(requests.get(), 1);
    }

    #[gpui::test]
    fn editing_a_column_asks_with_its_alter_statements(cx: &mut gpui::TestAppContext) {
        let (view, cx) = orders(cx);
        let held = held(&view, cx);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.edit_column(Some("total"), window, cx))
        });
        // Nothing changed yet: Commit… says so instead of asking.
        cx.update(|_, cx| view.update(cx, |view, cx| view.review(cx)));
        assert_eq!(held.get(), 0);
        assert_eq!(
            cx.update(|_, cx| view.read(cx).error.clone())
                .as_ref()
                .map(|error| error.to_string())
                .as_deref(),
            Some("Nothing has changed")
        );

        // The name field has focus with its text: type a new name over it.
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let editor = view.editor.as_ref().unwrap();
                editor
                    .name
                    .update(cx, |field, cx| field.set_text("amount", cx));
                editor
                    .default
                    .update(cx, |field, cx| field.set_text("0", cx));
            })
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(held.get(), 1, "Enter asks to commit");
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(
                view.held().unwrap().1,
                [
                    "alter table \"public\".\"orders\" alter column \"total\" set default 0",
                    "alter table \"public\".\"orders\" rename column \"total\" to \"amount\"",
                ]
            );
            assert_eq!(
                view.alter_title(cx).as_deref(),
                Some("Change column “total” of public.orders?")
            );
        });
        // Esc closes the editor without running anything.
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(view.read(cx).editor.is_none()));
    }

    #[gpui::test]
    fn a_new_column_needs_a_name_and_a_type(cx: &mut gpui::TestAppContext) {
        let (view, cx) = orders(cx);
        let held = held(&view, cx);
        cx.update(|window, cx| view.update(cx, |view, cx| view.edit_column(None, window, cx)));
        cx.update(|_, cx| view.update(cx, |view, cx| view.review(cx)));
        assert_eq!(
            cx.update(|_, cx| view.read(cx).error.clone())
                .as_ref()
                .map(|error| error.to_string())
                .as_deref(),
            Some("Enter a column name")
        );
        cx.simulate_input("note");
        cx.update(|_, cx| view.update(cx, |view, cx| view.review(cx)));
        assert_eq!(
            cx.update(|_, cx| view.read(cx).error.clone())
                .as_ref()
                .map(|error| error.to_string())
                .as_deref(),
            Some("Enter a type")
        );
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let editor = view.editor.as_mut().unwrap();
                editor
                    .type_name
                    .update(cx, |field, cx| field.set_text("text", cx));
                editor.nullable = false;
                view.review(cx);
            })
        });
        assert_eq!(held.get(), 1);
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(
                view.held().unwrap().1,
                ["alter table \"public\".\"orders\" add column \"note\" text not null"]
            );
            assert_eq!(
                view.alter_title(cx).as_deref(),
                Some("Add column “note” to public.orders?")
            );
        });
    }
}
