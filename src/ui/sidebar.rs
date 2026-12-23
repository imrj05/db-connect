//! The left column: Items / Queries / History tabs, the tab's search field, a
//! scrolling body, and a 32px footer (design.md §3).

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, App, ElementId, FontWeight, Window};

use crate::theme::Theme;

/// Which list the sidebar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarTab {
    /// The schema tree.
    #[default]
    Items,
    /// Saved queries.
    Queries,
    /// Queries that ran.
    History,
}

/// Whether a sidebar search matches an item: every word of `query` appears,
/// ignoring case, in one of `fields` (a name, its SQL). A blank query matches
/// everything.
pub fn matches(query: &str, fields: &[&str]) -> bool {
    let fields: Vec<String> = fields.iter().map(|field| field.to_lowercase()).collect();
    query
        .split_whitespace()
        .map(str::to_lowercase)
        .all(|word| fields.iter().any(|field| field.contains(&word)))
}

impl SidebarTab {
    pub const ALL: [Self; 3] = [Self::Items, Self::Queries, Self::History];

    /// How the tab is named in the saved workspace.
    pub fn key(self) -> &'static str {
        match self {
            Self::Items => "items",
            Self::Queries => "queries",
            Self::History => "history",
        }
    }

    /// The tab saved as `key`; Items for anything else.
    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|tab| tab.key() == key)
            .unwrap_or_default()
    }

    fn label(self) -> &'static str {
        match self {
            Self::Items => "Items",
            Self::Queries => "Queries",
            Self::History => "History",
        }
    }
}

type OnSelect = Rc<dyn Fn(&SidebarTab, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Sidebar {
    active: SidebarTab,
    on_select: OnSelect,
    search: Option<AnyElement>,
    body: AnyElement,
    footer: AnyElement,
}

impl Sidebar {
    pub fn new(
        active: SidebarTab,
        on_select: impl Fn(&SidebarTab, &mut Window, &mut App) + 'static,
        body: impl IntoElement,
        footer: impl IntoElement,
    ) -> Self {
        Self {
            active,
            on_select: Rc::new(on_select),
            search: None,
            body: body.into_any_element(),
            footer: footer.into_any_element(),
        }
    }

    /// The search field shown under the tabs; it stays put as the body scrolls.
    pub fn search(mut self, search: impl IntoElement) -> Self {
        self.search = Some(search.into_any_element());
        self
    }
}

impl RenderOnce for Sidebar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();

        // design.md §7: 32px, underline on the active tab.
        let tabs = div()
            .h(px(32.0))
            .flex_shrink_0()
            .flex()
            .px(px(8.0))
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .children(SidebarTab::ALL.into_iter().map(|tab| {
                let on_select = self.on_select.clone();
                let active = tab == self.active;

                div()
                    .id(ElementId::Name(
                        format!("sidebar-tab-{}", tab.label()).into(),
                    ))
                    .h_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .border_b_2()
                    .border_color(if active {
                        theme.accent
                    } else {
                        gpui::rgba(0x00000000)
                    })
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active {
                        theme.sidebar_text
                    } else {
                        theme.sidebar_text_muted
                    })
                    .hover(move |style| style.text_color(theme.sidebar_text))
                    .on_click(move |_, window, cx| on_select(&tab, window, cx))
                    .child(tab.label())
            }));

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .text_color(theme.sidebar_text)
            .child(tabs)
            .children(
                self.search
                    .map(|search| div().flex_shrink_0().px(px(8.0)).pt(px(8.0)).child(search)),
            )
            .child(
                // `min_h(0)` lets the body shrink below its content so it scrolls.
                div()
                    .id("sidebar-body")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .p(px(8.0))
                    .child(self.body),
            )
            .child(
                div()
                    .h(px(32.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px(px(12.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(self.footer),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_needs_every_word_in_some_field_ignoring_case() {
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

    #[test]
    fn sidebar_tabs_round_trip_through_their_keys() {
        for tab in SidebarTab::ALL {
            assert_eq!(SidebarTab::from_key(tab.key()), tab);
        }
        assert_eq!(SidebarTab::from_key("nonsense"), SidebarTab::Items);
    }
}
