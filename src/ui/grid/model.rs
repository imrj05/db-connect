//! The data grid's rules, kept free of GPUI so they can be tested: column
//! widths, how the selected cell moves, how a value is shown, and the footer's
//! wording.

use crate::export::{csv_field, Delimiter};

/// design.md §8: values are mono 13px. Menlo's advance at 13px is about 7.8px.
pub const CHAR_WIDTH: f32 = 7.8;

/// The grid's font size in points, set from Settings; widths are fitted for it.
static FONT_SIZE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(13);

pub fn set_font_size(points: u32) {
    FONT_SIZE.store(points.clamp(8, 24), std::sync::atomic::Ordering::Relaxed);
}

/// A character's advance at the grid's current font size.
fn char_width() -> f32 {
    CHAR_WIDTH * FONT_SIZE.load(std::sync::atomic::Ordering::Relaxed) as f32 / 13.0
}
/// Horizontal padding inside a cell, both sides together.
pub const CELL_PADDING: f32 = 24.0;
pub const MIN_COLUMN_WIDTH: f32 = 72.0;
/// Longer values truncate with an ellipsis; the full value is one click away.
pub const MAX_COLUMN_WIDTH: f32 = 320.0;
/// How many rows are sampled to size a column.
pub const WIDTH_SAMPLE_ROWS: usize = 200;
/// A column the person resized: narrower than a fitted one is fine (they
/// asked), but never so narrow it can't be grabbed again.
pub const MIN_RESIZED_WIDTH: f32 = 40.0;
/// Resizing and fitting can go past [`MAX_COLUMN_WIDTH`], up to this.
pub const MAX_RESIZED_WIDTH: f32 = 1200.0;
/// How far one key press resizes a column.
pub const RESIZE_STEP: f32 = 16.0;
/// Values are cut before shaping, so one huge JSON value cannot stall a frame.
pub const MAX_DISPLAY_CHARS: usize = 500;

/// The cell viewer shows at most this much of a value; Copy takes all of it.
pub const VIEWER_MAX_CHARS: usize = 20_000;

/// A value as the cell viewer shows it.
#[derive(Debug, PartialEq, Eq)]
pub struct ViewerText {
    pub text: String,
    /// The value was JSON and is shown pretty-printed.
    pub json: bool,
    /// Longer than [`VIEWER_MAX_CHARS`]; the rest is cut.
    pub truncated: bool,
}

/// `value` for the cell viewer: JSON pretty-printed (a `json` / `jsonb`
/// column, or text that is a JSON object or array), anything else as it is.
pub fn viewer_text(value: &str, type_name: &str) -> ViewerText {
    let trimmed = value.trim_start();
    let looks_like_json = matches!(type_name, "json" | "jsonb")
        || trimmed.starts_with('{')
        || trimmed.starts_with('[');
    let pretty = looks_like_json
        .then(|| serde_json::from_str::<serde_json::Value>(value).ok())
        .flatten()
        .and_then(|parsed| serde_json::to_string_pretty(&parsed).ok());
    let json = pretty.is_some();
    let text = pretty.unwrap_or_else(|| value.to_string());
    match text.char_indices().nth(VIEWER_MAX_CHARS) {
        Some((cut, _)) => ViewerText {
            text: text[..cut].to_string(),
            json,
            truncated: true,
        },
        None => ViewerText {
            text,
            json,
            truncated: false,
        },
    }
}

/// The viewer's heading detail: "12 lines · 1,234 characters".
pub fn viewer_detail(value: &str) -> String {
    let characters = value.chars().count();
    let lines = value.lines().count().max(1);
    let characters = match characters {
        1 => "1 character".to_string(),
        count => format!("{} characters", thousands(count)),
    };
    match lines {
        1 => characters,
        count => format!("{} lines · {characters}", thousands(count)),
    }
}

/// A column's width: room for its header (name and type) or its widest sampled
/// value, whichever is wider, within the min and max.
pub fn column_width<'a>(
    name: &str,
    type_name: &str,
    values: impl Iterator<Item = Option<&'a str>>,
) -> f32 {
    content_width(name, type_name, values, MAX_COLUMN_WIDTH)
}

/// A double-click on a column's edge: wide enough for its header and widest
/// sampled value, past the usual cap, up to [`MAX_RESIZED_WIDTH`].
pub fn fitted_width<'a>(
    name: &str,
    type_name: &str,
    values: impl Iterator<Item = Option<&'a str>>,
) -> f32 {
    content_width(name, type_name, values, MAX_RESIZED_WIDTH)
}

fn content_width<'a>(
    name: &str,
    type_name: &str,
    values: impl Iterator<Item = Option<&'a str>>,
    max: f32,
) -> f32 {
    // Counting stops where the width would pass `max` anyway.
    let char_width = char_width();
    let cap = ((max - CELL_PADDING) / char_width).ceil() as usize;
    // Name, a gap of two, and the type in the header's smaller size (~0.85).
    let header = name.chars().count() as f32 + 2.0 + type_name.chars().count() as f32 * 0.85;
    let widest = values
        .take(WIDTH_SAMPLE_ROWS)
        .map(|value| match value {
            Some(text) => text.chars().take(cap).count() as f32,
            None => 4.0, // "NULL"
        })
        .fold(0.0, f32::max);

    (header.max(widest) * char_width + CELL_PADDING).clamp(MIN_COLUMN_WIDTH, max)
}

/// A dragged or stepped width, kept where it can still be grabbed and read.
pub fn resized_width(width: f32) -> f32 {
    width.clamp(MIN_RESIZED_WIDTH, MAX_RESIZED_WIDTH)
}

/// The row-number gutter: wide enough for the largest number, never narrower
/// than three digits.
pub fn gutter_width(rows: usize) -> f32 {
    let digits = rows.max(1).to_string().len().max(3);
    digits as f32 * char_width() + 16.0
}

/// The gutter without numbers: room for the selection bar and edit dots.
pub const MARK_GUTTER: f32 = 16.0;

/// One line of a value as the cell draws it. Line breaks and tabs become
/// spaces and long text is cut, so every row keeps its 28px.
pub fn display_text(value: &str) -> String {
    let mut text: String = value
        .chars()
        .take(MAX_DISPLAY_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if value.chars().nth(MAX_DISPLAY_CHARS).is_some() {
        text.push('…');
    }
    text
}

/// A cell, by row and column index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cell {
    pub row: usize,
    pub column: usize,
}

/// Every cell whose text contains `query`, ignoring case, in reading order
/// (row by row). NULL never matches; an empty query matches nothing.
pub fn find_matches(rows: &[Vec<Option<String>>], query: &str) -> Vec<Cell> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    rows.iter()
        .enumerate()
        .flat_map(|(row, values)| {
            let query = &query;
            values
                .iter()
                .enumerate()
                .filter_map(move |(column, value)| {
                    value
                        .as_ref()
                        .filter(|value| value.to_lowercase().contains(query.as_str()))
                        .map(|_| Cell { row, column })
                })
        })
        .collect()
}

/// The cell one step from `from` in a grid of `rows × columns`, stopping at
/// the edges. With nothing selected, any move starts at the first cell.
pub fn step(
    from: Option<Cell>,
    rows: isize,
    columns: isize,
    shape: (usize, usize),
) -> Option<Cell> {
    let (row_count, column_count) = shape;
    if row_count == 0 || column_count == 0 {
        return None;
    }
    let Some(from) = from else {
        return Some(Cell { row: 0, column: 0 });
    };

    let clamp = |value: usize, delta: isize, count: usize| {
        (value as isize + delta).clamp(0, count as isize - 1) as usize
    };
    Some(Cell {
        row: clamp(from.row, rows, row_count),
        column: clamp(from.column, columns, column_count),
    })
}

/// `1234567` → `1,234,567`.
pub fn thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The grid footer's count: how many rows, whether the limit cut them off, and
/// which row is selected.
pub fn summary(rows: usize, truncated: bool, selected: Option<Cell>, marked: usize) -> String {
    let rows_text = thousands(rows);
    if marked > 0 {
        let of = if truncated { "the first " } else { "" };
        return format!("{} of {of}{rows_text} rows selected", thousands(marked));
    }
    match (selected, truncated) {
        (Some(cell), true) => format!("Row {} of the first {rows_text}", thousands(cell.row + 1)),
        (Some(cell), false) => format!("Row {} of {rows_text}", thousands(cell.row + 1)),
        (None, true) => format!("First {rows_text} rows"),
        (None, false) if rows == 1 => "1 row".to_string(),
        (None, false) => format!("{rows_text} rows"),
    }
}

/// The sideways scroll (distance from the left, ≥ 0) that shows column
/// `index` whole, moving as little as possible from `current`; `None` when no
/// move is needed or the view has no width yet. A column wider than the view
/// is aligned by its left edge, and the first column brings the row numbers
/// (`gutter`) back into view too.
pub fn revealed_offset(
    current: f32,
    viewport: f32,
    gutter: f32,
    widths: &[f32],
    index: usize,
) -> Option<f32> {
    if viewport <= 0.0 || index >= widths.len() {
        return None;
    }
    let before: f32 = widths[..index].iter().sum();
    let left = if index == 0 { 0.0 } else { gutter + before };
    let right = gutter + before + widths[index];
    let target = current.clamp((right - viewport).min(left), left).max(0.0);
    ((target - current).abs() > 0.5).then_some(target)
}

/// How many different values there are among `values`; NULL is one value.
pub fn distinct_values<'a>(values: impl IntoIterator<Item = Option<&'a str>>) -> usize {
    values
        .into_iter()
        .collect::<std::collections::HashSet<_>>()
        .len()
}

/// Rows as delimited text: a header line of column names (when `header`),
/// then one line per row. NULL is an empty field and empty text is `""`, so
/// the two stay apart; fields are quoted as CSV needs.
pub fn delimited<'a>(
    columns: &[&str],
    rows: impl IntoIterator<Item = &'a [Option<String>]>,
    delimiter: Delimiter,
    header: bool,
) -> String {
    let separator = (delimiter.byte() as char).to_string();
    let mut lines = Vec::new();
    if header {
        lines.push(
            columns
                .iter()
                .map(|name| csv_field(Some(name), delimiter, false))
                .collect::<Vec<_>>()
                .join(&separator),
        );
    }
    for row in rows {
        lines.push(
            row.iter()
                .map(|value| csv_field(value.as_deref(), delimiter, false))
                .collect::<Vec<_>>()
                .join(&separator),
        );
    }
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_ignore_case_skip_null_and_read_row_by_row() {
        let rows = vec![
            vec![Some("Ada".to_string()), None, Some("x".to_string())],
            vec![Some("grace".to_string()), Some("ADAM".to_string()), None],
            vec![
                Some("lovelace".to_string()),
                Some("bada".to_string()),
                Some("ad a".to_string()),
            ],
        ];
        let cells: Vec<(usize, usize)> = find_matches(&rows, "  aDa ")
            .into_iter()
            .map(|cell| (cell.row, cell.column))
            .collect();
        assert_eq!(cells, [(0, 0), (1, 1), (2, 1)]);
        assert!(find_matches(&rows, "").is_empty());
        assert!(find_matches(&rows, "zzz").is_empty());
    }

    #[test]
    fn revealing_a_column_scrolls_as_little_as_possible() {
        let widths = [100.0, 200.0, 300.0, 100.0];
        // Gutter 40, view 350: columns end at 140, 340, 640, 740.
        let reveal = |current, index| revealed_offset(current, 350.0, 40.0, &widths, index);
        assert_eq!(reveal(0.0, 1), None, "already in view");
        assert_eq!(reveal(0.0, 2), Some(290.0), "right edge to the view's");
        assert_eq!(reveal(290.0, 3), Some(390.0));
        assert_eq!(reveal(390.0, 1), Some(140.0), "left edge to the view's");
        assert_eq!(reveal(390.0, 0), Some(0.0), "row numbers come back");
        // Wider than the view: its left edge shows.
        assert_eq!(revealed_offset(0.0, 250.0, 40.0, &widths, 2), Some(340.0));
        assert_eq!(reveal(0.0, 9), None);
        assert_eq!(revealed_offset(0.0, 0.0, 40.0, &widths, 2), None);
    }

    #[test]
    fn distinct_values_count_null_once() {
        assert_eq!(distinct_values([Some("a"), Some("a")]), 1);
        assert_eq!(distinct_values([Some("a"), None, Some("b"), None]), 3);
        assert_eq!(distinct_values([Some(""), None]), 2);
    }

    #[test]
    fn copies_rows_as_csv_and_tab_separated_text() {
        let rows = [
            vec![Some("1".to_string()), Some("a, b".to_string())],
            vec![Some("2".to_string()), None],
            vec![Some("3".to_string()), Some(String::new())],
        ];
        let csv = delimited(
            &["id", "note"],
            rows.iter().map(Vec::as_slice),
            Delimiter::Comma,
            true,
        );
        assert_eq!(csv, "id,note\n1,\"a, b\"\n2,\n3,\"\"\n");
        let tsv = delimited(
            &["id", "note"],
            rows[..1].iter().map(Vec::as_slice),
            Delimiter::Tab,
            false,
        );
        assert_eq!(tsv, "1\ta, b\n");
    }

    #[test]
    fn the_summary_counts_selected_rows() {
        assert_eq!(summary(12, false, None, 3), "3 of 12 rows selected");
        assert_eq!(
            summary(1000, true, None, 1),
            "1 of the first 1,000 rows selected"
        );
        assert_eq!(summary(12, false, None, 0), "12 rows");
    }

    #[test]
    fn narrow_columns_get_the_minimum() {
        let width = column_width("a", "t", [Some("1"), Some("22")].into_iter());
        assert_eq!(width, MIN_COLUMN_WIDTH);
    }

    #[test]
    fn the_type_counts_toward_the_header() {
        let width = column_width("id", "int4", [Some("1")].into_iter());
        assert_eq!(width, (2.0 + 2.0 + 4.0 * 0.85) * CHAR_WIDTH + CELL_PADDING);
    }

    #[test]
    fn long_values_cap_at_the_maximum() {
        let long = "x".repeat(10_000);
        let width = column_width("note", "text", [Some(long.as_str())].into_iter());
        assert_eq!(width, MAX_COLUMN_WIDTH);
    }

    #[test]
    fn the_viewer_pretty_prints_json() {
        let shown = viewer_text(r#"{"b":1,"a":[1,2]}"#, "jsonb");
        assert!(shown.json);
        // Keys stay in the order the server sent them.
        assert_eq!(
            shown.text,
            "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ]\n}"
        );
        // Text that is a JSON array counts too, whatever the column type.
        assert!(viewer_text("[1, 2]", "text").json);
        // A PostgreSQL array or broken JSON stays as it is.
        let array = viewer_text("{1,2,3}", "_int4");
        assert!(!array.json);
        assert_eq!(array.text, "{1,2,3}");
        assert!(!viewer_text("{not json", "json").json);
        assert_eq!(viewer_text("plain\ntext", "text").text, "plain\ntext");
    }

    #[test]
    fn the_viewer_cuts_huge_values() {
        let huge = "é".repeat(VIEWER_MAX_CHARS + 5);
        let shown = viewer_text(&huge, "text");
        assert!(shown.truncated);
        assert_eq!(shown.text.chars().count(), VIEWER_MAX_CHARS);
        assert!(!viewer_text("short", "text").truncated);
    }

    #[test]
    fn the_viewer_counts_lines_and_characters() {
        assert_eq!(viewer_detail("a"), "1 character");
        assert_eq!(viewer_detail(""), "0 characters");
        assert_eq!(viewer_detail("ab\ncd"), "2 lines · 5 characters");
    }

    #[test]
    fn fitting_goes_past_the_usual_cap_but_not_forever() {
        let long = "x".repeat(100);
        let fitted = fitted_width("note", "text", [Some(long.as_str())].into_iter());
        assert_eq!(fitted, 100.0 * CHAR_WIDTH + CELL_PADDING);
        assert!(fitted > MAX_COLUMN_WIDTH);
        let huge = "x".repeat(MAX_DISPLAY_CHARS);
        let fitted = fitted_width("note", "text", [Some(huge.as_str())].into_iter());
        assert_eq!(fitted, MAX_RESIZED_WIDTH);
        // Short values fit like the default.
        assert_eq!(
            fitted_width("id", "int4", [Some("1")].into_iter()),
            column_width("id", "int4", [Some("1")].into_iter())
        );
    }

    #[test]
    fn resizing_keeps_a_column_grabbable() {
        assert_eq!(resized_width(5.0), MIN_RESIZED_WIDTH);
        assert_eq!(resized_width(150.0), 150.0);
        assert_eq!(resized_width(5_000.0), MAX_RESIZED_WIDTH);
    }

    #[test]
    fn width_follows_the_widest_of_header_and_values() {
        let by_value = column_width("n", "text", [Some("abcdefghijklmnopqrst")].into_iter());
        assert_eq!(by_value, 20.0 * CHAR_WIDTH + CELL_PADDING);

        let by_header = column_width("created_at_utc", "timestamptz", [Some("x")].into_iter());
        assert!(by_header > 14.0 * CHAR_WIDTH + CELL_PADDING);
    }

    #[test]
    fn null_is_as_wide_as_its_label() {
        let width = column_width("a", "t", [None].into_iter());
        assert_eq!(width, MIN_COLUMN_WIDTH);
    }

    #[test]
    fn gutter_fits_the_largest_row_number() {
        assert_eq!(gutter_width(5), gutter_width(999));
        assert!(gutter_width(1_000) > gutter_width(999));
    }

    #[test]
    fn display_text_stays_on_one_line() {
        assert_eq!(display_text("a\nb\tc\r\nd"), "a b c  d");
    }

    #[test]
    fn display_text_cuts_long_values() {
        let text = display_text(&"é".repeat(MAX_DISPLAY_CHARS + 5));
        assert_eq!(text.chars().count(), MAX_DISPLAY_CHARS + 1);
        assert!(text.ends_with('…'));
        assert_eq!(
            display_text(&"é".repeat(MAX_DISPLAY_CHARS)).chars().count(),
            MAX_DISPLAY_CHARS
        );
    }

    #[test]
    fn steps_stop_at_the_edges() {
        let shape = (3, 2);
        let corner = Some(Cell { row: 2, column: 1 });
        assert_eq!(step(corner, 1, 1, shape), corner);

        let origin = Some(Cell { row: 0, column: 0 });
        assert_eq!(step(origin, -1, -1, shape), origin);
        assert_eq!(step(origin, 1, 0, shape), Some(Cell { row: 1, column: 0 }));
    }

    #[test]
    fn the_first_move_selects_the_first_cell() {
        assert_eq!(step(None, 1, 0, (3, 2)), Some(Cell { row: 0, column: 0 }));
    }

    #[test]
    fn an_empty_grid_has_nothing_to_select() {
        assert_eq!(step(None, 1, 0, (0, 2)), None);
        assert_eq!(step(None, 1, 0, (3, 0)), None);
    }

    #[test]
    fn thousands_are_grouped() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000), "1,000");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn summary_names_the_limit_and_the_selection() {
        assert_eq!(summary(1, false, None, 0), "1 row");
        assert_eq!(summary(42, false, None, 0), "42 rows");
        assert_eq!(summary(1_000, true, None, 0), "First 1,000 rows");
        assert_eq!(
            summary(42, false, Some(Cell { row: 2, column: 0 }), 0),
            "Row 3 of 42"
        );
        assert_eq!(
            summary(1_000, true, Some(Cell { row: 0, column: 0 }), 0),
            "Row 1 of the first 1,000"
        );
    }
}
