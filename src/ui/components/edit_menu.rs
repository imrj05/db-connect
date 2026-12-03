//! The text field's right-click menu: which items it has, when each is enabled,
//! and how the keyboard moves through them. Drawing lives in `text_field.rs`.

/// One command in the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// The menu in order; `None` is a separator.
pub const LAYOUT: &[Option<MenuItem>] = &[
    Some(MenuItem::Undo),
    Some(MenuItem::Redo),
    None,
    Some(MenuItem::Cut),
    Some(MenuItem::Copy),
    Some(MenuItem::Paste),
    None,
    Some(MenuItem::SelectAll),
];

/// What the field looks like when the menu opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuContext {
    pub has_text: bool,
    pub has_selection: bool,
    /// A masked field never gives its contents away.
    pub masked: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    /// The clipboard holds text to paste.
    pub can_paste: bool,
}

impl MenuItem {
    pub fn label(self) -> &'static str {
        match self {
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::SelectAll => "Select All",
        }
    }

    /// The shortcut that does the same thing, shown beside the label.
    pub fn shortcut(self) -> &'static str {
        if cfg!(target_os = "macos") {
            match self {
                Self::Undo => "⌘Z",
                Self::Redo => "⇧⌘Z",
                Self::Cut => "⌘X",
                Self::Copy => "⌘C",
                Self::Paste => "⌘V",
                Self::SelectAll => "⌘A",
            }
        } else {
            match self {
                Self::Undo => "Ctrl+Z",
                Self::Redo => "Ctrl+Y",
                Self::Cut => "Ctrl+X",
                Self::Copy => "Ctrl+C",
                Self::Paste => "Ctrl+V",
                Self::SelectAll => "Ctrl+A",
            }
        }
    }

    pub fn is_enabled(self, context: &MenuContext) -> bool {
        match self {
            Self::Undo => context.can_undo,
            Self::Redo => context.can_redo,
            Self::Cut | Self::Copy => context.has_selection && !context.masked,
            Self::Paste => context.can_paste,
            Self::SelectAll => context.has_text,
        }
    }
}

/// The items without separators; a highlighted index points into this.
pub fn items() -> impl Iterator<Item = MenuItem> {
    LAYOUT.iter().flatten().copied()
}

/// The next enabled item after `from` in direction `step` (+1 down, -1 up),
/// wrapping at either end. With nothing highlighted, Down starts at the top
/// and Up at the bottom. `None` when no item is enabled.
pub fn step_highlight(from: Option<usize>, step: isize, context: &MenuContext) -> Option<usize> {
    let items: Vec<MenuItem> = items().collect();
    let count = items.len() as isize;
    let mut index = match from {
        Some(index) => index as isize,
        None if step > 0 => -1,
        None => count,
    };
    for _ in 0..count {
        index = (index + step).rem_euclid(count);
        if items[index as usize].is_enabled(context) {
            return Some(index as usize);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(item: MenuItem) -> usize {
        items().position(|candidate| candidate == item).unwrap()
    }

    #[test]
    fn copy_and_cut_need_a_selection() {
        let mut context = MenuContext {
            has_text: true,
            ..Default::default()
        };
        assert!(!MenuItem::Copy.is_enabled(&context));
        context.has_selection = true;
        assert!(MenuItem::Copy.is_enabled(&context));
        assert!(MenuItem::Cut.is_enabled(&context));
    }

    #[test]
    fn a_masked_field_never_offers_copy_or_cut() {
        let context = MenuContext {
            has_text: true,
            has_selection: true,
            masked: true,
            can_paste: true,
            ..Default::default()
        };
        assert!(!MenuItem::Copy.is_enabled(&context));
        assert!(!MenuItem::Cut.is_enabled(&context));
        assert!(MenuItem::Paste.is_enabled(&context));
        assert!(MenuItem::SelectAll.is_enabled(&context));
    }

    #[test]
    fn keyboard_skips_disabled_items_and_wraps() {
        // Only Paste and Select All are enabled.
        let context = MenuContext {
            has_text: true,
            can_paste: true,
            ..Default::default()
        };
        let down = step_highlight(None, 1, &context);
        assert_eq!(down, Some(position(MenuItem::Paste)));
        let down = step_highlight(down, 1, &context);
        assert_eq!(down, Some(position(MenuItem::SelectAll)));
        let down = step_highlight(down, 1, &context);
        assert_eq!(down, Some(position(MenuItem::Paste)));

        let up = step_highlight(None, -1, &context);
        assert_eq!(up, Some(position(MenuItem::SelectAll)));
    }

    #[test]
    fn nothing_to_highlight_when_everything_is_disabled() {
        assert_eq!(step_highlight(None, 1, &MenuContext::default()), None);
    }
}
