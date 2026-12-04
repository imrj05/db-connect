//! A SQL query tab (design.md §3 "Views inside a tab", §15): the editor above,
//! a run bar, and the last result below.
//!
//! ⌘↵ runs the selection if there is one, otherwise the statement under the
//! caret; ⇧⌘↵ runs every statement. Each statement runs read-only (see
//! `db/query.rs`), so the database refuses writes.
//!
//! ⌘S saves the query: the first time it asks for a name in the run bar, after
//! that it updates the saved SQL. The workspace owns the saved queries; this
//! view asks with [`SaveRequest`] and is told the result with `set_saved`.

use gpui::{
    actions, div, prelude::*, px, relative, App, Context, Entity, EventEmitter, Focusable,
    FontWeight, KeyBinding, SharedString, Subscription, Task, Window,
};

use std::rc::Rc;

use super::components::{Button, Cancelled, CodeEditor, Submitted, TextField};
use super::grid::{ResultGrid, ROW_LIMIT};
use crate::db::{self, Connection};
use crate::saved_queries::suggested_name;
use crate::sql::{complete, statement_at, statement_span, statements, Catalog};
use crate::theme::Theme;

actions!(query, [RunCurrent, RunAll, Save]);

const CONTEXT: &str = "QueryView";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-enter", RunCurrent, Some(CONTEXT)),
        KeyBinding::new("secondary-shift-enter", RunAll, Some(CONTEXT)),
        KeyBinding::new("secondary-s", Save, Some(CONTEXT)),
    ]);
}

fn shortcut(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// The statements a run sends: with `all`, every statement; otherwise the
/// ones inside a non-empty selection, or the one under the caret.
pub fn pieces_to_run(
    text: &str,
    selection: std::ops::Range<usize>,
    cursor: usize,
    all: bool,
) -> Vec<String> {
    if all {
        return statements(text)
            .into_iter()
            .map(|range| text[range].to_string())
            .collect();
    }
    if !selection.is_empty() {
        let selected = &text[selection];
        return statements(selected)
            .into_iter()
            .map(|range| selected[range].to_string())
            .collect();
    }
    statement_at(text, cursor)
        .map(|range| vec![text[range].to_string()])
        .unwrap_or_default()
}

/// Completion for the editor: the engine reads only the statement around the
/// caret, so tables named in other statements don't leak into its scope.
fn completion_source(catalog: Rc<Catalog>) -> super::components::CompletionSource {
    Rc::new(move |text: &str, cursor: usize| {
        let span = statement_span(text, cursor);
        complete(&catalog, &text[span.clone()], cursor - span.start)
    })
}

/// The run bar's account of a finished run.
pub fn outcome_text(rows: Option<(usize, bool)>, statements: usize, elapsed_ms: u128) -> String {
    let what = match rows {
        Some((count, true)) => format!("First {} rows", super::grid::thousands(count)),
        Some((1, false)) => "1 row".to_string(),
        Some((count, false)) => format!("{} rows", super::grid::thousands(count)),
        None if statements == 1 => "Statement ran".to_string(),
        None => format!("{statements} statements ran"),
    };
    format!("{what} · {elapsed_ms} ms")
}

/// A run finished, for the query history. The workspace adds where it ran.
#[derive(Clone, Debug)]
pub struct QueryRan {
    /// The statements that were sent, each ending in `;`.
    pub sql: String,
    pub elapsed_ms: u64,
    pub rows: Option<usize>,
    pub error: Option<String>,
}

/// The text a run records: what was sent, one statement after another.
pub fn sent_text(pieces: &[String]) -> String {
    pieces
        .iter()
        .map(|piece| format!("{};", piece.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Asks the workspace to change the saved queries for this tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveRequest {
    /// Save this tab's SQL as a new query called `name`.
    New { name: String, sql: String },
    /// Save this tab's SQL over saved query `id`.
    Update { id: u64, sql: String },
    /// Rename saved query `id`.
    Rename { id: u64, name: String },
}

/// The saved query a tab is linked to, as last saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub id: u64,
    pub name: String,
    pub sql: String,
}

/// What the run bar's name field is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    New,
    Rename(u64),
}

struct NameField {
    field: Entity<TextField>,
    naming: Naming,
    _subscriptions: [Subscription; 2],
}

enum Status {
    Idle,
    Running,
    Done(String),
    Failed(String),
}

pub struct QueryView {
    connection: Connection,
    editor: Entity<CodeEditor>,
    results: Entity<ResultGrid>,
    status: Status,
    saved: Option<Saved>,
    /// Shown in the run bar while asking for a name.
    name_field: Option<NameField>,
    /// Starting another run drops this one, so an older result can't land
    /// after a newer one.
    _run: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl QueryView {
    pub fn new(connection: Connection, catalog: Rc<Catalog>, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            CodeEditor::new(
                "Write SQL here. ⌘↵ runs the statement under the caret, ⇧⌘↵ runs them all.",
                cx,
            )
        });
        editor.update(cx, |editor, cx| {
            editor.set_completion_source(completion_source(catalog), cx)
        });
        let results = cx.new(ResultGrid::new);
        results.update(cx, |grid, cx| {
            grid.set_empty_text("The statement returned no rows.", cx)
        });
        let _subscriptions = vec![
            // The caret readout and the footer follow these.
            cx.observe(&editor, |_, _, cx| cx.notify()),
            cx.observe(&results, |_, _, cx| cx.notify()),
        ];

        Self {
            connection,
            editor,
            results,
            status: Status::Idle,
            saved: None,
            name_field: None,
            _run: None,
            _subscriptions,
        }
    }

    /// Puts `sql` in the editor, for a query re-opened from the history. It
    /// doesn't run: that still takes ⌘↵.
    pub fn set_text(&mut self, sql: impl Into<String>, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_text(sql, cx));
    }

    /// Completes from `catalog` from now on (it loads after the tab opens).
    pub fn set_catalog(&mut self, catalog: Rc<Catalog>, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            editor.set_completion_source(completion_source(catalog), cx)
        });
    }

    /// Links this tab to a saved query, or unlinks it.
    pub fn set_saved(&mut self, saved: Option<Saved>, cx: &mut Context<Self>) {
        self.saved = saved;
        cx.notify();
    }

    pub fn saved(&self) -> Option<&Saved> {
        self.saved.as_ref()
    }

    /// The text differs from what was last saved. Never true for a tab that
    /// isn't saved: that one is a draft.
    pub fn is_modified(&self, cx: &App) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| saved.sql != self.text(cx))
    }

    /// ⌘S: updates the saved query, or asks for a name the first time.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.name_field.is_some() {
            self.confirm_name(window, cx);
            return;
        }
        let sql = self.text(cx).to_string();
        match &self.saved {
            Some(saved) => cx.emit(SaveRequest::Update { id: saved.id, sql }),
            None => self.ask_name(Naming::New, suggested_name(&sql), window, cx),
        }
    }

    fn ask_name(
        &mut self,
        naming: Naming,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = cx.new(|cx| TextField::new("Query name", cx).with_text(name));
        let _subscriptions = [
            cx.subscribe_in(&field, window, |view, _, _: &Submitted, window, cx| {
                view.confirm_name(window, cx)
            }),
            cx.subscribe_in(&field, window, |view, _, _: &Cancelled, window, cx| {
                view.close_name_field(window, cx)
            }),
        ];
        window.focus(&field.focus_handle(cx));
        self.name_field = Some(NameField {
            field,
            naming,
            _subscriptions,
        });
        cx.notify();
    }

    /// Saves or renames with the typed name. A blank name keeps the field open.
    fn confirm_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name_field) = &self.name_field else {
            return;
        };
        let name = name_field.field.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        let request = match name_field.naming {
            Naming::New => SaveRequest::New {
                name,
                sql: self.text(cx).to_string(),
            },
            Naming::Rename(id) => SaveRequest::Rename { id, name },
        };
        self.close_name_field(window, cx);
        cx.emit(request);
    }

    fn close_name_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name_field = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// The save controls at the end of the run bar.
    fn save_controls(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(name_field) = &self.name_field {
            let label = match name_field.naming {
                Naming::New => "Save",
                Naming::Rename(_) => "Rename",
            };
            return div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(240.0)).child(name_field.field.clone()))
                .child(
                    Button::new("confirm-name", label)
                        .primary()
                        .on_click(cx.listener(|view, _, window, cx| view.confirm_name(window, cx))),
                )
                .child(
                    Button::new("cancel-name", "Cancel").on_click(
                        cx.listener(|view, _, window, cx| view.close_name_field(window, cx)),
                    ),
                )
                .into_any_element();
        }

        let save = Button::new("save-query", format!("Save  {}", shortcut("⌘S", "Ctrl+S")))
            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx)));
        let Some(saved) = &self.saved else {
            return save.into_any_element();
        };

        // The saved name; clicking it renames. "Edited" says what the tab's
        // dot says, in words.
        let id = saved.id;
        let name = saved.name.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(save)
            .child(
                div()
                    .id("rename-query")
                    .max_w(px(200.0))
                    .truncate()
                    .px(px(4.0))
                    .rounded(px(4.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .hover(move |style| style.bg(theme.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.ask_name(Naming::Rename(id), name.clone(), window, cx)
                    }))
                    .child(saved.name.clone()),
            )
            .when(self.is_modified(cx), |controls| {
                controls.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("Edited"),
                )
            })
            .into_any_element()
    }

    /// The editor's text, for the drafts.
    pub fn text<'a>(&self, cx: &'a App) -> &'a str {
        self.editor.read(cx).text()
    }

    pub fn results(&self) -> &Entity<ResultGrid> {
        &self.results
    }

    pub fn focus_editor(&self, window: &mut Window, cx: &App) {
        window.focus(&self.editor.focus_handle(cx));
    }

    /// The footer's text.
    pub fn summary(&self, cx: &App) -> SharedString {
        match &self.status {
            Status::Idle => "".into(),
            Status::Running => "Running…".into(),
            Status::Failed(_) => "The query failed".into(),
            Status::Done(text) => self
                .results
                .read(cx)
                .summary()
                .unwrap_or_else(|| text.clone())
                .into(),
        }
    }

    pub fn run(&mut self, all: bool, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let pieces = pieces_to_run(editor.text(), editor.selected_range(), editor.cursor(), all);
        if pieces.is_empty() {
            self.status = Status::Done("Nothing to run".to_string());
            cx.notify();
            return;
        }

        self.status = Status::Running;
        cx.notify();

        let connection = self.connection.clone();
        let sql = sent_text(&pieces);
        self._run = Some(cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let result =
                db::run(async move { connection.run_statements(&pieces, ROW_LIMIT).await }).await;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let _ = this.update(cx, |view, cx| {
                cx.emit(QueryRan {
                    sql,
                    elapsed_ms,
                    rows: result
                        .as_ref()
                        .ok()
                        .and_then(|outcome| outcome.result.as_ref())
                        .map(|set| set.rows.len()),
                    error: result.as_ref().err().map(ToString::to_string),
                });
                match result {
                    Ok(outcome) => {
                        let rows = outcome
                            .result
                            .as_ref()
                            .map(|set| (set.rows.len(), set.truncated));
                        view.status = Status::Done(outcome_text(
                            rows,
                            outcome.statements,
                            outcome.elapsed.as_millis(),
                        ));
                        view.results.update(cx, |grid, cx| match outcome.result {
                            Some(set) => grid.set_rows(set, cx),
                            None => grid.clear(cx),
                        });
                    }
                    Err(error) => view.status = Status::Failed(error.to_string()),
                }
                cx.notify();
            });
        }));
    }
}

impl EventEmitter<QueryRan> for QueryView {}
impl EventEmitter<SaveRequest> for QueryView {}

impl Render for QueryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let (line, column) = self.editor.read(cx).position();
        let running = matches!(self.status, Status::Running);

        let status = match &self.status {
            Status::Idle => None,
            Status::Running => Some(("Running…".to_string(), theme.text_muted)),
            Status::Done(text) => Some((text.clone(), theme.text_muted)),
            Status::Failed(_) => Some(("Failed".to_string(), theme.danger)),
        };

        let bar = div()
            .h(px(40.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .px(px(8.0))
            .bg(theme.surface_muted)
            .border_y_1()
            .border_color(theme.border)
            .child(
                Button::new(
                    "run-current",
                    format!("Run current  {}", shortcut("⌘↵", "Ctrl+Enter")),
                )
                .primary()
                .disabled(running)
                .on_click(cx.listener(|view, _, _, cx| view.run(false, cx))),
            )
            .child(
                Button::new(
                    "run-all",
                    format!("Run all  {}", shortcut("⇧⌘↵", "Ctrl+Shift+Enter")),
                )
                .disabled(running)
                .on_click(cx.listener(|view, _, _, cx| view.run(true, cx))),
            )
            .child(div().w(px(1.0)).h(px(20.0)).bg(theme.border))
            .child(self.save_controls(theme, cx))
            .child(div().flex_1())
            .children(
                status.map(|(text, color)| div().text_size(px(12.0)).text_color(color).child(text)),
            )
            // design.md §15: the caret readout, 11px muted.
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(format!("line {line}, column {column}")),
            );

        let results = match &self.status {
            Status::Failed(error) => div()
                .size_full()
                .p_4()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger)
                        .child("The query failed"),
                )
                .child(
                    div()
                        .font_family("Menlo")
                        .text_size(px(12.0))
                        .text_color(theme.text)
                        .child(error.clone()),
                )
                .into_any_element(),
            _ if self.results.read(cx).has_rows() => self.results.clone().into_any_element(),
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child(match &self.status {
                    Status::Running => "Running…",
                    Status::Done(_) => "The statement returned no rows.",
                    _ => "Run a statement to see its rows here.",
                })
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(CONTEXT)
            .on_action(cx.listener(|view, _: &RunCurrent, _, cx| view.run(false, cx)))
            .on_action(cx.listener(|view, _: &RunAll, _, cx| view.run(true, cx)))
            .on_action(cx.listener(|view, _: &Save, window, cx| view.save(window, cx)))
            .child(
                div()
                    .h(relative(0.4))
                    .min_h(px(120.0))
                    .flex_shrink_0()
                    .child(self.editor.clone()),
            )
            .child(bar)
            .child(div().flex_1().min_h(px(0.0)).child(results))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "select 1;\nselect 2;\nselect 3";

    #[test]
    fn run_current_takes_the_statement_under_the_caret() {
        assert_eq!(pieces_to_run(TEXT, 12..12, 12, false), ["select 2"]);
    }

    #[test]
    fn run_current_with_a_selection_runs_what_is_selected() {
        let start = TEXT.find("select 2").unwrap();
        assert_eq!(
            pieces_to_run(TEXT, start..TEXT.len(), 0, false),
            ["select 2", "select 3"]
        );
    }

    #[test]
    fn run_all_takes_every_statement() {
        assert_eq!(
            pieces_to_run(TEXT, 0..0, 0, true),
            ["select 1", "select 2", "select 3"]
        );
    }

    #[test]
    fn nothing_to_run_in_blank_text() {
        assert!(pieces_to_run("  -- x\n", 0..0, 2, false).is_empty());
    }

    #[test]
    fn the_history_records_what_was_sent() {
        let pieces = ["select 1".to_string(), "select 2\n".to_string()];
        assert_eq!(sent_text(&pieces), "select 1;\nselect 2;");
    }

    #[test]
    fn outcome_text_says_what_happened() {
        assert_eq!(outcome_text(Some((42, false)), 1, 12), "42 rows · 12 ms");
        assert_eq!(outcome_text(Some((1, false)), 1, 3), "1 row · 3 ms");
        assert_eq!(
            outcome_text(Some((1000, true)), 1, 9),
            "First 1,000 rows · 9 ms"
        );
        assert_eq!(outcome_text(None, 1, 2), "Statement ran · 2 ms");
        assert_eq!(outcome_text(None, 3, 2), "3 statements ran · 2 ms");
    }
}
