//! The Process List sheet: the server's client sessions in a grid, with
//! Refresh, Kill (after the confirmation modal) and Dismiss.

use gpui::{
    actions, div, prelude::*, px, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyBinding, SharedString, Task, Window,
};

use super::components::{Button, IconButton};
use super::confirm::Request;
use super::grid::ResultGrid;
use crate::db::{self, Connection, RowSet};
use crate::icons::IconKind;
use crate::theme::Theme;

const CONTEXT: &str = "ProcessList";

actions!(process_list, [Dismiss, Refresh]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
        KeyBinding::new("secondary-r", Refresh, Some(CONTEXT)),
    ]);
}

/// The sheet closed.
pub struct ProcessListClosed;

/// Kill was pressed on this session; the workspace asks first.
pub struct KillAsked(pub Session);

/// A line of the list: whose session it is and what it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub pid: i32,
    pub user: String,
    pub database: String,
    pub query: String,
}

pub struct ProcessList {
    connection: Connection,
    database: String,
    grid: Entity<ResultGrid>,
    focus: FocusHandle,
    /// What the line under the grid says: loading, a count, or an error.
    status: SharedString,
    loading: bool,
    _load: Option<Task<()>>,
}

impl EventEmitter<ProcessListClosed> for ProcessList {}
impl EventEmitter<KillAsked> for ProcessList {}

impl Focusable for ProcessList {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// What the confirmation shows before `session` is ended.
pub fn kill_request(session: &Session, database: &str) -> Request {
    let pid = session.pid;
    let (user, on) = (&session.user, &session.database);
    let whose = if session.query.is_empty() {
        format!("It belongs to {user} on {on}.")
    } else {
        format!("{user} on {on} is running: {}", session.query)
    };
    Request {
        title: format!("Kill session {pid}?"),
        message: format!(
            "Its open transaction is rolled back and its client is disconnected \
             from the server {database} is on. {whose}"
        )
        .to_string(),
        statements: vec![format!("select pg_terminate_backend({pid});")],
        verb: "Kill session".to_string(),
        copy: false,
        blocked: None,
    }
}

impl ProcessList {
    pub fn new(connection: Connection, database: String, cx: &mut Context<Self>) -> Self {
        let grid = cx.new(ResultGrid::new);
        grid.update(cx, |grid, cx| {
            grid.set_empty_text("No other sessions are connected.", cx)
        });
        let mut list = Self {
            connection,
            database,
            grid,
            focus: cx.focus_handle(),
            status: "Loading…".into(),
            loading: false,
            _load: None,
        };
        list.refresh(cx);
        list
    }

    /// Reads the sessions again; the selection goes back to none.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let connection = self.connection.clone();
        self.loading = true;
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = db::run(async move { connection.sessions().await }).await;
            let _ = this.update(cx, |list, cx| list.show(result, cx));
        }));
        cx.notify();
    }

    fn show(&mut self, result: Result<RowSet, db::DbError>, cx: &mut Context<Self>) {
        self.loading = false;
        match result {
            Ok(set) => {
                self.status = match set.rows.len() {
                    1 => "1 other session".into(),
                    count => format!("{count} other sessions").into(),
                };
                self.grid.update(cx, |grid, cx| grid.set_rows(set, cx));
            }
            Err(error) => self.status = error.to_string().into(),
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn show_test_sessions(&mut self, set: RowSet, cx: &mut Context<Self>) {
        self._load = None;
        self.show(Ok(set), cx);
    }

    /// The selected line's session.
    pub fn selected(&self, cx: &App) -> Option<Session> {
        let grid = self.grid.read(cx);
        let (row, _) = grid.selected_cell()?;
        let set = grid.rows()?;
        let values = set.rows.get(row)?;
        let value = |name: &str| {
            set.columns
                .iter()
                .position(|column| column.name == name)
                .and_then(|index| values.get(index).cloned().flatten())
                .unwrap_or_default()
        };
        Some(Session {
            pid: value("pid").parse().ok()?,
            user: value("user"),
            database: value("database"),
            query: value("query"),
        })
    }

    fn ask_kill(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.selected(cx) {
            cx.emit(KillAsked(session));
        }
    }

    /// Ends session `pid`, once confirmed, then lists the sessions again.
    pub fn kill(&mut self, pid: i32, cx: &mut Context<Self>) {
        let connection = self.connection.clone();
        self.loading = true;
        self._load = Some(cx.spawn(async move |this, cx| {
            let ended = db::run(async move { connection.terminate(pid).await }).await;
            let _ = this.update(cx, |list, cx| {
                match ended {
                    Ok(true) => list.refresh(cx),
                    Ok(false) => {
                        list.refresh(cx);
                        list.status = format!("Session {pid} had already ended.").into();
                    }
                    Err(error) => {
                        list.loading = false;
                        list.status = error.to_string().into();
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for ProcessList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let can_kill = self.selected(cx).is_some() && !self.loading;
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| cx.emit(ProcessListClosed)))
            .on_action(cx.listener(|list, _: &Refresh, _, cx| list.refresh(cx)))
            .w(px(900.0))
            .h(px(520.0))
            .flex()
            .flex_col()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(10.0))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(44.0))
                    .px_4()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("Process List"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(format!("the server {} is on", self.database)),
                            ),
                    )
                    .child(
                        IconButton::new("process-dismiss", IconKind::XMark, "Close")
                            .shortcut("Esc")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ProcessListClosed))),
                    ),
            )
            .child(div().flex_1().min_h(px(0.0)).child(self.grid.clone()))
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(48.0))
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(if self.loading {
                                "Loading…".into()
                            } else {
                                self.status.clone()
                            }),
                    )
                    .child(
                        Button::new("process-refresh", "Refresh")
                            .disabled(self.loading)
                            .on_click(cx.listener(|list, _, _, cx| list.refresh(cx))),
                    )
                    .child(
                        Button::new("process-kill", "Kill…")
                            .danger()
                            .disabled(!can_kill)
                            .on_click(cx.listener(|list, _, _, cx| list.ask_kill(cx))),
                    )
                    .child(
                        Button::new("process-done", "Dismiss")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ProcessListClosed))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn kill_needs_a_selected_session_and_asks_for_it(cx: &mut gpui::TestAppContext) {
        let (list, cx) = cx.add_window_view(|_, cx| {
            ProcessList::new(Connection::unconnected(), "billing".into(), cx)
        });
        let column = |name: &str| db::Column {
            name: name.into(),
            type_name: "text".into(),
            sql_type: "text".into(),
            primary_key: false,
        };
        let set = RowSet {
            columns: ["pid", "user", "database", "query"].map(column).to_vec(),
            rows: vec![vec![
                Some("4242".into()),
                Some("ada".into()),
                Some("billing".into()),
                Some("select pg_sleep(30)".into()),
            ]],
            truncated: false,
        };
        let asked = std::rc::Rc::new(std::cell::Cell::new(None));
        let seen = asked.clone();
        cx.update(|window, cx| {
            window.activate_window();
            cx.subscribe(&list, move |_, event: &KillAsked, _| {
                seen.set(Some(event.0.pid))
            })
            .detach();
            list.update(cx, |list, cx| list.show_test_sessions(set, cx));
        });
        cx.run_until_parked();
        // Nothing selected: Kill does nothing.
        cx.update(|_, cx| list.update(cx, |list, cx| list.ask_kill(cx)));
        assert_eq!(asked.get(), None);

        cx.update(|_, cx| {
            let grid = list.read(cx).grid.clone();
            grid.update(cx, |grid, cx| grid.select_and_reveal(0, 3, cx));
        });
        cx.update(|_, cx| {
            let session = list.read(cx).selected(cx).unwrap();
            assert_eq!(session.pid, 4242);
            assert_eq!(session.query, "select pg_sleep(30)");
        });
        cx.update(|_, cx| list.update(cx, |list, cx| list.ask_kill(cx)));
        assert_eq!(asked.get(), Some(4242));
    }

    #[test]
    fn the_kill_confirmation_names_the_session_and_its_statement() {
        let session = Session {
            pid: 4242,
            user: "ada".into(),
            database: "billing".into(),
            query: "select pg_sleep(30)".into(),
        };
        let request = kill_request(&session, "billing");
        assert_eq!(request.title, "Kill session 4242?");
        assert_eq!(request.verb, "Kill session");
        assert_eq!(request.statements, ["select pg_terminate_backend(4242);"]);
        assert!(request.message.contains("rolled back"));
        assert!(request
            .message
            .ends_with("ada on billing is running: select pg_sleep(30)"));
    }
}
