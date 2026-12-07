//! Design tokens for the app, following `design.md`.
//!
//! Components read colours from here instead of hardcoding them, so the shell can
//! be re-themed from one place. Semantics are the authority: blue owns selection
//! and primary action, green owns local/connected, amber owns staging and unsaved
//! changes, red owns production and destruction.

use gpui::{rgb, rgba, Rgba};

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
}

impl Default for Theme {
    fn default() -> Self {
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
            sidebar_text_muted: rgb(0x6b7280),
            sidebar_hover: rgb(0xe4e7ec),
            sidebar_danger: rgb(0xb91c1c),
        }
    }
}
