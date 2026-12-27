//! Process-backed CLI adapter.
//!
//! Reads use the sibling-aware resolver (`GM6BG0Q_CLI`, then a sibling
//! `gm6bg0q`, then `/usr/bin/gm6bg0q`) and only the five documented read
//! commands. Writes intentionally ignore that resolver: every confirmed write
//! is executed through the fixed, trusted pair
//! `/usr/bin/pkexec /usr/bin/gm6bg0q <validated arguments>`. Environment
//! overrides and siblings can therefore never become a privilege-escalation
//! path.

use std::{env, ffi::OsStr, io, path::PathBuf, process::Command};
use std::{
    io::{Read, Write},
    process::{Output, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

#[cfg(test)]
use super::cli_path::DEFAULT_CLI;
use super::{Backend, Snapshot, command::Action, mock::mock_snapshot, parser::parse_snapshot};
#[cfg(test)]
use std::path::Path;

/// Fixed privilege helper. Never configurable from the environment.
pub const PKEXEC: &str = "/usr/bin/pkexec";
/// Fixed installed CLI used for every write. Never configurable from the
/// environment or a sibling executable.
pub const INSTALLED_CLI: &str = "/usr/bin/gm6bg0q";

const CPU_CURVE_PREVIEW: &str = "0:30,55/50:45,75/70:80,85/80:100";
const GPU_CURVE_PREVIEW: &str = "0:30,50/45:50,70/65:80,80/75:100";

#[derive(Clone, Debug)]
pub struct CliBackend {
    cli: PathBuf,
    mock: bool,
}

/// Build the exact argv used for a confirmed write. Kept public so the
/// allowlist can be asserted without ever spawning a privileged process.
pub fn write_command(action: &Action) -> (PathBuf, Vec<String>) {
    let mut arguments = Vec::with_capacity(action.arguments().len() + 1);
    arguments.push(INSTALLED_CLI.to_owned());
    arguments.extend(action.arguments());
    (PathBuf::from(PKEXEC), arguments)
}

/// Mock mode is opt-in and requires the exact documented value `1`.
pub fn mock_enabled() -> bool {
    env::var_os("GM6BG0Q_MOCK").as_deref() == Some(OsStr::new("1"))
}

// Do not queue a start byte while Polkit might still be asking for credentials.
// The child emits a fixed greeting after authorization and only then accepts 1.
// A closed pipe cancels the run even if the window's process disappears.
fn session_output(command: &mut Command, stop: &AtomicBool) -> io::Result<Output> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().expect("piped stdin");
    let mut greeting = [0; 10];
    let ready = child
        .stdout
        .as_mut()
        .expect("piped stdout")
        .read_exact(&mut greeting)
        .is_ok()
        && &greeting == b"RGB_READY\n";
    let started = ready && !stop.load(Ordering::Acquire) && input.write_all(&[1]).is_ok();
    if started {
        while !stop.load(Ordering::Acquire) && child.try_wait()?.is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    drop(input);
    let output = child.wait_with_output()?;
    if !started && stop.load(Ordering::Acquire) {
        return Err(io::Error::other("授权期间已取消灯效"));
    }
    if !started && output.status.success() {
        return Err(io::Error::other("灯效会话未就绪"));
    }
    Ok(output)
}

fn supports_extended_actions(help: &str) -> bool {
    [
        "gm6bg0q cpu-power ",
        "gm6bg0q mux set ",
        "gm6bg0q rgb-preview|rgb-effect ",
    ]
    .iter()
    .all(|prefix| help.lines().any(|line| line.starts_with(prefix)))
}

impl CliBackend {
    pub fn discover() -> Self {
        Self {
            cli: super::cli_path::resolve_cli_path(),
            mock: mock_enabled(),
        }
    }

    /// Explicit constructor used by tests and embedders. No process is run
    /// here; startup stays read-only.
    #[cfg(test)]
    pub fn new(cli: impl Into<PathBuf>, mock: bool) -> Self {
        Self {
            cli: cli.into(),
            mock,
        }
    }

    #[cfg(test)]
    pub fn cli_path(&self) -> &Path {
        &self.cli
    }

    #[cfg(test)]
    pub const fn is_mock(&self) -> bool {
        self.mock
    }

    fn run(&self, args: &[&str]) -> Result<String, String> {
        let output = Command::new(&self.cli)
            .args(args)
            .output()
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    format!(
                        "找不到 gm6bg0q：{}（可通过 GM6BG0Q_CLI 指定，或安装到 /usr/bin/gm6bg0q）",
                        self.cli.display()
                    )
                } else if error.kind() == io::ErrorKind::PermissionDenied {
                    format!("无权限执行 gm6bg0q：{}（{error}）", self.cli.display())
                } else {
                    format!("执行 gm6bg0q 失败：{error}")
                }
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            let detail = if !stderr.is_empty() {
                compact_detail(&stderr)
            } else if !stdout.is_empty() {
                compact_detail(&stdout)
            } else {
                format!("退出码 {}", output.status)
            };
            return Err(format!(
                "`gm6bg0q {}` 失败（{}）：{detail}",
                args.join(" "),
                output.status
            ));
        }

        String::from_utf8(output.stdout).map_err(|_| "gm6bg0q 输出不是有效 UTF-8 文本".to_owned())
    }

    fn run_write(&self, action: &Action, stop: &AtomicBool) -> Result<String, String> {
        if matches!(
            action,
            Action::RgbEffect(_)
                | Action::SetLimits(_)
                | Action::ReleaseLimits
                | Action::DynamicBoost(_)
                | Action::SetMux(_)
        ) {
            let help = Command::new(INSTALLED_CLI)
                .arg("--help")
                .output()
                .map_err(|e| e.to_string())?;
            if !help.status.success()
                || !supports_extended_actions(&String::from_utf8_lossy(&help.stdout))
            {
                return Err("请先升级 /usr/bin/gm6bg0q 至配套版本，再重新操作".into());
            }
        }
        let (program, arguments) = write_command(action);
        let mut command = Command::new(&program);
        command.args(&arguments);
        let output = if matches!(action, Action::RgbEffect(_)) {
            session_output(&mut command, stop)
        } else {
            command.output()
        }
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                format!("找不到 Polkit 授权程序 {PKEXEC}；写入必须由已安装的 {INSTALLED_CLI} 完成")
            } else {
                format!("调用 {PKEXEC} 失败：{error}")
            }
        })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            let detail = if !stderr.is_empty() {
                compact_detail(&stderr)
            } else if !stdout.is_empty() {
                compact_detail(&stdout)
            } else {
                format!("退出码 {}", output.status)
            };
            return Err(format!(
                "`gm6bg0q {}` 未获授权或执行失败：{detail}",
                action.arguments().join(" ")
            ));
        }

        let detail = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if matches!(action, Action::CurveTrial(_)) {
            return trial_result(&detail);
        }
        if detail.is_empty() {
            Ok(action.summary())
        } else {
            Ok(detail)
        }
    }
}

/// Keep user-facing errors short. A failing old CLI often prints its whole
/// usage block; the UI and `--check` only need one actionable line.
fn compact_detail(raw: &str) -> String {
    let mut lines = raw.lines().map(str::trim).filter(|line| !line.is_empty());
    let Some(first) = lines.next() else {
        return "命令没有输出错误详情".to_owned();
    };
    let lower = raw.to_ascii_lowercase();
    let looks_like_help = lower.contains("usage")
        || lower.contains("用法")
        || lower.contains("invalid command")
        || lower.contains("invalid subcommand")
        || lower.contains("unrecognized subcommand")
        || lower.contains("unexpected argument")
        || lower.contains("for more information")
        || raw.contains("gm6bg0q [");
    if looks_like_help {
        return "旧版命令行不接受这个子命令".to_owned();
    }
    let mut text = first.to_owned();
    if text.chars().count() > 220 {
        text = text.chars().take(217).collect::<String>() + "…";
    }
    text
}

fn old_cli_hint(command: &str, error: String) -> String {
    let lower = error.to_ascii_lowercase();
    let likely_old_cli = lower.contains("invalid")
        || lower.contains("unexpected")
        || lower.contains("unrecognized")
        || lower.contains("usage")
        || error.contains("gm6bg0q [")
        || error.contains("用法")
        || error.contains("旧版命令行");
    if likely_old_cli {
        format!(
            "旧版 CLI 可能不支持 `{command}`；请升级 gm6bg0q 到 0.3.1 或更新版本，或设置 GM6BG0Q_CLI。"
        )
    } else {
        error
    }
}

fn trial_result(detail: &str) -> Result<String, String> {
    let mut lines = detail.lines();
    for i in 0..9 {
        if !lines.next().is_some_and(|line| {
            line.starts_with(&format!("实控目标 {i} CPU ")) && line.contains("采样时 EC 请求 ")
        }) {
            return Err("实控采样不完整，请核对驱动状态".into());
        }
    }
    if lines.next() != Some("曲线结束，已核对 manual_active=0 和 EC 控制字节清零")
        || lines.next().is_some()
    {
        return Err("未收到控制字节清零确认，请检查风扇状态".into());
    }
    Ok("已退出手动控制，EC 控制字节已清零".into())
}

fn has_attributes(root: &std::path::Path, keys: &[&str]) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    let mut devices = entries.flatten().filter(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with("ABBC0F72-8EA1-11D1-00A0-C90629100000")
    });
    let Some(entry) = devices.next() else {
        return false;
    };
    let dev = entry.path().join("gm6bg0q");
    devices.next().is_none() && keys.iter().all(|key| dev.join(key).is_file())
}

fn mux_state(value: &str) -> Option<bool> {
    match value.trim() {
        "mux_saved 0" => Some(false),
        "mux_saved 1" => Some(true),
        _ => None,
    }
}

fn curve_available(root: &std::path::Path) -> bool {
    has_attributes(
        root,
        &[
            "curve_target",
            "fan_request_raw",
            "fan_control_raw",
            "curve_timeout_ms",
        ],
    )
}

impl Backend for CliBackend {
    fn read_snapshot(&self) -> Result<Snapshot, String> {
        if self.mock {
            return Ok(mock_snapshot());
        }

        let status = self
            .run(&["status"])
            .map_err(|error| format!("读取 status 失败：{error}"))?;
        let sensors = self
            .run(&["sensors"])
            .map_err(|error| format!("读取 sensors 失败：{error}"))?;
        let gpu = self
            .run(&["gpu"])
            .map_err(|error| old_cli_hint("gpu", format!("读取 gpu 失败：{error}")))?;
        let boost = self
            .run(&["boost"])
            .map_err(|error| old_cli_hint("boost", format!("读取 boost 失败：{error}")))?;
        let curve = self
            .run(&["curve", CPU_CURVE_PREVIEW, GPU_CURVE_PREVIEW])
            .map_err(|error| old_cli_hint("curve", format!("读取 curve 失败：{error}")))?;

        let mut snapshot = parse_snapshot(&status, &sensors, &gpu, &boost, &curve).map_err(|error| {
            format!(
                "无法解析 gm6bg0q 输出：{error}\n请确认 CLI 为支持 status/sensors/gpu/boost/curve 的新版本。"
            )
        })?;
        // Older CLIs have no machine-readable MUX report. Keep other features available.
        snapshot.mux_saved = self
            .run(&["mux", "state"])
            .ok()
            .as_deref()
            .and_then(mux_state);
        snapshot.mux_references = std::fs::symlink_metadata("/var/lib/gm6bg0q-mux")
            .is_ok_and(|metadata| metadata.is_dir());
        snapshot.limits_available =
            has_attributes(std::path::Path::new("/sys/bus/wmi/devices"), &["tdp"]);
        snapshot.curve_available = curve_available(std::path::Path::new("/sys/bus/wmi/devices"));
        Ok(snapshot)
    }

    fn apply(&self, action: &Action) -> Result<String, String> {
        if self.mock {
            return Ok(format!("mock: {}", action.summary()));
        }
        self.run_write(action, &AtomicBool::new(false))
    }
    fn apply_session(&self, action: &Action, stop: &AtomicBool) -> Result<String, String> {
        if self.mock {
            return self.apply(action);
        }
        self.run_write(action, stop)
    }

    fn cli_description(&self) -> String {
        if self.mock {
            "mock (GM6BG0Q_MOCK=1)".to_owned()
        } else {
            self.cli.display().to_string()
        }
    }

    fn is_mock(&self) -> bool {
        self.mock
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::command::{Brightness, ChargeProfile, Mode, RgbColor};

    fn assert_pkexec_write(action: Action, expected: &[&str]) {
        let (program, arguments) = write_command(&action);
        assert_eq!(program, Path::new(PKEXEC));
        assert_eq!(arguments[0], INSTALLED_CLI);
        assert_eq!(&arguments[1..], expected, "{action:?}");
        assert!(!arguments.iter().any(|arg| arg.contains("sudo")));
        assert!(!arguments[1..].iter().any(|arg| arg.contains("/bin/")));
        assert!(!arguments.iter().any(|arg| arg.contains("sh -c")));
        assert!(!arguments.iter().any(|arg| arg.contains(';')));
    }

    #[test]
    fn trial_requires_a_unique_device_with_all_curve_attributes() {
        let root =
            std::env::temp_dir().join(format!("gm6bg0q-curve-device-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let id = "ABBC0F72-8EA1-11D1-00A0-C90629100000";
        let dev = root.join(format!("{id}-8/gm6bg0q"));
        std::fs::create_dir_all(&dev).unwrap();
        for key in [
            "curve_target",
            "fan_control_raw",
            "curve_timeout_ms",
            "fan_request_raw",
        ] {
            assert!(!curve_available(&root));
            std::fs::write(dev.join(key), "").unwrap();
        }
        assert!(curve_available(&root));
        std::fs::create_dir(root.join(format!("{id}-9"))).unwrap();
        assert!(!curve_available(&root));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn trial_uses_exact_argv_and_requires_verified_release() {
        let action = Action::CurveTrial(crate::curves::Curves::trial_preset().trial().unwrap());
        assert_pkexec_write(
            action,
            &[
                "curve-run",
                "0:90,55/50:90,75/70:90,83/80:100",
                "0:90,45/40:90,55/50:90,65/60:100",
                "9",
            ],
        );
        let mut out: String=(0..9).map(|i|format!("实控目标 {i} CPU 76°C 5085 RPM -> raw 180  GPU 34°C 4834 RPM -> raw 180  采样时 EC 请求 180/180\n")).collect();
        assert!(trial_result(&out).is_err());
        out.push_str("曲线结束，已核对 manual_active=0 和 EC 控制字节清零");
        assert!(trial_result(&out).is_ok());
        assert!(trial_result(&out.replace("目标 4", "目标 3")).is_err());
    }

    #[test]
    fn firmware_state_rejects_partial_unknown_and_duplicate_reports() {
        assert_eq!(mux_state("mux_saved 1\n"), Some(true));
        assert_eq!(mux_state("mux_saved 0"), Some(false));
        for text in [
            "mux_saved 2",
            "mux_saved 01",
            "mux_saved 1\nmux_saved 0",
            "1",
            "",
        ] {
            assert_eq!(mux_state(text), None);
        }
    }

    #[test]
    fn writes_always_use_the_fixed_trusted_pair() {
        assert_pkexec_write(Action::SetMode(Mode::Turbo), &["mode", "turbo"]);
        assert_pkexec_write(Action::SetBoost(true), &["fan", "boost"]);
        assert_pkexec_write(Action::SetBoost(false), &["fan", "auto"]);
        assert_pkexec_write(
            Action::SetBrightness(Brightness::new(3).unwrap()),
            &["brightness", "3"],
        );
        assert_pkexec_write(
            Action::SetBrightness(Brightness::new(0).unwrap()),
            &["brightness", "0"],
        );
        assert_pkexec_write(
            Action::SetRgb(RgbColor::new(0x22d3ee).unwrap()),
            &["rgb", "22d3ee"],
        );
        assert_pkexec_write(
            Action::SetCharge(ChargeProfile::Stationary),
            &["charge", "stationary"],
        );
        assert_pkexec_write(Action::SetFnLock(false), &["fn-lock", "off"]);
        assert_pkexec_write(Action::SetAcAutoBoot(true), &["ac-auto-boot", "on"]);
        assert_pkexec_write(Action::SetUsbPowerShare(true), &["usb-powershare", "on"]);
        assert_pkexec_write(
            Action::SetLimits(Default::default()),
            &["tdp", "35", "35", "100"],
        );
        assert_pkexec_write(Action::ReleaseLimits, &["tdp", "release"]);
        assert_pkexec_write(Action::DynamicBoost(true), &["boost", "start"]);
        assert_pkexec_write(Action::DynamicBoost(false), &["boost", "stop"]);
        assert_pkexec_write(
            Action::SetMux(false),
            &["mux", "set", "hybrid", "--confirm"],
        );
        assert_pkexec_write(
            Action::SetMux(true),
            &["mux", "set", "discrete", "--confirm"],
        );
        assert_pkexec_write(Action::ResetTdp, &["reset-tdp"]);
    }

    #[test]
    fn write_path_ignores_environment_and_sibling_resolution() {
        // Reads may honour a development override, but the write argv stays
        // anchored to the installed, trusted CLI.
        let backend = CliBackend::new("/tmp/untrusted/gm6bg0q", false);
        assert_eq!(backend.cli_path(), Path::new("/tmp/untrusted/gm6bg0q"));
        let (program, arguments) = write_command(&Action::SetMode(Mode::Office));
        assert_eq!(program, Path::new(PKEXEC));
        assert_eq!(arguments, vec![INSTALLED_CLI, "mode", "office"]);
        assert_ne!(backend.cli_path(), Path::new(&arguments[0]));
    }

    #[test]
    fn mock_mode_never_spawns_a_process() {
        let backend = CliBackend::new("/definitely/not/gm6bg0q", true);
        let snapshot = backend.read_snapshot().unwrap();
        assert_eq!(snapshot.status.ec_mode, Mode::Office);
        assert_eq!(backend.cli_description(), "mock (GM6BG0Q_MOCK=1)");

        backend
            .apply(&Action::SetMode(Mode::Turbo))
            .expect("mock apply");
        backend
            .apply(&Action::SetRgb(RgbColor::new(0x40c8e0).unwrap()))
            .expect("mock apply");
        backend
            .apply(&Action::SetCharge(ChargeProfile::Balanced))
            .expect("mock apply");
    }

    #[test]
    fn old_cli_hint_is_actionable() {
        let hinted = old_cli_hint(
            "gpu",
            "`gm6bg0q gpu` 失败（exit status: 1）：gm6bg0q [status|gpu|firmware|sensors]"
                .to_owned(),
        );
        assert!(hinted.contains("旧版 CLI"));
        assert!(hinted.contains("gpu"));
        assert!(hinted.contains("升级"));
    }

    #[test]
    fn usage_dumps_are_compacted_for_the_ui_and_check() {
        let dump = "error: unrecognized subcommand 'boost'\n\nUsage: gm6bg0q [status|gpu|firmware|sensors]\n\nFor more information, try '--help'.\n";
        let compact = compact_detail(dump);
        assert_eq!(compact, "旧版命令行不接受这个子命令");
        assert!(!compact.contains("Usage"));
        let hinted = old_cli_hint("boost", dump.to_owned());
        assert!(hinted.contains("旧版"));
        assert!(!hinted.contains("For more information"));
        assert!(!hinted.contains("Usage"));
        assert!(hinted.chars().count() < 180);

        let usage_only = compact_detail("Usage: gm6bg0q [status|gpu]");
        assert_eq!(usage_only, "旧版命令行不接受这个子命令");

        let invalid = compact_detail("error: invalid command 'rgb'\nUsage: gm6bg0q [status]");
        assert_eq!(invalid, "旧版命令行不接受这个子命令");
        assert!(!invalid.contains("invalid command"));
    }

    #[test]
    fn unrelated_errors_are_not_relabelled() {
        let error = "权限不足".to_owned();
        assert_eq!(old_cli_hint("gpu", error.clone()), error);
    }

    #[test]
    fn description_contains_the_resolved_path_for_reads() {
        let backend = CliBackend::new("/tmp/fake-gm6bg0q", false);
        assert_eq!(backend.cli_description(), "/tmp/fake-gm6bg0q");
        assert_eq!(backend.cli_path(), Path::new("/tmp/fake-gm6bg0q"));
        assert!(!backend.is_mock());
    }

    #[test]
    fn default_constants_are_absolute() {
        assert_eq!(DEFAULT_CLI, INSTALLED_CLI);
        assert_eq!(PKEXEC, "/usr/bin/pkexec");
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;
    use crate::effects::{Effect, Pattern};

    #[test]
    fn old_cli_cannot_enter_extended_write_path() {
        let help =
            "gm6bg0q cpu-power (read)\ngm6bg0q mux set MODE\ngm6bg0q rgb-preview|rgb-effect NAME";
        assert!(supports_extended_actions(help));
        for cmd in ["cpu-power", "mux set", "rgb-effect"] {
            assert!(!supports_extended_actions(&help.replace(cmd, "missing")));
        }
    }

    #[test]
    fn fixed_path_and_stop_before_authorization() {
        let action = Action::RgbEffect(Effect::new(Pattern::Fade, 0xff0000, 0x00ff00, 24).unwrap());
        assert_eq!(
            write_command(&action),
            (
                PKEXEC.into(),
                [
                    INSTALLED_CLI,
                    "rgb-effect",
                    "fade",
                    "ff0000",
                    "00ff00",
                    "24",
                    "--session"
                ]
                .map(String::from)
                .to_vec()
            )
        );
        let mut fake = Command::new("python3");
        fake.args([
            "-I",
            "-c",
            "import sys; print('RGB_READY',flush=True); assert not sys.stdin.buffer.read()",
        ]);
        assert!(
            session_output(&mut fake, &AtomicBool::new(true))
                .unwrap_err()
                .to_string()
                .contains("已取消")
        );
    }
    #[test]
    fn stop_closes_session_and_eof_reaches_child() {
        let stop = AtomicBool::new(false);
        let mut fake = Command::new("python3");
        fake.args(["-I","-c","import sys,signal; signal.alarm(4); print('RGB_READY',flush=True); assert sys.stdin.buffer.read(1)==bytes([1]); assert not sys.stdin.buffer.read(); print('ended')"]);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(500));
                stop.store(true, Ordering::Release);
            });
            let output = session_output(&mut fake, &stop).unwrap();
            assert!(output.status.success());
            assert_eq!(output.stdout, b"ended\n");
        });
    }
}
