//! Icons, served from the Heroicons set through GPUI's asset source.
//!
//! GPUI resolves `svg().path(..)` through [`AssetSource`] and does not tint the
//! result, so each icon is served with `currentColor` replaced by the colour its
//! surface needs. Names and variants are checked by the `heroicons` crate, so a
//! typo is a compile error rather than a missing image.

use std::borrow::Cow;

use gpui::{AssetSource, Result, Rgba, SharedString};
use heroicons::{icon_name, icon_variant, Icon};

use crate::theme::Theme;

/// An icon the app draws.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconKind {
    Check,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    CircleStack,
    /// A primary-key column.
    Key,
    Minus,
    Plus,
    TableCells,
    XMark,
    /// The command palette.
    MagnifyingGlass,
    /// A saved query.
    CodeBracket,
    /// An action, in the command palette.
    Bolt,
    /// A window outline with its left column marked; toggles the sidebar.
    PanelLeft,
    /// A window outline with its right column marked; toggles the inspector.
    PanelRight,
    /// A production window that refuses writes.
    LockClosed,
    /// A production window with writes unlocked.
    LockOpen,
    /// Export.
    ArrowUpTray,
    /// A view, in the sidebar tree.
    Eye,
    /// A materialized view: stored layers of a query's rows.
    Square3Stack3d,
    /// A function or procedure.
    Variable,
    /// A pop-up button, such as the footer's schema choice.
    ChevronUpDown,
    /// A grid column, in Jump to Column.
    ViewColumns,
}

/// How much emphasis an icon carries; decides the colour baked into the SVG.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconTone {
    /// Default icon colour, for brand marks and active controls.
    Primary,
    /// Secondary icon colour, for disclosure chevrons and row affordances.
    Muted,
    /// Disabled controls.
    Subtle,
    /// On the accent colour, such as a checked checkbox.
    OnAccent,
}

const ALL: [IconKind; 23] = [
    IconKind::Check,
    IconKind::ChevronDown,
    IconKind::ChevronLeft,
    IconKind::ChevronRight,
    IconKind::CircleStack,
    IconKind::Key,
    IconKind::Minus,
    IconKind::Plus,
    IconKind::TableCells,
    IconKind::XMark,
    IconKind::MagnifyingGlass,
    IconKind::CodeBracket,
    IconKind::Bolt,
    IconKind::PanelLeft,
    IconKind::PanelRight,
    IconKind::LockClosed,
    IconKind::LockOpen,
    IconKind::ArrowUpTray,
    IconKind::Eye,
    IconKind::Square3Stack3d,
    IconKind::Variable,
    IconKind::ChevronUpDown,
    IconKind::ViewColumns,
];

impl IconKind {
    /// The asset path for this icon, for `svg().path(..)`.
    pub fn path(self, tone: IconTone) -> SharedString {
        // Dark icons get their own paths, so neither tint is served from the
        // other's cache.
        let look = if crate::theme::is_dark() { "dark/" } else { "" };
        format!("icons/{look}{}/{}.svg", tone.name(), self.name()).into()
    }

    fn name(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::ChevronDown => "chevron-down",
            Self::ChevronLeft => "chevron-left",
            Self::ChevronRight => "chevron-right",
            Self::CircleStack => "circle-stack",
            Self::Key => "key",
            Self::Minus => "minus",
            Self::Plus => "plus",
            Self::TableCells => "table-cells",
            Self::XMark => "x-mark",
            Self::MagnifyingGlass => "magnifying-glass",
            Self::CodeBracket => "code-bracket",
            Self::Bolt => "bolt",
            Self::PanelLeft => "panel-left",
            Self::PanelRight => "panel-right",
            Self::LockClosed => "lock-closed",
            Self::LockOpen => "lock-open",
            Self::ArrowUpTray => "arrow-up-tray",
            Self::Eye => "eye",
            Self::Square3Stack3d => "square-3-stack-3d",
            Self::Variable => "variable",
            Self::ChevronUpDown => "chevron-up-down",
            Self::ViewColumns => "view-columns",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        ALL.into_iter().find(|icon| icon.name() == name)
    }

    fn svg(self) -> String {
        match self {
            Self::Check => outline(icon_name::Check),
            Self::ChevronDown => outline(icon_name::ChevronDown),
            Self::ChevronLeft => outline(icon_name::ChevronLeft),
            Self::ChevronRight => outline(icon_name::ChevronRight),
            Self::CircleStack => outline(icon_name::CircleStack),
            Self::Key => outline(icon_name::Key),
            Self::Minus => outline(icon_name::Minus),
            Self::Plus => outline(icon_name::Plus),
            Self::TableCells => outline(icon_name::TableCells),
            Self::XMark => outline(icon_name::XMark),
            Self::MagnifyingGlass => outline(icon_name::MagnifyingGlass),
            Self::CodeBracket => outline(icon_name::CodeBracket),
            Self::Bolt => outline(icon_name::Bolt),
            // Heroicons has no panel toggle. These are drawn on its grid
            // (24 viewBox, 1.5 stroke, round joins) so they sit with the rest.
            Self::PanelLeft => panel("M9 4.5v15"),
            Self::PanelRight => panel("M15 4.5v15"),
            Self::LockClosed => outline(icon_name::LockClosed),
            Self::LockOpen => outline(icon_name::LockOpen),
            Self::ArrowUpTray => outline(icon_name::ArrowUpTray),
            Self::Eye => outline(icon_name::Eye),
            Self::Square3Stack3d => outline(icon_name::Square3Stack3d),
            Self::Variable => outline(icon_name::Variable),
            Self::ChevronUpDown => outline(icon_name::ChevronUpDown),
            Self::ViewColumns => outline(icon_name::ViewColumns),
        }
    }
}

fn outline<Name>(name: Name) -> String
where
    Name: heroicons::IconName,
    for<'a> Icon<'a, Name, icon_variant::Outline>: heroicons::ToSvg,
{
    Icon {
        name,
        variant: icon_variant::Outline,
        id: "",
        class: "",
    }
    .to_string()
}

/// A rounded window outline with one divider, in Heroicons' outline style.
fn panel(divider: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" fill="none" viewBox="0 0 24 24" stroke-width="1.5" stroke="currentColor"><rect x="3" y="4.5" width="18" height="15" rx="2.25" stroke-linejoin="round"/><path stroke-linecap="round" d="{divider}"/></svg>"#
    )
}

impl IconTone {
    fn name(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Muted => "muted",
            Self::Subtle => "subtle",
            Self::OnAccent => "on-accent",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Self::Primary, Self::Muted, Self::Subtle, Self::OnAccent]
            .into_iter()
            .find(|tone| tone.name() == name)
    }

    fn color(self, theme: Theme) -> Rgba {
        match self {
            Self::Primary => theme.text,
            Self::Muted => theme.text_muted,
            Self::Subtle => theme.text_subtle,
            Self::OnAccent => theme.accent_text,
        }
    }
}

/// Replaces Heroicons' `currentColor` with a concrete colour.
fn tint(svg: String, color: Rgba) -> String {
    svg.replace("currentColor", &hex(color))
}

fn hex(color: Rgba) -> String {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;

    format!(
        "#{:02x}{:02x}{:02x}",
        channel(color.r),
        channel(color.g),
        channel(color.b)
    )
}

/// The embedded welcome window artwork, as a PNG (used by tests and the app
/// bundle).
pub(crate) const APP_ICON: &str = "app-icon.png";

/// The app's assets: the app icon and Heroicons tinted per surface.
pub struct Assets {
    theme: Theme,
}

impl Assets {
    pub fn new(theme: Theme) -> Self {
        Self { theme }
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == APP_ICON {
            return Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/app-icon.png"
            ))));
        }
        let Some(rest) = path.strip_prefix("icons/") else {
            return Ok(None);
        };
        let (rest, theme) = match rest.strip_prefix("dark/") {
            Some(rest) => (rest, Theme::dark()),
            None => (rest, self.theme),
        };
        let Some((tone, file)) = rest.split_once('/') else {
            return Ok(None);
        };
        let Some(name) = file.strip_suffix(".svg") else {
            return Ok(None);
        };
        let (Some(icon), Some(tone)) = (IconKind::from_name(name), IconTone::from_name(tone))
        else {
            return Ok(None);
        };

        let svg = tint(icon.svg(), tone.color(theme));
        Ok(Some(Cow::Owned(svg.into_bytes())))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(path: &str) -> String {
        let bytes = Assets::new(Theme::default())
            .load(path)
            .expect("load should not fail")
            .expect("asset should exist");

        String::from_utf8(bytes.into_owned()).expect("svg should be utf-8")
    }

    #[test]
    fn serves_embedded_welcome_icon() {
        let bytes = Assets::new(Theme::default())
            .load(APP_ICON)
            .expect("asset source should not fail")
            .expect("welcome icon should exist");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn serves_tinted_svg_without_current_color() {
        let svg = load("icons/muted/chevron-right.svg");

        assert!(svg.starts_with("<svg"));
        assert!(!svg.contains("currentColor"));
        assert!(
            svg.contains(&hex(Theme::light().text_muted)),
            "muted icon colour: {svg}"
        );
    }

    #[test]
    fn tones_produce_different_colours() {
        let primary = load("icons/primary/table-cells.svg");
        let muted = load("icons/muted/table-cells.svg");

        assert!(primary.contains(&hex(Theme::light().text)), "{primary}");
        assert!(muted.contains(&hex(Theme::light().text_muted)), "{muted}");
        assert_ne!(primary, muted);
    }

    #[test]
    fn every_icon_is_served() {
        for icon in ALL {
            let svg = load(&icon.path(IconTone::Muted));
            assert!(svg.starts_with("<svg"), "{icon:?}: {svg}");
            assert!(!svg.contains("currentColor"), "{icon:?}");
        }
    }

    #[test]
    fn unknown_paths_are_not_assets() {
        let assets = Assets::new(Theme::default());

        for path in [
            "icons/muted/nope.svg",
            "icons/nowhere/chevron-right.svg",
            "icons/muted/chevron-right.png",
            "logo.svg",
        ] {
            assert!(
                assets.load(path).expect("load should not fail").is_none(),
                "{path} should not resolve"
            );
        }
    }
}
