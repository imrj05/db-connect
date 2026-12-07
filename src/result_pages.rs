//! Paging through a query's rows in the editor. The rows are already read
//! (up to the editor's limit); the grid shows them a page at a time.

use std::ops::Range;

/// Rows in one page of editor results.
pub const PAGE: usize = 300;

/// How many pages `total` rows take; at least one.
pub fn page_count(total: usize) -> usize {
    total.div_ceil(PAGE).max(1)
}

/// The rows of page `page` (0-based), clamped to the last page.
pub fn page_range(total: usize, page: usize) -> Range<usize> {
    let page = page.min(page_count(total) - 1);
    let start = page * PAGE;
    start..(start + PAGE).min(total)
}

/// The footer's range: "Rows 301–600 of 1,500". `more` means the limit cut
/// the result short.
pub fn range_label(total: usize, page: usize, more: bool) -> String {
    let range = page_range(total, page);
    format!(
        "Rows {}–{} of {}{}",
        thousands(range.start + 1),
        thousands(range.end),
        thousands(total),
        if more { "+" } else { "" }
    )
}

fn thousands(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_hold_three_hundred_rows_and_the_last_holds_the_rest() {
        assert_eq!(page_count(0), 1);
        assert_eq!(page_count(300), 1);
        assert_eq!(page_count(301), 2);
        assert_eq!(page_range(1_500, 0), 0..300);
        assert_eq!(page_range(1_450, 4), 1_200..1_450);
        // Past the end is the last page.
        assert_eq!(page_range(1_450, 9), 1_200..1_450);
        assert_eq!(page_range(0, 0), 0..0);
    }

    #[test]
    fn the_range_reads_as_rows_shown_of_rows_read() {
        assert_eq!(range_label(1_500, 1, false), "Rows 301–600 of 1,500");
        assert_eq!(range_label(10_000, 0, true), "Rows 1–300 of 10,000+");
    }
}
