//! The editing model behind [`super::TextField`]: text, caret, and selection.
//!
//! Kept apart from the view so every edit can be tested without a window.
//! Offsets are UTF-8 byte offsets into the text and always sit on grapheme
//! boundaries, so the caret never lands inside a character such as `é` or an
//! emoji. The platform input system speaks UTF-16, so conversions live here too.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// What a masked field draws in place of each character.
pub const MASK: char = '•';

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditState {
    text: String,
    /// The selection; empty when it is only a caret.
    selected: Range<usize>,
    /// True when the caret is at the start of the selection, after selecting leftwards.
    reversed: bool,
    /// Text still being composed by an input method, such as a pinyin or dead-key sequence.
    marked: Option<Range<usize>>,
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

    /// Replaces all text and puts the caret at the end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        let end = self.text.len();
        self.selected = end..end;
        self.reversed = false;
        self.marked = None;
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

    pub fn move_to(&mut self, offset: usize) {
        let offset = offset.min(self.text.len());
        self.selected = offset..offset;
        self.reversed = false;
    }

    /// Moves the caret end of the selection, keeping the other end anchored.
    pub fn select_to(&mut self, offset: usize) {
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

    pub fn select_all(&mut self) {
        self.move_to(0);
        self.select_to(self.text.len());
    }

    pub fn backspace(&mut self) {
        if self.selected.is_empty() {
            self.select_to(self.previous_boundary(self.cursor()));
        }
        self.replace(None, "");
    }

    pub fn delete(&mut self) {
        if self.selected.is_empty() {
            self.select_to(self.next_boundary(self.cursor()));
        }
        self.replace(None, "");
    }

    /// Replaces `range` — or the text being composed, or the selection — with
    /// `new_text`, leaving the caret after it.
    pub fn replace(&mut self, range: Option<Range<usize>>, new_text: &str) {
        let range = self.target(range);
        self.text.replace_range(range.clone(), new_text);
        let caret = range.start + new_text.len();
        self.selected = caret..caret;
        self.reversed = false;
        self.marked = None;
    }

    /// Like [`Self::replace`], but marks `new_text` as still being composed and
    /// selects `new_selected` within it, as an input method asks.
    pub fn replace_and_mark(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
    ) {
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
}
