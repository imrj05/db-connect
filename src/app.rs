use gpui::{
    point, px, size, App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds,
    WindowOptions,
};

use crate::icons::Assets;
use crate::theme::Theme;
use crate::ui::Workspace;
use crate::workspace_state::{place_window, Rect, WindowMode, WorkspaceState};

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

pub fn run() {
    Application::new()
        .with_assets(Assets::new(Theme::default()))
        .run(|cx| {
            crate::ui::bind_text_field_keys(cx);
            crate::ui::bind_workspace_keys(cx);
            crate::ui::bind_grid_keys(cx);
            crate::ui::bind_code_editor_keys(cx);
            crate::ui::bind_query_keys(cx);
            crate::ui::bind_query_history_keys(cx);
            crate::ui::bind_saved_list_keys(cx);

            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            // design.md §3: default 1200×750, minimum 960×600; or as left.
            let state = WorkspaceState::open_default();
            let bounds = window_bounds(&state, cx);
            let result = cx.open_window(
                WindowOptions {
                    window_bounds: Some(bounds),
                    window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
                    // design.md §3: on macOS the toolbar replaces the title bar and
                    // the traffic lights sit inside it, centred in its 44px.
                    titlebar: Some(TitlebarOptions {
                        title: Some("DB Connect".into()),
                        appears_transparent: cfg!(target_os = "macos"),
                        traffic_light_position: cfg!(target_os = "macos")
                            .then(|| point(px(16.0), px(15.0))),
                    }),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| Workspace::new(state, window, cx)),
            );
            match result {
                Ok(_) => cx.activate(true),
                Err(error) => {
                    eprintln!("Failed to open DB Connect window: {error:#}");
                    cx.quit();
                }
            }
        });
}
