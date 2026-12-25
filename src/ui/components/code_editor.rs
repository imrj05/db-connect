//! A multi-line SQL editor: line numbers, syntax colours, and the platform's
//! text input (typing, input methods, the emoji picker), like [`TextField`].
//!
//! Editing rules come from [`EditState`], which works on byte offsets and does
//! not care about lines; line movement lives in `code_lines.rs`. Only the
//! lines in view are shaped each frame, and those shaped lines place the
//! caret, the selection, and map clicks back to offsets.
//!
//! [`TextField`]: super::TextField

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    actions, anchored, deferred, div, fill, point, prelude::*, px, relative, size, svg, App,
    Bounds, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, FontWeight, GlobalElementId, Hsla, KeyBinding,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    ScrollHandle, ScrollWheelEvent, ShapedLine, SharedString, Style, TextRun, UTF16Selection,
    Window,
};

use super::code_lines::{
    drawn_columns, expand_tabs, indentation, line_end, line_of, line_range, line_start,
    line_starts, move_vertically, offset_at_column, position,
};
use super::text_edit::EditState;
use super::typing::{indent_unit, keyword_before, type_text, Typing};
use crate::icons::{IconKind, IconTone};
use crate::sql::{insert_text, lex, word_start, Suggestion, SuggestionKind, Token, TokenKind};
use crate::theme::Theme;

actions!(
    code_editor,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        LineStart,
        LineEnd,
        SelectToLineStart,
        SelectToLineEnd,
        DocumentStart,
        DocumentEnd,
        SelectToDocumentStart,
        SelectToDocumentEnd,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToLineStart,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Newline,
        Indent,
        ShowCharacterPalette,
        Dismiss,
    ]
);

const CONTEXT: &str = "CodeEditor";

/// Settings > Fonts & Themes: the editor's font, size and line height.
fn metrics(cx: &App) -> (SharedString, Pixels, Pixels) {
    let settings = crate::settings::current(cx);
    let size = settings.editor_font_size.clamp(8, 32) as f32;
    // A line is never shorter than its text.
    let line_height = (settings.editor_line_height as f32).clamp(size + 2.0, 64.0);
    (settings.editor_font.into(), px(size), px(line_height))
}
/// Space between the gutter and the text.
const TEXT_INSET: f32 = 8.0;

/// Settings > Editor, as typing uses them.
fn typing(cx: &App) -> (Typing, String, usize) {
    let settings = crate::settings::current(cx);
    let typing = Typing {
        close_brackets: settings.close_brackets,
        uppercase_keywords: settings.uppercase_keywords,
    };
    let width = settings.tab_width.clamp(1, 8) as usize;
    (
        typing,
        indent_unit(settings.indent_with_tabs, settings.tab_width),
        width,
    )
}

/// Registers the editor's keys. `secondary` is ⌘ on macOS and Ctrl elsewhere.
pub fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("home", LineStart, context),
        KeyBinding::new("end", LineEnd, context),
        KeyBinding::new("shift-home", SelectToLineStart, context),
        KeyBinding::new("shift-end", SelectToLineEnd, context),
        KeyBinding::new("secondary-a", SelectAll, context),
        KeyBinding::new("secondary-c", Copy, context),
        KeyBinding::new("secondary-x", Cut, context),
        KeyBinding::new("secondary-v", Paste, context),
        KeyBinding::new("secondary-z", Undo, context),
        KeyBinding::new("secondary-shift-z", Redo, context),
        KeyBinding::new("enter", Newline, context),
        // Tab indents here. Shift-Tab still moves focus out of the editor.
        KeyBinding::new("tab", Indent, context),
        // Closes the completion popup; nothing otherwise.
        KeyBinding::new("escape", Dismiss, context),
    ]);

    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-left", LineStart, context),
        KeyBinding::new("cmd-right", LineEnd, context),
        KeyBinding::new("cmd-shift-left", SelectToLineStart, context),
        KeyBinding::new("cmd-shift-right", SelectToLineEnd, context),
        KeyBinding::new("cmd-up", DocumentStart, context),
        KeyBinding::new("cmd-down", DocumentEnd, context),
        KeyBinding::new("cmd-shift-up", SelectToDocumentStart, context),
        KeyBinding::new("cmd-shift-down", SelectToDocumentEnd, context),
        KeyBinding::new("alt-left", WordLeft, context),
        KeyBinding::new("alt-right", WordRight, context),
        KeyBinding::new("alt-shift-left", SelectWordLeft, context),
        KeyBinding::new("alt-shift-right", SelectWordRight, context),
        KeyBinding::new("alt-backspace", DeleteWordLeft, context),
        KeyBinding::new("alt-delete", DeleteWordRight, context),
        KeyBinding::new("cmd-backspace", DeleteToLineStart, context),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, context),
    ]);

    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-home", DocumentStart, context),
        KeyBinding::new("ctrl-end", DocumentEnd, context),
        KeyBinding::new("ctrl-shift-home", SelectToDocumentStart, context),
        KeyBinding::new("ctrl-shift-end", SelectToDocumentEnd, context),
        KeyBinding::new("ctrl-left", WordLeft, context),
        KeyBinding::new("ctrl-right", WordRight, context),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, context),
        KeyBinding::new("ctrl-delete", DeleteWordRight, context),
        KeyBinding::new("ctrl-y", Redo, context),
    ]);
}

/// The colour a token is drawn in (design.md §15).
fn token_color(kind: TokenKind, theme: Theme) -> Option<Hsla> {
    match kind {
        TokenKind::Keyword | TokenKind::Parameter => Some(theme.code_keyword.into()),
        TokenKind::String => Some(theme.code_string.into()),
        TokenKind::Number => Some(theme.text_muted.into()),
        TokenKind::Comment => Some(theme.text_subtle.into()),
        _ => None,
    }
}

/// The colours of `text` as SQL, for drawing it read-only with
/// `StyledText`: the editor's own colours, so SQL looks the same everywhere.
pub fn sql_highlights(text: &str) -> Vec<(Range<usize>, gpui::HighlightStyle)> {
    let theme = Theme::default();
    lex(text)
        .into_iter()
        .filter_map(|token| {
            let color = token_color(token.kind, theme)?;
            Some((
                token.range,
                gpui::HighlightStyle {
                    color: Some(color),
                    ..Default::default()
                },
            ))
        })
        .collect()
}

/// Suggestions for `text` with the caret at a byte offset; the editor calls it
/// as you type and shows what it returns.
pub type CompletionSource = Rc<dyn Fn(&str, usize) -> Vec<Suggestion>>;

/// design.md §15: rows shown before the list scrolls, and their height.
const COMPLETION_ROWS: usize = 7;
const COMPLETION_ROW_HEIGHT: f32 = 24.0;
const COMPLETION_WIDTH: f32 = 380.0;

/// The open completion popup.
struct Completion {
    items: Vec<Suggestion>,
    highlighted: usize,
    /// Where the word being completed starts; accepting replaces from here to
    /// the caret, and the popup is anchored under it.
    word_start: usize,
    scroll: ScrollHandle,
}

/// What the last frame drew, for mapping the pointer back to text.
struct Layout {
    bounds: Bounds<Pixels>,
    /// Window x where column 0 of the text is drawn, before scrolling.
    text_left: Pixels,
    char_width: Pixels,
    /// The shaped lines in view, with their line numbers.
    lines: Vec<(usize, DrawnLine)>,
}

/// A shaped line whose tabs were drawn as spaces, with the map from the
/// text's byte offsets to the drawn ones.
#[derive(Clone)]
struct DrawnLine {
    shaped: ShapedLine,
    map: Option<Rc<[usize]>>,
}

impl DrawnLine {
    fn drawn(&self, offset: usize) -> usize {
        match &self.map {
            Some(map) => map[offset.min(map.len() - 1)],
            None => offset,
        }
    }

    fn x_for_index(&self, offset: usize) -> Pixels {
        self.shaped.x_for_index(self.drawn(offset))
    }

    /// The text offset nearest `x`; inside a tab, its nearer edge.
    fn closest_index_for_x(&self, x: Pixels) -> usize {
        let drawn = self.shaped.closest_index_for_x(x);
        let Some(map) = &self.map else {
            return drawn;
        };
        let after = map.partition_point(|&at| at < drawn);
        if after >= map.len() {
            return map.len() - 1;
        }
        if after == 0 || map[after] == drawn {
            return after;
        }
        if drawn - map[after - 1] < map[after] - drawn {
            after - 1
        } else {
            after
        }
    }
}

pub struct CodeEditor {
    edit: EditState,
    focus: FocusHandle,
    placeholder: SharedString,
    /// Tokens of `lexed`, the text they were made from.
    tokens: Vec<Token>,
    plain: bool,
    lexed: String,
    /// The column Up and Down aim for across a run of presses.
    goal_column: Option<usize>,
    /// The mouse button is held after pressing in the text.
    selecting: bool,
    /// How far the text is scrolled right and down.
    scroll: Point<Pixels>,
    /// Bring the caret into view on the next frame (after an edit or a move,
    /// but not after the wheel scrolled the view away from it).
    autoscroll: bool,
    layout: Option<Layout>,
    /// The line height the last render used, for mapping the pointer.
    line_height: Pixels,
    completion_source: Option<CompletionSource>,
    completion: Option<Completion>,
}

impl CodeEditor {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            edit: EditState::default(),
            focus: cx.focus_handle().tab_stop(true),
            placeholder: placeholder.into(),
            tokens: Vec::new(),
            plain: false,
            lexed: String::new(),
            goal_column: None,
            selecting: false,
            scroll: Point::default(),
            autoscroll: true,
            layout: None,
            line_height: px(20.0),
            completion_source: None,
            completion: None,
        }
    }

    /// Where suggestions come from. Without one, the editor never completes.
    pub fn set_completion_source(&mut self, source: CompletionSource, cx: &mut Context<Self>) {
        self.completion_source = Some(source);
        self.refresh_completions(false, cx);
    }

    /// Recomputes the popup's suggestions at the caret. With `open`, a closed
    /// popup opens; otherwise only an open one is refreshed. It closes when
    /// nothing matches, or when the one match is exactly what is typed.
    fn refresh_completions(&mut self, open: bool, cx: &mut Context<Self>) {
        let Some(source) = self.completion_source.clone() else {
            return;
        };
        if !open && self.completion.is_none() {
            return;
        }
        let text = self.edit.text();
        let cursor = self.edit.cursor();
        if !self.edit.selected_range().is_empty() || self.edit.marked_range().is_some() {
            self.completion = None;
            return;
        }
        let start = word_start(text, cursor);
        let word = &text[start..cursor];
        let items = source(text, cursor);
        let exact = items.len() == 1 && items[0].label.eq_ignore_ascii_case(word);
        if items.is_empty() || exact {
            self.completion = None;
            cx.notify();
            return;
        }

        // Keep the highlighted item if it is still offered.
        let previous = self
            .completion
            .as_ref()
            .and_then(|c| c.items.get(c.highlighted))
            .map(|item| item.label.clone());
        let highlighted = previous
            .and_then(|label| items.iter().position(|item| item.label == label))
            .unwrap_or(0);
        let scroll = self.completion.take().map(|c| c.scroll).unwrap_or_default();
        scroll.scroll_to_item(highlighted);
        self.completion = Some(Completion {
            items,
            highlighted,
            word_start: start,
            scroll,
        });
        cx.notify();
    }

    fn step_completion(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(completion) = &mut self.completion {
            let count = completion.items.len() as isize;
            completion.highlighted =
                (completion.highlighted as isize + step).rem_euclid(count) as usize;
            completion.scroll.scroll_to_item(completion.highlighted);
            cx.notify();
        }
    }

    /// Replaces the word being typed with suggestion `index`.
    fn accept_completion(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(completion) = self.completion.take() else {
            return;
        };
        let Some(item) = completion.items.get(index) else {
            return;
        };
        let insert = insert_text(item);
        let range = completion.word_start..self.edit.cursor();
        self.edit(cx, |edit| edit.replace(Some(range), &insert));
    }

    pub fn text(&self) -> &str {
        self.edit.text()
    }

    /// Replaces the text, caret at the end, with a fresh undo history.
    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.edit(cx, |edit| edit.set_text(text));
    }

    /// ⌘I: lays out the selection, or all of the text, as one undo step.
    pub fn format_sql(&mut self, cx: &mut Context<Self>) {
        let selected = self.edit.selected_range();
        let range = if selected.is_empty() {
            0..self.edit.text().len()
        } else {
            selected
        };
        let formatted = crate::sql::format(&self.edit.text()[range.clone()]);
        if formatted != self.edit.text()[range.clone()] {
            self.edit(cx, |edit| edit.replace_range(range, &formatted));
        }
    }

    /// The caret's byte offset.
    pub fn cursor(&self) -> usize {
        self.edit.cursor()
    }

    /// The selected text's byte range; empty when nothing is selected.
    pub fn selected_range(&self) -> Range<usize> {
        self.edit.selected_range()
    }

    /// Multiline text without SQL highlighting or automatic text substitutions.
    pub fn plain(cx: &mut Context<Self>) -> Self {
        Self {
            plain: true,
            ..Self::new("", cx)
        }
    }

    /// 1-based line and column of the caret, for the readout.
    pub fn position(&self) -> (usize, usize) {
        position(self.edit.text(), self.edit.cursor())
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if !self.plain && self.lexed != self.edit.text() {
            self.lexed = self.edit.text().to_string();
            self.tokens = lex(&self.lexed);
        }
        self.autoscroll = true;
        cx.notify();
    }

    /// Applies a change that isn't an Up/Down move, which forgets the goal
    /// column.
    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut EditState)) {
        change(&mut self.edit);
        self.goal_column = None;
        // Anything but typing closes the popup; typing reopens it below.
        self.completion = None;
        self.changed(cx);
    }

    fn vertical(&mut self, lines: isize, extend: bool, cx: &mut Context<Self>) {
        let selected = self.edit.selected_range();
        // Without Shift, a selection collapses towards the direction of travel.
        let from = match (extend, selected.is_empty(), lines < 0) {
            (false, false, true) => selected.start,
            (false, false, false) => selected.end,
            _ => self.edit.cursor(),
        };
        let (offset, goal) = move_vertically(self.edit.text(), from, lines, self.goal_column);
        if extend {
            self.edit.select_to(offset);
        } else {
            self.edit.move_to(offset);
        }
        self.goal_column = Some(goal);
        self.changed(cx);
    }

    fn place_caret(&mut self, offset: usize, extend: bool, cx: &mut Context<Self>) {
        self.edit(cx, |edit| {
            if extend {
                edit.select_to(offset)
            } else {
                edit.move_to(offset)
            }
        });
    }

    fn line_start_of_cursor(&self) -> usize {
        line_start(self.edit.text(), self.edit.cursor())
    }

    fn line_end_of_cursor(&self) -> usize {
        line_end(self.edit.text(), self.edit.cursor())
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.edit.selected_text();
        if !selected.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(selected.to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        self.copy(&Copy, window, cx);
        self.edit(cx, EditState::delete_selection);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            // Windows line endings become plain line breaks.
            let text = text.replace("\r\n", "\n");
            self.edit(cx, |edit| edit.paste(&text));
        }
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(completion) = &self.completion {
            let index = completion.highlighted;
            self.accept_completion(index, cx);
            return;
        }
        // The new line starts at the current line's indentation.
        let indent = indentation(self.edit.text(), self.edit.cursor()).to_string();
        let (typing, _, _) = typing(cx);
        let cursor = self.edit.cursor();
        let keyword =
            (!self.plain && typing.uppercase_keywords && self.edit.selected_range().is_empty())
                .then(|| keyword_before(self.edit.text(), cursor, "\n"))
                .flatten();
        self.edit(cx, |edit| match keyword {
            Some((word, upper)) => {
                edit.replace(Some(word.start..cursor), &format!("{upper}\n{indent}"))
            }
            None => edit.replace(None, &format!("\n{indent}")),
        });
    }

    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = self.line_start_of_cursor();
        self.edit(cx, |edit| {
            if edit.selected_range().is_empty() {
                edit.select_to(start);
            }
            edit.delete_selection();
        });
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        let offset = self.offset_for_position(event.position);

        match event.click_count {
            2 => {
                self.selecting = false;
                self.edit(cx, |edit| edit.select_range(edit.word_range_at(offset)));
            }
            count if count >= 3 => {
                // Triple-click selects the whole line, with its line break.
                self.selecting = false;
                let text = self.edit.text();
                let start = line_start(text, offset);
                let end = (line_end(text, offset) + 1).min(text.len());
                self.edit(cx, |edit| edit.select_range(start..end));
            }
            _ => {
                self.selecting = true;
                self.place_caret(offset, event.modifiers.shift, cx);
            }
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            let offset = self.offset_for_position(event.position);
            self.place_caret(offset, true, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(self.line_height);
        self.scroll.x -= delta.x;
        self.scroll.y -= delta.y;
        // The frame clamps the offsets; the caret may now be out of view.
        self.autoscroll = false;
        self.completion = None;
        cx.notify();
    }

    /// The text offset nearest a window position, from the last frame.
    fn offset_for_position(&self, position: Point<Pixels>) -> usize {
        let text = self.edit.text();
        let Some(layout) = &self.layout else {
            return text.len();
        };
        let starts = line_starts(text);
        let line_height = self.line_height;
        let y = position.y - layout.bounds.top() + self.scroll.y;
        let line = ((y / line_height).floor().max(0.0) as usize).min(starts.len() - 1);
        let x = (position.x - layout.text_left + self.scroll.x).max(px(0.0));

        let range = line_range(text, &starts, line);
        match layout.lines.iter().find(|(number, _)| *number == line) {
            Some((_, shaped)) => range.start + shaped.closest_index_for_x(x).min(range.len()),
            None => {
                let column = (x / layout.char_width).round() as usize;
                offset_at_column(text, &starts, line, column)
            }
        }
    }

    /// Window bounds of `offset`'s caret position, if its line is in view.
    fn caret_bounds(&self, offset: usize) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let text = self.edit.text();
        let starts = line_starts(text);
        let line = line_of(&starts, offset);
        let (_, shaped) = layout.lines.iter().find(|(number, _)| *number == line)?;
        let x = shaped.x_for_index(offset - starts[line]);
        Some(Bounds::new(
            point(
                layout.text_left + x - self.scroll.x,
                layout.bounds.top() + self.line_height * line as f32 - self.scroll.y,
            ),
            size(px(1.0), self.line_height),
        ))
    }
}

impl CodeEditor {
    /// The completion list, anchored under the start of the word being typed
    /// and drawn above everything else.
    fn completion_popup(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let completion = self.completion.as_ref()?;
        let anchor = self.caret_bounds(completion.word_start)?;
        let theme = Theme::default();

        let rows = completion.items.iter().enumerate().map(|(index, item)| {
            let highlighted = index == completion.highlighted;
            let (label_color, detail_color) = if highlighted {
                (theme.accent_text, theme.accent_text)
            } else {
                (theme.text, theme.text_muted)
            };
            let tone = if highlighted {
                IconTone::OnAccent
            } else {
                IconTone::Muted
            };
            // design.md §15: key for a primary key, grid for `*` and tables,
            // a letter for the rest.
            let icon = match item.kind {
                SuggestionKind::Column if item.primary_key => Some(IconKind::Key),
                SuggestionKind::Wildcard | SuggestionKind::Table => Some(IconKind::TableCells),
                _ => None,
            };
            let glyph = match item.kind {
                SuggestionKind::Column => "c",
                SuggestionKind::Function => "ƒ",
                SuggestionKind::Keyword => "k",
                _ => "",
            };

            div()
                .id(ElementId::Name(format!("completion-{index}").into()))
                .h(px(COMPLETION_ROW_HEIGHT))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_2()
                .px(px(8.0))
                .when(highlighted, |row| row.bg(theme.selection_muted))
                .when(!highlighted, |row| {
                    row.hover(move |style| style.bg(theme.hover))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, _, _, cx| {
                        cx.stop_propagation();
                        editor.accept_completion(index, cx);
                    }),
                )
                .child(
                    div()
                        .size(px(16.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.0))
                        .text_color(detail_color)
                        .children(icon.map(|icon| {
                            svg()
                                .path(icon.path(tone))
                                .size(px(14.0))
                                .text_color(detail_color)
                                .into_any_element()
                        }))
                        .when(icon.is_none(), |slot| slot.child(glyph)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(label_color)
                        .child(item.label.clone()),
                )
                .children(item.detail.clone().map(|detail| {
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(detail_color)
                        .child(detail)
                }))
        });

        let visible = completion.items.len().min(COMPLETION_ROWS) as f32;
        let list = div()
            .id("completions")
            .w(px(COMPLETION_WIDTH))
            .h(px(COMPLETION_ROW_HEIGHT * visible + 8.0))
            .py(px(4.0))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&completion.scroll)
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(10.0))
            .font_weight(FontWeight::NORMAL)
            .occlude()
            .children(rows);

        Some(
            deferred(
                anchored()
                    .position(point(anchor.left() - px(8.0), anchor.bottom() + px(2.0)))
                    .snap_to_window_with_margin(px(8.0))
                    .child(list),
            )
            .with_priority(1),
        )
    }
}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for CodeEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.edit.range_from_utf16(&range_utf16);
        actual_range.replace(self.edit.range_to_utf16(&range));
        Some(self.edit.text()[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.edit.range_to_utf16(&self.edit.selected_range()),
            reversed: self.edit.is_reversed(),
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.edit
            .marked_range()
            .map(|range| self.edit.range_to_utf16(&range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.edit.unmark();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.map(|range| self.edit.range_from_utf16(&range));
        if self.plain {
            self.edit(cx, |edit| edit.replace(range, new_text));
            return;
        }
        let (typing, _, _) = typing(cx);
        self.edit(cx, |edit| type_text(edit, range, new_text, typing));
        // design.md §15: typing an identifier character or `.` opens the popup.
        let completes = !new_text.is_empty()
            && new_text
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '.');
        if completes {
            self.refresh_completions(true, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.map(|range| self.edit.range_from_utf16(&range));
        let selected = new_selected_range_utf16.map(|range| {
            let inserted = EditState::new(new_text);
            inserted.range_from_utf16(&range)
        });
        self.edit(cx, |edit| edit.replace_and_mark(range, new_text, selected));
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.edit.range_from_utf16(&range_utf16);
        let start = self.caret_bounds(range.start)?;
        let end = self.caret_bounds(range.end).unwrap_or(start);
        Some(Bounds::from_corners(
            start.origin,
            point(end.right(), start.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.layout.as_ref()?;
        let offset = self.offset_for_position(point);
        Some(self.edit.offset_to_utf16(offset))
    }
}

impl Render for CodeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (family, font_size, line_height) = metrics(cx);
        self.line_height = line_height;
        // The popup belongs to typing here: once focus moves on (to a name
        // field, the grid, another tab), it goes, rather than float over text
        // that isn't being edited.
        if self.completion.is_some() && !self.focus.is_focused(window) {
            self.completion = None;
        }
        let theme = Theme::default();

        macro_rules! on {
            ($div:expr, $action:ty, |$this:ident, $cx:ident| $body:expr) => {
                $div.on_action(cx.listener(|$this, _: &$action, _, $cx| $body))
            };
        }

        let mut root = div()
            .id("code-editor")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .cursor(CursorStyle::IBeam)
            .bg(theme.surface)
            .font_family(family)
            .text_size(font_size)
            .line_height(line_height)
            .text_color(theme.text)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(|_, _: &ShowCharacterPalette, window, _| {
                window.show_character_palette()
            }));

        root = on!(root, Backspace, |this, cx| {
            let open = this.completion.is_some();
            this.edit(cx, EditState::backspace);
            if open {
                this.refresh_completions(true, cx);
            }
        });
        root = on!(root, Delete, |this, cx| this.edit(cx, EditState::delete));
        root = on!(root, Left, |this, cx| this.edit(cx, EditState::move_left));
        root = on!(root, Right, |this, cx| this.edit(cx, EditState::move_right));
        root = on!(root, SelectLeft, |this, cx| this
            .edit(cx, EditState::select_left));
        root = on!(root, SelectRight, |this, cx| this
            .edit(cx, EditState::select_right));
        root = on!(root, Up, |this, cx| if this.completion.is_some() {
            this.step_completion(-1, cx)
        } else {
            this.vertical(-1, false, cx)
        });
        root = on!(root, Down, |this, cx| if this.completion.is_some() {
            this.step_completion(1, cx)
        } else {
            this.vertical(1, false, cx)
        });
        root = on!(root, Dismiss, |this, cx| {
            if this.completion.take().is_some() {
                cx.notify();
            }
        });
        root = on!(root, SelectUp, |this, cx| this.vertical(-1, true, cx));
        root = on!(root, SelectDown, |this, cx| this.vertical(1, true, cx));
        root = on!(root, LineStart, |this, cx| {
            let offset = this.line_start_of_cursor();
            this.place_caret(offset, false, cx)
        });
        root = on!(root, LineEnd, |this, cx| {
            let offset = this.line_end_of_cursor();
            this.place_caret(offset, false, cx)
        });
        root = on!(root, SelectToLineStart, |this, cx| {
            let offset = this.line_start_of_cursor();
            this.place_caret(offset, true, cx)
        });
        root = on!(root, SelectToLineEnd, |this, cx| {
            let offset = this.line_end_of_cursor();
            this.place_caret(offset, true, cx)
        });
        root = on!(root, DocumentStart, |this, cx| this
            .place_caret(0, false, cx));
        root = on!(root, SelectToDocumentStart, |this, cx| this
            .place_caret(0, true, cx));
        root = on!(root, DocumentEnd, |this, cx| {
            let end = this.edit.text().len();
            this.place_caret(end, false, cx)
        });
        root = on!(root, SelectToDocumentEnd, |this, cx| {
            let end = this.edit.text().len();
            this.place_caret(end, true, cx)
        });
        root = on!(root, WordLeft, |this, cx| this
            .edit(cx, EditState::move_word_left));
        root = on!(root, WordRight, |this, cx| this
            .edit(cx, EditState::move_word_right));
        root = on!(root, SelectWordLeft, |this, cx| this
            .edit(cx, EditState::select_word_left));
        root = on!(root, SelectWordRight, |this, cx| this
            .edit(cx, EditState::select_word_right));
        root = on!(root, DeleteWordLeft, |this, cx| this
            .edit(cx, EditState::delete_word_left));
        root = on!(root, DeleteWordRight, |this, cx| this
            .edit(cx, EditState::delete_word_right));
        root = on!(root, SelectAll, |this, cx| this
            .edit(cx, EditState::select_all));
        root = on!(root, Undo, |this, cx| this.edit(cx, |edit| {
            edit.undo();
        }));
        root = on!(root, Redo, |this, cx| this.edit(cx, |edit| {
            edit.redo();
        }));
        root = on!(root, Indent, |this, cx| {
            if let Some(completion) = &this.completion {
                let index = completion.highlighted;
                this.accept_completion(index, cx);
            } else {
                let (typing, indent, _) = typing(cx);
                this.edit(cx, |edit| type_text(edit, None, &indent, typing));
            }
        });

        let popup = self.completion_popup(cx);
        root.child(EditorElement {
            editor: cx.entity(),
        })
        .children(popup)
    }
}

/// Draws the gutter, the visible lines, the selection, and the caret.
struct EditorElement {
    editor: Entity<CodeEditor>,
}

struct Prepaint {
    gutter_width: Pixels,
    text_left: Pixels,
    char_width: Pixels,
    scroll: Point<Pixels>,
    /// (line number, shaped text, shaped number, top y)
    lines: Vec<(usize, DrawnLine, ShapedLine, Pixels)>,
    selections: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
    marked: Option<PaintQuad>,
    placeholder: Option<ShapedLine>,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let theme = Theme::default();
        let editor = self.editor.read(cx);
        let text = editor.edit.text();
        let style = window.text_style();
        let font = style.font();
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let line_height = editor.line_height;
        let text_color = style.color;
        let shape = |window: &mut Window, content: SharedString, runs: &[TextRun]| {
            window
                .text_system()
                .shape_line(content, font_size, runs, None)
        };
        let run = |len: usize, color: Hsla| TextRun {
            len,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };

        let char_width = shape(window, "0".into(), &[run(1, text_color)]).width;
        let starts = line_starts(text);
        let digits = starts.len().to_string().len().max(2);
        let gutter_width = char_width * digits as f32 + px(24.0);
        let text_left = bounds.left() + gutter_width + px(TEXT_INSET);
        let view_width = (bounds.size.width - gutter_width - px(TEXT_INSET)).max(px(0.0));
        let view_height = bounds.size.height;

        // Keep the caret in view after an edit or a move.
        let cursor = editor.edit.cursor();
        let caret_line = line_of(&starts, cursor);
        let (_, _, tab_width) = typing(cx);
        let caret_column = drawn_columns(&text[starts[caret_line]..cursor], tab_width);
        let mut scroll = editor.scroll;
        if editor.autoscroll {
            let top = line_height * caret_line as f32;
            if top < scroll.y {
                scroll.y = top;
            } else if top + line_height > scroll.y + view_height {
                scroll.y = top + line_height - view_height;
            }
            let x = char_width * caret_column as f32;
            if x < scroll.x {
                scroll.x = x;
            } else if x + char_width > scroll.x + view_width {
                scroll.x = x + char_width - view_width;
            }
        }
        let widest = (0..starts.len())
            .map(|line| drawn_columns(&text[line_range(text, &starts, line)], tab_width))
            .max()
            .unwrap_or(0);
        let max_x = (char_width * widest as f32 + char_width * 2.0 - view_width).max(px(0.0));
        // Room for one blank line past the end, so the last line isn't stuck
        // to the bottom edge.
        let max_y = (line_height * (starts.len() + 1) as f32 - view_height).max(px(0.0));
        scroll.x = scroll.x.clamp(px(0.0), max_x);
        scroll.y = scroll.y.clamp(px(0.0), max_y);

        let first = (scroll.y / line_height).floor() as usize;
        let last = (((scroll.y + view_height) / line_height).ceil() as usize).min(starts.len() - 1);

        let selected = editor.edit.selected_range();
        let marked = editor.edit.marked_range();
        let tokens = &editor.tokens;
        let mut lines = Vec::new();
        let mut selections = Vec::new();
        let mut caret = None;
        let mut marked_quad = None;

        for line in first..=last {
            let range = line_range(text, &starts, line);
            let top = bounds.top() + line_height * line as f32 - scroll.y;

            // Runs: token colours where tokens overlap the line, plain text
            // between them.
            let (drawn, map) = expand_tabs(&text[range.clone()], tab_width);
            // A run's length in drawn bytes, from text offsets.
            let len = |from: usize, to: usize| match &map {
                Some(map) => map[to - range.start] - map[from - range.start],
                None => to - from,
            };
            let mut runs = Vec::new();
            let mut at = range.start;
            let from = tokens.partition_point(|token| token.range.end <= range.start);
            for token in &tokens[from..] {
                if token.range.start >= range.end {
                    break;
                }
                let Some(color) = token_color(token.kind, theme) else {
                    continue;
                };
                let start = token.range.start.max(range.start);
                let end = token.range.end.min(range.end);
                if start > at {
                    runs.push(run(len(at, start), text_color));
                }
                runs.push(run(len(start, end), color));
                at = end;
            }
            if range.end > at {
                runs.push(run(len(at, range.end), text_color));
            }
            let shaped = DrawnLine {
                shaped: shape(window, drawn.into(), &runs),
                map: map.map(Rc::from),
            };

            let x = |offset: usize| text_left - scroll.x + shaped.x_for_index(offset - range.start);

            // The selection on this line; past the line's end it covers the
            // line break with a little extra width.
            let start = selected.start.max(range.start);
            let end = selected.end.min(range.end);
            let through_break = selected.end > range.end && selected.start <= range.end;
            if start < end || (through_break && start <= range.end) {
                let right = x(end)
                    + if through_break {
                        char_width / 2.0
                    } else {
                        px(0.0)
                    };
                selections.push(fill(
                    Bounds::from_corners(point(x(start), top), point(right, top + line_height)),
                    theme.text_selection,
                ));
            }

            if line == caret_line {
                caret = Some(fill(
                    Bounds::new(point(x(cursor), top), size(px(1.5), line_height)),
                    theme.accent,
                ));
            }

            // Text an input method is still composing is underlined.
            if let Some(marked) = &marked {
                let start = marked.start.max(range.start);
                let end = marked.end.min(range.end);
                if start < end {
                    marked_quad = Some(fill(
                        Bounds::from_corners(
                            point(x(start), top + line_height - px(2.0)),
                            point(x(end), top + line_height - px(1.0)),
                        ),
                        text_color,
                    ));
                }
            }

            let number_color = if line == caret_line {
                theme.text_muted
            } else {
                theme.text_subtle
            };
            let label = (line + 1).to_string();
            let number = shape(
                window,
                label.clone().into(),
                &[run(label.len(), number_color.into())],
            );
            lines.push((line, shaped, number, top));
        }

        let placeholder = text.is_empty().then(|| {
            let content = editor.placeholder.clone();
            let len = content.len();
            shape(window, content, &[run(len, theme.text_subtle.into())])
        });

        Prepaint {
            gutter_width,
            text_left,
            char_width,
            scroll,
            lines,
            selections,
            caret,
            marked: marked_quad,
            placeholder,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let theme = Theme::default();
        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        let line_height = self.editor.read(cx).line_height;

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            // Gutter: a muted strip with right-aligned line numbers.
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin,
                    size(prepaint.gutter_width, bounds.size.height),
                ),
                theme.surface_muted,
            ));
            window.paint_quad(fill(
                Bounds::new(
                    point(
                        bounds.left() + prepaint.gutter_width - px(1.0),
                        bounds.top(),
                    ),
                    size(px(1.0), bounds.size.height),
                ),
                theme.border_subtle,
            ));
            for (_, _, number, top) in &prepaint.lines {
                let x = bounds.left() + prepaint.gutter_width - px(12.0) - number.width;
                let _ = number.paint(point(x, *top), line_height, window, cx);
            }

            // Text, clipped to the area right of the gutter.
            let text_area = Bounds::from_corners(
                point(bounds.left() + prepaint.gutter_width, bounds.top()),
                bounds.bottom_right(),
            );
            window.with_content_mask(Some(ContentMask { bounds: text_area }), |window| {
                for selection in prepaint.selections.drain(..) {
                    window.paint_quad(selection);
                }
                if let Some(placeholder) = &prepaint.placeholder {
                    let _ = placeholder.paint(
                        point(prepaint.text_left, bounds.top()),
                        line_height,
                        window,
                        cx,
                    );
                }
                for (_, shaped, _, top) in &prepaint.lines {
                    let origin = point(prepaint.text_left - prepaint.scroll.x, *top);
                    let _ = shaped.shaped.paint(origin, line_height, window, cx);
                }
                if let Some(marked) = prepaint.marked.take() {
                    window.paint_quad(marked);
                }
                if focus.is_focused(window) {
                    if let Some(caret) = prepaint.caret.take() {
                        window.paint_quad(caret);
                    }
                }
            });
        });

        let lines = prepaint
            .lines
            .iter()
            .map(|(line, shaped, _, _)| (*line, shaped.clone()))
            .collect();
        let layout = Layout {
            bounds,
            text_left: prepaint.text_left,
            char_width: prepaint.char_width,
            lines,
        };
        let scroll = prepaint.scroll;
        self.editor.update(cx, |editor, _| {
            editor.layout = Some(layout);
            editor.scroll = scroll;
            editor.autoscroll = false;
        });
    }
}
