use std::collections::BTreeMap;
use std::process::Command;

use crate::kwin;

const CLI: &str = "/usr/bin/gm6bg0q";
const PKEXEC: &str = "/usr/bin/pkexec";
const MODES: [&str; 3] = ["office", "balance", "turbo"];
const MODE_BYTES: [u32; 3] = [0xa0, 0x00, 0x10];
const CHARGE_MODES: [&str; 3] = ["high-capacity", "balanced", "stationary"];
const STATUS_FIELDS: [&str; 14] = [
    "mode_byte",
    "boost",
    "charge",
    "fn_lock",
    "brightness",
    "pl1",
    "pl2",
    "pl4",
    "cpu_fan_raw",
    "gpu_fan_raw",
    "manual_active",
    "mode_key",
    "usb_powershare",
    "ac_auto_boot",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum KdeTouchpad {
    #[default]
    Unavailable,
    Enabled(bool),
    Error(String),
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub mode: String,
    pub saved: String,
    pub cpu_temp: f64,
    pub gpu_temp: f64,
    pub cpu_rpm: u32,
    pub gpu_rpm: u32,
    pub boost: bool,
    pub brightness: u8,
    pub charge: u8,
    pub fn_lock: bool,
    pub touchpad_kernel: Option<bool>,
    pub touchpad_kde: KdeTouchpad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchpadStep {
    CliToggle(bool),
    KernelOn,
    Kwin(bool),
}

pub fn effective_touchpad(kernel: Option<bool>, kde: &KdeTouchpad) -> Option<bool> {
    let kernel = kernel?;
    match kde {
        KdeTouchpad::Unavailable => Some(kernel),
        KdeTouchpad::Enabled(kde_on) => Some(kernel && *kde_on),
        KdeTouchpad::Error(_) => None,
    }
}

pub fn plan_touchpad(
    target: bool,
    kernel: Option<bool>,
    kde: &KdeTouchpad,
) -> Result<Vec<TouchpadStep>, String> {
    if kernel.is_none() {
        return Err("未检测到触摸板".to_owned());
    }
    match kde {
        KdeTouchpad::Error(error) => Err(format!("读取 KDE 触摸板状态失败：{error}")),
        KdeTouchpad::Unavailable => Ok(vec![TouchpadStep::CliToggle(target)]),
        KdeTouchpad::Enabled(kde_on) => {
            if !target {
                Ok(vec![TouchpadStep::Kwin(false)])
            } else {
                let mut steps = Vec::new();
                if kernel != Some(true) {
                    steps.push(TouchpadStep::KernelOn);
                }
                if !*kde_on {
                    steps.push(TouchpadStep::Kwin(true));
                }
                Ok(steps)
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Mode(u8),
    Boost(bool),
    Brightness(u8),
    Charge(u8),
    FnLock(bool),
    Touchpad(bool),
    Rgb(u32),
}

struct Status {
    mode: u8,
    saved: Option<u8>,
    boost: bool,
    brightness: u8,
    charge: u8,
    fn_lock: bool,
}

struct Sensors {
    cpu_temp: f64,
    gpu_temp: f64,
    cpu_rpm: u32,
    gpu_rpm: u32,
}

fn mode_name(mode: u8) -> Option<&'static str> {
    MODES.get(usize::from(mode)).copied()
}

fn parse_mode(name: &str) -> Option<u8> {
    MODES
        .iter()
        .position(|candidate| *candidate == name)
        .and_then(|index| u8::try_from(index).ok())
}

fn parse_u32(raw: &str) -> Option<u32> {
    if raw.is_empty()
        || !raw.bytes().all(|byte| byte.is_ascii_digit())
        || (raw.len() > 1 && raw.starts_with('0'))
    {
        return None;
    }
    raw.parse().ok()
}

fn parse_temperature(raw: &str) -> Option<f64> {
    let bytes = raw.as_bytes();
    let mut index = 0;
    if bytes.first() == Some(&b'-') {
        index = 1;
    }
    let digits_start = index;
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    if index == digits_start {
        return None;
    }
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let fraction_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == fraction_start {
            return None;
        }
    }
    if index != bytes.len() {
        return None;
    }
    raw.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn parse_status(raw: &str) -> Result<Status, String> {
    let mut saved = None;
    let mut mode = None;
    let mut fields = BTreeMap::new();

    for line in raw.lines() {
        let tokens: Vec<_> = line.split_whitespace().collect();
        let Some(&head) = tokens.first() else {
            return Err("状态输出包含空行".to_owned());
        };
        match head {
            "UEFI" => {
                if saved.is_some() {
                    return Err("状态输出包含重复的 UEFI 行".to_owned());
                }
                if tokens.len() != 3 {
                    return Err("UEFI 行格式错误".to_owned());
                }
                let index = parse_mode(tokens[1]).ok_or_else(|| "UEFI 档位无效".to_owned())?;
                let number = tokens[2]
                    .strip_prefix('(')
                    .and_then(|text| text.strip_suffix(')'))
                    .and_then(parse_u32)
                    .ok_or_else(|| "UEFI 档位编号格式错误".to_owned())?;
                if number != u32::from(index) {
                    return Err("UEFI 档位与编号不一致".to_owned());
                }
                saved = Some(index);
            }
            "EC" => {
                if mode.is_some() {
                    return Err("状态输出包含重复的 EC 行".to_owned());
                }
                if tokens.len() != 2 {
                    return Err("EC 行格式错误".to_owned());
                }
                let index = parse_mode(tokens[1]).ok_or_else(|| "EC 档位无效".to_owned())?;
                mode = Some(index);
            }
            key => {
                if !STATUS_FIELDS.contains(&key) {
                    return Err(format!("状态输出包含未知行：{key}"));
                }
                if tokens.len() != 2 {
                    return Err(format!("状态字段 {key} 格式错误"));
                }
                let value =
                    parse_u32(tokens[1]).ok_or_else(|| format!("状态字段 {key} 数值无效"))?;
                if fields.insert(key, value).is_some() {
                    return Err(format!("状态字段 {key} 重复"));
                }
            }
        }
    }

    let mode = mode.ok_or_else(|| "状态输出缺少 EC 档位".to_owned())?;
    let field = |key: &str| -> Result<u32, String> {
        fields
            .get(key)
            .copied()
            .ok_or_else(|| format!("状态输出缺少字段 {key}"))
    };

    let mode_byte = field("mode_byte")?;
    if mode_byte > 0xff || mode_byte & 0xb0 != MODE_BYTES[usize::from(mode)] {
        return Err(format!("mode_byte 与 EC 档位不一致：{mode_byte}"));
    }

    let boost = field("boost")?;
    if boost > 1 || boost != ((mode_byte >> 6) & 1) {
        return Err(format!("boost 字段无效：{boost}"));
    }
    let charge = field("charge")?;
    if charge > 2 {
        return Err(format!("charge 字段无效：{charge}"));
    }
    let fn_lock = field("fn_lock")?;
    if fn_lock > 1 {
        return Err(format!("fn_lock 字段无效：{fn_lock}"));
    }
    let brightness = field("brightness")?;
    if brightness > 4 {
        return Err(format!("brightness 字段无效：{brightness}"));
    }
    for key in ["manual_active", "usb_powershare", "ac_auto_boot"] {
        let value = field(key)?;
        if value > 1 {
            return Err(format!("{key} 字段无效：{value}"));
        }
    }
    for key in ["cpu_fan_raw", "gpu_fan_raw"] {
        let value = field(key)?;
        if value > 0xff {
            return Err(format!("{key} 字段无效：{value}"));
        }
    }
    for key in ["pl1", "pl2", "pl4", "mode_key"] {
        field(key)?;
    }

    Ok(Status {
        mode,
        saved,
        boost: boost != 0,
        brightness: u8::try_from(brightness).map_err(|_| "brightness 字段无效")?,
        charge: u8::try_from(charge).map_err(|_| "charge 字段无效")?,
        fn_lock: fn_lock != 0,
    })
}

fn parse_sensors(raw: &str) -> Result<Sensors, String> {
    let mut cpu = None;
    let mut gpu = None;

    for line in raw.lines() {
        let tokens: Vec<_> = line.split_whitespace().collect();
        if tokens.len() != 5 || tokens[2] != "°C" || tokens[4] != "RPM" {
            return Err("传感器行格式错误".to_owned());
        }
        let temperature =
            parse_temperature(tokens[1]).ok_or_else(|| "传感器温度无效".to_owned())?;
        let rpm = parse_u32(tokens[3]).ok_or_else(|| "传感器转速无效".to_owned())?;
        let slot = match tokens[0] {
            "CPU" => &mut cpu,
            "GPU" => &mut gpu,
            label => return Err(format!("未知传感器：{label}")),
        };
        if slot.replace((temperature, rpm)).is_some() {
            return Err(format!("传感器 {} 重复", tokens[0]));
        }
    }

    let (cpu_temp, cpu_rpm) = cpu.ok_or_else(|| "缺少 CPU 传感器数据".to_owned())?;
    let (gpu_temp, gpu_rpm) = gpu.ok_or_else(|| "缺少 GPU 传感器数据".to_owned())?;
    Ok(Sensors {
        cpu_temp,
        gpu_temp,
        cpu_rpm,
        gpu_rpm,
    })
}

fn parse_touchpad(raw: &str) -> Result<bool, String> {
    match raw.trim() {
        "touchpad on" => Ok(true),
        "touchpad off" => Ok(false),
        _ => Err("无法识别触摸板状态".to_owned()),
    }
}

fn invoke(program: &str, args: &[&str], what: &str) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("{what}失败：{error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim();
        if detail.is_empty() {
            return Err(format!("{what}失败（{}）", output.status));
        }
        return Err(format!("{what}失败：{detail}"));
    }
    String::from_utf8(output.stdout).map_err(|_| format!("{what}输出不是有效文本"))
}

pub fn snapshot() -> Result<Snapshot, String> {
    let status_text = invoke(CLI, &["status"], "读取状态")?;
    let status = parse_status(&status_text)?;
    let sensors_text = invoke(CLI, &["sensors"], "读取传感器")?;
    let sensors = parse_sensors(&sensors_text)?;
    let touchpad_kernel = match invoke(CLI, &["touchpad", "status"], "读取触摸板状态") {
        Ok(text) => Some(parse_touchpad(&text)?),
        Err(_) => None,
    };
    let touchpad_kde = if touchpad_kernel.is_some() {
        match kwin::enabled() {
            Ok(Some(on)) => KdeTouchpad::Enabled(on),
            Ok(None) => KdeTouchpad::Unavailable,
            Err(error) => KdeTouchpad::Error(error),
        }
    } else {
        KdeTouchpad::Unavailable
    };
    let mode = mode_name(status.mode).ok_or_else(|| "EC 档位无效".to_owned())?;
    Ok(Snapshot {
        mode: mode.to_owned(),
        saved: match status.saved {
            Some(saved) => mode_name(saved)
                .ok_or_else(|| "UEFI 档位无效".to_owned())?
                .to_owned(),
            None => "unknown".to_owned(),
        },
        cpu_temp: sensors.cpu_temp,
        gpu_temp: sensors.gpu_temp,
        cpu_rpm: sensors.cpu_rpm,
        gpu_rpm: sensors.gpu_rpm,
        boost: status.boost,
        brightness: status.brightness,
        charge: status.charge,
        fn_lock: status.fn_lock,
        touchpad_kernel,
        touchpad_kde,
    })
}

fn rgb_hex(rgb: u32) -> Result<String, String> {
    if rgb > 0x00ff_ffff {
        return Err("RGB 颜色值超出范围".to_owned());
    }
    let channels = [(rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff];
    if channels.iter().all(|channel| channel * 50 / 255 == 0) {
        return Err("颜色过暗，量化后为全零".to_owned());
    }
    Ok(format!("{rgb:06x}"))
}

fn command_args(action: Action) -> Result<Vec<String>, String> {
    let args = match action {
        Action::Mode(mode) => {
            let name = mode_name(mode).ok_or_else(|| "无效模式档位".to_owned())?;
            vec!["mode".to_owned(), name.to_owned()]
        }
        Action::Boost(enabled) => vec![
            "fan".to_owned(),
            if enabled { "boost" } else { "auto" }.to_owned(),
        ],
        Action::Brightness(level) => {
            if level > 4 {
                return Err("亮度档位应为 0 到 4".to_owned());
            }
            vec!["brightness".to_owned(), level.to_string()]
        }
        Action::Charge(profile) => {
            let name = CHARGE_MODES
                .get(usize::from(profile))
                .copied()
                .ok_or_else(|| "无效充电模式".to_owned())?;
            vec!["charge".to_owned(), name.to_owned()]
        }
        Action::FnLock(enabled) => vec![
            "fn-lock".to_owned(),
            if enabled { "on" } else { "off" }.to_owned(),
        ],
        Action::Touchpad(enabled) => vec![
            "touchpad".to_owned(),
            if enabled { "on" } else { "off" }.to_owned(),
        ],
        Action::Rgb(rgb) => vec!["rgb".to_owned(), rgb_hex(rgb)?],
    };
    Ok(args)
}

fn cli_touchpad(enabled: bool) -> Result<(), String> {
    let action_args = command_args(Action::Touchpad(enabled))?;
    let mut args = Vec::with_capacity(action_args.len() + 1);
    args.push(CLI);
    args.extend(action_args.iter().map(String::as_str));
    invoke(PKEXEC, &args, "应用设置")?;
    Ok(())
}

fn read_kernel_touchpad() -> Result<bool, String> {
    let text = invoke(CLI, &["touchpad", "status"], "读取触摸板状态")?;
    parse_touchpad(&text)
}

fn apply_touchpad(target: bool) -> Result<(), String> {
    let kernel = read_kernel_touchpad()?;
    let kde = match kwin::enabled() {
        Ok(Some(on)) => KdeTouchpad::Enabled(on),
        Ok(None) => KdeTouchpad::Unavailable,
        Err(error) => KdeTouchpad::Error(error),
    };
    let plan = plan_touchpad(target, Some(kernel), &kde)?;
    let mut kernel_turned_on = false;
    for step in plan {
        match step {
            TouchpadStep::CliToggle(enabled) => {
                cli_touchpad(enabled)?;
            }
            TouchpadStep::KernelOn => {
                cli_touchpad(true)?;
                let readback = read_kernel_touchpad()
                    .map_err(|error| format!("内核触摸板开启后回读失败：{error}"))?;
                if !readback {
                    return Err("内核触摸板开启后回读仍为关闭".to_owned());
                }
                kernel_turned_on = true;
            }
            TouchpadStep::Kwin(enabled) => {
                if let Err(error) = kwin::set_enabled(enabled) {
                    let action = if enabled { "开启" } else { "关闭" };
                    if kernel_turned_on {
                        return Err(format!(
                            "内核触摸板已开启，但 KDE 触摸板{action}失败：{error}"
                        ));
                    }
                    return Err(format!("KDE 触摸板{action}失败：{error}"));
                }
            }
        }
    }
    Ok(())
}

pub fn apply(action: Action) -> Result<(), String> {
    if let Action::Touchpad(target) = action {
        return apply_touchpad(target);
    }
    let action_args = command_args(action)?;
    let mut args = Vec::with_capacity(action_args.len() + 1);
    args.push(CLI);
    args.extend(action_args.iter().map(String::as_str));
    invoke(PKEXEC, &args, "应用设置")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "UEFI office (0)\n\
EC office\n\
mode_byte 160\n\
boost 0\n\
charge 0\n\
fn_lock 0\n\
brightness 0\n\
pl1 0\n\
pl2 0\n\
pl4 0\n\
cpu_fan_raw 64\n\
gpu_fan_raw 60\n\
manual_active 0\n\
mode_key 3\n\
usb_powershare 0\n\
ac_auto_boot 0\n";

    #[test]
    fn parses_status_example() {
        let status = parse_status(STATUS).unwrap();
        assert_eq!(status.mode, 0);
        assert_eq!(status.saved, Some(0));
        assert!(!status.boost);
        assert_eq!(status.brightness, 0);
        assert_eq!(status.charge, 0);
        assert!(!status.fn_lock);
    }

    #[test]
    fn parses_saved_unknown_and_other_modes() {
        let unknown: String = STATUS
            .lines()
            .filter(|line| !line.starts_with("UEFI "))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(parse_status(&unknown).unwrap().saved, None);

        let changed = STATUS
            .replace("UEFI office (0)", "UEFI balance (1)")
            .replace("EC office", "EC turbo")
            .replace("mode_byte 160", "mode_byte 80")
            .replace("boost 0", "boost 1")
            .replace("charge 0", "charge 2")
            .replace("fn_lock 0", "fn_lock 1")
            .replace("brightness 0", "brightness 4");
        let status = parse_status(&changed).unwrap();
        assert_eq!(status.mode, 2);
        assert_eq!(status.saved, Some(1));
        assert!(status.boost);
        assert_eq!(status.charge, 2);
        assert!(status.fn_lock);
        assert_eq!(status.brightness, 4);
    }

    #[test]
    fn rejects_bad_status() {
        assert!(parse_status(&STATUS.replace("boost 0", "boost 1")).is_err());
        for bad in [
            format!("{STATUS}boost 0\n"),
            format!("{STATUS}EC office\n"),
            format!("{STATUS}UEFI office (0)\n"),
            format!("{STATUS}extra 1\n"),
            STATUS.replace("gpu_fan_raw 60\n", ""),
            STATUS.replace("EC office", "EC gaming"),
            STATUS.replace("mode_byte 160", "mode_byte 0"),
            STATUS.replace("mode_byte 160", "mode_byte 0160"),
            STATUS.replace("mode_byte 160", "mode_byte -1"),
            STATUS.replace("boost 0", "boost 2"),
            STATUS.replace("charge 0", "charge 3"),
            STATUS.replace("fn_lock 0", "fn_lock 2"),
            STATUS.replace("brightness 0", "brightness 5"),
            STATUS.replace("manual_active 0", "manual_active 2"),
            STATUS.replace("cpu_fan_raw 64", "cpu_fan_raw 256"),
            STATUS.replace("UEFI office (0)", "UEFI balance (0)"),
            STATUS.replace("UEFI office (0)", "UEFI office 0"),
            format!("{STATUS}\n"),
        ] {
            assert!(parse_status(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_sensors_example() {
        let sensors = parse_sensors("CPU 61 °C  2055 RPM\nGPU 40 °C  1960 RPM\n").unwrap();
        assert_eq!(sensors.cpu_temp, 61.0);
        assert_eq!(sensors.gpu_temp, 40.0);
        assert_eq!(sensors.cpu_rpm, 2055);
        assert_eq!(sensors.gpu_rpm, 1960);

        let decimal = parse_sensors("CPU 61.5 °C 0 RPM\nGPU -2.25 °C 1 RPM\n").unwrap();
        assert_eq!(decimal.cpu_temp, 61.5);
        assert_eq!(decimal.gpu_temp, -2.25);
        assert_eq!(decimal.cpu_rpm, 0);
    }

    #[test]
    fn rejects_bad_sensors() {
        for bad in [
            "",
            "CPU 61 °C  2055 RPM\n",
            "GPU 40 °C  1960 RPM\n",
            "CPU 61 °C  2055 RPM\nCPU 62 °C  2000 RPM\n",
            "CPU 61 C  2055 RPM\nGPU 40 °C  1960 RPM\n",
            "CPU 61 °C  3055\nGPU 40 °C  1960 RPM\nCPU 61 °C  2055 RPM\n",
            "CPU NaN °C  2055 RPM\nGPU 40 °C  1960 RPM\n",
            "CPU +61 °C  2055 RPM\nGPU 40 °C  1960 RPM\n",
            "CPU 61. °C  2055 RPM\nGPU 40 °C  1960 RPM\n",
            "CPU 61 °C  -2055 RPM\nGPU 40 °C  1960 RPM\n",
            "CPU 61 °C  02055 RPM\nGPU 40 °C  1960 RPM\n",
            "DISK 61 °C  2055 RPM\nGPU 40 °C  1960 RPM\n",
            "CPU 61 °C  2055 RPM extra\nGPU 40 °C  1960 RPM\n",
            "CPU 61 °C  2055 RPM\n\nGPU 40 °C  1960 RPM\n",
        ] {
            assert!(parse_sensors(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_touchpad_strictly() {
        assert!(parse_touchpad("touchpad on\n").unwrap());
        assert!(!parse_touchpad("touchpad off\n").unwrap());
        for bad in [
            "",
            "touchpad\n",
            "touchpad unknown",
            "on",
            "touchpad on extra",
        ] {
            assert!(parse_touchpad(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn maps_allowed_actions() {
        let cases = [
            (Action::Mode(0), vec!["mode", "office"]),
            (Action::Mode(1), vec!["mode", "balance"]),
            (Action::Mode(2), vec!["mode", "turbo"]),
            (Action::Boost(true), vec!["fan", "boost"]),
            (Action::Boost(false), vec!["fan", "auto"]),
            (Action::Brightness(0), vec!["brightness", "0"]),
            (Action::Brightness(4), vec!["brightness", "4"]),
            (Action::Charge(0), vec!["charge", "high-capacity"]),
            (Action::Charge(1), vec!["charge", "balanced"]),
            (Action::Charge(2), vec!["charge", "stationary"]),
            (Action::FnLock(true), vec!["fn-lock", "on"]),
            (Action::FnLock(false), vec!["fn-lock", "off"]),
            (Action::Touchpad(true), vec!["touchpad", "on"]),
            (Action::Touchpad(false), vec!["touchpad", "off"]),
            (Action::Rgb(0x000600), vec!["rgb", "000600"]),
            (Action::Rgb(0xff8000), vec!["rgb", "ff8000"]),
            (Action::Rgb(0xffffff), vec!["rgb", "ffffff"]),
        ];
        for (action, expected) in cases {
            let args = command_args(action).unwrap();
            assert_eq!(args, expected);
            assert!(args.iter().all(|arg| arg != "--persist"));
            assert!(args.iter().all(|arg| !arg.contains("sudo")));
        }
    }

    #[test]
    fn computes_effective_touchpad_state() {
        assert_eq!(
            effective_touchpad(Some(true), &KdeTouchpad::Unavailable),
            Some(true)
        );
        assert_eq!(
            effective_touchpad(Some(false), &KdeTouchpad::Unavailable),
            Some(false)
        );
        assert_eq!(
            effective_touchpad(Some(true), &KdeTouchpad::Enabled(true)),
            Some(true)
        );
        assert_eq!(
            effective_touchpad(Some(true), &KdeTouchpad::Enabled(false)),
            Some(false)
        );
        assert_eq!(
            effective_touchpad(Some(false), &KdeTouchpad::Enabled(false)),
            Some(false)
        );
        assert_eq!(
            effective_touchpad(Some(false), &KdeTouchpad::Enabled(true)),
            Some(false)
        );
        assert_eq!(effective_touchpad(None, &KdeTouchpad::Enabled(true)), None);
        assert_eq!(
            effective_touchpad(Some(true), &KdeTouchpad::Error("x".to_owned())),
            None
        );
    }

    #[test]
    fn plans_touchpad_operations() {
        use TouchpadStep::{CliToggle, KernelOn, Kwin};

        assert!(plan_touchpad(true, None, &KdeTouchpad::Unavailable).is_err());
        assert!(plan_touchpad(true, Some(true), &KdeTouchpad::Error("x".to_owned())).is_err());
        assert!(plan_touchpad(false, Some(true), &KdeTouchpad::Error("x".to_owned())).is_err());

        assert_eq!(
            plan_touchpad(true, Some(true), &KdeTouchpad::Unavailable).unwrap(),
            vec![CliToggle(true)]
        );
        assert_eq!(
            plan_touchpad(false, Some(true), &KdeTouchpad::Unavailable).unwrap(),
            vec![CliToggle(false)]
        );

        assert_eq!(
            plan_touchpad(false, Some(true), &KdeTouchpad::Enabled(true)).unwrap(),
            vec![Kwin(false)]
        );
        assert_eq!(
            plan_touchpad(false, Some(false), &KdeTouchpad::Enabled(true)).unwrap(),
            vec![Kwin(false)]
        );
        assert_eq!(
            plan_touchpad(false, Some(true), &KdeTouchpad::Enabled(false)).unwrap(),
            vec![Kwin(false)]
        );

        assert_eq!(
            plan_touchpad(true, Some(true), &KdeTouchpad::Enabled(false)).unwrap(),
            vec![Kwin(true)]
        );
        assert_eq!(
            plan_touchpad(true, Some(true), &KdeTouchpad::Enabled(true)).unwrap(),
            Vec::new()
        );
        assert_eq!(
            plan_touchpad(true, Some(false), &KdeTouchpad::Enabled(false)).unwrap(),
            vec![KernelOn, Kwin(true)]
        );
        assert_eq!(
            plan_touchpad(true, Some(false), &KdeTouchpad::Enabled(true)).unwrap(),
            vec![KernelOn]
        );
    }

    #[test]
    fn rejects_invalid_actions() {
        for action in [
            Action::Mode(3),
            Action::Mode(255),
            Action::Brightness(5),
            Action::Brightness(255),
            Action::Charge(3),
            Action::Charge(255),
            Action::Rgb(0x0100_0000),
            Action::Rgb(u32::MAX),
            Action::Rgb(0),
            Action::Rgb(0x000505),
            Action::Rgb(0x000001),
        ] {
            assert!(command_args(action).is_err(), "{action:?}");
        }
    }
}
