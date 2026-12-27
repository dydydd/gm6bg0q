//! Strict parsers for the read-only gm6bg0q commands.
//!
//! Each parser consumes the documented text format and rejects unknown,
//! duplicate or malformed lines. The console never guesses a value: a parser
//! error becomes a visible "CLI 不可用 / 输出不兼容" state instead of a
//! fabricated reading.

use std::collections::BTreeMap;

use super::command::{Brightness, ChargeProfile, Mode, RgbColor};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub uefi_mode: Option<Mode>,
    pub ec_mode: Mode,
    pub mode_byte: u32,
    pub boost: bool,
    pub charge: ChargeProfile,
    pub fn_lock: bool,
    pub brightness: Brightness,
    pub pl1: u32,
    pub pl2: u32,
    pub pl4: u32,
    pub cpu_fan_raw: u32,
    pub gpu_fan_raw: u32,
    pub manual_active: bool,
    pub mode_key: u32,
    pub usb_powershare: bool,
    pub ac_auto_boot: bool,
    pub rgb: Option<RgbColor>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SensorsSnapshot {
    pub cpu_temp_c: f64,
    pub gpu_temp_c: f64,
    pub cpu_rpm: u32,
    pub gpu_rpm: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuPanel {
    pub name: String,
    pub connected: Option<bool>,
    pub enabled: Option<bool>,
    pub vendor: Option<u16>,
    pub owner: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuSnapshot {
    pub panels: Vec<GpuPanel>,
    pub dynamic_boost_support: Vec<String>,
    pub ac_online: Option<bool>,
    pub powerd_visible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PowerdState {
    pub active: String,
    pub unit_file: String,
    pub load: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GpuTelemetry {
    pub draw_w: Option<f64>,
    pub limit_w: Option<f64>,
    pub default_w: Option<f64>,
    pub max_w: Option<f64>,
    pub util_percent: Option<f64>,
    pub temp_c: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoostSnapshot {
    pub elapsed_secs: Option<f64>,
    pub ac_online: Option<bool>,
    pub dynamic_boost: String,
    pub gpus: Vec<GpuTelemetry>,
    pub powerd: PowerdState,
    pub boost_state: String,
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurveLevel {
    pub rise: u8,
    pub fall: u8,
    pub duty: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurveSnapshot {
    pub cpu: Vec<CurveLevel>,
    pub gpu: Vec<CurveLevel>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub curve_available: bool,
    pub limits_available: bool,
    pub mux_saved: Option<bool>,
    pub mux_references: bool,
    pub status: StatusSnapshot,
    pub sensors: SensorsSnapshot,
    pub gpu: GpuSnapshot,
    pub boost: BoostSnapshot,
    pub curve: CurveSnapshot,
}

const STATUS_KEYS: [&str; 14] = [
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

fn parse_hex_u32(raw: &str) -> Option<u32> {
    if raw.len() != 6 || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(raw, 16).ok()
}

fn parse_yes_no_unknown(raw: &str) -> Result<Option<bool>, String> {
    match raw {
        "yes" => Ok(Some(true)),
        "no" => Ok(Some(false)),
        "unknown" => Ok(None),
        _ => Err(format!("未知的三态值：{raw}")),
    }
}

fn parse_tri(raw: &str) -> Result<Option<bool>, String> {
    parse_yes_no_unknown(raw)
}

pub fn parse_status(raw: &str) -> Result<StatusSnapshot, String> {
    let mut uefi = None;
    let mut ec = None;
    let mut fields = BTreeMap::new();

    for line in raw.lines() {
        if line.trim().is_empty() {
            return Err("状态输出包含空行".to_owned());
        }
        let tokens: Vec<_> = line.split_whitespace().collect();
        let Some(&head) = tokens.first() else {
            return Err("状态输出包含空行".to_owned());
        };
        match head {
            "UEFI" => {
                if uefi.is_some() {
                    return Err("状态输出包含重复的 UEFI 行".to_owned());
                }
                if tokens.len() != 3 {
                    return Err("UEFI 行格式错误".to_owned());
                }
                let mode = Mode::from_status(tokens[1])
                    .ok_or_else(|| format!("UEFI 档位无效：{}", tokens[1]))?;
                let index = tokens[2]
                    .strip_prefix('(')
                    .and_then(|text| text.strip_suffix(')'))
                    .and_then(parse_u32)
                    .ok_or_else(|| "UEFI 档位编号格式错误".to_owned())?;
                let expected = Mode::ALL
                    .iter()
                    .position(|candidate| *candidate == mode)
                    .ok_or_else(|| "UEFI 档位无效".to_owned())?;
                if index != u32::try_from(expected).unwrap_or(u32::MAX) {
                    return Err("UEFI 档位与编号不一致".to_owned());
                }
                uefi = Some(mode);
            }
            "EC" => {
                if ec.is_some() {
                    return Err("状态输出包含重复的 EC 行".to_owned());
                }
                if tokens.len() != 2 {
                    return Err("EC 行格式错误".to_owned());
                }
                ec = Some(
                    Mode::from_status(tokens[1])
                        .ok_or_else(|| format!("EC 档位无效：{}", tokens[1]))?,
                );
            }
            "rgb" => {
                if tokens.len() != 2 {
                    return Err("状态字段 rgb 格式错误".to_owned());
                }
                let value = parse_hex_u32(tokens[1])
                    .filter(|value| *value <= 0x00ff_ffff)
                    .ok_or_else(|| "状态字段 rgb 数值无效".to_owned())?;
                if fields.insert("rgb".to_owned(), value).is_some() {
                    return Err("状态字段 rgb 重复".to_owned());
                }
            }
            key if STATUS_KEYS.contains(&key) => {
                if tokens.len() != 2 {
                    return Err(format!("状态字段 {key} 格式错误"));
                }
                let value =
                    parse_u32(tokens[1]).ok_or_else(|| format!("状态字段 {key} 数值无效"))?;
                if fields.insert(key.to_owned(), value).is_some() {
                    return Err(format!("状态字段 {key} 重复"));
                }
            }
            key => return Err(format!("状态输出包含未知行：{key}")),
        }
    }

    let ec = ec.ok_or_else(|| "状态输出缺少 EC 档位".to_owned())?;
    let field = |key: &str| -> Result<u32, String> {
        fields
            .get(key)
            .copied()
            .ok_or_else(|| format!("状态输出缺少字段 {key}"))
    };

    let mode_byte = field("mode_byte")?;
    if mode_byte > 0xff || mode_byte & 0xb0 != ec.mode_byte() {
        return Err(format!("mode_byte 与 EC 档位不一致：{mode_byte}"));
    }

    let boost = field("boost")?;
    if boost > 1 || boost != ((mode_byte >> 6) & 1) {
        return Err(format!("boost 字段无效：{boost}"));
    }
    let charge = field("charge")?;
    let charge =
        ChargeProfile::from_index(charge).ok_or_else(|| format!("charge 字段无效：{charge}"))?;
    let fn_lock = field("fn_lock")?;
    if fn_lock > 1 {
        return Err(format!("fn_lock 字段无效：{fn_lock}"));
    }
    let brightness = field("brightness")?;
    let brightness = Brightness::new(u8::try_from(brightness).map_err(|_| "brightness 字段无效")?)
        .map_err(|_| format!("brightness 字段无效：{brightness}"))?;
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

    let rgb = fields
        .get("rgb")
        .copied()
        .filter(|value| *value != 0)
        .map(RgbColor::new)
        .transpose()?;

    Ok(StatusSnapshot {
        uefi_mode: uefi,
        ec_mode: ec,
        mode_byte,
        boost: boost != 0,
        charge,
        fn_lock: fn_lock != 0,
        brightness,
        pl1: field("pl1")?,
        pl2: field("pl2")?,
        pl4: field("pl4")?,
        cpu_fan_raw: field("cpu_fan_raw")?,
        gpu_fan_raw: field("gpu_fan_raw")?,
        manual_active: field("manual_active")? != 0,
        mode_key: field("mode_key")?,
        usb_powershare: field("usb_powershare")? != 0,
        ac_auto_boot: field("ac_auto_boot")? != 0,
        rgb,
    })
}

pub fn parse_sensors(raw: &str) -> Result<SensorsSnapshot, String> {
    let mut cpu = None;
    let mut gpu = None;

    for line in raw.lines() {
        if line.trim().is_empty() {
            return Err("传感器输出包含空行".to_owned());
        }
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

    let (cpu_temp_c, cpu_rpm) = cpu.ok_or_else(|| "缺少 CPU 传感器数据".to_owned())?;
    let (gpu_temp_c, gpu_rpm) = gpu.ok_or_else(|| "缺少 GPU 传感器数据".to_owned())?;
    Ok(SensorsSnapshot {
        cpu_temp_c,
        gpu_temp_c,
        cpu_rpm,
        gpu_rpm,
    })
}

fn parse_vendor(raw: &str) -> Result<Option<u16>, String> {
    if raw == "unknown" {
        return Ok(None);
    }
    let value = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .ok_or_else(|| format!("GPU 厂商格式错误：{raw}"))?;
    u16::from_str_radix(value, 16)
        .map(Some)
        .map_err(|_| format!("GPU 厂商无效：{raw}"))
}

fn parse_kv_pairs(raw: &str, expected: &[&str]) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    for pair in raw.split_whitespace() {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| format!("属性格式错误：{pair}"))?;
        if value.is_empty() {
            return Err(format!("属性 {key} 为空"));
        }
        if !expected.contains(&key) {
            return Err(format!("未知属性：{key}"));
        }
        if values.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(format!("属性 {key} 重复"));
        }
    }
    for key in expected {
        if !values.contains_key(*key) {
            return Err(format!("缺少属性 {key}"));
        }
    }
    Ok(values)
}

pub fn parse_gpu(raw: &str) -> Result<GpuSnapshot, String> {
    let mut panels = Vec::new();
    let mut dynamic_boost_support = Vec::new();
    let mut ac_online = None;
    let mut powerd_visible = None;

    for line in raw.lines() {
        if line.trim().is_empty() {
            return Err("gpu 输出包含空行".to_owned());
        }
        if let Some(rest) = line.strip_prefix("panel ") {
            let (name, attributes) = rest
                .split_once(": ")
                .ok_or_else(|| "GPU panel 行格式错误".to_owned())?;
            if name.is_empty() {
                return Err("GPU panel 名称为空".to_owned());
            }
            let values = parse_kv_pairs(attributes, &["connected", "enabled", "vendor", "owner"])?;
            let owner = values
                .get("owner")
                .cloned()
                .ok_or_else(|| "缺少 GPU panel owner".to_owned())?;
            if !matches!(owner.as_str(), "AMD" | "NVIDIA" | "unknown") {
                return Err(format!("未知 GPU owner：{owner}"));
            }
            panels.push(GpuPanel {
                name: name.to_owned(),
                connected: parse_tri(values.get("connected").map(String::as_str).unwrap_or(""))?,
                enabled: parse_tri(values.get("enabled").map(String::as_str).unwrap_or(""))?,
                vendor: parse_vendor(values.get("vendor").map(String::as_str).unwrap_or(""))?,
                owner,
            });
        } else if let Some(rest) = line.strip_prefix("dynamic_boost_support[") {
            let (index, value) = rest
                .split_once("]: ")
                .ok_or_else(|| "dynamic_boost_support 行格式错误".to_owned())?;
            let index =
                parse_u32(index).ok_or_else(|| "dynamic_boost_support 索引无效".to_owned())?;
            if usize::try_from(index).ok() != Some(dynamic_boost_support.len()) {
                return Err("dynamic_boost_support 索引不连续".to_owned());
            }
            if value.is_empty() {
                return Err("dynamic_boost_support 值为空".to_owned());
            }
            dynamic_boost_support.push(value.to_owned());
        } else if line == "dynamic_boost_support: unknown" {
            if !dynamic_boost_support.is_empty() {
                return Err("dynamic_boost_support 重复".to_owned());
            }
            dynamic_boost_support.push("unknown".to_owned());
        } else if let Some(rest) = line.strip_prefix("ac_online: ") {
            if ac_online.replace(parse_yes_no_unknown(rest)?).is_some() {
                return Err("ac_online 重复".to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("nvidia-powerd: ") {
            if powerd_visible.is_some() {
                return Err("nvidia-powerd 重复".to_owned());
            }
            powerd_visible = Some(match rest {
                "visible" => true,
                "not visible" => false,
                _ => return Err(format!("nvidia-powerd 状态无效：{rest}")),
            });
        } else {
            return Err(format!("gpu 输出包含未知行：{line}"));
        }
    }

    if dynamic_boost_support.is_empty() {
        return Err("gpu 输出缺少 dynamic_boost_support".to_owned());
    }
    Ok(GpuSnapshot {
        panels,
        dynamic_boost_support,
        ac_online: ac_online.ok_or_else(|| "gpu 输出缺少 ac_online".to_owned())?,
        powerd_visible: powerd_visible.ok_or_else(|| "gpu 输出缺少 nvidia-powerd".to_owned())?,
    })
}

fn parse_metric(raw: &str, suffix: &str) -> Result<Option<f64>, String> {
    if raw == "unknown" {
        return Ok(None);
    }
    let value = raw
        .strip_suffix(suffix)
        .ok_or_else(|| format!("数值 {raw} 缺少单位 {suffix}"))?;
    value
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(Some)
        .ok_or_else(|| format!("数值 {raw} 无效"))
}

pub fn parse_boost(raw: &str) -> Result<BoostSnapshot, String> {
    let mut elapsed_secs = None;
    let mut ac_online = None;
    let mut dynamic_boost = None;
    let mut gpus_count = None;
    let mut powerd = None;
    let mut gpus = Vec::new();
    let mut boost_state = None;
    let mut note = None;

    for line in raw.lines() {
        if line.trim().is_empty() {
            return Err("boost 输出包含空行".to_owned());
        }
        if let Some(rest) = line.strip_prefix("t=") {
            let (seconds, ac) = rest
                .split_once("s ac_online: ")
                .ok_or_else(|| "boost 时间行格式错误".to_owned())?;
            if elapsed_secs.is_some() || ac_online.is_some() {
                return Err("boost 时间行重复".to_owned());
            }
            elapsed_secs = Some(
                seconds
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && *value >= 0.0)
                    .ok_or_else(|| "boost 时间无效".to_owned())?,
            );
            ac_online = Some(parse_yes_no_unknown(ac)?);
        } else if let Some(rest) = line.strip_prefix("dynamic_boost: ") {
            if dynamic_boost.is_some() {
                return Err("dynamic_boost 重复".to_owned());
            }
            let (value, tail) = rest
                .rsplit_once(" (gpus=")
                .ok_or_else(|| "dynamic_boost 行格式错误".to_owned())?;
            let count = tail
                .strip_suffix(')')
                .and_then(parse_u32)
                .ok_or_else(|| "dynamic_boost GPU 数量无效".to_owned())?;
            if value.is_empty() {
                return Err("dynamic_boost 值为空".to_owned());
            }
            dynamic_boost = Some(value.to_owned());
            gpus_count = Some(count);
        } else if let Some(rest) = line.strip_prefix("nvidia_powerd: ") {
            if powerd.is_some() {
                return Err("nvidia_powerd 重复".to_owned());
            }
            let values = parse_kv_pairs(rest, &["active", "unit_file", "load"])?;
            powerd = Some(PowerdState {
                active: values.get("active").cloned().unwrap_or_default(),
                unit_file: values.get("unit_file").cloned().unwrap_or_default(),
                load: values.get("load").cloned().unwrap_or_default(),
            });
        } else if let Some(rest) = line.strip_prefix("gpu[") {
            let (index, attributes) = rest
                .split_once("] ")
                .ok_or_else(|| "gpu 遥测行格式错误".to_owned())?;
            let index = parse_u32(index).ok_or_else(|| "gpu 遥测索引无效".to_owned())?;
            if usize::try_from(index).ok() != Some(gpus.len()) {
                return Err("gpu 遥测索引不连续".to_owned());
            }
            let values = parse_kv_pairs(
                attributes,
                &["draw", "limit", "default", "max", "util", "temp"],
            )?;
            gpus.push(GpuTelemetry {
                draw_w: parse_metric(values.get("draw").map(String::as_str).unwrap_or(""), "W")?,
                limit_w: parse_metric(values.get("limit").map(String::as_str).unwrap_or(""), "W")?,
                default_w: parse_metric(
                    values.get("default").map(String::as_str).unwrap_or(""),
                    "W",
                )?,
                max_w: parse_metric(values.get("max").map(String::as_str).unwrap_or(""), "W")?,
                util_percent: parse_metric(
                    values.get("util").map(String::as_str).unwrap_or(""),
                    "%",
                )?,
                temp_c: parse_metric(values.get("temp").map(String::as_str).unwrap_or(""), "°C")?,
            });
        } else if let Some(rest) = line.strip_prefix("boost_state: ") {
            if boost_state.is_some() {
                return Err("boost_state 重复".to_owned());
            }
            if rest.is_empty() {
                return Err("boost_state 为空".to_owned());
            }
            boost_state = Some(rest.to_owned());
        } else if let Some(rest) = line.strip_prefix("note: ") {
            if note.is_some() {
                return Err("note 重复".to_owned());
            }
            note = Some(rest.to_owned());
        } else {
            return Err(format!("boost 输出包含未知行：{line}"));
        }
    }

    let dynamic_boost = dynamic_boost.ok_or_else(|| "boost 输出缺少 dynamic_boost".to_owned())?;
    let gpus_count = gpus_count.ok_or_else(|| "boost 输出缺少 GPU 数量".to_owned())?;
    if usize::try_from(gpus_count).ok() != Some(gpus.len()) {
        return Err("GPU 数量与 gpu[] 行不一致".to_owned());
    }
    Ok(BoostSnapshot {
        elapsed_secs,
        ac_online: ac_online.ok_or_else(|| "boost 输出缺少 ac_online".to_owned())?,
        dynamic_boost,
        gpus,
        powerd: powerd.ok_or_else(|| "boost 输出缺少 nvidia_powerd".to_owned())?,
        boost_state: boost_state.ok_or_else(|| "boost 输出缺少 boost_state".to_owned())?,
        note,
    })
}

fn parse_curve_level(line: &str, expected: usize) -> Result<CurveLevel, String> {
    // The real CLI prints full-width parentheses without a space: `30%（raw 60）`.
    // Normalise both forms before splitting.
    let normalized = line
        .replace('（', "(")
        .replace('）', ")")
        .replace("% (raw ", "%(raw ");
    let (index, rest) = normalized
        .split_once(':')
        .ok_or_else(|| "曲线档位缺少冒号".to_owned())?;
    let index = parse_u32(index.trim()).ok_or_else(|| "曲线档位索引无效".to_owned())?;
    if usize::try_from(index).ok() != Some(expected) {
        return Err("曲线档位索引不连续".to_owned());
    }
    let (temperature, rest) = rest
        .trim()
        .split_once(" -> ")
        .ok_or_else(|| "曲线档位缺少箭头".to_owned())?;
    let (duty, raw) = rest
        .split_once("%(raw ")
        .ok_or_else(|| "曲线档位缺少 raw 值".to_owned())?;
    let duty = parse_u32(duty.trim())
        .filter(|value| *value <= 100)
        .ok_or_else(|| "曲线占空比无效".to_owned())?;
    let raw = raw
        .trim_end_matches(')')
        .trim()
        .parse::<u16>()
        .map_err(|_| "曲线 raw 值无效".to_owned())?;
    if raw != u16::try_from(duty).unwrap_or(u16::MAX) * 2 {
        return Err("曲线 raw 值与占空比不一致".to_owned());
    }

    let (rise, fall) = if expected == 0 {
        if temperature.trim().trim_end_matches("°C") != "0" {
            return Err("曲线首档必须为 0°C".to_owned());
        }
        (0, 0)
    } else {
        let (rise, fall) = temperature
            .trim()
            .split_once('/')
            .ok_or_else(|| "曲线档位缺少 rise/fall".to_owned())?;
        let rise = rise
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|value| *value <= 100)
            .ok_or_else(|| "曲线升温阈值无效".to_owned())?;
        let fall = fall
            .trim()
            .trim_end_matches("°C")
            .trim_end_matches('°')
            .trim_end_matches('C')
            .parse::<u8>()
            .ok()
            .filter(|value| *value <= 100)
            .ok_or_else(|| "曲线降温阈值无效".to_owned())?;
        (rise, fall)
    };

    Ok(CurveLevel {
        rise,
        fall,
        duty: u8::try_from(duty).map_err(|_| "曲线占空比无效".to_owned())?,
    })
}

fn validate_curve(levels: &[CurveLevel]) -> Result<(), String> {
    if !(2..=16).contains(&levels.len()) {
        return Err("曲线档位必须为 2 到 16 档".to_owned());
    }
    for (index, level) in levels.iter().enumerate() {
        if index == 0 {
            if level.rise != 0 || level.fall != 0 {
                return Err("曲线首档必须为 0/0".to_owned());
            }
        } else {
            if level.rise <= level.fall {
                return Err("曲线升温阈值必须大于降温阈值".to_owned());
            }
            let previous = levels[index - 1];
            if level.rise < previous.rise || level.fall < previous.fall {
                return Err("曲线温度阈值必须单调不减".to_owned());
            }
            if level.duty < previous.duty {
                return Err("曲线占空比必须单调不减".to_owned());
            }
        }
    }
    if levels.last().is_none_or(|level| level.duty != 100) {
        return Err("曲线末档占空比必须为 100".to_owned());
    }
    Ok(())
}

pub fn parse_curve(raw: &str) -> Result<CurveSnapshot, String> {
    let lines: Vec<_> = raw.lines().collect();
    if lines.is_empty() {
        return Err("曲线输出为空".to_owned());
    }
    let mut cpu = None;
    let mut gpu = None;
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].trim();
        let (device, rest) = if let Some(rest) = line.strip_prefix("CPU 离线曲线 ") {
            ("CPU", rest)
        } else if let Some(rest) = line.strip_prefix("GPU 离线曲线 ") {
            ("GPU", rest)
        } else {
            return Err(format!("曲线输出包含未知行：{line}"));
        };
        let count = rest
            .split_whitespace()
            .next()
            .and_then(parse_u32)
            .ok_or_else(|| "曲线档位数量无效".to_owned())?;
        let count = usize::try_from(count).map_err(|_| "曲线档位数量无效".to_owned())?;
        if !(2..=16).contains(&count) {
            return Err("曲线档位数量必须为 2 到 16".to_owned());
        }
        index += 1;
        let mut levels = Vec::with_capacity(count);
        for expected in 0..count {
            let level = lines
                .get(index)
                .ok_or_else(|| "曲线输出提前结束".to_owned())?;
            levels.push(parse_curve_level(level, expected)?);
            index += 1;
        }
        validate_curve(&levels)?;
        match device {
            "CPU" => {
                if cpu.replace(levels).is_some() {
                    return Err("CPU 曲线重复".to_owned());
                }
            }
            "GPU" => {
                if gpu.replace(levels).is_some() {
                    return Err("GPU 曲线重复".to_owned());
                }
            }
            _ => unreachable!(),
        }
    }
    Ok(CurveSnapshot {
        cpu: cpu.ok_or_else(|| "缺少 CPU 曲线".to_owned())?,
        gpu: gpu.ok_or_else(|| "缺少 GPU 曲线".to_owned())?,
    })
}

pub fn parse_snapshot(
    status: &str,
    sensors: &str,
    gpu: &str,
    boost: &str,
    curve: &str,
) -> Result<Snapshot, String> {
    Ok(Snapshot {
        curve_available: false,
        limits_available: false,
        mux_saved: None,
        mux_references: false,
        status: parse_status(status).map_err(|error| format!("status: {error}"))?,
        sensors: parse_sensors(sensors).map_err(|error| format!("sensors: {error}"))?,
        gpu: parse_gpu(gpu).map_err(|error| format!("gpu: {error}"))?,
        boost: parse_boost(boost).map_err(|error| format!("boost: {error}"))?,
        curve: parse_curve(curve).map_err(|error| format!("curve: {error}"))?,
    })
}

#[cfg(test)]
pub(crate) const STATUS_SAMPLE: &str = "UEFI office (0)\n\
EC office\n\
mode_byte 160\n\
boost 0\n\
charge 0\n\
fn_lock 0\n\
brightness 0\n\
pl1 35\n\
pl2 45\n\
pl4 100\n\
cpu_fan_raw 64\n\
gpu_fan_raw 60\n\
manual_active 0\n\
mode_key 3\n\
usb_powershare 0\n\
ac_auto_boot 0\n";

#[cfg(test)]
pub(crate) const SENSORS_SAMPLE: &str = "CPU 52 °C  2200 RPM\nGPU 39.5 °C  1900 RPM\n";

#[cfg(test)]
pub(crate) const GPU_SAMPLE: &str = "panel card0-eDP-1: connected=yes enabled=yes vendor=0x1002 owner=AMD\n\
panel card1-eDP-2: connected=no enabled=no vendor=0x10de owner=unknown\n\
dynamic_boost_support[0]: Supported\n\
ac_online: yes\n\
nvidia-powerd: not visible\n";

#[cfg(test)]
pub(crate) const BOOST_SAMPLE: &str = "t=0.00s ac_online: yes\n\
dynamic_boost: Supported (gpus=1)\n\
nvidia_powerd: active=inactive unit_file=static load=loaded\n\
gpu[0] draw=18.4W limit=80W default=70W max=115W util=10% temp=39°C\n\
boost_state: not_above_default（可用读数未超过默认值）\n\
note: 只读采样，不推断原因；未改服务、EC、固件，未生成负载\n";

#[cfg(test)]
pub(crate) const CURVE_SAMPLE: &str = "CPU 离线曲线 4 档（未访问硬件）\n\
  0: 0°C -> 30%（raw 60）\n\
  1: 55/50°C -> 45%（raw 90）\n\
  2: 75/70°C -> 80%（raw 160）\n\
  3: 85/80°C -> 100%（raw 200）\n\
GPU 离线曲线 4 档（未访问硬件）\n\
  0: 0°C -> 30%（raw 60）\n\
  1: 50/45°C -> 50%（raw 100）\n\
  2: 70/65°C -> 80%（raw 160）\n\
  3: 80/75°C -> 100%（raw 200）\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_sample() {
        let status = parse_status(STATUS_SAMPLE).unwrap();
        assert_eq!(status.uefi_mode, Some(Mode::Office));
        assert_eq!(status.ec_mode, Mode::Office);
        assert_eq!(status.mode_byte, 0xa0);
        assert!(!status.boost);
        assert_eq!(status.charge, ChargeProfile::HighCapacity);
        assert_eq!(status.brightness.get(), 0);
        assert_eq!(status.pl1, 35);
        assert_eq!(status.pl2, 45);
        assert_eq!(status.pl4, 100);
        assert_eq!(status.cpu_fan_raw, 64);
        assert_eq!(status.gpu_fan_raw, 60);
        assert!(!status.manual_active);
        assert_eq!(status.mode_key, 3);
    }

    #[test]
    fn status_accepts_balance_and_turbo_bytes() {
        let balance = STATUS_SAMPLE
            .replace("UEFI office (0)", "UEFI balance (1)")
            .replace("EC office", "EC balance")
            .replace("mode_byte 160", "mode_byte 64")
            .replace("boost 0", "boost 1")
            .replace("charge 0", "charge 1")
            .replace("fn_lock 0", "fn_lock 1")
            .replace("brightness 0", "brightness 4");
        let status = parse_status(&balance).unwrap();
        assert_eq!(status.ec_mode, Mode::Balance);
        assert_eq!(status.uefi_mode, Some(Mode::Balance));
        assert!(status.boost);
        assert_eq!(status.charge, ChargeProfile::Balanced);
        assert!(status.fn_lock);
        assert_eq!(status.brightness.get(), 4);

        let turbo = STATUS_SAMPLE
            .replace("EC office", "EC turbo")
            .replace("mode_byte 160", "mode_byte 16");
        assert_eq!(parse_status(&turbo).unwrap().ec_mode, Mode::Turbo);
    }

    #[test]
    fn status_rejects_unknown_duplicate_and_inconsistent_fields() {
        for bad in [
            STATUS_SAMPLE.replace("boost 0", "boost 1"),
            format!("{STATUS_SAMPLE}boost 0\n"),
            format!("{STATUS_SAMPLE}EC office\n"),
            format!("{STATUS_SAMPLE}UEFI office (0)\n"),
            format!("{STATUS_SAMPLE}extra 1\n"),
            STATUS_SAMPLE.replace("gpu_fan_raw 60\n", ""),
            STATUS_SAMPLE.replace("EC office", "EC gaming"),
            STATUS_SAMPLE.replace("mode_byte 160", "mode_byte 0"),
            STATUS_SAMPLE.replace("mode_byte 160", "mode_byte 0160"),
            STATUS_SAMPLE.replace("mode_byte 160", "mode_byte -1"),
            STATUS_SAMPLE.replace("boost 0", "boost 2"),
            STATUS_SAMPLE.replace("charge 0", "charge 3"),
            STATUS_SAMPLE.replace("fn_lock 0", "fn_lock 2"),
            STATUS_SAMPLE.replace("brightness 0", "brightness 5"),
            STATUS_SAMPLE.replace("manual_active 0", "manual_active 2"),
            STATUS_SAMPLE.replace("cpu_fan_raw 64", "cpu_fan_raw 256"),
            STATUS_SAMPLE.replace("UEFI office (0)", "UEFI balance (0)"),
            STATUS_SAMPLE.replace("UEFI office (0)", "UEFI office 0"),
            format!("{STATUS_SAMPLE}\n"),
        ] {
            assert!(parse_status(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_optional_status_rgb() {
        let status = parse_status(&format!("{STATUS_SAMPLE}rgb 40c8e0\n")).unwrap();
        assert_eq!(status.rgb.unwrap().hex(), "40c8e0");
        let off = parse_status(&format!("{STATUS_SAMPLE}rgb 000000\n")).unwrap();
        assert!(off.rgb.is_none());
        assert!(parse_status(&format!("{STATUS_SAMPLE}rgb 12345\n")).is_err());
    }

    #[test]
    fn parses_sensors_sample() {
        let sensors = parse_sensors(SENSORS_SAMPLE).unwrap();
        assert_eq!(sensors.cpu_temp_c, 52.0);
        assert_eq!(sensors.gpu_temp_c, 39.5);
        assert_eq!(sensors.cpu_rpm, 2200);
        assert_eq!(sensors.gpu_rpm, 1900);

        let negative = parse_sensors("CPU -2.25 °C 0 RPM\nGPU 40 °C 1 RPM\n").unwrap();
        assert_eq!(negative.cpu_temp_c, -2.25);
        assert_eq!(negative.gpu_rpm, 1);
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
        ] {
            assert!(parse_sensors(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_gpu_sample() {
        let gpu = parse_gpu(GPU_SAMPLE).unwrap();
        assert_eq!(gpu.panels.len(), 2);
        assert_eq!(gpu.panels[0].name, "card0-eDP-1");
        assert_eq!(gpu.panels[0].connected, Some(true));
        assert_eq!(gpu.panels[0].enabled, Some(true));
        assert_eq!(gpu.panels[0].vendor, Some(0x1002));
        assert_eq!(gpu.panels[0].owner, "AMD");
        assert_eq!(gpu.panels[1].connected, Some(false));
        assert_eq!(gpu.panels[1].vendor, Some(0x10de));
        assert_eq!(gpu.dynamic_boost_support, vec!["Supported"]);
        assert_eq!(gpu.ac_online, Some(true));
        assert!(!gpu.powerd_visible);
    }

    #[test]
    fn rejects_bad_gpu() {
        for bad in [
            "",
            "panel card0-eDP-1: connected=yes enabled=yes vendor=0x1002\n",
            "panel card0-eDP-1: connected=maybe enabled=yes vendor=0x1002 owner=AMD\n",
            "panel card0-eDP-1: connected=yes enabled=yes vendor=1002 owner=AMD\n",
            "panel card0-eDP-1: connected=yes enabled=yes vendor=0x1002 owner=Intel\n",
            "panel card0-eDP-1: connected=yes enabled=yes vendor=0x1002 owner=AMD extra=1\n",
            "dynamic_boost_support[1]: Supported\n",
            "dynamic_boost_support[0]: Supported\ndynamic_boost_support[0]: Supported\n",
            "dynamic_boost_support[0]: Supported\nac_online: yes\n",
            "dynamic_boost_support[0]: Supported\nac_online: maybe\nnvidia-powerd: visible\n",
            "dynamic_boost_support[0]: Supported\nac_online: yes\nnvidia-powerd: hidden\n",
        ] {
            let result = parse_gpu(bad);
            assert!(result.is_err(), "{bad:?}");
        }
        assert!(
            parse_gpu(
                "dynamic_boost_support: unknown\nac_online: unknown\nnvidia-powerd: not visible\n"
            )
            .is_ok()
        );
    }

    #[test]
    fn parses_boost_sample() {
        let boost = parse_boost(BOOST_SAMPLE).unwrap();
        assert_eq!(boost.elapsed_secs, Some(0.0));
        assert_eq!(boost.ac_online, Some(true));
        assert_eq!(boost.dynamic_boost, "Supported");
        assert_eq!(boost.gpus.len(), 1);
        assert_eq!(boost.gpus[0].draw_w, Some(18.4));
        assert_eq!(boost.gpus[0].limit_w, Some(80.0));
        assert_eq!(boost.gpus[0].default_w, Some(70.0));
        assert_eq!(boost.gpus[0].max_w, Some(115.0));
        assert_eq!(boost.gpus[0].util_percent, Some(10.0));
        assert_eq!(boost.gpus[0].temp_c, Some(39.0));
        assert_eq!(boost.powerd.active, "inactive");
        assert_eq!(boost.powerd.unit_file, "static");
        assert_eq!(boost.powerd.load, "loaded");
        assert!(boost.boost_state.starts_with("not_above_default"));
        assert!(boost.note.is_some());
    }

    #[test]
    fn parses_boost_without_gpu_and_unknown_metrics() {
        let boost = parse_boost(
            "t=0.00s ac_online: unknown\n\
dynamic_boost: unknown (gpus=0)\n\
nvidia_powerd: active=unknown unit_file=not-found load=not-found\n\
boost_state: unavailable（缺失、多 GPU 或无法读取）\n",
        )
        .unwrap();
        assert!(boost.gpus.is_empty());
        assert_eq!(boost.ac_online, None);
        assert_eq!(boost.dynamic_boost, "unknown");
    }

    #[test]
    fn rejects_bad_boost() {
        for bad in [
            String::new(),
            "t=0.00s ac_online: yes\n".to_owned(),
            BOOST_SAMPLE.replace("gpus=1", "gpus=2"),
            BOOST_SAMPLE.replace("gpu[0]", "gpu[1]"),
            BOOST_SAMPLE.replace("draw=18.4W", "draw=18.4"),
            BOOST_SAMPLE.replace("util=10%", "util=10"),
            BOOST_SAMPLE.replace("temp=39°C", "temp=39C"),
            BOOST_SAMPLE.replace("active=inactive", "active="),
            BOOST_SAMPLE.replace("unit_file=static", "unit_file=static extra=1"),
            BOOST_SAMPLE.replace("boost_state: ", "state: "),
            format!("{BOOST_SAMPLE}\n"),
        ] {
            assert!(parse_boost(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_curve_sample() {
        let curve = parse_curve(CURVE_SAMPLE).unwrap();
        assert_eq!(curve.cpu.len(), 4);
        assert_eq!(curve.gpu.len(), 4);
        assert_eq!(
            curve.cpu[0],
            CurveLevel {
                rise: 0,
                fall: 0,
                duty: 30
            }
        );
        assert_eq!(
            curve.cpu[1],
            CurveLevel {
                rise: 55,
                fall: 50,
                duty: 45
            }
        );
        assert_eq!(curve.gpu[3].duty, 100);
    }

    #[test]
    fn rejects_bad_curve() {
        for bad in [
            String::new(),
            "CPU 离线曲线 4 档（未访问硬件）\n".to_owned(),
            CURVE_SAMPLE.replace("raw 60", "raw 61"),
            CURVE_SAMPLE.replace("55/50°C", "50/55°C"),
            CURVE_SAMPLE.replace("45%（raw 90）", "20%（raw 40）"),
            CURVE_SAMPLE.replace("CPU 离线曲线 4 档", "CPU 离线曲线 1 档"),
            CURVE_SAMPLE.replace("GPU 离线曲线 4 档", "DISK 离线曲线 4 档"),
            format!("{CURVE_SAMPLE}extra\n"),
        ] {
            assert!(parse_curve(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_full_snapshot() {
        let snapshot = parse_snapshot(
            STATUS_SAMPLE,
            SENSORS_SAMPLE,
            GPU_SAMPLE,
            BOOST_SAMPLE,
            CURVE_SAMPLE,
        )
        .unwrap();
        assert_eq!(snapshot.status.ec_mode, Mode::Office);
        assert_eq!(snapshot.sensors.cpu_rpm, 2200);
        assert_eq!(snapshot.gpu.panels.len(), 2);
        assert_eq!(snapshot.boost.gpus[0].draw_w, Some(18.4));
        assert_eq!(snapshot.curve.cpu.len(), 4);
    }

    #[test]
    fn parses_reviewer_captured_cli_fixtures() {
        let snapshot = parse_snapshot(
            include_str!("../../fixtures/status.txt"),
            include_str!("../../fixtures/sensors.txt"),
            include_str!("../../fixtures/gpu.txt"),
            include_str!("../../fixtures/boost.txt"),
            include_str!("../../fixtures/curve.txt"),
        )
        .expect("reviewer fixtures must parse");

        assert_eq!(snapshot.status.uefi_mode, Some(Mode::Office));
        assert_eq!(snapshot.status.ec_mode, Mode::Turbo);
        assert_eq!(snapshot.status.mode_byte, 0x10);
        assert!(!snapshot.status.boost);
        assert_eq!(snapshot.status.charge, ChargeProfile::HighCapacity);
        assert_eq!(snapshot.status.brightness.get(), 0);
        assert_eq!(snapshot.status.cpu_fan_raw, 60);
        assert_eq!(snapshot.status.gpu_fan_raw, 60);

        assert_eq!(snapshot.sensors.cpu_temp_c, 53.0);
        assert_eq!(snapshot.sensors.gpu_temp_c, 37.0);
        assert_eq!(snapshot.sensors.cpu_rpm, 2030);
        assert_eq!(snapshot.sensors.gpu_rpm, 1939);

        assert_eq!(snapshot.gpu.panels.len(), 2);
        assert_eq!(snapshot.gpu.panels[0].name, "card1-eDP-1");
        assert_eq!(snapshot.gpu.panels[0].owner, "unknown");
        assert_eq!(snapshot.gpu.panels[1].vendor, Some(0x10de));
        assert_eq!(snapshot.gpu.dynamic_boost_support, vec!["Supported"]);
        assert_eq!(snapshot.gpu.ac_online, Some(true));
        assert!(!snapshot.gpu.powerd_visible);

        assert_eq!(snapshot.boost.gpus.len(), 1);
        let telemetry = &snapshot.boost.gpus[0];
        assert_eq!(telemetry.draw_w, Some(12.35));
        assert_eq!(
            telemetry.limit_w, None,
            "limit=unknown must stay unavailable"
        );
        assert_eq!(telemetry.default_w, Some(115.0));
        assert_eq!(telemetry.max_w, Some(140.0));
        assert_eq!(telemetry.util_percent, Some(43.0));
        assert_eq!(telemetry.temp_c, Some(41.0));
        assert_eq!(snapshot.boost.powerd.active, "inactive");
        assert_eq!(snapshot.boost.powerd.unit_file, "disabled");
        assert_eq!(snapshot.boost.powerd.load, "loaded");

        assert_eq!(snapshot.curve.cpu.len(), 4);
        assert_eq!(snapshot.curve.gpu.len(), 4);
        assert_eq!(
            snapshot.curve.cpu[1],
            CurveLevel {
                rise: 55,
                fall: 50,
                duty: 45
            }
        );
        assert_eq!(
            snapshot.curve.gpu[2],
            CurveLevel {
                rise: 70,
                fall: 65,
                duty: 80
            }
        );
    }

    #[test]
    fn full_snapshot_names_the_failing_command() {
        let error = parse_snapshot(STATUS_SAMPLE, "bad", GPU_SAMPLE, BOOST_SAMPLE, CURVE_SAMPLE)
            .unwrap_err();
        assert!(error.starts_with("sensors:"), "{error}");
    }
}
