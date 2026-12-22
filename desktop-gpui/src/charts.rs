//! Canvas time-series charts with real axes.
//!
//! The chart owns only normalized values supplied by the application. Missing
//! samples are `None` and break the line instead of being invented; the UI
//! therefore never paints a fabricated reading on top of a real failure.

use gpui_kit::{
    component::{h_flex, v_flex},
    *,
};

pub const SURFACE: u32 = 0x111a2b;
pub const BORDER: u32 = 0x22314b;
pub const MUTED: u32 = 0x7d90ad;

/// One named line in a chart.
pub struct Series {
    pub label: &'static str,
    pub color: u32,
    pub values: Vec<Option<f32>>,
}

impl Series {
    pub fn new(label: &'static str, color: u32, values: Vec<Option<f32>>) -> Self {
        Self {
            label,
            color,
            values,
        }
    }

    fn latest(&self) -> String {
        match self.values.iter().rev().find_map(|value| *value) {
            Some(value) => format!("{value:.1}"),
            None => "—".to_owned(),
        }
    }
}

/// A responsive chart with a y-axis column, horizontal grid and x labels.
pub struct TimeChart {
    pub series: Vec<Series>,
    pub y_min: f32,
    pub y_max: f32,
    pub y_ticks: usize,
    pub y_unit: &'static str,
    pub x_labels: Vec<String>,
    pub height: f32,
}

/// Truthful x-axis labels based on the actual number of recorded samples.
/// The app records at most one sample per refresh, so a sample index avoids
/// claiming a fixed 60-second window when a refresh failed or the app started
/// recently.
fn sample_labels(count: usize) -> Vec<String> {
    match count {
        0 => vec!["尚无样本".to_owned()],
        1 => vec!["仅 1 个样本 · 等待下次刷新".to_owned()],
        2..=4 => (1..=count).map(|index| format!("第 {index} 次")).collect(),
        count => [0_usize, count / 4, count / 2, count * 3 / 4, count - 1]
            .into_iter()
            .map(|index| format!("第 {} 次", index + 1))
            .collect(),
    }
}

impl TimeChart {
    pub fn new(series: Vec<Series>, y_min: f32, y_max: f32, y_unit: &'static str) -> Self {
        let count = series
            .iter()
            .map(|series| series.values.len())
            .max()
            .unwrap_or(0);
        Self {
            series,
            y_min,
            y_max,
            y_ticks: 4,
            y_unit,
            x_labels: sample_labels(count),
            height: 140.0,
        }
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn render(self) -> impl IntoElement {
        let TimeChart {
            series,
            y_min,
            y_max,
            y_ticks,
            y_unit,
            x_labels,
            height,
        } = self;

        let has_data = series.iter().any(|series| {
            series
                .values
                .iter()
                .any(|value| value.is_some_and(|value| value.is_finite()))
        });
        let empty_state = (!has_data).then(|| {
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child("暂无可用读数；刷新成功后显示真实采样")
        });

        let legend = h_flex()
            .flex_wrap()
            .gap_4()
            .children(series.iter().map(|series| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().size(px(7.0)).rounded_full().bg(rgb(series.color)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(series.label.to_owned()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(series.color))
                            .child(series.latest()),
                    )
            }));

        let mut ticks = Vec::with_capacity(y_ticks + 1);
        for index in 0..=y_ticks {
            let value = y_min + (y_max - y_min) * (y_ticks - index) as f32 / y_ticks as f32;
            ticks.push(format!("{value:.0}{y_unit}"));
        }
        let _ = y_unit;

        let canvas_series: Vec<(u32, Vec<Option<f32>>)> = series
            .iter()
            .map(|series| (series.color, series.values.clone()))
            .collect();

        let plot = div()
            .flex_1()
            .min_w(px(0.0))
            .h(px(height))
            .rounded_lg()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        paint_chart(bounds, &canvas_series, y_min, y_max, y_ticks, window);
                    },
                )
                .size_full(),
            );

        let y_column = v_flex()
            .h(px(height))
            .w(px(46.0))
            .flex_shrink_0()
            .justify_between()
            .items_end()
            .children(
                ticks
                    .into_iter()
                    .map(|label| div().text_xs().text_color(rgb(0x5f7392)).child(label)),
            );

        let x_row = h_flex()
            .pl(px(54.0))
            .pr(px(8.0))
            .justify_between()
            .children(
                x_labels
                    .into_iter()
                    .map(|label| div().text_xs().text_color(rgb(0x5f7392)).child(label)),
            );

        v_flex()
            .w_full()
            .gap_2()
            .child(legend)
            .children(empty_state)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_start()
                    .child(y_column)
                    .child(plot),
            )
            .child(x_row)
    }
}

fn paint_chart(
    bounds: Bounds<Pixels>,
    series: &[(u32, Vec<Option<f32>>)],
    y_min: f32,
    y_max: f32,
    y_ticks: usize,
    window: &mut Window,
) {
    let pad_x = 8.0;
    let pad_y = 10.0;
    let left = f32::from(bounds.origin.x) + pad_x;
    let top = f32::from(bounds.origin.y) + pad_y;
    let width = (f32::from(bounds.size.width) - pad_x * 2.0).max(1.0);
    let plot_height = (f32::from(bounds.size.height) - pad_y * 2.0).max(1.0);
    let right = left + width;
    let bottom = top + plot_height;
    let span = (y_max - y_min).max(f32::EPSILON);

    let mut grid = PathBuilder::stroke(px(1.0));
    for index in 0..=y_ticks {
        let y = top + plot_height * index as f32 / y_ticks as f32;
        grid.move_to(point(px(left), px(y)));
        grid.line_to(point(px(right), px(y)));
    }
    for index in 0..=6 {
        let x = left + width * index as f32 / 6.0;
        grid.move_to(point(px(x), px(top)));
        grid.line_to(point(px(x), px(bottom)));
    }
    if let Ok(path) = grid.build() {
        window.paint_path(path, rgb(0x1a2740));
    }

    for (color, values) in series {
        let count = values.len();
        let x_at = |index: usize| {
            if count <= 1 {
                left + width / 2.0
            } else {
                left + width * index as f32 / (count - 1) as f32
            }
        };
        let y_at = |value: f32| {
            let normalized = ((value - y_min) / span).clamp(0.0, 1.0);
            bottom - normalized * plot_height
        };

        // Area fill, broken at every missing sample.
        let mut area = PathBuilder::fill();
        let mut area_open = false;
        let mut last_x = left;
        for (index, value) in values.iter().enumerate() {
            let x = x_at(index);
            match value.filter(|value| value.is_finite()) {
                Some(value) => {
                    let y = y_at(value);
                    if !area_open {
                        area.move_to(point(px(x), px(bottom)));
                        area_open = true;
                    }
                    area.line_to(point(px(x), px(y)));
                    last_x = x;
                }
                None => {
                    if area_open {
                        area.line_to(point(px(last_x), px(bottom)));
                        area.close();
                        area_open = false;
                    }
                }
            }
        }
        if area_open {
            area.line_to(point(px(last_x), px(bottom)));
            area.close();
        }
        if let Ok(path) = area.build() {
            window.paint_path(path, rgb(*color).alpha(0.10));
        }

        // Glow then a crisp line.
        let mut line = PathBuilder::stroke(px(2.0)).with_style(PathStyle::Stroke(StrokeOptions {
            line_width: 2.0,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        }));
        let mut pen_down = false;
        for (index, value) in values.iter().enumerate() {
            match value.filter(|value| value.is_finite()) {
                Some(value) => {
                    let p = point(px(x_at(index)), px(y_at(value)));
                    if pen_down {
                        line.line_to(p);
                    } else {
                        line.move_to(p);
                        pen_down = true;
                    }
                }
                None => pen_down = false,
            }
        }
        if let Ok(path) = line.build() {
            window.paint_path(path.clone(), rgb(*color).alpha(0.16));
            window.paint_path(path, rgb(*color));
        }

        // Small end dots keep short real samples visible.
        for (index, value) in values.iter().enumerate() {
            let Some(value) = value.filter(|value| value.is_finite()) else {
                continue;
            };
            let (cx, cy) = (x_at(index), y_at(value));
            for (radius, fill) in [(3.0, rgb(0x0d1422)), (1.7, rgb(*color))] {
                window.paint_quad(quad(
                    Bounds {
                        origin: point(px(cx - radius), px(cy - radius)),
                        size: size(px(radius * 2.0), px(radius * 2.0)),
                    },
                    px(radius),
                    fill,
                    px(0.0),
                    transparent_black(),
                    Default::default(),
                ));
            }
        }
    }
}

/// One staircase line for the custom fan-curve preview.
pub struct CurveSeries {
    pub label: &'static str,
    pub color: u32,
    pub points: Vec<(f32, f32)>,
}

/// A 0–100 °C by 0–100 % staircase chart. Coordinates are normalized.
pub struct CurveChart {
    pub series: Vec<CurveSeries>,
    pub height: f32,
}

impl CurveChart {
    pub fn new(series: Vec<CurveSeries>) -> Self {
        Self {
            series,
            height: 190.0,
        }
    }

    pub fn render(self) -> impl IntoElement {
        let CurveChart { series, height } = self;
        let canvas_series: Vec<(u32, Vec<(f32, f32)>)> = series
            .iter()
            .map(|series| (series.color, series.points.clone()))
            .collect();

        let legend = h_flex()
            .flex_wrap()
            .gap_4()
            .children(series.iter().map(|series| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().size(px(7.0)).rounded_full().bg(rgb(series.color)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(series.label.to_owned()),
                    )
            }));

        let y_labels = ["100%", "75%", "50%", "25%", "0%"];
        let y_column = v_flex()
            .h(px(height))
            .w(px(42.0))
            .flex_shrink_0()
            .justify_between()
            .items_end()
            .children(y_labels.into_iter().map(|label| {
                div()
                    .text_xs()
                    .text_color(rgb(0x5f7392))
                    .child(label.to_owned())
            }));

        let plot = div()
            .flex_1()
            .min_w(px(0.0))
            .h(px(height))
            .rounded_lg()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let pad = 10.0;
                        let left = f32::from(bounds.origin.x) + pad;
                        let top = f32::from(bounds.origin.y) + pad;
                        let width = (f32::from(bounds.size.width) - pad * 2.0).max(1.0);
                        let plot_height = (f32::from(bounds.size.height) - pad * 2.0).max(1.0);
                        let bottom = top + plot_height;

                        let mut grid = PathBuilder::stroke(px(1.0));
                        for index in 0..=4 {
                            let y = top + plot_height * index as f32 / 4.0;
                            grid.move_to(point(px(left), px(y)));
                            grid.line_to(point(px(left + width), px(y)));
                        }
                        for index in 0..=4 {
                            let x = left + width * index as f32 / 4.0;
                            grid.move_to(point(px(x), px(top)));
                            grid.line_to(point(px(x), px(bottom)));
                        }
                        if let Ok(path) = grid.build() {
                            window.paint_path(path, rgb(0x1a2740));
                        }

                        for (color, points) in &canvas_series {
                            let mut line = PathBuilder::stroke(px(2.0)).with_style(
                                PathStyle::Stroke(StrokeOptions {
                                    line_width: 2.0,
                                    line_cap: LineCap::Round,
                                    line_join: LineJoin::Round,
                                    ..Default::default()
                                }),
                            );
                            let mut pen_down = false;
                            for (x, y) in points {
                                let px_x = left + x.clamp(0.0, 1.0) * width;
                                let px_y = bottom - y.clamp(0.0, 1.0) * plot_height;
                                if pen_down {
                                    line.line_to(point(px(px_x), px(px_y)));
                                } else {
                                    line.move_to(point(px(px_x), px(px_y)));
                                    pen_down = true;
                                }
                            }
                            if let Ok(path) = line.build() {
                                window.paint_path(path.clone(), rgb(*color).alpha(0.16));
                                window.paint_path(path, rgb(*color));
                            }
                        }
                    },
                )
                .size_full(),
            );

        let x_row = h_flex()
            .pl(px(50.0))
            .pr(px(8.0))
            .justify_between()
            .children(
                ["0°C", "25°C", "50°C", "75°C", "100°C"]
                    .into_iter()
                    .map(|label| {
                        div()
                            .text_xs()
                            .text_color(rgb(0x5f7392))
                            .child(label.to_owned())
                    }),
            );

        v_flex()
            .w_full()
            .gap_2()
            .child(legend)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_start()
                    .child(y_column)
                    .child(plot),
            )
            .child(x_row)
    }
}

#[cfg(test)]
mod tests {
    use super::sample_labels;

    #[test]
    fn sample_axis_is_truthful_for_short_and_empty_histories() {
        assert_eq!(sample_labels(0), vec!["尚无样本"]);
        assert_eq!(sample_labels(1), vec!["仅 1 个样本 · 等待下次刷新"]);
        let five = sample_labels(5);
        assert_eq!(five.first().unwrap(), "第 1 次");
        assert_eq!(five.last().unwrap(), "第 5 次");
        assert!(!five.iter().any(|label| label.contains("-60s")));
    }
}
