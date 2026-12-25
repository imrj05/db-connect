//! The Chart view's plot: gridlines, then bars or lines, with the y-axis
//! labelled on the left and the first and last x labels below.

use gpui::{
    canvas, div, fill, point, prelude::*, px, rgb, size, App, Bounds, Hsla, PathBuilder, Pixels,
    Window,
};

use crate::chart::{axis_label, Chart, ChartKind};
use crate::theme::Theme;

/// Series colours, in order; they repeat after the last. coss's chart tokens,
/// which are a different set on each appearance.
const LIGHT: [u32; 5] = [0xf54a00, 0x0d9488, 0x104e64, 0xfcbb00, 0xfe9a00];
const DARK: [u32; 5] = [0x1447e6, 0x00bc7d, 0xfe9a00, 0xad46ff, 0xff2056];

pub fn series_color(index: usize) -> Hsla {
    let colors = if crate::theme::is_dark() { DARK } else { LIGHT };
    rgb(colors[index % colors.len()]).into()
}

#[derive(IntoElement)]
pub struct ChartPlot {
    pub chart: Chart,
    pub kind: ChartKind,
}

impl RenderOnce for ChartPlot {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();
        let Some((low, high)) = self.chart.bounds(self.kind) else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child("None of these values are numbers.")
                .into_any_element();
        };
        let first = self.chart.labels.first().cloned().unwrap_or_default();
        let last = self.chart.labels.last().cloned().unwrap_or_default();
        let label = |text: String| {
            div()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(text)
        };
        let grid_color: Hsla = theme.border_subtle.into();
        let chart = self.chart;
        let kind = self.kind;

        let plot = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                paint(window, bounds, &chart, kind, (low, high), grid_color)
            },
        )
        .size_full();

        div()
            .debug_selector(|| "chart-plot".to_owned())
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(48.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .justify_between()
                            .items_end()
                            .child(label(axis_label(high)))
                            .child(label(axis_label((high + low) / 2.0)))
                            .child(label(axis_label(low))),
                    )
                    .child(div().flex_1().min_w(px(0.0)).h_full().child(plot)),
            )
            .child(
                div()
                    .pl(px(56.0))
                    .flex()
                    .justify_between()
                    .child(label(first))
                    .child(label(last)),
            )
            .into_any_element()
    }
}

fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    chart: &Chart,
    kind: ChartKind,
    (low, high): (f64, f64),
    grid: Hsla,
) {
    let left = f32::from(bounds.origin.x);
    let top = f32::from(bounds.origin.y);
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let y_of = |value: f64| top + height * ((high - value) / (high - low)) as f32;

    // Gridlines at the top, middle and bottom, as the labels.
    for step in 0..3 {
        let y = top + height * step as f32 / 2.0;
        window.paint_quad(fill(
            Bounds::new(point(px(left), px(y)), size(px(width), px(1.0))),
            grid,
        ));
    }

    let count = chart.labels.len().max(1);
    let slot = width / count as f32;
    match kind {
        ChartKind::Bar => {
            let series = chart.series.len().max(1);
            let bar = (slot * 0.8 / series as f32).max(1.0);
            let zero = y_of(0.0);
            for (index, series_values) in chart.series.iter().enumerate() {
                for (row, value) in series_values.values.iter().enumerate() {
                    let Some(value) = value else { continue };
                    let x = left + slot * row as f32 + slot * 0.1 + bar * index as f32;
                    let y = y_of(*value);
                    let (y, h) = if y < zero {
                        (y, zero - y)
                    } else {
                        (zero, y - zero)
                    };
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(y)), size(px(bar), px(h.max(1.0)))),
                        series_color(index),
                    ));
                }
            }
        }
        ChartKind::Line => {
            for (index, series) in chart.series.iter().enumerate() {
                let mut path = PathBuilder::stroke(px(2.0));
                // A gap (a value that isn't a number) breaks the line.
                let mut drawing = false;
                let mut segments = 0;
                for (row, value) in series.values.iter().enumerate() {
                    let x = left + slot * (row as f32 + 0.5);
                    match value {
                        Some(value) => {
                            let at = point(px(x), px(y_of(*value)));
                            if drawing {
                                path.line_to(at);
                                segments += 1;
                            } else {
                                path.move_to(at);
                            }
                            drawing = true;
                        }
                        None => drawing = false,
                    }
                }
                if segments > 0 {
                    if let Ok(path) = path.build() {
                        window.paint_path(path, series_color(index));
                    }
                }
            }
        }
    }
}
