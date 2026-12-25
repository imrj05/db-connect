use gpui::{
    actions, point, px, size, App, AppContext, Application, Bounds, KeyBinding, Menu, MenuItem,
    Result, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions,
};

use crate::db::{self, Connection};
use crate::icons::Assets;
use crate::settings::SettingsFile;
use crate::storage::target_key;
use crate::theme::Theme;
use crate::ui::{ConnectionForm, Gallery, PendingQuit, Target, Workspace, WorkspaceStores};
use crate::workspace_state::{place_window, Rect, WindowMode, WorkspaceState};

actions!(app, [OpenSettings, Quit]);

/// The menu bar: the app menu with Settings and Quit.
fn set_menus(cx: &mut App) {
    cx.on_action(|_: &OpenSettings, cx| crate::ui::open_settings(cx));
    cx.on_action(|_: &Quit, cx| request_quit(cx));
    cx.set_menus(vec![Menu {
        name: "DB Connect".into(),
        items: vec![
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action("Quit DB Connect", Quit),
        ],
    }]);
}

/// The custom shortcuts the keymap was last built with.
struct BoundKeymap(std::collections::BTreeMap<String, String>);

impl gpui::Global for BoundKeymap {}

/// Every key binding in the app: the defaults, with Settings > Keymap's
/// custom shortcuts in place of theirs.
fn bind_all_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-,", OpenSettings, None),
        KeyBinding::new("secondary-q", Quit, None),
    ]);
    crate::ui::bind_settings_keys(cx);
    crate::ui::bind_text_field_keys(cx);
    crate::ui::bind_workspace_keys(cx);
    crate::ui::bind_grid_keys(cx);
    crate::ui::bind_code_editor_keys(cx);
    crate::ui::mongo_browser::bind_keys(cx);
    crate::ui::redis_browser::bind_keys(cx);
    crate::ui::bind_query_keys(cx);
    crate::ui::bind_query_history_keys(cx);
    crate::ui::bind_saved_list_keys(cx);
    crate::ui::bind_welcome_keys(cx);
    crate::ui::bind_export_sheet_keys(cx);
    crate::ui::bind_process_list_keys(cx);
    crate::ui::bind_confirm_keys(cx);
    crate::ui::bind_create_table_keys(cx);
    let keymap = crate::settings::current(cx).keymap;
    cx.set_global(BoundKeymap(keymap));
}

/// Builds the keymap again when the custom shortcuts changed. GPUI picks
/// the latest binding of a keystroke, so the old one must go, not just be
/// outranked.
pub(crate) fn rebind_if_changed(cx: &mut App) {
    let keymap = crate::settings::current(cx).keymap;
    let bound = cx.try_global::<BoundKeymap>().map(|bound| &bound.0);
    if bound.is_some_and(|bound| *bound != keymap) {
        cx.clear_key_bindings();
        bind_all_keys(cx);
    }
}

/// Hands the settings that live outside views to where they act.
fn apply_settings(cx: &mut App) {
    rebind_if_changed(cx);
    let settings = cx.global::<crate::settings::Settings>();
    db::set_statement_timeout(std::time::Duration::from_secs(settings.query_timeout_secs));
    crate::ui::set_grid_font_size(settings.grid_font_size as u32);
    crate::theme::apply_appearance(cx);
}

/// design.md §3: the window's minimum size.
const MIN_SIZE: (f32, f32) = (960.0, 600.0);

/// The window as it was left, if it still fits a display; otherwise the
/// default 1200×750, centred.
fn window_bounds(state: &WorkspaceState, cx: &App) -> WindowBounds {
    let displays: Vec<Rect> = cx
        .displays()
        .iter()
        .map(|display| {
            let bounds = display.bounds();
            Rect {
                x: f32::from(bounds.origin.x),
                y: f32::from(bounds.origin.y),
                width: f32::from(bounds.size.width),
                height: f32::from(bounds.size.height),
            }
        })
        .collect();
    let placed = state
        .layout()
        .window
        .and_then(|saved| place_window(&saved, &displays, MIN_SIZE).map(|rect| (saved.mode, rect)));
    match placed {
        Some((mode, rect)) => {
            let bounds = Bounds {
                origin: point(px(rect.x), px(rect.y)),
                size: size(px(rect.width), px(rect.height)),
            };
            match mode {
                WindowMode::Maximized => WindowBounds::Maximized(bounds),
                _ => WindowBounds::Windowed(bounds),
            }
        }
        None => WindowBounds::Windowed(Bounds::centered(None, size(px(1200.0), px(750.0)), cx)),
    }
}

/// Focus an existing workspace, but never reuse it under a different TLS
/// policy or environment, or create a second writer for its tabs and drafts.
pub(crate) fn focus_workspace(target: &Target, cx: &mut App) -> Result<bool> {
    focus_workspace_except(target, None, cx)
}

/// [`focus_workspace`], skipping window `except`: a workspace asking from
/// inside its own update can't be read, and isn't the one it looks for.
pub(crate) fn focus_workspace_except(
    target: &Target,
    except: Option<gpui::AnyWindowHandle>,
    cx: &mut App,
) -> Result<bool> {
    let key = target_key(&target.server(), &target.database);
    for handle in workspaces(cx) {
        if Some(gpui::AnyWindowHandle::from(handle)) == except {
            continue;
        }
        let Ok(workspace) = handle.read(cx) else {
            continue;
        };
        let open = workspace.target();
        if target_key(&open.server(), &open.database) != key {
            continue;
        }
        check_workspace_reuse(open, target)?;
        handle.update(cx, |_, window, _| window.activate_window())?;
        return Ok(true);
    }
    Ok(false)
}

fn check_workspace_reuse(open: &Target, requested: &Target) -> Result<()> {
    let same_endpoint = open.user == requested.user
        && open.host == requested.host
        && open.port == requested.port
        && open.database == requested.database;
    if !same_endpoint
        || open.tls_mode != requested.tls_mode
        || open.environment != requested.environment
    {
        return Err(std::io::Error::other(
            "Close the existing workspace for this database before opening it with different settings.",
        ).into());
    }
    Ok(())
}

fn workspaces(cx: &App) -> impl Iterator<Item = WindowHandle<Workspace>> {
    cx.windows()
        .into_iter()
        .filter_map(|window| window.downcast())
}

/// Quits directly when every workspace is clean, or asks in one workspace
/// before discarding edits collected from all of them.
pub(crate) fn request_quit(cx: &mut App) {
    let active = cx
        .active_window()
        .and_then(|window| window.downcast::<Workspace>());
    let mut total = PendingQuit::default();
    let mut first_pending = None;
    for handle in workspaces(cx) {
        let pending = handle
            .update(cx, |workspace, _window, cx| workspace.pending_for_quit(cx))
            .unwrap_or_default();
        if pending.changes > 0 || pending.saving {
            if first_pending.is_none() {
                first_pending = Some(handle);
            }
            total.changes += pending.changes;
            total.tables += pending.tables;
            total.saving |= pending.saving;
        }
    }
    if total.changes == 0 && !total.saving {
        cx.quit();
        return;
    }
    let Some(handle) = active.or(first_pending) else {
        cx.quit();
        return;
    };
    let _ = handle.update(cx, |workspace, window, cx| {
        workspace.ask_quit(total, window, cx);
        window.activate_window();
    });
}

/// Drops edits in every other workspace after the quit prompt is confirmed.
pub(crate) fn finish_quit(cx: &mut App, current: Option<gpui::AnyWindowHandle>) {
    for handle in workspaces(cx) {
        if Some(gpui::AnyWindowHandle::from(handle)) == current {
            continue;
        }
        let _ = handle.update(cx, |workspace, _, cx| workspace.discard_for_quit(cx));
    }
    cx.quit();
}

pub(crate) fn open_workspace(target: Target, connection: Connection, cx: &mut App) -> Result<()> {
    // Recheck after the async connect, before creating a new writer.
    match focus_workspace(&target, cx) {
        Ok(false) => {}
        existing => {
            db::spawn(async move { connection.close().await });
            return existing.map(|_| ());
        }
    }

    let stores = WorkspaceStores::open(cx);
    let bounds = window_bounds(&stores.state.borrow(), cx);
    let title = window_title(&target);
    let result = cx.open_window(workspace_options(bounds, title), |window, cx| {
        crate::theme::follow_system(window);
        cx.new(|cx| Workspace::new(stores, connection.clone(), target, window, cx))
    });
    if result.is_err() {
        db::spawn(async move { connection.close().await });
    }
    result.map(|_| ())
}

/// "Billing staging · analytics — DB Connect": a profile's windows on
/// different databases tell apart in the Window menu.
fn window_title(target: &Target) -> String {
    match target.name.as_deref() {
        Some(name) => format!("{name} · {} — DB Connect", target.database),
        None => format!("{} — DB Connect", target.database),
    }
}

fn workspace_options(bounds: WindowBounds, title: String) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        // On macOS the toolbar replaces the title bar and holds the traffic lights.
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: cfg!(target_os = "macos").then(|| point(px(16.0), px(15.0))),
        }),
        ..Default::default()
    }
}

pub(crate) fn show_welcome(cx: &mut App) -> Result<()> {
    open_welcome(false, cx)
}

fn open_welcome(launch: bool, cx: &mut App) -> Result<()> {
    if let Some(handle) = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<ConnectionForm>())
    {
        return handle.update(cx, |_, window, _| window.activate_window());
    }

    let welcome_size = size(px(780.0), px(500.0));
    let bounds = Bounds::centered(None, welcome_size, cx);
    let handle = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(620.0), px(412.0))),
            titlebar: Some(TitlebarOptions {
                title: Some("DB Connect — Welcome".into()),
                // Welcome has no header: the content starts at the top edge and
                // the traffic lights float over the sidebar, as in a workspace.
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: cfg!(target_os = "macos")
                    .then(|| point(px(16.0), px(15.0))),
            }),
            ..Default::default()
        },
        |window, cx| {
            crate::theme::follow_system(window);
            cx.new(ConnectionForm::new)
        },
    )?;
    #[cfg(debug_assertions)]
    handle.update(cx, |form, _, cx| form.prepare_for_development(launch, cx))?;
    #[cfg(not(debug_assertions))]
    let _ = (handle, launch);
    Ok(())
}

pub fn run() {
    Application::new()
        .with_assets(Assets::new(Theme::light()))
        .run(|cx| {
            let file = SettingsFile::default_location();
            cx.set_global(file.load());
            cx.set_global(file);
            apply_settings(cx);
            cx.observe_global::<crate::settings::Settings>(apply_settings)
                .detach();
            set_menus(cx);
            bind_all_keys(cx);

            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let result = if cfg!(debug_assertions)
                && std::env::var_os("DB_CONNECT_GALLERY").is_some()
            {
                let bounds =
                    WindowBounds::Windowed(Bounds::centered(None, size(px(1200.0), px(750.0)), cx));
                cx.open_window(
                    workspace_options(bounds, "DB Connect — Gallery".into()),
                    |_, cx| cx.new(Gallery::new),
                )
                .map(|_| ())
            } else {
                open_welcome(true, cx)
            };
            match result {
                Ok(_) => cx.activate(true),
                Err(error) => {
                    eprintln!("Failed to open DB Connect window: {error:#}");
                    cx.quit();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::TlsMode, profiles::Environment};

    #[test]
    fn reusing_a_workspace_never_changes_tls_or_environment() {
        let open = Target {
            engine: crate::db::Engine::Postgres,
            user: "reader".into(),
            host: "localhost".into(),
            port: 5432,
            database: "app".into(),
            tls_mode: TlsMode::Disable,
            environment: Environment::Local,
            name: Some("Local app".into()),
            color: None,
        };
        let mut requested = open.clone();
        requested.name = Some("Other profile".into());
        assert!(check_workspace_reuse(&open, &requested).is_ok());
        requested.tls_mode = TlsMode::VerifyFull;
        assert!(check_workspace_reuse(&open, &requested).is_err());
        requested.tls_mode = open.tls_mode;
        requested.environment = Environment::Production;
        assert!(check_workspace_reuse(&open, &requested).is_err());
    }
}
