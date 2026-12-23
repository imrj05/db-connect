//! The Settings window (⌘,): panes in a sidebar, with a search field that
//! narrows them to the settings whose names match.
//!
//! Each setting is an [`Item`]: a pane, a label, a line of help and a
//! control reading and writing one field of [`Settings`]. A change is saved
//! at once and every window redraws with it.

use gpui::{
    actions, div, prelude::*, px, rgba, size, App, Bounds, Context, ElementId, Entity, FocusHandle,
    Focusable, FontWeight, KeyBinding, Keystroke, SharedString, StyledText, Subscription,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions,
};

use super::components::sql_highlights;
use super::components::{Checkbox, ListRow, TextField};
use crate::keymap::{self, Command, COMMANDS};
use crate::settings::{update_settings, Appearance, Settings, MONO_FONTS};
use crate::theme::Theme;

const CONTEXT: &str = "Settings";

actions!(settings_window, [CloseSettings]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-w", CloseSettings, Some(CONTEXT)),
        KeyBinding::new("escape", CloseSettings, Some(CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    General,
    Table,
    Editor,
    Appearance,
    Security,
    Keymap,
}

impl Pane {
    pub const ALL: [Self; 6] = [
        Self::General,
        Self::Table,
        Self::Editor,
        Self::Appearance,
        Self::Security,
        Self::Keymap,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Table => "Table",
            Self::Editor => "Editor",
            Self::Appearance => "Fonts & Themes",
            Self::Security => "Security",
            Self::Keymap => "Keymap",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Table => "table",
            Self::Editor => "editor",
            Self::Appearance => "appearance",
            Self::Security => "security",
            Self::Keymap => "keymap",
        }
    }
}

/// How a setting is changed.
pub enum Control {
    Toggle {
        get: fn(&Settings) -> bool,
        set: fn(&mut Settings, bool),
    },
    /// A whole number between `min` and `max`, stepped by `step`.
    Number {
        get: fn(&Settings) -> u64,
        set: fn(&mut Settings, u64),
        min: u64,
        max: u64,
        step: u64,
        unit: &'static str,
    },
    /// One of a few named options, shown side by side.
    Choice {
        options: &'static [&'static str],
        get: fn(&Settings) -> usize,
        set: fn(&mut Settings, usize),
    },
    /// `sample` drawn in the font, size and line height `font` reads, so a
    /// change shows before it is used. `sql` colours it as the editor does.
    Preview {
        sample: &'static str,
        font: fn(&Settings) -> (String, u64, u64),
        sql: bool,
    },
    /// A command's shortcut: click to record a new one.
    Shortcut(&'static Command),
}

/// What the Keymap pane needs from the window to draw a shortcut row.
struct Keys {
    recording: Option<&'static str>,
    notice: Option<(&'static str, String)>,
    view: WeakEntity<SettingsWindow>,
}

fn font_index(name: &str) -> usize {
    MONO_FONTS
        .iter()
        .position(|font| *font == name)
        .unwrap_or(0)
}

pub struct Item {
    pub pane: Pane,
    pub id: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub control: Control,
}

impl Item {
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || [self.label, self.help, self.pane.label()]
                .iter()
                .any(|text| text.to_lowercase().contains(query))
    }
}

/// Every setting, in the order the panes show them.
pub fn items() -> Vec<Item> {
    let mut items = vec![
        Item {
            pane: Pane::Appearance,
            id: "appearance",
            label: "Appearance",
            help: "Auto follows the system's light or dark look.",
            control: Control::Choice {
                options: &["Auto", "Light", "Dark"],
                get: |settings| match settings.appearance {
                    Appearance::Auto => 0,
                    Appearance::Light => 1,
                    Appearance::Dark => 2,
                },
                set: |settings, index| {
                    settings.appearance = match index {
                        1 => Appearance::Light,
                        2 => Appearance::Dark,
                        _ => Appearance::Auto,
                    }
                },
            },
        },
        Item {
            pane: Pane::Security,
            id: "warn-unbounded-writes",
            label: "Warn before changing every row",
            help: "Ask before an UPDATE or DELETE without WHERE runs, even on a local database.",
            control: Control::Toggle {
                get: |settings| settings.warn_unbounded_writes,
                set: |settings, value| settings.warn_unbounded_writes = value,
            },
        },
        Item {
            pane: Pane::Security,
            id: "record-query-history",
            label: "Record query history",
            help: "Save SQL runs on this device. Turning this off keeps existing history and still saves drafts.",
            control: Control::Toggle {
                get: |settings| settings.record_query_history,
                set: |settings, value| settings.record_query_history = value,
            },
        },
        Item {
            pane: Pane::Appearance,
            id: "editor-font",
            label: "Editor font",
            help: "The SQL editor's monospaced font.",
            control: Control::Choice {
                options: MONO_FONTS,
                get: |settings| font_index(&settings.editor_font),
                set: |settings, index| settings.editor_font = MONO_FONTS[index].to_string(),
            },
        },
        Item {
            pane: Pane::Appearance,
            id: "editor-font-size",
            label: "Editor size",
            help: "Text size in the SQL editor.",
            control: Control::Number {
                get: |settings| settings.editor_font_size,
                set: |settings, value| settings.editor_font_size = value,
                min: 9,
                max: 24,
                step: 1,
                unit: "pt",
            },
        },
        Item {
            pane: Pane::Appearance,
            id: "editor-line-height",
            label: "Editor line height",
            help: "Distance from one line of SQL to the next.",
            control: Control::Number {
                get: |settings| settings.editor_line_height,
                set: |settings, value| settings.editor_line_height = value,
                min: 12,
                max: 40,
                step: 1,
                unit: "pt",
            },
        },
        Item {
            pane: Pane::Appearance,
            id: "editor-preview",
            label: "Editor preview",
            help: "",
            control: Control::Preview {
                sample: "SELECT id, name, 'paid' AS status\nFROM orders -- latest first\nORDER BY placed_at DESC;",
                font: |settings| {
                    (
                        settings.editor_font.clone(),
                        settings.editor_font_size,
                        settings.editor_line_height,
                    )
                },
                sql: true,
            },
        },
        Item {
            pane: Pane::Appearance,
            id: "grid-font",
            label: "Grid font",
            help: "The font of values in table and query results.",
            control: Control::Choice {
                options: MONO_FONTS,
                get: |settings| font_index(&settings.grid_font),
                set: |settings, index| settings.grid_font = MONO_FONTS[index].to_string(),
            },
        },
        Item {
            pane: Pane::Appearance,
            id: "grid-font-size",
            label: "Grid size",
            help: "Text size of values in the grid; new columns are fitted to it.",
            control: Control::Number {
                get: |settings| settings.grid_font_size,
                set: |settings, value| settings.grid_font_size = value,
                min: 10,
                max: 16,
                step: 1,
                unit: "pt",
            },
        },
        Item {
            pane: Pane::Appearance,
            id: "grid-preview",
            label: "Grid preview",
            help: "",
            control: Control::Preview {
                sample: "42    Customer 42    paid      7.25\n43    Customer 43    shipped  14.50",
                font: |settings| {
                    let size = settings.grid_font_size;
                    (settings.grid_font.clone(), size, 28)
                },
                sql: false,
            },
        },
        Item {
            pane: Pane::General,
            id: "query-timeout",
            label: "Query timeout",
            help: "How long a statement may run before the server stops it.",
            control: Control::Number {
                get: |settings| settings.query_timeout_secs,
                set: |settings, value| settings.query_timeout_secs = value,
                min: 1,
                max: 3600,
                step: 5,
                unit: "seconds",
            },
        },
        Item {
            pane: Pane::General,
            id: "keep-alive",
            label: "Keep connections alive",
            help: "Check idle connections every minute so the server and \
                   firewalls don't drop them.",
            control: Control::Toggle {
                get: |settings| settings.keep_alive,
                set: |settings, value| settings.keep_alive = value,
            },
        },
        Item {
            pane: Pane::Table,
            id: "striped-rows",
            label: "Striped rows",
            help: "Tint every other row in table and query results.",
            control: Control::Toggle {
                get: |settings| settings.striped_rows,
                set: |settings, value| settings.striped_rows = value,
            },
        },
        Item {
            pane: Pane::Table,
            id: "row-numbers",
            label: "Row numbers",
            help: "Number the rows in the grid's left margin.",
            control: Control::Toggle {
                get: |settings| settings.row_numbers,
                set: |settings, value| settings.row_numbers = value,
            },
        },
        Item {
            pane: Pane::Table,
            id: "count-estimate",
            label: "Estimate counts above",
            help: "A table with more rows than this shows the planner's estimate \
                   instead of counting every row.",
            control: Control::Number {
                get: |settings| settings.count_estimate_above,
                set: |settings, value| settings.count_estimate_above = value,
                min: 0,
                max: 100_000_000,
                step: 50_000,
                unit: "rows",
            },
        },
        Item {
            pane: Pane::Editor,
            id: "uppercase-keywords",
            label: "Uppercase keywords",
            help: "Turn SQL keywords such as select and from uppercase as you type.",
            control: Control::Toggle {
                get: |settings| settings.uppercase_keywords,
                set: |settings, value| settings.uppercase_keywords = value,
            },
        },
        Item {
            pane: Pane::Editor,
            id: "close-brackets",
            label: "Close brackets and quotes",
            help: "Typing ( [ ' or \" adds its closer; typing the closer steps over it.",
            control: Control::Toggle {
                get: |settings| settings.close_brackets,
                set: |settings, value| settings.close_brackets = value,
            },
        },
        Item {
            pane: Pane::Editor,
            id: "indent-with-tabs",
            label: "Indent with tabs",
            help: "Tab inserts a tab character instead of spaces.",
            control: Control::Toggle {
                get: |settings| settings.indent_with_tabs,
                set: |settings, value| settings.indent_with_tabs = value,
            },
        },
        Item {
            pane: Pane::Editor,
            id: "tab-width",
            label: "Tab width",
            help: "Spaces Tab inserts, and how wide a tab character is drawn.",
            control: Control::Number {
                get: |settings| settings.tab_width,
                set: |settings, value| settings.tab_width = value,
                min: 1,
                max: 8,
                step: 1,
                unit: "spaces",
            },
        },
    ];
    items.extend(COMMANDS.iter().map(|command| Item {
        pane: Pane::Keymap,
        id: command.id,
        label: command.label,
        help: "",
        control: Control::Shortcut(command),
    }));
    items
}

pub struct SettingsWindow {
    pane: Pane,
    search: Entity<TextField>,
    focus: FocusHandle,
    /// The command whose new shortcut the next key press records.
    recording: Option<&'static str>,
    /// Why the last key pressed for a command wasn't taken.
    notice: Option<(&'static str, String)>,
    _search_changed: Subscription,
    _keys: Subscription,
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Brings the Settings window forward, opening it the first time.
pub fn open_settings(cx: &mut App) {
    if let Some(handle) = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<SettingsWindow>())
    {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let window_size = size(px(760.0), px(520.0));
    let bounds = Bounds::centered(None, window_size, cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(560.0), px(360.0))),
            titlebar: Some(TitlebarOptions {
                title: Some("Settings".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |window, cx| {
            crate::theme::follow_system(window);
            let view = cx.new(SettingsWindow::new);
            let search = view.read(cx).search.clone();
            window.focus(&search.focus_handle(cx));
            view
        },
    );
    if let Err(error) = opened {
        eprintln!("Couldn't open Settings: {error:#}");
    }
}

impl SettingsWindow {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new("Search settings", cx));
        let search_changed = cx.observe(&search, |_, _, cx| cx.notify());
        // While recording, the key press is the new shortcut: it is taken
        // before any binding sees it, so ⌘W can be recorded, not obeyed.
        let view = cx.entity().downgrade();
        let keys = cx.intercept_keystrokes(move |event, _, cx| {
            let Some(view) = view.upgrade() else {
                return;
            };
            if view.read(cx).recording.is_none() {
                return;
            }
            cx.stop_propagation();
            let keystroke = event.keystroke.clone();
            view.update(cx, |view, cx| view.record(&keystroke, cx));
        });
        Self {
            pane: Pane::General,
            search,
            focus: cx.focus_handle(),
            recording: None,
            notice: None,
            _search_changed: search_changed,
            _keys: keys,
        }
    }

    /// Starts recording a new shortcut for the command `id`.
    pub fn start_recording(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.recording = Some(id);
        self.notice = None;
        cx.notify();
    }

    /// Takes `keystroke` as the recording command's new shortcut: Esc stops,
    /// and a key without a modifier or one another command has is refused
    /// with a reason, still recording.
    pub fn record(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let Some(id) = self.recording else {
            return;
        };
        let modifiers = keystroke.modifiers;
        let bare = !(modifiers.platform || modifiers.control || modifiers.alt || modifiers.shift);
        if keystroke.key == "escape" && bare {
            self.recording = None;
            self.notice = None;
            cx.notify();
            return;
        }
        match keymap::normalize(&keystroke.unparse()) {
            Err(reason) => self.notice = Some((id, reason)),
            Ok(key) => {
                let custom = crate::settings::current(cx).keymap;
                match keymap::clash(&custom, id, &key) {
                    Some(other) => {
                        self.notice =
                            Some((id, format!("{} is already {other}.", keymap::label(&key))))
                    }
                    None => {
                        self.recording = None;
                        self.notice = None;
                        update_settings(cx, |settings| keymap::set(&mut settings.keymap, id, &key));
                    }
                }
            }
        }
        cx.notify();
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).text().trim().to_lowercase()
    }

    /// The panes to list: all of them, or those with a setting that matches.
    fn panes(&self, cx: &App) -> Vec<Pane> {
        let query = self.query(cx);
        if query.is_empty() {
            return Pane::ALL.to_vec();
        }
        let items = items();
        Pane::ALL
            .into_iter()
            .filter(|pane| {
                pane.label().to_lowercase().contains(&query)
                    || items
                        .iter()
                        .any(|item| item.pane == *pane && item.matches(&query))
            })
            .collect()
    }

    /// The pane shown: the chosen one while it is listed, else the first.
    fn shown_pane(&self, cx: &App) -> Option<Pane> {
        let panes = self.panes(cx);
        panes
            .contains(&self.pane)
            .then_some(self.pane)
            .or_else(|| panes.first().copied())
    }

    fn select(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.pane = pane;
        cx.notify();
    }

    fn control(item: &Item, settings: &Settings, theme: Theme, keys: &Keys) -> gpui::AnyElement {
        match &item.control {
            Control::Toggle { get, set } => {
                let (get, set) = (*get, *set);
                let on = get(settings);
                Checkbox::new(
                    ElementId::Name(format!("setting-{}", item.id).into()),
                    on,
                    item.label,
                )
                .on_click(move |_, _, cx| update_settings(cx, |settings| set(settings, !on)))
                .into_any_element()
            }
            Control::Number {
                get,
                set,
                min,
                max,
                step,
                unit,
            } => {
                let (get, set, min, max, step) = (*get, *set, *min, *max, *step);
                let value = get(settings);
                let stepper = |id: &str, text: &'static str, next: u64, enabled: bool| {
                    div()
                        .id(ElementId::Name(id.to_string().into()))
                        .size(px(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface)
                        .text_color(if enabled {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .when(enabled, |button| {
                            button
                                .cursor_pointer()
                                .hover(move |style| style.bg(theme.surface_muted))
                                .on_click(move |_, _, cx| {
                                    update_settings(cx, |settings| set(settings, next))
                                })
                        })
                        .child(text)
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(160.0))
                            .text_sm()
                            .text_color(theme.text)
                            .child(item.label),
                    )
                    .child(stepper(
                        &format!("setting-{}-less", item.id),
                        "−",
                        value.saturating_sub(step).max(min),
                        value > min,
                    ))
                    .child(
                        div()
                            .debug_selector({
                                let id = item.id;
                                move || format!("setting-{id}-value")
                            })
                            .min_w(px(48.0))
                            .text_center()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(value.to_string()),
                    )
                    .child(stepper(
                        &format!("setting-{}-more", item.id),
                        "+",
                        value.saturating_add(step).min(max),
                        value < max,
                    ))
                    .child(div().text_sm().text_color(theme.text_muted).child(*unit))
                    .into_any_element()
            }
            Control::Choice { options, get, set } => {
                let (get, set) = (*get, *set);
                let chosen = get(settings);
                let segments = options.iter().enumerate().map(|(index, option)| {
                    let on = index == chosen;
                    div()
                        .id(ElementId::Name(
                            format!("setting-{}-{}", item.id, option.to_lowercase()).into(),
                        ))
                        .px_2()
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .text_sm()
                        .cursor_pointer()
                        .when(on, |segment| {
                            segment
                                .bg(theme.accent)
                                .text_color(theme.accent_text)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!on, |segment| {
                            segment
                                .text_color(theme.text)
                                .hover(move |style| style.bg(theme.hover))
                        })
                        .on_click(move |_, _, cx| {
                            update_settings(cx, |settings| set(settings, index))
                        })
                        .child(*option)
                });
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(160.0))
                            .text_sm()
                            .text_color(theme.text)
                            .child(item.label),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(2.0))
                            .p(px(2.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.surface)
                            .children(segments),
                    )
                    .into_any_element()
            }
            Control::Preview { sample, font, sql } => {
                let (family, size, line_height) = font(settings);
                let text: SharedString = (*sample).into();
                let styled = if *sql {
                    StyledText::new(text).with_highlights(sql_highlights(sample))
                } else {
                    StyledText::new(text)
                };
                div()
                    .max_w(px(480.0))
                    .px_3()
                    .py_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .font_family(SharedString::from(family))
                    .text_size(px(size as f32))
                    .line_height(px(line_height as f32))
                    .child(styled)
                    .into_any_element()
            }
            Control::Shortcut(command) => {
                let command: &'static Command = command;
                let recording = keys.recording == Some(command.id);
                let custom = settings.keymap.contains_key(command.id);
                let shown = if recording {
                    "Press a shortcut…".to_string()
                } else {
                    keymap::label(&keymap::binding(&settings.keymap, command))
                };
                let view = keys.view.clone();
                let record = div()
                    .id(ElementId::Name(format!("shortcut-{}", command.id).into()))
                    .min_w(px(96.0))
                    .px_2()
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .border_1()
                    .text_sm()
                    .text_center()
                    .cursor_pointer()
                    .when(recording, |button| {
                        button.border_color(theme.accent).text_color(theme.accent)
                    })
                    .when(!recording, |button| {
                        button
                            .border_color(theme.border)
                            .bg(theme.surface)
                            .text_color(theme.text)
                            .hover(move |style| style.bg(theme.hover))
                    })
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |view, cx| view.start_recording(command.id, cx));
                    })
                    .child(shown);
                let reset = custom.then(|| {
                    div()
                        .id(ElementId::Name(
                            format!("shortcut-{}-reset", command.id).into(),
                        ))
                        .text_sm()
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            update_settings(cx, |settings| {
                                settings.keymap.remove(command.id);
                            })
                        })
                        .child("Reset")
                });
                let notice = keys
                    .notice
                    .as_ref()
                    .filter(|(id, _)| *id == command.id)
                    .map(|(_, text)| text.clone());
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(240.0))
                                    .text_sm()
                                    .text_color(theme.text)
                                    .child(item.label),
                            )
                            .child(record)
                            .children(reset),
                    )
                    .children(notice.map(|text| {
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.danger)
                            .child(text)
                    }))
                    .into_any_element()
            }
        }
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let query = self.query(cx);
        let shown = self.shown_pane(cx);
        let settings = cx.global::<Settings>().clone();
        let keys = Keys {
            recording: self.recording,
            notice: self.notice.clone(),
            view: cx.entity().downgrade(),
        };

        let sidebar = div()
            .w(px(200.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(div().pb_1().child(self.search.clone()))
            .children(self.panes(cx).into_iter().map(|pane| {
                div()
                    .debug_selector(move || format!("settings-pane-{}", pane.id()))
                    .child(
                        ListRow::new(
                            ElementId::Name(format!("pane-{}", pane.id()).into()),
                            pane.label(),
                        )
                        .on_sidebar()
                        .selected(Some(pane) == shown)
                        .on_click(cx.listener(move |view, _, _, cx| view.select(pane, cx))),
                    )
            }));

        let content = match shown {
            None => div()
                .p_6()
                .text_sm()
                .text_color(theme.text_muted)
                .child("No setting matches that search."),
            Some(pane) => {
                let items: Vec<Item> = items()
                    .into_iter()
                    .filter(|item| {
                        item.pane == pane
                            && (item.matches(&query)
                                || pane.label().to_lowercase().contains(&query))
                    })
                    .collect();
                let empty = items.is_empty();
                div()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .text_size(px(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(pane.label()),
                    )
                    .children(items.into_iter().map(|item| {
                        div()
                            .debug_selector({
                                let id = item.id;
                                move || format!("setting-{id}")
                            })
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(Self::control(&item, &settings, theme, &keys))
                            .when(!item.help.is_empty(), |row| {
                                row.child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(theme.text_muted)
                                        .child(SharedString::from(item.help)),
                                )
                            })
                    }))
                    .when(empty, |content| {
                        content.child(
                            div()
                                .text_sm()
                                .text_color(theme.text_muted)
                                .child("Nothing to set here yet."),
                        )
                    })
            }
        };

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSettings, window, _| window.remove_window())
            .size_full()
            .flex()
            .bg(theme.canvas)
            .text_color(theme.text)
            .child(sidebar)
            .child(
                div()
                    .id("settings-content")
                    .flex_1()
                    .h_full()
                    .overflow_y_scroll()
                    .border_color(rgba(0x00000000))
                    .child(content),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SettingsFile;

    fn window(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<SettingsWindow>, &mut gpui::VisualTestContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cx.set_global(Settings::default());
            cx.set_global(SettingsFile::in_dir(dir.path()));
        });
        // The folder lives on in the global; leak it so it outlives the test body.
        std::mem::forget(dir);
        cx.add_window_view(|_, cx| SettingsWindow::new(cx))
    }

    #[gpui::test]
    fn every_pane_is_listed_and_search_narrows_them(cx: &mut gpui::TestAppContext) {
        let (view, cx) = window(cx);
        cx.run_until_parked();
        for selector in [
            "settings-pane-general",
            "settings-pane-table",
            "settings-pane-editor",
            "settings-pane-appearance",
            "settings-pane-security",
            "settings-pane-keymap",
        ] {
            assert!(cx.debug_bounds(selector).is_some(), "{selector} is listed");
        }
        cx.update(|_, cx| {
            let search = view.read(cx).search.clone();
            search.update(cx, |field, cx| field.set_text("timeout", cx));
            assert_eq!(view.read(cx).panes(cx), [Pane::General]);
            search.update(cx, |field, cx| field.set_text("keymap", cx));
            assert_eq!(view.read(cx).panes(cx), [Pane::Keymap]);
            search.update(cx, |field, cx| field.set_text("zzz", cx));
            assert!(view.read(cx).panes(cx).is_empty());
            assert_eq!(view.read(cx).shown_pane(cx), None);
        });
    }

    #[gpui::test]
    fn a_change_is_saved_and_read_back(cx: &mut gpui::TestAppContext) {
        let (_view, cx) = window(cx);
        cx.run_until_parked();
        let more = cx
            .debug_bounds("setting-query-timeout")
            .expect("the timeout setting shows");
        assert!(more.size.width > px(0.0));
        cx.update(|_, cx| update_settings(cx, |settings| settings.query_timeout_secs = 12));
        let saved = cx.update(|_, cx| cx.global::<SettingsFile>().load());
        assert_eq!(saved.query_timeout_secs, 12);
        assert_eq!(
            cx.update(|_, cx| cx.global::<Settings>().query_timeout_secs),
            12
        );
    }

    #[gpui::test]
    fn query_history_can_be_switched_off_in_security(cx: &mut gpui::TestAppContext) {
        let (view, cx) = window(cx);
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| view.select(Pane::Security, cx));
        });
        cx.run_until_parked();
        let row = cx.debug_bounds("setting-record-query-history").unwrap();
        cx.simulate_click(
            row.origin + gpui::point(px(10.0), px(10.0)),
            gpui::Modifiers::none(),
        );
        cx.update(|_, cx| {
            assert!(!cx.global::<Settings>().record_query_history);
            assert!(!cx.global::<SettingsFile>().load().record_query_history);
        });
    }

    #[gpui::test]
    fn a_recorded_shortcut_is_saved_and_a_clash_is_refused(cx: &mut gpui::TestAppContext) {
        let (view, cx) = window(cx);
        view.update(cx, |view, cx| view.select(Pane::Keymap, cx));
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("setting-reload").is_some(),
            "Reload is listed"
        );

        let key = |text: &str| Keystroke::parse(text).unwrap();
        view.update(cx, |view, cx| {
            view.start_recording("reload", cx);
            // ⌘T is New query tab's: refused, still recording.
            view.record(&key("cmd-t"), cx);
            assert_eq!(view.recording, Some("reload"));
            let (_, notice) = view.notice.clone().unwrap();
            assert_eq!(notice, "⌘T is already New query tab.");
            // A bare letter isn't a shortcut.
            view.record(&key("r"), cx);
            assert!(view.notice.as_ref().unwrap().1.contains("⌘, ⌃ or ⌥"));
            view.record(&key("alt-cmd-r"), cx);
            assert_eq!(view.recording, None);
        });
        let saved = cx.update(|_, cx| cx.global::<SettingsFile>().load());
        assert_eq!(
            saved.keymap.get("reload").map(String::as_str),
            Some("alt-cmd-r")
        );

        view.update(cx, |view, cx| {
            view.start_recording("reload", cx);
            view.record(&key("escape"), cx);
            assert_eq!(view.recording, None, "Esc stops recording");
        });
    }

    #[gpui::test]
    fn the_font_preview_follows_the_size(cx: &mut gpui::TestAppContext) {
        let (view, cx) = window(cx);
        view.update(cx, |view, cx| view.select(Pane::Appearance, cx));
        cx.run_until_parked();
        let height = |cx: &mut gpui::VisualTestContext| {
            cx.debug_bounds("setting-editor-preview")
                .expect("the editor preview shows")
                .size
                .height
        };
        let before = height(cx);
        cx.update(|_, cx| {
            update_settings(cx, |settings| {
                settings.editor_font_size = 20;
                settings.editor_line_height = 30;
            })
        });
        cx.run_until_parked();
        let after = height(cx);
        // Three lines, each 10 points taller.
        assert!(after - before >= px(29.0), "{before:?} → {after:?}");
        assert!(cx.debug_bounds("setting-grid-preview").is_some());
    }
}
