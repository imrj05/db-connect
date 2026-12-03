use gpui::{
    px, size, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions,
};

use crate::icons::Assets;
use crate::theme::Theme;
use crate::ui::Workspace;

pub fn run() {
    Application::new()
        .with_assets(Assets::new(Theme::default()))
        .run(|cx| {
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(1100.0), px(720.0)), cx);
            let result = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("DB Connect".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workspace::new(cx)),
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
