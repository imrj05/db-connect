//! The export sheet (design.md §9): what to export on the left — the view in
//! front, or tables picked from a tree with tri-state schema checkboxes — and
//! how on the right: format tabs (CSV, JSON, SQL, XLSX) and their options.
//! `Export…` asks where (a save panel, or a folder for several tables as CSV),
//! then streams the rows to disk on the database runtime, showing progress,
//! with Cancel. The writing itself is [`crate::export`].

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    actions, div, prelude::*, px, svg, App, Context, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyBinding, PathPromptOptions, SharedString, Task, Window,
};

use super::components::{Button, CheckState, Checkbox, IconButton};
use crate::db::{self, Connection, ReadHandle};
use crate::export::{
    self, file_safe, Delimiter, Destination, Failure, Format, Item, Options, Progress, Report,
    Source,
};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;

actions!(export_sheet, [Dismiss, Confirm]);

const CONTEXT: &str = "ExportSheet";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
        KeyBinding::new("secondary-enter", Confirm, Some(CONTEXT)),
    ]);
}

/// The sheet is done with: close it.
pub struct ExportClosed;

/// The view in front, offered as "Current view".
#[derive(Clone, Debug)]
pub struct CurrentView {
    /// "public.orders" or "Query 2".
    pub label: String,
    /// "2 filters · sorted by amount", "1,000 rows shown".
    pub detail: String,
    pub item: Item,
    pub export_sql: Option<String>,
}

/// Where an export of `sources` goes, before the person picks the place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// One file; the save panel suggests this name.
    File(String),
    /// Several tables as CSV: one file each in a folder.
    Folder,
}

pub fn plan(format: Format, sources: &[Source], database: &str) -> Plan {
    match sources {
        [] => Plan::File(format!("{}.{}", file_safe(database), format.extension())),
        [one] => Plan::File(format!("{}.{}", file_safe(&one.table), format.extension())),
        _ if format == Format::Csv => Plan::Folder,
        _ => Plan::File(format!("{}.{}", file_safe(database), format.extension())),
    }
}

/// "12,345 rows from 3 tables".
pub fn rows_and_tables(rows: u64, tables: usize) -> String {
    let rows = match rows {
        1 => "1 row".to_string(),
        count => format!("{} rows", super::grid::thousands(count as usize)),
    };
    match tables {
        1 => rows,
        count => format!("{rows} from {count} tables"),
    }
}

struct Schema {
    name: String,
    expanded: bool,
    /// Table names and whether each is ticked.
    tables: Vec<(String, bool)>,
}

impl Schema {
    fn state(&self) -> CheckState {
        let ticked = self.tables.iter().filter(|(_, ticked)| *ticked).count();
        CheckState::from_count(ticked, self.tables.len())
    }
}

enum Phase {
    Choosing,
    /// The save panel is open.
    Asking {
        _task: Task<()>,
    },
    Exporting {
        progress: Arc<Progress>,
        handles: Vec<ReadHandle>,
        names: Vec<String>,
        _task: Task<()>,
        _tick: Task<()>,
    },
    Done(Report),
    Failed(String),
    Cancelled,
}

pub struct ExportSheet {
    connection: Connection,
    database: String,
    current: Option<CurrentView>,
    /// Export the current view rather than ticked tables.
    use_current: bool,
    rerun: bool,
    schemas: Vec<Schema>,
    tables_loading: bool,
    format: Format,
    options: Options,
    phase: Phase,
    focus: FocusHandle,
}

impl EventEmitter<ExportClosed> for ExportSheet {}

impl Focusable for ExportSheet {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ExportSheet {
    /// `tables` are `(schema, table)` pairs from the catalog. With a current
    /// view it starts on that; otherwise on the tree.
    pub fn new(
        connection: Connection,
        database: String,
        current: Option<CurrentView>,
        tables: Vec<(String, String)>,
        tables_loading: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut schemas: Vec<Schema> = Vec::new();
        for (schema, table) in tables {
            match schemas.iter_mut().find(|entry| entry.name == schema) {
                Some(entry) => entry.tables.push((table, false)),
                None => schemas.push(Schema {
                    name: schema,
                    expanded: false,
                    tables: vec![(table, false)],
                }),
            }
        }
        // One schema: nothing to hunt through, so show its tables.
        if let [only] = schemas.as_mut_slice() {
            only.expanded = true;
        }
        Self {
            connection,
            database,
            use_current: current.is_some(),
            rerun: false,
            current,
            schemas,
            tables_loading,
            format: Format::default(),
            options: Options::default(),
            phase: Phase::Choosing,
            focus: cx.focus_handle(),
        }
    }

    /// What `Export…` would export now.
    fn items(&self) -> Vec<Item> {
        if self.use_current {
            return self
                .current
                .iter()
                .map(|view| {
                    if let (true, Some(sql)) = (self.rerun, &view.export_sql) {
                        Item::Query {
                            source: view.item.source().clone(),
                            sql: sql.clone(),
                        }
                    } else {
                        view.item.clone()
                    }
                })
                .collect();
        }
        self.schemas
            .iter()
            .flat_map(|schema| {
                schema
                    .tables
                    .iter()
                    .filter(|(_, ticked)| *ticked)
                    .map(|(table, _)| Item::Table {
                        source: Source::new(&schema.name, table),
                        conditions: Vec::new(),
                        sort: None,
                    })
            })
            .collect()
    }

    fn toggle_schema(&mut self, index: usize, cx: &mut Context<Self>) {
        let schema = &mut self.schemas[index];
        let tick = schema.state() != CheckState::Checked;
        for (_, ticked) in &mut schema.tables {
            *ticked = tick;
        }
        self.use_current = false;
        cx.notify();
    }

    fn toggle_table(&mut self, schema: usize, table: usize, cx: &mut Context<Self>) {
        let ticked = &mut self.schemas[schema].tables[table].1;
        *ticked = !*ticked;
        self.use_current = false;
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        match &mut self.phase {
            // Esc during an export stops it; the sheet stays to say so.
            Phase::Exporting { handles, .. } => {
                for handle in handles.drain(..) {
                    handle.cancel();
                }
                cx.notify();
            }
            _ => cx.emit(ExportClosed),
        }
    }

    /// `Export…`: asks where, then exports.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Choosing) {
            return;
        }
        let items = self.items();
        if items.is_empty() {
            return;
        }
        let sources: Vec<Source> = items.iter().map(|item| item.source().clone()).collect();
        let plan = plan(self.format, &sources, &self.database);
        let chosen = match &plan {
            Plan::Folder => {
                let paths = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Export Here".into()),
                });
                cx.spawn(async move |this, cx| {
                    let folder = paths
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .flatten()
                        .and_then(|mut paths| paths.pop());
                    let _ = this.update(cx, |sheet, cx| match folder {
                        Some(folder) => sheet.start(items, Destination::Folder(folder), cx),
                        None => sheet.back(cx),
                    });
                })
            }
            Plan::File(name) => {
                let path = cx.prompt_for_new_path(&default_folder(), Some(name));
                cx.spawn(async move |this, cx| {
                    let file = path.await.ok().and_then(Result::ok).flatten();
                    let _ = this.update(cx, |sheet, cx| match file {
                        Some(file) => sheet.start(items, Destination::File(file), cx),
                        None => sheet.back(cx),
                    });
                })
            }
        };
        self.phase = Phase::Asking { _task: chosen };
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Choosing;
        cx.notify();
    }

    fn start(&mut self, items: Vec<Item>, destination: Destination, cx: &mut Context<Self>) {
        let progress = Arc::new(Progress::default());
        let (handles, cancellations): (Vec<_>, Vec<_>) =
            items.iter().map(|_| db::cancellable_read()).unzip();
        let names = items.iter().map(|item| item.source().qualified()).collect();
        let job = export::run(
            self.connection.clone(),
            items,
            cancellations,
            self.format,
            self.options,
            destination,
            progress.clone(),
        );
        let task = cx.spawn(async move |this, cx| {
            let result = db::run(job).await;
            let _ = this.update(cx, |sheet, cx| {
                sheet.phase = match result {
                    Ok(report) => Phase::Done(report),
                    Err(Failure::Cancelled) => Phase::Cancelled,
                    Err(Failure::Failed(message)) => Phase::Failed(message),
                };
                cx.notify();
            });
        });
        // Redraws the row count while rows stream in.
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        });
        self.phase = Phase::Exporting {
            progress,
            handles,
            names,
            _task: task,
            _tick: tick,
        };
        cx.notify();
    }

    fn set_format(&mut self, format: Format, cx: &mut Context<Self>) {
        self.format = format;
        cx.notify();
    }

    fn source_list(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("export-sources")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .p_2();

        if let Some(current) = &self.current {
            list = list.child(section("Current view", theme)).child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        Checkbox::new("export-current", self.use_current, current.label.clone())
                            .mono()
                            .on_click(cx.listener(|sheet, _, _, cx| {
                                sheet.use_current = !sheet.use_current;
                                sheet.rerun = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .pl(px(28.0))
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(current.detail.clone()),
                    )
                    .when(self.use_current && current.export_sql.is_some(), |view| {
                        let toggle = Checkbox::new("export-rerun", self.rerun, "Re-run and export all rows")
                            .on_click(cx.listener(|sheet, _, _, cx| {
                                sheet.rerun = !sheet.rerun;
                                cx.notify();
                            }));
                        view.child(div().debug_selector(|| "export-rerun".into()).child(toggle))
                            .child(div().pl(px(28.0)).child(note(
                                "Runs the original SELECT read-only. Data may have changed. SQL LIMIT still applies.",
                                theme,
                            )))
                    }),
            );
        }

        list = list.child(section("Tables", theme));
        if self.schemas.is_empty() {
            return list.child(
                div()
                    .px_2()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(if self.tables_loading {
                        "Loading tables…"
                    } else {
                        "This database has no tables."
                    }),
            );
        }

        for (index, schema) in self.schemas.iter().enumerate() {
            let ticked = schema.tables.iter().filter(|(_, ticked)| *ticked).count();
            let chevron = if schema.expanded {
                IconKind::ChevronDown
            } else {
                IconKind::ChevronRight
            };
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id(("export-expand", index))
                            .size(px(20.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(move |style| style.bg(theme.hover))
                            .on_click(cx.listener(move |sheet, _, _, cx| {
                                let schema = &mut sheet.schemas[index];
                                schema.expanded = !schema.expanded;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path(chevron.path(IconTone::Muted))
                                    .size(px(12.0))
                                    .text_color(theme.text_muted),
                            ),
                    )
                    .child(
                        div().flex_1().min_w(px(0.0)).child(
                            Checkbox::new(
                                ("export-schema", index),
                                schema.state(),
                                schema.name.clone(),
                            )
                            .mono()
                            .on_click(
                                cx.listener(move |sheet, _, _, cx| sheet.toggle_schema(index, cx)),
                            ),
                        ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .pr_1()
                            .text_size(px(11.0))
                            .text_color(theme.text_subtle)
                            .child(format!("{ticked} of {}", schema.tables.len())),
                    ),
            );
            if schema.expanded {
                for (table_index, (table, ticked)) in schema.tables.iter().enumerate() {
                    list = list.child(
                        div().pl(px(24.0)).child(
                            Checkbox::new(
                                SharedString::from(format!("export-table-{index}-{table_index}")),
                                *ticked,
                                table.clone(),
                            )
                            .mono()
                            .on_click(cx.listener(
                                move |sheet, _, _, cx| sheet.toggle_table(index, table_index, cx),
                            )),
                        ),
                    );
                }
            }
        }
        list
    }

    fn format_tabs(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(6.0))
            .bg(theme.surface_muted)
            .border_1()
            .border_color(theme.border)
            .children(Format::ALL.into_iter().map(|format| {
                let selected = format == self.format;
                div()
                    .id(SharedString::from(format!(
                        "export-format-{}",
                        format.extension()
                    )))
                    .flex_1()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .tab_index(0)
                    .focus(move |style| style.border_1().border_color(theme.focus_ring))
                    .when(selected, |tab| tab.bg(theme.surface).text_color(theme.text))
                    .when(!selected, |tab| {
                        tab.text_color(theme.text_muted)
                            .hover(move |style| style.text_color(theme.text))
                    })
                    .on_click(cx.listener(move |sheet, _, _, cx| sheet.set_format(format, cx)))
                    .child(format.label())
            }))
    }

    fn options(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let options = self.options;
        let header = |cx: &mut Context<Self>| {
            Checkbox::new(
                "export-header",
                options.header,
                "Column names in the first row",
            )
            .on_click(cx.listener(|sheet, _, _, cx| {
                sheet.options.header = !sheet.options.header;
                cx.notify();
            }))
        };
        let query = self.use_current
            && self
                .current
                .as_ref()
                .is_some_and(|view| matches!(view.item, Item::Rows { .. }));
        let column = div().flex().flex_col().gap_2();
        match self.format {
            Format::Csv => column
                .child(header(cx))
                .child(
                    Checkbox::new("export-null-word", options.null_as_word, "Write NULL as the word NULL")
                        .on_click(cx.listener(|sheet, _, _, cx| {
                            sheet.options.null_as_word = !sheet.options.null_as_word;
                            cx.notify();
                        })),
                )
                .child(choice_row(
                    "Separator",
                    Delimiter::ALL.map(|delimiter| {
                        (
                            delimiter.label().to_string(),
                            delimiter == options.delimiter,
                            cx.listener(move |sheet: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                                sheet.options.delimiter = delimiter;
                                cx.notify();
                            }),
                        )
                    }),
                    theme,
                ))
                .child(note(
                    "Empty text is written as \"\", so it reads back differently from NULL.",
                    theme,
                )),
            Format::Json => column
                .child(
                    Checkbox::new("export-pretty", options.pretty, "One key per line")
                        .on_click(cx.listener(|sheet, _, _, cx| {
                            sheet.options.pretty = !sheet.options.pretty;
                            cx.notify();
                        })),
                )
                .child(note(
                    "An array of objects per table. Numbers, booleans and JSON columns keep their types; several tables are keyed by name.",
                    theme,
                )),
            Format::Sql => column
                .when(!query, |column| {
                    column.child(
                        Checkbox::new("export-create", options.include_create_table && !options.redact_credentials, "Include CREATE TABLE")
                            .disabled(options.redact_credentials)
                            .on_click(cx.listener(|sheet, _, _, cx| {
                                sheet.options.include_create_table = !sheet.options.include_create_table;
                                cx.notify();
                            })),
                    )
                })
                .child(choice_row(
                    "Rows per INSERT",
                    [1usize, 100, 1_000].map(|count| {
                        (
                            super::grid::thousands(count),
                            count == options.rows_per_insert,
                            cx.listener(move |sheet: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                                sheet.options.rows_per_insert = count;
                                cx.notify();
                            }),
                        )
                    }),
                    theme,
                ))
                .child(note(
                    if options.redact_credentials {
                        "INSERT only. Redacted values become NULL, which may violate NOT NULL constraints."
                    } else if query {
                        "INSERT only. The target is named after the query tab; rename it before running."
                    } else if options.include_create_table {
                        "Creates each table before its rows. Check dependencies and table order before running."
                    } else {
                        "INSERT only. The target tables must already exist."
                    },
                    theme,
                )),
            Format::Xlsx => column.child(header(cx)).child(note(
                "One sheet per table. Excel holds 1,048,575 rows per sheet; rows past that are left out and counted.",
                theme,
            )),
        }
    }

    fn choosing(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let sources: Vec<Source> = if self.use_current {
            self.current
                .iter()
                .map(|view| view.item.source().clone())
                .collect()
        } else {
            self.items()
                .iter()
                .map(|item| item.source().clone())
                .collect()
        };
        let summary = match (sources.len(), plan(self.format, &sources, &self.database)) {
            (0, _) => "Choose the current view or some tables.".to_string(),
            (_, Plan::Folder) => format!(
                "{} tables, one CSV file each, into a folder you choose.",
                sources.len()
            ),
            (1, Plan::File(name)) => format!("{} to {name}", sources[0].qualified()),
            (count, Plan::File(name)) => format!("{count} tables to {name}"),
        };
        let empty = sources.is_empty();

        let body = div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .child(
                div()
                    .w(px(280.0))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .border_r_1()
                    .border_color(theme.border)
                    .child(self.source_list(theme, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(self.format_tabs(theme, cx))
                    .child(self.options(theme, cx))
                    .child(div().flex().flex_col().gap_1()
                        .child(div().debug_selector(|| "export-redact".to_owned()).child(
                            Checkbox::new("redact-credentials", self.options.redact_credentials, "Redact credential columns")
                                .on_click(cx.listener(|sheet, _, _, cx| {
                                    sheet.options.redact_credentials = !sheet.options.redact_credentials;
                                    cx.notify();
                                }))
                        ))
                        .child(note("Writes NULL or blanks for names like password, token and API key. Other columns and nested values aren’t scanned.", theme))),
            );

        let footer = div()
            .flex_shrink_0()
            .h(px(52.0))
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(summary),
            )
            .child(
                Button::new("export-cancel", "Cancel")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ExportClosed))),
            )
            .child(
                Button::new("export-confirm", "Export…")
                    .primary()
                    .disabled(empty || matches!(self.phase, Phase::Asking { .. }))
                    .on_click(cx.listener(|sheet, _, _, cx| sheet.confirm(cx))),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(body)
            .child(footer)
            .into_any_element()
    }

    /// Progress, and what happened.
    fn status(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (heading, detail, color): (String, String, _) = match &self.phase {
            Phase::Exporting {
                progress,
                names,
                handles,
                ..
            } => {
                let index = progress.table.load(Ordering::Relaxed).min(names.len() - 1);
                let rows = progress.rows.load(Ordering::Relaxed);
                let heading = if handles.is_empty() {
                    "Cancelling…".to_string()
                } else if names.len() > 1 {
                    format!(
                        "Exporting {} ({} of {})…",
                        names[index],
                        index + 1,
                        names.len()
                    )
                } else {
                    format!("Exporting {}…", names[index])
                };
                (heading, rows_and_tables(rows, names.len()), theme.text)
            }
            Phase::Done(report) => {
                let mut detail = match report.files.as_slice() {
                    [one] => format!("Saved to {}", one.display()),
                    files => format!(
                        "{} files in {}",
                        files.len(),
                        files
                            .first()
                            .and_then(|file| file.parent())
                            .map(|folder| folder.display().to_string())
                            .unwrap_or_default()
                    ),
                };
                if self.options.redact_credentials {
                    match report.redacted_columns {
                        0 => detail.push_str(
                            ". No credential column names matched. Review before sharing.",
                        ),
                        1 => detail.push_str(". Redacted 1 column."),
                        count => detail.push_str(&format!(". Redacted {count} columns.")),
                    }
                }
                let skipped = report.skipped();
                if skipped > 0 {
                    detail.push_str(&format!(
                        ". {} rows past Excel's limit were left out.",
                        super::grid::thousands(skipped as usize)
                    ));
                }
                (
                    format!(
                        "Exported {}",
                        rows_and_tables(report.rows(), report.tables.len())
                    ),
                    detail,
                    theme.text,
                )
            }
            Phase::Failed(message) => (
                "The export failed".to_string(),
                format!("{message} Nothing was saved."),
                theme.danger,
            ),
            Phase::Cancelled => (
                "Export cancelled".to_string(),
                "Nothing was saved.".to_string(),
                theme.text,
            ),
            Phase::Choosing | Phase::Asking { .. } => return div().into_any_element(),
        };

        let buttons = match &self.phase {
            Phase::Exporting { handles, .. } => div().child(
                Button::new("export-stop", "Cancel")
                    .disabled(handles.is_empty())
                    .on_click(cx.listener(|sheet, _, _, cx| sheet.dismiss(cx))),
            ),
            Phase::Done(report) => {
                let reveal = report.files.first().cloned();
                div()
                    .flex()
                    .gap_2()
                    .when_some(reveal, |row, file| {
                        row.child(
                            Button::new("export-reveal", "Show in Finder")
                                .on_click(move |_, _, cx| cx.reveal_path(&file)),
                        )
                    })
                    .child(
                        Button::new("export-done", "Done")
                            .primary()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ExportClosed))),
                    )
            }
            _ => div()
                .flex()
                .gap_2()
                .child(
                    Button::new("export-back", "Back")
                        .on_click(cx.listener(|sheet, _, _, cx| sheet.back(cx))),
                )
                .child(
                    Button::new("export-close", "Close")
                        .primary()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ExportClosed))),
                ),
        };

        div()
            .size_full()
            .p_6()
            .flex()
            .flex_col()
            .justify_center()
            .gap_2()
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(heading),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(detail),
            )
            .child(div().pt_4().flex().justify_end().child(buttons))
            .into_any_element()
    }
}

impl Render for ExportSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let content = match self.phase {
            Phase::Choosing | Phase::Asking { .. } => self.choosing(theme, cx),
            _ => self.status(theme, cx),
        };
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|sheet, _: &Dismiss, _, cx| sheet.dismiss(cx)))
            .on_action(cx.listener(|sheet, _: &Confirm, _, cx| sheet.confirm(cx)))
            .w(px(760.0))
            .h(px(480.0))
            .flex()
            .flex_col()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(10.0))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(44.0))
                    .px_4()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(format!("Export from {}", self.database)),
                    )
                    .child(
                        IconButton::new("export-dismiss", IconKind::XMark, "Close")
                            .shortcut("Esc")
                            .on_click(cx.listener(|sheet, _, _, cx| sheet.dismiss(cx))),
                    ),
            )
            .child(div().flex_1().min_h(px(0.0)).child(content))
    }
}

fn section(title: &'static str, theme: Theme) -> impl IntoElement {
    div()
        .pt_2()
        .px_1()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_subtle)
        .child(title)
}

fn note(text: &'static str, theme: Theme) -> impl IntoElement {
    div()
        .text_size(px(11.0))
        .text_color(theme.text_muted)
        .child(text)
}

type Choose = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

/// A label and a row of mutually exclusive choices.
fn choice_row<const N: usize, F>(
    label: &'static str,
    choices: [(String, bool, F); N],
    theme: Theme,
) -> impl IntoElement
where
    F: Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
{
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .w(px(110.0))
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(theme.text)
                .child(label),
        )
        .child(
            div()
                .flex()
                .p(px(2.0))
                .gap(px(2.0))
                .rounded(px(6.0))
                .bg(theme.surface_muted)
                .border_1()
                .border_color(theme.border)
                .children(choices.into_iter().enumerate().map(
                    move |(index, (text, selected, on_click))| {
                        let on_click: Choose = Box::new(on_click);
                        div()
                            .id(SharedString::from(format!("{label}-{index}")))
                            .h(px(22.0))
                            .px_3()
                            .flex()
                            .items_center()
                            .rounded(px(4.0))
                            .text_size(px(12.0))
                            .cursor_pointer()
                            .tab_index(0)
                            .focus(move |style| style.border_1().border_color(theme.focus_ring))
                            .when(selected, |choice| {
                                choice.bg(theme.surface).text_color(theme.text)
                            })
                            .when(!selected, |choice| choice.text_color(theme.text_muted))
                            .on_click(move |event, window, cx| on_click(event, window, cx))
                            .child(text)
                    },
                )),
        )
}

/// Where the save panel starts: Downloads, else home.
fn default_folder() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default();
    let downloads = home.join("Downloads");
    if downloads.is_dir() {
        downloads
    } else {
        home
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn credential_redaction_is_opt_in(cx: &mut gpui::TestAppContext) {
        let (sheet, cx) = cx.add_window_view(|_, cx| {
            ExportSheet::new(
                Connection::unconnected(),
                "app".into(),
                None,
                vec![],
                false,
                cx,
            )
        });
        cx.update(|window, cx| {
            window.activate_window();
            assert!(!sheet.read(cx).options.redact_credentials);
        });
        cx.run_until_parked();
        let toggle = cx
            .debug_bounds("export-redact")
            .expect("redaction checkbox");
        cx.simulate_click(toggle.center(), gpui::Modifiers::none());
        cx.update(|_, cx| assert!(sheet.read(cx).options.redact_credentials));
    }

    #[gpui::test]
    fn full_query_export_is_opt_in(cx: &mut gpui::TestAppContext) {
        let current = CurrentView {
            label: "Query 1".into(),
            detail: "First row".into(),
            item: Item::Rows {
                source: Source::rows("Query 1"),
                rows: db::RowSet {
                    columns: vec![],
                    rows: vec![],
                    truncated: true,
                },
            },
            export_sql: Some("select 1 union all select 2".into()),
        };
        let (sheet, cx) = cx.add_window_view(|_, cx| {
            ExportSheet::new(
                Connection::unconnected(),
                "app".into(),
                Some(current),
                vec![],
                false,
                cx,
            )
        });
        cx.update(|window, cx| {
            window.activate_window();
            assert!(matches!(
                sheet.read(cx).items().as_slice(),
                [Item::Rows { .. }]
            ));
        });
        cx.run_until_parked();
        let toggle = cx.debug_bounds("export-rerun").expect("re-run checkbox");
        cx.simulate_click(toggle.center(), gpui::Modifiers::none());
        cx.update(|_, cx| {
            assert!(matches!(sheet.read(cx).items().as_slice(),
                [Item::Query { sql, .. }] if sql == "select 1 union all select 2"));
        });
    }

    #[test]
    fn one_table_gets_its_own_name_and_several_csvs_a_folder() {
        let one = [Source::new("public", "orders")];
        let two = [Source::new("public", "orders"), Source::new("hr", "staff")];
        assert_eq!(
            plan(Format::Csv, &one, "app"),
            Plan::File("orders.csv".into())
        );
        assert_eq!(
            plan(Format::Xlsx, &one, "app"),
            Plan::File("orders.xlsx".into())
        );
        assert_eq!(plan(Format::Csv, &two, "app"), Plan::Folder);
        assert_eq!(
            plan(Format::Json, &two, "app"),
            Plan::File("app.json".into())
        );
        assert_eq!(plan(Format::Sql, &two, "a/b"), Plan::File("a_b.sql".into()));
        assert_eq!(
            plan(Format::Csv, &[Source::rows("Query 2")], "app"),
            Plan::File("Query 2.csv".into())
        );
    }

    #[test]
    fn counts_read_naturally() {
        assert_eq!(rows_and_tables(1, 1), "1 row");
        assert_eq!(rows_and_tables(12_345, 1), "12,345 rows");
        assert_eq!(rows_and_tables(40, 3), "40 rows from 3 tables");
    }
}
