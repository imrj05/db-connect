//! The PostgreSQL connection form.
//!
//! Owns the draft settings, the connection itself, and the in-flight connect
//! task. All database work goes through [`crate::db::run`], so the UI thread
//! only ever awaits state updates.

use std::time::Duration;

use gpui::{div, prelude::*, px, App, Context, Entity, Subscription, Task, Window};

use super::components::{Button, Panel, Submitted, TextField};
use crate::db::{self, ConfigError, Connection, ConnectionConfig, DbError};
use crate::theme::Theme;

/// How long a connection attempt may take before it is reported as timed out.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, PartialEq, Eq)]
enum Status {
    Idle,
    Connecting,
    Connected,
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
}

impl Target {
    fn from_config(config: &ConnectionConfig) -> Self {
        Self {
            user: config.user.clone(),
            host: config.host.clone(),
            port: config.port,
            database: config.database.clone(),
        }
    }

    /// `user@host:port`.
    pub fn server(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
}

pub struct ConnectionForm {
    host: Entity<TextField>,
    port: Entity<TextField>,
    database: Entity<TextField>,
    user: Entity<TextField>,
    password: Entity<TextField>,
    status: Status,
    connection: Option<Connection>,
    /// Set together with `connection`.
    target: Option<Target>,
    /// Held so an in-flight connect is cancelled only when the form is dropped.
    _task: Option<Task<()>>,
    /// Enter in any field connects; dropped with the form.
    _submits: Vec<Subscription>,
}

impl ConnectionForm {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let host = cx.new(|cx| TextField::new("localhost", cx).with_text("localhost"));
        let port = cx.new(|cx| TextField::new("5432", cx).with_text("5432"));
        let database = cx.new(|cx| TextField::new("database", cx));
        let user = cx.new(|cx| TextField::new("user", cx));
        let password = cx.new(|cx| TextField::new("password (optional)", cx).masked());

        // Enter in any field acts like the Connect button. `connect` already
        // ignores it while connecting or connected, so no extra guard is needed.
        let _submits = [&host, &port, &database, &user, &password]
            .into_iter()
            .map(|field| cx.subscribe(field, |form, _, _: &Submitted, cx| form.connect(cx)))
            .collect();

        Self {
            host,
            port,
            database,
            user,
            password,
            status: Status::Idle,
            connection: None,
            target: None,
            _task: None,
            _submits,
        }
    }

    /// The open connection, if the form is connected.
    pub fn connection(&self) -> Option<&Connection> {
        self.connection.as_ref()
    }

    /// Where the open connection points, if the form is connected.
    pub fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    /// Fills the form from `DB_CONNECT_*` and connects, so the connected UI can
    /// be reached without typing.
    ///
    /// Debug builds only: release builds do not read these variables at all, so
    /// credentials cannot arrive this way in a shipped binary.
    #[cfg(debug_assertions)]
    pub(crate) fn autoconnect_from_env(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("DB_CONNECT_AUTOCONNECT").is_none() {
            return;
        }

        let value = |name: &str| std::env::var(name).ok();

        if let Some(host) = value("DB_CONNECT_HOST") {
            self.host.update(cx, |field, cx| field.set_text(host, cx));
        }
        if let Some(port) = value("DB_CONNECT_PORT") {
            self.port.update(cx, |field, cx| field.set_text(port, cx));
        }
        if let Some(database) = value("DB_CONNECT_DATABASE") {
            self.database
                .update(cx, |field, cx| field.set_text(database, cx));
        }
        if let Some(user) = value("DB_CONNECT_USER") {
            self.user.update(cx, |field, cx| field.set_text(user, cx));
        }
        if let Some(password) = value("DB_CONNECT_PASSWORD") {
            self.password
                .update(cx, |field, cx| field.set_text(password, cx));
        }

        self.connect(cx);
    }

    /// Reads the fields into settings, validating before any network work.
    fn config(&self, cx: &App) -> Result<ConnectionConfig, ConfigError> {
        config_from_fields(
            self.host.read(cx).text(),
            self.port.read(cx).text(),
            self.database.read(cx).text(),
            self.user.read(cx).text(),
            self.password.read(cx).text(),
        )
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Connecting | Status::Connected) {
            return;
        }

        let config = match self.config(cx) {
            Ok(config) => config,
            Err(error) => {
                self.status = Status::Error(error.to_string());
                cx.notify();
                return;
            }
        };

        let had_password = !config.password.is_empty();
        let target = Target::from_config(&config);

        self.status = Status::Connecting;
        cx.notify();

        self._task = Some(cx.spawn(async move |this, cx| {
            let result = db::run(Connection::connect(config, CONNECT_TIMEOUT)).await;

            let _ = this.update(cx, |form, cx| {
                match result {
                    Ok(connection) => {
                        form.connection = Some(connection);
                        form.target = Some(target);
                        form.status = Status::Connected;
                    }
                    Err(error) => {
                        form.status = Status::Error(describe(error, had_password));
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        self.target = None;

        self.status = Status::Idle;
        cx.notify();

        self._task = Some(cx.spawn(async move |_this, _cx| {
            db::run(async move { connection.close().await }).await;
        }));
    }
}

impl Drop for ConnectionForm {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            // The pool must be closed on the database runtime: dropping it here
            // would try to spawn Tokio tasks from the UI thread.
            db::spawn(async move {
                connection.close().await;
            });
        }
    }
}

/// Describes a failure for the status line.
///
/// The server's own message is used as written, with one addition: when the
/// credentials were refused and no password was sent, say so, because the server
/// message ("password authentication failed") otherwise reads as a typo.
fn describe(error: DbError, had_password: bool) -> String {
    match error {
        DbError::Authentication(detail) if !had_password => {
            format!("PostgreSQL rejected these credentials: {detail} (no password was supplied)")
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

impl Render for ConnectionForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let connecting = matches!(self.status, Status::Connecting);

        let (status_text, status_color) = match &self.status {
            Status::Idle => ("Not connected".to_string(), theme.text_muted),
            Status::Connecting => ("Connecting…".to_string(), theme.text_muted),
            Status::Connected => ("Connected".to_string(), theme.env_local),
            Status::Error(message) => (message.clone(), theme.danger),
        };

        let action = if matches!(self.status, Status::Connected) {
            Button::new("connection-action", "Disconnect")
                .on_click(cx.listener(|form, _, _, cx| form.disconnect(cx)))
        } else {
            Button::new(
                "connection-action",
                if connecting {
                    "Connecting…"
                } else {
                    "Connect"
                },
            )
            .primary()
            .disabled(connecting)
            .on_click(cx.listener(|form, _, _, cx| form.connect(cx)))
        };

        div()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .p_8()
            .child(
                div().w(px(440.0)).child(
                    Panel::new("Connect to PostgreSQL")
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .child(field("Host", &self.host))
                                .child(field("Port", &self.port)),
                        )
                        .child(field("Database", &self.database))
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .child(field("User", &self.user))
                                .child(field("Password", &self.password)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(div().text_sm().text_color(status_color).child(status_text))
                                .child(action),
                        ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{config_from_fields, describe};
    use crate::db::{ConfigError, DbError};

    #[test]
    fn builds_settings_from_form_text() {
        let config =
            config_from_fields("db.local", "5433", "analytics", "analyst", "hunter2").unwrap();

        assert_eq!(config.host, "db.local");
        assert_eq!(config.port, 5433);
        assert_eq!(config.database, "analytics");
        assert_eq!(config.user, "analyst");
        assert_eq!(config.password, "hunter2");
    }

    #[test]
    fn rejects_a_non_numeric_port() {
        let error = config_from_fields("db.local", "abcd", "analytics", "analyst", "").unwrap_err();
        assert_eq!(error, ConfigError::InvalidPort);
    }

    #[test]
    fn rejects_a_port_above_the_u16_range() {
        let error =
            config_from_fields("db.local", "70000", "analytics", "analyst", "").unwrap_err();
        assert_eq!(error, ConfigError::InvalidPort);
    }

    #[test]
    fn rejects_a_blank_port() {
        let error = config_from_fields("db.local", "  ", "analytics", "analyst", "").unwrap_err();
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
        let config = config_from_fields("db.local", "5432", "analytics", "analyst", "").unwrap();

        assert_eq!(config.password, "");
    }

    #[test]
    fn reports_the_first_blank_field() {
        let error = config_from_fields("", "5432", "analytics", "analyst", "").unwrap_err();
        assert_eq!(error, ConfigError::MissingHost);

        let error = config_from_fields("db.local", "5432", "", "analyst", "").unwrap_err();
        assert_eq!(error, ConfigError::MissingDatabase);
    }
}
