//! The GPUI control-center view.
//!
//! All process and state-machine work lives in [`crate::backend`]. This module
//! only renders snapshots, stages validated actions and keeps the refresh loop
//! outside the render pass.

use crate::effects::{Effect, Pattern};
use std::sync::atomic::{AtomicBool, Ordering};

impl Pattern {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Breathe => "呼吸",
            Self::Fade => "双色渐变",
            Self::Cycle => "循环变色",
        }
    }
}

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use gpui_kit::{
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    backend::{
        Action, Backend, Brightness, ChargeProfile, CliBackend, ControlCenter, MockBackend, Mode,
        PowerReading, PowerSampler, RgbColor, Snapshot, WritePhase, command::CpuLimits,
        mock_enabled,
    },
    charts::{CurveChart, CurveDrag, CurveGesture, Series, TimeChart},
    curves::Curves,
};

const BG: u32 = 0x090e17;
const SIDEBAR: u32 = 0x0c121e;
const SURFACE: u32 = 0x111a2b;
const SURFACE_HI: u32 = 0x172238;
const BORDER: u32 = 0x22314b;
const TEXT: u32 = 0xe9eff9;
const MUTED: u32 = 0x8296b4;
const DIM: u32 = 0x5f7392;
const CYAN: u32 = 0x22d3ee;
const MINT: u32 = 0x34d399;
const LAVENDER: u32 = 0xa78bfa;
const AMBER: u32 = 0xfbbf24;
const ROSE: u32 = 0xfb7185;

const REFRESH_INTERVAL: Duration = Duration::from_secs(4);
const HISTORY_LEN: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Overview,
    Performance,
    Thermal,
    Lighting,
    System,
    Diagnostics,
}

impl Page {
    const ALL: [Self; 6] = [
        Self::Overview,
        Self::Performance,
        Self::Thermal,
        Self::Lighting,
        Self::System,
        Self::Diagnostics,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Overview => "概览",
            Self::Performance => "性能",
            Self::Thermal => "风扇曲线",
            Self::Lighting => "键盘灯效",
            Self::System => "电源与接口",
            Self::Diagnostics => "诊断",
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Overview => "系统概览",
            Self::Performance => "性能与散热策略",
            Self::Thermal => "自定义风扇曲线",
            Self::Lighting => "键盘灯效",
            Self::System => "电源、接口与功能键",
            Self::Diagnostics => "只读诊断",
        }
    }

    const fn subtitle(self) -> &'static str {
        match self {
            Self::Overview => "实时温度、转速、显卡功耗与 Dynamic Boost",
            Self::Performance => "性能档位、CPU 功耗、Dynamic Boost 与实时监测",
            Self::Thermal => "分别设置 CPU 和 GPU 的升降温阈值与占空比",
            Self::Lighting => "单区动态灯效、背光与常用颜色",
            Self::System => "充电策略、USB 关机供电、插电自动开机与 Fn 锁",
            Self::Diagnostics => "连接状态、CPU 封装功耗与读取信息",
        }
    }

    const fn scroll_id(self) -> &'static str {
        match self {
            Self::Overview => "page-scroll-overview",
            Self::Performance => "page-scroll-performance",
            Self::Thermal => "page-scroll-thermal",
            Self::Lighting => "page-scroll-lighting",
            Self::System => "page-scroll-system",
            Self::Diagnostics => "page-scroll-diagnostics",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::Overview => IconName::Gauge,
            Self::Performance => IconName::Zap,
            Self::Thermal => IconName::Fan,
            Self::Lighting => IconName::Keyboard,
            Self::System => IconName::Power,
            Self::Diagnostics => IconName::Activity,
        }
    }

    const fn accent(self) -> u32 {
        match self {
            Self::Overview => CYAN,
            Self::Performance => AMBER,
            Self::Thermal => MINT,
            Self::Lighting => LAVENDER,
            Self::System => 0x60a5fa,
            Self::Diagnostics => 0x94a3b8,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    cpu_temp: Option<f32>,
    gpu_temp: Option<f32>,
    gpu_watt: Option<f32>,
    cpu_watt: Option<f32>,
}

type AppBackend = Arc<dyn Backend>;

pub struct CenterApp {
    backend: AppBackend,
    io_lock: Arc<Mutex<()>>,
    flow: ControlCenter<AppBackend>,
    limits: CpuLimits,
    power: PowerSampler,
    power_reading: PowerReading,
    history: VecDeque<Sample>,
    page: Page,
    refreshing: bool,
    last_success: Option<Instant>,
    last_attempt_error: Option<String>,
    effect_pattern: Pattern,
    effect_colors: [u32; 2],
    preview: Option<(Effect, Instant)>,
    effect_stop: Arc<AtomicBool>,
    pending_rgb: Option<RgbColor>,
    last_applied_rgb: Option<RgbColor>,
    pending_brightness: Option<u8>,
    curves: Curves,
    curve_channel: usize,
    curve_drag: Option<CurveDrag>,
    curve_feedback: Option<(bool, String)>,
}

impl CenterApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let backend: AppBackend = if mock_enabled() {
            Arc::new(MockBackend::new())
        } else {
            Arc::new(CliBackend::discover())
        };
        let mut app = Self {
            backend: backend.clone(),
            io_lock: Arc::new(Mutex::new(())),
            flow: ControlCenter::new(backend),
            limits: CpuLimits::default(),
            power: PowerSampler::new(),
            power_reading: PowerReading {
                watts: None,
                detail: "等待首次采样".to_owned(),
            },
            history: VecDeque::new(),
            page: Page::Overview,
            refreshing: true,
            last_success: None,
            last_attempt_error: None,
            effect_pattern: Pattern::Breathe,
            effect_colors: [0x22d3ee, 0xfb7185],
            preview: None,
            effect_stop: Arc::new(AtomicBool::new(false)),
            pending_rgb: None,
            last_applied_rgb: None,
            pending_brightness: None,
            curves: Curves::default(),
            curve_channel: 0,
            curve_drag: None,
            curve_feedback: None,
        };
        if app.backend.is_mock() {
            app.seed_demo_history();
        }
        app.spawn_refresh_loop(cx);
        app
    }

    fn locked(&self) -> bool {
        self.flow.phase().controls_locked()
    }

    fn snapshot(&self) -> Option<&Snapshot> {
        self.flow.snapshot()
    }

    fn seed_demo_history(&mut self) {
        for index in 0..HISTORY_LEN {
            let t = index as f32;
            self.history.push_back(Sample {
                cpu_temp: Some(52.0 + (t * 0.37).sin() * 5.5),
                gpu_temp: Some(40.0 + (t * 0.29).cos() * 4.0),
                gpu_watt: Some((26.0 + (t * 0.23).sin() * 14.0).max(5.0)),
                cpu_watt: Some(18.0 + (t * 0.19).cos() * 6.0),
            });
        }
    }

    fn spawn_refresh_loop(&mut self, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let io_lock = self.io_lock.clone();
        cx.spawn(async move |weak, cx| {
            loop {
                let _ = weak.update(cx, |this, cx| {
                    this.refreshing = true;
                    cx.notify();
                });
                let backend = backend.clone();
                let io_lock = io_lock.clone();
                let result = cx
                    .background_spawn(async move {
                        let _guard = io_lock.lock().unwrap_or_else(|error| error.into_inner());
                        backend.read_snapshot()
                    })
                    .await;
                let alive = weak
                    .update(cx, |this, cx| {
                        this.refreshing = false;
                        if !this.locked() {
                            this.apply_result(result);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor().timer(REFRESH_INTERVAL).await;
            }
        })
        .detach();
    }

    fn refresh_now(&mut self, cx: &mut Context<Self>) {
        if self.refreshing || self.locked() {
            return;
        }
        self.refreshing = true;
        let backend = self.backend.clone();
        let io_lock = self.io_lock.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_spawn(async move {
                    let _guard = io_lock.lock().unwrap_or_else(|error| error.into_inner());
                    backend.read_snapshot()
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.refreshing = false;
                if !this.locked() {
                    this.apply_result(result);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_result(&mut self, result: Result<Snapshot, String>) {
        match result {
            Ok(snapshot) => {
                self.flow.apply_snapshot(Ok(snapshot));
                self.last_success = Some(Instant::now());
                self.last_attempt_error = None;
                self.record_snapshot();
            }
            Err(error) => {
                self.last_attempt_error = Some(error.clone());
                self.flow.apply_snapshot(Err(error));
                self.record_gap();
            }
        }
    }

    fn push_history(&mut self, sample: Sample) {
        self.history.push_back(sample);
        while self.history.len() > HISTORY_LEN {
            self.history.pop_front();
        }
    }

    /// A failed refresh is visible as a real gap, never as a carried-forward
    /// fake reading.
    fn record_gap(&mut self) {
        self.power_reading = self.power.sample();
        self.push_history(Sample {
            cpu_temp: None,
            gpu_temp: None,
            gpu_watt: None,
            cpu_watt: self.power_reading.watts.map(|value| value as f32),
        });
    }

    fn record_snapshot(&mut self) {
        self.power_reading = self.power.sample();
        let cpu_watt = self.power_reading.watts.map(|value| value as f32);
        let sample = self.flow.snapshot().map(|snapshot| Sample {
            cpu_temp: Some(snapshot.sensors.cpu_temp_c as f32),
            gpu_temp: Some(snapshot.sensors.gpu_temp_c as f32),
            gpu_watt: snapshot
                .boost
                .gpus
                .first()
                .and_then(|gpu| gpu.draw_w)
                .map(|value| value as f32),
            cpu_watt,
        });
        if let Some(sample) = sample {
            self.push_history(sample);
        }
        if let Some(snapshot) = self.flow.snapshot() {
            // Brightness is a real readback. RGB has no trustworthy device
            // readback, so its selection only comes from a successful submit.
            self.pending_brightness = Some(snapshot.status.brightness.get());
        }
    }

    fn actual_brightness(&self) -> Option<u8> {
        self.snapshot()
            .map(|snapshot| snapshot.status.brightness.get())
    }

    fn revert_draft(&mut self, action: Action) {
        match action {
            Action::SetBrightness(_) => {
                self.pending_brightness = self.actual_brightness();
            }
            Action::SetRgb(_) => {
                self.pending_rgb = self.last_applied_rgb;
            }
            _ => {}
        }
    }

    fn stage(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.locked() {
            self.curve_feedback = Some((false, "请先完成或取消当前确认".to_owned()));
            cx.notify();
            return;
        }
        self.preview = None;
        self.curve_drag = None;
        match self.flow.request(action) {
            Ok(()) => {
                self.curve_feedback = None;
                match action {
                    Action::SetBrightness(level) => {
                        self.pending_brightness = Some(level.get());
                    }
                    Action::SetRgb(rgb) => {
                        self.pending_rgb = Some(rgb);
                    }
                    _ => {}
                }
            }
            Err(error) => self.curve_feedback = Some((false, error)),
        }
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        let action = match self.flow.phase() {
            WritePhase::Confirming { action } => Some(*action),
            _ => None,
        };
        self.flow.cancel();
        if let Some(action) = action {
            self.revert_draft(action);
        }
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.flow.clear_status();
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let action = match self.flow.confirm() {
            Ok(action) => action,
            Err(error) => {
                self.curve_feedback = Some((false, error));
                cx.notify();
                return;
            }
        };
        let backend = self.backend.clone();
        let io_lock = self.io_lock.clone();
        let stop = Arc::new(AtomicBool::new(false));
        self.effect_stop = stop.clone();
        cx.spawn(async move |weak, cx| {
            let write_backend = backend.clone();
            let write_lock = io_lock.clone();
            let write = cx
                .background_spawn(async move {
                    let _guard = write_lock.lock().unwrap_or_else(|error| error.into_inner());
                    if let Action::RgbEffect(effect) = action {
                        if write_backend.is_mock() {
                            let started = Instant::now();
                            while !stop.load(Ordering::Acquire)
                                && started.elapsed().as_secs() < u64::from(effect.seconds())
                            {
                                std::thread::sleep(Duration::from_millis(50));
                            }
                        }
                        write_backend.apply_session(&action, &stop)
                    } else {
                        write_backend.apply(&action)
                    }
                })
                .await;
            let read_backend = backend;
            let read_lock = io_lock;
            let read = cx
                .background_spawn(async move {
                    let _guard = read_lock.lock().unwrap_or_else(|error| error.into_inner());
                    read_backend.read_snapshot()
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.refreshing = false;
                let read_ok = read.is_ok();
                let read_error = read.as_ref().err().cloned();
                this.flow.complete(write, read);

                if read_ok {
                    this.last_success = Some(Instant::now());
                    this.last_attempt_error = None;
                    this.record_snapshot();
                } else {
                    this.last_attempt_error = read_error;
                    this.record_gap();
                }

                if matches!(this.flow.phase(), WritePhase::Success { .. }) {
                    if let Some(rgb) = match action {
                        Action::SetRgb(rgb) => Some(rgb),
                        Action::RgbEffect(e) => RgbColor::new(e.base()).ok(),
                        _ => None,
                    } {
                        // Write-only: this is the last submitted value, not a
                        // device read.
                        this.last_applied_rgb = Some(rgb);
                        this.pending_rgb = Some(rgb);
                    }
                } else if !read_ok {
                    // Keep the submitted draft visible next to the unverified
                    // warning; a later successful refresh replaces real values.
                    if let Action::SetBrightness(level) = action {
                        this.pending_brightness = Some(level.get());
                    }
                } else {
                    this.revert_draft(action);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn curve_gesture(&mut self, gesture: &CurveGesture, _: &mut Window, cx: &mut Context<Self>) {
        if self.locked() || self.page != Page::Thermal {
            self.curve_drag = None;
            return;
        }
        match *gesture {
            CurveGesture::Start(drag) => {
                self.curve_channel = drag.handle.channel;
                self.curve_drag = Some(drag);
            }
            CurveGesture::Move(position) | CurveGesture::Release(position) => {
                let Some(drag) = self.curve_drag else { return };
                let changed = drag.apply(&mut self.curves, position);
                if changed {
                    self.curve_feedback = None;
                }
                if matches!(gesture, CurveGesture::Release(_)) {
                    self.curve_drag = None;
                } else if !changed {
                    return;
                }
            }
            CurveGesture::Cancel => {
                if self.curve_drag.take().is_none() {
                    return;
                }
            }
        }
        cx.notify();
    }

    fn curve_step(&mut self, row: usize, field: usize, delta: i16, cx: &mut Context<Self>) {
        if self.locked() {
            self.curve_feedback = Some((false, "写入确认期间不能编辑曲线".to_owned()));
        } else if self.curves.step(self.curve_channel, row, field, delta) {
            self.curve_feedback = None;
        } else {
            self.curve_feedback = Some((false, "该调整会破坏升温/降温阈值或占空比约束".to_owned()));
        }
        cx.notify();
    }

    fn save_curves(&mut self, cx: &mut Context<Self>) {
        match self.curves.save_default() {
            Ok(path) => {
                self.curve_feedback = Some((true, format!("已保存到 {}", path.display())));
            }
            Err(error) => self.curve_feedback = Some((false, error)),
        }
        cx.notify();
    }

    fn load_curves(&mut self, cx: &mut Context<Self>) {
        match Curves::load_default() {
            Ok(Some(curves)) => {
                self.curves = curves;
                self.curve_feedback = Some((true, "已载入本地自定义曲线".to_owned()));
            }
            Ok(None) => {
                self.curve_feedback = Some((false, "尚无保存的自定义曲线".to_owned()));
            }
            Err(error) => self.curve_feedback = Some((false, error)),
        }
        cx.notify();
    }

    fn status_chip(&self) -> Div {
        if self.backend.is_mock() {
            return pill("演示模式 · 不写硬件", AMBER, AMBER);
        }
        if matches!(self.flow.phase(), WritePhase::Unverified { .. }) {
            return pill("写入未验证", AMBER, AMBER);
        }
        if matches!(self.flow.phase(), WritePhase::Mismatch { .. }) {
            return pill("状态不匹配", ROSE, ROSE);
        }
        if let Some(error) = &self.last_attempt_error {
            let text = if self.snapshot().is_some() {
                "读取失败 · 上次数据"
            } else {
                "连接不可用"
            };
            let _ = error;
            return pill(text, ROSE, ROSE);
        }
        let stale = self
            .last_success
            .is_none_or(|instant| instant.elapsed() > Duration::from_secs(12));
        if stale {
            pill("数据已过期", AMBER, AMBER)
        } else if self.refreshing {
            pill("刷新中", CYAN, CYAN)
        } else {
            pill("实时连接", MINT, MINT)
        }
    }

    fn updated_text(&self) -> String {
        match self.last_success {
            Some(instant) => format!("{:.0} 秒前更新", instant.elapsed().as_secs_f32()),
            None => "等待首次读取".to_owned(),
        }
    }

    fn page_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = self.page;
        h_flex()
            .justify_between()
            .items_start()
            .gap_4()
            .px_6()
            .py_4()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                v_flex()
                    .gap_1()
                    .min_w(px(0.0))
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(icon(page.icon(), page.accent(), 20.0))
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(page.title()),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .child(page.subtitle()),
                    ),
            )
            .child(
                v_flex()
                    .items_end()
                    .gap_2()
                    .child(self.status_chip())
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(DIM))
                                    .child(self.updated_text()),
                            )
                            .child(
                                Button::new("refresh-now")
                                    .small()
                                    .ghost()
                                    .icon(IconName::RefreshCw)
                                    .label("刷新")
                                    .disabled(self.refreshing || self.locked())
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh_now(cx))),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let nav = v_flex().gap_1().children(Page::ALL.into_iter().map(|page| {
            let active = self.page == page;
            let accent = page.accent();
            h_flex()
                .id(format!("nav-{}", page.label()))
                .gap_3()
                .items_center()
                .px_3()
                .py_2p5()
                .rounded_xl()
                .cursor_pointer()
                .bg(if active {
                    rgb(accent).alpha(0.13)
                } else {
                    rgb(SIDEBAR)
                })
                .hover(|style| style.bg(rgb(SURFACE_HI)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.curve_drag = None;
                    this.page = page;
                    cx.notify();
                }))
                .child(div().w(px(3.0)).h(px(18.0)).rounded_full().bg(if active {
                    rgb(accent)
                } else {
                    rgb(SIDEBAR)
                }))
                .child(icon(page.icon(), if active { accent } else { MUTED }, 16.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { rgb(TEXT) } else { rgb(MUTED) })
                        .child(page.label()),
                )
                .into_any_element()
        }));

        v_flex()
            .w(px(232.0))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(BORDER))
            .px_3()
            .py_5()
            .gap_6()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .px_2()
                    .child(
                        div()
                            .size(px(38.0))
                            .rounded_xl()
                            .bg(rgb(CYAN).alpha(0.14))
                            .border_1()
                            .border_color(rgb(CYAN).alpha(0.35))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child("GM"),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child("GM6BG0Q"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child("蛟龙 16K · 控制中心"),
                            ),
                    ),
            )
            .child(div().px_2().child(nav))
            .child(div().flex_grow_1())
            .child(
                v_flex()
                    .mx_1()
                    .p_3()
                    .gap_2()
                    .rounded_xl()
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().size(px(7.0)).rounded_full().bg(
                                if self.backend.is_mock() {
                                    rgb(AMBER)
                                } else {
                                    rgb(MINT)
                                },
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child(if self.backend.is_mock() {
                                        "演示数据源"
                                    } else {
                                        "只读连接"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .child(if self.backend.is_mock() {
                                "演示数据只保存在内存"
                            } else {
                                "读取只读 · 写入需确认"
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .child(if self.backend.is_mock() {
                                "不会修改硬件"
                            } else {
                                "写入由系统授权"
                            }),
                    ),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// Small visual helpers
// ---------------------------------------------------------------------------

fn card() -> Div {
    v_flex()
        .min_w(px(0.0))
        .p_5()
        .gap_3()
        .rounded_2xl()
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(BORDER))
}

fn pill(text: impl Into<SharedString>, fg: u32, bg: u32) -> Div {
    h_flex()
        .gap_1p5()
        .items_center()
        .px_2p5()
        .py_1()
        .rounded_full()
        .bg(rgb(bg).alpha(0.14))
        .border_1()
        .border_color(rgb(bg).alpha(0.32))
        .child(div().size(px(6.0)).rounded_full().bg(rgb(fg)))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(fg))
                .child(text.into()),
        )
}

fn icon(name: IconName, color: u32, size: f32) -> Icon {
    Icon::new(name).with_size(px(size)).text_color(rgb(color))
}

fn section_heading(title: impl Into<SharedString>, hint: impl Into<SharedString>) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(title.into()),
        )
        .child(div().text_xs().text_color(rgb(MUTED)).child(hint.into()))
}

fn kv_row(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    h_flex()
        .justify_between()
        .items_center()
        .gap_3()
        .py_1p5()
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(label.into()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .text_right()
                .child(value.into()),
        )
}

fn metric(label: &'static str, value: String, color: u32) -> Div {
    v_flex()
        .flex_1()
        .min_w(px(110.0))
        .gap_1()
        .p_3()
        .rounded_xl()
        .bg(rgb(SURFACE_HI))
        .border_1()
        .border_color(rgb(BORDER))
        .child(div().text_xs().text_color(rgb(MUTED)).child(label))
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .child(value),
        )
}

fn bar(value: f32, color: u32) -> Div {
    div()
        .h(px(6.0))
        .w_full()
        .rounded_full()
        .bg(rgb(0x1d2a42))
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(value.clamp(0.0, 1.0)))
                .rounded_full()
                .bg(rgb(color)),
        )
}

fn temp_panel(
    title: &'static str,
    subtitle: &'static str,
    temperature: Option<f32>,
    rpm: Option<u32>,
    color: u32,
    icon_name: IconName,
) -> Div {
    let temp = temperature.unwrap_or(0.0);
    v_flex()
        .flex_1()
        .min_w(px(248.0))
        .p_4()
        .gap_3()
        .rounded_2xl()
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(color).alpha(0.32))
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(icon(icon_name, color, 18.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT))
                                .child(title),
                        ),
                )
                .child(pill(subtitle, color, color)),
        )
        .child(
            h_flex()
                .items_baseline()
                .gap_1()
                .child(
                    div()
                        .text_size(px(46.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(color))
                        .child(if temperature.is_some() {
                            format!("{temp:.0}")
                        } else {
                            "—".to_owned()
                        }),
                )
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(MUTED))
                        .child("°C"),
                ),
        )
        .child(bar(temp / 100.0, color))
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(div().text_xs().text_color(rgb(MUTED)).child("风扇转速"))
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(match rpm {
                            Some(rpm) => format!("{rpm} RPM"),
                            None => "不可用".to_owned(),
                        }),
                ),
        )
}

fn chart_card(title: &'static str, hint: String, chart: AnyElement) -> Div {
    card()
        .flex_1()
        .min_w(px(280.0))
        .p_4()
        .child(section_heading(title, hint))
        .child(chart)
}

fn series_values(
    history: &VecDeque<Sample>,
    pick: impl Fn(&Sample) -> Option<f32>,
) -> Vec<Option<f32>> {
    history.iter().map(pick).collect()
}

fn sample_count_hint(count: usize) -> String {
    match count {
        0 => "暂无样本；刷新成功后显示真实数据".to_owned(),
        1 => "当前只有 1 个样本；横轴按刷新序号".to_owned(),
        _ => format!("最近 {count} 次刷新 · 横轴按刷新序号 · 无读数时留空"),
    }
}

fn shorten_tail(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        text.to_owned()
    } else {
        let tail: String = text.chars().skip(count - max + 1).collect();
        format!("…{tail}")
    }
}

/// Keep long executable paths from pushing values past the right edge. The
/// complete path stays available in `--check` output.
fn compact_path(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with("mock") || !trimmed.contains('/') {
        return shorten_tail(trimmed, 40);
    }
    let base = trimmed
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(trimmed);
    let base = shorten_tail(base, 28);
    if base.starts_with('…') {
        base
    } else {
        format!("…/{base}")
    }
}

fn action_message(action: Action, message: &str) -> String {
    let summary = action.summary();
    let message = message.trim();
    if message.is_empty() {
        summary
    } else if message.contains(&summary) {
        message.to_owned()
    } else {
        format!("{summary} · {message}")
    }
}

fn tdp_value(value: u32) -> String {
    if value == 0 {
        "默认".to_owned()
    } else {
        format!("{value} W")
    }
}

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------

impl CenterApp {
    fn page_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = self.snapshot();
        let cpu_temp = snapshot.map(|s| s.sensors.cpu_temp_c as f32);
        let gpu_temp = snapshot.map(|s| s.sensors.gpu_temp_c as f32);
        let cpu_rpm = snapshot.map(|s| s.sensors.cpu_rpm);
        let gpu_rpm = snapshot.map(|s| s.sensors.gpu_rpm);
        let current_mode = snapshot.map(|s| s.status.ec_mode).unwrap_or(Mode::Office);
        let uefi_mode = snapshot.and_then(|s| s.status.uefi_mode);
        let locked = self.locked();

        let mode_panel = v_flex()
            .flex_1()
            .min_w(px(260.0))
            .p_4()
            .gap_3()
            .rounded_2xl()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .child(section_heading("性能档位", "切换前会先确认"))
            .child(h_flex().gap_2().children(Mode::ALL.into_iter().map(|mode| {
                let active = mode == current_mode;
                let accent = match mode {
                    Mode::Office => CYAN,
                    Mode::Balance => MINT,
                    Mode::Turbo => AMBER,
                };
                v_flex()
                    .id(format!("overview-mode-{}", mode.cli()))
                    .flex_1()
                    .items_center()
                    .gap_1()
                    .py_3()
                    .rounded_xl()
                    .cursor_pointer()
                    .bg(if active {
                        rgb(accent).alpha(0.16)
                    } else {
                        rgb(SURFACE_HI)
                    })
                    .border_1()
                    .border_color(if active {
                        rgb(accent).alpha(0.55)
                    } else {
                        rgb(BORDER)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !locked {
                            this.stage(Action::SetMode(mode), cx);
                        }
                    }))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if active { rgb(accent) } else { rgb(MUTED) })
                            .child(mode.label()),
                    )
                    .child(div().text_xs().text_color(rgb(DIM)).child(mode.cli()))
                    .into_any_element()
            })))
            .child(
                v_flex()
                    .gap_0p5()
                    .child(kv_row("当前档位", current_mode.label()))
                    .child(kv_row(
                        "UEFI 记录",
                        uefi_mode.map(Mode::label).unwrap_or("未知"),
                    ))
                    .child(kv_row(
                        "写入方式",
                        if self.backend.is_mock() {
                            "演示 · 不改硬件"
                        } else {
                            "确认后执行"
                        },
                    )),
            );

        let cpu_values = series_values(&self.history, |sample| sample.cpu_temp);
        let gpu_values = series_values(&self.history, |sample| sample.gpu_temp);
        let temp_chart = TimeChart::new(
            vec![
                Series::new("CPU", CYAN, cpu_values),
                Series::new("GPU", LAVENDER, gpu_values),
            ],
            0.0,
            110.0,
            "°",
        )
        .height(136.0)
        .render()
        .into_any_element();

        let temp_chart_hint = if self.backend.is_mock() {
            "演示数据 · 仅内存模拟".to_owned()
        } else {
            sample_count_hint(self.history.len())
        };

        let power_values = series_values(&self.history, |sample| sample.gpu_watt);
        let observed_max = power_values
            .iter()
            .flatten()
            .fold(140.0_f32, |max, value| max.max(*value));
        let power_max = ((observed_max / 50.0).ceil() * 50.0).max(160.0);
        let power_chart = TimeChart::new(
            vec![Series::new("GPU 功耗", MINT, power_values)],
            0.0,
            power_max,
            " W",
        )
        .height(136.0)
        .render()
        .into_any_element();

        let boost = snapshot.map(|s| &s.boost);
        let gpu = boost.and_then(|boost| boost.gpus.first());
        let powerd = boost.map(|boost| &boost.powerd);
        let draw = gpu.and_then(|gpu| gpu.draw_w);
        let limit = gpu.and_then(|gpu| gpu.limit_w);
        let default = gpu.and_then(|gpu| gpu.default_w);
        let max = gpu.and_then(|gpu| gpu.max_w);
        let util = gpu.and_then(|gpu| gpu.util_percent);
        let dynamic = boost
            .map(|boost| boost.dynamic_boost.clone())
            .unwrap_or_else(|| "不可用".to_owned());
        let boost_state = boost
            .map(|boost| boost.boost_state.clone())
            .unwrap_or_else(|| "不可用".to_owned());
        let ac = snapshot
            .and_then(|snapshot| snapshot.gpu.ac_online)
            .map(|online| if online { "已接通" } else { "电池供电" })
            .unwrap_or("未知");

        let boost_card = card()
            .child(
                h_flex()
                    .justify_between()
                    .items_start()
                    .child(section_heading(
                        "显卡与 Dynamic Boost",
                        "只读信息，不会修改显卡设置",
                    ))
                    .child(pill(
                        if dynamic == "Supported" || dynamic.contains("支持") {
                            "驱动报告支持"
                        } else {
                            "支持状态待核对"
                        },
                        MINT,
                        MINT,
                    )),
            )
            .child(
                h_flex().flex_wrap().gap_3().children([
                    metric(
                        "当前功耗",
                        draw.map(|value| format!("{value:.2} W"))
                            .unwrap_or_else(|| "不可用".to_owned()),
                        MINT,
                    ),
                    metric(
                        "当前上限",
                        limit
                            .map(|value| format!("{value:.0} W"))
                            .unwrap_or_else(|| "未知".to_owned()),
                        AMBER,
                    ),
                    metric(
                        "默认上限",
                        default
                            .map(|value| format!("{value:.0} W"))
                            .unwrap_or_else(|| "未知".to_owned()),
                        CYAN,
                    ),
                    metric(
                        "最大上限",
                        max.map(|value| format!("{value:.0} W"))
                            .unwrap_or_else(|| "未知".to_owned()),
                        LAVENDER,
                    ),
                    metric(
                        "GPU 利用率",
                        util.map(|value| format!("{value:.0}%"))
                            .unwrap_or_else(|| "不可用".to_owned()),
                        CYAN,
                    ),
                ]),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(div().text_xs().text_color(rgb(MUTED)).child("利用率"))
                            .child(
                                div().text_xs().text_color(rgb(DIM)).child(
                                    util.map(|value| format!("{value:.0}%"))
                                        .unwrap_or_else(|| "—".to_owned()),
                                ),
                            ),
                    )
                    .child(bar(util.unwrap_or(0.0) as f32 / 100.0, MINT)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_8()
                    .gap_y_1()
                    .child(kv_row("Dynamic Boost", dynamic))
                    .child(kv_row("采样状态", boost_state))
                    .child(kv_row("交流电源", ac))
                    .child(kv_row(
                        "nvidia-powerd",
                        powerd
                            .map(|powerd| {
                                format!(
                                    "{} · {} · {}",
                                    powerd.active, powerd.unit_file, powerd.load
                                )
                            })
                            .unwrap_or_else(|| "不可用".to_owned()),
                    )),
            );

        v_flex()
            .gap_5()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_4()
                    .child(temp_panel(
                        "CPU 处理器",
                        "Package",
                        cpu_temp,
                        cpu_rpm,
                        CYAN,
                        IconName::Cpu,
                    ))
                    .child(temp_panel(
                        "GPU 显卡",
                        "Discrete",
                        gpu_temp,
                        gpu_rpm,
                        LAVENDER,
                        IconName::Gpu,
                    ))
                    .child(mode_panel),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_4()
                    .child(chart_card("温度趋势", temp_chart_hint, temp_chart))
                    .child(chart_card(
                        "显卡功耗趋势",
                        if self.backend.is_mock() {
                            "演示数据 · 仅内存模拟".to_owned()
                        } else {
                            "没有功耗读数时留空".to_owned()
                        },
                        power_chart,
                    )),
            )
            .child(boost_card)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(icon(IconName::Info, DIM, 14.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .child(if self.backend.is_mock() {
                                "演示模式只修改内存状态，不会改动硬件。"
                            } else {
                                "每次更改都需要确认，完成后会重新读取状态。"
                            }),
                    ),
            )
            .into_any_element()
    }

    fn page_performance(&self, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = self.snapshot();
        let current_mode = snapshot.map(|s| s.status.ec_mode).unwrap_or(Mode::Office);
        let boost = snapshot.map(|s| s.status.boost).unwrap_or(false);
        let locked = self.locked();
        let cpu_raw = snapshot.map(|s| s.status.cpu_fan_raw);
        let gpu_raw = snapshot.map(|s| s.status.gpu_fan_raw);

        let mode_cards = h_flex()
            .flex_wrap()
            .gap_4()
            .children(Mode::ALL.into_iter().map(|mode| {
                let active = mode == current_mode;
                let accent = match mode {
                    Mode::Office => CYAN,
                    Mode::Balance => MINT,
                    Mode::Turbo => AMBER,
                };
                let description = match mode {
                    Mode::Office => "低功耗与安静优先，适合办公和影音。",
                    Mode::Balance => "性能与噪音平衡，适合日常游戏。",
                    Mode::Turbo => "释放更高功耗，风扇响应更积极。",
                };
                v_flex()
                    .id(format!("perf-mode-{}", mode.cli()))
                    .flex_1()
                    .min_w(px(218.0))
                    .p_5()
                    .gap_3()
                    .rounded_2xl()
                    .cursor_pointer()
                    .bg(if active {
                        rgb(accent).alpha(0.11)
                    } else {
                        rgb(SURFACE)
                    })
                    .border_1()
                    .border_color(if active {
                        rgb(accent).alpha(0.5)
                    } else {
                        rgb(BORDER)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !locked {
                            this.stage(Action::SetMode(mode), cx);
                        }
                    }))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(icon(IconName::Zap, accent, 18.0))
                            .child(if active {
                                pill("当前", accent, accent)
                            } else {
                                pill("切换", DIM, DIM)
                            }),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .child(mode.label()),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(description))
                    .into_any_element()
            }));

        let fan_card = card()
            .flex_1()
            .min_w(px(300.0))
            .child(section_heading(
                "风扇临时 Boost",
                "临时提高风扇转速，或恢复自动控制",
            ))
            .child(
                h_flex().gap_2().children([
                    Button::new("fan-auto")
                        .small()
                        .secondary()
                        .label("自动 Auto")
                        .disabled(locked || !boost)
                        .on_click(
                            cx.listener(|this, _, _, cx| this.stage(Action::SetBoost(false), cx)),
                        )
                        .into_any_element(),
                    Button::new("fan-boost")
                        .small()
                        .warning()
                        .label("临时 Boost")
                        .disabled(locked || boost)
                        .on_click(
                            cx.listener(|this, _, _, cx| this.stage(Action::SetBoost(true), cx)),
                        )
                        .into_any_element(),
                ]),
            )
            .child(
                v_flex()
                    .gap_0p5()
                    .child(kv_row(
                        "当前风扇模式",
                        if boost { "Boost 临时" } else { "自动 Auto" },
                    ))
                    .child(kv_row(
                        "CPU 风扇读数",
                        cpu_raw
                            .map(|value| format!("{value}"))
                            .unwrap_or_else(|| "—".to_owned()),
                    ))
                    .child(kv_row(
                        "GPU 风扇读数",
                        gpu_raw
                            .map(|value| format!("{value}"))
                            .unwrap_or_else(|| "—".to_owned()),
                    )),
            );

        let cpu = series_values(&self.history, |s| s.cpu_watt);
        let gpu = series_values(&self.history, |s| s.gpu_watt);
        let peak = cpu
            .iter()
            .chain(&gpu)
            .flatten()
            .copied()
            .fold(20_f32, f32::max);
        let graph = TimeChart::new(
            vec![
                Series::new("CPU 封装", CYAN, cpu),
                Series::new("GPU", LAVENDER, gpu),
            ],
            0.,
            (peak / 20.).ceil() * 20.,
            " W",
        )
        .height(116.)
        .render();

        let monitoring = self.power.monitoring();
        let monitor = card()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(section_heading(
                        "实时功耗",
                        if self.backend.is_mock() {
                            "演示数据，仅保存在内存"
                        } else {
                            "每约 4 秒刷新，缺失样本留空"
                        },
                    ))
                    .child(
                        Button::new("cpu-monitor")
                            .small()
                            .secondary()
                            .label(if monitoring {
                                "停止 CPU 采样"
                            } else {
                                "授权只读 CPU 采样"
                            })
                            .disabled(locked || self.backend.is_mock())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.locked() && !this.backend.is_mock() {
                                    this.power.toggle_monitor();
                                    this.power_reading = this.power.sample();
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(graph)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .whitespace_normal()
                    .child(if self.backend.is_mock() {
                        "演示模式不会请求授权".to_owned()
                    } else {
                        self.power_reading.detail.clone()
                    }),
            );

        let service = snapshot
            .map(|s| s.boost.powerd.active.as_str())
            .unwrap_or("unknown");
        let active = service == "active";
        let action = Action::DynamicBoost(!active);
        let db_ready = self.flow.power_ready(action);
        let telemetry = snapshot.and_then(|s| {
            if let [gpu] = s.boost.gpus.as_slice() {
                Some(gpu)
            } else {
                None
            }
        });
        let watts = |w: Option<f64>| {
            w.map(|v| format!("{v:.0} W"))
                .unwrap_or_else(|| "未知".into())
        };
        let dynamic = card()
            .flex_1()
            .min_w(px(320.))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(section_heading(
                        "NVIDIA Dynamic Boost",
                        "临时启停服务，不改变开机设置",
                    ))
                    .child(pill(
                        match service {
                            "active" => "运行中",
                            "inactive" => "已停止",
                            _ => service,
                        }
                        .to_owned(),
                        if active { MINT } else { MUTED },
                        MUTED,
                    )),
            )
            .child(kv_row(
                "GPU 当前上限",
                watts(telemetry.and_then(|g| g.limit_w)),
            ))
            .child(kv_row(
                "默认 / 最大上限",
                format!(
                    "{} / {}",
                    watts(telemetry.and_then(|g| g.default_w)),
                    watts(telemetry.and_then(|g| g.max_w))
                ),
            ))
            .child(kv_row(
                "驱动支持",
                snapshot
                    .map(|s| s.boost.dynamic_boost.clone())
                    .unwrap_or_else(|| "未知".into()),
            ))
            .child(
                Button::new("dynamic-boost")
                    .small()
                    .secondary()
                    .label(if active {
                        "停止 nvidia-powerd"
                    } else {
                        "启动 nvidia-powerd"
                    })
                    .disabled(locked || db_ready.is_err())
                    .on_click(cx.listener(move |this, _, _, cx| this.stage(action, cx))),
            )
            .child(
                div()
                    .text_xs()
                    .whitespace_normal()
                    .text_color(rgb(if db_ready.is_err() { AMBER } else { MUTED }))
                    .child(
                        db_ready
                            .err()
                            .unwrap_or("需结合负载观察实际功耗。服务运行并不代表已提升功耗。"),
                    ),
            );

        let limits = self.limits;
        let set = Action::SetLimits(limits);
        let apply = self.flow.power_ready(set);
        let release = self.flow.power_ready(Action::ReleaseLimits);
        let status = snapshot.map(|s| [s.status.pl1, s.status.pl2, s.status.pl4]);
        let values = status
            .map(|v| v.map(tdp_value).join(" / "))
            .unwrap_or_else(|| "未知".into());
        let tdp = card()
            .flex_1()
            .min_w(px(320.))
            .child(section_heading(
                "CPU 功耗覆盖",
                "PL1 持续限制，PL2 不低于 PL1。范围 35–80 W。",
            ))
            .child(kv_row("当前 PL1 / PL2 / PL4", values))
            .children(["PL1", "PL2"].into_iter().enumerate().map(|(i, label)| {
                let minus = limits.step(i, -1);
                let plus = limits.step(i, 1);
                let adjust = |this: &mut Self, next: Option<CpuLimits>, cx: &mut Context<Self>| {
                    if !this.locked()
                        && let Some(v) = next
                    {
                        this.limits = v;
                        cx.notify();
                    }
                };
                field_group(
                    label,
                    format!("{} W", limits.values()[i]),
                    if i == 0 { CYAN } else { MINT },
                    format!("pl-{i}-minus"),
                    format!("pl-{i}-plus"),
                    locked || minus.is_none(),
                    locked || plus.is_none(),
                    cx,
                    move |this, cx| adjust(this, minus, cx),
                    move |this, cx| adjust(this, plus, cx),
                )
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("apply-limits")
                            .small()
                            .primary()
                            .label("应用覆盖")
                            .disabled(locked || apply.is_err())
                            .on_click(cx.listener(move |this, _, _, cx| this.stage(set, cx))),
                    )
                    .child(
                        Button::new("release-limits")
                            .small()
                            .secondary()
                            .label("释放覆盖")
                            .disabled(locked || release.is_err())
                            .on_click(
                                cx.listener(|this, _, _, cx| this.stage(Action::ReleaseLimits, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .whitespace_normal()
                    .text_color(rgb(if apply.is_err() { AMBER } else { MUTED }))
                    .child(
                        apply
                            .err()
                            .unwrap_or("PL4 固定 100 W。短时功耗仍可能高于 PL1。"),
                    ),
            )
            .when(
                matches!(status, Some([35, 35, 215] | [80, 80, 215] | [95, 95, 215])),
                |card| {
                    card.child(
                        Button::new("reset-tdp")
                            .small()
                            .danger()
                            .label("清除旧版功耗覆盖")
                            .disabled(locked)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.stage(Action::ResetTdp, cx)),
                            ),
                    )
                },
            );
        v_flex()
            .gap_5()
            .child(mode_cards)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_4()
                    .child(tdp)
                    .child(dynamic),
            )
            .child(monitor)
            .child(fan_card)
            .into_any_element()
    }

    fn page_thermal(&self, cx: &mut Context<Self>) -> AnyElement {
        let channel = self.curve_channel;
        let accent = if channel == 0 { CYAN } else { LAVENDER };
        let snapshot = self.snapshot();
        let current_temp = snapshot.map(|snapshot| {
            if channel == 0 {
                snapshot.sensors.cpu_temp_c as f32
            } else {
                snapshot.sensors.gpu_temp_c as f32
            }
        });
        let rows = self.curves.rows(channel);
        let locked = self.locked();
        let chart = CurveChart {
            curves: self.curves,
            colors: [CYAN, LAVENDER],
            selected: channel,
        }
        .render(
            self.curve_drag.map(|d| d.handle),
            locked,
            cx.listener(Self::curve_gesture),
        );

        let tabs = h_flex()
            .gap_2()
            .children([0_usize, 1].into_iter().map(|index| {
                let active = index == channel;
                let color = if index == 0 { CYAN } else { LAVENDER };
                let label = if index == 0 {
                    "CPU 曲线"
                } else {
                    "GPU 曲线"
                };
                div()
                    .id(format!("curve-tab-{index}"))
                    .px_4()
                    .py_2()
                    .rounded_xl()
                    .cursor_pointer()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if active { rgb(color) } else { rgb(MUTED) })
                    .bg(if active {
                        rgb(color).alpha(0.14)
                    } else {
                        rgb(SURFACE_HI)
                    })
                    .border_1()
                    .border_color(if active {
                        rgb(color).alpha(0.45)
                    } else {
                        rgb(BORDER)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.curve_drag = None;
                        this.curve_channel = index;
                        this.curve_feedback = None;
                        cx.notify();
                    }))
                    .child(label)
                    .into_any_element()
            }));

        let editor_rows: Vec<AnyElement> =
            (0..4)
                .map(|row| {
                    let values = rows[row];
                    let rise_fixed = row == 0;
                    let duty_fixed = row == 3;
                    let channel_label = if self.curve_channel == 0 {
                        "CPU"
                    } else {
                        "GPU"
                    };
                    v_flex()
                        .gap_3()
                        .p_3()
                        .rounded_xl()
                        .bg(rgb(SURFACE_HI))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .size(px(22.0))
                                                .rounded_full()
                                                .bg(rgb(accent).alpha(0.16))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(rgb(accent))
                                                        .child(format!("{}", row + 1)),
                                                ),
                                        )
                                        .child(div().text_xs().text_color(rgb(MUTED)).child(
                                            if rise_fixed { "起始档" } else { "温度档" },
                                        )),
                                )
                                .child(div().text_xs().text_color(rgb(DIM)).child(format!(
                                    "回差 {}–{}°C · {channel_label} 通道",
                                    values[1], values[0]
                                ))),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_4()
                                .child(field_group(
                                    "升温",
                                    if rise_fixed {
                                        "0°C".to_owned()
                                    } else {
                                        format!("{}°C", values[0])
                                    },
                                    CYAN,
                                    format!("rise-dec-{row}"),
                                    format!("rise-inc-{row}"),
                                    locked || rise_fixed,
                                    locked || rise_fixed,
                                    cx,
                                    move |this, cx| this.curve_step(row, 0, -1, cx),
                                    move |this, cx| this.curve_step(row, 0, 1, cx),
                                ))
                                .child(field_group(
                                    "降温",
                                    if rise_fixed {
                                        "0°C".to_owned()
                                    } else {
                                        format!("{}°C", values[1])
                                    },
                                    MINT,
                                    format!("fall-dec-{row}"),
                                    format!("fall-inc-{row}"),
                                    locked || rise_fixed,
                                    locked || rise_fixed,
                                    cx,
                                    move |this, cx| this.curve_step(row, 1, -1, cx),
                                    move |this, cx| this.curve_step(row, 1, 1, cx),
                                ))
                                .child(field_group(
                                    "占空比",
                                    format!("{}%", values[2]),
                                    accent,
                                    format!("duty-dec-{row}"),
                                    format!("duty-inc-{row}"),
                                    locked || duty_fixed,
                                    locked || duty_fixed,
                                    cx,
                                    move |this, cx| this.curve_step(row, 2, -1, cx),
                                    move |this, cx| this.curve_step(row, 2, 1, cx),
                                )),
                        )
                        .into_any_element()
                })
                .collect();

        let preview = current_temp.and_then(|temp| {
            self.curves
                .preview(channel, temp)
                .map(|(rising, falling)| (temp, rising, falling))
        });

        let feedback = self.curve_feedback.as_ref().map(|(ok, message)| {
            let color = if *ok { MINT } else { ROSE };
            h_flex()
                .gap_2()
                .items_center()
                .px_3()
                .py_2()
                .rounded_xl()
                .bg(rgb(color).alpha(0.10))
                .border_1()
                .border_color(rgb(color).alpha(0.3))
                .child(icon(
                    if *ok { IconName::Check } else { IconName::Info },
                    color,
                    14.0,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(color))
                        .child(message.clone()),
                )
        });

        let trial = self.flow.trial_ready().and_then(|_| self.curves.trial());
        let hint = match trial {
            Err(reason) => reason,
            Ok(_) if self.backend.is_mock() => "演示模式，仅模拟确认和恢复流程",
            Ok(_) => "两路同时运行，结束后恢复自动调速。含准备和清表共约 1 分钟。",
        };
        v_flex()
            .gap_5()
            .child(
                card()
                    .child(h_flex().justify_between().items_center().gap_3()
                        .child(v_flex().flex_1().min_w(px(0.)).gap_1()
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child("双风扇限时试运行"))
                            .child(div().text_xs().whitespace_normal().text_color(rgb(if trial.is_ok() { MINT } else { MUTED })).child(hint)))
                        .child(Button::new("curve-preset").small().secondary().label("载入测试曲线")
                            .disabled(locked).on_click(cx.listener(|this,_,_,cx|{
                                this.curves=Curves::trial_preset();
                                this.curve_feedback=Some((true,"已载入两路 90% 起步的测试曲线，尚未保存或写入".into()));
                                cx.notify();
                            })))
                        .child(Button::new("curve-run").small().primary().label("试运行 9 秒")
                            .disabled(locked || trial.is_err()).on_click(cx.listener(|this,_,_,cx|{
                                if let Ok(pair)=this.curves.trial() {
                                    this.stage(Action::CurveTrial(pair),cx);
                                }
                            }))))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(
                        "保存只更新本地文件。试运行保留接管前的速度请求下限，CPU 达 87°C 或 GPU 达 70°C 时退出。"))
            )
            .child(
                card()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(section_heading(
                                "风扇曲线编辑器",
                                "拖动圆点，左右调温度 (°C)，上下调风扇转速 (%)。",
                            ))
                            .child(tabs),
                    )
                    .child(chart)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(preview.map(|(temp, rising, falling)| {
                                        format!(
                                            "{} {temp:.1}°C  ·  升温 {rising}%  /  降温 {falling}%", if channel == 0 { "CPU" } else { "GPU" }
                                        )
                                    }).unwrap_or_else(|| "等待温度读数后显示回差预览".to_owned())),
                            )
                            .child(
                                h_flex().gap_2()
                                    .child(
                                        Button::new("curve-load")
                                            .small()
                                            .secondary()
                                            .label("载入")
                                            .disabled(locked)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.load_curves(cx)
                                            })),
                                    )
                                    .child(
                                        Button::new("curve-save")
                                            .small()
                                            .primary()
                                            .label("保存")
                                            .disabled(locked)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_curves(cx)
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(
                card().child(section_heading(
                    if channel == 0 { "CPU 档位微调" } else { "GPU 档位微调" },
                    "可单独微调降温阈值。转速百分比为控制占空比，实际转速以 RPM 为准。",
                ))
                    .child(v_flex().gap_2().children(editor_rows)),
            )
            .child(feedback.unwrap_or_else(|| div().h(px(0.0))))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(icon(IconName::Info, DIM, 14.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .child("曲线不会自动应用。诊断页可查看配置文件位置。"),
                    ),
            )
            .into_any_element()
    }

    fn toggle_preview(&mut self, effect: Effect, cx: &mut Context<Self>) {
        if self.preview.take().is_some() {
            cx.notify();
            return;
        }
        let start = Instant::now();
        self.preview = Some((effect, start));
        cx.notify();
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if weak
                    .update(cx, |this, cx| {
                        if this.preview != Some((effect, start)) {
                            return false;
                        }
                        let running = start.elapsed().as_secs() < u64::from(effect.seconds())
                            && this.page == Page::Lighting;
                        if !running {
                            this.preview = None;
                        }
                        cx.notify();
                        running
                    })
                    .ok()
                    != Some(true)
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn page_lighting(&self, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = self.snapshot();
        let locked = self.locked();
        let current_brightness = snapshot
            .map(|snapshot| snapshot.status.brightness.get())
            .unwrap_or(0);
        let brightness = self.pending_brightness.unwrap_or(current_brightness);
        let selection = self.pending_rgb.or(self.last_applied_rgb);
        let selected_rgb =
            selection.unwrap_or_else(|| RgbColor::new(0x22d3ee).expect("valid default"));
        let last_applied = self.last_applied_rgb;

        let preview = self.preview.is_some();
        let selected_rgb = self
            .preview
            .and_then(|(e, start)| RgbColor::new(e.frame(start.elapsed().as_millis() as u64)).ok())
            .unwrap_or(selected_rgb);
        let keyboard = keyboard_visual(selected_rgb, if preview { 4 } else { brightness });

        let brightness_buttons = h_flex().gap_2().children((0..=4_u8).map(|level| {
            let active = level == brightness;
            div()
                .id(format!("brightness-{level}"))
                .flex_1()
                .py_2p5()
                .rounded_xl()
                .cursor_pointer()
                .text_center()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if active { rgb(CYAN) } else { rgb(MUTED) })
                .bg(if active {
                    rgb(CYAN).alpha(0.14)
                } else {
                    rgb(SURFACE_HI)
                })
                .border_1()
                .border_color(if active {
                    rgb(CYAN).alpha(0.45)
                } else {
                    rgb(BORDER)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !locked {
                        if let Ok(level) = Brightness::new(level) {
                            this.stage(Action::SetBrightness(level), cx);
                        }
                    }
                }))
                .child(format!("{level}"))
                .into_any_element()
        }));

        let swatches = [
            ("青空", 0x22d3ee),
            ("薄荷", 0x34d399),
            ("薰衣草", 0xa78bfa),
            ("琥珀", 0xfbbf24),
            ("玫瑰", 0xfb7185),
            ("电蓝", 0x60a5fa),
            ("纯白", 0xf8fafc),
            ("暖橙", 0xfb923c),
        ];
        let pattern = self.effect_pattern;
        let [base, second] = self.effect_colors;
        let effect = Effect::new(pattern, base, second, 24);
        let ready = current_brightness > 0 && snapshot.is_some_and(|s| !s.status.manual_active);
        let hint = if effect.is_none() {
            "渐变需要两种不同的颜色"
        } else if !ready {
            "仅可预览 · 请开启背光并退出手动风扇"
        } else {
            "单区同步 · 12 秒一轮 · 正常结束回到基色"
        };
        let colors = |index: usize| {
            h_flex()
                .items_center()
                .gap_2()
                .child(div().text_xs().text_color(rgb(MUTED)).child(if index == 0 {
                    "基色"
                } else {
                    "渐变至"
                }))
                .children(swatches.into_iter().map(|(_, color)| {
                    div()
                        .id(format!("effect-{index}-{color:x}"))
                        .size(px(19.))
                        .rounded_full()
                        .bg(rgb(color))
                        .border_2()
                        .border_color(rgb(if color == self.effect_colors[index] {
                            TEXT
                        } else {
                            BORDER
                        }))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.locked() {
                                this.preview = None;
                                this.effect_colors[index] = color;
                                cx.notify();
                            }
                        }))
                }))
        };
        let effects = card()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(section_heading("动态灯效", hint))
                    .child(h_flex().gap_2().children(
                        [Pattern::Breathe, Pattern::Fade, Pattern::Cycle].map(|kind| {
                            let button = Button::new(kind.name())
                                .small()
                                .label(kind.label())
                                .disabled(locked);
                            (if pattern == kind {
                                button.primary()
                            } else {
                                button.secondary()
                            })
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.preview = None;
                                    this.effect_pattern = kind;
                                    cx.notify();
                                },
                            ))
                        }),
                    )),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .justify_between()
                    .items_center()
                    .child(
                        v_flex()
                            .gap_2()
                            .child(colors(0))
                            .when(pattern == Pattern::Fade, |v| v.child(colors(1))),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("preview-effect")
                                    .small()
                                    .secondary()
                                    .disabled(locked || effect.is_none())
                                    .label(if preview { "停止预览" } else { "仅预览" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(e) = effect {
                                            this.toggle_preview(e, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("apply-effect")
                                    .small()
                                    .primary()
                                    .disabled(locked || !ready || effect.is_none())
                                    .label("运行 24 秒")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(e) = effect {
                                            this.stage(Action::RgbEffect(e), cx);
                                        }
                                    })),
                            ),
                    ),
            );
        let swatch_row = h_flex()
            .flex_wrap()
            .gap_3()
            .children(swatches.into_iter().map(|(name, value)| {
                let color = RgbColor::new(value).expect("valid swatch");
                let selected = selection == Some(color);
                v_flex()
                    .id(format!("swatch-{value:06x}"))
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !locked {
                            this.stage(Action::SetRgb(color), cx);
                        }
                    }))
                    .child(
                        div()
                            .size(px(38.0))
                            .rounded_full()
                            .bg(rgb(value))
                            .border_2()
                            .border_color(if selected { rgb(TEXT) } else { rgb(BORDER) })
                            .shadow_lg(),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if selected { rgb(TEXT) } else { rgb(MUTED) })
                            .child(name),
                    )
                    .into_any_element()
            }));

        v_flex()
            .gap_5()
            .child(
                card()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_start()
                            .child(section_heading(
                                "键盘灯效预览",
                                "亮度和颜色调整后都需要确认",
                            ))
                            .child(pill(
                                format!("预览 #{}", selected_rgb.hex()),
                                LAVENDER,
                                LAVENDER,
                            )),
                    )
                    .child(keyboard),
            )
            .child(effects)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_4()
                    .child(
                        card()
                            .flex_1()
                            .min_w(px(300.0))
                            .child(section_heading("背光亮度", "0 表示关闭，4 为最亮"))
                            .child(brightness_buttons)
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(kv_row(
                                        "实际读数",
                                        if snapshot.is_some() {
                                            format!("{current_brightness} 级")
                                        } else {
                                            "不可用".to_owned()
                                        },
                                    ))
                                    .child(kv_row("待确认", format!("{brightness} 级"))),
                            ),
                    )
                    .child(
                        card()
                            .flex_1()
                            .min_w(px(300.0))
                            .child(section_heading(
                                "命名色板",
                                if self.backend.is_mock() {
                                    "演示模式 · 只保存在内存"
                                } else {
                                    "调整后需确认，由系统执行"
                                },
                            ))
                            .child(swatch_row),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .p_4()
                    .rounded_2xl()
                    .bg(rgb(AMBER).alpha(0.07))
                    .border_1()
                    .border_color(rgb(AMBER).alpha(0.24))
                    .child(icon(IconName::Info, AMBER, 16.0))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(AMBER))
                                    .child("颜色仅作预览"),
                            )
                            .child(div().text_xs().text_color(rgb(MUTED)).child(
                                match last_applied {
                                    Some(color) => format!(
                                        "键盘颜色无法读取，这里显示上次成功设置的颜色 #{}。",
                                        color.hex()
                                    ),
                                    None => {
                                        "键盘颜色无法读取；设置成功后会显示上次颜色。".to_owned()
                                    }
                                },
                            )),
                    ),
            )
            .into_any_element()
    }

    fn page_system(&self, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = self.snapshot();
        let locked = self.locked();
        let charge = snapshot
            .map(|snapshot| snapshot.status.charge)
            .unwrap_or(ChargeProfile::HighCapacity);
        let ac_online = snapshot.and_then(|snapshot| snapshot.gpu.ac_online);
        let fn_lock = snapshot
            .map(|snapshot| snapshot.status.fn_lock)
            .unwrap_or(false);
        let usb = snapshot
            .map(|snapshot| snapshot.status.usb_powershare)
            .unwrap_or(false);
        let ac_boot = snapshot
            .map(|snapshot| snapshot.status.ac_auto_boot)
            .unwrap_or(false);
        let powerd = snapshot.map(|snapshot| &snapshot.boost.powerd);

        let saved = snapshot.and_then(|s| s.mux_saved);
        let target = saved != Some(true);
        let ready = self.flow.mux_ready(target);
        let mux = card()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(section_heading(
                        "独显直连 · 实验功能",
                        "保存的是下次启动模式。内屏连接与启用状态见下方。",
                    ))
                    .child(
                        Button::new("mux-switch")
                            .small()
                            .danger()
                            .label(match saved {
                                Some(true) => "切换到混合模式",
                                Some(false) => "切换到独显直连",
                                None => "不可切换",
                            })
                            .disabled(locked || ready.is_err())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.stage(Action::SetMux(target), cx)
                            })),
                    ),
            )
            .child(kv_row(
                "BIOS 保存值",
                match saved {
                    Some(true) => "NVIDIA 独显直连",
                    Some(false) => "MSHybrid 混合模式",
                    None => "未知",
                },
            ))
            .child(
                div()
                    .text_xs()
                    .whitespace_normal()
                    .text_color(rgb(AMBER))
                    .child(ready.err().unwrap_or(
                    "写入前复核本机 BIOS 对照并备份。请确保能进入 BIOS 恢复，保存后需手动重启。",
                )),
            );
        let charge_cards =
            h_flex()
                .flex_wrap()
                .gap_4()
                .children(ChargeProfile::ALL.into_iter().map(|profile| {
                    let active = profile == charge;
                    let description = match profile {
                        ChargeProfile::HighCapacity => "优先充满，适合经常插电使用。",
                        ChargeProfile::Balanced => "兼顾容量与循环寿命。",
                        ChargeProfile::Stationary => "限制在较低电量，适合长期固定供电。",
                    };
                    v_flex()
                        .id(format!("charge-{}", profile.cli()))
                        .flex_1()
                        .min_w(px(210.0))
                        .p_4()
                        .gap_2()
                        .rounded_2xl()
                        .cursor_pointer()
                        .bg(if active {
                            rgb(CYAN).alpha(0.11)
                        } else {
                            rgb(SURFACE)
                        })
                        .border_1()
                        .border_color(if active {
                            rgb(CYAN).alpha(0.48)
                        } else {
                            rgb(BORDER)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !locked {
                                this.stage(Action::SetCharge(profile), cx);
                            }
                        }))
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(icon(IconName::Battery, CYAN, 17.0))
                                .child(if active {
                                    pill("当前", CYAN, CYAN)
                                } else {
                                    pill("切换", DIM, DIM)
                                }),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT))
                                .child(profile.label()),
                        )
                        .child(div().text_xs().text_color(rgb(MUTED)).child(description))
                        .into_any_element()
                }));

        let toggles = v_flex()
            .gap_2()
            .child(toggle_row(
                "Fn 锁",
                "Fn-Lock",
                fn_lock,
                locked,
                IconName::Keyboard,
                cx,
                move |this, cx| this.stage(Action::SetFnLock(!fn_lock), cx),
            ))
            .child(toggle_row(
                "插电自动开机",
                "AC Auto Boot",
                ac_boot,
                locked,
                IconName::Plug,
                cx,
                move |this, cx| this.stage(Action::SetAcAutoBoot(!ac_boot), cx),
            ))
            .child(toggle_row(
                "USB 关机供电",
                "USB PowerShare",
                usb,
                locked,
                IconName::Usb,
                cx,
                move |this, cx| this.stage(Action::SetUsbPowerShare(!usb), cx),
            ));

        let panels = snapshot
            .map(|snapshot| snapshot.gpu.panels.clone())
            .unwrap_or_default();

        v_flex()
            .gap_5()
            .child(mux)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_4()
                    .child(
                        card()
                            .flex_1()
                            .min_w(px(320.0))
                            .child(section_heading("充电策略", "切换后会重新读取状态"))
                            .child(charge_cards),
                    )
                    .child(
                        card()
                            .w(px(300.0))
                            .child(section_heading("交流电源", "只读状态"))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_center()
                                    .child(icon(IconName::Plug, MINT, 28.0))
                                    .child(
                                        v_flex()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_2xl()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(TEXT))
                                                    .child(match ac_online {
                                                        Some(true) => "已接通",
                                                        Some(false) => "电池供电",
                                                        None => "未知",
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(MUTED))
                                                    .child("只读状态"),
                                            ),
                                    ),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_4()
                    .child(
                        card()
                            .flex_1()
                            .min_w(px(330.0))
                            .child(section_heading("功能开关", "每次更改都需要确认"))
                            .child(toggles),
                    )
                    .child(
                        card()
                            .flex_1()
                            .min_w(px(330.0))
                            .child(section_heading("GPU 面板", "只读信息"))
                            .child(if panels.is_empty() {
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child("不可用或没有面板信息")
                                    .into_any_element()
                            } else {
                                v_flex()
                                    .gap_2()
                                    .children(panels.into_iter().map(|panel| {
                                        h_flex()
                                            .justify_between()
                                            .items_center()
                                            .p_3()
                                            .rounded_xl()
                                            .bg(rgb(SURFACE_HI))
                                            .child(
                                                v_flex()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(rgb(TEXT))
                                                            .child(panel.name),
                                                    )
                                                    .child(
                                                        div().text_xs().text_color(rgb(DIM)).child(
                                                            format!(
                                                                "{} · vendor {}",
                                                                panel.owner,
                                                                panel
                                                                    .vendor
                                                                    .map(|vendor| format!(
                                                                        "0x{vendor:04x}"
                                                                    ))
                                                                    .unwrap_or_else(
                                                                        || "unknown".to_owned()
                                                                    )
                                                            ),
                                                        ),
                                                    ),
                                            )
                                            .child(pill(
                                                match panel.enabled {
                                                    Some(true) => "已启用",
                                                    Some(false) => "未启用",
                                                    None => "未知",
                                                },
                                                if panel.enabled == Some(true) {
                                                    MINT
                                                } else {
                                                    DIM
                                                },
                                                if panel.enabled == Some(true) {
                                                    MINT
                                                } else {
                                                    DIM
                                                },
                                            ))
                                            .into_any_element()
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .p_4()
                    .rounded_2xl()
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(icon(IconName::Shield, MINT, 16.0))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                            "nvidia-powerd  {}  ·  可在性能页临时启停。",
                            powerd
                                .map(|powerd| format!(
                                    "{} / {} / {}",
                                    powerd.active, powerd.unit_file, powerd.load
                                ))
                                .unwrap_or_else(|| "不可用".to_owned())
                        ))),
            )
            .into_any_element()
    }

    fn page_diagnostics(&self, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = self.snapshot();
        let power_color = if self.power_reading.watts.is_some() {
            MINT
        } else {
            AMBER
        };
        let error = self
            .last_attempt_error
            .clone()
            .or_else(|| self.flow.last_error().map(str::to_owned));

        let status_card = card()
            .flex_1()
            .min_w(px(330.0))
            .child(section_heading("CPU 封装功耗", "AMD CPU · 内核 RAPL 采样"))
            .child(
                h_flex()
                    .items_baseline()
                    .gap_2()
                    .child(
                        div()
                            .text_3xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(power_color))
                            .child(self.power_reading.display_watts()),
                    )
                    .child(pill(
                        if self.power_reading.watts.is_some() {
                            "可用"
                        } else {
                            "不可用"
                        },
                        power_color,
                        power_color,
                    )),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(self.power_reading.detail.clone()),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_xs()
                    .text_color(rgb(DIM))
                    .child("RAPL 计数器默认只允许 root 读取。可在性能页授权只读采样。"),
            )
            .child(
                Button::new("diag-refresh")
                    .small()
                    .secondary()
                    .icon(IconName::RefreshCw)
                    .label("立即刷新")
                    .disabled(self.refreshing || self.locked())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_now(cx))),
            );

        let connection_card = card()
            .flex_1()
            .min_w(px(330.0))
            .child(section_heading("连接状态", "读取与写入分开处理"))
            .child(
                v_flex()
                    .gap_0p5()
                    .child(kv_row(
                        "读取程序",
                        compact_path(&self.backend.cli_description()),
                    ))
                    .child(kv_row(
                        "模式",
                        if self.backend.is_mock() {
                            "演示（GM6BG0Q_MOCK=1）"
                        } else {
                            "实机只读"
                        },
                    ))
                    .child(kv_row(
                        "刷新间隔",
                        format!("{:.0} 秒", REFRESH_INTERVAL.as_secs_f32()),
                    ))
                    .child(kv_row("历史采样", format!("{} 条", self.history.len())))
                    .child(kv_row("写入状态", phase_label(self.flow.phase())))
                    .child(kv_row(
                        "曲线文件",
                        Curves::config_path()
                            .map(|path| compact_path(&path.display().to_string()))
                            .unwrap_or_else(|| {
                                "不可用（未设置 XDG_CONFIG_HOME / HOME）".to_owned()
                            }),
                    )),
            );

        let snapshot_card = card()
            .child(section_heading("解析快照", "从 CLI 输出解析的字段"))
            .child(match snapshot {
                Some(snapshot) => h_flex()
                    .flex_wrap()
                    .gap_x_8()
                    .gap_y_1()
                    .child(kv_row("EC 档位", snapshot.status.ec_mode.label()))
                    .child(kv_row(
                        "UEFI 档位",
                        snapshot.status.uefi_mode.map(Mode::label).unwrap_or("未知"),
                    ))
                    .child(kv_row(
                        "mode_byte",
                        format!("0x{:02x}", snapshot.status.mode_byte),
                    ))
                    .child(kv_row(
                        "boost 位",
                        if snapshot.status.boost { "1" } else { "0" },
                    ))
                    .child(kv_row("充电策略", snapshot.status.charge.label()))
                    .child(kv_row(
                        "亮度",
                        format!("{} 级", snapshot.status.brightness.get()),
                    ))
                    .child(kv_row("Fn 锁", yes_no(snapshot.status.fn_lock)))
                    .child(kv_row(
                        "USB 关机供电",
                        yes_no(snapshot.status.usb_powershare),
                    ))
                    .child(kv_row("AC 自动开机", yes_no(snapshot.status.ac_auto_boot)))
                    .child(kv_row("手动风扇", yes_no(snapshot.status.manual_active)))
                    .child(kv_row(
                        "CPU 风扇原始值",
                        snapshot.status.cpu_fan_raw.to_string(),
                    ))
                    .child(kv_row(
                        "GPU 风扇原始值",
                        snapshot.status.gpu_fan_raw.to_string(),
                    ))
                    .child(kv_row(
                        "Dynamic Boost",
                        snapshot.boost.dynamic_boost.clone(),
                    ))
                    .child(kv_row(
                        "曲线档位",
                        format!(
                            "CPU {} / GPU {}",
                            snapshot.curve.cpu.len(),
                            snapshot.curve.gpu.len()
                        ),
                    ))
                    .into_any_element(),
                None => div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("尚无可用快照")
                    .into_any_element(),
            });

        let cpu_power_values = series_values(&self.history, |sample| sample.cpu_watt);
        let observed_power = cpu_power_values
            .iter()
            .flatten()
            .fold(20.0_f32, |max, value| max.max(*value));
        let cpu_power_max = ((observed_power / 20.0).ceil() * 20.0).max(60.0);
        let cpu_power_chart = TimeChart::new(
            vec![Series::new("CPU 封装功耗", CYAN, cpu_power_values)],
            0.0,
            cpu_power_max,
            " W",
        )
        .height(120.0)
        .render()
        .into_any_element();
        let cpu_power_card = card()
            .child(section_heading(
                "CPU 封装功耗趋势",
                sample_count_hint(self.history.len()),
            ))
            .child(cpu_power_chart)
            .child(
                div()
                    .text_xs()
                    .text_color(if self.power_reading.watts.is_some() {
                        rgb(MUTED)
                    } else {
                        rgb(AMBER)
                    })
                    .child(if self.power_reading.watts.is_some() {
                        "来自 RAPL 能耗差分；没有读数时留空。".to_owned()
                    } else {
                        format!("暂时无法读取功耗：{}", self.power_reading.detail)
                    }),
            );

        v_flex()
            .gap_5()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_4()
                    .child(status_card)
                    .child(connection_card),
            )
            .child(snapshot_card)
            .child(cpu_power_card)
            .child(match error {
                Some(error) => card()
                    .border_color(rgb(ROSE).alpha(0.3))
                    .child(section_heading("读取错误", "读取问题会单独显示"))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_xs()
                            .text_color(rgb(ROSE))
                            .child(error),
                    )
                    .into_any_element(),
                None => card()
                    .child(section_heading("读取错误", "当前没有错误"))
                    .child(div().text_xs().text_color(rgb(MINT)).child("CLI 输出正常"))
                    .into_any_element(),
            })
            .into_any_element()
    }

    fn confirmation_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let phase = self.flow.phase();
        match phase {
            WritePhase::Idle => None,
            WritePhase::Confirming { action } => {
                let color = if action.destructive() { ROSE } else { AMBER };
                Some(
                    v_flex()
                        .mx_6()
                        .mb_4()
                        .p_4()
                        .gap_3()
                        .rounded_2xl()
                        .bg(rgb(SURFACE_HI))
                        .border_1()
                        .border_color(rgb(color).alpha(0.5))
                        .child(
                            h_flex()
                                .justify_between()
                                .items_start()
                                .child(
                                    h_flex()
                                        .gap_3()
                                        .items_start()
                                        .child(icon(
                                            if action.destructive() {
                                                IconName::Triangle
                                            } else {
                                                IconName::Shield
                                            },
                                            color,
                                            18.0,
                                        ))
                                        .child(
                                            v_flex()
                                                .min_w(px(0.0))
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(rgb(TEXT))
                                                        .child(if action.destructive() {
                                                            "高风险写入确认"
                                                        } else {
                                                            "确认写入"
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .min_w(px(0.0))
                                                        .whitespace_normal()
                                                        .text_xs()
                                                        .text_color(rgb(MUTED))
                                                        .child(action.summary()),
                                                ),
                                        ),
                                )
                                .child(pill(
                                    if action.destructive() {
                                        "默认取消"
                                    } else {
                                        "需要确认"
                                    },
                                    color,
                                    color,
                                )),
                        )
                        .child(
                            div()
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .px_3()
                                .py_2()
                                .rounded_lg()
                                .bg(rgb(BG))
                                .border_1()
                                .border_color(rgb(BORDER))
                                .text_xs()
                                .text_color(if self.backend.is_mock() { rgb(AMBER) } else { rgb(CYAN) })
                                .child(if self.backend.is_mock() {
                                    format!(
                                        "演示模式 · 仅修改内存：gm6bg0q {}",
                                        action.arguments().join(" ")
                                    )
                                } else {
                                    format!(
                                        "确认后由系统授权执行：gm6bg0q {}",
                                        action.arguments().join(" ")
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .whitespace_normal()
                                        .text_xs()
                                        .text_color(rgb(DIM))
                                        .child(action.confirmation_body()),
                                )
                                .child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .gap_2()
                                        .child(
                                            Button::new("confirm-cancel")
                                                .small()
                                                .secondary()
                                                .label("取消")
                                                .on_click(
                                                    cx.listener(|this, _, _, cx| this.cancel(cx)),
                                                ),
                                        )
                                        .child(confirm_button(action.destructive()).on_click(
                                            cx.listener(|this, _, _, cx| this.confirm(cx)),
                                        )),
                                ),
                        )
                        .into_any_element(),
                )
            }
            WritePhase::Pending { action } => Some(
                h_flex()
                    .mx_6()
                    .mb_4()
                    .p_4()
                    .gap_3()
                    .items_center()
                    .rounded_2xl()
                    .bg(rgb(SURFACE_HI))
                    .border_1()
                    .border_color(rgb(CYAN).alpha(0.4))
                    .child(icon(IconName::LoaderCircle, CYAN, 18.0))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child(if matches!(action,Action::CurveTrial(_)) { "正在准备、试运行或恢复自动调速，期间暂停刷新…" } else if matches!(action,Action::RgbEffect(_)) {"等待授权或正在运行灯效 · 暂停刷新"} else { "正在执行并重新读取状态…" }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(action.summary()),
                            ),
                    )
                    .when(matches!(action,Action::RgbEffect(_)),|row|row.child(
                        Button::new("stop-effect").small().secondary().label(if self.effect_stop.load(Ordering::Acquire){"正在停止"}else{"停止灯效"})
                        .on_click(cx.listener(|this,_,_,cx|{this.effect_stop.store(true,Ordering::Release);cx.notify();}))))
                    .into_any_element(),
            ),
            WritePhase::Success { action, message } => Some(
                h_flex()
                    .mx_6()
                    .mb_4()
                    .p_4()
                    .gap_3()
                    .items_start()
                    .justify_between()
                    .rounded_2xl()
                    .bg(rgb(MINT).alpha(0.08))
                    .border_1()
                    .border_color(rgb(MINT).alpha(0.4))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap_3()
                            .items_start()
                            .child(icon(IconName::Check, MINT, 18.0))
                            .child(
                                v_flex()
                                    .min_w(px(0.0))
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(MINT))
                                            .child(match action {
                                                Action::SetMux(_) if self.backend.is_mock() => "已模拟保存图形模式",
                                                Action::SetMux(_) => "已核对 BIOS 保存值，重启后再检查内屏",
                                                Action::CurveTrial(_) if self.backend.is_mock() => "模拟试运行已结束",
                                                Action::CurveTrial(_) => "试运行已结束，已恢复自动调速",
                                                _ => "已应用",
                                            }),
                                    )
                                    .child(
                                        div()
                                            .min_w(px(0.0))
                                            .whitespace_normal()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(action_message(*action, message)),
                                    ),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().child(
                            Button::new("success-dismiss")
                                .small()
                                .ghost()
                                .label("关闭")
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                        ),
                    )
                    .into_any_element(),
            ),
            WritePhase::Unverified {
                action,
                message,
                error,
            } => Some(
                h_flex()
                    .mx_6()
                    .mb_4()
                    .p_4()
                    .gap_3()
                    .items_start()
                    .justify_between()
                    .rounded_2xl()
                    .bg(rgb(AMBER).alpha(0.09))
                    .border_1()
                    .border_color(rgb(AMBER).alpha(0.5))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap_3()
                            .items_start()
                            .child(icon(IconName::CircleAlert, AMBER, 18.0))
                            .child(
                                v_flex()
                                    .min_w(px(0.0))
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(AMBER))
                                            .child("结果未验证"),
                                    )
                                    .child(
                                        div()
                                            .min_w(px(0.0))
                                            .whitespace_normal()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(action_message(*action, message)),
                                    )
                                    .child(
                                        div()
                                            .min_w(px(0.0))
                                            .whitespace_normal()
                                            .text_xs()
                                            .text_color(rgb(AMBER))
                                            .child(error.clone()),
                                    ),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().child(
                            Button::new("unverified-dismiss")
                                .small()
                                .ghost()
                                .label("关闭")
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                        ),
                    )
                    .into_any_element(),
            ),
            WritePhase::Mismatch {
                action,
                expected,
                actual,
            } => Some(
                h_flex()
                    .mx_6()
                    .mb_4()
                    .p_4()
                    .gap_3()
                    .items_start()
                    .justify_between()
                    .rounded_2xl()
                    .bg(rgb(ROSE).alpha(0.09))
                    .border_1()
                    .border_color(rgb(ROSE).alpha(0.5))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap_3()
                            .items_start()
                            .child(icon(IconName::CircleX, ROSE, 18.0))
                            .child(
                                v_flex()
                                    .min_w(px(0.0))
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(ROSE))
                                            .child("状态不匹配"),
                                    )
                                    .child(
                                        div()
                                            .min_w(px(0.0))
                                            .whitespace_normal()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(format!(
                                                "{} · 期望 {expected}，实际 {actual}。界面已更新为最新读数。",
                                                action.summary()
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().child(
                            Button::new("mismatch-dismiss")
                                .small()
                                .ghost()
                                .label("关闭")
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                        ),
                    )
                    .into_any_element(),
            ),
            WritePhase::Failure { action, error } => Some(
                h_flex()
                    .mx_6()
                    .mb_4()
                    .p_4()
                    .gap_3()
                    .items_start()
                    .justify_between()
                    .rounded_2xl()
                    .bg(rgb(ROSE).alpha(0.09))
                    .border_1()
                    .border_color(rgb(ROSE).alpha(0.45))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap_3()
                            .items_start()
                            .child(icon(IconName::CircleX, ROSE, 18.0))
                            .child(
                                v_flex()
                                    .min_w(px(0.0))
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(ROSE))
                                            .child("写入失败"),
                                    )
                                    .child(
                                        div()
                                            .min_w(px(0.0))
                                            .whitespace_normal()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(format!("{} · {error}", action.summary())),
                                    ),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().child(
                            Button::new("failure-dismiss")
                                .small()
                                .ghost()
                                .label("关闭")
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                        ),
                    )
                    .into_any_element(),
            ),
        }
    }
}

impl Render for CenterApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current_page = self.page;
        let page = match current_page {
            Page::Overview => self.page_overview(cx),
            Page::Performance => self.page_performance(cx),
            Page::Thermal => self.page_thermal(cx),
            Page::Lighting => self.page_lighting(cx),
            Page::System => self.page_system(cx),
            Page::Diagnostics => self.page_diagnostics(cx),
        };

        let scroll = v_flex()
            .id(current_page.scroll_id())
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scrollbar()
            .id(current_page.scroll_id())
            .px_6()
            .py_4()
            .child(page);

        let confirmation = self.confirmation_bar(cx);

        h_flex()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .child(self.page_header(cx))
                    .child(scroll)
                    .children(confirmation),
            )
    }
}

fn value_cell(text: String, color: u32) -> AnyElement {
    div()
        .w(px(64.0))
        .py_1p5()
        .rounded_lg()
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(BORDER))
        .text_center()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(text)
        .into_any_element()
}

fn value_stepper(
    id: String,
    label: &'static str,
    disabled: bool,
    cx: &mut Context<CenterApp>,
    action: impl Fn(&mut CenterApp, &mut Context<CenterApp>) + 'static,
) -> AnyElement {
    Button::new(id)
        .small()
        .secondary()
        .label(label)
        .disabled(disabled)
        .on_click(cx.listener(move |this, _, _, cx| action(this, cx)))
        .into_any_element()
}

fn field_group(
    label: &'static str,
    value: String,
    color: u32,
    minus_id: String,
    plus_id: String,
    minus_disabled: bool,
    plus_disabled: bool,
    cx: &mut Context<CenterApp>,
    on_minus: impl Fn(&mut CenterApp, &mut Context<CenterApp>) + 'static,
    on_plus: impl Fn(&mut CenterApp, &mut Context<CenterApp>) + 'static,
) -> AnyElement {
    h_flex()
        .gap_2()
        .items_center()
        .child(
            div()
                .w(px(36.0))
                .text_xs()
                .text_color(rgb(MUTED))
                .child(label),
        )
        .child(value_stepper(minus_id, "−", minus_disabled, cx, on_minus))
        .child(value_cell(value, color))
        .child(value_stepper(plus_id, "+", plus_disabled, cx, on_plus))
        .into_any_element()
}

fn yes_no(value: bool) -> &'static str {
    if value { "开启" } else { "关闭" }
}

fn phase_label(phase: &WritePhase) -> String {
    match phase {
        WritePhase::Idle => "空闲".to_owned(),
        WritePhase::Confirming { action } => format!("等待确认 · {}", action.command_name()),
        WritePhase::Pending { action } => format!("执行中 · {}", action.command_name()),
        WritePhase::Success { action, .. } => format!("已验证成功 · {}", action.command_name()),
        WritePhase::Unverified { action, .. } => format!("未验证 · {}", action.command_name()),
        WritePhase::Mismatch { action, .. } => format!("状态不匹配 · {}", action.command_name()),
        WritePhase::Failure { action, .. } => format!("失败 · {}", action.command_name()),
    }
}

fn confirm_button(destructive: bool) -> Button {
    let button = Button::new("confirm-write").small();
    if destructive {
        button.danger().label("高风险确认")
    } else {
        button.primary().label("确认写入")
    }
}

fn toggle_row(
    label: &'static str,
    detail: &'static str,
    value: bool,
    locked: bool,
    icon_name: IconName,
    cx: &mut Context<CenterApp>,
    action: impl Fn(&mut CenterApp, &mut Context<CenterApp>) + 'static,
) -> AnyElement {
    let color = if value { MINT } else { DIM };
    let switch = h_flex()
        .w(px(40.0))
        .h(px(22.0))
        .rounded_full()
        .bg(if value {
            rgb(MINT).alpha(0.3)
        } else {
            rgb(BORDER)
        })
        .border_1()
        .border_color(if value { rgb(MINT) } else { rgb(DIM) })
        .items_center()
        .px(px(2.0));
    let switch = if value {
        switch.justify_end()
    } else {
        switch.justify_start()
    };
    h_flex()
        .id(format!("toggle-{label}"))
        .justify_between()
        .items_center()
        .gap_3()
        .p_3()
        .rounded_xl()
        .bg(rgb(SURFACE_HI))
        .border_1()
        .border_color(rgb(BORDER))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            if !locked {
                action(this, cx);
            }
        }))
        .child(
            h_flex()
                .flex_1()
                .min_w(px(0.0))
                .gap_3()
                .items_center()
                .child(icon(icon_name, color, 16.0))
                .child(
                    v_flex()
                        .min_w(px(0.0))
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT))
                                .child(label),
                        )
                        .child(div().text_xs().text_color(rgb(DIM)).child(detail)),
                ),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color))
                        .child(if value { "开启" } else { "关闭" }),
                )
                .child(
                    switch.child(div().size(px(16.0)).rounded_full().bg(if value {
                        rgb(MINT)
                    } else {
                        rgb(DIM)
                    })),
                ),
        )
        .into_any_element()
}

fn keyboard_visual(color: RgbColor, brightness: u8) -> AnyElement {
    let (red, green, blue) = color.channels();
    // Keep the color preview usable even when the real backlight is off.
    let alpha = 0.20 + (brightness.min(4) as f32 / 4.0) * 0.62;
    let key_color = Rgba {
        r: red as f32 / 255.0,
        g: green as f32 / 255.0,
        b: blue as f32 / 255.0,
        a: alpha,
    };
    let rows: [&[f32]; 5] = [
        &[1.0; 14],
        &[
            1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.6,
        ],
        &[
            1.6, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.6,
        ],
        &[1.6, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.6],
        &[1.2, 1.0, 1.0, 5.0, 1.0, 1.0, 1.2],
    ];
    v_flex()
        .w_full()
        .p_5()
        .gap_2()
        .rounded_2xl()
        .bg(rgb(0x080d16))
        .border_1()
        .border_color(rgb(color.get()).alpha(0.22))
        .children(rows.into_iter().map(|row| {
            h_flex()
                .w_full()
                .gap_1()
                .children(row.into_iter().map(|weight| {
                    div()
                        .flex_grow(*weight)
                        .h(px(22.0))
                        .rounded_sm()
                        .bg(key_color)
                        .border_1()
                        .border_color(rgb(color.get()).alpha(0.22))
                        .shadow_sm()
                }))
        }))
        .child(
            h_flex()
                .justify_between()
                .pt_1()
                .child(div().text_xs().text_color(rgb(DIM)).child(format!(
                    "#{} · {} 级",
                    color.hex(),
                    brightness.min(4)
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(DIM))
                        .child(if brightness == 0 {
                            "背光关闭 · 颜色预览"
                        } else {
                            "颜色预览"
                        }),
                ),
        )
        .into_any_element()
}

impl Drop for CenterApp {
    fn drop(&mut self) {
        self.effect_stop.store(true, Ordering::Release);
    }
}
