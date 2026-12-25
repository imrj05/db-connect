//! Design tokens for the app, following `design.md` and the coss UI palette
//! (<https://coss.com/ui/docs>).
//!
//! Components read colours from here instead of hardcoding them, so the shell can
//! be re-themed from one place. coss is monochrome by design: the primary action
//! is near-black on light and near-white on dark, surfaces differ by a few points
//! of neutral, and hue is reserved for status — green for local/connected, amber
//! for staging and unsaved changes, red for production and destruction.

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

/// Corner radii, from coss's `--radius` scale (`10px`, with `md = radius - 2`),
/// one step tighter so controls keep a desktop app's density.
pub const RADIUS_SM: f32 = 6.0;
/// Buttons, inputs, selects and other controls.
pub const RADIUS_MD: f32 = 8.0;
/// Panels, popovers, menus and tooltips.
pub const RADIUS_LG: f32 = 10.0;
/// Modals and sheets.
pub const RADIUS_XL: f32 = 12.0;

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
    /// A control lifted off a `surface_muted` track, such as a segmented
    /// control's chosen segment: white in light, a step above `surface` in dark.
    pub raised: Rgba,
    /// Background of toolbars, grid headers, and the status bar.
    pub surface_muted: Rgba,
    /// Hairline border around raised surfaces.
    pub border: Rgba,
    /// Lighter divider inside a surface, such as a cell edge.
    pub border_subtle: Rgba,
    /// Border of a field or select, a shade stronger than `border` as coss's
    /// `--input` is against its `--border`.
    pub border_input: Rgba,
    /// Background of hovered rows and secondary controls: coss's `--accent`,
    /// which is a neutral tint and not the primary fill.
    pub hover: Rgba,
    /// Tinted background of a selected list or tree row, which keeps its text colour.
    pub selection_muted: Rgba,
    /// The primary fill and focus border: coss's `--primary`, near-black on
    /// light and near-white on dark. Hovers and highlighted rows use `hover`
    /// and `selection_muted` instead, so this colour stays rare.
    pub accent: Rgba,
    /// `accent` at 90%, as coss hovers a primary button.
    pub accent_hover: Rgba,
    /// Text and icons on `accent`.
    pub accent_text: Rgba,
    /// Focus ring drawn outside a focused control.
    pub focus_ring: Rgba,
    /// Background behind selected text in an input.
    pub text_selection: Rgba,
    /// Background of disabled controls.
    pub disabled: Rgba,
    /// Text on disabled controls.
    pub disabled_text: Rgba,
    /// Error text and destructive icons.
    pub danger: Rgba,
    /// Fill of a destructive action, such as Delete.
    pub danger_solid: Rgba,
    /// Text drawn on `danger_solid`.
    pub danger_solid_text: Rgba,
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
            // coss: white background, neutral-800 text.
            canvas: rgb(0xffffff),
            text: rgb(0x262626),
            text_muted: rgb(0x686868),
            text_subtle: rgb(0x9c9c9c),
            // coss card is the background; muted surfaces are black at 4%.
            surface: rgb(0xffffff),
            raised: rgb(0xffffff),
            surface_muted: rgb(0xf5f5f5),
            border: rgb(0xebebeb),
            border_subtle: rgb(0xf2f2f2),
            // coss `--input`: black at 10%, a shade stronger than `--border`.
            border_input: rgb(0xe4e4e4),
            hover: rgb(0xf3f3f3),
            // Black at 6%: a selected row is quieter than a filled control.
            selection_muted: rgb(0xf0f0f0),
            accent: rgb(0x262626),
            // `primary` at 90% over white, coss's hover.
            accent_hover: rgb(0x3d3d3d),
            accent_text: rgb(0xfafafa),
            // coss `--ring`: neutral-400.
            focus_ring: rgba(0xa3a3a3cc),
            // `accent` at 16%, so text on it stays readable.
            text_selection: rgba(0x26262629),
            disabled: rgb(0xf5f5f5),
            disabled_text: rgb(0xa3a3a3),
            // coss `--destructive-foreground`: red-700, dark enough for text.
            danger: rgb(0xc10007),
            // coss `--destructive`: red-500, the fill of a destructive action.
            danger_solid: rgb(0xfb2c36),
            danger_solid_text: rgb(0xffffff),
            // coss status: emerald-500, amber-500 and red-500.
            env_local: rgb(0x00bc7d),
            env_staging: rgb(0xfe9a00),
            env_prod: rgb(0xfb2c36),
            // `env_staging` at 12% over the surface.
            cell_dirty_bg: rgb(0xfff3e0),
            row_added_bg: rgba(0x00bc7d1f),
            row_deleted_bg: rgba(0xfb2c361f),
            row_stripe: rgba(0x00000008),
            cell_match: rgb(0xfe9a00),
            // Black at 40%, as coss's dialog scrim.
            overlay_scrim: rgba(0x0a0a0a66),
            // coss sidebar: neutral-50, accents black at 4%.
            sidebar: rgb(0xfafafa),
            sidebar_text: rgb(0x262626),
            sidebar_text_muted: rgb(0x686868),
            sidebar_hover: rgb(0xf0f0f0),
            sidebar_danger: rgb(0xc10007),
            // The GitHub light theme coss highlights its code samples with.
            code_keyword: rgb(0xd73a49),
            code_string: rgb(0x032f62),
        }
    }

    /// The same roles on dark surfaces. coss starts from neutral-950 lifted 4%
    /// toward white, and inverts the primary action to near-white.
    pub fn dark() -> Self {
        Self {
            canvas: rgb(0x141414),
            text: rgb(0xf5f5f5),
            text_muted: rgb(0x818181),
            text_subtle: rgb(0x6b6b6b),
            surface: rgb(0x171717),
            raised: rgb(0x262626),
            surface_muted: rgb(0x1d1d1d),
            border: rgb(0x222222),
            border_subtle: rgb(0x1e1e1e),
            border_input: rgb(0x272727),
            hover: rgb(0x232323),
            selection_muted: rgb(0x272727),
            accent: rgb(0xf5f5f5),
            accent_hover: rgb(0xf0f0f0),
            accent_text: rgb(0x262626),
            focus_ring: rgba(0x8f8f8fcc),
            text_selection: rgba(0xf5f5f52e),
            disabled: rgb(0x1d1d1d),
            disabled_text: rgb(0x6b6b6b),
            danger: rgb(0xff6467),
            danger_solid: rgb(0xfb414a),
            danger_solid_text: rgb(0xffffff),
            env_local: rgb(0x00bc7d),
            env_staging: rgb(0xfe9a00),
            env_prod: rgb(0xfb414a),
            cell_dirty_bg: rgb(0x2a2418),
            row_added_bg: rgba(0x00bc7d26),
            row_deleted_bg: rgba(0xfb414a26),
            row_stripe: rgba(0xffffff08),
            cell_match: rgb(0xfe9a00),
            overlay_scrim: rgba(0x00000099),
            sidebar: rgb(0x111111),
            sidebar_text: rgb(0xf5f5f5),
            sidebar_text_muted: rgb(0xa3a3a3),
            sidebar_hover: rgb(0x1b1b1b),
            sidebar_danger: rgb(0xff6467),
            // The GitHub dark theme coss highlights its code samples with.
            code_keyword: rgb(0xf97583),
            code_string: rgb(0x9ecbff),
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
