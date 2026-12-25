//! The welcome window and its connection sheet (design.md §3).
//!
//! The welcome root owns the profiles and credentials. A successful connection
//! is handed to a workspace; the welcome window never retains a pool.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    actions, anchored, deferred, div, point, prelude::*, px, rgba, svg, App, Context, ElementId,
    Entity, FocusHandle, Focusable, FontWeight, KeyBinding, MouseButton, Rgba, ScrollHandle,
    SharedString, Subscription, Window,
};

use super::components::{
    matches, Button, Cancelled, FocusNext, FocusPrevious, SearchField, Segment, SegmentedControl,
    Submitted, TextField,
};
use super::confirm::{self, ConfirmEvent, Confirmation, Request};
use crate::app::{focus_workspace, open_workspace};
use crate::db::ssh::SshError;
use crate::db::{self, ConfigError, Connection, ConnectionConfig, DbError, Engine, TlsMode};
use crate::icons::{IconKind, IconTone};
use crate::profiles::{
    ssh_secret_account, Draft, Environment, Heading, Profile, ProfileOptions, Profiles,
    SshSettings, Swatch,
};
use crate::secrets::{self, Secrets};
use crate::theme::{Theme, RADIUS_SM, RADIUS_XL};

/// The disposable test database's settings, the same ones the integration
/// tests fall back to (`tests/postgres.rs`). Pre-filled in debug builds only.
#[cfg(debug_assertions)]
const DEV_DATABASE: &str = "db_connect_test";
#[cfg(debug_assertions)]
const DEV_USER: &str = "db_connect";
#[cfg(debug_assertions)]
const DEV_PASSWORD: &str = "db_connect";

/// How long a connection attempt may take before it is reported as timed out.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

const TLS_MODES: [TlsMode; 4] = [
    TlsMode::Disable,
    TlsMode::Prefer,
    TlsMode::Require,
    TlsMode::VerifyFull,
];

fn tls_label(mode: TlsMode) -> &'static str {
    match mode {
        TlsMode::Disable => "Disable — no encryption",
        TlsMode::Prefer => "Prefer — unverified TLS, allows plaintext",
        TlsMode::Require => "Require — encrypted, server not verified",
        TlsMode::VerifyFull => "Verify full — encrypted, certificate and host verified",
    }
}

/// Where saved passwords go, as the checkbox names it.
const STORE_NAME: &str = if cfg!(target_os = "macos") {
    "Keychain"
} else if cfg!(windows) {
    "Credential Manager"
} else {
    "the system keyring"
};

/// design.md §5: the colour that goes with an environment's word. Development
/// shares local's green; the word tells them apart.
pub fn environment_color(theme: Theme, environment: Environment) -> Rgba {
    match environment {
        Environment::Local | Environment::Development => theme.env_local,
        Environment::Staging => theme.env_staging,
        Environment::Production => theme.env_prod,
    }
}

actions!(
    connections,
    [NewConnection, OpenSelected, MoveUp, MoveDown, DismissSheet]
);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-n", NewConnection, Some("Welcome")),
        KeyBinding::new("enter", OpenSelected, Some("WelcomeProfiles")),
        KeyBinding::new("up", MoveUp, Some("WelcomeProfiles")),
        KeyBinding::new("down", MoveDown, Some("WelcomeProfiles")),
        KeyBinding::new("escape", DismissSheet, Some("ConnectionSheet")),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sheet {
    New,
    Edit(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Test,
    Connect,
    /// The sheet went away; don't act on the eventual result.
    Cancelled,
}

/// A line below the sheet or welcome actions.
#[derive(Clone, PartialEq, Eq)]
enum Notice {
    Info(String),
    Error(String),
}

/// Where the open connection points, for the toolbar's environment bar. The
/// password is left out on purpose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub user: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub engine: Engine,
    pub tls_mode: TlsMode,
    pub environment: Environment,
    /// The saved profile's name, when connected through one.
    pub name: Option<String>,
    /// The colour picked for the profile, if any.
    pub color: Option<Swatch>,
}

impl Target {
    fn new(config: &ConnectionConfig, environment: Environment, name: Option<String>) -> Self {
        Self {
            user: config.user.clone(),
            host: config.host.clone(),
            port: config.port,
            database: config.database.clone(),
            engine: config.extras.engine,
            tls_mode: config.tls_mode,
            environment,
            name,
            color: None,
        }
    }

    /// `user@host:port`.
    pub fn server(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }

    /// The database as a person reads it: a file goes by its file name.
    pub fn database_label(&self) -> String {
        if self.engine.capabilities().server {
            return self.database.clone();
        }
        std::path::Path::new(&self.database)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.database.clone())
    }

    /// Where saved connection `profile` points.
    pub fn of_profile(profile: &Profile) -> Self {
        Self {
            user: profile.user.clone(),
            host: profile.host.clone(),
            port: profile.port,
            database: profile.database.clone(),
            engine: profile.options.engine,
            tls_mode: profile.tls_mode,
            environment: profile.environment,
            name: Some(profile.name.clone()),
            color: profile.options.color,
        }
    }

    /// Whether this is the same database as `other`, as one workspace window
    /// holds it.
    pub fn same_database(&self, other: &Target) -> bool {
        self.server() == other.server() && self.database == other.database
    }

    /// Whether `other`'s window is this one: the same database, under the
    /// same environment and TLS mode.
    pub fn opens_as(&self, other: &Target) -> bool {
        self.same_database(other)
            && self.environment == other.environment
            && self.tls_mode == other.tls_mode
    }
}

/// `profile`'s settings with its saved password, if it keeps one; or why the
/// password couldn't be read.
pub(crate) fn profile_config(
    profile: &Profile,
    secrets: &dyn Secrets,
) -> Result<ConnectionConfig, String> {
    let password = if profile.save_password {
        secrets
            .get(&profile.secret_account())
            .map_err(|error| {
                format!("Couldn't read the saved password from {STORE_NAME}: {error}")
            })?
            .unwrap_or_default()
    } else {
        String::new()
    };
    let mut config = ConnectionConfig {
        host: profile.host.clone(),
        port: profile.port,
        database: profile.database.clone(),
        user: profile.user.clone(),
        tls_mode: profile.tls_mode,
        password,
        extras: Default::default(),
    };
    profile.options.apply(&mut config.extras);
    if let Some(ssh) = &profile.options.ssh {
        config.extras.ssh = Some(ssh.config(saved_ssh_secret(profile, secrets)?, None));
    }
    config.validate().map_err(|error| error.to_string())?;
    Ok(config)
}

/// `profile`'s SSH password or key passphrase, when it keeps passwords.
fn saved_ssh_secret(profile: &Profile, secrets: &dyn Secrets) -> Result<String, String> {
    if !profile.save_password {
        return Ok(String::new());
    }
    secrets
        .get(&ssh_secret_account(profile.id))
        .map(Option::unwrap_or_default)
        .map_err(|error| format!("Couldn't read the saved SSH password from {STORE_NAME}: {error}"))
}

/// A pool not yet handed to the workspace must close on the DB runtime, even
/// if the welcome window has closed or its connect was cancelled.
struct UnclaimedConnection(Option<Connection>);

impl Drop for UnclaimedConnection {
    fn drop(&mut self) {
        if let Some(connection) = self.0.take() {
            db::spawn(async move { connection.close().await });
        }
    }
}

pub struct ConnectionForm {
    search: Entity<SearchField>,
    list_focus: FocusHandle,
    list_scroll: ScrollHandle,
    sheet: Option<Sheet>,
    sheet_focus: FocusHandle,
    sheet_return: Option<FocusHandle>,
    sheet_scroll: ScrollHandle,
    row_focus: [FocusHandle; 9],
    focus_field: Option<FocusHandle>,
    _sheet_listeners: Vec<Subscription>,
    name: Entity<TextField>,
    group: Entity<TextField>,
    /// Over SSH: the toggle, the server and how to sign in to it.
    ssh_on: bool,
    ssh_host: Entity<TextField>,
    ssh_port: Entity<TextField>,
    ssh_user: Entity<TextField>,
    ssh_key: Entity<TextField>,
    ssh_password: Entity<TextField>,
    /// A `postgresql://` or `mysql://` URL that fills the fields; its length before the
    /// last change, to tell a paste from typing.
    url: Entity<TextField>,
    url_length: usize,
    /// SQL run on every new session.
    bootstrap: Entity<TextField>,
    /// TLS files: the server's CA, a client certificate and its key.
    ca_file: Entity<TextField>,
    cert_file: Entity<TextField>,
    key_file: Entity<TextField>,
    /// The fingerprint of an SSH host key the person trusted in this sheet.
    ssh_trust: Option<String>,
    /// An unknown SSH host key to ask about; the modal opens on the next frame.
    trust_pending: Option<TrustAsk>,
    host: Entity<TextField>,
    port: Entity<TextField>,
    database: Entity<TextField>,
    user: Entity<TextField>,
    password: Entity<TextField>,
    /// The engine the sheet is filling in for.
    engine: Engine,
    environment: Environment,
    color: Option<Swatch>,
    tls_mode: TlsMode,
    /// Highlighted option while the TLS menu is open.
    tls_picker: Option<usize>,
    tls_focus: FocusHandle,
    save_password: bool,
    password_unavailable: bool,
    profiles: Profiles,
    secrets: Rc<dyn Secrets>,
    selected: Option<u64>,
    /// The confirmation modal asking to delete profile `id`, and where focus
    /// goes back to if the answer is no.
    asking: Option<DeleteAsk>,
    notice: Option<Notice>,
    pending: Option<Pending>,
    _field_listeners: Vec<Subscription>,
    #[cfg(debug_assertions)]
    dev_fields: [Option<String>; 5],
}

impl ConnectionForm {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::with_stores(Profiles::open_default(), secrets::default_store(), cx)
    }

    pub fn with_stores(
        profiles: Profiles,
        secrets: Rc<dyn Secrets>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| SearchField::new("Search connections", cx));
        let name = cx.new(|cx| TextField::new("database on host", cx));
        let group = cx.new(|cx| TextField::new("none: listed under its environment", cx));
        let bootstrap = cx.new(|cx| TextField::new("SET search_path TO app, public;", cx));
        let url = cx.new(|cx| TextField::new("postgresql://user@host:5432/database", cx));
        let ca_file = cx.new(|cx| TextField::new("system roots", cx));
        let cert_file = cx.new(|cx| TextField::new("none", cx));
        let key_file = cx.new(|cx| TextField::new("none", cx));
        let ssh_host = cx.new(|cx| TextField::new("bastion.example.com", cx));
        let ssh_port = cx.new(|cx| TextField::new("22", cx).with_text("22"));
        let ssh_user = cx.new(|cx| TextField::new("user", cx));
        let ssh_key = cx.new(|cx| TextField::new("~/.ssh/id_ed25519, or empty for a password", cx));
        let ssh_password =
            cx.new(|cx| TextField::new("password or key passphrase (optional)", cx).masked());
        let host = cx.new(|cx| TextField::new("localhost", cx).with_text("localhost"));
        let port = cx.new(|cx| TextField::new("5432", cx).with_text("5432"));
        let database = cx.new(|cx| TextField::new("database", cx));
        let user = cx.new(|cx| TextField::new("user", cx));
        let password = cx.new(|cx| TextField::new("password (optional)", cx).masked());

        let mut field_listeners = vec![
            cx.observe(&search, |form, _, cx| {
                if let Some(id) = form.visible_selection(&form.visible_groups(cx)) {
                    form.reveal_profile(id, cx);
                }
                cx.notify();
            }),
            cx.subscribe(&search, |form, _, _: &Submitted, cx| form.open_selected(cx)),
            // A paste fills the fields at once; typing waits for Enter.
            cx.observe(&url, |form, url, cx| {
                let length = url.read(cx).text().chars().count();
                let pasted = length > form.url_length + 1;
                form.url_length = length;
                if pasted {
                    form.fill_from_url(false, cx);
                }
            }),
            cx.subscribe(&url, |form, _, _: &Submitted, cx| {
                form.fill_from_url(true, cx)
            }),
            cx.subscribe(&url, |form, _, _: &Cancelled, cx| form.dismiss_sheet(cx)),
        ];
        for field in [
            &name,
            &group,
            &host,
            &port,
            &database,
            &user,
            &password,
            &ssh_host,
            &ssh_port,
            &ssh_user,
            &ssh_key,
            &ssh_password,
            &bootstrap,
            &ca_file,
            &cert_file,
            &key_file,
        ] {
            field_listeners.extend([
                cx.subscribe(field, |form, _, _: &Submitted, cx| form.connect(cx)),
                cx.subscribe(field, |form, _, _: &Cancelled, cx| form.dismiss_sheet(cx)),
            ]);
        }

        let selected = profiles.last_used().map(|profile| profile.id);
        let form = Self {
            search,
            list_focus: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            sheet: None,
            sheet_focus: cx.focus_handle(),
            sheet_return: None,
            sheet_scroll: ScrollHandle::new(),
            row_focus: std::array::from_fn(|_| cx.focus_handle()),
            focus_field: None,
            _sheet_listeners: Vec::new(),
            name,
            group,
            ssh_on: false,
            ssh_host,
            ssh_port,
            ssh_user,
            ssh_key,
            ssh_password,
            url,
            url_length: 0,
            bootstrap,
            ca_file,
            cert_file,
            key_file,
            ssh_trust: None,
            trust_pending: None,
            host,
            port,
            database,
            user,
            password,
            environment: Environment::Local,
            engine: Engine::Postgres,
            color: None,
            tls_mode: TlsMode::default(),
            tls_picker: None,
            tls_focus: cx.focus_handle().tab_stop(true),
            save_password: true,
            password_unavailable: false,
            profiles,
            secrets,
            selected,
            asking: None,
            notice: None,
            pending: None,
            _field_listeners: field_listeners,
            #[cfg(debug_assertions)]
            dev_fields: Default::default(),
        };
        if let Some(id) = selected {
            form.reveal_profile(id, cx);
        }
        form
    }

    /// Prefills new drafts in debug builds. Autoconnect also honors overrides
    /// when it starts from the last saved profile.
    #[cfg(debug_assertions)]
    pub(crate) fn prepare_for_development(&mut self, launch: bool, cx: &mut Context<Self>) {
        self.dev_fields = [
            "DB_CONNECT_HOST",
            "DB_CONNECT_PORT",
            "DB_CONNECT_DATABASE",
            "DB_CONNECT_USER",
            "DB_CONNECT_PASSWORD",
        ]
        .map(|variable| std::env::var(variable).ok());

        if !launch || std::env::var_os("DB_CONNECT_AUTOCONNECT").is_none() {
            return;
        }
        if let Some(id) = self
            .selected
            .filter(|_| self.dev_fields.iter().all(Option::is_none))
        {
            self.open_profile(id, cx);
            return;
        }
        let sheet = self.selected.map_or(Sheet::New, Sheet::Edit);
        self.load_draft(sheet, cx);
        if matches!(sheet, Sheet::Edit(_)) {
            self.apply_dev_fields(false, cx);
        }
        match self.config(cx) {
            Ok(config) => self.open_config(config, None, cx),
            Err(error) => self.report(Notice::Error(error.to_string()), cx),
        }
        self.password.update(cx, |field, cx| field.set_text("", cx));
    }

    #[cfg(debug_assertions)]
    fn apply_dev_fields(&self, new: bool, cx: &mut Context<Self>) {
        let fields = [
            &self.host,
            &self.port,
            &self.database,
            &self.user,
            &self.password,
        ];
        let defaults = [
            None,
            None,
            Some(DEV_DATABASE),
            Some(DEV_USER),
            Some(DEV_PASSWORD),
        ];
        for ((field, value), fallback) in fields.into_iter().zip(&self.dev_fields).zip(defaults) {
            if let Some(value) = value.as_deref().or(fallback.filter(|_| new)) {
                field.update(cx, |field, cx| field.set_text(value, cx));
            }
        }
    }

    fn saved_password(&self, profile: &Profile) -> Result<String, Notice> {
        if !profile.save_password {
            return Ok(String::new());
        }
        self.secrets
            .get(&profile.secret_account())
            .map(Option::unwrap_or_default)
            .map_err(|error| {
                Notice::Error(format!(
                    "Couldn't read the saved password from {STORE_NAME}: {error}"
                ))
            })
    }

    fn load_draft(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        let profile = match sheet {
            Sheet::New => None,
            Sheet::Edit(id) => self.profiles.get(id),
        };
        self.notice = None;
        self.tls_picker = None;
        self.password_unavailable = false;
        let group = profile
            .and_then(|profile| profile.options.group.clone())
            .unwrap_or_default();
        let ssh = profile.and_then(|profile| profile.options.ssh.clone());
        let ssh_secret = profile
            .and_then(|profile| saved_ssh_secret(profile, self.secrets.as_ref()).ok())
            .unwrap_or_default();
        self.ssh_on = ssh.is_some();
        self.ssh_trust = None;
        let bootstrap = profile
            .map(|profile| profile.options.bootstrap.clone())
            .unwrap_or_default();
        self.bootstrap
            .update(cx, |field, cx| field.set_text(bootstrap, cx));
        self.url_length = 0;
        self.url.update(cx, |field, cx| field.set_text("", cx));
        let options = profile
            .map(|profile| profile.options.clone())
            .unwrap_or_default();
        self.engine = options.engine;
        show_placeholders(self.engine, &self.name, &self.database, cx);
        for (field, value) in [
            (&self.ca_file, options.ca_file),
            (&self.cert_file, options.cert_file),
            (&self.key_file, options.key_file),
        ] {
            field.update(cx, |field, cx| {
                field.set_text(value.unwrap_or_default(), cx)
            });
        }
        let ssh = ssh.unwrap_or(SshSettings {
            host: String::new(),
            port: 22,
            user: String::new(),
            key_file: None,
        });
        for (field, value) in [
            (&self.ssh_host, ssh.host.clone()),
            (&self.ssh_port, ssh.port.to_string()),
            (&self.ssh_user, ssh.user.clone()),
            (&self.ssh_key, ssh.key_file.clone().unwrap_or_default()),
            (&self.ssh_password, ssh_secret),
        ] {
            field.update(cx, |field, cx| field.set_text(value, cx));
        }
        let (name, host, port, database, user, password) = if let Some(profile) = profile {
            self.environment = profile.environment;
            self.color = profile.options.color;
            self.tls_mode = profile.tls_mode;
            self.save_password = profile.save_password;
            let password = match self.saved_password(profile) {
                Ok(password) => password,
                Err(notice) => {
                    self.notice = Some(notice);
                    self.password_unavailable = true;
                    String::new()
                }
            };
            (
                profile.name.as_str(),
                profile.host.as_str(),
                profile.port,
                profile.database.as_str(),
                profile.user.as_str(),
                password,
            )
        } else {
            self.environment = Environment::Local;
            self.color = None;
            self.tls_mode = TlsMode::default();
            self.save_password = true;
            ("", "localhost", 5432, "", "", String::new())
        };
        for (field, value) in [
            (&self.name, name),
            (&self.group, group.as_str()),
            (&self.host, host),
            (&self.port, &port.to_string()),
            (&self.database, database),
            (&self.user, user),
            (&self.password, &password),
        ] {
            field.update(cx, |field, cx| field.set_text(value, cx));
        }
        #[cfg(debug_assertions)]
        if sheet == Sheet::New {
            self.apply_dev_fields(true, cx);
        }
    }

    fn show_sheet(&mut self, sheet: Sheet, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() || self.sheet.is_some() {
            return;
        }
        self.load_draft(sheet, cx);
        self.sheet = Some(sheet);
        self.sheet_return = window.focused(cx);
        self.sheet_scroll.set_offset(point(px(0.0), px(0.0)));
        window.focus(&self.name.focus_handle(cx));
        cx.notify();
    }

    fn dismiss_sheet(&mut self, cx: &mut Context<Self>) {
        if self.sheet.take().is_none() {
            return;
        }
        if self.pending.is_some() {
            self.pending = Some(Pending::Cancelled);
            self.sheet_return = Some(self.search.focus_handle(cx));
        }
        self.focus_field = None;
        self.tls_picker = None;
        self.notice = None;
        self.password.update(cx, |field, cx| field.set_text("", cx));
        cx.notify();
    }

    fn report(&mut self, notice: Notice, cx: &mut Context<Self>) {
        self.notice = Some(notice);
        cx.notify();
    }

    fn validated_config(&mut self, cx: &mut Context<Self>) -> Option<ConnectionConfig> {
        match self.config(cx) {
            Ok(config) => Some(config),
            Err(error) => {
                let (field, row) = match error {
                    ConfigError::MissingFile => (&self.database, 0),
                    ConfigError::MissingHost => (&self.host, 2),
                    ConfigError::InvalidPort => (&self.port, 2),
                    ConfigError::MissingDatabase => (&self.database, 0),
                    ConfigError::MissingUser => (&self.user, 3),
                    ConfigError::MissingSshHost => (&self.ssh_host, 7),
                    ConfigError::InvalidSshPort => (&self.ssh_port, 7),
                    ConfigError::MissingSshUser => (&self.ssh_user, 7),
                    ConfigError::CertificateWithoutKey => (&self.key_file, 4),
                    ConfigError::CertificateNeedsTls => (&self.ca_file, 4),
                };
                self.sheet_scroll.scroll_to_item(row);
                self.focus_field = Some(field.focus_handle(cx));
                self.report(Notice::Error(error.to_string()), cx);
                None
            }
        }
    }

    /// Reads the fields into settings, validating before any network work.
    fn config(&self, cx: &App) -> Result<ConnectionConfig, ConfigError> {
        let server = self.engine.capabilities().server;
        let mut config = if server {
            config_from_fields(
                self.host.read(cx).text(),
                self.port.read(cx).text(),
                self.database.read(cx).text(),
                self.user.read(cx).text(),
                self.password.read(cx).text(),
                self.tls_mode,
            )?
        } else {
            // A file: only its path matters.
            ConnectionConfig {
                host: String::new(),
                port: 0,
                database: self.database.read(cx).text().trim().to_string(),
                user: String::new(),
                password: String::new(),
                tls_mode: TlsMode::Disable,
                extras: Default::default(),
            }
        };
        self.profile_options(cx).apply(&mut config.extras);
        config.validate()?;
        if !self.engine.capabilities().ssh {
            return Ok(config);
        }
        if let Some(ssh) = self.ssh_settings(cx)? {
            let secret = self.ssh_password.read(cx).text().to_string();
            config.extras.ssh = Some(ssh.config(secret, self.ssh_trust.clone()));
            config.validate()?;
        }
        Ok(config)
    }

    /// Fills the fields from the URL field, then empties it so a password
    /// in it isn't left on show. `report` says what is wrong with a URL that
    /// doesn't read; a paste that isn't a URL is left alone.
    fn fill_from_url(&mut self, report: bool, cx: &mut Context<Self>) {
        let text = self.url.read(cx).text().to_string();
        if text.trim().is_empty() {
            return;
        }
        let parts = match crate::db::url::parse(&text) {
            Ok(parts) => parts,
            Err(error) => {
                if report {
                    self.report(Notice::Error(error), cx);
                }
                return;
            }
        };
        if let Some(engine) = parts.engine.filter(|engine| *engine != self.engine) {
            // The scheme picks the engine; a port the URL gives wins below.
            self.select_engine(engine, cx);
        }
        let fields = [
            (&self.host, parts.host),
            (&self.port, parts.port.map(|port| port.to_string())),
            (&self.user, parts.user),
            (&self.database, parts.database),
            (&self.password, parts.password),
            (&self.ca_file, parts.ca_file),
            (&self.cert_file, parts.cert_file),
            (&self.key_file, parts.key_file),
        ];
        for (field, value) in fields {
            if let Some(value) = value {
                field.update(cx, |field, cx| field.set_text(value, cx));
            }
        }
        if let Some(mode) = parts.tls_mode {
            self.select_tls_mode(mode);
        }
        self.url_length = 0;
        self.url.update(cx, |field, cx| field.set_text("", cx));
        self.report(Notice::Info("Filled in from the URL.".to_string()), cx);
    }

    /// The bootstrap and TLS files as typed; files only count with TLS on.
    fn profile_options(&self, cx: &App) -> ProfileOptions {
        let text = |field: &Entity<TextField>| {
            Some(field.read(cx).text().trim().to_string()).filter(|text| !text.is_empty())
        };
        let tls = self.tls_mode != TlsMode::Disable;
        ProfileOptions {
            engine: self.engine,
            bootstrap: self.bootstrap.read(cx).text().trim().to_string(),
            ca_file: text(&self.ca_file).filter(|_| tls),
            cert_file: text(&self.cert_file).filter(|_| tls),
            key_file: text(&self.key_file).filter(|_| tls),
            ..ProfileOptions::default()
        }
    }

    /// The SSH section as settings, when Over SSH is on. A blank port is 22.
    fn ssh_settings(&self, cx: &App) -> Result<Option<SshSettings>, ConfigError> {
        if !self.ssh_on {
            return Ok(None);
        }
        let port = match self.ssh_port.read(cx).text().trim() {
            "" => 22,
            port => port
                .parse()
                .ok()
                .filter(|port| *port != 0)
                .ok_or(ConfigError::InvalidSshPort)?,
        };
        let key = self.ssh_key.read(cx).text().trim().to_string();
        Ok(Some(SshSettings {
            host: self.ssh_host.read(cx).text().trim().to_string(),
            port,
            user: self.ssh_user.read(cx).text().trim().to_string(),
            key_file: (!key.is_empty()).then_some(key),
        }))
    }

    /// Saves the form as a profile (new or the selected one), and its password
    /// to the credential store when asked to — or removes it from there.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheet.filter(|_| self.pending.is_none()) else {
            return;
        };
        let Some(config) = self.validated_config(cx) else {
            return;
        };
        let draft = Draft {
            name: self.name.read(cx).text().to_string(),
            environment: self.environment,
            host: config.host.clone(),
            port: config.port,
            database: config.database.clone(),
            user: config.user.clone(),
            tls_mode: config.tls_mode,
            save_password: self.save_password && self.engine.capabilities().server,
            options: ProfileOptions {
                color: self.color,
                group: Some(self.group.read(cx).text().trim().to_string())
                    .filter(|group| !group.is_empty()),
                ssh: config
                    .extras
                    .ssh
                    .as_ref()
                    .and(self.ssh_settings(cx).ok().flatten()),
                ..self.profile_options(cx)
            },
        };
        let had_ssh = match sheet {
            Sheet::Edit(id) => self
                .profiles
                .get(id)
                .is_some_and(|profile| profile.options.ssh.is_some()),
            Sheet::New => false,
        };
        let id = match sheet {
            Sheet::Edit(id) if self.profiles.update(id, draft.clone()) => id,
            _ => self.profiles.add(draft),
        };
        self.sheet = Some(Sheet::Edit(id));
        self.selected = Some(id);
        self.reveal_profile(id, cx);

        let account = crate::profiles::secret_account(id);
        self.notice = Some(
            if self.password_unavailable && self.save_password && config.password.is_empty() {
                // A failed read is not evidence the user cleared their password.
                Notice::Info("Saved. The existing password wasn't changed.".to_string())
            } else {
                let keep = self.save_password && !config.password.is_empty();
                let stored = if keep {
                    self.secrets.set(&account, &config.password)
                } else {
                    self.secrets.delete(&account)
                };
                if stored.is_ok() {
                    self.password_unavailable = false;
                }
                match stored {
                    Ok(()) if keep => {
                        Notice::Info(format!("Saved, with the password in {STORE_NAME}."))
                    }
                    Ok(()) if !self.engine.capabilities().server => {
                        Notice::Info("Saved.".to_string())
                    }
                    Ok(()) => Notice::Info("Saved. The password isn't kept.".to_string()),
                    Err(error) => Notice::Error(format!(
                        "Saved, but the password couldn't be stored in {STORE_NAME}: {error}"
                    )),
                }
            },
        );
        // The SSH password follows the database password's choice.
        let ssh_secret = self.ssh_password.read(cx).text().to_string();
        let account = ssh_secret_account(id);
        let stored = if self.save_password && self.ssh_on && !ssh_secret.is_empty() {
            self.secrets.set(&account, &ssh_secret)
        } else if self.ssh_on || had_ssh {
            self.secrets.delete(&account)
        } else {
            Ok(())
        };
        if let Err(error) = stored {
            self.notice = Some(Notice::Error(format!(
                "Saved, but the SSH password couldn't be stored in {STORE_NAME}: {error}"
            )));
        }
        // The name field shows the name the profile got (a blank one is filled).
        if let Some(name) = self.profiles.get(id).map(|profile| profile.name.clone()) {
            self.name.update(cx, |field, cx| field.set_text(name, cx));
        }
        cx.notify();
    }

    /// Asks in the confirmation modal before the profile goes.
    fn ask_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Sheet::Edit(id)) = self.sheet.filter(|_| self.pending.is_none()) else {
            return;
        };
        let Some(profile) = self.profiles.get(id) else {
            return;
        };
        self.open_ask(delete_request(profile), Asked::Delete(id), window, cx);
    }

    /// Asks before an unknown SSH host key is trusted.
    fn ask_trust(&mut self, ask: TrustAsk, window: &mut Window, cx: &mut Context<Self>) {
        let request = trust_request(&ask);
        let what = Asked::Trust {
            fingerprint: ask.fingerprint,
            retry: ask.retry,
        };
        self.open_ask(request, what, window, cx);
    }

    fn open_ask(
        &mut self,
        request: Request,
        what: Asked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modal = cx.new(|cx| Confirmation::new(request, cx));
        let subscription = cx.subscribe_in(
            &modal,
            window,
            |form, _, answer: &ConfirmEvent, window, cx| {
                let Some(ask) = form.asking.take() else {
                    return;
                };
                match (answer, ask.what) {
                    (ConfirmEvent::Confirmed, Asked::Delete(id)) => form.delete(id, cx),
                    (ConfirmEvent::Confirmed, Asked::Trust { fingerprint, retry }) => {
                        form.ssh_trust = Some(fingerprint.clone());
                        match retry {
                            Retry::Test => form.test(cx),
                            Retry::Connect => form.connect(cx),
                            Retry::Profile(Some(id)) => {
                                form.open_profile_trusting(id, Some(fingerprint), cx)
                            }
                            Retry::Profile(None) => {}
                        }
                    }
                    (ConfirmEvent::Cancelled, _) => {
                        if let Some(focus) = ask.focus_return {
                            window.focus(&focus);
                        }
                    }
                }
                cx.notify();
            },
        );
        let focus_return = window.focused(cx);
        window.focus(&modal.focus_handle(cx));
        self.asking = Some(DeleteAsk {
            what,
            modal,
            focus_return,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Deletes profile `id` and its password, once the person has confirmed it.
    fn delete(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.sheet != Some(Sheet::Edit(id)) || self.pending.is_some() {
            return;
        }
        let name = self.profiles.get(id).map(|profile| profile.name.clone());
        self.profiles.remove(id);
        let forgotten = self.secrets.delete(&crate::profiles::secret_account(id));
        if self.selected == Some(id) {
            self.selected = self.profiles.last_used().map(|profile| profile.id);
        }
        self.sheet_return = Some(self.search.focus_handle(cx));
        self.dismiss_sheet(cx);
        self.report(
            match forgotten {
                Ok(()) => Notice::Info(format!("Deleted {}.", name.unwrap_or_default())),
                Err(error) => Notice::Error(format!(
                    "Deleted, but its password is still in {STORE_NAME}: {error}"
                )),
            },
            cx,
        );
    }

    /// Connects and disconnects straight away, to check the settings.
    fn test(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() || self.sheet.is_none() {
            return;
        }
        let Some(config) = self.validated_config(cx) else {
            return;
        };
        let attempted = config.clone();
        self.pending = Some(Pending::Test);
        self.focus_field = Some(self.sheet_focus.clone());
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = db::run(async move {
                let connection = Connection::connect(config, CONNECT_TIMEOUT).await?;
                connection.close().await;
                Ok::<_, DbError>(())
            })
            .await;
            let _ = this.update(cx, |form, cx| {
                if form.pending.take() == Some(Pending::Test) {
                    form.notice = Some(if form.config(cx).as_ref() != Ok(&attempted) {
                        Notice::Info("Settings changed. Run Test again to check them.".to_string())
                    } else {
                        match result {
                            Ok(()) => Notice::Info("The connection works.".to_string()),
                            Err(DbError::Ssh(SshError::UnknownHost {
                                host,
                                port,
                                fingerprint,
                            })) => {
                                form.trust_pending = Some(TrustAsk {
                                    host,
                                    port,
                                    fingerprint,
                                    retry: Retry::Test,
                                });
                                Notice::Info("Check the SSH server's key.".to_string())
                            }
                            Err(error) => {
                                Notice::Error(describe(error, !attempted.password.is_empty()))
                            }
                        }
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheet.filter(|_| self.pending.is_none()) else {
            return;
        };
        let Some(config) = self.validated_config(cx) else {
            return;
        };
        let id = match sheet {
            Sheet::New => None,
            Sheet::Edit(id) => self
                .profiles
                .get(id)
                .filter(|profile| {
                    profile.host == config.host
                        && profile.port == config.port
                        && profile.database == config.database
                        && profile.user == config.user
                        && profile.environment == self.environment
                        && profile.tls_mode == config.tls_mode
                        && profile.options.ssh == self.ssh_settings(cx).ok().flatten()
                        && profile.options.bootstrap == config.extras.bootstrap
                        && {
                            let typed = self.profile_options(cx);
                            (
                                &profile.options.ca_file,
                                &profile.options.cert_file,
                                &profile.options.key_file,
                            ) == (&typed.ca_file, &typed.cert_file, &typed.key_file)
                        }
                        && self
                            .saved_password(profile)
                            .is_ok_and(|password| password == config.password)
                })
                .map(|profile| profile.id),
        };
        self.open_config(config, id, cx);
    }

    fn open_config(&mut self, config: ConnectionConfig, id: Option<u64>, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim();
        let mut target = Target::new(
            &config,
            self.environment,
            (!name.is_empty()).then(|| name.to_string()),
        );
        target.color = self.color;
        if !self.reuse_workspace(&target, id, cx) {
            self.start_connect(config, target, id, cx);
        }
    }

    /// True if an existing workspace fulfilled or blocked the request.
    fn reuse_workspace(
        &mut self,
        target: &Target,
        id: Option<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        match focus_workspace(target, cx) {
            Ok(false) => false,
            Ok(true) => {
                self.opened(id, cx);
                true
            }
            Err(error) => {
                self.report(Notice::Error(error.to_string()), cx);
                true
            }
        }
    }

    fn open_profile(&mut self, id: u64, cx: &mut Context<Self>) {
        self.open_profile_trusting(id, None, cx);
    }

    /// Opens profile `id`, recording `trust` (an SSH host key's fingerprint
    /// the person agreed to) if its server sends that key.
    fn open_profile_trusting(&mut self, id: u64, trust: Option<String>, cx: &mut Context<Self>) {
        if self.pending.is_some() || self.sheet.is_some() {
            return;
        }
        let Some(profile) = self.profiles.get(id) else {
            return;
        };
        let mut config = ConnectionConfig {
            host: profile.host.clone(),
            port: profile.port,
            database: profile.database.clone(),
            user: profile.user.clone(),
            tls_mode: profile.tls_mode,
            password: String::new(),
            extras: Default::default(),
        };
        // What to check depends on the engine: a file has no host.
        config.extras.engine = profile.options.engine;
        if let Err(error) = config.validate() {
            self.report(Notice::Error(error.to_string()), cx);
            return;
        }
        let target = Target::new(&config, profile.environment, Some(profile.name.clone()));
        if self.reuse_workspace(&target, Some(id), cx) {
            return;
        }
        let Some(profile) = self.profiles.get(id) else {
            return;
        };
        match self.saved_password(profile) {
            Ok(password) => config.password = password,
            Err(notice) => {
                self.report(notice, cx);
                return;
            }
        }
        profile.options.apply(&mut config.extras);
        if let Some(ssh) = &profile.options.ssh {
            match saved_ssh_secret(profile, self.secrets.as_ref()) {
                Ok(secret) => config.extras.ssh = Some(ssh.config(secret, trust)),
                Err(error) => {
                    self.report(Notice::Error(error), cx);
                    return;
                }
            }
        }
        self.start_connect(config, target, Some(id), cx);
    }

    fn opened(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        if let Some(id) = id {
            self.profiles.set_last_used(Some(id));
            self.selected = Some(id);
            self.reveal_profile(id, cx);
        }
        self.notice = None;
        self.dismiss_sheet(cx);
        cx.notify();
    }

    fn start_connect(
        &mut self,
        config: ConnectionConfig,
        target: Target,
        id: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let attempted = self.sheet.map(|_| config.clone());
        self.pending = Some(Pending::Connect);
        if self.sheet.is_some() {
            self.focus_field = Some(self.sheet_focus.clone());
        }
        self.notice = None;
        cx.notify();
        let had_password = !config.password.is_empty();
        cx.spawn(async move |this, cx| {
            let result = db::run(async move {
                Connection::connect(config, CONNECT_TIMEOUT)
                    .await
                    .map(|pool| UnclaimedConnection(Some(pool)))
            })
            .await;

            // The guard closes the pool on the DB runtime even if the welcome
            // went away or the sheet was cancelled before the attempt finished.
            let _ = this.update(cx, move |form, cx| {
                if form.pending.take() != Some(Pending::Connect) {
                    cx.notify();
                    return;
                }
                if attempted.as_ref().is_some_and(|config| {
                    form.config(cx).as_ref() != Ok(config)
                        || form.environment != target.environment
                        || form.name.read(cx).text().trim() != target.name.as_deref().unwrap_or("")
                }) {
                    form.report(
                        Notice::Info("Settings changed. Connect again to use them.".to_string()),
                        cx,
                    );
                    return;
                }
                match result {
                    Ok(mut pool) => {
                        if let Some(connection) = pool.0.take() {
                            match open_workspace(target, connection, cx) {
                                Ok(()) => form.opened(id, cx),
                                Err(error) => form.report(
                                    Notice::Error(format!("Couldn't open the workspace: {error}")),
                                    cx,
                                ),
                            }
                        }
                    }
                    Err(DbError::Ssh(SshError::UnknownHost {
                        host,
                        port,
                        fingerprint,
                    })) => {
                        form.trust_pending = Some(TrustAsk {
                            host,
                            port,
                            fingerprint,
                            retry: if attempted.is_some() {
                                Retry::Connect
                            } else {
                                Retry::Profile(id)
                            },
                        });
                        cx.notify();
                    }
                    Err(error) => form.report(Notice::Error(describe(error, had_password)), cx),
                }
            });
        })
        .detach();
    }
}

/// Describes a failure for the status line.
///
/// The server's own message is used as written, with one addition: when the
/// credentials were refused and no password was sent, say so, because the server
/// message ("password authentication failed") otherwise reads as a typo.
pub(crate) fn describe(error: DbError, had_password: bool) -> String {
    match error {
        DbError::Authentication(detail) if !had_password => {
            format!("The server rejected these credentials: {detail} (no password was supplied)")
        }
        other => other.to_string(),
    }
}

/// Builds settings from raw field text.
///
/// Surrounding whitespace is ignored, except in the password, which is used
/// exactly as typed. A port that is not a valid `u16` is reported the same way
/// as any other unusable port.
fn config_from_fields(
    host: &str,
    port: &str,
    database: &str,
    user: &str,
    password: &str,
    tls_mode: TlsMode,
) -> Result<ConnectionConfig, ConfigError> {
    let port = port
        .trim()
        .parse::<u16>()
        .map_err(|_| ConfigError::InvalidPort)?;

    let config = ConnectionConfig {
        host: host.trim().to_string(),
        port,
        database: database.trim().to_string(),
        user: user.trim().to_string(),
        password: password.to_string(),
        tls_mode,
        extras: Default::default(),
    };

    config.validate()?;
    Ok(config)
}

fn field(label: &'static str, input: &Entity<TextField>) -> impl IntoElement {
    let theme = Theme::default();

    div()
        .flex()
        .flex_col()
        .gap_1()
        .flex_1()
        .child(div().text_sm().text_color(theme.text_muted).child(label))
        .child(input.clone())
}

fn matches_search(profile: &Profile, query: &str) -> bool {
    matches(
        query,
        &[
            profile.name.as_str(),
            &profile.host,
            &profile.database,
            &profile.user,
            profile.environment.label(),
            profile.environment.word(),
            profile.group().unwrap_or_default(),
            profile.options.engine.label(),
            profile.options.engine.badge(),
        ],
    )
}

impl ConnectionForm {
    fn visible_groups(&self, cx: &App) -> Vec<(Heading, Vec<&Profile>)> {
        let query = self.search.read(cx).text(cx).trim().to_string();
        self.profiles
            .grouped()
            .into_iter()
            .filter_map(|(heading, mut profiles)| {
                profiles.retain(|profile| matches_search(profile, &query));
                (!profiles.is_empty()).then_some((heading, profiles))
            })
            .collect()
    }

    fn visible_selection(&self, groups: &[(Heading, Vec<&Profile>)]) -> Option<u64> {
        self.selected
            .filter(|id| {
                groups
                    .iter()
                    .any(|(_, profiles)| profiles.iter().any(|profile| profile.id == *id))
            })
            .or_else(|| {
                groups
                    .first()
                    .and_then(|(_, profiles)| profiles.first().map(|profile| profile.id))
            })
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.visible_selection(&self.visible_groups(cx)) {
            self.open_profile(id, cx);
        }
    }

    fn reveal_profile(&self, id: u64, cx: &App) {
        let mut index = 1; // Each group has a heading before its first row.
        for (_, profiles) in self.visible_groups(cx) {
            if let Some(position) = profiles.iter().position(|profile| profile.id == id) {
                self.list_scroll.scroll_to_item(index + position);
                return;
            }
            index += profiles.len() + 1;
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.pending.is_some() || self.sheet.is_some() {
            return;
        }
        let groups = self.visible_groups(cx);
        let ids: Vec<_> = groups
            .iter()
            .flat_map(|(_, profiles)| profiles.iter().map(|profile| profile.id))
            .collect();
        if let Some(index) = self
            .visible_selection(&groups)
            .and_then(|id| ids.iter().position(|item| *item == id))
        {
            let id = ids[index.saturating_add_signed(delta).min(ids.len() - 1)];
            self.selected = Some(id);
            self.reveal_profile(id, cx);
            cx.notify();
        }
    }

    /// design.md §3: grouped by environment, with a word as well as a dot.
    fn profile_list(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut list = div()
            .id("profile-list")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .key_context("WelcomeProfiles")
            .track_focus(&self.list_focus)
            .on_action(cx.listener(|form, _: &MoveUp, _, cx| form.step(-1, cx)))
            .on_action(cx.listener(|form, _: &MoveDown, _, cx| form.step(1, cx)))
            .on_action(cx.listener(|form, _: &OpenSelected, _, cx| form.open_selected(cx)))
            .px(px(8.0))
            .pb(px(8.0))
            .flex()
            .flex_col();

        let groups = self.visible_groups(cx);
        let selected = self.visible_selection(&groups);
        let focused = self.list_focus.is_focused(window);
        if groups.is_empty() {
            list = list.child(
                div()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.sidebar_text)
                            .child(if self.profiles.is_empty() {
                                "No saved connections"
                            } else {
                                "No matching connections"
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.sidebar_text_muted)
                            .child(if self.profiles.is_empty() {
                                "Create a connection and save it to see it here."
                            } else {
                                "Try another search."
                            }),
                    ),
            );
        }

        for (heading, profiles) in groups {
            list = list.child(
                div()
                    .flex_shrink_0()
                    .pt(px(10.0))
                    .pb(px(4.0))
                    .px(px(8.0))
                    .truncate()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.sidebar_text_muted)
                    .child(heading.title()),
            );
            for profile in profiles {
                let id = profile.id;
                let color = environment_color(theme, profile.environment);
                // In a group of the person's own, the environment's word goes
                // on the row, so it's never only a colour.
                let word = matches!(heading, Heading::Group(_)).then(|| profile.environment.word());
                let selected = selected == Some(id);
                let active = selected && focused;
                list = list.child(
                    div()
                        .id(ElementId::Name(format!("profile-{id}").into()))
                        .h(px(44.0))
                        .flex_shrink_0()
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(RADIUS_SM))
                        .cursor_pointer()
                        // coss never fills a list row with the primary colour:
                        // a selected profile is a tint, and the tint deepens
                        // while the list has the keyboard.
                        .when(active, |row| row.bg(theme.selection_muted))
                        .when(selected && !active, |row| row.bg(theme.sidebar_hover))
                        .when(!selected, |row| {
                            row.hover(move |style| style.bg(theme.sidebar_hover))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |form, _, window, cx| {
                                if form.pending.is_none() && form.sheet.is_none() {
                                    form.selected = Some(id);
                                    window.focus(&form.list_focus);
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |form, event: &gpui::ClickEvent, _, cx| {
                            if event.click_count() == 2 {
                                form.open_profile(id, cx);
                            }
                        }))
                        .child(
                            div()
                                .size(px(6.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(profile
                                    .options
                                    .color
                                    .map_or(color, |swatch| gpui::rgb(swatch.rgb()))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.sidebar_text)
                                        .child(profile.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .font_family("Menlo")
                                        .text_size(px(11.0))
                                        .text_color(theme.sidebar_text_muted)
                                        .child(if profile.host.is_empty() {
                                            // A file: where it is.
                                            profile.database.clone()
                                        } else {
                                            format!("{} : {}", profile.host, profile.database)
                                        }),
                                ),
                        )
                        .children(word.map(|word| {
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color)
                                .child(word)
                        }))
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(4.0))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(theme.border)
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.sidebar_text_muted)
                                .child(profile.options.engine.badge()),
                        ),
                );
            }
        }

        div()
            .w(px(272.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            // There is no header: the traffic lights float over this space.
            .child(div().h(px(44.0)).flex_shrink_0())
            .child(
                div()
                    .px_2()
                    .pb_2()
                    .flex_shrink_0()
                    .child(self.search.clone()),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .p_2()
                    .gap_1()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        Button::new("new-profile", "New")
                            .disabled(self.pending.is_some())
                            .on_click(cx.listener(|form, _, window, cx| {
                                form.show_sheet(Sheet::New, window, cx)
                            })),
                    )
                    .child(
                        Button::new("edit-profile", "Edit")
                            .disabled(selected.is_none() || self.pending.is_some())
                            .on_click(cx.listener(move |form, _, window, cx| {
                                if let Some(id) = selected {
                                    form.selected = Some(id);
                                    form.show_sheet(Sheet::Edit(id), window, cx);
                                }
                            })),
                    ),
            )
    }

    /// Local / Development / Staging / Production, each with its colour.
    /// Switches the sheet to `engine`. A port still at the old engine's
    /// default moves to the new one's.
    fn select_engine(&mut self, engine: Engine, cx: &mut Context<Self>) {
        let port = self.port.read(cx).text().trim().to_string();
        let old_default = self.engine.default_port().map(|port| port.to_string());
        if old_default.as_deref() == Some(port.as_str()) || port.is_empty() {
            if let Some(default) = engine.default_port() {
                self.port
                    .update(cx, |field, cx| field.set_text(default.to_string(), cx));
            }
        }
        if engine.capabilities().server != self.engine.capabilities().server {
            // A server's database name isn't a path, and a path isn't a
            // database name: start the field over.
            self.database
                .update(cx, |field, cx| field.set_text(String::new(), cx));
        }
        self.engine = engine;
        show_placeholders(self.engine, &self.name, &self.database, cx);
        self.notice = None;
        cx.notify();
    }

    /// Asks for a SQLite file and puts its path in the Database field.
    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |form, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = form.update(cx, |form, cx| {
                let text = path.display().to_string();
                form.database
                    .update(cx, |field, cx| field.set_text(text, cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn engine_picker(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_sm().text_color(theme.text_muted).child("Engine"))
            .child(
                div()
                    .flex()
                    .p(px(2.0))
                    .gap(px(2.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_muted)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .children(
                        Engine::ALL
                            .into_iter()
                            .filter(|engine| engine.connects())
                            .map(|engine| {
                                let chosen = engine == self.engine;
                                div()
                                    .id(ElementId::Name(
                                        format!("engine-{}", engine.badge()).into(),
                                    ))
                                    .flex_1()
                                    .h(px(26.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.0))
                                    .border_2()
                                    .border_color(rgba(0x00000000))
                                    .tab_index(0)
                                    .focus(move |style| style.border_color(theme.focus_ring))
                                    .text_size(px(12.0))
                                    .when(chosen, |segment| {
                                        segment
                                            .bg(theme.raised)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                    })
                                    .when(!chosen, |segment| {
                                        segment
                                            .text_color(theme.text_muted)
                                            .hover(move |style| style.text_color(theme.text))
                                    })
                                    .on_click(cx.listener(move |form, _, _, cx| {
                                        form.select_engine(engine, cx)
                                    }))
                                    .child(engine.label())
                            }),
                    ),
            )
    }

    fn environment_picker(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.text_muted)
                    .child("Environment"),
            )
            .child(
                SegmentedControl::new().segments(Environment::ALL.into_iter().map(|environment| {
                    Segment::new(
                        ElementId::Name(format!("environment-{}", environment.word()).into()),
                        environment.label(),
                    )
                    .selected(environment == self.environment)
                    .dot(environment_color(theme, environment))
                    .on_click(cx.listener(move |form, _, _, cx| {
                        form.environment = environment;
                        cx.notify();
                    }))
                })),
            )
            .child(self.swatch_picker(theme, cx))
    }

    /// A row of colours, "None" first, for the profile's dot and the toolbar.
    fn swatch_picker(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let options = std::iter::once(None).chain(Swatch::ALL.into_iter().map(Some));
        div()
            .pt_1()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(48.0))
                    .text_sm()
                    .text_color(theme.text_muted)
                    .child("Colour"),
            )
            .children(options.map(|swatch| {
                let chosen = swatch == self.color;
                let id = swatch.map_or("none", Swatch::label).to_lowercase();
                div()
                    .id(ElementId::Name(format!("swatch-{id}").into()))
                    .debug_selector(move || format!("swatch-{id}"))
                    .size(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_2()
                    .border_color(if chosen {
                        theme.focus_ring
                    } else {
                        rgba(0x00000000)
                    })
                    .tab_index(0)
                    .cursor_pointer()
                    .on_click(cx.listener(move |form, _, _, cx| {
                        form.color = swatch;
                        cx.notify();
                    }))
                    .child(match swatch {
                        Some(swatch) => div()
                            .size(px(14.0))
                            .rounded_full()
                            .bg(gpui::rgb(swatch.rgb())),
                        // No colour: an empty ring.
                        None => div()
                            .size(px(14.0))
                            .rounded_full()
                            .border_1()
                            .border_color(theme.border),
                    })
            }))
    }

    fn select_tls_mode(&mut self, mode: TlsMode) {
        if self.tls_mode != mode {
            self.tls_mode = mode;
            self.notice = None;
        }
    }

    fn tls_select(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.tls_picker.is_some();
        let current = TLS_MODES
            .iter()
            .position(|&mode| mode == self.tls_mode)
            .unwrap_or(0);

        let menu = self.tls_picker.map(|highlighted| {
            let list = div()
                .id("tls-mode-list")
                .w(px(340.0))
                .py(px(4.0))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .rounded(px(10.0))
                .occlude()
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|form, _, _, cx| {
                        form.tls_picker = None;
                        cx.notify();
                    }),
                )
                .children(TLS_MODES.into_iter().enumerate().map(|(index, mode)| {
                    div()
                        .id(index)
                        .h(px(24.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .text_size(px(12.0))
                        .text_color(theme.text)
                        .when(index == current, |item| {
                            item.font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(index == highlighted, |item| item.bg(theme.selection_muted))
                        .hover(move |style| style.bg(theme.selection_muted))
                        .on_click(cx.listener(move |form, _, _, cx| {
                            form.select_tls_mode(mode);
                            form.tls_picker = None;
                            cx.notify();
                        }))
                        .child(tls_label(mode))
                }));

            div().absolute().top(px(34.0)).left_0().child(
                deferred(anchored().snap_to_window_with_margin(px(8.0)).child(list))
                    .with_priority(1),
            )
        });

        let trigger = div()
            .id("tls-mode")
            .track_focus(&self.tls_focus)
            .rounded(px(8.0))
            .border_2()
            .border_color(rgba(0x00000000))
            .focus(move |style| style.border_color(theme.focus_ring))
            .on_click(cx.listener(move |form, event: &gpui::ClickEvent, _, cx| {
                if let Some(index) = form.tls_picker.take() {
                    if event.is_keyboard() {
                        form.select_tls_mode(TLS_MODES[index]);
                    }
                } else if !open {
                    // An outside mouse-up may already have closed the menu.
                    form.tls_picker = Some(current);
                }
                cx.notify();
            }))
            .on_key_down(cx.listener(move |form, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                form.tls_picker = match (event.keystroke.key.as_str(), form.tls_picker) {
                    ("up", Some(index)) => Some(index.saturating_sub(1)),
                    ("down", Some(index)) => Some((index + 1).min(TLS_MODES.len() - 1)),
                    ("up" | "down", None) => Some(current),
                    ("escape", Some(_)) => None,
                    _ => return,
                };
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .h(px(28.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if open {
                        theme.accent
                    } else {
                        theme.border_input
                    })
                    .bg(theme.surface)
                    .hover(move |style| style.bg(theme.hover))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .truncate()
                            .child(tls_label(self.tls_mode)),
                    )
                    .child(
                        svg()
                            .path(IconKind::ChevronDown.path(IconTone::Muted))
                            .size(px(12.0))
                            .flex_shrink_0(),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_sm().text_color(theme.text_muted).child("TLS"))
            .child(div().relative().child(trigger).children(menu))
    }

    fn save_password_checkbox(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let label = format!("Save passwords in {STORE_NAME}");
        Self::checkbox("save-password", label, self.save_password, theme).on_click(cx.listener(
            |form, _, _, cx| {
                form.save_password = !form.save_password;
                cx.notify();
            },
        ))
    }

    fn ssh_checkbox(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        Self::checkbox(
            "over-ssh",
            "Connect over SSH".to_string(),
            self.ssh_on,
            theme,
        )
        .on_click(cx.listener(|form, _, _, cx| {
            form.ssh_on = !form.ssh_on;
            form.notice = None;
            cx.notify();
        }))
    }

    fn checkbox(
        id: &'static str,
        label: String,
        checked: bool,
        theme: Theme,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .tab_index(0)
            .rounded(px(4.0))
            .border_2()
            .border_color(rgba(0x00000000))
            .focus(move |style| style.border_color(theme.focus_ring))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(
                div()
                    .size(px(16.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(if checked {
                        theme.accent
                    } else {
                        theme.border_input
                    })
                    .bg(if checked { theme.accent } else { theme.surface })
                    .when(checked, |box_| {
                        box_.child(
                            svg()
                                .path(IconKind::Check.path(IconTone::OnAccent))
                                .size(px(12.0))
                                .text_color(theme.accent_text),
                        )
                    }),
            )
            .child(div().text_sm().text_color(theme.text).child(label))
    }
}

impl ConnectionForm {
    fn status_line(&self, theme: Theme, id: &'static str) -> impl IntoElement {
        let (text, color) = match (self.pending, &self.notice) {
            (Some(Pending::Test), _) => ("Testing…", theme.text_muted),
            (Some(Pending::Connect), _) => ("Connecting…", theme.text_muted),
            (Some(Pending::Cancelled), _) => (
                "Waiting for the cancelled attempt to finish…",
                theme.text_muted,
            ),
            (None, Some(Notice::Info(text))) => (text.as_str(), theme.text_muted),
            (None, Some(Notice::Error(text))) => (text.as_str(), theme.danger),
            (None, None) => ("", theme.text_muted),
        };
        div()
            .id(id)
            .max_h(px(60.0))
            .overflow_y_scroll()
            .text_size(px(12.0))
            .text_color(color)
            .child(text.to_string())
    }

    fn welcome(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let recent = self.profiles.last_used();
        let busy = self.pending.is_some();
        let shortcut = if cfg!(target_os = "macos") {
            "⌘N"
        } else {
            "Ctrl+N"
        };
        div()
            .size_full()
            .flex()
            .key_context("Welcome")
            .on_action(cx.listener(|form, _: &NewConnection, window, cx| {
                form.show_sheet(Sheet::New, window, cx)
            }))
            .child(self.profile_list(theme, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px_6()
                    .py_8()
                    .gap_1()
                    // The app mark: a tile with the database glyph, drawn from
                    // the icon set because this renderer paints one flat colour
                    // per SVG (the bundled PNG doesn't decode).
                    .child(
                        div()
                            .size(px(64.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(16.0))
                            .bg(theme.surface_muted)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                svg()
                                    .path(IconKind::CircleStack.path(IconTone::Primary))
                                    .size(px(28.0))
                                    .text_color(theme.text),
                            ),
                    )
                    .child(
                        div()
                            .mt_4()
                            .text_size(px(22.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("DB Connect"),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme.text_muted)
                            .child("Pick up a saved connection, or start a new one."),
                    )
                    .child(
                        div()
                            .w(px(272.0))
                            .pt_6()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                Button::new("create-connection", "New connection")
                                    .primary()
                                    .hint(shortcut)
                                    .disabled(busy)
                                    .on_click(cx.listener(|form, _, window, cx| {
                                        form.show_sheet(Sheet::New, window, cx)
                                    })),
                            )
                            .child({
                                let open_recent = Button::new("open-recent", "Open recent…")
                                    .disabled(busy || recent.is_none())
                                    .on_click(cx.listener(|form, _, _, cx| {
                                        if let Some(id) =
                                            form.profiles.last_used().map(|profile| profile.id)
                                        {
                                            form.open_profile(id, cx);
                                        }
                                    }));
                                match recent.and_then(|profile| short_name(&profile.name)) {
                                    Some(name) => open_recent.hint(name),
                                    None => open_recent,
                                }
                            })
                            // The two browsers a saved profile can't describe.
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        div().flex_1().child(
                                            Button::new("open-mongodb", "MongoDB…")
                                                .disabled(busy)
                                                .on_click(cx.listener(|_, _, _, cx| {
                                                    super::mongo_browser::open(cx)
                                                })),
                                        ),
                                    )
                                    .child(
                                        div().flex_1().child(
                                            Button::new("open-redis", "Redis…")
                                                .disabled(busy)
                                                .on_click(cx.listener(|_, _, _, cx| {
                                                    super::redis_browser::open(cx)
                                                })),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .h(px(20.0))
                            .pt_3()
                            .text_center()
                            .when(self.sheet.is_none(), |pane| {
                                pane.child(self.status_line(theme, "welcome-status"))
                            }),
                    ),
            )
            // Welcome has no title bar: the top edge drags the window.
            .child(
                div()
                    .id("welcome-drag")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(40.0))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
    }

    fn cycle_sheet_focus(&self, next: bool, window: &mut Window, cx: &mut App) {
        // GPUI's tab order is window-wide. Skip the welcome controls without
        // painting an intermediate focus state beneath the scrim.
        let start = window.focused(cx);
        loop {
            if next {
                window.focus_next();
            } else {
                window.focus_prev();
            }
            if self.sheet_focus.contains_focused(window, cx) || window.focused(cx) == start {
                break;
            }
        }
        cx.stop_propagation();
    }

    fn render_sheet(&self, sheet: Sheet, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = matches!(sheet, Sheet::Edit(_));
        let busy = self.pending.is_some();
        let title = match sheet {
            Sheet::Edit(id) => self
                .profiles
                .get(id)
                .map(|profile| format!("Edit {}", profile.name)),
            Sheet::New => None,
        }
        .unwrap_or_else(|| "New connection".to_string());

        let server = self.engine.capabilities().server;
        let row = |index: usize| {
            div()
                .track_focus(&self.row_focus[index])
                .flex()
                .flex_shrink_0()
        };
        let fields = div()
            .id("connection-fields")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.sheet_scroll)
            .flex()
            .flex_col()
            .px_4()
            .py_2()
            .gap_1()
            .child(
                row(0)
                    .flex_col()
                    .gap_1()
                    .child(self.engine_picker(theme, cx))
                    .when(server, |row| row.child(field("From URL", &self.url)))
                    .when(server, |row| {
                        row.child(
                            div()
                                .flex()
                                .gap_3()
                                .child(field("Name", &self.name))
                                .child(field("Database", &self.database)),
                        )
                    })
                    .when(!server, |row| {
                        row.child(field("Name", &self.name)).child(
                            div()
                                .flex()
                                .items_end()
                                .gap_2()
                                .child(div().flex_1().child(field("Database file", &self.database)))
                                .child(
                                    Button::new("choose-file", "Choose…").on_click(
                                        cx.listener(|form, _, _, cx| form.choose_file(cx)),
                                    ),
                                ),
                        )
                    }),
            )
            .child(
                row(1)
                    .flex_col()
                    .child(self.environment_picker(theme, cx))
                    .child(div().pt_1().child(field("Group", &self.group))),
            )
            .when(server, |fields| {
                fields.child(
                    row(2)
                        .gap_3()
                        .child(field("Host", &self.host))
                        .child(div().w(px(96.0)).child(field("Port", &self.port))),
                )
            })
            .when(server, |fields| {
                fields.child(
                    row(3)
                        .gap_3()
                        .child(field("User", &self.user))
                        .child(field("Password", &self.password)),
                )
            })
            .when(server, |fields| {
                fields.child(
                    row(4)
                        .flex_col()
                        .gap_1()
                        .child(self.tls_select(theme, cx))
                        .when(self.tls_mode != TlsMode::Disable, |row| {
                            row.debug_selector(|| "tls-files".to_string())
                                .child(field("CA certificate", &self.ca_file))
                                .child(
                                    div()
                                        .flex()
                                        .gap_3()
                                        .child(field("Client certificate", &self.cert_file))
                                        .child(field("Client key", &self.key_file)),
                                )
                        }),
                )
            })
            .when(server, |fields| {
                fields.child(row(5).child(self.save_password_checkbox(theme, cx)))
            })
            .when(server, |fields| {
                fields.child(row(6).child(self.ssh_checkbox(theme, cx)))
            })
            .child(
                row(7)
                    .flex_col()
                    .gap_1()
                    .when(!self.ssh_on || !server, |row| {
                        row.h(px(0.0)).overflow_hidden()
                    })
                    .when(self.ssh_on && server, |row| {
                        row.debug_selector(|| "ssh-section".to_string())
                            .child(
                                div()
                                    .flex()
                                    .gap_3()
                                    .child(field("SSH server", &self.ssh_host))
                                    .child(
                                        div().w(px(96.0)).child(field("SSH port", &self.ssh_port)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_3()
                                    .child(field("SSH user", &self.ssh_user))
                                    .child(field("SSH password", &self.ssh_password)),
                            )
                            .child(field("Private key", &self.ssh_key))
                    }),
            )
            .child(
                row(8)
                    .flex_col()
                    .gap_1()
                    .pt_1()
                    .child(field("Run on connect", &self.bootstrap))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("SQL run on every new session, such as SET statements."),
                    ),
            );

        let buttons = div()
            .flex()
            .items_center()
            .gap_1()
            .when(editing, |buttons| {
                buttons.child(
                    Button::new("delete-profile", "Delete")
                        .disabled(busy)
                        .on_click(cx.listener(|form, _, window, cx| form.ask_delete(window, cx))),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("cancel-connection", "Cancel")
                    .on_click(cx.listener(|form, _, _, cx| form.dismiss_sheet(cx))),
            )
            .child(
                Button::new(
                    "save-profile",
                    if editing { "Save changes" } else { "Save" },
                )
                .disabled(busy)
                .on_click(cx.listener(|form, _, _, cx| form.save(cx))),
            )
            .child(
                Button::new("test-connection", "Test")
                    .disabled(busy)
                    .on_click(cx.listener(|form, _, _, cx| form.test(cx))),
            )
            .child(
                Button::new("connection-action", "Connect")
                    .primary()
                    .disabled(busy)
                    .on_click(cx.listener(|form, _, _, cx| form.connect(cx))),
            );

        div()
            .absolute()
            .inset_0()
            .p_4()
            .bg(theme.overlay_scrim)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("connection-sheet")
                    .w(px(540.0))
                    .max_w_full()
                    .h_full()
                    .max_h(px(488.0))
                    .flex()
                    .flex_col()
                    .rounded(px(RADIUS_XL))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border)
                    .track_focus(&self.sheet_focus)
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(theme.border)
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .child(fields)
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .flex_shrink_0()
                            .border_t_1()
                            .border_color(theme.border)
                            .when(busy || self.notice.is_some(), |footer| {
                                footer.child(self.status_line(theme, "sheet-status"))
                            })
                            .child(buttons),
                    ),
            )
    }
}

impl Render for ConnectionForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.asking.is_none() {
            if let Some(ask) = self.trust_pending.take() {
                self.ask_trust(ask, window, cx);
            }
        }
        if self._sheet_listeners.is_empty() {
            self._sheet_listeners = self
                .row_focus
                .iter()
                .enumerate()
                .map(|(index, handle)| {
                    cx.on_focus_in(handle, window, move |form, _, cx| {
                        form.sheet_scroll.scroll_to_item(index);
                        cx.notify();
                    })
                })
                .collect();
            self._sheet_listeners
                .push(cx.on_blur(&self.tls_focus, window, |form, _, cx| {
                    if form.tls_picker.take().is_some() {
                        cx.notify();
                    }
                }));
        }
        if let Some(focus) = self.focus_field.take() {
            window.focus(&focus);
        } else if self.sheet.is_none() {
            if let Some(focus) = self.sheet_return.take() {
                window.focus(&focus);
            } else if window.focused(cx).is_none() {
                let focus = if self.selected.is_some() {
                    self.list_focus.clone()
                } else {
                    self.search.focus_handle(cx)
                };
                window.focus(&focus);
            }
        } else if self.asking.is_none() && !self.sheet_focus.contains_focused(window, cx) {
            window.focus(&self.name.focus_handle(cx));
        }
        let theme = Theme::default();
        div()
            .size_full()
            .relative()
            .bg(theme.canvas)
            .text_color(theme.text)
            .on_action(|_: &FocusNext, window, _| window.focus_next())
            .on_action(|_: &FocusPrevious, window, _| window.focus_prev())
            .child(self.welcome(theme, window, cx))
            .when_some(
                self.sheet.filter(|_| self.asking.is_none()),
                |root, sheet| {
                    root.key_context("ConnectionSheet")
                        .capture_action(cx.listener(|form, _: &FocusNext, window, cx| {
                            form.cycle_sheet_focus(true, window, cx)
                        }))
                        .capture_action(cx.listener(|form, _: &FocusPrevious, window, cx| {
                            form.cycle_sheet_focus(false, window, cx)
                        }))
                        .on_action(cx.listener(|form, _: &DismissSheet, _, cx| {
                            if form.tls_picker.take().is_some() {
                                cx.notify();
                            } else {
                                form.dismiss_sheet(cx);
                            }
                        }))
                        .child(self.render_sheet(sheet, theme, cx))
                },
            )
            // While the modal asks, the sheet stays put under it but its
            // Tab and Esc handling step aside.
            .when_some(
                self.sheet.filter(|_| self.asking.is_some()),
                |root, sheet| root.child(self.render_sheet(sheet, theme, cx)),
            )
            .when_some(self.asking.as_ref(), |root, ask| {
                root.child(confirm::overlay(ask.modal.clone()))
            })
    }
}

/// What the open confirmation modal asks.
enum Asked {
    Delete(u64),
    Trust { fingerprint: String, retry: Retry },
}

/// What to try again once an SSH host key is trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Retry {
    Test,
    Connect,
    Profile(Option<u64>),
}

/// An unknown SSH host key, to ask about.
struct TrustAsk {
    host: String,
    port: u16,
    fingerprint: String,
    retry: Retry,
}

/// What it asks before trusting an SSH server's key for the first time.
fn trust_request(ask: &TrustAsk) -> Request {
    let at = if ask.port == 22 {
        ask.host.clone()
    } else {
        format!("{}:{}", ask.host, ask.port)
    };
    Request {
        title: format!("Trust the SSH server {at}?"),
        message: "This server's key isn't in known_hosts yet. Check that its \
                  fingerprint below is the one your administrator gave you; \
                  trusting it records the key in ~/.ssh/known_hosts, and a \
                  different key will be refused later."
            .to_string(),
        statements: vec![ask.fingerprint.clone()],
        verb: "Trust and connect".to_string(),
        copy: true,
        blocked: None,
    }
}

/// The confirmation modal open over the sheet.
struct DeleteAsk {
    what: Asked,
    modal: Entity<Confirmation>,
    focus_return: Option<FocusHandle>,
    _subscription: Subscription,
}

/// What to ask before `profile` is deleted: its name and environment.
fn delete_request(profile: &Profile) -> Request {
    Request {
        title: format!("Delete \"{}\"?", profile.name),
        message: format!(
            "This {} connection and its saved password are removed from this Mac. \
             The database itself isn't touched.",
            profile.environment.label().to_lowercase()
        ),
        statements: Vec::new(),
        verb: "Delete connection".to_string(),
        ..Default::default()
    }
}

/// A profile name trimmed to fit inside a button's hint.
fn short_name(name: &str) -> Option<SharedString> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut shortened: String = name.chars().take(20).collect();
    if name.chars().count() > 20 {
        shortened.push('…');
    }
    Some(shortened.into())
}

/// Hints that fit `engine`: a file is named after itself.
fn show_placeholders(
    engine: Engine,
    name: &Entity<TextField>,
    database: &Entity<TextField>,
    cx: &mut App,
) {
    let file = !engine.capabilities().server;
    name.update(cx, |field, cx| {
        field.set_placeholder(
            if file {
                "file name"
            } else {
                "database on host"
            },
            cx,
        )
    });
    database.update(cx, |field, cx| {
        field.set_placeholder(
            if file {
                "~/path/to/file.db"
            } else {
                "database"
            },
            cx,
        )
    });
}

#[cfg(test)]
mod tests {
    use super::{config_from_fields, describe, matches_search};
    #[cfg(debug_assertions)]
    use super::{DEV_DATABASE, DEV_PASSWORD, DEV_USER};
    use crate::db::{ConfigError, DbError, TlsMode};
    use crate::profiles::{Environment, Profile};

    #[gpui::test]
    fn keyboard_opens_and_dismisses_the_sheet_while_connecting(cx: &mut gpui::TestAppContext) {
        use super::{bind_keys, ConnectionForm, Pending, Profiles, Sheet};
        use crate::{secrets::MemorySecrets, ui::bind_text_field_keys};
        use std::rc::Rc;

        cx.update(|cx| {
            bind_keys(cx);
            bind_text_field_keys(cx);
        });
        let (form, cx) = cx.add_window_view(|_, cx| {
            ConnectionForm::with_stores(Profiles::default(), Rc::new(MemorySecrets::default()), cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(720.0), gpui::px(460.0)));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-n"
        } else {
            "ctrl-n"
        });
        cx.update(|window, cx| {
            assert_eq!(form.read(cx).sheet, Some(Sheet::New));
            assert!(form.read(cx).sheet_focus.contains_focused(window, cx));
            form.update(cx, |form, cx| {
                form.pending = Some(Pending::Connect);
                form.focus_field = Some(form.sheet_focus.clone());
                cx.notify();
            });
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            let form = form.read(cx);
            assert!(form.sheet.is_none());
            assert_eq!(form.pending, Some(Pending::Cancelled));
            use gpui::Focusable;
            assert!(form.search.focus_handle(cx).is_focused(window));
        });
    }

    #[gpui::test]
    fn editing_a_profile_does_not_delete_an_unavailable_password(cx: &mut gpui::TestAppContext) {
        use super::{ConnectionForm, Draft, Notice, Profiles, Secrets, Sheet};
        use std::{cell::Cell, rc::Rc};

        #[derive(Default)]
        struct UnavailablePassword(Cell<bool>);
        impl Secrets for UnavailablePassword {
            fn get(&self, _: &str) -> Result<Option<String>, String> {
                Err("Keychain locked".into())
            }
            fn set(&self, _: &str, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn delete(&self, _: &str) -> Result<(), String> {
                self.0.set(true);
                Ok(())
            }
        }
        let mut profiles = Profiles::default();
        let id = profiles.add(Draft {
            name: "Before".into(),
            environment: Environment::Local,
            host: "localhost".into(),
            port: 5432,
            database: "app".into(),
            user: "reader".into(),
            tls_mode: TlsMode::Disable,
            save_password: true,
            options: Default::default(),
        });
        let secrets = Rc::new(UnavailablePassword::default());
        let (form, cx) =
            cx.add_window_view(|_, cx| ConnectionForm::with_stores(profiles, secrets.clone(), cx));
        cx.update(|window, cx| {
            form.update(cx, |form, cx| {
                form.show_sheet(Sheet::Edit(id), window, cx);
                assert!(matches!(form.notice, Some(Notice::Error(_))));
                form.name
                    .update(cx, |field, cx| field.set_text("After", cx));
                form.save(cx);
                assert_eq!(form.profiles.get(id).unwrap().name, "After");
                assert!(!secrets.0.get());
                form.save_password = false;
                form.save(cx);
                assert!(
                    secrets.0.get(),
                    "explicitly unchecking Save password removes it"
                );
            })
        });
    }

    #[gpui::test]
    fn the_picked_colour_is_saved_and_carried_to_the_toolbar(cx: &mut gpui::TestAppContext) {
        use super::{ConnectionForm, Profiles, Sheet, Swatch, Target};
        use crate::secrets::MemorySecrets;
        use std::rc::Rc;

        let (form, cx) = cx.add_window_view(|_, cx| {
            ConnectionForm::with_stores(Profiles::default(), Rc::new(MemorySecrets::default()), cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(720.0), gpui::px(560.0)));
        cx.update(|window, cx| form.update(cx, |form, cx| form.show_sheet(Sheet::New, window, cx)));
        cx.run_until_parked();
        // The swatch row is drawn; "None" is chosen for a new connection.
        let purple = cx
            .debug_bounds("swatch-purple")
            .expect("the colour row shows");
        assert!(cx.debug_bounds("swatch-none").is_some());
        cx.simulate_click(purple.center(), gpui::Modifiers::none());
        cx.update(|_, cx| {
            form.update(cx, |form, cx| {
                assert_eq!(form.color, Some(Swatch::Purple));
                for (field, text) in [
                    (&form.database, "app"),
                    (&form.user, "me"),
                    (&form.group, "  Billing "),
                    (&form.bootstrap, " SET search_path TO app; "),
                ] {
                    field.update(cx, |field, cx| field.set_text(text, cx));
                }
                form.save(cx);
                let profile = form.profiles.grouped()[0].1[0].clone();
                assert_eq!(profile.options.color, Some(Swatch::Purple));
                assert_eq!(Target::of_profile(&profile).color, Some(Swatch::Purple));
                assert_eq!(profile.group(), Some("Billing"));
                assert_eq!(profile.options.bootstrap, "SET search_path TO app;");
                let config = super::profile_config(&profile, form.secrets.as_ref()).unwrap();
                assert_eq!(config.extras.bootstrap, "SET search_path TO app;");
            })
        });
    }

    #[gpui::test]
    fn the_ssh_section_validates_saves_and_keeps_its_secret_apart(cx: &mut gpui::TestAppContext) {
        use super::{
            profile_config, trust_request, ConnectionForm, Notice, Profiles, Retry, Sheet,
            SshSettings, TrustAsk,
        };
        use crate::db::ssh::SshAuth;
        use crate::secrets::{MemorySecrets, Secrets};
        use std::rc::Rc;

        let secrets = Rc::new(MemorySecrets::default());
        let (form, cx) = cx.add_window_view(|_, cx| {
            ConnectionForm::with_stores(Profiles::default(), secrets.clone(), cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(720.0), gpui::px(900.0)));
        cx.update(|window, cx| form.update(cx, |form, cx| form.show_sheet(Sheet::New, window, cx)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("ssh-section").is_none());
        assert!(
            cx.debug_bounds("over-ssh").is_some(),
            "the SSH toggle shows"
        );
        // The toggle sits below the sheet's scrolled fold; flip it as its click does.
        cx.update(|_, cx| {
            form.update(cx, |form, cx| {
                form.ssh_on = true;
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("ssh-section").is_some(),
            "the SSH fields show"
        );

        cx.update(|_, cx| {
            form.update(cx, |form, cx| {
                for (field, text) in [(&form.database, "app"), (&form.user, "me")] {
                    field.update(cx, |field, cx| field.set_text(text, cx));
                }
                // No SSH server yet: nothing is saved.
                form.save(cx);
                assert!(matches!(&form.notice, Some(Notice::Error(text)) if text == "Enter the SSH server."));
                assert!(form.profiles.is_empty());

                for (field, text) in [
                    (&form.ssh_host, "bastion"),
                    (&form.ssh_port, ""),
                    (&form.ssh_user, "ada"),
                    (&form.ssh_key, "~/.ssh/id_test"),
                    (&form.ssh_password, "passphrase"),
                    (&form.password, "db-secret"),
                ] {
                    field.update(cx, |field, cx| field.set_text(text, cx));
                }
                form.save(cx);
                let profile = form.profiles.grouped()[0].1[0].clone();
                assert_eq!(
                    profile.options.ssh,
                    Some(SshSettings {
                        host: "bastion".into(),
                        port: 22,
                        user: "ada".into(),
                        key_file: Some("~/.ssh/id_test".into()),
                    })
                );
                // Each secret under its own account.
                assert_eq!(
                    secrets.get(&format!("profile-{}-ssh", profile.id)).unwrap().as_deref(),
                    Some("passphrase")
                );
                assert_eq!(
                    secrets.get(&profile.secret_account()).unwrap().as_deref(),
                    Some("db-secret")
                );
                let config = profile_config(&profile, secrets.as_ref()).unwrap();
                let ssh = config.extras.ssh.unwrap();
                match ssh.auth {
                    SshAuth::Key { path, passphrase } => {
                        assert!(path.ends_with(".ssh/id_test"));
                        assert!(!path.to_string_lossy().starts_with('~'));
                        assert_eq!(passphrase.as_deref(), Some("passphrase"));
                    }
                    SshAuth::Password(_) => panic!("a key file means key sign-in"),
                }
            })
        });

        let request = trust_request(&TrustAsk {
            host: "bastion".into(),
            port: 2222,
            fingerprint: "SHA256:abc".into(),
            retry: Retry::Connect,
        });
        assert_eq!(request.title, "Trust the SSH server bastion:2222?");
        assert_eq!(request.statements, ["SHA256:abc"]);
    }

    #[gpui::test]
    fn tls_files_show_with_tls_and_need_a_key_beside_a_certificate(cx: &mut gpui::TestAppContext) {
        use super::{ConnectionForm, Notice, Profiles, Sheet};
        use crate::secrets::MemorySecrets;
        use std::rc::Rc;

        let (form, cx) = cx.add_window_view(|_, cx| {
            ConnectionForm::with_stores(Profiles::default(), Rc::new(MemorySecrets::default()), cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(720.0), gpui::px(900.0)));
        cx.update(|window, cx| form.update(cx, |form, cx| form.show_sheet(Sheet::New, window, cx)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("tls-files").is_none(), "no TLS, no files");
        cx.update(|_, cx| {
            form.update(cx, |form, cx| {
                form.select_tls_mode(TlsMode::Require);
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("tls-files").is_some());

        cx.update(|_, cx| {
            form.update(cx, |form, cx| {
                for (field, text) in [
                    (&form.database, "app"),
                    (&form.user, "me"),
                    (&form.cert_file, "~/certs/me.pem"),
                ] {
                    field.update(cx, |field, cx| field.set_text(text, cx));
                }
                form.save(cx);
                assert!(
                    matches!(&form.notice, Some(Notice::Error(text)) if text.contains("needs its key"))
                );
                assert!(form.profiles.is_empty());

                form.key_file
                    .update(cx, |field, cx| field.set_text("~/certs/me.key", cx));
                form.save(cx);
                let profile = form.profiles.grouped()[0].1[0].clone();
                assert_eq!(profile.options.cert_file.as_deref(), Some("~/certs/me.pem"));
                let config = form.config(cx).unwrap();
                let cert = config.extras.cert_file.unwrap();
                assert!(cert.ends_with("certs/me.pem") && !cert.starts_with("~"));

                // With TLS off again the files are left out, not refused.
                form.select_tls_mode(TlsMode::Disable);
                let config = form.config(cx).unwrap();
                assert_eq!(config.extras.cert_file, None);
            })
        });
    }

    #[gpui::test]
    fn a_pasted_url_fills_the_sheet_and_its_password_stays_out_of_the_file(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::{ConnectionForm, Notice, Profiles, Sheet};
        use crate::secrets::{MemorySecrets, Secrets};
        use std::rc::Rc;

        let dir = tempfile::tempdir().unwrap();
        let secrets = Rc::new(MemorySecrets::default());
        let (form, cx) = cx.add_window_view(|_, cx| {
            ConnectionForm::with_stores(Profiles::open(dir.path()), secrets.clone(), cx)
        });
        cx.update(|window, cx| form.update(cx, |form, cx| form.show_sheet(Sheet::New, window, cx)));
        cx.run_until_parked();
        let text = |field: &gpui::Entity<super::TextField>, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| field.read(cx).text().to_string())
        };

        // Typing one character at a time waits for Enter.
        let url = cx.update(|_, cx| form.read(cx).url.clone());
        for typed in ["p", "po"] {
            cx.update(|_, cx| url.update(cx, |field, cx| field.set_text(typed, cx)));
        }
        cx.run_until_parked();
        assert_eq!(text(&url, cx), "po");
        cx.update(|_, cx| form.update(cx, |form, cx| form.fill_from_url(true, cx)));
        cx.update(|_, cx| {
            assert!(matches!(&form.read(cx).notice, Some(Notice::Error(text)) if text.contains("postgresql://")))
        });

        // A paste fills everything it names, then the URL field empties.
        cx.update(|_, cx| {
            url.update(cx, |field, cx| field.set_text("", cx));
            url.update(cx, |field, cx| {
                field.set_text(
                    "postgresql://ada:s3cr%40t@db.example.com:6543/billing?sslmode=require",
                    cx,
                )
            });
        });
        cx.run_until_parked();
        let (host, port, user, database, password) = cx.update(|_, cx| {
            let form = form.read(cx);
            (
                form.host.clone(),
                form.port.clone(),
                form.user.clone(),
                form.database.clone(),
                form.password.clone(),
            )
        });
        assert_eq!(text(&host, cx), "db.example.com");
        assert_eq!(text(&port, cx), "6543");
        assert_eq!(text(&user, cx), "ada");
        assert_eq!(text(&database, cx), "billing");
        assert_eq!(text(&password, cx), "s3cr@t");
        assert_eq!(text(&url, cx), "");
        cx.update(|_, cx| {
            let form = form.read(cx);
            assert_eq!(form.tls_mode, TlsMode::Require);
            assert!(matches!(&form.notice, Some(Notice::Info(text)) if text == "Filled in from the URL."));
        });

        // Saved: the password is in the credential store, not in the file.
        cx.update(|_, cx| form.update(cx, |form, cx| form.save(cx)));
        let saved = std::fs::read_to_string(dir.path().join("profiles.json")).unwrap();
        assert!(saved.contains("db.example.com"));
        assert!(!saved.contains("s3cr"), "{saved}");
        let id = cx.update(|_, cx| form.read(cx).profiles.grouped()[0].1[0].id);
        assert_eq!(
            secrets
                .get(&crate::profiles::secret_account(id))
                .unwrap()
                .as_deref(),
            Some("s3cr@t")
        );
    }

    #[test]
    fn search_matches_profile_and_environment_labels() {
        let profile = Profile {
            id: 1,
            name: "Billing".into(),
            environment: Environment::Production,
            host: "db.local".into(),
            port: 5432,
            database: "invoices".into(),
            user: "reader".into(),
            tls_mode: TlsMode::default(),
            save_password: false,
            options: Default::default(),
        };
        assert!(matches_search(&profile, "bill"));
        assert!(matches_search(&profile, "prod"));
        assert!(matches_search(&profile, "invoices"));
        assert!(matches_search(&profile, "db.local"));
        assert!(!matches_search(&profile, "staging"));
    }

    #[test]
    #[cfg(debug_assertions)]
    fn development_defaults_are_a_complete_config() {
        let config = config_from_fields(
            "localhost",
            "5432",
            DEV_DATABASE,
            DEV_USER,
            DEV_PASSWORD,
            TlsMode::default(),
        )
        .expect("the development defaults should validate");
        assert_eq!(config.database, "db_connect_test");
        assert_eq!(config.user, "db_connect");
    }

    #[test]
    fn builds_settings_from_form_text() {
        let config = config_from_fields(
            "db.local",
            "5433",
            "analytics",
            "analyst",
            "hunter2",
            TlsMode::VerifyFull,
        )
        .unwrap();

        assert_eq!(config.host, "db.local");
        assert_eq!(config.port, 5433);
        assert_eq!(config.database, "analytics");
        assert_eq!(config.user, "analyst");
        assert_eq!(config.password, "hunter2");
        assert_eq!(config.tls_mode, TlsMode::VerifyFull);
    }

    #[test]
    fn rejects_a_non_numeric_port() {
        let error = config_from_fields(
            "db.local",
            "abcd",
            "analytics",
            "analyst",
            "",
            TlsMode::Disable,
        )
        .unwrap_err();
        assert_eq!(error, ConfigError::InvalidPort);
    }

    #[test]
    fn rejects_a_port_above_the_u16_range() {
        let error = config_from_fields(
            "db.local",
            "70000",
            "analytics",
            "analyst",
            "",
            TlsMode::Disable,
        )
        .unwrap_err();
        assert_eq!(error, ConfigError::InvalidPort);
    }

    #[test]
    fn rejects_a_blank_port() {
        let error = config_from_fields(
            "db.local",
            "  ",
            "analytics",
            "analyst",
            "",
            TlsMode::Disable,
        )
        .unwrap_err();
        assert_eq!(error, ConfigError::InvalidPort);
    }

    #[test]
    fn ignores_whitespace_around_fields_but_not_passwords() {
        let config = config_from_fields(
            " db.local ",
            " 5432 ",
            " analytics ",
            " analyst ",
            " pass word ",
            TlsMode::Disable,
        )
        .unwrap();

        assert_eq!(config.host, "db.local");
        assert_eq!(config.database, "analytics");
        assert_eq!(config.user, "analyst");
        assert_eq!(config.password, " pass word ");
    }

    #[test]
    fn flags_auth_failures_where_no_password_was_sent() {
        let error = DbError::Authentication("password authentication failed".to_string());

        let without_password = describe(error, false);
        assert!(without_password.contains("(no password was supplied)"));

        let with_password = describe(
            DbError::Authentication("password authentication failed".to_string()),
            true,
        );
        assert!(!with_password.contains("(no password was supplied)"));
    }

    #[test]
    fn leaves_other_errors_untouched() {
        let error = describe(DbError::Timeout(std::time::Duration::from_secs(5)), false);
        assert_eq!(error, "The connection timed out after 5s.");
    }

    #[test]
    fn allows_connecting_without_a_password() {
        let config = config_from_fields(
            "db.local",
            "5432",
            "analytics",
            "analyst",
            "",
            TlsMode::Disable,
        )
        .unwrap();

        assert_eq!(config.password, "");
    }

    #[test]
    fn reports_the_first_blank_field() {
        let error = config_from_fields("", "5432", "analytics", "analyst", "", TlsMode::Disable)
            .unwrap_err();
        assert_eq!(error, ConfigError::MissingHost);

        let error = config_from_fields("db.local", "5432", "", "analyst", "", TlsMode::Disable)
            .unwrap_err();
        assert_eq!(error, ConfigError::MissingDatabase);
    }
}
