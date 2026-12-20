//! The person's settings, kept in `settings.json` in the data folder.
//!
//! Every field has a default, and a file missing a field (an older one) or
//! with one this version doesn't know still loads. A file that doesn't read
//! at all is set aside as `settings.json.bad` rather than overwritten
//! unseen, and the defaults are used.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use gpui::Global;
use serde::{Deserialize, Serialize};

use crate::storage::{data_dir, write_atomically};

const FILE_NAME: &str = "settings.json";

/// Light, dark, or whichever the system uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Light, dark, or following the system.
    pub appearance: Appearance,
    /// Seconds a statement may run before the server stops it.
    pub query_timeout_secs: u64,
    /// Ping idle connections so firewalls and the server don't drop them.
    pub keep_alive: bool,
    /// Every other grid row tinted.
    pub striped_rows: bool,
    /// Row numbers in the grid's gutter.
    pub row_numbers: bool,
    /// Tables whose planner estimate is above this many rows show that
    /// estimate instead of an exact `count(*)`.
    pub count_estimate_above: u64,
    /// SQL keywords turn uppercase as each word ends.
    pub uppercase_keywords: bool,
    /// An opening bracket or quote brings its closer.
    pub close_brackets: bool,
    /// Tab inserts a tab rather than spaces.
    pub indent_with_tabs: bool,
    /// Spaces per indent, and the width a tab is drawn at.
    pub tab_width: u64,
    /// The SQL editor's font, size and line height (points).
    pub editor_font: String,
    pub editor_font_size: u64,
    pub editor_line_height: u64,
    /// The data grid's font and size (points).
    pub grid_font: String,
    pub grid_font_size: u64,
    /// Keep completed SQL runs in the History sidebar and on disk.
    pub record_query_history: bool,
    /// Ask before an UPDATE or DELETE without WHERE runs, on any database.
    pub warn_unbounded_writes: bool,
    /// Custom shortcuts, command id → keystroke (see `keymap.rs`).
    pub keymap: BTreeMap<String, String>,
}

/// The monospaced fonts every Mac has, offered for the editor and the grid.
pub const MONO_FONTS: &[&str] = &["Menlo", "Monaco", "Courier New", "Andale Mono"];

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::Auto,
            query_timeout_secs: 30,
            keep_alive: true,
            striped_rows: false,
            row_numbers: true,
            count_estimate_above: 100_000,
            uppercase_keywords: false,
            close_brackets: true,
            indent_with_tabs: false,
            tab_width: 2,
            editor_font: "Menlo".to_string(),
            editor_font_size: 13,
            editor_line_height: 20,
            grid_font: "Menlo".to_string(),
            grid_font_size: 13,
            record_query_history: true,
            warn_unbounded_writes: true,
            keymap: BTreeMap::new(),
        }
    }
}

impl Global for Settings {}

/// Where the settings are read from and written to.
#[derive(Clone, Debug)]
pub struct SettingsFile {
    path: Option<PathBuf>,
}

impl SettingsFile {
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            path: Some(dir.join(FILE_NAME)),
        }
    }

    /// The app's data folder; nowhere when there is none.
    pub fn default_location() -> Self {
        Self {
            path: data_dir().map(|dir| dir.join(FILE_NAME)),
        }
    }

    pub fn load(&self) -> Settings {
        let Some(path) = &self.path else {
            return Settings::default();
        };
        let Ok(text) = fs::read_to_string(path) else {
            return Settings::default();
        };
        match serde_json::from_str(&text) {
            Ok(settings) => settings,
            Err(_) => {
                // Keep it for the person to look at; the next save would
                // otherwise replace it.
                let mut bad = path.as_os_str().to_owned();
                bad.push(".bad");
                let _ = fs::rename(path, bad);
                Settings::default()
            }
        }
    }

    pub fn save(&self, settings: &Settings) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let text = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
        write_atomically(path, &text)
    }
}

impl Global for SettingsFile {}

/// The settings, or the defaults where none were loaded (tests).
pub fn current(cx: &gpui::App) -> Settings {
    cx.try_global::<Settings>().cloned().unwrap_or_default()
}

/// Changes the settings, saves them and redraws every window. Without a
/// settings file (some tests) the change only lives in memory.
pub fn update_settings(cx: &mut gpui::App, change: impl FnOnce(&mut Settings)) {
    let mut settings = cx.global::<Settings>().clone();
    change(&mut settings);
    if &settings == cx.global::<Settings>() {
        return;
    }
    if let Some(file) = cx.try_global::<SettingsFile>() {
        if let Err(error) = file.save(&settings) {
            eprintln!("Couldn't save the settings: {error}");
        }
    }
    cx.set_global(settings);
    // Switch palettes and rebuild the keymap before the redraw: done later,
    // from the settings observer, the window that changed doesn't redraw
    // until the next input reaches it.
    crate::theme::apply_appearance(cx);
    crate::app::rebind_if_changed(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = SettingsFile::in_dir(dir.path());
        assert_eq!(file.load(), Settings::default());
        let changed = Settings {
            query_timeout_secs: 5,
            keep_alive: false,
            striped_rows: true,
            ..Settings::default()
        };
        file.save(&changed).unwrap();
        assert_eq!(SettingsFile::in_dir(dir.path()).load(), changed);
    }

    #[test]
    fn missing_and_unknown_fields_still_load() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE_NAME),
            r#"{"query_timeout_secs": 9, "from_a_newer_version": true}"#,
        )
        .unwrap();
        let settings = SettingsFile::in_dir(dir.path()).load();
        assert_eq!(settings.query_timeout_secs, 9);
        assert!(settings.record_query_history);
        assert!(settings.keep_alive, "a missing field takes its default");
    }

    #[test]
    fn a_broken_file_is_set_aside_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(SettingsFile::in_dir(dir.path()).load(), Settings::default());
        assert!(!path.exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("settings.json.bad")).unwrap(),
            "{ not json"
        );
    }
}
