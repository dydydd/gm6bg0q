//! 只读健康检查与用户手动挂起后的唤醒核对。
use gm6bg0q::firmware::{MODES, saved};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};
const SERVICE: &str = "gm6bg0q-hotkey.service";
const CONFLICTS: &[&str] = &[
    "uniwill_wmi",
    "tuxedo_keyboard",
    "tuxedo_io",
    "clevo_wmi",
    "clevo_acpi",
    "mechrevo_wmi",
];
const RECOVERY: Duration = Duration::from_secs(5);
const FIELD_NAMES: [&str; 9] = [
    "profile",
    "mode_byte",
    "boost",
    "charge",
    "fn_lock",
    "brightness",
    "pl1",
    "pl2",
    "pl4",
];

fn decode_mode(byte: u32) -> Option<u32> {
    match byte & 0xb0 {
        0xa0 => Some(0),
        0x00 => Some(1),
        0x10 => Some(2),
        _ => None,
    }
}
fn check_mode(profile: u32, mode_byte: u32, boost: u32) -> io::Result<()> {
    if profile > 2 || boost > 1 || mode_byte > 255 {
        return Err(io::Error::other("档位、boost 或模式字节超出范围"));
    }
    if decode_mode(mode_byte) != Some(profile) {
        return Err(io::Error::other("档位与模式字节不一致"));
    }
    if ((mode_byte & 0x40) != 0) != (boost == 1) {
        return Err(io::Error::other("boost 与模式字节不一致"));
    }
    Ok(())
}
fn valid_ap_status(value: u32) -> bool {
    matches!(value, 1 | 5 | 129)
}
fn normalize_ap_status(value: u32) -> u32 {
    value & 1
}
fn validate_binding(dev: &Path) -> io::Result<()> {
    let parent = dev
        .parent()
        .ok_or_else(|| io::Error::other("无效的驱动路径"))?;
    let link = fs::read_link(parent.join("driver")).map_err(|_| io::Error::other("WMI 未绑定"))?;
    if link.file_name().and_then(|n| n.to_str()) != Some("gm6bg0q") {
        return Err(io::Error::other("WMI 绑定不是 gm6bg0q"));
    }
    for name in CONFLICTS {
        for base in [
            "/sys/module",
            "/sys/bus/wmi/drivers",
            "/sys/bus/platform/drivers",
        ] {
            if Path::new(base).join(name).exists() {
                return Err(io::Error::other("存在冲突驱动或模块"));
            }
        }
    }
    Ok(())
}
fn bounded(dev: &Path, key: &str, max: u32) -> io::Result<u32> {
    let value = super::number(dev, key)?;
    if value > max {
        return Err(io::Error::other("驱动属性超出范围"));
    }
    Ok(value)
}
fn systemctl() -> io::Result<String> {
    let out = Command::new("/usr/bin/systemctl")
        .env_clear()
        .args(["show", "-p", "ActiveState", "--value", SERVICE])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other("热键服务状态查询失败"));
    }
    let state = String::from_utf8(out.stdout).map_err(|_| io::Error::other("状态编码异常"))?;
    let state = state.trim().to_owned();
    if state != "active" {
        return Err(io::Error::other("热键服务未运行"));
    }
    Ok(state)
}
fn hwmon(dev: &Path) -> io::Result<PathBuf> {
    let hw = super::unique(&dev.with_file_name("hwmon"), |n| n.starts_with("hwmon"))?;
    let name = fs::read_to_string(hw.join("name"))?;
    if name.trim() != "gm6bg0q" {
        return Err(io::Error::other("未知 hwmon 设备"));
    }
    Ok(hw)
}
struct Stable {
    ap_status: u32,
    vals: [u32; 9],
    service: String,
    uefi: Vec<u8>,
}
struct Volatile {
    temps: [i64; 2],
    fans: [i64; 2],
}
fn metric(path: &Path) -> io::Result<i64> {
    fs::read_to_string(path)?
        .trim()
        .parse()
        .map_err(|_| io::Error::other("传感器数值异常"))
}
fn diff_names(before: &Stable, after: &Stable) -> Vec<&'static str> {
    let mut names = Vec::new();
    if normalize_ap_status(before.ap_status) != normalize_ap_status(after.ap_status) {
        names.push("ap_status");
    }
    for (index, name) in FIELD_NAMES.iter().enumerate() {
        if before.vals[index] != after.vals[index] {
            names.push(name);
        }
    }
    if before.service != after.service {
        names.push("service");
    }
    if before.uefi != after.uefi {
        names.push("uefi");
    }
    names
}
fn sample() -> io::Result<(Stable, Volatile)> {
    let dev = super::discover(Path::new("/sys/bus/wmi/devices"))?;
    validate_binding(&dev)?;
    let service = systemctl()?;
    let ap_raw = super::number(&dev, "ap_status")?;
    if !valid_ap_status(ap_raw) {
        return Err(io::Error::other("AP 热键状态未就绪"));
    }
    let profile = bounded(&dev, "profile", 2)?;
    let mode_byte = bounded(&dev, "mode_byte", 255)?;
    let boost = bounded(&dev, "boost", 1)?;
    check_mode(profile, mode_byte, boost)?;
    let vals = [
        profile,
        mode_byte,
        boost,
        bounded(&dev, "charge", 2)?,
        bounded(&dev, "fn_lock", 1)?,
        bounded(&dev, "brightness", 4)?,
        bounded(&dev, "pl1", 255)?,
        bounded(&dev, "pl2", 255)?,
        bounded(&dev, "pl4", 255)?,
    ];
    let uefi = fs::read(super::persist::EFI)?;
    let _ = saved(&uefi).map_err(io::Error::other)?;
    let stable = Stable {
        ap_status: ap_raw,
        vals,
        service,
        uefi,
    };
    let hw = hwmon(&dev)?;
    let temps = [
        metric(&hw.join("temp1_input"))?,
        metric(&hw.join("temp2_input"))?,
    ];
    let fans = [
        metric(&hw.join("fan1_input"))?,
        metric(&hw.join("fan2_input"))?,
    ];
    if temps.iter().any(|t| !(-40_000..=150_000).contains(t))
        || fans.iter().any(|f| !(0..=100_000).contains(f))
    {
        return Err(io::Error::other("传感器读数超出范围"));
    }
    Ok((stable, Volatile { temps, fans }))
}
/// 只读检查驱动绑定、热键服务、EC 状态、传感器和固件变量。
pub fn check() -> io::Result<()> {
    let (stable, volatile) = sample()?;
    let firmware = saved(&stable.uefi).map_err(io::Error::other)?;
    super::line(format_args!("绑定 gm6bg0q，热键服务 {}", stable.service))?;
    super::line(format_args!(
        "EC {}，模式字节 0x{:02x}，boost {}，AP {}",
        MODES[stable.vals[0] as usize], stable.vals[1], stable.vals[2], stable.ap_status
    ))?;
    super::line(format_args!("UEFI {}", MODES[firmware as usize]))?;
    super::line(format_args!(
        "PL1/PL2/PL4 {}/{}/{}，充电档 {}，Fn 锁 {}，背光 {}",
        stable.vals[6],
        stable.vals[7],
        stable.vals[8],
        stable.vals[3],
        stable.vals[4],
        stable.vals[5]
    ))?;
    super::line(format_args!(
        "CPU {:.1} °C  {} RPM",
        volatile.temps[0] as f64 / 1000.0,
        volatile.fans[0]
    ))?;
    super::line(format_args!(
        "GPU {:.1} °C  {} RPM",
        volatile.temps[1] as f64 / 1000.0,
        volatile.fans[1]
    ))?;
    Ok(())
}
fn read_success() -> io::Result<u64> {
    let text = fs::read_to_string("/sys/power/suspend_stats/success")
        .map_err(|error| io::Error::new(error.kind(), "无法读取挂起统计节点"))?;
    text.trim()
        .parse()
        .map_err(|_| io::Error::other("挂起统计数值异常"))
}
fn resumed(before: u64, after: u64) -> bool {
    after > before
}
/// 由用户手动触发挂起；本函数只读监听，绝不代用户休眠。
pub fn watch_resume(seconds: u32) -> io::Result<()> {
    if seconds == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "等待秒数必须大于零",
        ));
    }
    let (base, _) = sample()?;
    let count0 = read_success()?;
    super::line(format_args!(
        "已记录当前状态，请手动挂起电脑，等待唤醒（最长 {seconds} 秒）"
    ))?;
    let start = Instant::now();
    let deadline = start + Duration::from_secs(u64::from(seconds));
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "等待挂起超时"));
        }
        let count = read_success()?;
        if count < count0 {
            return Err(io::Error::other("挂起统计计数回退"));
        }
        if resumed(count0, count) {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        thread::sleep(left.min(Duration::from_millis(100)));
    }
    let recovery = Instant::now() + RECOVERY;
    let (mut diff, mut last) = (None, None);
    loop {
        match sample() {
            Ok((post, now)) => {
                let names = diff_names(&base, &post);
                if names.is_empty() {
                    super::line(format_args!(
                        "已唤醒且稳定状态一致，CPU {:.1} °C {} RPM，GPU {:.1} °C {} RPM",
                        now.temps[0] as f64 / 1000.0,
                        now.fans[0],
                        now.temps[1] as f64 / 1000.0,
                        now.fans[1]
                    ))?;
                    return Ok(());
                }
                diff = Some(names);
            }
            Err(error) => last = Some(error),
        }
        if Instant::now() >= recovery {
            return Err(match diff {
                Some(names) => {
                    io::Error::other(format!("唤醒后稳定设置变化: {}", names.join(", ")))
                }
                None => last.unwrap_or_else(|| io::Error::other("设备恢复超时")),
            });
        }
        thread::sleep(Duration::from_millis(100));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn stable() -> Stable {
        Stable {
            ap_status: 1,
            vals: [0; 9],
            service: "active".to_owned(),
            uefi: vec![1, 2, 3],
        }
    }

    #[test]
    fn mode_and_boost_validation() {
        assert!(check_mode(0, 0xa0, 0).is_ok());
        assert!(check_mode(0, 0xe0, 1).is_ok());
        assert!(check_mode(1, 0x00, 0).is_ok());
        assert!(check_mode(2, 0x50, 1).is_ok());
        assert!(check_mode(2, 0x10, 0).is_ok());
        assert!(check_mode(2, 0x10, 1).is_err());
        assert!(check_mode(0, 0x00, 0).is_err());
        assert!(check_mode(1, 0x30, 0).is_err());
        assert!(check_mode(0, 0x140, 0).is_err());
        assert_eq!(decode_mode(0xa5), Some(0));
        assert_eq!((decode_mode(0x15), decode_mode(0x30)), (Some(2), None));
    }

    #[test]
    fn ap_status_accepts_only_known_values_and_ignores_upper_bit() {
        for value in [1, 5, 129] {
            assert!(valid_ap_status(value));
        }
        for value in [0, 4, 133, 176, 257] {
            assert!(!valid_ap_status(value));
        }
        assert_eq!(normalize_ap_status(129), normalize_ap_status(1));
        assert_eq!(normalize_ap_status(5), normalize_ap_status(1));
    }

    #[test]
    fn diff_reports_changed_names_only() {
        let base = stable();
        assert!(diff_names(&base, &stable()).is_empty());
        let mut after = stable();
        after.ap_status = 0;
        after.vals[0] = 1;
        after.vals[2] = 1;
        after.service = "inactive".to_owned();
        after.uefi = vec![1, 2, 4];
        assert_eq!(
            diff_names(&base, &after),
            ["ap_status", "profile", "boost", "service", "uefi"]
        );
    }

    #[test]
    fn counters_require_increment() {
        assert!(resumed(0, 1));
        assert!(!resumed(1, 1));
        assert!(!resumed(2, 1));
    }
}
