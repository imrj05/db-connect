//! Line arithmetic for the code editor, on byte offsets into its text.
//!
//! Columns count graphemes, not bytes, so `é` or an emoji is one step. The
//! editor's font is monospaced, so a column is also a horizontal position,
//! which is what Up and Down keep.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// The byte offset where each line starts; always at least `[0]`.
pub fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(index, _)| index + 1))
        .collect()
}

/// Which line `offset` is on (0-based).
pub fn line_of(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|&start| start <= offset) - 1
}

/// Line `line`'s text range, without its line break.
pub fn line_range(text: &str, starts: &[usize], line: usize) -> Range<usize> {
    let start = starts[line];
    let end = starts.get(line + 1).map_or(text.len(), |next| next - 1);
    start..end
}

/// The grapheme column of `offset` on its line.
pub fn column_of(text: &str, starts: &[usize], offset: usize) -> usize {
    let line = line_of(starts, offset);
    text[starts[line]..offset].graphemes(true).count()
}

/// The offset `column` graphemes into `line`, or its end if it is shorter.
pub fn offset_at_column(text: &str, starts: &[usize], line: usize, column: usize) -> usize {
    let range = line_range(text, starts, line);
    text[range.clone()]
        .grapheme_indices(true)
        .nth(column)
        .map_or(range.end, |(index, _)| range.start + index)
}

/// The caret after moving `lines` up (negative) or down from `offset`.
/// `goal` is the column to aim for, kept across a run of Up/Down presses so a
/// short line in between doesn't pull the caret left for good. Past the
/// first or last line, the caret goes to the start or end of the text.
pub fn move_vertically(
    text: &str,
    offset: usize,
    lines: isize,
    goal: Option<usize>,
) -> (usize, usize) {
    let starts = line_starts(text);
    let line = line_of(&starts, offset) as isize;
    let goal = goal.unwrap_or_else(|| column_of(text, &starts, offset));
    let target = line + lines;

    if target < 0 {
        return (0, goal);
    }
    if target as usize >= starts.len() {
        return (text.len(), goal);
    }
    (offset_at_column(text, &starts, target as usize, goal), goal)
}

/// The start of the line `offset` is on.
pub fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |index| index + 1)
}

/// The end of the line `offset` is on, before its line break.
pub fn line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |index| offset + index)
}

/// The spaces and tabs at the start of the line `offset` is on, for Enter to
/// carry over to the next line.
pub fn indentation(text: &str, offset: usize) -> &str {
    let start = line_start(text, offset);
    let line = &text[start..line_end(text, offset)];
    let width = line.len() - line.trim_start_matches([' ', '\t']).len();
    &line[..width]
}

/// 1-based line and column for the caret readout (`line 14, column 32`).
pub fn position(text: &str, offset: usize) -> (usize, usize) {
    let starts = line_starts(text);
    (
        line_of(&starts, offset) + 1,
        column_of(text, &starts, offset) + 1,
    )
}

/// A line as it is drawn: each tab widened with spaces to the next multiple
/// of `width` columns. The map gives, for each byte offset `0..=line.len()`,
/// the drawn offset; it is `None` when the line has no tab, so nothing moves.
pub fn expand_tabs(line: &str, width: usize) -> (String, Option<Vec<usize>>) {
    if !line.contains('\t') {
        return (line.to_string(), None);
    }
    let width = width.max(1);
    let mut drawn = String::with_capacity(line.len() + width * 2);
    let mut map = Vec::with_capacity(line.len() + 1);
    let mut column = 0;
    for c in line.chars() {
        let at = drawn.len();
        for byte in 0..c.len_utf8() {
            map.push(at + byte);
        }
        if c == '\t' {
            let spaces = width - column % width;
            drawn.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            drawn.push(c);
            column += 1;
        }
    }
    map.push(drawn.len());
    (drawn, Some(map))
}

/// The line's width in columns, with tabs drawn `width` wide.
pub fn drawn_columns(line: &str, width: usize) -> usize {
    match expand_tabs(line, width) {
        (drawn, Some(_)) => drawn.chars().count(),
        (_, None) => line.chars().count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "select a,\n  b\nfrom t";

    #[test]
    fn lines_start_after_each_break() {
        assert_eq!(line_starts(TEXT), [0, 10, 14]);
        assert_eq!(line_starts(""), [0]);
        assert_eq!(line_starts("a\n"), [0, 2]);
    }

    #[test]
    fn offsets_map_to_lines() {
        let starts = line_starts(TEXT);
        assert_eq!(line_of(&starts, 0), 0);
        assert_eq!(line_of(&starts, 9), 0); // before the break
        assert_eq!(line_of(&starts, 10), 1);
        assert_eq!(line_of(&starts, TEXT.len()), 2);
        assert_eq!(&TEXT[line_range(TEXT, &starts, 1)], "  b");
    }

    #[test]
    fn down_keeps_the_column_where_it_can() {
        // From "a" (column 7) down to "  b": clamped to its end, column kept.
        let (offset, goal) = move_vertically(TEXT, 7, 1, None);
        assert_eq!(offset, 13);
        assert_eq!(goal, 7);
        // Down again with the kept goal: back to column 6 of "from t" (end).
        let (offset, _) = move_vertically(TEXT, offset, 1, Some(goal));
        assert_eq!(offset, TEXT.len());
    }

    #[test]
    fn past_the_ends_goes_to_start_or_end() {
        assert_eq!(move_vertically(TEXT, 3, -1, None).0, 0);
        assert_eq!(move_vertically(TEXT, 16, 1, None).0, TEXT.len());
    }

    #[test]
    fn columns_count_graphemes() {
        let text = "é😀x\nabcd";
        let starts = line_starts(text);
        let x = text.find('x').unwrap();
        assert_eq!(column_of(text, &starts, x), 2);
        let (offset, _) = move_vertically(text, x, 1, None);
        assert_eq!(&text[offset..], "cd");
        let (back, _) = move_vertically(text, offset, -1, Some(2));
        assert_eq!(back, x);
    }

    #[test]
    fn line_start_and_end() {
        assert_eq!(line_start(TEXT, 12), 10);
        assert_eq!(line_end(TEXT, 12), 13);
        assert_eq!(line_start(TEXT, 0), 0);
        assert_eq!(line_end(TEXT, 15), TEXT.len());
    }

    #[test]
    fn indentation_is_the_leading_blank() {
        assert_eq!(indentation(TEXT, 12), "  ");
        assert_eq!(indentation(TEXT, 3), "");
        assert_eq!(indentation("\t x", 3), "\t ");
    }

    #[test]
    fn position_is_one_based() {
        assert_eq!(position(TEXT, 0), (1, 1));
        assert_eq!(position(TEXT, 12), (2, 3));
        assert_eq!(position(TEXT, TEXT.len()), (3, 7));
    }

    #[test]
    fn tabs_widen_to_the_next_stop() {
        assert_eq!(expand_tabs("select", 4), ("select".to_string(), None));
        let (drawn, map) = expand_tabs("\tx\ty", 4);
        assert_eq!(drawn, "    x   y");
        assert_eq!(map.unwrap(), vec![0, 4, 5, 8, 9]);
        assert_eq!(drawn_columns("ab\t", 4), 4);
    }
}
