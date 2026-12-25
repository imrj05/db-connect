//! A search box: the magnifying-glass, the field, and the rule for a match.
//!
//! Every screen that narrows a list by typing uses this, so the icon, the gap
//! and the placeholder read the same in the sidebar, the inspector, a table's
//! columns and the Settings window. The owner decides where the box sits and
//! how wide it is; the box decides what it looks like.

use gpui::{
    div, prelude::*, px, svg, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, Render, SharedString, Subscription, Window,
};

use super::text_field::{Cancelled, Submitted, TextField};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;

/// Whether a search matches an item: every word of `query` appears, ignoring
/// case, in one of `fields` (a name, its SQL). A blank query matches everything.
pub fn matches(query: &str, fields: &[&str]) -> bool {
    let fields: Vec<String> = fields.iter().map(|field| field.to_lowercase()).collect();
    query
        .split_whitespace()
        .map(str::to_lowercase)
        .all(|word| fields.iter().any(|field| field.contains(&word)))
}

/// A search field, held by the screen that narrows a list with it.
pub struct SearchField {
    field: Entity<TextField>,
    /// Redraws the owner as the query changes, and passes on the keys the owner
    /// acts on: Enter runs the search, Escape puts the box away.
    _events: [Subscription; 3],
}

impl EventEmitter<Submitted> for SearchField {}
impl EventEmitter<Cancelled> for SearchField {}

impl SearchField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new(placeholder, cx));
        let events = [
            cx.observe(&field, |_, _, cx| cx.notify()),
            cx.subscribe(&field, |_, _, _: &Submitted, cx| cx.emit(Submitted)),
            cx.subscribe(&field, |_, _, _: &Cancelled, cx| cx.emit(Cancelled)),
        ];
        Self {
            field,
            _events: events,
        }
    }

    /// The query as typed.
    pub fn text<'a>(&'a self, cx: &'a App) -> &'a str {
        self.field.read(cx).text()
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| field.set_text(text, cx));
    }

    /// The field itself, for a screen that subscribes to it directly.
    pub fn field(&self) -> &Entity<TextField> {
        &self.field
    }
}

impl Focusable for SearchField {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.read(cx).focus_handle(cx)
    }
}

impl Render for SearchField {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        div()
            .debug_selector(|| "search-field".to_owned())
            .w_full()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap_1()
            .child(
                svg()
                    .path(IconKind::MagnifyingGlass.path(IconTone::Muted))
                    .size(px(16.0))
                    .flex_shrink_0()
                    // GPUI only paints an SVG when the element has a text colour.
                    .text_color(theme.text_muted),
            )
            .child(div().flex_1().min_w(px(0.0)).child(self.field.clone()))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{div, TestAppContext, Window};

    use super::*;

    /// A screen that holds one, as every list does: it redraws as the query
    /// changes and acts on Enter and Escape.
    struct Owner {
        search: Entity<SearchField>,
        notifications: usize,
        events: Vec<&'static str>,
        _subscriptions: [Subscription; 3],
    }

    impl Owner {
        fn new(cx: &mut Context<Self>) -> Self {
            let search = cx.new(|cx| SearchField::new("Search", cx));
            let subscriptions = [
                cx.observe(&search, |owner, _, cx| {
                    owner.notifications += 1;
                    cx.notify();
                }),
                cx.subscribe(&search, |owner, _, _: &Submitted, _| {
                    owner.events.push("submitted")
                }),
                cx.subscribe(&search, |owner, _, _: &Cancelled, _| {
                    owner.events.push("cancelled")
                }),
            ];
            Self {
                search,
                notifications: 0,
                events: Vec::new(),
                _subscriptions: subscriptions,
            }
        }
    }

    impl Render for Owner {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(self.search.clone())
        }
    }

    #[gpui::test]
    fn a_field_fills_the_column_it_is_placed_in(cx: &mut TestAppContext) {
        use gpui::{div, prelude::*, px, IntoElement, ParentElement};

        struct Column {
            search: Entity<SearchField>,
        }

        impl Render for Column {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                // The sidebar's own structure: tabs, the search, a scrolling
                // body, a footer.
                let sidebar = crate::ui::sidebar::Sidebar::new(
                    crate::ui::sidebar::SidebarTab::History,
                    |_, _, _| {},
                    crate::ui::EmptyState::new("No history yet")
                        .description("Queries you run on this database are listed here.")
                        .on_sidebar(),
                    div().child("footer"),
                )
                .search(self.search.clone());
                div().w(px(240.0)).h(px(400.0)).child(sidebar)
            }
        }

        cx.update(crate::ui::components::bind_text_field_keys);
        let (column, cx) = cx.add_window_view(|_, cx| Column {
            search: cx.new(|cx| SearchField::new("Search history", cx)),
        });
        cx.run_until_parked();
        let bounds = cx.debug_bounds("search-field").expect("the field is drawn");
        let width = f32::from(bounds.size.width);
        // 224 less the sidebar's 1px border.
        assert!(width > 220.0, "the field fills the column: {width}");
        let _ = column;
    }

    #[gpui::test]
    fn the_owner_redraws_as_typing_and_hears_enter_and_escape(cx: &mut TestAppContext) {
        cx.update(crate::ui::components::bind_text_field_keys);
        let (owner, cx) = cx.add_window_view(|_, cx| Owner::new(cx));
        cx.update(|window, cx| {
            let focus = owner.read(cx).search.read(cx).focus_handle(cx);
            window.focus(&focus);
        });
        cx.simulate_keystrokes("o r d");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let owner = owner.read(cx);
            assert_eq!(owner.search.read(cx).text(cx), "ord");
            assert_eq!(owner.notifications, 3, "one redraw per keystroke");
        });

        cx.simulate_keystrokes("enter");
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert_eq!(owner.read(cx).events, ["submitted", "cancelled"]));
    }

    #[test]
    fn needs_every_word_in_some_field_ignoring_case() {
        assert!(matches("", &["anything"]));
        assert!(matches("  ", &[]));
        assert!(matches("ORD", &["orders"]));
        assert!(matches(
            "monthly total",
            &["Monthly revenue", "select sum(total)"]
        ));
        assert!(!matches(
            "monthly count",
            &["Monthly revenue", "select sum(total)"]
        ));
        assert!(!matches("x", &[]));
    }
}
