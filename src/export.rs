//! Exporting rows to files (design.md §9): CSV, JSON, SQL inserts, and XLSX.
//!
//! An [`Exporter`] takes tables one after another — `begin`, `row` for each
//! row, `end` — and writes them as they arrive, so a table of any size streams
//! from the server to disk without being held in memory. XLSX worksheets use
//! the writer's constant-memory mode for the same reason.
//!
//! Files are written beside their final name (`.part`) and renamed into place
//! by [`Exporter::finish`], so a cancelled or failed export never leaves a
//! half-written file under the name the person chose; [`Exporter::abort`]
//! removes the partial files.
//!
//! Where things go: CSV writes one file for one table, or one file per table
//! into a folder; JSON, SQL and XLSX always write one file.
//!
//! Values arrive as text from each engine. Column types decide how they are
//! written where the format has types: numbers and booleans as JSON numbers
//! and booleans (and spreadsheet numbers), `json`/`jsonb` embedded as JSON.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use rust_xlsxwriter::{Format as CellFormat, Workbook, Worksheet};

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::db::{
    mysql, quote_ident, Column, Condition, Connection, DbError, Engine, ReadCancellation, RowSet,
    RowSink, Sort,
};

/// Excel's row limit, the header row included.
pub const XLSX_MAX_ROWS: u32 = 1_048_576;
/// Excel's limit on the text in one cell.
pub const XLSX_MAX_CELL_CHARS: usize = 32_767;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Csv,
    Json,
    Sql,
    Xlsx,
}

impl Format {
    pub const ALL: [Self; 4] = [Self::Csv, Self::Json, Self::Sql, Self::Xlsx];

    pub fn label(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Json => "JSON",
            Self::Sql => "SQL",
            Self::Xlsx => "XLSX",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Sql => "sql",
            Self::Xlsx => "xlsx",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delimiter {
    #[default]
    Comma,
    Tab,
    Semicolon,
}

impl Delimiter {
    pub const ALL: [Self; 3] = [Self::Comma, Self::Tab, Self::Semicolon];

    pub fn label(self) -> &'static str {
        match self {
            Self::Comma => "Comma",
            Self::Tab => "Tab",
            Self::Semicolon => "Semicolon",
        }
    }

    pub(crate) fn byte(self) -> u8 {
        match self {
            Self::Comma => b',',
            Self::Tab => b'\t',
            Self::Semicolon => b';',
        }
    }
}

/// The choices the sheet offers. Each format reads the ones that apply to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Replace credential-like columns with NULL and omit SQL definitions.
    pub redact_credentials: bool,
    /// CSV and XLSX: a first row of column names.
    pub header: bool,
    /// CSV.
    pub delimiter: Delimiter,
    /// CSV: NULL as the word `NULL` rather than an empty field.
    pub null_as_word: bool,
    /// JSON: one key per line rather than one row per line.
    pub pretty: bool,
    /// SQL: include the definition of each source table, never query results.
    pub include_create_table: bool,
    /// SQL: rows per `INSERT` statement.
    pub rows_per_insert: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            redact_credentials: false,
            header: true,
            delimiter: Delimiter::Comma,
            null_as_word: false,
            pretty: false,
            include_create_table: false,
            rows_per_insert: 100,
        }
    }
}

/// A table being exported: where it came from, for names in the output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub schema: String,
    pub table: String,
}

impl Source {
    pub fn new(schema: impl Into<String>, table: impl Into<String>) -> Self {
        Self {
            schema: schema.into(),
            table: table.into(),
        }
    }

    /// Rows that aren't a table's, such as a query's results: no schema.
    pub fn rows(name: impl Into<String>) -> Self {
        Self::new("", name)
    }

    /// `schema.table`, for JSON keys and file names; just the name without a schema.
    pub fn qualified(&self) -> String {
        if self.schema.is_empty() {
            self.table.clone()
        } else {
            format!("{}.{}", self.schema, self.table)
        }
    }

    /// The `INSERT` target.
    fn sql_name(&self, mysql: bool) -> String {
        // SHOW CREATE TABLE targets the selected database, not the source database.
        if mysql {
            mysql::quote(&self.table)
        } else if self.schema.is_empty() {
            quote_ident(&self.table)
        } else {
            format!("{}.{}", quote_ident(&self.schema), quote_ident(&self.table))
        }
    }
}

/// What finished: per table, rows written and whether any were left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub tables: Vec<TableReport>,
    /// Matching columns across all sources, including empty tables.
    pub redacted_columns: usize,
    /// The files written, in order.
    pub files: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableReport {
    pub source: Source,
    pub rows: u64,
    /// Rows past XLSX's limit that weren't written.
    pub skipped: u64,
}

impl Report {
    pub fn rows(&self) -> u64 {
        self.tables.iter().map(|table| table.rows).sum()
    }

    pub fn skipped(&self) -> u64 {
        self.tables.iter().map(|table| table.skipped).sum()
    }
}

/// How a column's values are written where the format has types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Number,
    Bool,
    Json,
    Text,
}

fn kind(column: &Column) -> Kind {
    match column.type_name.as_str() {
        "int2" | "int4" | "int8" | "float4" | "float8" | "numeric" | "oid" => Kind::Number,
        "bool" => Kind::Bool,
        "json" | "jsonb" => Kind::Json,
        _ => Kind::Text,
    }
}

/// `true` / `false` from PostgreSQL's text forms (`t`, `true`, …).
fn boolean(text: &str) -> Option<bool> {
    match text {
        "t" | "true" => Some(true),
        "f" | "false" => Some(false),
        _ => None,
    }
}

/// Text that is a JSON number, written as is so no digits are lost
/// (`NaN`, `Infinity` and the like are not).
fn json_number(text: &str) -> bool {
    serde_json::from_str::<serde_json::Number>(text).is_ok()
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).expect("strings always serialize")
}

/// A CSV field, quoted when it must be. An empty string is quoted (`""`) so
/// it differs from NULL's empty field.
pub fn csv_field(value: Option<&str>, delimiter: Delimiter, null_as_word: bool) -> String {
    let Some(text) = value else {
        return if null_as_word { "NULL" } else { "" }.to_string();
    };
    let delimiter = delimiter.byte() as char;
    let needs_quotes = text.is_empty()
        || (null_as_word && text == "NULL")
        || text.contains([delimiter, '"', '\n', '\r']);
    if needs_quotes {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// A value in an `INSERT`: NULL, a bare number or boolean, otherwise a quoted
/// string literal that PostgreSQL's input function turns back into the value.
pub fn sql_literal(value: Option<&str>, column: &Column) -> String {
    let Some(text) = value else {
        return "NULL".to_string();
    };
    match kind(column) {
        Kind::Number if json_number(text) => text.to_string(),
        Kind::Bool => match boolean(text) {
            Some(true) => "true".to_string(),
            Some(false) => "false".to_string(),
            None => format!("'{}'", text.replace('\'', "''")),
        },
        _ => format!("'{}'", text.replace('\'', "''")),
    }
}

fn mysql_literal(value: Option<&str>, column: &Column) -> Result<String, String> {
    let Some(text) = value else {
        return Ok("NULL".into());
    };
    match column.type_name.as_str() {
        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" => {
            // Both the table and query readers display bytes in this exact form.
            if text
                .strip_prefix("x'")
                .and_then(|s| s.strip_suffix('\''))
                .is_some_and(|hex| hex.len() % 2 == 0 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Ok(text.into());
            }
            return Err(format!("Invalid binary value in {}", column.name));
        }
        "geometry" | "point" | "linestring" | "polygon" | "multipoint" | "multilinestring"
        | "multipolygon" | "geometrycollection" | "geomcollection" => {
            return Err(format!(
                "SQL export cannot preserve spatial column {}",
                column.name
            ));
        }
        "int" | "integer" | "tinyint" | "smallint" | "mediumint" | "bigint" | "decimal"
        | "float" | "double" | "bit"
            if json_number(text) =>
        {
            return Ok(text.into())
        }
        _ => {}
    }
    // Backslash escaping depends on NO_BACKSLASH_ESCAPES. Encode only affected
    // strings and control characters so ordinary text remains readable.
    if text.contains('\\') || text.chars().any(char::is_control) {
        use std::fmt::Write;
        let mut sql = String::from("CONVERT(X'");
        for byte in text.as_bytes() {
            write!(sql, "{byte:02X}").unwrap();
        }
        sql.push_str("' USING utf8mb4)");
        return Ok(sql);
    }
    Ok(format!("'{}'", text.replace('\'', "''")))
}

/// A value in JSON output.
pub fn json_value(value: Option<&str>, column: &Column) -> String {
    let Some(text) = value else {
        return "null".to_string();
    };
    match kind(column) {
        Kind::Number if json_number(text) => text.to_string(),
        Kind::Bool => boolean(text).map_or_else(|| json_string(text), |b| b.to_string()),
        // PostgreSQL only stores valid JSON in these; check anyway, cheaply,
        // since a broken value would break the whole file.
        Kind::Json if serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok() => {
            text.to_string()
        }
        _ => json_string(text),
    }
}

/// A worksheet name Excel accepts: no `[]:*?/\`, at most 31 characters, not
/// already used (case doesn't count).
pub fn sheet_name(wanted: &str, used: &[String]) -> String {
    let cleaned: String = wanted
        .chars()
        .map(|c| if "[]:*?/\\".contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim_matches('\'');
    let base = if cleaned.is_empty() { "Sheet" } else { cleaned };
    let taken = |name: &str| used.iter().any(|used| used.eq_ignore_ascii_case(name));
    let fit = |name: &str, room: usize| name.chars().take(room).collect::<String>();
    let first = fit(base, 31);
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|n| {
            let suffix = format!(" ({n})");
            format!("{}{suffix}", fit(base, 31 - suffix.len()))
        })
        .find(|name| !taken(name))
        .expect("some suffix is free")
}

/// Where an export goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    File(PathBuf),
    /// CSV with several tables: `<folder>/<schema>.<table>.csv` each.
    Folder(PathBuf),
}

/// The name a file is written under until the export finishes.
fn partial(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    path.with_file_name(name)
}

fn io_error(error: io::Error) -> String {
    format!("Couldn't write the file: {error}")
}

fn xlsx_error(error: rust_xlsxwriter::XlsxError) -> String {
    format!("Couldn't write the spreadsheet: {error}")
}

/// Writes tables in one format to a destination.
pub struct Exporter {
    format: Format,
    engine: Engine,
    generated: Vec<String>,
    /// How many tables will be written; JSON nests several under their names.
    expected_tables: usize,
    options: Options,
    destination: Destination,
    /// `(partial, final)` names of the files written so far.
    files: Vec<(PathBuf, PathBuf)>,
    report: Report,
    out: Option<BufWriter<File>>,
    workbook: Option<(Workbook, Vec<String>)>,
    /// The table being written.
    current: Option<Current>,
}

// Match output names (including aliases), never scan or log cell contents.
fn credential_column(name: &str) -> bool {
    let compact = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "apikey",
        "privatekey",
        "accesskey",
        "credential",
        "sessionid",
        "authorization",
    ]
    .iter()
    .any(|part| compact.contains(part))
        || compact == "pwd"
}

struct Current {
    redacted: Vec<bool>,
    source: Source,
    columns: Vec<Column>,
    rows: u64,
    skipped: u64,
    /// SQL: rows in the open `INSERT`.
    pending: usize,
}

impl Exporter {
    /// `tables` is how many tables will follow.
    pub fn new(format: Format, options: Options, destination: Destination, tables: usize) -> Self {
        Self {
            format,
            engine: Engine::Postgres,
            generated: Vec::new(),
            expected_tables: tables,
            options,
            destination,
            files: Vec::new(),
            report: Report::default(),
            out: None,
            workbook: None,
            current: None,
        }
    }

    /// Opens `path` (written as its `.part` until `finish`).
    fn open(&mut self, path: PathBuf) -> Result<(), String> {
        let temporary = partial(&path);
        let file = File::create(&temporary).map_err(io_error)?;
        self.files.push((temporary, path));
        self.out = Some(BufWriter::new(file));
        Ok(())
    }

    fn write(&mut self, text: &str) -> Result<(), String> {
        let out = self.out.as_mut().expect("a file is open");
        out.write_all(text.as_bytes()).map_err(io_error)
    }

    /// Starts `source`, whose rows have `columns`.
    pub fn begin(&mut self, source: Source, columns: &[Column]) -> Result<(), String> {
        let first = self.report.tables.is_empty();
        match (self.format, &self.destination) {
            (Format::Csv, Destination::Folder(folder)) => {
                let path = folder.join(format!("{}.csv", file_safe(&source.qualified())));
                self.open(path)?;
            }
            (Format::Xlsx, Destination::File(path)) => {
                if first {
                    self.files.push((partial(path), path.clone()));
                    let mut workbook = Workbook::new();
                    if let Some(dir) = path.parent() {
                        // Constant-memory sheets spill to temporary files; keep
                        // them on the same disk as the export.
                        let _ = workbook.set_tempdir(dir);
                    }
                    self.workbook = Some((workbook, Vec::new()));
                }
            }
            (Format::Csv, Destination::File(_)) if !first => {
                return Err("Several tables in CSV go into a folder, one file each.".to_string());
            }
            (_, Destination::File(path)) if first => {
                let path = path.clone();
                self.open(path)?;
            }
            (_, Destination::File(_)) => {}
            (_, Destination::Folder(_)) => {
                return Err("Only CSV exports into a folder.".to_string());
            }
        }

        match self.format {
            Format::Csv => {
                if self.options.header {
                    let line = columns
                        .iter()
                        .map(|c| csv_field(Some(&c.name), self.options.delimiter, false))
                        .collect::<Vec<_>>()
                        .join(&(self.options.delimiter.byte() as char).to_string());
                    self.write(&format!("{line}\n"))?;
                }
            }
            Format::Json => {
                let several = self.several();
                let opening = match (several, first) {
                    (false, _) => "[".to_string(),
                    (true, true) => format!("{{\n  {}: [", json_string(&source.qualified())),
                    (true, false) => format!(",\n  {}: [", json_string(&source.qualified())),
                };
                self.write(&opening)?;
            }
            Format::Sql => {
                if first {
                    self.write("-- Exported by DB Connect\n")?;
                    match self.engine {
                        Engine::Postgres => {
                            self.write("SET standard_conforming_strings = on;\n")?
                        }
                        Engine::MySql | Engine::MariaDb => self.write("SET NAMES utf8mb4;\n")?,
                        _ => {}
                    }
                }
                self.write(&format!(
                    "\n-- {}\n",
                    source.qualified().replace(['\r', '\n'], " ")
                ))?;
            }
            Format::Xlsx => {
                let (workbook, used) = self.workbook.as_mut().expect("the workbook is open");
                let name = sheet_name(&source.qualified(), used);
                used.push(name.clone());
                let sheet = workbook
                    .add_worksheet_with_constant_memory()
                    .map_err(xlsx_error)?;
                sheet.set_name(&name).map_err(xlsx_error)?;
                if self.options.header {
                    let bold = CellFormat::new().set_bold();
                    for (index, column) in columns.iter().enumerate() {
                        sheet
                            .write_string_with_format(0, col(index)?, &column.name, &bold)
                            .map_err(xlsx_error)?;
                    }
                    sheet.set_freeze_panes(1, 0).map_err(xlsx_error)?;
                }
            }
        }

        let redacted: Vec<_> = columns
            .iter()
            .map(|column| self.options.redact_credentials && credential_column(&column.name))
            .collect();
        self.report.redacted_columns += redacted.iter().filter(|&&masked| masked).count();
        self.current = Some(Current {
            redacted,
            source,
            columns: columns.to_vec(),
            rows: 0,
            skipped: 0,
            pending: 0,
        });
        Ok(())
    }

    async fn prepare_table(
        &mut self,
        connection: &Connection,
        source: &Source,
    ) -> Result<Option<String>, DbError> {
        if self.format != Format::Sql {
            return Ok(None);
        }
        self.generated = connection
            .mysql_generated_columns(&source.schema, &source.table)
            .await?;
        if self.options.include_create_table && !self.options.redact_credentials {
            return connection
                .export_definition(&source.schema, &source.table)
                .await
                .map(Some);
        }
        Ok(None)
    }

    /// Several tables in one JSON file make an object keyed by table.
    fn several(&self) -> bool {
        self.expected_tables > 1
    }

    /// One row of the current table.
    pub fn row(&mut self, values: &[Option<String>]) -> Result<(), String> {
        let mut current = self.current.take().expect("a table was begun");
        let result = self.write_row(&mut current, values);
        self.current = Some(current);
        result
    }

    fn write_row(
        &mut self,
        current: &mut Current,
        values: &[Option<String>],
    ) -> Result<(), String> {
        let options = self.options;
        let values =
            values.iter().zip(&current.redacted).map(
                |(value, &masked)| {
                    if masked {
                        None
                    } else {
                        value.as_deref()
                    }
                },
            );
        match self.format {
            Format::Csv => {
                let delimiter = (options.delimiter.byte() as char).to_string();
                let line = values
                    .map(|value| csv_field(value, options.delimiter, options.null_as_word))
                    .collect::<Vec<_>>()
                    .join(&delimiter);
                self.write(&format!("{line}\n"))?;
            }
            Format::Json => {
                let indent = if self.several() { "    " } else { "  " };
                let fields = current
                    .columns
                    .iter()
                    .zip(values)
                    .map(|(column, value)| {
                        format!(
                            "{}: {}",
                            json_string(&column.name),
                            json_value(value, column)
                        )
                    })
                    .collect::<Vec<_>>();
                let object = if options.pretty {
                    let inner = format!(",\n{indent}  ");
                    format!("{{\n{indent}  {}\n{indent}}}", fields.join(&inner))
                } else {
                    format!("{{{}}}", fields.join(", "))
                };
                let separator = if current.rows == 0 { "" } else { "," };
                self.write(&format!("{separator}\n{indent}{object}"))?;
            }
            Format::Sql => {
                let mysql = matches!(self.engine, Engine::MySql | Engine::MariaDb);
                let tuple = format!(
                    "({})",
                    current
                        .columns
                        .iter()
                        .zip(values)
                        .map(|(column, value)| {
                            if !mysql {
                                Ok(sql_literal(value, column))
                            } else if self.generated.contains(&column.name) {
                                Ok("DEFAULT".into())
                            } else {
                                mysql_literal(value, column)
                            }
                        })
                        .collect::<Result<Vec<_>, String>>()?
                        .join(", ")
                );
                let text = if current.pending == 0 {
                    let names = current
                        .columns
                        .iter()
                        .map(|column| {
                            if mysql {
                                mysql::quote(&column.name)
                            } else {
                                quote_ident(&column.name)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!(
                        "INSERT INTO {} ({names}) VALUES\n  {tuple}",
                        current.source.sql_name(mysql)
                    )
                } else {
                    format!(",\n  {tuple}")
                };
                self.write(&text)?;
                current.pending += 1;
                if current.pending >= options.rows_per_insert.max(1) {
                    self.write(";\n")?;
                    current.pending = 0;
                }
            }
            Format::Xlsx => {
                let header = u32::from(options.header);
                let row = u32::try_from(current.rows)
                    .ok()
                    .and_then(|rows| rows.checked_add(header))
                    .filter(|row| *row < XLSX_MAX_ROWS);
                let Some(row) = row else {
                    current.skipped += 1;
                    return Ok(());
                };
                let (workbook, _) = self.workbook.as_mut().expect("the workbook is open");
                let sheet = workbook
                    .worksheets_mut()
                    .last_mut()
                    .expect("a sheet was added");
                for (index, (column, value)) in current.columns.iter().zip(values).enumerate() {
                    if let Some(text) = value {
                        write_cell(sheet, row, col(index)?, text, kind(column))?;
                    }
                }
            }
        }
        current.rows += 1;
        Ok(())
    }

    /// Ends the current table.
    pub fn end(&mut self) -> Result<(), String> {
        let current = self.current.take().expect("a table was begun");
        match self.format {
            Format::Csv => {
                if matches!(self.destination, Destination::Folder(_)) {
                    self.close()?;
                }
            }
            Format::Json => {
                let indent = if self.several() { "  " } else { "" };
                let close = if current.rows == 0 { "]" } else { "\n" };
                let close = if current.rows == 0 {
                    close.to_string()
                } else {
                    format!("{close}{indent}]")
                };
                self.write(&close)?;
            }
            Format::Sql => {
                if current.pending > 0 {
                    self.write(";\n")?;
                }
            }
            Format::Xlsx => {}
        }
        self.report.tables.push(TableReport {
            source: current.source,
            rows: current.rows,
            skipped: current.skipped,
        });
        Ok(())
    }

    fn close(&mut self) -> Result<(), String> {
        if let Some(mut out) = self.out.take() {
            out.flush().map_err(io_error)?;
            out.into_inner()
                .map_err(|error| io_error(error.into_error()))?
                .sync_all()
                .map_err(io_error)?;
        }
        Ok(())
    }

    /// Writes what remains and moves every file to its final name.
    pub fn finish(mut self) -> Result<Report, String> {
        match self.format {
            Format::Json if self.several() => self.write("\n}\n")?,
            Format::Json => self.write("\n")?,
            _ => {}
        }
        if let Some((mut workbook, _)) = self.workbook.take() {
            let (temporary, _) = self.files.first().expect("the workbook has a file");
            workbook.save(temporary).map_err(xlsx_error)?;
        }
        self.close()?;
        for (temporary, path) in &self.files {
            fs::rename(temporary, path).map_err(io_error)?;
        }
        self.report.files = self.files.iter().map(|(_, path)| path.clone()).collect();
        Ok(self.report)
    }

    /// Stops, removing every partial file. Files from earlier exports, and
    /// anything already under the final names, are left alone.
    pub fn abort(mut self) {
        self.out = None;
        self.workbook = None;
        for (temporary, _) in &self.files {
            let _ = fs::remove_file(temporary);
        }
    }
}

/// One thing to export.
#[derive(Clone, Debug)]
pub enum Item {
    /// Every row of a table that meets the conditions, in the sort's order,
    /// read from the server as the export goes.
    Table {
        source: Source,
        conditions: Vec<Condition>,
        sort: Option<Sort>,
    },
    /// Explicitly re-run a SELECT without the editor's row cap.
    Query { source: Source, sql: String },
    /// Rows already in hand, such as a query's results.
    Rows { source: Source, rows: RowSet },
}

impl Item {
    pub fn source(&self) -> &Source {
        match self {
            Self::Table { source, .. } | Self::Query { source, .. } | Self::Rows { source, .. } => {
                source
            }
        }
    }
}

/// How far an export has got, for the sheet to show while it runs.
#[derive(Debug, Default)]
pub struct Progress {
    /// Rows written so far, every table together.
    pub rows: AtomicU64,
    /// The table being written, counting from 0.
    pub table: AtomicUsize,
}

/// Why an export stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    Failed(String),
}

struct Sink<'a> {
    exporter: &'a mut Exporter,
    definition: Option<String>,
    source: Source,
    progress: &'a Progress,
}

impl RowSink for Sink<'_> {
    fn columns(&mut self, columns: &[Column]) -> Result<(), String> {
        self.exporter.begin(self.source.clone(), columns)?;
        if let Some(sql) = &self.definition {
            self.exporter.write(sql)?;
            self.exporter.write("\n")?;
        }
        Ok(())
    }

    fn row(&mut self, values: &[Option<String>]) -> Result<(), String> {
        self.exporter.row(values)?;
        self.progress.rows.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

/// Exports `items` in order. Run it on the database runtime: tables stream
/// from the server. `cancellations` holds one per item; dropping their handles
/// stops the export, and partial files are removed.
pub async fn run(
    connection: Connection,
    items: Vec<Item>,
    cancellations: Vec<ReadCancellation>,
    format: Format,
    options: Options,
    destination: Destination,
    progress: Arc<Progress>,
) -> Result<Report, Failure> {
    let mut exporter = Exporter::new(format, options, destination, items.len());
    exporter.engine = connection.engine();
    let mut outcome = Ok(());
    for (index, (item, cancellation)) in items.into_iter().zip(cancellations).enumerate() {
        progress.table.store(index, Ordering::Relaxed);
        exporter.generated.clear();
        outcome = match item {
            Item::Table {
                source,
                conditions,
                sort,
            } => {
                let definition = match exporter.prepare_table(&connection, &source).await {
                    Ok(sql) => sql,
                    Err(error) => {
                        outcome = Err(Failure::Failed(format!("{}: {error}", source.qualified())));
                        break;
                    }
                };
                let mut sink = Sink {
                    exporter: &mut exporter,
                    definition,
                    source: source.clone(),
                    progress: &progress,
                };
                connection
                    .export_rows(
                        &source.schema,
                        &source.table,
                        &conditions,
                        sort.as_ref(),
                        cancellation,
                        &mut sink,
                    )
                    .await
                    .map(|_| ())
                    .map_err(|error| match error {
                        DbError::Cancelled => Failure::Cancelled,
                        DbError::Failed(message) => {
                            Failure::Failed(format!("{}: {message}", source.qualified()))
                        }
                        other => Failure::Failed(format!("{}: {other}", source.qualified())),
                    })
            }
            Item::Query { source, sql } => {
                let mut sink = Sink {
                    exporter: &mut exporter,
                    definition: None,
                    source,
                    progress: &progress,
                };
                connection
                    .export_query(&sql, cancellation, &mut sink)
                    .await
                    .map_err(|error| match error {
                        DbError::Cancelled => Failure::Cancelled,
                        DbError::Failed(message) => Failure::Failed(message),
                        other => Failure::Failed(other.to_string()),
                    })
            }
            Item::Rows { source, rows } => {
                let mut sink = Sink {
                    exporter: &mut exporter,
                    definition: None,
                    source,
                    progress: &progress,
                };
                let written = sink
                    .columns(&rows.columns)
                    .and_then(|()| rows.rows.iter().try_for_each(|row| sink.row(row)));
                written.map_err(Failure::Failed)
            }
        }
        .and_then(|()| exporter.end().map_err(Failure::Failed));
        if outcome.is_err() {
            break;
        }
    }
    match outcome {
        Ok(()) => exporter.finish().map_err(Failure::Failed),
        Err(failure) => {
            exporter.abort();
            Err(failure)
        }
    }
}

fn col(index: usize) -> Result<u16, String> {
    u16::try_from(index).map_err(|_| "Too many columns for a spreadsheet.".to_string())
}

fn write_cell(
    sheet: &mut Worksheet,
    row: u32,
    col: u16,
    text: &str,
    kind: Kind,
) -> Result<(), String> {
    let number = (kind == Kind::Number)
        .then(|| text.parse::<f64>().ok())
        .flatten()
        .filter(|number| number.is_finite());
    let result = match (number, kind) {
        (Some(number), _) => sheet.write_number(row, col, number),
        (None, Kind::Bool) if boolean(text).is_some() => {
            sheet.write_boolean(row, col, boolean(text).unwrap_or_default())
        }
        _ => {
            let text: String = text.chars().take(XLSX_MAX_CELL_CHARS).collect();
            sheet.write_string(row, col, text)
        }
    };
    result.map(|_| ()).map_err(xlsx_error)
}

/// A file name from a table name: path separators and the like replaced.
pub fn file_safe(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, type_name: &str) -> Column {
        Column {
            name: name.into(),
            type_name: type_name.into(),
            sql_type: type_name.into(),
            primary_key: false,
        }
    }

    fn columns() -> Vec<Column> {
        vec![
            column("id", "int4"),
            column("note", "text"),
            column("paid", "bool"),
            column("meta", "jsonb"),
        ]
    }

    fn rows() -> Vec<Vec<Option<String>>> {
        vec![
            vec![
                Some("1".into()),
                Some("say \"hi\", ok".into()),
                Some("t".into()),
                Some(r#"{"a": [1, 2]}"#.into()),
            ],
            vec![
                Some("2".into()),
                Some(String::new()),
                Some("false".into()),
                None,
            ],
            vec![Some("3".into()), None, None, Some("null".into())],
        ]
    }

    fn export(
        format: Format,
        options: Options,
        destination: Destination,
        tables: &[&str],
    ) -> Report {
        let mut exporter = Exporter::new(format, options, destination, tables.len());
        for table in tables {
            exporter
                .begin(Source::new("public", *table), &columns())
                .unwrap();
            for row in rows() {
                exporter.row(&row).unwrap();
            }
            exporter.end().unwrap();
        }
        exporter.finish().unwrap()
    }

    #[test]
    fn csv_quotes_only_what_it_must_and_keeps_null_apart_from_empty() {
        let comma = Delimiter::Comma;
        assert_eq!(csv_field(Some("plain"), comma, false), "plain");
        assert_eq!(csv_field(Some("a,b"), comma, false), "\"a,b\"");
        assert_eq!(
            csv_field(Some("say \"hi\""), comma, false),
            "\"say \"\"hi\"\"\""
        );
        assert_eq!(
            csv_field(Some("two\nlines"), comma, false),
            "\"two\nlines\""
        );
        assert_eq!(csv_field(Some(""), comma, false), "\"\"");
        assert_eq!(csv_field(None, comma, false), "");
        assert_eq!(csv_field(None, comma, true), "NULL");
        // The word NULL as text is quoted when NULL is written as the word.
        assert_eq!(csv_field(Some("NULL"), comma, true), "\"NULL\"");
        assert_eq!(csv_field(Some("a,b"), Delimiter::Tab, false), "a,b");
    }

    #[test]
    fn mysql_literals_distinguish_binary_from_text_and_reject_invalid_bytes() {
        let blob = column("payload", "blob");
        assert_eq!(mysql_literal(Some("x'00FF'"), &blob).unwrap(), "x'00FF'");
        assert_eq!(
            mysql_literal(Some("x'00FF'"), &column("label", "text")).unwrap(),
            "'x''00FF'''"
        );
        for bad in ["x'0'", "x'GG'", "x'00'); DELETE FROM t; -- '"] {
            assert!(mysql_literal(Some(bad), &blob).is_err());
        }
        assert!(mysql_literal(Some("POINT(1 2)"), &column("shape", "point")).is_err());
    }

    #[test]
    fn sql_literals_round_trip_through_postgres_input() {
        let int = column("n", "numeric");
        assert_eq!(sql_literal(Some("12.50"), &int), "12.50");
        assert_eq!(sql_literal(Some("NaN"), &int), "'NaN'");
        assert_eq!(sql_literal(None, &int), "NULL");
        assert_eq!(sql_literal(Some("t"), &column("b", "bool")), "true");
        assert_eq!(sql_literal(Some("it's"), &column("s", "text")), "'it''s'");
        assert_eq!(sql_literal(Some("{1,2}"), &column("a", "_int4")), "'{1,2}'");
    }

    #[test]
    fn json_values_keep_their_types_and_every_digit() {
        let big = "123456789012345678901234567890";
        assert_eq!(json_value(Some(big), &column("n", "numeric")), big);
        assert_eq!(
            json_value(Some("Infinity"), &column("n", "float8")),
            "\"Infinity\""
        );
        assert_eq!(json_value(Some("f"), &column("b", "bool")), "false");
        assert_eq!(json_value(Some("[1]"), &column("j", "json")), "[1]");
        assert_eq!(json_value(Some("[1"), &column("j", "json")), "\"[1\"");
        assert_eq!(json_value(Some("42"), &column("t", "text")), "\"42\"");
        assert_eq!(json_value(None, &column("t", "text")), "null");
    }

    #[test]
    fn sheet_names_follow_excels_rules() {
        assert_eq!(sheet_name("public.orders", &[]), "public.orders");
        assert_eq!(sheet_name("a/b:c", &[]), "a_b_c");
        let long = "x".repeat(40);
        assert_eq!(sheet_name(&long, &[]).chars().count(), 31);
        let used = vec!["public.orders".to_string()];
        assert_eq!(sheet_name("PUBLIC.ORDERS", &used), "PUBLIC.ORDERS (2)");
        let used = vec!["x".repeat(31)];
        let second = sheet_name(&long, &used);
        assert_eq!(second.chars().count(), 31);
        assert!(second.ends_with(" (2)"));
    }

    #[test]
    fn one_table_to_csv() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orders.csv");
        let report = export(
            Format::Csv,
            Options::default(),
            Destination::File(path.clone()),
            &["orders"],
        );
        assert_eq!(report.rows(), 3);
        assert_eq!(report.files, std::slice::from_ref(&path));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "id,note,paid,meta\n\
             1,\"say \"\"hi\"\", ok\",t,\"{\"\"a\"\": [1, 2]}\"\n\
             2,\"\",false,\n\
             3,,,null\n"
        );
        // Nothing is left behind under the partial name.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn several_tables_to_csv_make_one_file_each() {
        let dir = tempfile::tempdir().unwrap();
        let options = Options {
            header: false,
            delimiter: Delimiter::Semicolon,
            ..Options::default()
        };
        let report = export(
            Format::Csv,
            options,
            Destination::Folder(dir.path().into()),
            &["a", "b"],
        );
        assert_eq!(report.files.len(), 2);
        let a = fs::read_to_string(dir.path().join("public.a.csv")).unwrap();
        assert!(a.starts_with("1;\"say \"\"hi\"\", ok\";t;"), "{a}");
        assert!(dir.path().join("public.b.csv").exists());
    }

    #[test]
    fn json_is_typed_and_nests_several_tables() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one.json");
        export(
            Format::Json,
            Options::default(),
            Destination::File(one.clone()),
            &["a"],
        );
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&one).unwrap()).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!([
                {"id": 1, "note": "say \"hi\", ok", "paid": true, "meta": {"a": [1, 2]}},
                {"id": 2, "note": "", "paid": false, "meta": null},
                {"id": 3, "note": null, "paid": null, "meta": null}
            ])
        );

        for pretty in [false, true] {
            let both = dir.path().join(format!("both-{pretty}.json"));
            let options = Options {
                pretty,
                ..Options::default()
            };
            export(
                Format::Json,
                options,
                Destination::File(both.clone()),
                &["a", "b"],
            );
            let text = fs::read_to_string(&both).unwrap();
            let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(parsed["public.a"].as_array().unwrap().len(), 3);
            assert_eq!(parsed["public.b"][2]["id"], 3);
        }
    }

    #[test]
    fn an_empty_table_is_valid_json() {
        let dir = tempfile::tempdir().unwrap();
        for tables in [&["a"][..], &["a", "b"][..]] {
            let path = dir.path().join("empty.json");
            let mut exporter = Exporter::new(
                Format::Json,
                Options::default(),
                Destination::File(path.clone()),
                tables.len(),
            );
            for table in tables {
                exporter
                    .begin(Source::new("public", *table), &columns())
                    .unwrap();
                exporter.end().unwrap();
            }
            exporter.finish().unwrap();
            let parsed: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert!(parsed.is_array() || parsed["public.b"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn credential_redaction_is_opt_in_and_precedes_every_encoder() {
        use std::io::Read;
        let dir = tempfile::tempdir().unwrap();
        let columns = [
            column("id", "int4"),
            column("password_hash", "text"),
            column("accessToken", "json"),
            column("API-Key", "text"),
            column("client secret", "text"),
            column("private_key", "text"),
            column("public_key", "text"),
        ];
        let values = [
            "7",
            "secret-one",
            "\"secret-two\"",
            "secret-three",
            "secret-four",
            "secret-five",
            "visible",
        ]
        .map(|s| Some(s.to_string()));
        assert!(!Options::default().redact_credentials);
        for format in [Format::Csv, Format::Json, Format::Sql, Format::Xlsx] {
            let path = dir.path().join(format!("dump.{}", format.extension()));
            let options = Options {
                redact_credentials: true,
                ..Options::default()
            };
            let mut writer = Exporter::new(format, options, Destination::File(path.clone()), 1);
            writer.begin(Source::rows("result"), &columns).unwrap();
            writer.row(&values).unwrap();
            writer.end().unwrap();
            assert_eq!(writer.finish().unwrap().redacted_columns, 5);
            let text = if format == Format::Xlsx {
                let mut archive = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
                let mut xml = String::new();
                for i in 0..archive.len() {
                    let mut entry = archive.by_index(i).unwrap();
                    if entry.name().unwrap().ends_with(".xml") {
                        entry.read_to_string(&mut xml).unwrap();
                    }
                }
                xml
            } else {
                fs::read_to_string(path).unwrap()
            };
            assert!(!text.contains("secret-"), "{format:?}");
            assert!(text.contains("visible"));
            match format {
                Format::Csv => assert!(text.contains("7,,,,,,visible")),
                Format::Json => assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&text).unwrap()[0]["accessToken"],
                    serde_json::Value::Null
                ),
                Format::Sql => {
                    assert!(text.contains("(7, NULL, NULL, NULL, NULL, NULL, 'visible')"))
                }
                Format::Xlsx => assert!(!text.contains("r=\"B2\"")),
            }
        }
        assert_eq!(values[1].as_deref(), Some("secret-one"));
    }

    #[test]
    fn sql_batches_rows_into_inserts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dump.sql");
        let options = Options {
            rows_per_insert: 2,
            ..Options::default()
        };
        export(
            Format::Sql,
            options,
            Destination::File(path.clone()),
            &["orders"],
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("-- Exported by DB Connect\nSET standard_conforming_strings = on;\n")
        );
        assert!(text.contains(
            "INSERT INTO \"public\".\"orders\" (\"id\", \"note\", \"paid\", \"meta\") VALUES\n  \
             (1, 'say \"hi\", ok', true, '{\"a\": [1, 2]}'),\n  (2, '', false, NULL);\n"
        ));
        assert!(text.ends_with("VALUES\n  (3, NULL, NULL, 'null');\n"));
        assert_eq!(text.matches("INSERT INTO").count(), 2);
    }

    #[test]
    fn xlsx_writes_a_workbook_with_a_sheet_per_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.xlsx");
        let report = export(
            Format::Xlsx,
            Options::default(),
            Destination::File(path.clone()),
            &["a", "b"],
        );
        assert_eq!(report.rows(), 6);
        assert_eq!(report.skipped(), 0);
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"PK"), "an xlsx is a zip");
        assert!(!partial(&path).exists());
    }

    #[test]
    fn aborting_removes_the_partial_file_and_keeps_an_older_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orders.csv");
        fs::write(&path, "older export").unwrap();
        let mut exporter = Exporter::new(
            Format::Csv,
            Options::default(),
            Destination::File(path.clone()),
            1,
        );
        exporter
            .begin(Source::new("public", "orders"), &columns())
            .unwrap();
        exporter.row(&rows()[0]).unwrap();
        exporter.abort();
        assert_eq!(fs::read_to_string(&path).unwrap(), "older export");
        assert!(!partial(&path).exists());
    }

    #[test]
    fn file_names_lose_path_characters() {
        assert_eq!(file_safe("public.a/b"), "public.a_b");
        assert_eq!(file_safe("x:y"), "x_y");
    }
}
