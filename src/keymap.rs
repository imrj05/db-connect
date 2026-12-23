//! The commands whose shortcut can be changed in Settings > Keymap, their
//! defaults, and the rules for a new one: it must be a valid keystroke with
//! ⌘, ⌃ or ⌥ (or a function key), and no other command may have it.
//!
//! Custom shortcuts live in `Settings::keymap`, command id → keystroke as
//! GPUI writes it (`cmd-shift-k`). Anything not there uses its default.

use std::collections::BTreeMap;

use gpui::Keystroke;

/// A command the person can rebind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    /// As GPUI parses it; `secondary` is ⌘ on macOS and Ctrl elsewhere.
    pub default: &'static str,
}

const fn command(id: &'static str, label: &'static str, default: &'static str) -> Command {
    Command { id, label, default }
}

pub const COMMANDS: &[Command] = &[
    command("new-query", "New query tab", "secondary-t"),
    command("close-tab", "Close tab", "secondary-w"),
    command("reload", "Reload", "secondary-r"),
    command("palette", "Open the command palette", "secondary-p"),
    command("open-database", "Open a database", "secondary-k"),
    command("open-connection", "Open a connection", "secondary-shift-k"),
    command("export", "Export", "secondary-shift-e"),
    command("filters", "Show filters", "secondary-f"),
    command("jump-to-column", "Jump to a column", "secondary-l"),
    command(
        "toggle-sidebar",
        "Show or hide the sidebar",
        "alt-secondary-s",
    ),
    command(
        "toggle-inspector",
        "Show or hide the inspector",
        "alt-secondary-i",
    ),
    command(
        "run-current",
        "Run the current statement",
        "secondary-enter",
    ),
    command("run-all", "Run all statements", "secondary-shift-enter"),
    command("format-sql", "Format SQL", "secondary-i"),
    command("cancel-run", "Cancel a run", "secondary-."),
    command("save-query", "Save the query", "secondary-s"),
];

/// Shortcuts the app keeps for itself, which no command may take.
const RESERVED: &[(&str, &str)] = &[
    ("secondary-q", "Quit"),
    ("secondary-,", "Settings"),
    ("secondary-c", "Copy"),
    ("secondary-x", "Cut"),
    ("secondary-v", "Paste"),
    ("secondary-z", "Undo"),
    ("secondary-shift-z", "Redo"),
    ("secondary-a", "Select all"),
];

pub fn find(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.id == id)
}

/// The keystroke the command `id` runs with, from the person's settings.
pub fn keystroke_for(cx: &gpui::App, id: &str) -> String {
    let command = find(id).unwrap_or_else(|| panic!("no command {id}"));
    binding(&crate::settings::current(cx).keymap, command)
}

/// `text` as GPUI writes it back (`secondary-t` becomes `cmd-t` on macOS),
/// when it is one keystroke a command can use.
pub fn normalize(text: &str) -> Result<String, String> {
    let keystroke =
        Keystroke::parse(text.trim()).map_err(|_| format!("“{text}” isn't a shortcut."))?;
    let modifiers = keystroke.modifiers;
    let function_key = keystroke.key.len() > 1
        && keystroke.key.starts_with('f')
        && keystroke.key[1..].chars().all(|c| c.is_ascii_digit());
    if !(modifiers.platform || modifiers.control || modifiers.alt || function_key) {
        return Err("Use ⌘, ⌃ or ⌥ with a key, so typing isn't taken.".to_string());
    }
    Ok(keystroke.unparse())
}

/// The keystroke `command` runs with now.
pub fn binding(custom: &BTreeMap<String, String>, command: &Command) -> String {
    custom
        .get(command.id)
        .and_then(|text| normalize(text).ok())
        .unwrap_or_else(|| normalize(command.default).unwrap_or_default())
}

/// What already has `keystroke`, other than the command `for_id`.
pub fn clash(
    custom: &BTreeMap<String, String>,
    for_id: &str,
    keystroke: &str,
) -> Option<&'static str> {
    let wanted = normalize(keystroke).ok()?;
    let command = COMMANDS
        .iter()
        .filter(|command| command.id != for_id)
        .find(|command| binding(custom, command) == wanted)
        .map(|command| command.label);
    command.or_else(|| {
        RESERVED
            .iter()
            .find(|(key, _)| normalize(key).ok().as_deref() == Some(wanted.as_str()))
            .map(|(_, label)| *label)
    })
}

/// Gives the command `id` the shortcut `keystroke`; its own default is
/// stored as no custom shortcut at all.
pub fn set(custom: &mut BTreeMap<String, String>, id: &str, keystroke: &str) {
    let default = find(id).and_then(|command| normalize(command.default).ok());
    if default.as_deref() == Some(keystroke) {
        custom.remove(id);
    } else {
        custom.insert(id.to_string(), keystroke.to_string());
    }
}

/// A keystroke as a Mac menu shows it: `cmd-shift-k` → ⇧⌘K.
pub fn label(keystroke: &str) -> String {
    let Ok(parsed) = Keystroke::parse(keystroke) else {
        return keystroke.to_string();
    };
    let mut text = String::new();
    let modifiers = parsed.modifiers;
    if modifiers.control {
        text.push('⌃');
    }
    if modifiers.alt {
        text.push('⌥');
    }
    if modifiers.shift {
        text.push('⇧');
    }
    if modifiers.platform {
        text.push('⌘');
    }
    let key = match parsed.key.as_str() {
        "enter" => "↵".to_string(),
        "backspace" => "⌫".to_string(),
        "delete" => "⌦".to_string(),
        "escape" => "⎋".to_string(),
        "tab" => "⇥".to_string(),
        "space" => "Space".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        other => other.to_uppercase(),
    };
    text.push_str(&key);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(id, key)| (id.to_string(), key.to_string()))
            .collect()
    }

    #[test]
    fn a_custom_binding_overrides_the_default() {
        let reload = find("reload").unwrap();
        assert_eq!(
            binding(&BTreeMap::new(), reload),
            normalize("secondary-r").unwrap()
        );
        let mine = custom(&[("reload", "alt-secondary-r")]);
        assert_eq!(
            binding(&mine, reload),
            normalize("alt-secondary-r").unwrap()
        );
        // A broken entry falls back to the default.
        let broken = custom(&[("reload", "not a key!")]);
        assert_eq!(binding(&broken, reload), normalize("secondary-r").unwrap());
    }

    #[test]
    fn a_clash_names_what_has_the_shortcut() {
        let none = BTreeMap::new();
        assert_eq!(clash(&none, "reload", "secondary-t"), Some("New query tab"));
        assert_eq!(clash(&none, "reload", "secondary-q"), Some("Quit"));
        assert_eq!(
            clash(&none, "reload", "secondary-r"),
            None,
            "its own shortcut"
        );
        assert_eq!(clash(&none, "reload", "alt-secondary-r"), None);
        // Moving New query off ⌘T frees it.
        let moved = custom(&[("new-query", "alt-secondary-t")]);
        assert_eq!(clash(&moved, "reload", "secondary-t"), None);
        assert_eq!(
            clash(&moved, "reload", "alt-secondary-t"),
            Some("New query tab")
        );
    }

    #[test]
    fn a_shortcut_needs_a_modifier() {
        assert!(normalize("t").is_err());
        assert!(normalize("shift-t").is_err());
        assert!(normalize("f5").is_ok());
        assert!(normalize("ctrl-t").is_ok());
    }

    #[test]
    fn custom_shortcuts_survive_a_restart() {
        use crate::settings::{Settings, SettingsFile};
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        let key = normalize("alt-secondary-r").unwrap();
        set(&mut settings.keymap, "reload", &key);
        SettingsFile::in_dir(dir.path()).save(&settings).unwrap();
        let loaded = SettingsFile::in_dir(dir.path()).load();
        assert_eq!(binding(&loaded.keymap, find("reload").unwrap()), key);
        // Setting the default back leaves nothing custom.
        let mut keymap = loaded.keymap;
        set(&mut keymap, "reload", &normalize("secondary-r").unwrap());
        assert!(keymap.is_empty());
    }

    #[test]
    fn labels_read_like_menus() {
        assert_eq!(label("cmd-shift-k"), "⇧⌘K");
        assert_eq!(label("cmd-enter"), "⌘↵");
        assert_eq!(label("alt-cmd-s"), "⌥⌘S");
    }

    #[test]
    fn every_default_is_valid_and_distinct() {
        let none = BTreeMap::new();
        for command in COMMANDS {
            assert!(normalize(command.default).is_ok(), "{}", command.id);
            assert_eq!(
                clash(&none, command.id, command.default),
                None,
                "{}",
                command.id
            );
        }
    }
}
