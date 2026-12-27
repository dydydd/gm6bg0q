//! GM6BG0Q GPUI control center.
//!
//! The GUI is the product; `--check` exercises the same read path without a
//! window and never writes. Every write is a separate, confirmed action routed
//! through the fixed Polkit pair in [`backend::process`].

mod app;
mod backend;
mod charts;
mod curves;
#[path = "../../src/effects.rs"]
mod effects;

use std::{env, process::ExitCode, time::Duration};

use gpui_kit::{
    component::{Theme, ThemeMode},
    *,
};

use app::CenterApp;
use backend::{Backend, CliBackend, PowerSampler, Snapshot};

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    if arguments.iter().any(|argument| argument == "--check") {
        return match run_check() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }

    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    app.run(|cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);

        let bounds = Bounds::centered(None, size(px(1100.0), px(740.0)), cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(920.0), px(630.0))),
                app_id: Some("io.github.gm6bg0q.Center.GPUI".to_owned()),
                titlebar: Some(TitlebarOptions {
                    title: Some("GM6BG0Q · 蛟龙 16K 控制中心".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            cx,
            |_, cx| cx.new(CenterApp::new),
        )
        .detach_and_log_err(cx);
    });

    ExitCode::SUCCESS
}

/// Read-only smoke test for packagers and reviewers. It prints the parsed
/// values and exits; it never opens a window and never calls a write action.
fn run_check() -> Result<(), String> {
    let backend = CliBackend::discover();
    let snapshot: Snapshot = backend.read_snapshot()?;

    let mut power = PowerSampler::new();
    let _ = power.sample();
    std::thread::sleep(Duration::from_millis(250));
    let power = power.sample();

    println!("gm6bg0q: {}", backend.cli_description());
    println!(
        "mode: EC {} · UEFI {} · mode_byte 0x{:02x}",
        snapshot.status.ec_mode.label(),
        snapshot
            .status
            .uefi_mode
            .map(|mode| mode.label())
            .unwrap_or("未知"),
        snapshot.status.mode_byte
    );
    println!(
        "cpu: {:.1}°C · {} RPM",
        snapshot.sensors.cpu_temp_c, snapshot.sensors.cpu_rpm
    );
    println!(
        "gpu: {:.1}°C · {} RPM",
        snapshot.sensors.gpu_temp_c, snapshot.sensors.gpu_rpm
    );
    if let Some(gpu) = snapshot.boost.gpus.first() {
        println!(
            "gpu_power: {} W (limit {} · default {} · max {} · util {})",
            gpu.draw_w
                .map(|value| format!("{value:.2}"))
                .unwrap_or_else(|| "unknown".to_owned()),
            gpu.limit_w
                .map(|value| format!("{value:.0} W"))
                .unwrap_or_else(|| "unknown".to_owned()),
            gpu.default_w
                .map(|value| format!("{value:.0} W"))
                .unwrap_or_else(|| "unknown".to_owned()),
            gpu.max_w
                .map(|value| format!("{value:.0} W"))
                .unwrap_or_else(|| "unknown".to_owned()),
            gpu.util_percent
                .map(|value| format!("{value:.0}%"))
                .unwrap_or_else(|| "unknown".to_owned()),
        );
    } else {
        println!("gpu_power: unavailable");
    }
    println!(
        "mux_saved: {} (references: {})",
        match snapshot.mux_saved {
            Some(true) => "discrete",
            Some(false) => "hybrid",
            None => "unknown",
        },
        snapshot.mux_references
    );
    println!(
        "cpu_limits: {}",
        if snapshot.limits_available {
            "available"
        } else {
            "disabled"
        }
    );
    println!(
        "curve_control: {}",
        if backend.is_mock() {
            "mock"
        } else if snapshot.curve_available {
            "available"
        } else {
            "preview only"
        }
    );
    println!("dynamic_boost: {}", snapshot.boost.dynamic_boost);
    println!(
        "powerd: active={} unit_file={} load={}",
        snapshot.boost.powerd.active, snapshot.boost.powerd.unit_file, snapshot.boost.powerd.load
    );
    println!(
        "curve: CPU {} 档 · GPU {} 档",
        snapshot.curve.cpu.len(),
        snapshot.curve.gpu.len()
    );
    println!(
        "cpu_package_power: {} ({})",
        power.display_watts(),
        power.detail
    );
    Ok(())
}
