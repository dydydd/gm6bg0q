use std::fs;
use std::process::Command;
use std::string::String;
use std::vec::Vec;

#[derive(Default, Debug, PartialEq)]
struct Journal {
    last_close: Option<f64>,
    paired_suppression: Option<f64>,
    last_suppression: Option<f64>,
    unexpected: Option<f64>,
}

#[doc = "Read-only lid, external display, sleep and log diagnostics."]
pub fn report() -> std::io::Result<()> {
    super::line(format_args!("合盖睡眠诊断（只读）"))?;
    let mut lids = Vec::new();
    let mut lid_ok = false;
    if let Ok(dir) = fs::read_dir("/proc/acpi/button/lid") {
        lid_ok = true;
        for e in dir.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(t) = fs::read_to_string(e.path().join("state")) else {
                continue;
            };
            if let Some(closed) = parse_lid_state(&t) {
                let s = if closed { "闭合" } else { "打开" };
                lids.push(format!("{name}={s}"));
            }
        }
    }
    if !lid_ok || lids.is_empty() {
        super::line(format_args!(
            "上盖（当前）: 不可用（无法解析 /proc/acpi/button/lid）"
        ))?;
    } else {
        super::line(format_args!("上盖（当前）: {}", lids.join(", ")))?;
    }
    let mut displays = Vec::new();
    let mut drm_ok = false;
    if let Ok(dir) = fs::read_dir("/sys/class/drm") {
        drm_ok = true;
        for e in dir.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(c) = connector_name(&name).map(str::to_owned) else {
                continue;
            };
            if !is_external(&c) {
                continue;
            }
            let base = e.path();
            let st = fs::read_to_string(base.join("status")).unwrap_or_default();
            let en = fs::read_to_string(base.join("enabled")).unwrap_or_default();
            if st.trim() == "connected" && en.trim() == "enabled" {
                displays.push(c);
            }
        }
        displays.sort();
    }
    if !drm_ok {
        super::line(format_args!(
            "外接屏（当前）: 不可用（无法读取 /sys/class/drm）"
        ))?;
    } else if displays.is_empty() {
        super::line(format_args!("外接屏（当前已连接且启用）: 无"))?;
    } else {
        super::line(format_args!(
            "外接屏（当前已连接且启用）: {}",
            displays.join(", ")
        ))?;
    }
    let st = "/sys/power/suspend_stats";
    match (
        fs::read_to_string(format!("{st}/success")),
        fs::read_to_string(format!("{st}/fail")),
    ) {
        (Ok(ok), Ok(fail)) => {
            let dev = fs::read_to_string(format!("{st}/last_failed_dev")).unwrap_or_default();
            let dev = dev.trim();
            let dev = if dev.is_empty() || dev == "(null)" {
                "无"
            } else {
                dev
            };
            let line = format!(
                "挂起统计: success={} fail={} last_failed_dev={dev}",
                ok.trim(),
                fail.trim()
            );
            super::line(format_args!("{line}"))?;
            if fail.trim().parse::<u64>().is_ok_and(|n| n > 0) {
                let errno = fs::read_to_string(format!("{st}/last_failed_errno"))
                    .ok()
                    .and_then(|v| v.trim().parse::<i32>().ok());
                let errno = match errno {
                    Some(-16) => "-16 (EBUSY，资源忙)".to_owned(),
                    Some(v) => v.to_string(),
                    None => "未知".to_owned(),
                };
                super::line(format_args!(
                    "最近失败 errno={errno}，本次启动累计统计无法指认触发原因"
                ))?;
            }
        }
        _ => super::line(format_args!("挂起统计: 不可用（无法读取 suspend_stats）"))?,
    }
    match fs::read_to_string("/sys/power/mem_sleep") {
        Ok(t) => {
            let a = active_mem_sleep(&t).unwrap_or("未知");
            super::line(format_args!("mem_sleep（当前）: {a}"))?;
        }
        Err(_) => super::line(format_args!("mem_sleep: 不可用"))?,
    }
    let action = current_lid_action();
    super::line(format_args!("KDE PowerDevil 合盖动作（当前）: {action}"))?;
    match journal_text() {
        Some(t) => {
            let j = analyze_journal(&t);
            let close: String = j
                .last_close
                .map_or_else(|| "本次启动日志中未发现".into(), |t| format!("{t:.3}s"));
            super::line(format_args!("本次启动最近一次合盖: {close}"))?;
            let sup: String = match (j.paired_suppression, j.last_suppression) {
                (Some(t), _) => format!("外接屏导致合盖动作被跳过，开机后 {t:.3} 秒"),
                (None, Some(t)) => format!("旧记录 @ {t:.3}s，未在最后合盖后 3 秒内"),
                (None, None) => "未发现显式日志".into(),
            };
            super::line(format_args!("KDE 跳过合盖动作的历史记录: {sup}"))?;
            let unexp: String = j
                .unexpected
                .map_or_else(|| "未发现".into(), |t| format!("有 @ {t:.3}s"));
            super::line(format_args!("固件上盖状态警告（历史记录）: {unexp}"))?;
        }
        None => super::line(format_args!(
            "Lid 日志: 不可用（无法运行 /usr/bin/journalctl）"
        ))?,
    }

    Ok(())
}
fn journal_text() -> Option<String> {
    let out = Command::new("/usr/bin/journalctl")
        .args([
            "--boot", "--no-pager", "-o", "short-monotonic", "-n", "80",
            "--grep=Lid closed\\.|Lid action was suppressed because an external monitor is present|Unexpected lid state reported by firmware",
        ])
        .output()
        .ok()?;
    if !out.status.success() && out.status.code() != Some(1) {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}
fn busctl_call(property: &str) -> Option<String> {
    let out = Command::new("/usr/bin/busctl")
        .args([
            "--user",
            "--timeout=2s",
            "--auto-start=no",
            "call",
            "org.kde.Solid.PowerManagement",
            "/org/kde/Solid/PowerManagement/Actions/HandleButtonEvents",
            "org.kde.Solid.PowerManagement.Actions.HandleButtonEvents",
            property,
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}
fn parse_busctl_bool(text: &str) -> Option<bool> {
    let mut words = text.split_whitespace();
    if words.next()? != "b" {
        return None;
    }
    match words.next()? {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}
fn parse_busctl_int(text: &str) -> Option<i64> {
    let mut words = text.split_whitespace();
    if words.next()? != "i" {
        return None;
    }
    words.next()?.parse().ok()
}
fn current_lid_action() -> String {
    let Some(enabled) = busctl_call("triggersLidAction")
        .as_deref()
        .and_then(parse_busctl_bool)
    else {
        return "未知（无法读取 triggersLidAction）".into();
    };
    if !enabled {
        return "未启用（合盖不触发动作）".into();
    }
    let Some(action) = busctl_call("lidAction")
        .as_deref()
        .and_then(parse_busctl_int)
    else {
        return "已启用，但动作未知（无法读取 lidAction）".into();
    };
    lid_action_text(action)
}
fn lid_action_text(action: i64) -> String {
    match action {
        0 => "不采取动作".into(),
        1 => "合盖睡眠".into(),
        2 => "休眠".into(),
        8 => "关机".into(),
        16 => "显示注销对话框".into(),
        32 => "锁屏".into(),
        64 => "关闭屏幕".into(),
        128 => "切换屏幕开关".into(),
        _ => format!("未知动作（值 {action}）"),
    }
}
fn parse_lid_state(text: &str) -> Option<bool> {
    match text.trim().strip_prefix("state:")?.trim() {
        "closed" => Some(true),
        "open" => Some(false),
        _ => None,
    }
}
fn connector_name(entry: &str) -> Option<&str> {
    let (card, connector) = entry.split_once('-')?;
    (card.starts_with("card") && !connector.is_empty()).then_some(connector)
}
fn is_external(connector: &str) -> bool {
    let lower = connector.to_ascii_lowercase();
    !["edp", "lvds", "dsi", "writeback"]
        .iter()
        .any(|p| lower.starts_with(p))
}
fn active_mem_sleep(text: &str) -> Option<&str> {
    text.split_whitespace()
        .find_map(|t| t.strip_prefix('[').and_then(|t| t.strip_suffix(']')))
}
fn parse_timestamp(line: &str) -> Option<f64> {
    let t = line.trim_start();
    let t = t.strip_prefix('[').unwrap_or(t);
    t.split_whitespace()
        .next()?
        .trim_end_matches(']')
        .parse()
        .ok()
}
fn analyze_journal(text: &str) -> Journal {
    let (mut closes, mut sups, mut unexpected) = (Vec::new(), Vec::new(), None::<f64>);
    for line in text.lines() {
        let Some(ts) = parse_timestamp(line) else {
            continue;
        };
        if line.contains(" org_kde_powerdevil[")
            && line.ends_with("]: Lid action was suppressed because an external monitor is present")
        {
            sups.push(ts);
        }
        if line.contains(" kernel: ") && line.ends_with("Unexpected lid state reported by firmware")
        {
            unexpected = Some(unexpected.map_or(ts, |o: f64| o.max(ts)));
        }
        if is_close(line) {
            closes.push(ts);
        }
    }
    let last_close = closes.into_iter().reduce(f64::max);
    let last_suppression = sups.iter().copied().reduce(f64::max);
    let paired_suppression = last_close.and_then(|c| {
        sups.into_iter()
            .filter(|s| (0.0..=3.0).contains(&(s - c)))
            .min_by(|a, b| (a - c).abs().total_cmp(&(b - c).abs()))
    });
    Journal {
        last_close,
        paired_suppression,
        last_suppression,
        unexpected,
    }
}
fn is_close(line: &str) -> bool {
    line.contains(" systemd-logind[") && line.ends_with("]: Lid closed.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers_and_connectors() {
        assert_eq!(parse_lid_state("state: closed\n"), Some(true));
        assert_eq!(parse_lid_state("state: open"), Some(false));
        assert_eq!(parse_lid_state("state: unknown"), None);
        assert_eq!(
            parse_timestamp("[ 123.500000] host: Lid closed"),
            Some(123.5)
        );
        assert_eq!(parse_timestamp("12.25 host app: x"), Some(12.25));
        assert_eq!(parse_timestamp("no timestamp"), None);
        assert_eq!(active_mem_sleep("s2idle [deep]"), Some("deep"));
        assert_eq!(active_mem_sleep("deep"), None);
        assert_eq!(connector_name("card0-HDMI-A-1"), Some("HDMI-A-1"));
        assert_eq!(connector_name("card0"), None);
        for (c, ext) in [
            ("HDMI-A-1", true),
            ("DP-1", true),
            ("eDP-1", false),
            ("LVDS-1", false),
            ("DSI-1", false),
            ("Writeback-1", false),
        ] {
            assert_eq!(is_external(c), ext, "{c}");
        }
    }
    #[test]
    fn paired_unpaired_and_different_closes() {
        let sup = "host org_kde_powerdevil[2]: Lid action was suppressed because an external monitor is present\n";
        let paired = format!(
            "[ 10.0] host systemd-logind[1]: Lid opened.\n[ 20.0] host systemd-logind[1]: Lid closed.\n[ 21.5] {sup}[ 30.0] x\n"
        );
        let j = analyze_journal(&paired);
        assert_eq!(
            (j.last_close, j.paired_suppression),
            (Some(20.0), Some(21.5))
        );
        let later = format!(
            "[ 10.0] host systemd-logind[1]: Lid closed.\n[ 11.0] {sup}[ 50.0] host systemd-logind[1]: Lid opened.\n\
[ 200.0] host systemd-logind[1]: Lid closed.\n[ 500.0] {sup}"
        );
        let j = analyze_journal(&later);
        assert_eq!(j.last_close, Some(200.0));
        assert_eq!(j.paired_suppression, None);
        assert_eq!(j.last_suppression, Some(500.0));
        let unpaired = format!(
            "[ 10.0] host systemd-logind[1]: Lid closed.\n[ 14.1] {sup}\
[ 20.0] host kernel: Unexpected lid state reported by firmware\n"
        );
        let j = analyze_journal(&unpaired);
        assert_eq!((j.last_close, j.paired_suppression), (Some(10.0), None));
        assert_eq!(j.unexpected, Some(20.0));
        assert_eq!(
            analyze_journal("[ 5.0] host systemd-logind[1]: Lid opened.\n").last_close,
            None
        );
        assert_eq!(analyze_journal("[ 5.0] noise\n").last_suppression, None);
    }
    #[test]
    fn busctl_values_and_action_text() {
        assert_eq!(parse_busctl_bool("b true\n"), Some(true));
        assert_eq!(parse_busctl_bool("b false\n"), Some(false));
        assert_eq!(parse_busctl_bool("b maybe\n"), None);
        assert_eq!(parse_busctl_bool("true"), None);
        assert_eq!(parse_busctl_int("i 1\n"), Some(1));
        assert_eq!(parse_busctl_int("i 0\n"), Some(0));
        assert_eq!(parse_busctl_int("i -1\n"), Some(-1));
        assert_eq!(parse_busctl_int("u 1\n"), None);
        assert_eq!(parse_busctl_int("i x\n"), None);
        assert_eq!(lid_action_text(1), "合盖睡眠");
    }
    #[test]
    fn realistic_reverse_chronological_log_and_unrelated_line() {
        let log = "\
[ 25.000000] host kernel: Unexpected lid state reported by firmware\n\
[ 22.000000] host other: invalid closed lid\n[ 30.5] host other: Lid closed.\n\
[ 21.500000] host org_kde_powerdevil[1234]: Lid action was suppressed because an external monitor is present\n\
[ 20.000000] host systemd-logind[567]: Lid closed.\n\
[ 10.000000] host systemd-logind[567]: Lid opened.\n";
        let j = analyze_journal(log);
        assert_eq!(j.last_close, Some(20.0));
        assert_eq!(j.paired_suppression, Some(21.5));
        assert_eq!(j.last_suppression, Some(21.5));
        assert_eq!(j.unexpected, Some(25.0));
        let unrelated = "[ 30.0] host other: invalid closed lid\n[ 30.5] host other: Lid closed.\n[ 31.0] host other: Lid action was suppressed because an external monitor is present\n";
        let j = analyze_journal(unrelated);
        assert_eq!(
            (j.last_close, j.paired_suppression, j.unexpected),
            (None, None, None)
        );
        assert_eq!(j.last_suppression, None);
    }
}
