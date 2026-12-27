//! Canvas time-series charts with real axes.
//!
//! The chart owns only normalized values supplied by the application. Missing
//! samples are `None` and break the line instead of being invented; the UI
//! therefore never paints a fabricated reading on top of a real failure.

use std::rc::Rc;

use crate::curves::{CurveHandle, Curves};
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

const PLOT_PAD: f32 = 12.0;

#[derive(Clone, Copy)]
pub struct CurveDrag {
    pub handle: CurveHandle,
    anchor: Point<Pixels>,
    original: [u8; 3],
    span: Size<Pixels>,
}

impl CurveDrag {
    /// Use the initial pointer offset. Grabbing the edge of a handle must
    /// not change a value, and small movements must not accumulate rounding.
    pub fn apply(self, curves: &mut Curves, position: Point<Pixels>) -> bool {
        let (temp, duty) = self.values(position);
        curves.drag(self.handle, temp, duty, self.original[0] - self.original[1])
    }

    fn values(self, position: Point<Pixels>) -> (i16, i16) {
        let delta = position - self.anchor;
        let units = |distance: Pixels, length: Pixels| {
            (100.0 * f32::from(distance) / f32::from(length).max(1.0))
                .clamp(-100., 100.)
                .round() as i16
        };
        (
            self.original[0] as i16 + units(delta.x, self.span.width),
            self.original[2] as i16 - units(delta.y, self.span.height),
        )
    }
}

#[derive(Clone, Copy)]
pub enum CurveGesture {
    Start(CurveDrag),
    Move(Point<Pixels>),
    Release(Point<Pixels>),
    Cancel,
}

fn handle_bounds(center: Point<Pixels>, radius: f32) -> Bounds<Pixels> {
    Bounds {
        origin: center - point(px(radius), px(radius)),
        size: size(px(2. * radius), px(2. * radius)),
    }
}

fn plot_bounds(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let span = |length: Pixels| px((f32::from(length) - 2. * PLOT_PAD).max(1.));
    Bounds {
        origin: bounds.origin + point(px(PLOT_PAD), px(PLOT_PAD)),
        size: size(span(bounds.size.width), span(bounds.size.height)),
    }
}

fn handle_points(
    plot: Bounds<Pixels>,
    curves: Curves,
    selected: usize,
) -> Vec<(CurveHandle, Point<Pixels>)> {
    let mut points = Vec::with_capacity(8);
    // Paint the selected channel last, and prefer its handles on exact ties.
    for channel in [1 - selected, selected] {
        for (row, [rise, _, duty]) in curves.rows(channel).into_iter().enumerate() {
            let x = rise as f32 / 100.;
            let y = 1. - duty as f32 / 100.;
            points.push((
                CurveHandle { row, channel },
                plot.origin + point(plot.size.width * x, plot.size.height * y),
            ));
        }
    }
    points
}

fn handle_at(
    points: &[(CurveHandle, Hitbox)],
    position: Point<Pixels>,
    window: &Window,
) -> Option<CurveHandle> {
    // Close thresholds can have overlapping targets. Prefer the nearer dot.
    let distance = |hit: &Hitbox| {
        let d = position - hit.bounds.center();
        f32::from(d.x).hypot(f32::from(d.y))
    };
    points
        .iter()
        .rev()
        .filter(|(_, hit)| hit.is_hovered(window))
        .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
        .map(|(handle, _)| *handle)
}

/// Two temperature vs fan command curves, both using the same physical axes.
pub struct CurveChart {
    pub curves: Curves,
    pub colors: [u32; 2],
    pub selected: usize,
}

impl CurveChart {
    pub fn render(
        self,
        active: Option<CurveHandle>,
        locked: bool,
        listener: impl Fn(&CurveGesture, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let CurveChart {
            curves,
            colors,
            selected,
        } = self;
        let height = 208.;
        let labels = ["CPU", "GPU"];
        let legend = h_flex()
            .flex_wrap()
            .gap_4()
            .children(labels.into_iter().enumerate().map(|(channel, label)| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .size(px(9.))
                            .rounded_full()
                            .bg(rgb(if channel == selected {
                                colors[channel]
                            } else {
                                SURFACE
                            }))
                            .border_2()
                            .border_color(rgb(colors[channel])),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(colors[channel]))
                            .child(label),
                    )
            }));

        let readout = if let Some(handle) = active {
            let [rise, _, duty] = curves.rows(handle.channel)[handle.row];
            format!(
                "{}  ·  第 {} 档    {rise}°C    ·    {duty}%",
                labels[handle.channel],
                handle.row + 1
            )
        } else if locked {
            "确认或执行期间暂停编辑".to_string()
        } else {
            "圆点重合时，先选择 CPU 或 GPU".to_string()
        };
        let legend = legend.items_center().child(
            div()
                .ml_auto()
                .text_xs()
                .text_color(rgb(if active.is_some() { 0xe9eff9 } else { MUTED }))
                .child(readout),
        );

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
                    move |bounds, window, _| {
                        handle_points(plot_bounds(bounds), curves, selected)
                            .into_iter()
                            .map(|(handle, center)| {
                                (
                                    handle,
                                    window.insert_hitbox(
                                        handle_bounds(center, 10.),
                                        HitboxBehavior::Normal,
                                    ),
                                )
                            })
                            .collect::<Vec<_>>()
                    },
                    move |bounds, handles, window, _| {
                        let plot = plot_bounds(bounds);
                        let left = f32::from(plot.origin.x);
                        let top = f32::from(plot.origin.y);
                        let width = f32::from(plot.size.width);
                        let plot_height = f32::from(plot.size.height);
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

                        for channel in [1 - selected, selected] {
                            let color = colors[channel];
                            let points = curves.points(channel, false);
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
                                window.paint_path(path.clone(), rgb(color).alpha(0.16));
                                window.paint_path(path, rgb(color));
                            }
                        }

                        for (handle, hit) in &handles {
                            let dragging = active == Some(*handle);
                            let color = rgb(colors[handle.channel]);
                            let radius = if dragging { 7. } else { 5.5 };
                            window.paint_quad(quad(
                                handle_bounds(hit.bounds.center(), radius + 2.),
                                px(radius + 2.),
                                rgb(SURFACE),
                                px(0.),
                                transparent_black(),
                                Default::default(),
                            ));
                            window.paint_quad(quad(
                                handle_bounds(hit.bounds.center(), radius),
                                px(radius),
                                if handle.channel == selected {
                                    color
                                } else {
                                    rgb(SURFACE)
                                },
                                px(2.),
                                if dragging { rgb(0xffffff) } else { color },
                                Default::default(),
                            ));
                            if !locked {
                                let cursor = match handle.row {
                                    0 => CursorStyle::ResizeUpDown,
                                    3 => CursorStyle::ResizeLeftRight,
                                    _ => CursorStyle::OpenHand,
                                };
                                window.set_cursor_style(cursor, hit);
                            }
                        }
                        if locked {
                            return;
                        }
                        if active.is_some() {
                            window.set_window_cursor_style(CursorStyle::ClosedHand);
                        }
                        let listener = Rc::new(listener);
                        let down = listener.clone();
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                                return;
                            }
                            if let Some(handle) = handle_at(&handles, event.position, window) {
                                down(
                                    &CurveGesture::Start(CurveDrag {
                                        handle,
                                        anchor: event.position,
                                        original: curves.rows(handle.channel)[handle.row],
                                        span: plot.size,
                                    }),
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }
                        });
                        // Capture across the window, including releases outside the plot.
                        // Register on the press frame too, for rapid drag/release sequences.
                        let moving = listener.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture {
                                let gesture = if event.pressed_button == Some(MouseButton::Left) {
                                    CurveGesture::Move(event.position)
                                } else {
                                    CurveGesture::Cancel
                                };
                                moving(&gesture, window, cx);
                            }
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture && event.button == MouseButton::Left
                            {
                                listener(&CurveGesture::Release(event.position), window, cx);
                            }
                        });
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
    use super::{CurveDrag, CurveHandle, Curves, handle_points, plot_bounds, sample_labels};
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn handles_follow_the_plot_padding_and_both_staircases() {
        let curves = Curves::default();
        for width in [304., 924.] {
            let plot = plot_bounds(Bounds {
                origin: point(px(150.), px(200.)),
                size: size(px(width), px(224.)),
            });
            let points = handle_points(plot, curves, 0);
            assert_eq!(points.len(), 8);
            for (handle, position) in points {
                let (x, y) = curves.points(handle.channel, false)[2 * handle.row];
                assert!((f32::from(position.x) - (162. + x * (width - 24.))).abs() < 0.001);
                assert!((f32::from(position.y) - (412. - y * 200.)).abs() < 0.001);
            }
        }
    }

    #[test]
    fn pointer_offset_is_preserved_and_dragging_up_increases_duty() {
        let drag = CurveDrag {
            handle: CurveHandle { row: 1, channel: 1 },
            anchor: point(px(351.), px(152.)),
            original: [50, 45, 45],
            span: size(px(500.), px(200.)),
        };
        assert_eq!(drag.values(drag.anchor), (50, 45));
        assert_eq!(drag.values(point(px(353.), px(152.))), (50, 45));
        assert_eq!(drag.values(point(px(366.), px(132.))), (53, 55));
        assert_eq!(drag.values(point(px(341.), px(168.))), (48, 37));
        assert_eq!(drag.values(point(px(-900.), px(1000.))), (-50, -55));
    }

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
