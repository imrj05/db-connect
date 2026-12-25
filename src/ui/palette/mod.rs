//! The command palette (design.md §9, §11): ⌘P, type, Enter. One list of the
//! connected database's tables, its saved queries, and the actions that make
//! sense right now, matched fuzzily and grouped.
//!
//! The workspace hands it a snapshot of what to offer when it opens and
//! carries out the chosen [`Command`]; the palette itself only filters, moves
//! the highlight, and reports the choice.

mod model;

pub use model::{Action, Command, Group, Item};

use gpui::{
    div, prelude::*, px, svg, App, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, HighlightStyle, ScrollHandle, SharedString, StyledText, Subscription,
    Window,
};

use model::{best, filter, Hit};

use super::components::{Button, Cancelled, MenuDown, MenuUp, Submitted, TextField};
use crate::icons::IconTone;
use crate::theme::{Theme, RADIUS_XL};

/// design.md §9: about 560px wide, rows about 34px.
const WIDTH: f32 = 560.0;
const ROW_HEIGHT: f32 = 34.0;
/// Rows shown before the list scrolls.
const VISIBLE_ROWS: f32 = 10.0;

/// A line in place of a group's rows: still loading, or why it failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub group: Group,
    pub text: String,
    pub error: bool,
}

impl Note {
    pub fn new(group: Group, text: impl Into<String>) -> Self {
        Self {
            group,
            text: text.into(),
            error: false,
        }
    }

    pub fn error(group: Group, text: impl Into<String>) -> Self {
        Self {
            error: true,
            ..Self::new(group, text)
        }
    }
}

/// What the palette tells the workspace.
pub enum PaletteEvent {
    Chosen(Command),
    Dismissed,
    /// The name typed after New…, such as a database to create.
    Create(String),
}

pub struct CommandPalette {
    items: Vec<Item>,
    hits: Vec<Hit>,
    highlighted: usize,
    query: Entity<TextField>,
    /// Shown at the top, under its group's header: "Loading tables…", or
    /// ⌘K's "Opening analytics…" and errors.
    note: Option<Note>,
    scroll: ScrollHandle,
    /// Offers New… beside Open, with what the field asks while naming.
    new_item: Option<NewItem>,
    /// New… was pressed: the field takes a name, and Enter creates it.
    naming: bool,
    _subscriptions: Vec<Subscription>,
}

/// What New… names, for ⌘K's "New database".
#[derive(Clone)]
pub struct NewItem {
    /// The list's placeholder, put back on Cancel.
    pub listing: String,
    /// The field's placeholder while naming.
    pub naming: String,
    /// The line under the field while naming.
    pub hint: String,
}

impl EventEmitter<PaletteEvent> for CommandPalette {}

impl Focusable for CommandPalette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.focus_handle(cx)
    }
}

impl CommandPalette {
    pub fn new(
        items: Vec<Item>,
        note: Option<Note>,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = placeholder.to_string();
        let query = cx.new(|cx| TextField::new(placeholder, cx));
        let _subscriptions = vec![
            // Results follow every keystroke.
            cx.observe(&query, |palette, _, cx| palette.refilter(cx)),
            cx.subscribe(&query, |palette, _, _: &Submitted, cx| {
                if palette.naming {
                    palette.create(cx)
                } else {
                    palette.choose(None, cx)
                }
            }),
            cx.subscribe(&query, |_, _, _: &Cancelled, cx| {
                cx.emit(PaletteEvent::Dismissed)
            }),
        ];
        let hits = filter(&items, "");
        Self {
            items,
            hits,
            highlighted: 0,
            query,
            note,
            scroll: ScrollHandle::new(),
            new_item: None,
            naming: false,
            _subscriptions,
        }
    }

    /// Adds New… beside Open, which switches the field to naming.
    pub fn with_new_item(mut self, new_item: NewItem) -> Self {
        self.new_item = Some(new_item);
        self
    }

    #[cfg(test)]
    pub fn is_naming(&self) -> bool {
        self.naming
    }

    /// New…: the field asks for a name; Cancel goes back to the list.
    pub fn start_naming(&mut self, naming: bool, cx: &mut Context<Self>) {
        let Some(new_item) = &self.new_item else {
            return;
        };
        self.naming = naming;
        let placeholder = if naming {
            new_item.naming.clone()
        } else {
            new_item.listing.clone()
        };
        self.query.update(cx, |field, cx| {
            field.set_text("", cx);
            field.set_placeholder(placeholder, cx);
        });
        self.note = None;
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let name = self.query.read(cx).text().trim().to_string();
        if !name.is_empty() {
            cx.emit(PaletteEvent::Create(name));
        }
    }

    /// Replaces what the palette offers, keeping what was typed.
    pub fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        self.items = items;
        self.hits.clear();
        self.refilter(cx);
    }

    pub fn set_note(&mut self, note: Option<Note>, cx: &mut Context<Self>) {
        self.note = note;
        cx.notify();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).text().to_string();
        let hits = filter(&self.items, &query);
        if hits != self.hits {
            self.highlighted = best(&hits);
            self.hits = hits;
            self.scroll.scroll_to_item(self.row_of(self.highlighted));
        }
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let last = self.hits.len() - 1;
        // Wraps, as Spotlight and most palettes do.
        self.highlighted = match self.highlighted.checked_add_signed(delta) {
            Some(next) if next <= last => next,
            Some(_) => 0,
            None => last,
        };
        self.scroll.scroll_to_item(self.row_of(self.highlighted));
        cx.notify();
    }

    /// The child index of hit `index` in the list, counting group headers
    /// and the note (with its own header).
    fn row_of(&self, index: usize) -> usize {
        let mut rows: usize = 0;
        let mut group = None;
        if let Some(note) = &self.note {
            rows += 2;
            group = Some(note.group);
        }
        for hit in self.hits.iter().take(index + 1) {
            let hit_group = self.items[hit.item].group;
            if group != Some(hit_group) {
                group = Some(hit_group);
                rows += 1;
            }
            rows += 1;
        }
        rows.saturating_sub(1)
    }

    /// Reports the highlighted row, or row `index` when clicked.
    fn choose(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let index = index.unwrap_or(self.highlighted);
        if let Some(hit) = self.hits.get(index) {
            cx.emit(PaletteEvent::Chosen(self.items[hit.item].command.clone()));
        }
    }

    fn group_header(theme: Theme, group: Group) -> gpui::AnyElement {
        div()
            .h(px(24.0))
            .px(px(12.0))
            .flex()
            .items_end()
            .pb(px(2.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_subtle)
            .child(group.label())
            .into_any_element()
    }

    fn row(&self, theme: Theme, index: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hit = &self.hits[index];
        let item = &self.items[hit.item];
        let highlighted = index == self.highlighted;
        let (background, text, muted, tone) = if highlighted {
            (
                theme.selection_muted,
                theme.text,
                theme.text_muted,
                IconTone::Primary,
            )
        } else {
            (theme.surface, theme.text, theme.text_muted, IconTone::Muted)
        };

        // Matched characters in bold, so you see why a row is here.
        let label = item.label.clone();
        let highlights: Vec<_> = hit
            .positions
            .iter()
            .filter_map(|&start| {
                let end = start + label[start..].chars().next()?.len_utf8();
                Some((
                    start..end,
                    HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                ))
            })
            .collect();
        let label = StyledText::new(SharedString::from(label)).with_highlights(highlights);

        div()
            .id(ElementId::Name(format!("palette-row-{index}").into()))
            .h(px(ROW_HEIGHT))
            .mx(px(6.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(8.0))
            .bg(background)
            .when(!highlighted, |row| {
                row.hover(move |style| style.bg(theme.hover))
            })
            .on_click(cx.listener(move |palette, _, _, cx| palette.choose(Some(index), cx)))
            .child(match item.environment {
                // A saved connection shows its environment's colour, as on
                // the Welcome window.
                Some(environment) => div()
                    .size(px(16.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(super::connections::environment_color(theme, environment)),
                    )
                    .into_any_element(),
                // GPUI paints an SVG only when it has a text colour.
                None => svg()
                    .path(item.icon.path(tone))
                    .text_color(muted)
                    .size(px(16.0))
                    .flex_shrink_0()
                    .into_any_element(),
            })
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(260.0))
                    .truncate()
                    .text_size(px(13.0))
                    .text_color(text)
                    .when(item.group == Group::Tables, |label| {
                        label.font_family("Menlo")
                    })
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .when(item.group != Group::Actions, |context| {
                        context.font_family("Menlo")
                    })
                    .child(item.context.clone()),
            )
            .when(!item.shortcut.is_empty(), |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(item.shortcut),
                )
            })
            .into_any_element()
    }
}

impl Render for CommandPalette {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();

        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        let mut group = None;
        if let Some(note) = &self.note {
            rows.push(Self::group_header(theme, note.group));
            rows.push(
                div()
                    .min_h(px(ROW_HEIGHT))
                    .px(px(14.0))
                    .py(px(6.0))
                    .flex()
                    .items_center()
                    .text_size(px(13.0))
                    .text_color(if note.error {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .child(note.text.clone())
                    .into_any_element(),
            );
            group = Some(note.group);
        }
        for index in 0..self.hits.len() {
            let hit_group = self.items[self.hits[index].item].group;
            if group != Some(hit_group) {
                group = Some(hit_group);
                rows.push(Self::group_header(theme, hit_group));
            }
            rows.push(self.row(theme, index, cx));
        }

        let naming_hint = self
            .new_item
            .as_ref()
            .filter(|_| self.naming)
            .map(|new_item| new_item.hint.clone());
        let body = if let Some(hint) = naming_hint {
            let mut body = div().py(px(4.0)).flex().flex_col();
            if let Some(note) = &self.note {
                body = body.child(
                    div()
                        .min_h(px(ROW_HEIGHT))
                        .px(px(14.0))
                        .flex()
                        .items_center()
                        .text_size(px(13.0))
                        .text_color(if note.error {
                            theme.danger
                        } else {
                            theme.text_muted
                        })
                        .child(note.text.clone()),
                );
            }
            body.child(
                div()
                    .min_h(px(ROW_HEIGHT))
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .text_size(px(13.0))
                    .text_color(theme.text_muted)
                    .child(hint),
            )
            .into_any_element()
        } else if rows.is_empty() {
            div()
                .h(px(ROW_HEIGHT * 2.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child("Nothing matches. Try fewer letters.")
                .into_any_element()
        } else {
            div()
                .id("palette-results")
                .max_h(px(ROW_HEIGHT * VISIBLE_ROWS + 48.0))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .py(px(4.0))
                .children(rows)
                .into_any_element()
        };

        let footer = div()
            .h(px(28.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .gap_3()
            .border_t_1()
            .border_color(theme.border_subtle)
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .when(!self.naming, |footer| {
                footer.child("↑↓ to move").child("↵ to open")
            })
            .when(self.naming, |footer| footer.child("↵ to create"))
            .child("esc to close")
            .when(self.new_item.is_some(), |footer| {
                let naming = self.naming;
                footer
                    .child(div().flex_1())
                    .child(
                        div().debug_selector(|| "palette-new".to_owned()).child(
                            Button::new("palette-new", if naming { "Cancel" } else { "New…" })
                                .on_click(cx.listener(move |palette, _, window, cx| {
                                    palette.start_naming(!naming, cx);
                                    window.focus(&palette.query.focus_handle(cx));
                                })),
                        ),
                    )
                    .child(
                        div().debug_selector(|| "palette-open".to_owned()).child(
                            Button::new("palette-open", if naming { "Create" } else { "Open" })
                                .primary()
                                .on_click(cx.listener(move |palette, _, _, cx| {
                                    if naming {
                                        palette.create(cx)
                                    } else {
                                        palette.choose(None, cx)
                                    }
                                })),
                        ),
                    )
            });

        div()
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .rounded(px(RADIUS_XL))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .shadow_lg()
            .overflow_hidden()
            // The field doesn't use ↑↓ without its menu, so they come here.
            .on_action(cx.listener(|palette, _: &MenuUp, _, cx| palette.step(-1, cx)))
            .on_action(cx.listener(|palette, _: &MenuDown, _, cx| palette.step(1, cx)))
            .child(
                div()
                    .p(px(8.0))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .child(self.query.clone()),
            )
            .child(body)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn new_names_an_item_and_enter_creates_it(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::components::bind_text_field_keys);
        let (palette, cx) = cx.add_window_view(|_, cx| {
            CommandPalette::new(
                vec![Item::database("billing", true)],
                None,
                "Open a database",
                cx,
            )
            .with_new_item(NewItem {
                listing: "Open a database".into(),
                naming: "Name of the new database".into(),
                hint: "Enter creates it.".into(),
            })
        });
        let created = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = created.clone();
        cx.update(|window, cx| {
            window.activate_window();
            cx.subscribe(&palette, move |_, event: &PaletteEvent, _| {
                if let PaletteEvent::Create(name) = event {
                    seen.borrow_mut().push(name.clone());
                }
            })
            .detach();
            window.focus(&palette.focus_handle(cx));
        });
        cx.run_until_parked();
        let new = cx.debug_bounds("palette-new").expect("New… sits by Open");
        assert!(cx.debug_bounds("palette-open").is_some());
        cx.simulate_click(new.center(), gpui::Modifiers::none());
        cx.update(|_, cx| assert!(palette.read(cx).is_naming()));
        // Enter with no name does nothing; a name creates.
        cx.simulate_keystrokes("enter");
        cx.simulate_input("  reports ");
        cx.simulate_keystrokes("enter");
        assert_eq!(*created.borrow(), ["reports"]);
    }
}
