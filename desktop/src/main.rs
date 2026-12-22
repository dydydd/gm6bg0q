mod backend;
mod kwin;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, CssProvider, Label, Orientation,
    PolicyType, ProgressBar, ScrolledWindow, Separator,
};

use backend::{Action, KdeTouchpad, Snapshot};

const CSS: &str = include_str!("style.css");
const APP_ID: &str = "io.github.gm6bg0q.Center";
const REFRESH_SECS: u64 = 3;
const POLL_MS: u64 = 50;
const MODES: [&str; 3] = ["office", "balance", "turbo"];
const RGB_SWATCHES: [(u32, &str, &str); 7] = [
    (0xFFFFFF, "白色", "swatch-white"),
    (0xFF453A, "红色", "swatch-red"),
    (0xFF9F0A, "橙色", "swatch-orange"),
    (0x32D74B, "绿色", "swatch-green"),
    (0x40C8E0, "青色", "swatch-cyan"),
    (0x3B82F6, "蓝色", "swatch-blue"),
    (0xBF5AF2, "紫色", "swatch-purple"),
];

enum Request {
    Refresh,
    Apply(Action),
}

enum Event {
    Snapshot(Result<Snapshot, String>),
    Applied(Result<(), String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    Refresh,
    Apply,
}

#[derive(Default)]
struct AppState {
    snapshot: Option<Snapshot>,
    in_flight: Option<Pending>,
    pending_action: Option<Action>,
    discard_refresh: bool,
    error: Option<String>,
    rgb: Option<u32>,
}

struct StatWidgets {
    temp: Label,
    fan: Label,
    temp_bar: ProgressBar,
    fan_bar: ProgressBar,
}

struct Ui {
    status: Label,
    saved: Label,
    banner: GtkBox,
    error_label: Label,
    retry: Button,
    mode_buttons: Vec<Button>,
    cpu: StatWidgets,
    gpu: StatWidgets,
    cool_buttons: Vec<Button>,
    charge_buttons: Vec<Button>,
    bright_buttons: Vec<Button>,
    swatches: Vec<(Button, u32)>,
    rgb_name: Label,
    fn_btn: Button,
    touch_btn: Button,
    touch_desc: Label,
}

struct App {
    state: RefCell<AppState>,
    ui: Ui,
    req_tx: mpsc::Sender<Request>,
}

fn main() -> glib::ExitCode {
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_activate(activate);
    app.run()
}

fn activate(app: &Application) {
    if let Some(window) = app
        .active_window()
        .or_else(|| app.windows().into_iter().next())
    {
        window.present();
        return;
    }
    install_css();
    let (window, ui) = build_window(app);
    let (req_tx, event_rx) = spawn_worker();
    let app = Rc::new(App {
        state: RefCell::new(AppState::default()),
        ui,
        req_tx,
    });
    connect_signals(&app, event_rx);
    app.start_refresh(false);
    window.present();
}

fn install_css() {
    let provider = CssProvider::new();
    provider.load_from_data(CSS);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn spawn_worker() -> (mpsc::Sender<Request>, mpsc::Receiver<Event>) {
    let (req_tx, req_rx) = mpsc::channel::<Request>();
    let (event_tx, event_rx) = mpsc::channel::<Event>();
    thread::spawn(move || {
        while let Ok(request) = req_rx.recv() {
            match request {
                Request::Refresh => {
                    let _ = event_tx.send(Event::Snapshot(backend::snapshot()));
                }
                Request::Apply(action) => {
                    let result = backend::apply(action);
                    let ok = result.is_ok();
                    let _ = event_tx.send(Event::Applied(result));
                    if ok {
                        let _ = event_tx.send(Event::Snapshot(backend::snapshot()));
                    }
                }
            }
        }
    });
    (req_tx, event_rx)
}

fn make_panel(title: &str, hint: Option<&str>) -> (GtkBox, GtkBox) {
    let card = GtkBox::new(Orientation::Vertical, 10);
    card.add_css_class("card");
    card.set_hexpand(true);

    let head = GtkBox::new(Orientation::Horizontal, 8);
    let title_label = Label::new(Some(title));
    title_label.add_css_class("card-title");
    title_label.set_halign(Align::Start);
    head.append(&title_label);
    if let Some(hint) = hint {
        let hint_label = Label::new(Some(hint));
        hint_label.add_css_class("card-hint");
        hint_label.set_hexpand(true);
        hint_label.set_halign(Align::End);
        head.append(&hint_label);
    }
    card.append(&head);

    let content = GtkBox::new(Orientation::Vertical, 10);
    card.append(&content);
    (card, content)
}

fn segment_button(title: &str, sub: &str, class: &str) -> Button {
    let button = Button::new();
    button.add_css_class(class);
    button.set_hexpand(true);

    let stack = GtkBox::new(Orientation::Vertical, 2);
    stack.set_halign(Align::Center);
    stack.set_valign(Align::Center);
    let title_label = Label::new(Some(title));
    title_label.add_css_class("seg-title");
    let sub_label = Label::new(Some(sub));
    sub_label.add_css_class("seg-sub");
    stack.append(&title_label);
    stack.append(&sub_label);
    button.set_child(Some(&stack));
    button
}

fn stat_card(name: &str, tag: &str) -> (GtkBox, StatWidgets) {
    let card = GtkBox::new(Orientation::Vertical, 8);
    card.add_css_class("card");
    card.add_css_class("stat-card");
    card.set_hexpand(true);

    let head = GtkBox::new(Orientation::Horizontal, 6);
    let name_label = Label::new(Some(name));
    name_label.add_css_class("stat-name");
    name_label.set_halign(Align::Start);
    name_label.set_hexpand(true);
    let tag_label = Label::new(Some(tag));
    tag_label.add_css_class("stat-tag");
    tag_label.set_halign(Align::End);
    head.append(&name_label);
    head.append(&tag_label);
    card.append(&head);

    let temp = Label::new(Some("--°C"));
    temp.add_css_class("temp-value");
    temp.set_halign(Align::Start);
    card.append(&temp);

    let temp_bar = ProgressBar::new();
    temp_bar.add_css_class("level-bar");
    temp_bar.add_css_class("temp-level");
    temp_bar.set_show_text(false);
    temp_bar.set_fraction(0.0);
    temp_bar.set_tooltip_text(Some("温度显示刻度 0–100 °C，非硬件上限"));
    card.append(&temp_bar);

    let fan_row = GtkBox::new(Orientation::Horizontal, 6);
    let fan_label = Label::new(Some("风扇转速"));
    fan_label.add_css_class("fan-label");
    fan_label.set_halign(Align::Start);
    fan_label.set_hexpand(true);
    let fan = Label::new(Some("-- RPM"));
    fan.add_css_class("fan-value");
    fan.set_halign(Align::End);
    fan_row.append(&fan_label);
    fan_row.append(&fan);
    card.append(&fan_row);

    let fan_bar = ProgressBar::new();
    fan_bar.add_css_class("level-bar");
    fan_bar.add_css_class("fan-level");
    fan_bar.set_show_text(false);
    fan_bar.set_fraction(0.0);
    fan_bar.set_tooltip_text(Some("转速显示刻度 0–6000 RPM，非硬件上限"));
    card.append(&fan_bar);

    (
        card,
        StatWidgets {
            temp,
            fan,
            temp_bar,
            fan_bar,
        },
    )
}

fn row_label(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("row-label");
    label.set_halign(Align::Start);
    label.set_valign(Align::Center);
    label
}

fn build_window(app: &Application) -> (ApplicationWindow, Ui) {
    let root = GtkBox::new(Orientation::Vertical, 14);
    root.set_margin_top(20);
    root.set_margin_bottom(20);
    root.set_margin_start(22);
    root.set_margin_end(22);
    root.set_hexpand(true);

    // Header
    let header = GtkBox::new(Orientation::Horizontal, 12);
    let title_col = GtkBox::new(Orientation::Vertical, 2);
    title_col.set_hexpand(true);
    let title = Label::new(Some("蛟龙 16K"));
    title.add_css_class("app-title");
    title.set_halign(Align::Start);
    let subtitle = Label::new(Some("GM6BG0Q · 性能与散热控制面板"));
    subtitle.add_css_class("app-sub");
    subtitle.set_halign(Align::Start);
    title_col.append(&title);
    title_col.append(&subtitle);

    let status_col = GtkBox::new(Orientation::Vertical, 6);
    status_col.set_halign(Align::End);
    status_col.set_valign(Align::Center);
    let status = Label::new(Some("正在读取"));
    status.add_css_class("status-pill");
    status.add_css_class("status-busy");
    status.set_halign(Align::End);
    let saved = Label::new(Some("BIOS 已保存模式：—"));
    saved.add_css_class("saved-label");
    saved.set_halign(Align::End);
    status_col.append(&status);
    status_col.append(&saved);

    header.append(&title_col);
    header.append(&status_col);
    root.append(&header);

    // Error banner
    let banner = GtkBox::new(Orientation::Horizontal, 10);
    banner.add_css_class("error-banner");
    banner.set_visible(false);
    let error_label = Label::new(None);
    error_label.add_css_class("error-label");
    error_label.set_hexpand(true);
    error_label.set_halign(Align::Start);
    error_label.set_wrap(true);
    error_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    error_label.set_max_width_chars(1);
    error_label.set_halign(Align::Fill);
    error_label.set_xalign(0.0);
    let retry = Button::with_label("重试");
    retry.add_css_class("retry-btn");
    retry.set_valign(Align::Center);
    banner.append(&error_label);
    banner.append(&retry);
    root.append(&banner);

    // Performance modes
    let (mode_card, mode_content) = make_panel("性能模式", Some("仅本次运行 · 不改 BIOS"));
    let mode_row = GtkBox::new(Orientation::Horizontal, 10);
    mode_row.set_homogeneous(true);
    let mut mode_buttons = Vec::new();
    for (title, sub) in [("办公", "Office"), ("均衡", "Balance"), ("狂暴", "Turbo")] {
        let button = segment_button(title, sub, "mode-btn");
        mode_row.append(&button);
        mode_buttons.push(button);
    }
    mode_content.append(&mode_row);
    root.append(&mode_card);

    // Telemetry
    let stat_row = GtkBox::new(Orientation::Horizontal, 14);
    stat_row.set_homogeneous(true);
    let (cpu_card, cpu) = stat_card("CPU", "处理器");
    let (gpu_card, gpu) = stat_card("GPU", "显卡");
    stat_row.append(&cpu_card);
    stat_row.append(&gpu_card);
    root.append(&stat_row);

    // Cooling and charge
    let mid_row = GtkBox::new(Orientation::Horizontal, 14);
    mid_row.set_homogeneous(true);

    let (cool_card, cool_content) = make_panel("散热策略", Some("自动 / 强冷"));
    let cool_row = GtkBox::new(Orientation::Horizontal, 8);
    cool_row.set_homogeneous(true);
    let mut cool_buttons = Vec::new();
    for text in ["自动", "强冷"] {
        let button = Button::with_label(text);
        button.add_css_class("choice-btn");
        button.set_hexpand(true);
        cool_row.append(&button);
        cool_buttons.push(button);
    }
    cool_content.append(&cool_row);

    let (charge_card, charge_content) = make_panel("充电模式", Some("按固件档位调节"));
    let charge_row = GtkBox::new(Orientation::Horizontal, 8);
    charge_row.set_homogeneous(true);
    let mut charge_buttons = Vec::new();
    for text in ["高容量", "均衡", "长效"] {
        let button = Button::with_label(text);
        button.add_css_class("choice-btn");
        button.set_hexpand(true);
        charge_row.append(&button);
        charge_buttons.push(button);
    }
    charge_content.append(&charge_row);

    mid_row.append(&cool_card);
    mid_row.append(&charge_card);
    root.append(&mid_row);

    // Keyboard and lighting
    let (kb_card, kb_content) = make_panel("键盘与灯效", Some("单色背光"));

    let bright_row = GtkBox::new(Orientation::Horizontal, 10);
    bright_row.append(&row_label("键盘亮度"));
    let bright_box = GtkBox::new(Orientation::Horizontal, 6);
    bright_box.set_hexpand(true);
    bright_box.set_homogeneous(true);
    let mut bright_buttons = Vec::new();
    for level in 0..=4u8 {
        let text = if level == 0 {
            "关".to_string()
        } else {
            level.to_string()
        };
        let button = Button::with_label(&text);
        button.add_css_class("bright-btn");
        button.set_hexpand(true);
        bright_box.append(&button);
        bright_buttons.push(button);
    }
    bright_row.append(&bright_box);
    kb_content.append(&bright_row);

    let rgb_row = GtkBox::new(Orientation::Horizontal, 10);
    rgb_row.append(&row_label("单色灯效"));
    let swatch_box = GtkBox::new(Orientation::Horizontal, 10);
    swatch_box.set_hexpand(true);
    let mut swatches = Vec::new();
    for (color, name, class) in RGB_SWATCHES {
        let button = Button::new();
        button.add_css_class("swatch");
        button.add_css_class(class);
        button.set_size_request(30, 30);
        button.set_tooltip_text(Some(name));
        button.set_valign(Align::Center);
        swatch_box.append(&button);
        swatches.push((button, color));
    }
    let rgb_name = Label::new(Some("未选择"));
    rgb_name.add_css_class("rgb-name");
    rgb_name.set_halign(Align::End);
    rgb_row.append(&swatch_box);
    rgb_row.append(&rgb_name);
    kb_content.append(&rgb_row);
    root.append(&kb_card);

    // Device toggles
    let (switch_card, switch_content) = make_panel("设备开关", Some("点击切换"));

    let fn_row = GtkBox::new(Orientation::Horizontal, 10);
    let fn_text = GtkBox::new(Orientation::Vertical, 2);
    fn_text.set_hexpand(true);
    let fn_title = Label::new(Some("Fn 锁定"));
    fn_title.add_css_class("toggle-title");
    fn_title.set_halign(Align::Start);
    let fn_desc = Label::new(Some("锁定 Fn 功能键状态"));
    fn_desc.add_css_class("toggle-desc");
    fn_desc.set_halign(Align::Start);
    fn_text.append(&fn_title);
    fn_text.append(&fn_desc);
    let fn_btn = Button::with_label("关闭");
    fn_btn.add_css_class("toggle-btn");
    fn_btn.set_valign(Align::Center);
    fn_row.append(&fn_text);
    fn_row.append(&fn_btn);
    switch_content.append(&fn_row);

    let divider = Separator::new(Orientation::Horizontal);
    divider.add_css_class("divider");
    switch_content.append(&divider);

    let touch_row = GtkBox::new(Orientation::Horizontal, 10);
    let touch_text = GtkBox::new(Orientation::Vertical, 2);
    touch_text.set_hexpand(true);
    let touch_title = Label::new(Some("触摸板"));
    touch_title.add_css_class("toggle-title");
    touch_title.set_halign(Align::Start);
    let touch_desc = Label::new(Some("内置触摸板开关"));
    touch_desc.add_css_class("toggle-desc");
    touch_desc.set_halign(Align::Start);
    touch_desc.set_wrap(true);
    touch_desc.set_max_width_chars(52);
    touch_desc.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    touch_desc.set_xalign(0.0);
    touch_text.append(&touch_title);
    touch_text.append(&touch_desc);
    let touch_btn = Button::with_label("关闭");
    touch_btn.add_css_class("toggle-btn");
    touch_btn.set_valign(Align::Center);
    touch_row.append(&touch_text);
    touch_row.append(&touch_btn);
    switch_content.append(&touch_row);
    root.append(&switch_card);

    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();
    scroll.add_css_class("main-scroll");
    scroll.set_child(Some(&root));

    let window = ApplicationWindow::builder()
        .application(app)
        .title("蛟龙 16K 控制中心")
        .default_width(860)
        .default_height(855)
        .build();
    window.add_css_class("app-window");
    window.set_child(Some(&scroll));

    let ui = Ui {
        status,
        saved,
        banner,
        error_label,
        retry,
        mode_buttons,
        cpu,
        gpu,
        cool_buttons,
        charge_buttons,
        bright_buttons,
        swatches,
        rgb_name,
        fn_btn,
        touch_btn,
        touch_desc,
    };
    (window, ui)
}

fn connect_signals(app: &Rc<App>, event_rx: mpsc::Receiver<Event>) {
    for (index, button) in app.ui.mode_buttons.iter().enumerate() {
        let app = Rc::clone(app);
        let mode = index as u8;
        button.connect_clicked(move |_| app.trigger(Action::Mode(mode)));
    }
    for (index, button) in app.ui.cool_buttons.iter().enumerate() {
        let app = Rc::clone(app);
        let boost = index == 1;
        button.connect_clicked(move |_| app.trigger(Action::Boost(boost)));
    }
    for (index, button) in app.ui.charge_buttons.iter().enumerate() {
        let app = Rc::clone(app);
        let charge = index as u8;
        button.connect_clicked(move |_| app.trigger(Action::Charge(charge)));
    }
    for (index, button) in app.ui.bright_buttons.iter().enumerate() {
        let app = Rc::clone(app);
        let level = index as u8;
        button.connect_clicked(move |_| app.trigger(Action::Brightness(level)));
    }
    for (button, color) in &app.ui.swatches {
        let app = Rc::clone(app);
        let color = *color;
        button.connect_clicked(move |_| app.trigger(Action::Rgb(color)));
    }

    let app_fn = Rc::clone(app);
    app.ui
        .fn_btn
        .connect_clicked(move |_| app_fn.trigger_fn_lock());
    let app_touch = Rc::clone(app);
    app.ui
        .touch_btn
        .connect_clicked(move |_| app_touch.trigger_touchpad());
    let app_retry = Rc::clone(app);
    app.ui.retry.connect_clicked(move |_| app_retry.retry());

    let poll_app = Rc::clone(app);
    let _ = glib::timeout_add_local(Duration::from_millis(POLL_MS), move || {
        while let Ok(event) = event_rx.try_recv() {
            poll_app.handle_event(event);
        }
        glib::ControlFlow::Continue
    });

    let refresh_app = Rc::clone(app);
    let _ = glib::timeout_add_local(Duration::from_secs(REFRESH_SECS), move || {
        refresh_app.periodic_refresh();
        glib::ControlFlow::Continue
    });
}

impl App {
    fn trigger(&self, action: Action) {
        {
            let mut state = self.state.borrow_mut();
            if state.error.is_some() || state.snapshot.is_none() {
                return;
            }
            match state.in_flight {
                None => {}
                Some(Pending::Refresh) => {
                    state.discard_refresh = true;
                }
                Some(Pending::Apply) => return,
            }
            state.in_flight = Some(Pending::Apply);
            state.pending_action = Some(action);
        }
        if self.req_tx.send(Request::Apply(action)).is_err() {
            let mut state = self.state.borrow_mut();
            state.in_flight = None;
            state.pending_action = None;
            state.discard_refresh = false;
            state.error = Some("后台线程不可用".to_string());
        }
        self.render();
    }

    fn trigger_fn_lock(&self) {
        let next = {
            let state = self.state.borrow();
            match &state.snapshot {
                Some(snapshot) => !snapshot.fn_lock,
                None => return,
            }
        };
        self.trigger(Action::FnLock(next));
    }

    fn trigger_touchpad(&self) {
        let next = {
            let state = self.state.borrow();
            match state.snapshot.as_ref().and_then(|snapshot| {
                backend::effective_touchpad(snapshot.touchpad_kernel, &snapshot.touchpad_kde)
            }) {
                Some(on) => !on,
                None => return,
            }
        };
        self.trigger(Action::Touchpad(next));
    }

    fn start_refresh(&self, clear_error: bool) {
        {
            let mut state = self.state.borrow_mut();
            if state.in_flight.is_some() {
                return;
            }
            if !clear_error && state.error.is_some() {
                return;
            }
            if clear_error {
                state.error = None;
            }
            state.in_flight = Some(Pending::Refresh);
            state.pending_action = None;
            state.discard_refresh = false;
        }
        if self.req_tx.send(Request::Refresh).is_err() {
            let mut state = self.state.borrow_mut();
            state.in_flight = None;
            state.error = Some("后台线程不可用".to_string());
        }
        self.render();
    }

    fn periodic_refresh(&self) {
        self.start_refresh(false);
    }

    fn retry(&self) {
        self.start_refresh(true);
    }

    fn handle_event(&self, event: Event) {
        {
            let mut state = self.state.borrow_mut();
            match event {
                Event::Snapshot(Ok(snapshot)) => {
                    if state.discard_refresh {
                        state.discard_refresh = false;
                    } else {
                        state.snapshot = Some(snapshot);
                        state.in_flight = None;
                        state.pending_action = None;
                        state.error = None;
                    }
                }
                Event::Snapshot(Err(message)) => {
                    if state.discard_refresh {
                        state.discard_refresh = false;
                    } else {
                        state.in_flight = None;
                        state.pending_action = None;
                        state.error = Some(message);
                    }
                }
                Event::Applied(Ok(())) => {
                    if let Some(Action::Rgb(color)) = state.pending_action {
                        state.rgb = Some(color);
                        state.pending_action = None;
                    }
                }
                Event::Applied(Err(message)) => {
                    state.in_flight = None;
                    state.pending_action = None;
                    state.discard_refresh = false;
                    state.error = Some(message);
                }
            }
        }
        self.render();
    }

    fn render(&self) {
        let state = self.state.borrow();
        let ui = &self.ui;
        let pending = state.pending_action;

        let has_snapshot = state.snapshot.is_some();
        let apply_pending = matches!(state.in_flight, Some(Pending::Apply));
        let controls_enabled = has_snapshot && !apply_pending && state.error.is_none();
        let touch_available = state.snapshot.as_ref().is_some_and(|snapshot| {
            backend::effective_touchpad(snapshot.touchpad_kernel, &snapshot.touchpad_kde).is_some()
        });

        for button in ui
            .mode_buttons
            .iter()
            .chain(ui.cool_buttons.iter())
            .chain(ui.charge_buttons.iter())
            .chain(ui.bright_buttons.iter())
            .chain(ui.swatches.iter().map(|(button, _)| button))
            .chain([&ui.fn_btn, &ui.touch_btn])
        {
            button.set_sensitive(controls_enabled);
        }
        ui.touch_btn
            .set_sensitive(controls_enabled && touch_available);
        ui.retry.set_sensitive(state.in_flight.is_none());

        match &state.snapshot {
            Some(snapshot) => {
                let saved_name = mode_name(&snapshot.saved);
                ui.saved.set_text(&format!("BIOS 已保存模式：{saved_name}"));
                set_stat(&ui.cpu, snapshot.cpu_temp, snapshot.cpu_rpm);
                set_stat(&ui.gpu, snapshot.gpu_temp, snapshot.gpu_rpm);

                for (index, button) in ui.mode_buttons.iter().enumerate() {
                    let active = MODES.get(index).is_some_and(|mode| *mode == snapshot.mode);
                    set_selected(button, active);
                    set_pending(
                        button,
                        matches!(pending, Some(Action::Mode(value)) if usize::from(value) == index),
                    );
                }
                for (index, button) in ui.cool_buttons.iter().enumerate() {
                    let boost = index == 1;
                    set_selected(button, snapshot.boost == boost);
                    set_pending(
                        button,
                        matches!(pending, Some(Action::Boost(value)) if value == boost),
                    );
                }
                for (index, button) in ui.charge_buttons.iter().enumerate() {
                    let charge = index as u8;
                    set_selected(button, snapshot.charge == charge);
                    set_pending(
                        button,
                        matches!(pending, Some(Action::Charge(value)) if value == charge),
                    );
                }
                for (index, button) in ui.bright_buttons.iter().enumerate() {
                    let level = index as u8;
                    set_selected(button, snapshot.brightness == level);
                    set_pending(
                        button,
                        matches!(pending, Some(Action::Brightness(value)) if value == level),
                    );
                }

                ui.fn_btn
                    .set_label(if snapshot.fn_lock { "开启" } else { "关闭" });
                set_selected(&ui.fn_btn, snapshot.fn_lock);
                set_pending(&ui.fn_btn, matches!(pending, Some(Action::FnLock(_))));

                match backend::effective_touchpad(snapshot.touchpad_kernel, &snapshot.touchpad_kde)
                {
                    Some(on) => {
                        ui.touch_btn.set_label(if on {
                            "关闭触摸板"
                        } else {
                            "开启触摸板"
                        });
                        set_selected(&ui.touch_btn, on);
                        set_pending(&ui.touch_btn, matches!(pending, Some(Action::Touchpad(_))));
                        ui.touch_desc.set_text(&touch_description(
                            snapshot.touchpad_kernel,
                            &snapshot.touchpad_kde,
                            on,
                        ));
                    }
                    None => {
                        ui.touch_btn.set_label("不可用");
                        set_selected(&ui.touch_btn, false);
                        set_pending(&ui.touch_btn, false);
                        let text = if snapshot.touchpad_kernel.is_none() {
                            "未检测到触摸板".to_string()
                        } else {
                            match &snapshot.touchpad_kde {
                                KdeTouchpad::Error(error) => {
                                    format!("KDE 状态读取失败：{error}")
                                }
                                _ => "当前设备不支持".to_string(),
                            }
                        };
                        ui.touch_desc.set_text(&text);
                    }
                }
            }
            None => {
                ui.saved.set_text("BIOS 已保存模式：—");
                clear_stat(&ui.cpu);
                clear_stat(&ui.gpu);
                for button in ui
                    .mode_buttons
                    .iter()
                    .chain(ui.cool_buttons.iter())
                    .chain(ui.charge_buttons.iter())
                    .chain(ui.bright_buttons.iter())
                    .chain([&ui.fn_btn, &ui.touch_btn])
                {
                    set_selected(button, false);
                    set_pending(button, false);
                }
                ui.fn_btn.set_label("关闭");
                ui.touch_btn.set_label("不可用");
                ui.touch_desc.set_text("等待设备信息");
            }
        }

        let pending_rgb = match pending {
            Some(Action::Rgb(color)) => Some(color),
            _ => None,
        };
        for (button, color) in &ui.swatches {
            set_selected(button, state.rgb == Some(*color));
            set_pending(button, pending_rgb == Some(*color));
        }
        let rgb_text = match (pending_rgb, state.rgb) {
            (Some(color), _) => match swatch_name(color) {
                Some(name) => format!("本次选择：{name} · 写入中"),
                None => "本次选择 · 写入中".to_string(),
            },
            (None, Some(color)) => match swatch_name(color) {
                Some(name) => format!("本次选择：{name}"),
                None => "本次选择".to_string(),
            },
            (None, None) => "未选择".to_string(),
        };
        ui.rgb_name.set_text(&rgb_text);

        for class in ["status-ok", "status-busy", "status-error"] {
            ui.status.remove_css_class(class);
        }
        if let Some(error) = &state.error {
            let message = format!("后台操作失败：{error}");
            ui.error_label.set_text(&message);
            ui.status.set_text("后台异常");
            ui.status.add_css_class("status-error");
        } else if !has_snapshot {
            ui.status.set_text("正在读取");
            ui.status.add_css_class("status-busy");
        } else if apply_pending {
            ui.status.set_text("正在应用");
            ui.status.add_css_class("status-busy");
        } else if matches!(state.in_flight, Some(Pending::Refresh)) {
            ui.status.set_text("同步中");
            ui.status.add_css_class("status-busy");
        } else {
            ui.status.set_text("运行正常");
            ui.status.add_css_class("status-ok");
        }
        ui.banner.set_visible(state.error.is_some());
    }
}

fn touch_description(kernel: Option<bool>, kde: &KdeTouchpad, effective: bool) -> String {
    let state_text = if effective { "已开启" } else { "已关闭" };
    let kernel_text = match kernel {
        Some(true) => "开",
        Some(false) => "关",
        None => "—",
    };
    match kde {
        KdeTouchpad::Unavailable => format!("{state_text} · 内核：{kernel_text}（非 KDE 环境）"),
        KdeTouchpad::Enabled(kde_on) => {
            let kde_text = if *kde_on { "开" } else { "关" };
            format!("{state_text} · 内核：{kernel_text} · KDE：{kde_text} · KDE 会记住更改")
        }
        KdeTouchpad::Error(error) => format!("KDE 状态读取失败：{error}"),
    }
}

fn mode_name(mode: &str) -> &'static str {
    match mode {
        "office" => "办公",
        "balance" => "均衡",
        "turbo" => "狂暴",
        _ => "未知",
    }
}

fn swatch_name(color: u32) -> Option<&'static str> {
    RGB_SWATCHES
        .iter()
        .find(|(value, _, _)| *value == color)
        .map(|(_, name, _)| *name)
}

fn set_selected(button: &Button, selected: bool) {
    if selected {
        button.add_css_class("selected");
    } else {
        button.remove_css_class("selected");
    }
}

fn set_pending(button: &Button, pending: bool) {
    if pending {
        button.add_css_class("pending");
    } else {
        button.remove_css_class("pending");
    }
}

fn set_stat(stat: &StatWidgets, temp: f64, rpm: u32) {
    let temp_text = format!("{temp:.0}°C");
    let fan_text = format!("{rpm} RPM");
    stat.temp.set_text(&temp_text);
    stat.fan.set_text(&fan_text);
    stat.temp_bar.set_fraction((temp / 100.0).clamp(0.0, 1.0));
    stat.fan_bar
        .set_fraction((f64::from(rpm) / 6000.0).clamp(0.0, 1.0));
}

fn clear_stat(stat: &StatWidgets) {
    stat.temp.set_text("--°C");
    stat.fan.set_text("-- RPM");
    stat.temp_bar.set_fraction(0.0);
    stat.fan_bar.set_fraction(0.0);
}
