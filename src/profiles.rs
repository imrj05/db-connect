//! Saved connection profiles: where to connect and how to label it, without
//! the password.
//!
//! The password, when the user asks to keep it, goes to the OS credential
//! store under [`Profile::secret_account`] (see `secrets.rs`); this file only
//! records whether one was saved. All profiles live in one `profiles.json` in
//! the app's data folder, rewritten whole (beside the old copy, then renamed
//! over it) on every change.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::db::ssh::{SshAuth, SshConfig};
use crate::db::TlsMode;
use crate::storage::{data_dir, write_atomically};

const FILE_NAME: &str = "profiles.json";

/// design.md §5: where a connection points, carried by the toolbar's
/// environment bar in a word and a colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Environment {
    #[default]
    Local,
    Development,
    Staging,
    Production,
}

impl Environment {
    pub const ALL: [Self; 4] = [
        Self::Local,
        Self::Development,
        Self::Staging,
        Self::Production,
    ];

    /// For the picker.
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Local",
            Self::Development => "Development",
            Self::Staging => "Staging",
            Self::Production => "Production",
        }
    }

    /// For the environment bar and group headings: always shown, so colour is
    /// never the only signal.
    pub fn word(self) -> &'static str {
        match self {
            Self::Local => "LOCAL",
            Self::Development => "DEV",
            Self::Staging => "STAGING",
            Self::Production => "PROD",
        }
    }

    /// How SQL that writes is guarded here (design.md §10). `unlocked` is the
    /// window's production lock, opened from the toolbar; it means nothing
    /// for the other environments.
    pub fn write_guard(self, unlocked: bool) -> WriteGuard {
        match self {
            Self::Local | Self::Development => WriteGuard::Allowed,
            Self::Staging => WriteGuard::Confirm,
            Self::Production if unlocked => WriteGuard::Confirm,
            Self::Production => WriteGuard::Locked,
        }
    }
}

/// What happens to SQL that writes.
///
/// Whether a statement writes is the server's call, not keyword matching:
/// guarded runs go read-only first, and only a statement the server refuses
/// as a write is held back (see [`crate::db::QueryError::writes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteGuard {
    /// Statements run read-write and commit.
    Allowed,
    /// A statement that writes waits for the person to confirm it.
    Confirm,
    /// A statement that writes is refused; the window must be unlocked first.
    Locked,
}

/// A colour picked for a connection, shown beside its name on Welcome and
/// in the toolbar's environment bar. The environment's word stays, so the
/// colour is never the only signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Swatch {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Gray,
}

impl Swatch {
    pub const ALL: [Self; 8] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Purple,
        Self::Gray,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Teal => "Teal",
            Self::Blue => "Blue",
            Self::Purple => "Purple",
            Self::Gray => "Gray",
        }
    }

    /// `0xRRGGBB`.
    pub fn rgb(self) -> u32 {
        match self {
            Self::Red => 0xdc2626,
            Self::Orange => 0xea580c,
            Self::Yellow => 0xca8a04,
            Self::Green => 0x16a34a,
            Self::Teal => 0x0d9488,
            Self::Blue => 0x2563eb,
            Self::Purple => 0x7c3aed,
            Self::Gray => 0x6b7280,
        }
    }
}

/// A profile's settings beyond where it points; each one may be left out of
/// `profiles.json`, so files written before it existed still load.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileOptions {
    /// PostgreSQL unless it says otherwise, so older profiles still read.
    #[serde(default, skip_serializing_if = "is_postgres")]
    pub engine: crate::db::Engine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Swatch>,
    /// A heading of the person's own on Welcome; none lists the profile
    /// under its environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Reach the database through this SSH server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshSettings>,
    /// SQL run on every new session, such as `SET search_path TO app`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bootstrap: String,
    /// TLS files, as written (`~/` allowed): the server's CA, and a client
    /// certificate and key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_file: Option<String>,
}

fn is_postgres(engine: &crate::db::Engine) -> bool {
    *engine == crate::db::Engine::Postgres
}

impl ProfileOptions {
    /// Puts the engine, TLS files and bootstrap into `extras`, `~/` expanded.
    pub fn apply(&self, extras: &mut crate::db::ConnectExtras) {
        extras.engine = self.engine;
        let path = |file: &Option<String>| {
            file.as_deref()
                .map(str::trim)
                .filter(|file| !file.is_empty())
                .map(|file| expand_home(file).into())
        };
        extras.bootstrap = self.bootstrap.clone();
        extras.ca_file = path(&self.ca_file);
        extras.cert_file = path(&self.cert_file);
        extras.key_file = path(&self.key_file);
    }
}

/// The SSH server a profile goes through. Its password, or the key's
/// passphrase, is kept in the credential store like the database password.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshSettings {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// A private key file, as written (`~/` allowed); none signs in with a
    /// password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_file: Option<String>,
}

impl SshSettings {
    /// Settings to connect with; `secret` is the password, or the key's
    /// passphrase (empty for none).
    pub fn config(&self, secret: String, trust: Option<String>) -> SshConfig {
        let auth = match self.key_file.as_deref().map(str::trim) {
            Some(path) if !path.is_empty() => SshAuth::Key {
                path: expand_home(path).into(),
                passphrase: (!secret.is_empty()).then_some(secret),
            },
            _ => SshAuth::Password(secret),
        };
        SshConfig {
            host: self.host.trim().to_string(),
            port: self.port,
            user: self.user.trim().to_string(),
            auth,
            // A test run points this at a file of its own.
            known_hosts: std::env::var_os("DB_CONNECT_KNOWN_HOSTS").map(Into::into),
            trust,
        }
    }
}

/// `~/x` as a path in the home folder.
pub fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => path.to_string(),
    }
}

/// A heading on Welcome: a group the person named, or an environment for
/// the profiles in none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heading {
    Group(String),
    Environment(Environment),
}

impl Heading {
    pub fn title(&self) -> String {
        match self {
            Self::Group(name) => name.clone(),
            Self::Environment(environment) => environment.word().to_string(),
        }
    }
}

/// Everything about a connection except its password.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub environment: Environment,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    #[serde(default)]
    pub tls_mode: TlsMode,
    /// A password is kept in the credential store for this profile.
    #[serde(default)]
    pub save_password: bool,
    #[serde(flatten)]
    pub options: ProfileOptions,
}

impl Profile {
    /// Its group, if it has one that isn't blank.
    pub fn group(&self) -> Option<&str> {
        self.options
            .group
            .as_deref()
            .map(str::trim)
            .filter(|group| !group.is_empty())
    }

    /// The credential store account its password is filed under.
    pub fn secret_account(&self) -> String {
        secret_account(self.id)
    }
}

pub fn secret_account(id: u64) -> String {
    format!("profile-{id}")
}

/// Where profile `id`'s SSH password or key passphrase is filed.
pub fn ssh_secret_account(id: u64) -> String {
    format!("profile-{id}-ssh")
}

/// A name for a profile saved without one: `database on host`, or a file's
/// name when there is no host.
pub fn default_name(database: &str, host: &str) -> String {
    if host.is_empty() {
        return std::path::Path::new(database)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| database.to_string());
    }
    format!("{database} on {host}")
}

/// A profile's fields as the form has them; the id is the store's business.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub environment: Environment,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub tls_mode: TlsMode,
    pub save_password: bool,
    pub options: ProfileOptions,
}

impl Draft {
    fn into_profile(self, id: u64) -> Profile {
        let name = match self.name.trim() {
            "" => default_name(&self.database, &self.host),
            name => name.to_string(),
        };
        Profile {
            id,
            name,
            environment: self.environment,
            host: self.host,
            port: self.port,
            database: self.database,
            user: self.user,
            tls_mode: self.tls_mode,
            save_password: self.save_password,
            options: self.options,
        }
    }
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    profiles: Vec<Profile>,
    /// The profile last connected to, selected when the app opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_used: Option<u64>,
    /// Ids are never reused, so a new profile can't inherit the credential
    /// store entry of a deleted one.
    #[serde(default)]
    next_id: u64,
}

#[derive(Debug, Default)]
pub struct Profiles {
    file: File,
    /// `None` keeps them in memory only (no data folder).
    path: Option<PathBuf>,
}

impl Profiles {
    /// Reads the profiles in `dir`. A missing file is none saved yet.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        let file = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            file,
            path: Some(path),
        }
    }

    pub fn open_default() -> Self {
        data_dir().map_or_else(Self::default, |dir| Self::open(&dir))
    }

    pub fn get(&self, id: u64) -> Option<&Profile> {
        self.file.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn is_empty(&self) -> bool {
        self.file.profiles.is_empty()
    }

    pub fn last_used(&self) -> Option<&Profile> {
        self.file.last_used.and_then(|id| self.get(id))
    }

    /// The person's groups first, A to Z, then design.md §3's environments
    /// (local first, production last) for profiles in no group; by name
    /// within each; empty headings left out. Group names match whatever
    /// their case, and the first spelling saved names the heading.
    pub fn grouped(&self) -> Vec<(Heading, Vec<&Profile>)> {
        let by_name = |profiles: &mut Vec<&Profile>| {
            profiles.sort_by_key(|profile| (profile.name.to_lowercase(), profile.id))
        };
        let mut groups: Vec<(Heading, Vec<&Profile>)> = Vec::new();
        for profile in &self.file.profiles {
            let Some(group) = profile.group() else {
                continue;
            };
            match groups.iter_mut().find(|(heading, _)| {
                matches!(heading, Heading::Group(name) if name.to_lowercase() == group.to_lowercase())
            }) {
                Some((_, profiles)) => profiles.push(profile),
                None => groups.push((Heading::Group(group.to_string()), vec![profile])),
            }
        }
        groups.sort_by_key(|(heading, _)| heading.title().to_lowercase());
        for (_, profiles) in &mut groups {
            by_name(profiles);
        }
        groups.extend(Environment::ALL.into_iter().filter_map(|environment| {
            let mut profiles: Vec<&Profile> = self
                .file
                .profiles
                .iter()
                .filter(|profile| profile.group().is_none() && profile.environment == environment)
                .collect();
            by_name(&mut profiles);
            (!profiles.is_empty()).then_some((Heading::Environment(environment), profiles))
        }));
        groups
    }

    /// Saves a new profile and returns its id.
    pub fn add(&mut self, draft: Draft) -> u64 {
        let id = self
            .file
            .profiles
            .iter()
            .map(|profile| profile.id + 1)
            .max()
            .unwrap_or(1)
            .max(self.file.next_id)
            .max(1);
        self.file.next_id = id + 1;
        self.file.profiles.push(draft.into_profile(id));
        self.save();
        id
    }

    /// Replaces profile `id`'s fields. False when it no longer exists.
    pub fn update(&mut self, id: u64, draft: Draft) -> bool {
        let Some(profile) = self.file.profiles.iter_mut().find(|p| p.id == id) else {
            return false;
        };
        *profile = draft.into_profile(id);
        self.save();
        true
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.file.profiles.len();
        self.file.profiles.retain(|profile| profile.id != id);
        if self.file.last_used == Some(id) {
            self.file.last_used = None;
        }
        let removed = self.file.profiles.len() != before;
        if removed {
            self.save();
        }
        removed
    }

    pub fn set_last_used(&mut self, id: Option<u64>) {
        if self.file.last_used != id {
            self.file.last_used = id;
            self.save();
        }
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Ok(text) = serde_json::to_string_pretty(&self.file) {
            let _ = write_atomically(path, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_after_itself() {
        assert_eq!(default_name("/tmp/shop.db", ""), "shop.db");
        assert_eq!(default_name("app", "db.local"), "app on db.local");
    }

    #[test]
    fn an_old_profile_is_postgres_and_postgres_is_not_written() {
        let old: ProfileOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(old.engine, crate::db::Engine::Postgres);
        assert!(!serde_json::to_string(&old).unwrap().contains("engine"));
        let sqlite = ProfileOptions {
            engine: crate::db::Engine::Sqlite,
            ..Default::default()
        };
        let text = serde_json::to_string(&sqlite).unwrap();
        assert!(text.contains("\"engine\":\"sqlite\""), "{text}");
        let mut extras = crate::db::ConnectExtras::default();
        sqlite.apply(&mut extras);
        assert_eq!(extras.engine, crate::db::Engine::Sqlite);
    }

    #[test]
    fn production_starts_locked_and_staging_asks() {
        use Environment::*;
        assert_eq!(Local.write_guard(false), WriteGuard::Allowed);
        assert_eq!(Development.write_guard(false), WriteGuard::Allowed);
        assert_eq!(Staging.write_guard(false), WriteGuard::Confirm);
        assert_eq!(Staging.write_guard(true), WriteGuard::Confirm);
        assert_eq!(Production.write_guard(false), WriteGuard::Locked);
        // Unlocking production still asks before each write.
        assert_eq!(Production.write_guard(true), WriteGuard::Confirm);
    }

    fn draft(name: &str, environment: Environment) -> Draft {
        Draft {
            name: name.to_string(),
            environment,
            host: "localhost".to_string(),
            port: 5432,
            database: "app".to_string(),
            user: "me".to_string(),
            tls_mode: TlsMode::default(),
            save_password: true,
            options: Default::default(),
        }
    }

    #[test]
    fn profiles_survive_reopening_without_a_password() {
        let dir = tempfile::tempdir().unwrap();
        let mut profiles = Profiles::open(dir.path());
        let id = profiles.add(draft("Billing", Environment::Production));
        profiles.set_last_used(Some(id));

        let reopened = Profiles::open(dir.path());
        let profile = reopened.get(id).unwrap();
        assert_eq!(profile.name, "Billing");
        assert_eq!(profile.environment, Environment::Production);
        assert_eq!(reopened.last_used().map(|p| p.id), Some(id));

        // The file has no field a password could hide in.
        let text = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(!text.contains("password\":\""));
    }

    #[test]
    fn legacy_profile_without_a_tls_mode_disables_tls() {
        let profile: Profile = serde_json::from_str(
            r#"{"id":1,"name":"App","host":"localhost","port":5432,"database":"app","user":"me"}"#,
        )
        .unwrap();
        assert_eq!(profile.tls_mode, TlsMode::Disable);
    }

    #[test]
    fn a_colour_survives_reopening_and_old_files_have_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut profiles = Profiles::open(dir.path());
        let mut coloured = draft("a", Environment::Staging);
        coloured.options.color = Some(Swatch::Teal);
        let id = profiles.add(coloured);
        let plain = profiles.add(draft("b", Environment::Local));

        let reopened = Profiles::open(dir.path());
        assert_eq!(reopened.get(id).unwrap().options.color, Some(Swatch::Teal));
        assert_eq!(reopened.get(plain).unwrap().options.color, None);
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(text.contains(r#""color": "teal""#), "{text}");
        assert_eq!(text.matches("color").count(), 1, "no colour, no key");
        // The colour sits beside the environment; it doesn't change the rules.
        let profile = reopened.get(id).unwrap();
        assert_eq!(profile.environment.write_guard(false), WriteGuard::Confirm);
    }

    #[test]
    fn tls_mode_survives_saving_and_editing_a_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut profiles = Profiles::open(dir.path());
        let mut draft = draft("Billing", Environment::Production);
        draft.tls_mode = TlsMode::Require;
        let id = profiles.add(draft.clone());
        let mut profiles = Profiles::open(dir.path());
        assert_eq!(profiles.get(id).unwrap().tls_mode, TlsMode::Require);

        draft.tls_mode = TlsMode::VerifyFull;
        assert!(profiles.update(id, draft));
        let reopened = Profiles::open(dir.path());
        assert_eq!(reopened.get(id).unwrap().tls_mode, TlsMode::VerifyFull);
    }

    #[test]
    fn grouped_by_environment_then_name() {
        let mut profiles = Profiles::default();
        profiles.add(draft("zeta", Environment::Local));
        profiles.add(draft("Billing", Environment::Production));
        profiles.add(draft("alpha", Environment::Local));
        assert_eq!(
            names(&profiles),
            [
                (
                    Heading::Environment(Environment::Local),
                    vec!["alpha", "zeta"]
                ),
                (
                    Heading::Environment(Environment::Production),
                    vec!["Billing"]
                ),
            ]
        );
    }

    fn names(profiles: &Profiles) -> Vec<(Heading, Vec<&str>)> {
        profiles
            .grouped()
            .into_iter()
            .map(|(heading, list)| (heading, list.iter().map(|p| p.name.as_str()).collect()))
            .collect()
    }

    #[test]
    fn named_groups_come_first_and_ignore_case_and_blanks() {
        let mut profiles = Profiles::default();
        let in_group = |name: &str, environment, group: &str| {
            let mut draft = draft(name, environment);
            draft.options.group = Some(group.to_string());
            draft
        };
        profiles.add(in_group("orders prod", Environment::Production, "Shop"));
        profiles.add(in_group("billing", Environment::Staging, "Accounts"));
        profiles.add(in_group("orders dev", Environment::Development, "shop"));
        profiles.add(in_group("scratch", Environment::Local, "   "));
        profiles.add(draft("local app", Environment::Local));
        assert_eq!(
            names(&profiles),
            [
                (Heading::Group("Accounts".into()), vec!["billing"]),
                (
                    Heading::Group("Shop".into()),
                    vec!["orders dev", "orders prod"]
                ),
                (
                    Heading::Environment(Environment::Local),
                    vec!["local app", "scratch"]
                ),
            ]
        );
        assert_eq!(Heading::Group("Shop".into()).title(), "Shop");
        assert_eq!(
            Heading::Environment(Environment::Production).title(),
            "PROD"
        );
    }

    #[test]
    fn a_blank_name_becomes_database_on_host() {
        let mut profiles = Profiles::default();
        let id = profiles.add(draft("  ", Environment::Local));
        assert_eq!(profiles.get(id).unwrap().name, "app on localhost");
    }

    #[test]
    fn update_and_remove() {
        let mut profiles = Profiles::default();
        let id = profiles.add(draft("a", Environment::Local));
        profiles.set_last_used(Some(id));
        assert!(profiles.update(id, draft("b", Environment::Staging)));
        assert_eq!(profiles.get(id).unwrap().name, "b");
        assert!(profiles.remove(id));
        assert!(profiles.last_used().is_none());
        assert!(!profiles.update(id, draft("c", Environment::Local)));
    }

    #[test]
    fn ids_stay_unique_after_a_removal() {
        let mut profiles = Profiles::default();
        let first = profiles.add(draft("a", Environment::Local));
        let second = profiles.add(draft("b", Environment::Local));
        profiles.remove(first);
        assert_ne!(profiles.add(draft("c", Environment::Local)), second);
        // Not even the newest one's id comes back after it is deleted.
        let newest = profiles.add(draft("d", Environment::Local));
        profiles.remove(newest);
        assert_ne!(profiles.add(draft("e", Environment::Local)), newest);
    }

    #[test]
    fn environments_are_named_in_words() {
        let words: Vec<_> = Environment::ALL.iter().map(|e| e.word()).collect();
        assert_eq!(words, ["LOCAL", "DEV", "STAGING", "PROD"]);
        assert_eq!(secret_account(7), "profile-7");
    }
}
