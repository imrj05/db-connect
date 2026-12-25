//! A single-line text input.
//!
//! Built on GPUI's platform input handler, so typing, input methods, dead keys,
//! and the emoji picker arrive the way the OS sends them. The text is shaped once
//! per frame and that one layout positions the caret, paints the selection, and
//! maps clicks back to offsets, so the caret is always drawn where the next
//! character will go. Editing rules live in [`EditState`]; the right-click menu's
//! items and enabled states live in `edit_menu.rs`.

use std::ops::Range;

use gpui::{
    actions, anchored, deferred, div, fill, point, prelude::*, px, relative, rgba, size,
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, ContentMask, Context, CursorStyle,
    DragMoveEvent, ElementId, ElementInputHandler, Entity, EntityId, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla, KeyBinding, LayoutId, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    ShapedLine, SharedString, Style, Subscription, TextRun, UTF16Selection, UnderlineStyle,
    WeakEntity, Window,
};

use super::edit_menu::{self, MenuContext, MenuItem};
use super::text_edit::{single_line, EditState};
use crate::theme::{Theme, RADIUS_LG, RADIUS_MD, RADIUS_SM};

actions!(
    text_field,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        SelectToHome,
        SelectToEnd,
        Copy,
        Cut,
        Paste,
        ShowCharacterPalette,
        FocusNext,
        FocusPrevious,
        Confirm,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToStart,
        Undo,
        Redo,
        MenuUp,
        MenuDown,
        Dismiss,
    ]
);

/// The key context the bindings in [`bind_keys`] apply in.
const CONTEXT: &str = "TextField";

/// Registers the field's keyboard shortcuts. Call once at startup.
///
/// `secondary` is ⌘ on macOS and Ctrl elsewhere.
pub fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("shift-home", SelectToHome, context),
        KeyBinding::new("shift-end", SelectToEnd, context),
        KeyBinding::new("secondary-a", SelectAll, context),
        KeyBinding::new("secondary-c", Copy, context),
        KeyBinding::new("secondary-x", Cut, context),
        KeyBinding::new("secondary-v", Paste, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new("secondary-z", Undo, context),
        KeyBinding::new("secondary-shift-z", Redo, context),
        // Only act while the right-click menu is open; otherwise they pass on.
        KeyBinding::new("up", MenuUp, context),
        KeyBinding::new("down", MenuDown, context),
        KeyBinding::new("escape", Dismiss, context),
    ]);

    // Window-wide, so Tab also works before anything has focus; the workspace
    // root handles it then, and a focused field handles it otherwise.
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
    ]);

    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-left", Home, context),
        KeyBinding::new("cmd-right", End, context),
        KeyBinding::new("cmd-shift-left", SelectToHome, context),
        KeyBinding::new("cmd-shift-right", SelectToEnd, context),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, context),
        KeyBinding::new("alt-left", WordLeft, context),
        KeyBinding::new("alt-right", WordRight, context),
        KeyBinding::new("alt-shift-left", SelectWordLeft, context),
        KeyBinding::new("alt-shift-right", SelectWordRight, context),
        KeyBinding::new("alt-backspace", DeleteWordLeft, context),
        KeyBinding::new("alt-delete", DeleteWordRight, context),
        KeyBinding::new("cmd-backspace", DeleteToStart, context),
    ]);

    // Windows and Linux use Ctrl for word movement, and Ctrl-Y for redo.
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-left", WordLeft, context),
        KeyBinding::new("ctrl-right", WordRight, context),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, context),
        KeyBinding::new("ctrl-delete", DeleteWordRight, context),
        KeyBinding::new("ctrl-y", Redo, context),
    ]);
}

/// Emitted when Enter is pressed in the field, for the view that owns it to act
/// on — a form submits, a search runs. The field itself does nothing with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Submitted;

/// Emitted when Escape is pressed with no menu open, for a view that shows the
/// field only while asking for something (a name) to put it away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

/// Selected text being dragged, from the field it came from.
#[derive(Clone)]
struct DraggedText {
    source: WeakEntity<TextField>,
    source_id: EntityId,
    text: String,
    range: Range<usize>,
    /// The source's whole text when the drag began. If it changed before the
    /// drop, the source is left alone rather than deleting the wrong range.
    source_text: String,
}

/// The label that follows the pointer during a drag.
struct DragPreview {
    text: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        div()
            .max_w(px(240.0))
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(RADIUS_SM))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_size(px(13.0))
            .text_color(theme.text)
            .truncate()
            .child(self.text.clone())
    }
}

/// Whether the drop copies instead of moving: Option on macOS, Ctrl elsewhere,
/// as in native text fields.
fn copies(modifiers: Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.alt
    } else {
        modifiers.control
    }
}

/// An open right-click menu.
#[derive(Clone, Copy, Debug)]
struct OpenMenu {
    /// Where the click was, in window coordinates.
    position: Point<Pixels>,
    /// The item under the pointer or chosen with the arrow keys.
    highlighted: Option<usize>,
}

pub struct TextField {
    edit: EditState,
    menu: Option<OpenMenu>,
    placeholder: SharedString,
    focus: FocusHandle,
    masked: bool,
    /// Drawn to fill a grid cell: no rounding, no outer focus ring.
    inline: bool,
    /// True while the mouse button is held after pressing inside the field.
    selecting: bool,
    /// How far the text is scrolled left, so the caret stays visible in long values.
    scroll_x: Pixels,
    /// The last frame's shaped line and its bounds, for mapping clicks to offsets.
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// Set by a click that is about to focus the field, so the focus listener
    /// leaves the caret where the click put it instead of selecting everything.
    focused_by_mouse: bool,
    /// Where dragged text would land, while a drag is over this field.
    drop_offset: Option<usize>,
    /// Select the contents when focus arrives from the keyboard, and close the
    /// menu when focus leaves. Created on the first render, because registering
    /// them needs the window.
    _focus_listeners: Vec<Subscription>,
}

impl TextField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            edit: EditState::default(),
            menu: None,
            placeholder: placeholder.into(),
            // A tab stop: Tab and Shift-Tab move between fields in the order they
            // are drawn, which for a form is top-to-bottom, left-to-right.
            focus: cx.focus_handle().tab_stop(true),
            masked: false,
            inline: false,
            selecting: false,
            scroll_x: px(0.0),
            last_layout: None,
            last_bounds: None,
            focused_by_mouse: false,
            drop_offset: None,
            _focus_listeners: Vec::new(),
        }
    }

    /// Starts the field with `text` already entered.
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.edit.set_text(text);
        self
    }

    /// Renders the contents as bullets, for secrets such as passwords. A masked
    /// field still accepts paste, but never copies or cuts its contents.
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    /// Fills the element it is drawn in, as a grid cell's editor does: square,
    /// always outlined in the accent, in the grid's monospace font.
    pub fn inline(mut self) -> Self {
        self.inline = true;
        self
    }

    pub fn text(&self) -> &str {
        self.edit.text()
    }

    /// What the empty field says, such as a palette asking for a name.
    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.edit.set_text(text);
        cx.notify();
    }

    /// Selects the whole text, so typing replaces it.
    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, EditState::select_all);
    }

    /// Applies an edit and redraws. Any edit or caret move closes the menu, as
    /// typing does in a native field.
    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut EditState)) {
        change(&mut self.edit);
        self.menu = None;
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, EditState::backspace);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, EditState::delete);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, EditState::move_left);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, EditState::move_right);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, EditState::select_left);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, EditState::select_right);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, EditState::select_all);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, |edit| edit.move_to(0));
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, |edit| edit.move_to(edit.text().len()));
    }

    fn select_to_home(&mut self, _: &SelectToHome, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, |edit| edit.select_to(0));
    }

    fn select_to_end(&mut self, _: &SelectToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, |edit| edit.select_to(edit.text().len()));
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.run(MenuItem::Copy, cx);
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        self.run(MenuItem::Cut, cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        self.run(MenuItem::Paste, cx);
    }

    /// Runs a command shared by the keyboard shortcuts and the menu, then
    /// closes the menu.
    fn run(&mut self, item: MenuItem, cx: &mut Context<Self>) {
        let selected = !self.edit.selected_range().is_empty();
        match item {
            MenuItem::Undo => {
                self.edit.undo();
            }
            MenuItem::Redo => {
                self.edit.redo();
            }
            MenuItem::Copy | MenuItem::Cut if self.masked || !selected => {}
            MenuItem::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.edit.selected_text().to_string(),
                ));
            }
            MenuItem::Cut => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.edit.selected_text().to_string(),
                ));
                self.edit.delete_selection();
            }
            MenuItem::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.edit.paste(&single_line(&text));
                }
            }
            MenuItem::SelectAll => self.edit.select_all(),
        }
        self.menu = None;
        cx.notify();
    }

    /// What the menu needs to know to enable its items.
    fn menu_context(&self, cx: &App) -> MenuContext {
        MenuContext {
            has_text: !self.edit.text().is_empty(),
            has_selection: !self.edit.selected_range().is_empty(),
            masked: self.masked,
            can_undo: self.edit.can_undo(),
            can_redo: self.edit.can_redo(),
            can_paste: cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .is_some_and(|text| !text.is_empty()),
        }
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    fn step_menu(&mut self, step: isize, cx: &mut Context<Self>) {
        let context = self.menu_context(cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.highlighted = edit_menu::step_highlight(menu.highlighted, step, &context);
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    fn menu_up(&mut self, _: &MenuUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step_menu(-1, cx);
    }

    fn menu_down(&mut self, _: &MenuDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step_menu(1, cx);
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            self.close_menu(cx);
        } else {
            cx.emit(Cancelled);
            cx.propagate();
        }
    }

    /// Right-click: focus the field, put the caret under the pointer unless the
    /// click lands in the current selection, and open the menu there.
    fn on_right_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus.is_focused(window) {
            self.focused_by_mouse = true;
            window.focus(&self.focus);
        }

        let offset = self.offset_for_position(event.position);
        let selected = self.edit.selected_range();
        if selected.is_empty() || !(selected.start..=selected.end).contains(&offset) {
            self.edit.move_to(offset);
        }

        self.menu = Some(OpenMenu {
            position: event.position,
            highlighted: None,
        });
        cx.notify();
    }

    /// The open menu, drawn above everything else at the click position.
    fn render_menu(&self, menu: OpenMenu, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::default();
        let context = self.menu_context(cx);
        let mut index = 0;
        let mut panel = div()
            .id("text-field-menu")
            // Blocks the field underneath, so clicking an item never also
            // moves the caret.
            .occlude()
            .on_mouse_down_out(cx.listener(|field, _, _, cx| field.close_menu(cx)))
            .w(px(200.0))
            .p(px(4.0))
            .flex()
            .flex_col()
            .rounded(px(RADIUS_LG))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_size(px(13.0));

        for entry in edit_menu::LAYOUT {
            let Some(item) = *entry else {
                panel = panel.child(div().h(px(1.0)).my(px(4.0)).bg(theme.border_subtle));
                continue;
            };

            let position = index;
            index += 1;
            let enabled = item.is_enabled(&context);
            let highlighted = enabled && menu.highlighted == Some(position);

            let (label_color, shortcut_color) = if !enabled {
                (theme.text_subtle, theme.text_subtle)
            } else {
                (theme.text, theme.text_muted)
            };

            let mut row = div()
                .id(("text-field-menu-item", position))
                .h(px(24.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .rounded(px(RADIUS_SM))
                .child(div().text_color(label_color).child(item.label()))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(shortcut_color)
                        .child(item.shortcut()),
                );

            if highlighted {
                row = row.bg(theme.selection_muted);
            }
            if enabled {
                row = row
                    .on_mouse_move(cx.listener(move |field, _, _, cx| {
                        if let Some(menu) = field.menu.as_mut() {
                            if menu.highlighted != Some(position) {
                                menu.highlighted = Some(position);
                                cx.notify();
                            }
                        }
                    }))
                    .on_click(cx.listener(move |field, _, _, cx| field.run(item, cx)));
            }

            panel = panel.child(row);
        }

        deferred(
            anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.0))
                .child(panel),
        )
        .with_priority(1)
        .into_any_element()
    }

    fn focus_next(&mut self, _: &FocusNext, window: &mut Window, _: &mut Context<Self>) {
        window.focus_next();
    }

    /// Runs a word-wise edit, or its whole-line version in a masked field: word
    /// boundaries inside a password would reveal where its words break.
    fn by_word(
        &mut self,
        cx: &mut Context<Self>,
        word: fn(&mut EditState),
        line: impl FnOnce(&mut EditState),
    ) {
        if self.masked {
            self.edit(cx, line);
        } else {
            self.edit(cx, word);
        }
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.by_word(cx, EditState::move_word_left, |edit| edit.move_to(0));
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.by_word(cx, EditState::move_word_right, |edit| {
            edit.move_to(edit.text().len())
        });
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.by_word(cx, EditState::select_word_left, |edit| edit.select_to(0));
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.by_word(cx, EditState::select_word_right, |edit| {
            edit.select_to(edit.text().len())
        });
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.by_word(cx, EditState::delete_word_left, EditState::delete_to_start);
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.by_word(cx, EditState::delete_word_right, |edit| {
            edit.select_to(edit.text().len());
            edit.delete_selection();
        });
    }

    fn delete_to_start(&mut self, _: &DeleteToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, EditState::delete_to_start);
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.run(MenuItem::Undo, cx);
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.run(MenuItem::Redo, cx);
    }

    fn confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        // With the menu open, Enter chooses the highlighted item (or just closes
        // the menu) and never submits.
        if let Some(menu) = self.menu {
            let context = self.menu_context(cx);
            let item = menu
                .highlighted
                .and_then(|index| edit_menu::items().nth(index))
                .filter(|item| item.is_enabled(&context));
            match item {
                Some(item) => self.run(item, cx),
                None => self.close_menu(cx),
            }
            return;
        }
        // Enter that finishes an input-method composition is not a submit.
        if self.edit.marked_range().is_none() {
            cx.emit(Submitted);
        }
    }

    fn focus_previous(&mut self, _: &FocusPrevious, window: &mut Window, _: &mut Context<Self>) {
        window.focus_prev();
    }

    /// Runs when the field gains focus: from the keyboard, select everything so
    /// the next keystroke replaces the value, as native fields do.
    fn focused(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.focused_by_mouse) {
            self.edit(cx, EditState::select_all);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus.is_focused(window) {
            self.focused_by_mouse = true;
            window.focus(&self.focus);
        }

        // Double-click selects a word (everything in a masked field); triple-click
        // selects everything.
        if event.click_count >= 2 {
            self.selecting = false;
            if event.click_count == 2 && !self.masked {
                let offset = self.offset_for_position(event.position);
                self.edit(cx, |edit| edit.select_range(edit.word_range_at(offset)));
            } else {
                self.edit(cx, EditState::select_all);
            }
            return;
        }

        self.selecting = true;
        let offset = self.offset_for_position(event.position);
        if event.modifiers.shift {
            self.edit(cx, |edit| edit.select_to(offset));
        } else {
            self.edit(cx, |edit| edit.move_to(offset));
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            let offset = self.offset_for_position(event.position);
            self.edit(cx, |edit| edit.select_to(offset));
        }
    }

    /// An invisible handle over the selected text. Pressing on it and moving
    /// starts a drag (GPUI's `on_drag`); pressing and releasing without moving
    /// puts the caret there. Pressing anywhere else in the field still selects.
    /// A masked field has no handle, so a password can't be dragged out.
    fn drag_handle(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let selected = self.edit.selected_range();
        if self.masked || self.selecting || self.menu.is_some() || selected.is_empty() {
            return None;
        }

        // Visible part of the selection, in the text element's coordinates.
        let bounds = self.last_bounds?;
        let start = (self.x_for_offset(selected.start)? - self.scroll_x).max(px(0.0));
        let end = (self.x_for_offset(selected.end)? - self.scroll_x).min(bounds.size.width);
        if end <= start {
            return None;
        }

        let dragged = DraggedText {
            source: cx.weak_entity(),
            source_id: cx.entity_id(),
            text: self.edit.selected_text().to_string(),
            range: selected,
            source_text: self.edit.text().to_string(),
        };

        Some(
            div()
                .id("text-field-drag-handle")
                .absolute()
                .top_0()
                .bottom_0()
                // The field's 10px padding puts the text element 10px in.
                .left(px(10.0) + start)
                .w(end - start)
                .cursor(CursorStyle::Arrow)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|field, event: &MouseDownEvent, window, cx| {
                        // Shift-click and double-click keep their usual meaning.
                        if event.modifiers.shift || event.click_count > 1 {
                            return;
                        }
                        if !field.focus.is_focused(window) {
                            field.focused_by_mouse = true;
                            window.focus(&field.focus);
                        }
                        // Keep the field from collapsing the selection: it may
                        // be the start of a drag.
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(|field, event: &ClickEvent, window, cx| {
                    if event.click_count() == 1 {
                        let offset = field.offset_for_position(window.mouse_position());
                        field.edit(cx, |edit| edit.move_to(offset));
                    }
                }))
                .on_drag(dragged, |dragged, _, _, cx| {
                    let text = dragged.text.clone().into();
                    cx.new(|_| DragPreview { text })
                })
                .into_any_element(),
        )
    }

    /// Tracks where a drag over this field would drop, for the drop caret.
    fn on_drag_move(
        &mut self,
        event: &DragMoveEvent<DraggedText>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = event.event.position;
        let offset = event
            .bounds
            .contains(&position)
            .then(|| self.offset_for_position(position));
        if offset != self.drop_offset {
            self.drop_offset = offset;
            cx.notify();
        }
    }

    /// Drops dragged text here. Within one field the text moves (or, with the
    /// copy modifier, is copied); from another field it is inserted here and
    /// removed there unless copying. Each side is one undo step.
    fn on_drop_text(&mut self, dragged: &DraggedText, window: &mut Window, cx: &mut Context<Self>) {
        let offset = self
            .drop_offset
            .take()
            .unwrap_or_else(|| self.offset_for_position(window.mouse_position()));
        let copy = copies(window.modifiers());
        let range = dragged.range.clone();

        if dragged.source_id == cx.entity_id() {
            if !copy {
                self.edit.move_text(range, offset);
            } else if !(range.start..=range.end).contains(&offset) {
                self.edit.insert_at(offset, &dragged.text);
            }
        } else {
            self.edit.insert_at(offset, &single_line(&dragged.text));
            if !self.focus.is_focused(window) {
                self.focused_by_mouse = true;
                window.focus(&self.focus);
            }
            if !copy {
                if let Some(source) = dragged.source.upgrade() {
                    source.update(cx, |source, cx| {
                        if source.edit.text() == dragged.source_text {
                            source.edit.delete_range(range);
                            cx.notify();
                        }
                    });
                }
            }
        }

        self.menu = None;
        cx.notify();
    }

    /// The text offset nearest to a window position, from the last drawn frame.
    fn offset_for_position(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.last_bounds, self.last_layout.as_ref()) else {
            return self.edit.text().len();
        };
        if self.edit.text().is_empty() {
            return 0;
        }
        let x = position.x - bounds.left() + self.scroll_x;
        let display = line.closest_index_for_x(x);
        self.edit.text_offset(display, self.masked)
    }

    /// The x position of a text offset within the last drawn line.
    fn x_for_offset(&self, offset: usize) -> Option<Pixels> {
        let line = self.last_layout.as_ref()?;
        Some(line.x_for_index(self.edit.display_offset(offset, self.masked)))
    }
}

impl EventEmitter<Submitted> for TextField {}
impl EventEmitter<Cancelled> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.edit.range_from_utf16(&range_utf16);
        actual_range.replace(self.edit.range_to_utf16(&range));
        // The input system may read the text around the caret; a masked field
        // answers with its bullets so the secret never leaves the field.
        let text = self.edit.display_text(self.masked);
        let start = self.edit.display_offset(range.start, self.masked);
        let end = self.edit.display_offset(range.end, self.masked);
        Some(text[start..end].to_string())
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
        self.edit(cx, |edit| edit.replace(range, new_text));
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
        // The new selection is relative to `new_text`, whose UTF-16 offsets are
        // converted on that text alone.
        let selected = new_selected_range_utf16.map(|range| {
            let inserted = EditState::new(new_text);
            inserted.range_from_utf16(&range)
        });
        self.edit(cx, |edit| edit.replace_and_mark(range, new_text, selected));
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.edit.range_from_utf16(&range_utf16);
        let start = self.x_for_offset(range.start)? - self.scroll_x;
        let end = self.x_for_offset(range.end)? - self.scroll_x;
        Some(Bounds::from_corners(
            point(bounds.left() + start, bounds.top()),
            point(bounds.left() + end, bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.last_bounds?;
        let offset = self.offset_for_position(point);
        Some(self.edit.offset_to_utf16(offset))
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let focused = self.focus.is_focused(window);
        // A drag that ended outside any field leaves no drop caret behind.
        if !cx.has_active_drag() {
            self.drop_offset = None;
        }
        let drag_handle = self.drag_handle(cx);

        if self._focus_listeners.is_empty() {
            self._focus_listeners = vec![
                cx.on_focus(&self.focus, window, Self::focused),
                cx.on_blur(&self.focus, window, |field, _, cx| field.close_menu(cx)),
            ];
        }

        let field = div()
            .id("text-field")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_to_home))
            .on_action(cx.listener(Self::select_to_end))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::menu_up))
            .on_action(cx.listener(Self::menu_down))
            .on_action(cx.listener(Self::dismiss))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_action(cx.listener(Self::focus_previous))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_drag_move(cx.listener(Self::on_drag_move))
            .on_drop(cx.listener(Self::on_drop_text))
            // design.md §6: the `md` control height.
            .h(px(28.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(if focused {
                theme.accent
            } else {
                theme.border_input
            })
            .bg(theme.surface)
            .text_size(px(13.0))
            .text_color(theme.text)
            .relative()
            .when(self.inline, |field| {
                field
                    .h_full()
                    .px(px(5.0))
                    .rounded(px(0.0))
                    .border_color(theme.accent)
                    .font_family("Menlo")
            })
            .child(TextElement { field: cx.entity() })
            .children(drag_handle);

        // The focus ring sits outside the field, so focusing never shifts the
        // layout: the 2px border is always there and only its colour changes.
        div()
            .rounded(px(RADIUS_MD + 2.0))
            .border_2()
            .border_color(if focused {
                theme.focus_ring
            } else {
                rgba(0x00000000)
            })
            .when(self.inline, |ring| {
                ring.size_full().rounded(px(0.0)).border_0()
            })
            .child(field)
            .children(self.menu.map(|menu| self.render_menu(menu, cx)))
    }
}

/// Draws the field's text, selection, and caret from one shaped line.
struct TextElement {
    field: Entity<TextField>,
}

struct PrepaintState {
    line: ShapedLine,
    selection: Option<PaintQuad>,
    caret: Option<PaintQuad>,
    /// A drop caret shows even in a field without focus.
    dropping: bool,
    scroll_x: Pixels,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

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
        style.size.height = window.line_height().into();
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
        let field = self.field.read(cx);
        let edit = &field.edit;
        let masked = field.masked;
        let style = window.text_style();

        let (text, color): (SharedString, Hsla) = if edit.text().is_empty() {
            (field.placeholder.clone(), theme.text_subtle.into())
        } else {
            (edit.display_text(masked).into(), style.color)
        };

        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        // Underline text an input method is still composing.
        let runs = match edit.marked_range() {
            Some(marked) if !edit.text().is_empty() => {
                let start = edit.display_offset(marked.start, masked);
                let end = edit.display_offset(marked.end, masked);
                [
                    TextRun {
                        len: start,
                        ..run.clone()
                    },
                    TextRun {
                        len: end - start,
                        underline: Some(UnderlineStyle {
                            color: Some(color),
                            thickness: px(1.0),
                            wavy: false,
                        }),
                        ..run.clone()
                    },
                    TextRun {
                        len: text.len() - end,
                        ..run
                    },
                ]
                .into_iter()
                .filter(|run| run.len > 0)
                .collect()
            }
            _ => vec![run],
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(text, font_size, &runs, None);

        // With no text the caret sits at the start, before the placeholder.
        let x_for = |offset: usize| {
            if edit.text().is_empty() {
                px(0.0)
            } else {
                line.x_for_index(edit.display_offset(offset, masked))
            }
        };

        // Scroll just enough to keep the caret inside the field.
        let caret_width = px(1.0);
        let caret_x = x_for(edit.cursor());
        let visible = bounds.size.width - caret_width;
        let mut scroll_x = field.scroll_x;
        if caret_x - scroll_x > visible {
            scroll_x = caret_x - visible;
        } else if caret_x < scroll_x {
            scroll_x = caret_x;
        }
        let line_end = if edit.text().is_empty() {
            px(0.0)
        } else {
            line.width
        };
        scroll_x = scroll_x.min((line_end - visible).max(px(0.0))).max(px(0.0));

        let selected = edit.selected_range();
        let (selection, mut caret) = if selected.is_empty() {
            let caret = fill(
                Bounds::new(
                    point(bounds.left() + caret_x - scroll_x, bounds.top()),
                    size(caret_width, bounds.size.height),
                ),
                theme.accent,
            );
            (None, Some(caret))
        } else {
            let selection = fill(
                Bounds::from_corners(
                    point(
                        bounds.left() + x_for(selected.start) - scroll_x,
                        bounds.top(),
                    ),
                    point(
                        bounds.left() + x_for(selected.end) - scroll_x,
                        bounds.bottom(),
                    ),
                ),
                theme.text_selection,
            );
            (Some(selection), None)
        };

        // While text is dragged over the field, the caret shows where it would land.
        let dropping = field.drop_offset.is_some();
        if let Some(offset) = field.drop_offset {
            caret = Some(fill(
                Bounds::new(
                    point(bounds.left() + x_for(offset) - scroll_x, bounds.top()),
                    size(caret_width, bounds.size.height),
                ),
                theme.accent,
            ));
        }

        PrepaintState {
            line,
            selection,
            caret,
            dropping,
            scroll_x,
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
        let focus = self.field.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.field.clone()),
            cx,
        );

        let scroll_x = prepaint.scroll_x;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection);
            }
            let origin = point(bounds.left() - scroll_x, bounds.top());
            let _ = prepaint
                .line
                .paint(origin, window.line_height(), window, cx);
            if prepaint.dropping || focus.is_focused(window) {
                if let Some(caret) = prepaint.caret.take() {
                    window.paint_quad(caret);
                }
            }
        });

        // Keep only real text for hit-testing; the placeholder is not clickable text.
        let line = prepaint.line.clone();
        self.field.update(cx, |field, _| {
            field.last_layout = (!field.edit.text().is_empty()).then_some(line);
            field.last_bounds = Some(bounds);
            field.scroll_x = scroll_x;
        });
    }
}
