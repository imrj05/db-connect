//! The New Table dialog.
//!
//! A name, a schema and a list of columns, previewed as the `CREATE TABLE`
//! they become. **Create table…** hands the statement to the workspace, which
//! asks for confirmation in the usual modal (§2: no silent execution); the
//! confirmed statement runs here, so a refusal shows in the dialog with the
//! definition still in front of you. On success it emits [`CreateTableEvent::Created`]
//! and the workspace refreshes the tree and opens the table.
//!
//! Types and defaults are SQL as typed (`text`, `numeric(12,2)`, `now()`), the
//! same rule the column editor follows. Esc cancels; Enter in any field asks to
//! create; Tab stays inside.

use gpui::{
    actions, div, prelude::*, px, App, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, KeyBinding, SharedString, Subscription, Task, Window,
};

use super::components::{
    Button, Checkbox, FocusNext, FocusPrevious, IconButton, Submitted, TextField,
};
use super::tabs::TableRef;
use crate::db::{self, Connection, Engine, NewColumn};
use crate::icons::IconKind;
use crate::theme::{Theme, RADIUS_MD, RADIUS_XL};

actions!(create_table, [Dismiss]);

const CONTEXT: &str = "CreateTable";
const MONO: &str = "Menlo";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some(CONTEXT))]);
}

/// What the dialog asks the workspace to do.
pub enum CreateTableEvent {
    /// A valid definition is ready: confirm the statements from [`CreateTableView::held`].
    Held,
    /// The confirmed `CREATE TABLE` ran.
    Created(TableRef),
    /// Cancel, Esc, or a click on the scrim.
    Dismissed,
}

/// One row of the column list.
struct Row {
    name: Entity<TextField>,
    type_name: Entity<TextField>,
    default: Entity<TextField>,
    nullable: bool,
    primary_key: bool,
}

pub struct CreateTableView {
    connection: Connection,
    table: Entity<TextField>,
    schema: Entity<TextField>,
    columns: Vec<Row>,
    /// The card, for trapping Tab.
    focus: FocusHandle,
    /// The table-name field, focused as the dialog opens.
    first: Option<FocusHandle>,
    error: Option<SharedString>,
    saving: Option<Task<()>>,
    /// The definition the confirmation is about, kept until it runs.
    held: Option<(TableRef, Vec<NewColumn>, String)>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CreateTableEvent> for CreateTableView {}

impl Focusable for CreateTableView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A starting type: MySQL and PostgreSQL spell ordinary columns differently
/// enough that a shared hint would mislead.
fn type_hint(engine: Engine) -> &'static str {
    match engine {
        Engine::MySql | Engine::MariaDb => "int, varchar(255), datetime",
        _ => "text, numeric(12,2), timestamptz",
    }
}

impl CreateTableView {
    /// `schema` is the tree's chosen schema, or the engine's default.
    pub fn new(connection: Connection, schema: &str, cx: &mut Context<Self>) -> Self {
        let table = cx.new(|cx| TextField::new("table name", cx));
        let schema = cx.new(|cx| TextField::new("schema", cx).with_text(schema.to_string()));
        let first = table.read(cx).focus_handle(cx);
        let mut view = Self {
            connection,
            table,
            schema,
            columns: Vec::new(),
            focus: cx.focus_handle(),
            first: Some(first),
            error: None,
            saving: None,
            held: None,
            _subscriptions: Vec::new(),
        };
        let watched = [view.table.clone(), view.schema.clone()];
        for field in watched {
            view._subscriptions
                .push(cx.observe(&field, |_, _, cx| cx.notify()));
            view._subscriptions
                .push(cx.subscribe(&field, |view, _, _: &Submitted, cx| view.review(cx)));
        }
        view.add_column(cx);
        view
    }

    /// The first field, for the workspace to focus once the dialog is drawn.
    pub fn first_field(&self, cx: &App) -> FocusHandle {
        self.table.read(cx).focus_handle(cx)
    }

    fn add_column(&mut self, cx: &mut Context<Self>) {
        let hint = type_hint(self.connection.engine());
        let name = cx.new(|cx| TextField::new("column name", cx));
        let type_name = cx.new(|cx| TextField::new(hint, cx));
        let default = cx.new(|cx| TextField::new("default", cx));
        for field in [&name, &type_name, &default] {
            self._subscriptions
                .push(cx.observe(field, |_, _, cx| cx.notify()));
            self._subscriptions
                .push(cx.subscribe(field, |view, _, _: &Submitted, cx| view.review(cx)));
        }
        self.columns.push(Row {
            name,
            type_name,
            default,
            nullable: true,
            primary_key: false,
        });
        cx.notify();
    }

    fn remove_column(&mut self, index: usize, cx: &mut Context<Self>) {
        // The last row stays: a table has at least one column.
        if self.columns.len() <= 1 || index >= self.columns.len() {
            return;
        }
        self.columns.remove(index);
        self.error = None;
        cx.notify();
    }

    /// The columns as the statement writer wants them.
    fn draft(&self, cx: &App) -> Vec<NewColumn> {
        self.columns
            .iter()
            .map(|row| NewColumn {
                name: row.name.read(cx).text().trim().to_string(),
                type_name: row.type_name.read(cx).text().trim().to_string(),
                nullable: row.nullable,
                primary_key: row.primary_key,
                default: {
                    let text = row.default.read(cx).text().trim().to_string();
                    (!text.is_empty()).then_some(text)
                },
            })
            .collect()
    }

    /// The table name and schema, trimmed.
    fn table_ref(&self, cx: &App) -> TableRef {
        TableRef::new(
            self.schema.read(cx).text().trim(),
            self.table.read(cx).text().trim(),
        )
    }

    /// The statement this definition makes, or why it can't be made yet.
    fn statement(&self, cx: &App) -> Result<(TableRef, Vec<NewColumn>, String), SharedString> {
        let table = self.table_ref(cx);
        if table.name.is_empty() {
            return Err("Name the table first".into());
        }
        if table.schema.is_empty() {
            return Err("Name the schema first".into());
        }
        let columns = self.draft(cx);
        let mut seen: Vec<String> = Vec::new();
        for column in &columns {
            if column.name.is_empty() {
                return Err("Every column needs a name".into());
            }
            let key = column.name.to_lowercase();
            if seen.contains(&key) {
                return Err(format!("Two columns are named “{}”", column.name).into());
            }
            seen.push(key);
            if column.type_name.is_empty() {
                return Err(format!("Give “{}” a type", column.name).into());
            }
        }
        let statement = db::create_table_statement(
            self.connection.engine(),
            &table.schema,
            &table.name,
            &columns,
        );
        Ok((table, columns, statement))
    }

    /// Create table…: checks the definition and asks the workspace to confirm.
    pub fn review(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() || self.held.is_some() {
            return;
        }
        match self.statement(cx) {
            Ok((table, columns, statement)) => {
                self.error = None;
                self.held = Some((table, columns, statement));
                cx.emit(CreateTableEvent::Held);
            }
            Err(problem) => self.error = Some(problem),
        }
        cx.notify();
    }

    /// The confirmation's title and statements, once **Create table…** was pressed.
    pub fn held(&self) -> Option<(String, Vec<String>)> {
        let (table, _, statement) = self.held.as_ref()?;
        Some((
            format!("Create table {}?", table.qualified()),
            vec![statement.clone()],
        ))
    }

    /// Runs exactly the confirmed statement. On success closes the dialog; on
    /// failure keeps it open and says why.
    pub fn create(&mut self, cx: &mut Context<Self>) {
        let Some((table, columns, _statement)) = self.held.take() else {
            return;
        };
        if self.saving.is_some() {
            return;
        }
        let connection = self.connection.clone();
        let (schema, name) = (table.schema.clone(), table.name.clone());
        self.error = None;
        self.saving = Some(cx.spawn(async move |this, cx| {
            let result =
                db::run(async move { connection.create_table(&schema, &name, &columns).await })
                    .await;
            let _ = this.update(cx, |view, cx| {
                view.saving = None;
                match result {
                    Ok(()) => cx.emit(CreateTableEvent::Created(table)),
                    Err(error) => view.error = Some(format!("Nothing was created: {error}").into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The confirmation was answered No: back to the dialog, unchanged.
    pub fn cancelled(&mut self, cx: &mut Context<Self>) {
        self.held = None;
        cx.notify();
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        self.held = None;
        cx.emit(CreateTableEvent::Dismissed);
    }

    /// Tab stays inside the dialog: GPUI's Tab order is window-wide, so skip
    /// until focus is back on one of its fields.
    fn cycle(&mut self, next: bool, window: &mut Window, cx: &mut App) {
        let start = window.focused(cx);
        loop {
            if next {
                window.focus_next();
            } else {
                window.focus_prev();
            }
            if self.focus.contains_focused(window, cx) || window.focused(cx) == start {
                break;
            }
        }
        cx.stop_propagation();
    }

    fn label(&self, text: &'static str, theme: Theme) -> impl IntoElement {
        div()
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .child(text)
    }

    fn column_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let row = &self.columns[index];
        let field =
            |width: f32, child: Entity<TextField>| div().w(px(width)).flex_shrink_0().child(child);
        let toggle = |id: &str, checked: bool, index: usize, key: bool| {
            Checkbox::new(ElementId::Name(format!("{id}-{index}").into()), checked, "")
                .on_click(cx.listener(move |view, _, _, cx| {
                    if let Some(row) = view.columns.get_mut(index) {
                        if key {
                            row.primary_key = !row.primary_key;
                        } else {
                            row.nullable = !row.nullable;
                        }
                        cx.notify();
                    }
                }))
                .into_any_element()
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(field(150.0, row.name.clone()))
            .child(field(160.0, row.type_name.clone()))
            .child(div().w(px(52.0)).flex_shrink_0().child(toggle(
                "column-not-null",
                !row.nullable,
                index,
                false,
            )))
            .child(div().w(px(36.0)).flex_shrink_0().child(toggle(
                "column-key",
                row.primary_key,
                index,
                true,
            )))
            .child(field(140.0, row.default.clone()))
            .child(
                IconButton::new(
                    ElementId::Name(format!("column-remove-{index}").into()),
                    IconKind::Minus,
                    "Remove column",
                )
                .on_click(cx.listener(move |view, _, _, cx| view.remove_column(index, cx))),
            )
    }
}

impl Render for CreateTableView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(focus) = self.first.take() {
            window.focus(&focus);
        }
        let theme = Theme::default();
        let saving = self.saving.is_some();
        let sql = self.statement(cx).map(|(_, _, sql)| sql);

        let head = |text: &'static str, width: f32| {
            div()
                .w(px(width))
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(text)
        };

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .bg(theme.overlay_scrim)
            .occlude()
            .child(
                div()
                    .id("new-table")
                    .debug_selector(|| "new-table".to_owned())
                    .key_context(CONTEXT)
                    .track_focus(&self.focus)
                    .capture_action(
                        cx.listener(|view, _: &FocusNext, window, cx| view.cycle(true, window, cx)),
                    )
                    .capture_action(cx.listener(|view, _: &FocusPrevious, window, cx| {
                        view.cycle(false, window, cx)
                    }))
                    .on_action(cx.listener(|view, _: &Dismiss, _, cx| view.dismiss(cx)))
                    .w(px(640.0))
                    .max_w_full()
                    .max_h(px(560.0))
                    .flex()
                    .flex_col()
                    .rounded(px(RADIUS_XL))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border)
                    // The header names the dialog and the server it acts on.
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_4()
                            .py_3()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("New table"),
                            )
                            .child(
                                div()
                                    .font_family(MONO)
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(self.connection.engine().label()),
                            ),
                    )
                    .child(
                        div()
                            .id("new-table-body")
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .px_4()
                            .py_3()
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(self.label("Table name", theme))
                                            .child(self.table.clone()),
                                    )
                                    .child(
                                        div()
                                            .w(px(180.0))
                                            .flex_shrink_0()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(self.label("Schema", theme))
                                            .child(self.schema.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_end()
                                            .gap_2()
                                            .child(head("Name", 150.0))
                                            .child(head("Type", 160.0))
                                            .child(head("Not null", 52.0))
                                            .child(head("Key", 36.0))
                                            .child(head("Default", 140.0)),
                                    )
                                    .children(
                                        (0..self.columns.len())
                                            .map(|index| self.column_row(index, cx))
                                            .collect::<Vec<_>>(),
                                    )
                                    .child(
                                        div().pt_1().flex().child(
                                            Button::new("add-column-row", "+ Column")
                                                .disabled(saving)
                                                .on_click(cx.listener(|view, _, _, cx| {
                                                    view.add_column(cx)
                                                })),
                                        ),
                                    ),
                            )
                            // The statement it becomes, so nothing is a surprise.
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(self.label("Statement", theme))
                                    .child(
                                        div()
                                            .id("new-table-sql")
                                            .p(px(8.0))
                                            .rounded(px(RADIUS_MD))
                                            .bg(theme.surface_muted)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .font_family(MONO)
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .whitespace_normal()
                                            .child(match &sql {
                                                Ok(sql) => sql.clone(),
                                                Err(problem) => problem.to_string(),
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_3()
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(theme.danger)
                                    .child(self.error.clone().unwrap_or_default()),
                            )
                            .child(
                                Button::new("cancel-new-table", "Cancel")
                                    .disabled(saving)
                                    .on_click(cx.listener(|view, _, _, cx| view.dismiss(cx))),
                            )
                            .child(
                                Button::new(
                                    "create-new-table",
                                    if saving {
                                        "Creating…"
                                    } else {
                                        "Create table…"
                                    },
                                )
                                .primary()
                                .disabled(saving || sql.is_err())
                                .on_click(cx.listener(|view, _, _, cx| view.review(cx))),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::db::{ConnectExtras, ConnectionConfig, TlsMode};

    /// A dialog over an empty SQLite file. The runtime and the temp file live
    /// as long as the connection does.
    fn dialog(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::NamedTempFile,
        tokio::runtime::Runtime,
        Entity<CreateTableView>,
        &mut VisualTestContext,
    ) {
        cx.update(crate::ui::components::bind_text_field_keys);
        let file = tempfile::NamedTempFile::new().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let config = ConnectionConfig {
            database: file.path().display().to_string(),
            host: String::new(),
            port: 0,
            user: String::new(),
            password: String::new(),
            tls_mode: TlsMode::Disable,
            extras: ConnectExtras {
                engine: Engine::Sqlite,
                ..Default::default()
            },
        };
        let connection = runtime
            .block_on(Connection::connect(config, Duration::from_secs(5)))
            .unwrap();
        let (view, cx) =
            cx.add_window_view(|_, cx| CreateTableView::new(connection.clone(), "main", cx));
        (file, runtime, view, cx)
    }

    /// Puts `text` in a field, as typing would.
    fn type_into(field: Entity<TextField>, text: &str, cx: &mut VisualTestContext) {
        cx.update(|_, cx| field.update(cx, |field, cx| field.set_text(text, cx)));
    }

    /// The dialog's `index`th column field, chosen by `which`.
    fn column_field(
        view: &Entity<CreateTableView>,
        index: usize,
        which: fn(&Row) -> &Entity<TextField>,
        cx: &mut VisualTestContext,
    ) -> Entity<TextField> {
        cx.update(|_, cx| which(&view.read(cx).columns[index]).clone())
    }

    #[test]
    fn starts_with_one_empty_row() {
        let mut cx = TestAppContext::single();
        let (_file, _runtime, view, cx) = dialog(&mut cx);
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(view.columns.len(), 1);
            assert_eq!(
                view.statement(cx).expect_err("no name yet").to_string(),
                "Name the table first"
            );
        });
    }

    #[test]
    fn a_name_and_a_column_make_the_statement() {
        let mut cx = TestAppContext::single();
        let (_file, _runtime, view, cx) = dialog(&mut cx);
        let table = cx.update(|_, cx| view.read(cx).table.clone());
        type_into(table, "orders", cx);
        let name = column_field(&view, 0, |row| &row.name, cx);
        type_into(name, "id", cx);
        let kind = column_field(&view, 0, |row| &row.type_name, cx);
        type_into(kind, "integer", cx);
        cx.update(|_, cx| {
            let (table, columns, sql) = view.read(cx).statement(cx).expect("valid");
            assert_eq!(table.qualified(), "main.orders");
            assert_eq!(columns.len(), 1);
            assert_eq!(
                sql,
                "create table \"main\".\"orders\" (\n  \"id\" integer\n)"
            );
        });
    }

    #[test]
    fn a_repeated_column_name_is_refused() {
        let mut cx = TestAppContext::single();
        let (_file, _runtime, view, cx) = dialog(&mut cx);
        let table = cx.update(|_, cx| view.read(cx).table.clone());
        type_into(table, "t", cx);
        let first = column_field(&view, 0, |row| &row.name, cx);
        type_into(first, "id", cx);
        let kind = column_field(&view, 0, |row| &row.type_name, cx);
        type_into(kind, "int", cx);
        cx.update(|_, cx| view.update(cx, |view, cx| view.add_column(cx)));
        let second = column_field(&view, 1, |row| &row.name, cx);
        type_into(second, "ID", cx);
        let kind = column_field(&view, 1, |row| &row.type_name, cx);
        type_into(kind, "int", cx);
        cx.update(|_, cx| {
            assert_eq!(
                view.read(cx)
                    .statement(cx)
                    .expect_err("a repeat")
                    .to_string(),
                "Two columns are named \u{201c}ID\u{201d}"
            );
        });
    }

    #[gpui::test]
    fn confirming_creates_the_table(cx: &mut TestAppContext) {
        let (_file, _runtime, view, cx) = dialog(cx);
        let table = cx.update(|_, cx| view.read(cx).table.clone());
        type_into(table, "orders", cx);
        let name = column_field(&view, 0, |row| &row.name, cx);
        type_into(name, "id", cx);
        let kind = column_field(&view, 0, |row| &row.type_name, cx);
        type_into(kind, "integer", cx);

        // Create table… hands the statement to the workspace.
        let created = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = created.clone();
        let _subscription = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &CreateTableEvent, _| {
                if let CreateTableEvent::Created(table) = event {
                    seen.borrow_mut().push(table.qualified());
                }
            })
        });
        cx.update(|_, cx| view.update(cx, |view, cx| view.review(cx)));
        cx.update(|_, cx| {
            let held = view.read(cx).held().expect("asked to confirm");
            assert_eq!(held.0, "Create table main.orders?");
            assert_eq!(held.1.len(), 1);
        });

        // Confirming runs it; the view reports the table.
        cx.update(|_, cx| view.update(cx, |view, cx| view.create(cx)));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            cx.run_until_parked();
            if !created.borrow().is_empty() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "creating took too long"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*created.borrow(), ["main.orders"]);
        cx.update(|_, cx| assert!(view.read(cx).error.is_none(), "no error"));
    }
}
