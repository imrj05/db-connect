//! The main window: toolbar, sidebar, the tabbed content area, and the
//! inspector (design.md §3).
//!
//! Each open table tab owns a [`TableView`]; filters and the inspector's
//! contents arrive in later phases.

use std::collections::HashMap;

use gpui::{
    actions, div, prelude::*, px, rgba, App, Context, ElementId, Entity, FontWeight, KeyBinding,
    SharedString, Subscription, Window,
};

use super::components::{EmptyState, IconButton};
use super::explorer::OpenTable;
use super::grid::TableView;
use super::history::History;
use super::inspector::Inspector;
use super::sidebar::{Sidebar, SidebarTab};
use super::tabs::{OpenTabs, TableRef};
use super::{Button, ConnectionForm, Explorer, FocusNext, FocusPrevious, Gallery, TextField};
use crate::icons::IconKind;
use crate::theme::Theme;

actions!(
    workspace,
    [
        ToggleSidebar,
        ToggleInspector,
        CloseTab,
        ShowFilters,
        GoBack,
        GoForward
    ]
);

const CONTEXT: &str = "Workspace";

/// Room for the macOS traffic lights, which sit inside the toolbar.
const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 80.0 } else { 8.0 };

/// Monospace for anything that is data: names of servers, databases, tables.
const MONO: &str = "Menlo";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-secondary-s", ToggleSidebar, Some(CONTEXT)),
        KeyBinding::new("alt-secondary-i", ToggleInspector, Some(CONTEXT)),
        KeyBinding::new("secondary-w", CloseTab, Some(CONTEXT)),
        KeyBinding::new("secondary-f", ShowFilters, Some(CONTEXT)),
        // ⌘[ / ⌘] as in Finder and Xcode; Alt+arrows as in browsers elsewhere.
        KeyBinding::new(shortcut("cmd-[", "alt-left"), GoBack, Some(CONTEXT)),
        KeyBinding::new(shortcut("cmd-]", "alt-right"), GoForward, Some(CONTEXT)),
    ]);
}

/// Picks this platform's keystroke, or how a shortcut is written in a tooltip.
fn shortcut(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

pub struct Workspace {
    gallery: Option<Entity<Gallery>>,
    connections: Entity<ConnectionForm>,
    explorer: Entity<Explorer>,
    sidebar_open: bool,
    inspector_open: bool,
    sidebar_tab: SidebarTab,
    tabs: OpenTabs,
    /// Tables visited, for the navigation bar's back and forward.
    history: History,
    /// One grid per open tab, kept while the tab is open so switching back
    /// shows the same rows and selection without reading them again.
    grids: HashMap<TableRef, (Entity<TableView>, Subscription)>,
    /// The inspector's field search; kept across rows and tabs.
    field_search: Entity<TextField>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let connections = cx.new(|cx| ConnectionForm::new(cx));

        #[cfg(debug_assertions)]
        connections.update(cx, |form, cx| form.prepare_for_development(cx));

        let explorer = cx.new(|cx| Explorer::new(connections.clone(), cx));
        // Pick up a connection that already exists, before any notification.
        let _ = explorer.update(cx, |explorer, cx| explorer.refresh(cx));

        let field_search = cx.new(|cx| TextField::new("Search fields", cx));

        let _subscriptions = vec![
            // The field list filters as you type.
            cx.observe(&field_search, |_, _, cx| cx.notify()),
            cx.subscribe(&explorer, |workspace, _, OpenTable(table), cx| {
                workspace.visit(table.clone(), cx);
            }),
            // Tabs belong to the connection: they close when it does.
            cx.observe(&connections, |workspace, connections, cx| {
                if connections.read(cx).target().is_none() {
                    workspace.tabs.clear();
                    workspace.history.clear();
                    workspace.tabs_changed(cx);
                }
                cx.notify();
            }),
        ];

        Self {
            gallery: std::env::var_os("DB_CONNECT_GALLERY")
                .is_some()
                .then(|| cx.new(|cx| Gallery::new(cx))),
            connections,
            explorer,
            sidebar_open: true,
            inspector_open: false,
            sidebar_tab: SidebarTab::default(),
            tabs: OpenTabs::default(),
            history: History::default(),
            grids: HashMap::new(),
            field_search,
            _subscriptions,
        }
    }

    /// Opens `table` as a visit, recorded for back / forward.
    fn visit(&mut self, table: TableRef, cx: &mut Context<Self>) {
        self.history.visit(table.clone());
        self.open_table(table, cx);
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(table) = self.history.back().cloned() {
            self.open_table(table, cx);
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(table) = self.history.forward().cloned() {
            self.open_table(table, cx);
        }
    }

    /// Brings `table` to the front, opening a tab (and reading its rows) if it
    /// has none. Not a visit by itself: back / forward call this directly.
    fn open_table(&mut self, table: TableRef, cx: &mut Context<Self>) {
        let Some(connection) = self.connections.read(cx).connection().cloned() else {
            return;
        };
        if !self.grids.contains_key(&table) {
            let grid = cx.new(|cx| TableView::new(table.clone(), connection, cx));
            // The footer shows the grid's count and selection.
            let observing = cx.observe(&grid, |_, _, cx| cx.notify());
            self.grids.insert(table.clone(), (grid, observing));
        }
        self.tabs.open(table);
        self.tabs_changed(cx);
    }

    /// Keeps the tree's highlight on the tab in front, and drops the grids of
    /// tabs that closed (which cancels any read still running for them).
    fn tabs_changed(&mut self, cx: &mut Context<Self>) {
        let tabs = &self.tabs;
        self.grids.retain(|table, _| tabs.contains(table));
        let selected = self.tabs.active().cloned();
        self.explorer
            .update(cx, |explorer, cx| explorer.set_selected(selected, cx));
        cx.notify();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector_open = !self.inspector_open;
        cx.notify();
    }

    fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.tabs.close(index);
        self.tabs_changed(cx);
    }

    fn toolbar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.connections.read(cx).target().is_some();

        let sidebar_toggle = IconButton::new(
            "toggle-sidebar",
            IconKind::PanelLeft,
            if self.sidebar_open {
                "Hide sidebar"
            } else {
                "Show sidebar"
            },
        )
        .shortcut(shortcut("⌥⌘S", "Ctrl+Alt+S"))
        .active(self.sidebar_open)
        .on_click(cx.listener(|workspace, _, _, cx| workspace.toggle_sidebar(cx)));

        let inspector_toggle = IconButton::new(
            "toggle-inspector",
            IconKind::PanelRight,
            if self.inspector_open {
                "Hide inspector"
            } else {
                "Show inspector"
            },
        )
        .shortcut(shortcut("⌥⌘I", "Ctrl+Alt+I"))
        .active(self.inspector_open)
        .on_click(cx.listener(|workspace, _, _, cx| workspace.toggle_inspector(cx)));

        div()
            .h(px(44.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .pl(px(TRAFFIC_LIGHT_INSET))
            .pr(px(8.0))
            .bg(theme.surface_muted)
            .border_b_1()
            .border_color(theme.border)
            .child(sidebar_toggle)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(self.environment_bar(theme, cx)),
            )
            .when(connected, |toolbar| {
                toolbar.child(
                    Button::new("disconnect", "Disconnect").on_click(cx.listener(
                        |workspace, _, _, cx| {
                            workspace
                                .connections
                                .update(cx, |form, cx| form.disconnect(cx));
                        },
                    )),
                )
            })
            .child(inspector_toggle)
    }

    /// design.md §7 env pill: where this window points, in full.
    ///
    /// Connections carry no environment yet (that comes with saved profiles), so
    /// the bar is neutral and has no environment word rather than guessing one.
    fn environment_bar(&self, theme: Theme, cx: &App) -> impl IntoElement {
        let target = self.connections.read(cx).target();

        let (dot, text, color): (_, SharedString, _) = match target {
            None => (theme.text_subtle, "Not connected".into(), theme.text_muted),
            Some(target) => {
                let mut parts = vec![
                    "PostgreSQL".to_string(),
                    target.server(),
                    target.database.clone(),
                ];
                if let Some(table) = self.tabs.active() {
                    parts.push(table.qualified());
                }
                (theme.env_local, parts.join(" : ").into(), theme.text)
            }
        };

        div()
            .h(px(28.0))
            .mx_auto()
            .max_w(px(640.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(div().size(px(6.0)).flex_shrink_0().rounded_full().bg(dot))
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .font_family(MONO)
                    .text_size(px(12.0))
                    .text_color(color)
                    .child(text),
            )
    }

    /// Back / forward and a breadcrumb of the object in front.
    fn navigation_bar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let target = self.connections.read(cx).target();

        let crumb: Vec<(SharedString, bool)> = match (target, self.tabs.active()) {
            (_, Some(table)) => vec![
                (table.schema.clone().into(), false),
                (table.name.clone().into(), true),
            ],
            (Some(target), None) => vec![(target.database.clone().into(), true)],
            (None, None) => vec![("Not connected".into(), false)],
        };

        let mut breadcrumb = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap_1()
            .font_family(MONO)
            .text_size(px(12.0));
        for (index, (part, current)) in crumb.into_iter().enumerate() {
            if index > 0 {
                breadcrumb = breadcrumb.child(div().text_color(theme.text_subtle).child("›"));
            }
            breadcrumb = breadcrumb.child(
                div()
                    .truncate()
                    .text_color(if current {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .child(part),
            );
        }

        div()
            .h(px(28.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .px(px(4.0))
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.border_subtle)
            .child(
                IconButton::new("nav-back", IconKind::ChevronLeft, "Back")
                    .shortcut(shortcut("⌘[", "Alt+Left"))
                    .disabled(!self.history.can_go_back())
                    .on_click(cx.listener(|workspace, _, _, cx| workspace.go_back(cx))),
            )
            .child(
                IconButton::new("nav-forward", IconKind::ChevronRight, "Forward")
                    .shortcut(shortcut("⌘]", "Alt+Right"))
                    .disabled(!self.history.can_go_forward())
                    .on_click(cx.listener(|workspace, _, _, cx| workspace.go_forward(cx))),
            )
            .child(breadcrumb)
    }

    fn tab_strip(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.tabs.active_index();

        let tabs = self.tabs.iter().enumerate().map(|(index, table)| {
            let is_active = active == Some(index);

            div()
                .id(ElementId::Name(format!("tab-{}", table.qualified()).into()))
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .pl(px(12.0))
                .pr(px(2.0))
                .relative()
                .border_r_1()
                .border_color(theme.border_subtle)
                // An element has one border colour, so the active underline is
                // its own 2px bar along the bottom edge.
                .when(is_active, |tab| {
                    tab.bg(theme.canvas).child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(2.0))
                            .bg(theme.accent),
                    )
                })
                .when(!is_active, |tab| {
                    tab.hover(move |style| style.bg(theme.hover))
                })
                .on_click({
                    let table = table.clone();
                    cx.listener(move |workspace, _, _, cx| workspace.visit(table.clone(), cx))
                })
                .child(
                    div()
                        .max_w(px(180.0))
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_active {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .child(table.name.clone()),
                )
                .child(
                    IconButton::new(
                        ElementId::Name(format!("close-tab-{}", table.qualified()).into()),
                        IconKind::XMark,
                        format!("Close {}", table.qualified()),
                    )
                    .shortcut(if is_active {
                        shortcut("⌘W", "Ctrl+W")
                    } else {
                        ""
                    })
                    .on_click(cx.listener(move |workspace, _, _, cx| {
                        // Otherwise the tab underneath gets the click too.
                        cx.stop_propagation();
                        workspace.close_tab(index, cx);
                    })),
                )
        });

        div()
            .id("tab-strip")
            .h(px(32.0))
            .flex_shrink_0()
            .flex()
            // design.md §3: scrolls horizontally, never squeezes.
            .overflow_x_scroll()
            .bg(theme.surface_muted)
            .border_b_1()
            .border_color(theme.border)
            .children(tabs)
    }

    fn content(&self, cx: &App) -> impl IntoElement {
        let connected = self.connections.read(cx).target().is_some();

        if !connected {
            // Until the welcome window exists (design.md §3), connecting happens here.
            return div()
                .flex_1()
                .min_h(px(0.0))
                .child(self.connections.clone())
                .into_any_element();
        }

        if let Some((grid, _)) = self.tabs.active().and_then(|table| self.grids.get(table)) {
            return div()
                .flex_1()
                .min_h(px(0.0))
                .child(grid.clone())
                .into_any_element();
        }

        let empty = EmptyState::new("No table open")
            .description("Pick a table under Items to open it here.");

        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .items_center()
            .justify_center()
            .p_8()
            .child(empty)
            .into_any_element()
    }

    /// design.md §3: view switch on the left, counts on the right.
    fn grid_footer(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let grid = self.active_grid();
        let summary = grid.map(|grid| grid.read(cx).summary()).unwrap_or_default();
        let filters = grid.map_or(0, |grid| grid.read(cx).filter_count(cx));
        let filters_label = match filters {
            0 => "Filters".to_string(),
            count => format!("Filters ({count})"),
        };

        let segment = |label: &'static str, active: bool| {
            div()
                .h_full()
                .px(px(8.0))
                .flex()
                .items_center()
                .border_t_2()
                .border_color(if active {
                    theme.accent
                } else {
                    rgba(0x00000000)
                })
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active {
                    theme.text
                } else {
                    theme.text_subtle
                })
                .child(label)
        };

        div()
            .h(px(32.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.0))
            .bg(theme.surface_muted)
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .h_full()
                    .flex()
                    .child(segment("Data", true))
                    .child(segment("Structure", false)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(summary),
                    )
                    .child(Button::new("grid-filters", filters_label).on_click(
                        cx.listener(|workspace, _, window, cx| workspace.show_filters(window, cx)),
                    )),
            )
    }

    fn active_grid(&self) -> Option<&Entity<TableView>> {
        self.tabs
            .active()
            .and_then(|table| self.grids.get(table))
            .map(|(grid, _)| grid)
    }

    fn show_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(grid) = self.active_grid().cloned() {
            grid.update(cx, |grid, cx| grid.show_filters(window, cx));
        }
    }

    fn inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let grid = self.active_grid().cloned();
        let details = grid.as_ref().and_then(|grid| grid.read(cx).details());

        Inspector::new(
            details,
            self.field_search.clone(),
            move |column, window, cx| {
                // Clicking a field selects its cell, and focuses the grid so ⌘C
                // copies it and the arrow keys carry on from there.
                if let Some(grid) = &grid {
                    grid.update(cx, |grid, cx| grid.select_column(column, cx));
                    window.focus(grid.read(cx).focus_handle());
                }
            },
        )
    }

    fn sidebar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.sidebar_tab {
            SidebarTab::Items => self.explorer.clone().into_any_element(),
            SidebarTab::Queries => EmptyState::new("No saved queries")
                .description("Saving queries comes with Phase 4.")
                .on_sidebar()
                .into_any_element(),
            SidebarTab::History => EmptyState::new("No history yet")
                .description("Queries you run will be listed here.")
                .on_sidebar()
                .into_any_element(),
        };

        let target = self.connections.read(cx).target();
        let (dot, label): (_, SharedString) = match target {
            Some(target) => (theme.env_local, target.database.clone().into()),
            None => (theme.text_subtle, "Not connected".into()),
        };
        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w(px(0.0))
            .child(div().size(px(6.0)).flex_shrink_0().rounded_full().bg(dot))
            .child(
                div()
                    .truncate()
                    .font_family(MONO)
                    .text_size(px(12.0))
                    .text_color(theme.sidebar_text_muted)
                    .child(label),
            );

        Sidebar::new(
            self.sidebar_tab,
            cx.listener(|workspace, tab: &SidebarTab, _, cx| {
                workspace.sidebar_tab = *tab;
                cx.notify();
            }),
            body,
            footer,
        )
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Tab moves focus even when nothing is focused yet.
        let root = div()
            .size_full()
            .key_context(CONTEXT)
            .on_action(|_: &FocusNext, window, _| window.focus_next())
            .on_action(|_: &FocusPrevious, window, _| window.focus_prev());

        if let Some(gallery) = self.gallery.clone() {
            return root.child(gallery);
        }

        let theme = Theme::default();
        let has_tab = self.tabs.active().is_some();

        let main = div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex()
            .flex_col()
            .child(self.navigation_bar(theme, cx))
            .child(self.tab_strip(theme, cx))
            .child(self.content(cx))
            .when(has_tab, |main| main.child(self.grid_footer(theme, cx)));

        root.flex()
            .flex_col()
            .bg(theme.canvas)
            .text_color(theme.text)
            .on_action(
                cx.listener(|workspace, _: &ToggleSidebar, _, cx| workspace.toggle_sidebar(cx)),
            )
            .on_action(
                cx.listener(|workspace, _: &ToggleInspector, _, cx| workspace.toggle_inspector(cx)),
            )
            .on_action(cx.listener(|workspace, _: &GoBack, _, cx| workspace.go_back(cx)))
            .on_action(cx.listener(|workspace, _: &GoForward, _, cx| workspace.go_forward(cx)))
            .on_action(cx.listener(|workspace, _: &ShowFilters, window, cx| {
                workspace.show_filters(window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &CloseTab, _, cx| {
                workspace.tabs.close_active();
                workspace.tabs_changed(cx);
            }))
            .child(self.toolbar(theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .when(self.sidebar_open, |row| row.child(self.sidebar(theme, cx)))
                    .child(main)
                    .when(self.inspector_open, |row| row.child(self.inspector(cx))),
            )
    }
}
