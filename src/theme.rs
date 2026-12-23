//! Design tokens for the app, following `design.md`.
//!
//! Components read colours from here instead of hardcoding them, so the shell can
//! be re-themed from one place. Semantics are the authority: blue owns selection
//! and primary action, green owns local/connected, amber owns staging and unsaved
//! changes, red owns production and destruction.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{rgb, rgba, Rgba, WindowAppearance};

use crate::settings::Appearance;

/// Whether the app draws dark; `Theme::default()` reads it.
static DARK: AtomicBool = AtomicBool::new(false);

/// Switches every `Theme::default()` to the dark or light palette. True
/// when that changed anything.
pub fn set_dark(dark: bool) -> bool {
    DARK.swap(dark, Ordering::Relaxed) != dark
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

/// Whether `appearance` means dark, given the system's current look.
pub fn wants_dark(appearance: Appearance, system: WindowAppearance) -> bool {
    match appearance {
        Appearance::Auto => matches!(
            system,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
        Appearance::Light => false,
        Appearance::Dark => true,
    }
}

/// Applies Settings > Fonts & Themes' appearance, redrawing every window
/// when it changes.
pub fn apply_appearance(cx: &mut gpui::App) {
    let system = cx.window_appearance();
    apply_with(system, cx);
}

fn apply_with(system: WindowAppearance, cx: &mut gpui::App) {
    let appearance = crate::settings::current(cx).appearance;
    if set_dark(wants_dark(appearance, system)) {
        cx.refresh_windows();
    }
}

/// Follows the system's light or dark look while the setting is Auto. Call it
/// as each window opens; any window's change applies to all of them.
pub fn follow_system(window: &gpui::Window) {
    window
        // The window's own look: the app-wide one can lag while launching.
        .observe_window_appearance(|window, cx| apply_with(window.appearance(), cx))
        .detach();
}

/// Semantic colors shared by every component.
#[derive(Clone, Copy)]
pub struct Theme {
    /// Main content background.
    pub canvas: Rgba,
    /// Primary text on the canvas.
    pub text: Rgba,
    /// Secondary text on the canvas.
    pub text_muted: Rgba,
    /// Tertiary text on the canvas.
    pub text_subtle: Rgba,
    /// Background of raised surfaces such as panels and inputs.
    pub surface: Rgba,
    /// Background of toolbars, grid headers, and the status bar.
    pub surface_muted: Rgba,
    /// Hairline border around raised surfaces.
    pub border: Rgba,
    /// Lighter divider inside a surface, such as a cell edge.
    pub border_subtle: Rgba,
    /// Background of hovered rows and secondary controls.
    pub hover: Rgba,
    /// Background of a selected row or cell.
    pub selection: Rgba,
    /// Text drawn on a selected row or cell.
    pub selection_text: Rgba,
    /// Tinted background of a selected list or tree row, which keeps its text colour.
    pub selection_muted: Rgba,
    /// Accent used for primary actions and focus.
    pub accent: Rgba,
    /// Accent of a hovered primary action.
    pub accent_hover: Rgba,
    /// Text and icons on the accent color.
    pub accent_text: Rgba,
    /// Focus ring drawn outside a focused control.
    pub focus_ring: Rgba,
    /// Background behind selected text in an input.
    pub text_selection: Rgba,
    /// Background of disabled controls.
    pub disabled: Rgba,
    /// Text on disabled controls.
    pub disabled_text: Rgba,
    /// Error text and destructive states.
    pub danger: Rgba,
    /// Local environment and connected states.
    pub env_local: Rgba,
    /// Staging environment and unsaved changes.
    pub env_staging: Rgba,
    /// Production environment and destructive intent.
    pub env_prod: Rgba,
    /// Background of a cell with an unsaved edit.
    pub cell_dirty_bg: Rgba,
    /// Background of a row added but not committed yet.
    pub row_added_bg: Rgba,
    /// Background of a row a commit will delete.
    pub row_deleted_bg: Rgba,
    /// Every other row, when Settings stripes them.
    pub row_stripe: Rgba,
    /// Ring around a cell matching the current search.
    pub cell_match: Rgba,
    /// Scrim behind modals and sheets.
    pub overlay_scrim: Rgba,
    /// Sidebar background.
    pub sidebar: Rgba,
    /// Primary text on the sidebar.
    pub sidebar_text: Rgba,
    /// Secondary text on the sidebar.
    pub sidebar_text_muted: Rgba,
    /// Hovered or selected row on the sidebar.
    pub sidebar_hover: Rgba,
    /// Error text on the sidebar.
    pub sidebar_danger: Rgba,
    /// SQL keywords and parameters in the editor.
    pub code_keyword: Rgba,
    /// SQL string literals in the editor.
    pub code_string: Rgba,
}

impl Default for Theme {
    /// The palette the app currently draws with.
    fn default() -> Self {
        if is_dark() {
            Self::dark()
        } else {
            Self::light()
        }
    }
}

impl Theme {
    pub fn light() -> Self {
        Self {
            canvas: rgb(0xf9f9fb),
            text: rgb(0x1c2230),
            text_muted: rgb(0x6b7280),
            text_subtle: rgb(0x9aa1ad),
            surface: rgb(0xffffff),
            surface_muted: rgb(0xf2f3f6),
            border: rgb(0xd5d8de),
            border_subtle: rgb(0xe4e6ea),
            hover: rgb(0xeceef1),
            selection: rgb(0x2563eb),
            selection_text: rgb(0xffffff),
            // `selection` at 12%, per design.md §8.
            selection_muted: rgba(0x2563eb1f),
            // 5.3:1 against white, so control text on it passes WCAG AA.
            accent: rgb(0x2563eb),
            accent_hover: rgb(0x1d4fd8),
            accent_text: rgb(0xffffff),
            // `accent` at 60%, per design.md §12.
            focus_ring: rgba(0x2563eb99),
            // `accent` at 25%: text stays readable on it.
            text_selection: rgba(0x2563eb40),
            // design.md §10: `text_subtle` on `surface_muted`.
            disabled: rgb(0xf2f3f6),
            disabled_text: rgb(0x9aa1ad),
            danger: rgb(0xb91c1c),
            env_local: rgb(0x10b981),
            env_staging: rgb(0xf59e0b),
            env_prod: rgb(0xef4444),
            cell_dirty_bg: rgb(0xfef3c7),
            // `env_local` at 12%: green owns "new" as it owns "connected".
            row_added_bg: rgba(0x10b9811f),
            // `env_prod` at 12%: red owns destruction.
            row_deleted_bg: rgba(0xef44441f),
            row_stripe: rgba(0x1c22300a),
            cell_match: rgb(0xef4444),
            overlay_scrim: rgba(0x0a0e1638),
            sidebar: rgb(0xf2f3f6),
            sidebar_text: rgb(0x1c2230),
            // 4.8:1 on the sidebar; `text_muted` there was 4.4:1.
            sidebar_text_muted: rgb(0x646b78),
            sidebar_hover: rgb(0xe4e7ec),
            sidebar_danger: rgb(0xb91c1c),
            code_keyword: rgb(0x2563eb),
            code_string: rgb(0xb91c1c),
        }
    }

    /// The same roles on dark surfaces. Blue still owns selection and the
    /// primary action; text colours are lifted so they keep their contrast.
    pub fn dark() -> Self {
        Self {
            canvas: rgb(0x1b1d22),
            text: rgb(0xe6e8ec),
            text_muted: rgb(0xa3a9b4),
            text_subtle: rgb(0x767d89),
            surface: rgb(0x23262c),
            surface_muted: rgb(0x1f2227),
            border: rgb(0x3a3f48),
            border_subtle: rgb(0x2d3139),
            hover: rgb(0x2c3038),
            selection: rgb(0x2563eb),
            selection_text: rgb(0xffffff),
            selection_muted: rgba(0x3b82f633),
            accent: rgb(0x2563eb),
            accent_hover: rgb(0x3271f0),
            accent_text: rgb(0xffffff),
            focus_ring: rgba(0x60a5fa99),
            text_selection: rgba(0x3b82f659),
            disabled: rgb(0x2a2d34),
            disabled_text: rgb(0x6b7280),
            danger: rgb(0xf87171),
            env_local: rgb(0x10b981),
            env_staging: rgb(0xf59e0b),
            env_prod: rgb(0xef4444),
            cell_dirty_bg: rgb(0x47391a),
            row_added_bg: rgba(0x10b98126),
            row_deleted_bg: rgba(0xef444426),
            row_stripe: rgba(0xffffff08),
            cell_match: rgb(0xf87171),
            overlay_scrim: rgba(0x00000080),
            sidebar: rgb(0x17191d),
            sidebar_text: rgb(0xe6e8ec),
            sidebar_text_muted: rgb(0xa3a9b4),
            sidebar_hover: rgb(0x2a2e36),
            sidebar_danger: rgb(0xf87171),
            code_keyword: rgb(0x7aa7ff),
            code_string: rgb(0xf28b82),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `top` drawn over the opaque `bottom`.
    fn over(top: Rgba, bottom: Rgba) -> Rgba {
        let mix = |t: f32, b: f32| t * top.a + b * (1.0 - top.a);
        Rgba {
            r: mix(top.r, bottom.r),
            g: mix(top.g, bottom.g),
            b: mix(top.b, bottom.b),
            a: 1.0,
        }
    }

    /// WCAG 2 contrast ratio.
    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let luminance = |c: Rgba| {
            let channel = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
        };
        let (x, y) = (luminance(a) + 0.05, luminance(b) + 0.05);
        x.max(y) / x.min(y)
    }

    fn check(name: &str, theme: Theme) {
        let pairs = [
            ("text on canvas", theme.text, theme.canvas),
            ("text on surface", theme.text, theme.surface),
            ("text on hover", theme.text, theme.hover),
            ("muted text on canvas", theme.text_muted, theme.canvas),
            ("muted text on surface", theme.text_muted, theme.surface),
            ("selection text", theme.selection_text, theme.selection),
            ("accent text", theme.accent_text, theme.accent),
            (
                "text on selected text",
                theme.text,
                over(theme.text_selection, theme.surface),
            ),
            (
                "text on a selected row",
                theme.text,
                over(theme.selection_muted, theme.surface),
            ),
            ("danger on surface", theme.danger, theme.surface),
            ("keywords", theme.code_keyword, theme.surface),
            ("strings", theme.code_string, theme.surface),
            ("sidebar text", theme.sidebar_text, theme.sidebar),
            (
                "sidebar text on hover",
                theme.sidebar_text,
                theme.sidebar_hover,
            ),
            (
                "muted sidebar text",
                theme.sidebar_text_muted,
                theme.sidebar,
            ),
        ];
        for (what, fg, bg) in pairs {
            let ratio = contrast(fg, bg);
            assert!(ratio >= 4.5, "{name}: {what} is {ratio:.2}:1");
        }
    }

    #[test]
    fn both_themes_pass_contrast_checks() {
        check("light", Theme::light());
        check("dark", Theme::dark());
    }

    #[test]
    fn auto_follows_the_system() {
        assert!(wants_dark(Appearance::Auto, WindowAppearance::VibrantDark));
        assert!(!wants_dark(Appearance::Auto, WindowAppearance::Light));
        assert!(wants_dark(Appearance::Dark, WindowAppearance::Light));
        assert!(!wants_dark(Appearance::Light, WindowAppearance::Dark));
    }
}
