use gpui::{
    point, px, size, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions,
};

use crate::icons::Assets;
use crate::theme::Theme;
use crate::ui::Workspace;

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

            // design.md §3: default 1200×750, minimum 960×600.
            let bounds = Bounds::centered(None, size(px(1200.0), px(750.0)), cx);
            let result = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(960.0), px(600.0))),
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
                |window, cx| cx.new(|cx| Workspace::new(window, cx)),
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
