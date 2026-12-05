//! Where the app keeps its files, and writing one without risking the old copy.

use std::fs;
use std::path::{Path, PathBuf};

/// The folder the app keeps its data in. `DB_CONNECT_DATA_DIR` overrides it.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("DB_CONNECT_DATA_DIR") {
        return Some(dir.into());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        home.map(|home| home.join("Library/Application Support/DB Connect"))
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("DB Connect"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|home| home.join(".local/share")))
            .map(|dir| dir.join("db-connect"))
    }
}

/// The shared on-disk key for tabs and drafts. Keep unambiguous legacy keys.
pub(crate) fn target_key(server: &str, database: &str) -> String {
    if !server.contains('/') && !database.contains('/') {
        return format!("{server}/{database}");
    }
    // A '/' in either component made the old keys ambiguous. The new form
    // has no slash so it can't read an old entry belonging to another target.
    let escape = |value: &str| value.replace('%', "%25").replace('/', "%2f");
    let server = escape(server);
    format!("{}:{server}{}", server.len(), escape(database))
}

/// Replaces `path`'s contents with `text`: written beside it, then renamed
/// over it, so a crash mid-write leaves the old file whole.
pub fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_keys_keep_regular_entries_and_separate_ambiguous_legacy_pairs() {
        assert_eq!(
            target_key("me@localhost:5432", "app"),
            "me@localhost:5432/app"
        );
        let first = target_key("alice@localhost:5432", "x/bob@localhost:5432/y");
        let second = target_key("alice@localhost:5432/x/bob@localhost:5432", "y");
        assert_ne!(first, second);
        assert!(!first.contains('/'));
        assert!(!second.contains('/'));
    }

    #[test]
    fn writes_replace_the_file_and_create_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/file.json");
        write_atomically(&path, "one").unwrap();
        write_atomically(&path, "two").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        // No temporary file is left behind.
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}
