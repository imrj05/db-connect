//! Design tokens for the DB Connect shell.
//!
//! Components read colors from here instead of hardcoding them, so the whole
//! shell can be re-themed from one place.

use gpui::{rgb, Rgba};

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
    /// Hairline border around raised surfaces.
    pub border: Rgba,
    /// Background of hovered rows and secondary controls.
    pub hover: Rgba,
    /// Accent used for primary actions and focus.
    pub accent: Rgba,
    /// Accent of a hovered primary action.
    pub accent_hover: Rgba,
    /// Text and icons on the accent color.
    pub accent_text: Rgba,
    /// Background of disabled controls.
    pub disabled: Rgba,
    /// Text on disabled controls.
    pub disabled_text: Rgba,
    /// Error text and destructive states.
    pub danger: Rgba,
    /// Sidebar background.
    pub sidebar: Rgba,
    /// Primary text on the sidebar.
    pub sidebar_text: Rgba,
    /// Secondary text on the sidebar.
    pub sidebar_text_muted: Rgba,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            canvas: rgb(0xf7f7f5),
            text: rgb(0x202522),
            text_muted: rgb(0x5a6860),
            text_subtle: rgb(0x69786e),
            surface: rgb(0xffffff),
            border: rgb(0xdcdcd6),
            hover: rgb(0xeceee9),
            accent: rgb(0x2f6f57),
            accent_hover: rgb(0x285f4a),
            accent_text: rgb(0xffffff),
            disabled: rgb(0xe4e6e1),
            disabled_text: rgb(0x9aa39c),
            danger: rgb(0xb3261e),
            sidebar: rgb(0x1d2925),
            sidebar_text: rgb(0xf1f5f1),
            sidebar_text_muted: rgb(0xa8bbb0),
        }
    }
}
