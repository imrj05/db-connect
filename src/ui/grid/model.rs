//! The data grid's rules, kept free of GPUI so they can be tested: column
//! widths, how the selected cell moves, how a value is shown, and the footer's
//! wording.

/// design.md §8: values are mono 13px. Menlo's advance at 13px is about 7.8px.
pub const CHAR_WIDTH: f32 = 7.8;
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
    let cap = ((max - CELL_PADDING) / CHAR_WIDTH).ceil() as usize;
    // Name, a gap of two, and the type in the header's smaller size (~0.85).
    let header = name.chars().count() as f32 + 2.0 + type_name.chars().count() as f32 * 0.85;
    let widest = values
        .take(WIDTH_SAMPLE_ROWS)
        .map(|value| match value {
            Some(text) => text.chars().take(cap).count() as f32,
            None => 4.0, // "NULL"
        })
        .fold(0.0, f32::max);

    (header.max(widest) * CHAR_WIDTH + CELL_PADDING).clamp(MIN_COLUMN_WIDTH, max)
}

/// A dragged or stepped width, kept where it can still be grabbed and read.
pub fn resized_width(width: f32) -> f32 {
    width.clamp(MIN_RESIZED_WIDTH, MAX_RESIZED_WIDTH)
}

/// The row-number gutter: wide enough for the largest number, never narrower
/// than three digits.
pub fn gutter_width(rows: usize) -> f32 {
    let digits = rows.max(1).to_string().len().max(3);
    digits as f32 * CHAR_WIDTH + 16.0
}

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub row: usize,
    pub column: usize,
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
pub fn summary(rows: usize, truncated: bool, selected: Option<Cell>) -> String {
    let rows_text = thousands(rows);
    match (selected, truncated) {
        (Some(cell), true) => format!("Row {} of the first {rows_text}", thousands(cell.row + 1)),
        (Some(cell), false) => format!("Row {} of {rows_text}", thousands(cell.row + 1)),
        (None, true) => format!("First {rows_text} rows"),
        (None, false) if rows == 1 => "1 row".to_string(),
        (None, false) => format!("{rows_text} rows"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(summary(1, false, None), "1 row");
        assert_eq!(summary(42, false, None), "42 rows");
        assert_eq!(summary(1_000, true, None), "First 1,000 rows");
        assert_eq!(
            summary(42, false, Some(Cell { row: 2, column: 0 })),
            "Row 3 of 42"
        );
        assert_eq!(
            summary(1_000, true, Some(Cell { row: 0, column: 0 })),
            "Row 1 of the first 1,000"
        );
    }
}
