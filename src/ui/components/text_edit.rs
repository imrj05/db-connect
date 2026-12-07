//! The editing model behind [`super::TextField`]: text, caret, selection, and
//! undo history.
//!
//! Kept apart from the view so every edit can be tested without a window.
//! Offsets are UTF-8 byte offsets into the text and always sit on grapheme
//! boundaries, so the caret never lands inside a character such as `é` or an
//! emoji. The platform input system speaks UTF-16, so conversions live here too.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// What a masked field draws in place of each character.
pub const MASK: char = '•';

/// How many undo steps a field keeps.
const HISTORY_LIMIT: usize = 100;

/// What an edit did, for grouping runs of typing into one undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    /// Characters typed at the caret.
    Typing,
    /// Backspace or Delete at the caret.
    Deleting,
    /// Anything that is always its own undo step: paste, cut, word deletes.
    Other,
}

/// The state an undo step returns to.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    text: String,
    selected: Range<usize>,
    reversed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditState {
    text: String,
    /// The selection; empty when it is only a caret.
    selected: Range<usize>,
    /// True when the caret is at the start of the selection, after selecting leftwards.
    reversed: bool,
    /// Text still being composed by an input method, such as a pinyin or dead-key sequence.
    marked: Option<Range<usize>>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The kind of the last edit, while consecutive edits of that kind still
    /// share one undo step. Moving the caret ends the run.
    run: Option<EditKind>,
}

impl EditState {
    /// Starts with `text` and the caret at its end.
    pub fn new(text: impl Into<String>) -> Self {
        let mut state = Self::default();
        state.set_text(text);
        state
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces all text and puts the caret at the end. Clears the undo history:
    /// a value set by the program is a new starting point, not an edit.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        let end = self.text.len();
        self.selected = end..end;
        self.reversed = false;
        self.marked = None;
        self.undo.clear();
        self.redo.clear();
        self.run = None;
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.selected.clone()
    }

    pub fn is_reversed(&self) -> bool {
        self.reversed
    }

    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selected.clone()]
    }

    /// Where the caret is drawn: the moving end of the selection.
    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    // Caret and selection. Every public move ends the current typing run, so
    // typing after moving the caret becomes its own undo step.

    pub fn move_to(&mut self, offset: usize) {
        self.place(offset);
        self.run = None;
    }

    /// Moves the caret end of the selection, keeping the other end anchored.
    pub fn select_to(&mut self, offset: usize) {
        self.extend(offset);
        self.run = None;
    }

    /// Selects `range` with the caret at its end.
    pub fn select_range(&mut self, range: Range<usize>) {
        self.place(range.start);
        self.select_to(range.end);
    }

    pub fn move_left(&mut self) {
        if self.selected.is_empty() {
            self.move_to(self.previous_boundary(self.cursor()));
        } else {
            self.move_to(self.selected.start);
        }
    }

    pub fn move_right(&mut self) {
        if self.selected.is_empty() {
            self.move_to(self.next_boundary(self.cursor()));
        } else {
            self.move_to(self.selected.end);
        }
    }

    pub fn select_left(&mut self) {
        self.select_to(self.previous_boundary(self.cursor()));
    }

    pub fn select_right(&mut self) {
        self.select_to(self.next_boundary(self.cursor()));
    }

    /// Moves to the start of the word before the caret, skipping spaces and
    /// punctuation, as ⌥← does on macOS.
    pub fn move_word_left(&mut self) {
        self.move_to(self.previous_word_start(self.cursor()));
    }

    /// Moves to the end of the word after the caret, as ⌥→ does on macOS.
    pub fn move_word_right(&mut self) {
        self.move_to(self.next_word_end(self.cursor()));
    }

    pub fn select_word_left(&mut self) {
        self.select_to(self.previous_word_start(self.cursor()));
    }

    pub fn select_word_right(&mut self) {
        self.select_to(self.next_word_end(self.cursor()));
    }

    pub fn select_all(&mut self) {
        self.move_to(0);
        self.select_to(self.text.len());
    }

    /// The word, run of spaces, or punctuation mark at `offset`, for double-click.
    pub fn word_range_at(&self, offset: usize) -> Range<usize> {
        let offset = offset.min(self.text.len());
        let mut last = 0..0;
        for (start, segment) in self.text.split_word_bound_indices() {
            let range = start..start + segment.len();
            if range.contains(&offset) {
                return range;
            }
            last = range;
        }
        // At the very end, the segment just before the caret.
        last
    }

    // Edits. Each records an undo step first, unless it continues a run.

    /// Backspace: deletes the selection, or the character before the caret.
    pub fn backspace(&mut self) {
        self.record(EditKind::Deleting);
        if self.selected.is_empty() {
            self.extend(self.previous_boundary(self.cursor()));
        }
        self.splice(None, "");
    }

    /// Forward delete: deletes the selection, or the character after the caret.
    pub fn delete(&mut self) {
        self.record(EditKind::Deleting);
        if self.selected.is_empty() {
            self.extend(self.next_boundary(self.cursor()));
        }
        self.splice(None, "");
    }

    /// ⌥⌫: deletes the selection, or back to the start of the previous word.
    pub fn delete_word_left(&mut self) {
        self.delete_selection_or_to(self.previous_word_start(self.cursor()));
    }

    /// ⌥⌦: deletes the selection, or forward to the end of the next word.
    pub fn delete_word_right(&mut self) {
        self.delete_selection_or_to(self.next_word_end(self.cursor()));
    }

    /// ⌘⌫: deletes the selection, or everything before the caret.
    pub fn delete_to_start(&mut self) {
        self.delete_selection_or_to(0);
    }

    /// Deletes the selection, if any, as one undo step.
    pub fn delete_selection(&mut self) {
        if !self.selected.is_empty() {
            self.record(EditKind::Other);
            self.splice(None, "");
        }
    }

    /// Replaces `range` with `text` as one undo step, selecting the result.
    pub fn replace_range(&mut self, range: Range<usize>, text: &str) {
        self.record(EditKind::Other);
        let start = range.start;
        self.splice(Some(range), text);
        self.selected = start..start + text.len();
    }

    /// Inserts pasted text over the selection, as one undo step.
    pub fn paste(&mut self, text: &str) {
        self.record(EditKind::Other);
        self.splice(None, text);
    }

    /// Replaces `range` — or the text being composed, or the selection — with
    /// typed `new_text`, leaving the caret after it.
    pub fn replace(&mut self, range: Option<Range<usize>>, new_text: &str) {
        self.record(if new_text.is_empty() {
            EditKind::Deleting
        } else {
            EditKind::Typing
        });
        self.splice(range, new_text);
    }

    /// Like [`Self::replace`], but marks `new_text` as still being composed and
    /// selects `new_selected` within it, as an input method asks.
    pub fn replace_and_mark(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
    ) {
        self.record(EditKind::Typing);
        let range = self.target(range);
        self.text.replace_range(range.clone(), new_text);
        self.marked = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        self.selected = match new_selected {
            Some(selected) => {
                let start = (range.start + selected.start).min(self.text.len());
                let end = (range.start + selected.end).min(self.text.len());
                start..end
            }
            None => {
                let caret = range.start + new_text.len();
                caret..caret
            }
        };
        self.reversed = false;
    }

    /// Inserts `text` at `offset` and selects it, as one undo step: a drop
    /// from another field, or a copy-drop within this one.
    pub fn insert_at(&mut self, offset: usize, text: &str) {
        let Some(offset) = self.boundary(offset) else {
            return;
        };
        self.record(EditKind::Other);
        self.text.insert_str(offset, text);
        self.selected = offset..offset + text.len();
        self.reversed = false;
        self.marked = None;
    }

    /// Moves the text in `range` to `to` and selects it there, as one undo step.
    /// Returns false, changing nothing, when `to` is inside `range` (dropping
    /// a selection onto itself) or either is not a character boundary.
    pub fn move_text(&mut self, range: Range<usize>, to: usize) -> bool {
        let (Some(start), Some(end), Some(to)) = (
            self.boundary(range.start),
            self.boundary(range.end),
            self.boundary(to),
        ) else {
            return false;
        };
        if start >= end || (start..=end).contains(&to) {
            return false;
        }
        self.record(EditKind::Other);
        let moved: String = self.text.drain(start..end).collect();
        let to = if to > end { to - moved.len() } else { to };
        self.text.insert_str(to, &moved);
        self.selected = to..to + moved.len();
        self.reversed = false;
        self.marked = None;
        true
    }

    /// Deletes `range`, as one undo step: the source side of a drag that moved
    /// text into another field.
    pub fn delete_range(&mut self, range: Range<usize>) {
        let (Some(start), Some(end)) = (self.boundary(range.start), self.boundary(range.end))
        else {
            return;
        };
        if start >= end {
            return;
        }
        self.record(EditKind::Other);
        self.selected = start..end;
        self.splice(None, "");
    }

    /// `offset` if it is a character boundary inside the text.
    fn boundary(&self, offset: usize) -> Option<usize> {
        self.text.is_char_boundary(offset).then_some(offset)
    }

    /// Returns to the state before the last undo step. Returns false when there
    /// is nothing to undo.
    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(previous);
        true
    }

    /// Re-applies the last undone step. Returns false when there is nothing to redo.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(next);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Saves the current state as an undo step, unless this edit continues a
    /// run of the same kind: typing or deleting at a caret, or composing.
    fn record(&mut self, kind: EditKind) {
        let continues = kind != EditKind::Other
            && self.run == Some(kind)
            && (self.selected.is_empty() || self.marked.is_some());
        if !continues {
            if self.undo.len() == HISTORY_LIMIT {
                self.undo.remove(0);
            }
            self.undo.push(self.snapshot());
        }
        self.redo.clear();
        self.run = Some(kind);
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            selected: self.selected.clone(),
            reversed: self.reversed,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.selected = snapshot.selected;
        self.reversed = snapshot.reversed;
        self.marked = None;
        self.run = None;
    }

    fn delete_selection_or_to(&mut self, offset: usize) {
        self.record(EditKind::Other);
        if self.selected.is_empty() {
            self.extend(offset);
        }
        self.splice(None, "");
    }

    /// Replaces text without touching the history.
    fn splice(&mut self, range: Option<Range<usize>>, new_text: &str) {
        let range = self.target(range);
        self.text.replace_range(range.clone(), new_text);
        let caret = range.start + new_text.len();
        self.selected = caret..caret;
        self.reversed = false;
        self.marked = None;
    }

    fn place(&mut self, offset: usize) {
        let offset = offset.min(self.text.len());
        self.selected = offset..offset;
        self.reversed = false;
    }

    fn extend(&mut self, offset: usize) {
        let offset = offset.min(self.text.len());
        if self.reversed {
            self.selected.start = offset;
        } else {
            self.selected.end = offset;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
    }

    fn target(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selected.clone())
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.text.len())
    }

    /// Word boundaries follow Unicode's rules (UAX #29), so `db.internal` and
    /// `user_name` are single words while `a-b` and `a b` are two.
    fn previous_word_start(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())]
            .split_word_bound_indices()
            .rev()
            .find(|(_, segment)| is_word(segment))
            .map_or(0, |(start, _)| start)
    }

    fn next_word_end(&self, offset: usize) -> usize {
        let offset = offset.min(self.text.len());
        self.text[offset..]
            .split_word_bound_indices()
            .find(|(_, segment)| is_word(segment))
            .map_or(self.text.len(), |(start, segment)| {
                offset + start + segment.len()
            })
    }

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())]
            .chars()
            .map(char::len_utf16)
            .sum()
    }

    pub fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        for (index, ch) in self.text.char_indices() {
            if utf16 >= offset {
                return index;
            }
            utf16 += ch.len_utf16();
        }
        self.text.len()
    }

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    /// The text as drawn: itself, or one [`MASK`] per character when masked.
    pub fn display_text(&self, masked: bool) -> String {
        if masked {
            self.text.graphemes(true).map(|_| MASK).collect::<String>()
        } else {
            self.text.clone()
        }
    }

    /// Maps a text offset to the matching offset in [`Self::display_text`].
    pub fn display_offset(&self, offset: usize, masked: bool) -> usize {
        if !masked {
            return offset;
        }
        self.text[..offset.min(self.text.len())]
            .graphemes(true)
            .count()
            * MASK.len_utf8()
    }

    /// Maps an offset in [`Self::display_text`] back to a text offset.
    pub fn text_offset(&self, display_offset: usize, masked: bool) -> usize {
        if !masked {
            return display_offset.min(self.text.len());
        }
        let characters = display_offset / MASK.len_utf8();
        self.text
            .grapheme_indices(true)
            .nth(characters)
            .map_or(self.text.len(), |(index, _)| index)
    }
}

/// Whether a word segment is a word rather than spaces or punctuation.
fn is_word(segment: &str) -> bool {
    segment.chars().any(|ch| ch.is_alphanumeric() || ch == '_')
}

/// Makes clipboard text fit a single-line field.
///
/// Trailing line breaks are dropped — a value copied from a terminal or a
/// password manager often carries one, and in a password it would silently
/// become part of the secret. Line breaks inside the text become spaces.
pub fn single_line(text: &str) -> String {
    text.trim_end_matches(['\r', '\n'])
        .replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_with_the_caret_at_the_end() {
        let state = EditState::new("abc");
        assert_eq!(state.cursor(), 3);
        assert!(state.selected_range().is_empty());
    }

    #[test]
    fn types_at_the_caret_not_at_the_end() {
        let mut state = EditState::new("held");
        state.move_to(3);
        state.replace(None, "l");
        assert_eq!(state.text(), "helld");
        assert_eq!(state.cursor(), 4);
    }

    #[test]
    fn replaces_the_selection_when_typing() {
        let mut state = EditState::new("localhost");
        state.select_all();
        state.replace(None, "db.internal");
        assert_eq!(state.text(), "db.internal");
        assert_eq!(state.cursor(), 11);
    }

    #[test]
    fn backspace_and_delete_work_around_the_caret() {
        let mut state = EditState::new("abcd");
        state.move_to(2);
        state.backspace();
        assert_eq!(state.text(), "acd");
        assert_eq!(state.cursor(), 1);
        state.delete();
        assert_eq!(state.text(), "ad");
        assert_eq!(state.cursor(), 1);
    }

    #[test]
    fn backspace_at_the_start_changes_nothing() {
        let mut state = EditState::new("ab");
        state.move_to(0);
        state.backspace();
        assert_eq!(state.text(), "ab");
    }

    #[test]
    fn moves_by_whole_characters() {
        let mut state = EditState::new("aé👍🏽b");
        state.move_left();
        assert_eq!(&state.text()[state.cursor()..], "b");
        state.move_left();
        assert_eq!(&state.text()[state.cursor()..], "👍🏽b");
        state.backspace();
        assert_eq!(state.text(), "a👍🏽b");
    }

    #[test]
    fn selects_leftwards_and_then_back_across_the_anchor() {
        let mut state = EditState::new("abcd");
        state.move_to(2);
        state.select_left();
        state.select_left();
        assert_eq!(state.selected_text(), "ab");
        assert!(state.is_reversed());
        state.select_right();
        state.select_right();
        state.select_right();
        assert_eq!(state.selected_text(), "c");
        assert!(!state.is_reversed());
    }

    #[test]
    fn arrow_keys_collapse_a_selection_to_its_edge() {
        let mut state = EditState::new("abcd");
        state.move_to(1);
        state.select_to(3);
        state.move_left();
        assert_eq!(state.cursor(), 1);
        state.select_to(3);
        state.move_right();
        assert_eq!(state.cursor(), 3);
    }

    #[test]
    fn composing_text_replaces_the_marked_range() {
        let mut state = EditState::new("a");
        state.replace_and_mark(None, "´", None);
        assert_eq!(state.marked_range(), Some(1..3));
        state.replace(None, "é");
        assert_eq!(state.text(), "aé");
        assert_eq!(state.marked_range(), None);
    }

    #[test]
    fn converts_offsets_to_and_from_utf16() {
        let state = EditState::new("a👍b");
        // 👍 is 4 bytes in UTF-8 and 2 code units in UTF-16.
        assert_eq!(state.offset_to_utf16(5), 3);
        assert_eq!(state.offset_from_utf16(3), 5);
        assert_eq!(state.range_from_utf16(&(1..3)), 1..5);
    }

    #[test]
    fn masks_one_bullet_per_character() {
        let state = EditState::new("pä👍🏽");
        assert_eq!(state.display_text(true), "•••");
        assert_eq!(state.display_text(false), "pä👍🏽");
    }

    #[test]
    fn maps_caret_offsets_through_the_mask() {
        let state = EditState::new("pä!");
        // After "pä" (3 bytes) is after two bullets (6 bytes).
        assert_eq!(state.display_offset(3, true), 6);
        assert_eq!(state.text_offset(6, true), 3);
        assert_eq!(state.text_offset(9, true), 4);
        assert_eq!(state.display_offset(3, false), 3);
    }

    #[test]
    fn pasted_text_loses_trailing_and_inner_line_breaks() {
        assert_eq!(single_line("hunter2\n"), "hunter2");
        assert_eq!(single_line("secret\r\n"), "secret");
        assert_eq!(single_line("a\nb\r\nc"), "a b c");
        assert_eq!(single_line(" spaced "), " spaced ");
    }

    /// Types `text` one character at a time, as the input system delivers it.
    fn type_text(state: &mut EditState, text: &str) {
        for ch in text.chars() {
            state.replace(None, &ch.to_string());
        }
    }

    #[test]
    fn word_jumps_skip_spaces_and_punctuation() {
        let mut state = EditState::new("select * from orders");
        state.move_word_left();
        assert_eq!(&state.text()[state.cursor()..], "orders");
        state.move_word_left();
        assert_eq!(&state.text()[state.cursor()..], "from orders");
        state.move_word_left();
        // `*` is punctuation, so the jump lands on `select`.
        assert_eq!(state.cursor(), 0);
        state.move_word_right();
        assert_eq!(&state.text()[..state.cursor()], "select");
        state.move_word_right();
        assert_eq!(&state.text()[..state.cursor()], "select * from");
    }

    #[test]
    fn word_jumps_from_inside_a_word_go_to_its_edges() {
        let mut state = EditState::new("hello world");
        state.move_to(8);
        state.move_word_left();
        assert_eq!(state.cursor(), 6);
        state.move_to(8);
        state.move_word_right();
        assert_eq!(state.cursor(), 11);
    }

    #[test]
    fn hosts_and_identifiers_count_as_one_word() {
        let mut state = EditState::new("db.internal user_name");
        state.move_word_left();
        assert_eq!(&state.text()[state.cursor()..], "user_name");
        state.move_word_left();
        assert_eq!(state.cursor(), 0);
    }

    #[test]
    fn selects_by_word() {
        let mut state = EditState::new("one two three");
        state.select_word_left();
        state.select_word_left();
        assert_eq!(state.selected_text(), "two three");
    }

    #[test]
    fn deletes_by_word_and_to_the_start() {
        let mut state = EditState::new("one two three");
        state.delete_word_left();
        assert_eq!(state.text(), "one two ");
        state.move_to(0);
        state.delete_word_right();
        assert_eq!(state.text(), " two ");
        state.move_to(4);
        state.delete_to_start();
        assert_eq!(state.text(), " ");
    }

    #[test]
    fn finds_the_word_under_a_double_click() {
        let state = EditState::new("hello big world");
        assert_eq!(state.word_range_at(7), 6..9);
        assert_eq!(state.word_range_at(5), 5..6);
        assert_eq!(state.word_range_at(15), 10..15);
    }

    #[test]
    fn undo_reverts_a_run_of_typing_in_one_step() {
        let mut state = EditState::new("db");
        type_text(&mut state, ".internal");
        assert_eq!(state.text(), "db.internal");
        assert!(state.undo());
        assert_eq!(state.text(), "db");
        assert_eq!(state.cursor(), 2);
        assert!(!state.undo());
    }

    #[test]
    fn moving_the_caret_starts_a_new_undo_step() {
        let mut state = EditState::new("");
        type_text(&mut state, "abc");
        state.move_to(0);
        type_text(&mut state, "x");
        assert_eq!(state.text(), "xabc");
        state.undo();
        assert_eq!(state.text(), "abc");
        state.undo();
        assert_eq!(state.text(), "");
    }

    #[test]
    fn deleting_after_typing_is_a_separate_step() {
        let mut state = EditState::new("");
        type_text(&mut state, "abc");
        state.backspace();
        state.backspace();
        assert_eq!(state.text(), "a");
        state.undo();
        assert_eq!(state.text(), "abc");
        state.undo();
        assert_eq!(state.text(), "");
    }

    #[test]
    fn paste_and_cut_are_each_one_step() {
        let mut state = EditState::new("host");
        state.paste(":5432");
        state.select_all();
        state.delete_selection();
        assert_eq!(state.text(), "");
        state.undo();
        assert_eq!(state.text(), "host:5432");
        assert_eq!(state.selected_text(), "host:5432");
        state.undo();
        assert_eq!(state.text(), "host");
    }

    #[test]
    fn redo_reapplies_until_a_new_edit() {
        let mut state = EditState::new("");
        type_text(&mut state, "abc");
        state.undo();
        assert!(state.redo());
        assert_eq!(state.text(), "abc");
        assert!(!state.redo());
        state.undo();
        type_text(&mut state, "z");
        assert!(!state.redo());
        assert_eq!(state.text(), "z");
    }

    #[test]
    fn reports_whether_undo_and_redo_are_available() {
        let mut state = EditState::new("");
        assert!(!state.can_undo() && !state.can_redo());
        type_text(&mut state, "a");
        assert!(state.can_undo() && !state.can_redo());
        state.undo();
        assert!(!state.can_undo() && state.can_redo());
    }

    #[test]
    fn moves_text_forward_and_backward() {
        let mut state = EditState::new("one two three");
        assert!(state.move_text(0..4, 8));
        assert_eq!(state.text(), "two one three");
        assert_eq!(state.selected_text(), "one ");

        let mut state = EditState::new("one two three");
        assert!(state.move_text(8..13, 0));
        assert_eq!(state.text(), "threeone two ");
        assert_eq!(state.selected_text(), "three");
    }

    #[test]
    fn dropping_a_selection_onto_itself_changes_nothing() {
        let mut state = EditState::new("one two");
        for to in 4..=7 {
            assert!(!state.move_text(4..7, to));
        }
        assert_eq!(state.text(), "one two");
        assert!(!state.can_undo());
    }

    #[test]
    fn a_move_is_one_undo_step() {
        let mut state = EditState::new("ab");
        state.move_text(0..1, 2);
        assert_eq!(state.text(), "ba");
        state.undo();
        assert_eq!(state.text(), "ab");
    }

    #[test]
    fn inserts_and_selects_dropped_text() {
        let mut state = EditState::new("dbinternal");
        state.insert_at(2, ".");
        assert_eq!(state.text(), "db.internal");
        assert_eq!(state.selected_range(), 2..3);
        state.undo();
        assert_eq!(state.text(), "dbinternal");
    }

    #[test]
    fn deletes_a_dragged_away_range() {
        let mut state = EditState::new("host:5432");
        state.delete_range(4..9);
        assert_eq!(state.text(), "host");
        state.undo();
        assert_eq!(state.text(), "host:5432");
    }

    #[test]
    fn ignores_offsets_inside_a_character() {
        let mut state = EditState::new("é!");
        // Byte 1 is inside `é`.
        assert!(!state.move_text(0..1, 3));
        state.insert_at(1, "x");
        state.delete_range(1..3);
        assert_eq!(state.text(), "é!");
        assert!(!state.can_undo());
    }

    #[test]
    fn setting_text_clears_the_history() {
        let mut state = EditState::new("");
        type_text(&mut state, "abc");
        state.set_text("localhost");
        assert!(!state.undo());
    }

    #[test]
    fn history_keeps_the_most_recent_steps() {
        let mut state = EditState::new("");
        for _ in 0..HISTORY_LIMIT + 10 {
            state.paste("x");
        }
        let mut steps = 0;
        while state.undo() {
            steps += 1;
        }
        assert_eq!(steps, HISTORY_LIMIT);
        assert_eq!(state.text().len(), 10);
    }
}
