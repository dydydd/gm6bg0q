use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const SYSTEMCTL: &str = "/usr/bin/systemctl";
const NVIDIA_SMI: &str = "/usr/bin/nvidia-smi";
const SERVICE: &str = "nvidia-powerd.service";
const GPU_ROOT: &str = "/proc/driver/nvidia/gpus";
const POWER_SUPPLY: &str = "/sys/class/power_supply";
const SMI_QUERY: &str = "--query-gpu=power.draw,enforced.power.limit,power.default_limit,power.max_limit,utilization.gpu,temperature.gpu";
const SMI_FORMAT: &str = "--format=csv,noheader,nounits";
const START_SETTLE: Duration = Duration::from_millis(500);

type Ac = Option<bool>;

fn trim(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

fn ac_from(pairs: &[(Option<String>, Option<String>)]) -> Ac {
    let mut offline = false;
    for (kind, online) in pairs {
        if kind.as_deref() != Some("Mains") {
            continue;
        }
        match online.as_deref() {
            Some("1") => return Some(true),
            Some("0") => offline = true,
            _ => {}
        }
    }
    offline.then_some(false)
}

fn ac_state() -> Ac {
    let mut pairs = Vec::new();
    for entry in fs::read_dir(POWER_SUPPLY).into_iter().flatten().flatten() {
        let path = entry.path();
        pairs.push((trim(&path.join("type")), trim(&path.join("online"))));
    }
    ac_from(&pairs)
}

#[derive(Default, Debug, PartialEq, Eq)]
struct UnitShow {
    active: Option<String>,
    unit_file: Option<String>,
    load: Option<String>,
}

fn parse_show(text: &str) -> UnitShow {
    let mut out = UnitShow::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match (key.trim(), value.is_empty()) {
            ("ActiveState", false) => out.active = Some(value.to_owned()),
            ("UnitFileState", false) => out.unit_file = Some(value.to_owned()),
            ("LoadState", false) => out.load = Some(value.to_owned()),
            _ => {}
        }
    }
    out
}

fn unit_show() -> UnitShow {
    let args = [
        "show",
        "--property=ActiveState,UnitFileState,LoadState",
        SERVICE,
    ];
    match Command::new(SYSTEMCTL).args(args).output() {
        Ok(out) if out.status.success() => parse_show(&String::from_utf8_lossy(&out.stdout)),
        _ => UnitShow::default(),
    }
}

pub fn guard_cpu_limits() -> io::Result<()> {
    if ac_state() != Some(true) {
        return Err(io::Error::other("仅交流电在线可设置 CPU 功耗"));
    }
    let unit = unit_show();
    if unit.active.as_deref() != Some("inactive") {
        return Err(io::Error::other("请先停止 nvidia-powerd 并核对服务状态"));
    }
    Ok(())
}

fn boost_from_power(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        (matches!(key.as_str(), "dynamic boost" | "notebook dynamic boost") && !value.is_empty())
            .then(|| value.to_owned())
    })
}

fn boost_entries() -> Vec<String> {
    let Ok(dir) = fs::read_dir(GPU_ROOT) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| {
            trim(&path.join("power"))
                .and_then(|text| boost_from_power(&text))
                .unwrap_or_else(|| "unknown".to_owned())
        })
        .collect()
}

type Sample = [Option<f64>; 6];

fn maybe_num(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    let bad = raw.is_empty() || raw.starts_with('[') || raw.eq_ignore_ascii_case("N/A");
    if bad {
        return None;
    }
    raw.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_smi(text: &str) -> Vec<Sample> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let f: Vec<_> = line.split(',').map(str::trim).collect();
            if f.len() != 6 {
                return Some([None; 6]);
            }
            Some(std::array::from_fn(|i| maybe_num(f[i])))
        })
        .collect()
}

fn smi_samples() -> Option<Vec<Sample>> {
    let out = Command::new(NVIDIA_SMI)
        .args([SMI_QUERY, SMI_FORMAT])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| parse_smi(&String::from_utf8_lossy(&out.stdout)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoostClass {
    SampledHigher,
    EnforcedHigher,
    Normal,
    Unavailable,
}

fn classify(samples: Option<&[Sample]>) -> BoostClass {
    let Some([gpu]) = samples else {
        return BoostClass::Unavailable;
    };
    let Some(def) = gpu[2].filter(|v| v.is_finite() && *v > 0.0) else {
        return BoostClass::Unavailable;
    };
    if gpu[0].is_some_and(|d| d.is_finite() && d > def) {
        BoostClass::SampledHigher
    } else if gpu[1].is_some_and(|l| l.is_finite() && l > def) {
        BoostClass::EnforcedHigher
    } else if gpu[0].is_none() && gpu[1].is_none() {
        BoostClass::Unavailable
    } else {
        BoostClass::Normal
    }
}

fn class_label(class: BoostClass) -> &'static str {
    match class {
        BoostClass::SampledHigher => "sampled_draw_above_default（仅采样值，不证明原因）",
        BoostClass::EnforcedHigher => "enforced_limit_above_default（仅执行上限，不证明原因）",
        BoostClass::Normal => "not_above_default（可用读数未超过默认值）",
        BoostClass::Unavailable => "unavailable（缺失、多 GPU 或无法读取）",
    }
}

fn show_opt(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("unknown")
}

fn show_unit(value: Option<f64>, unit: &str) -> String {
    value.map_or_else(|| "unknown".to_owned(), |v| format!("{v}{unit}"))
}

fn sample_once(elapsed: Duration) -> io::Result<()> {
    let ac = ac_state().map_or("unknown", |on| if on { "yes" } else { "no" });
    super::line(format_args!(
        "t={:.2}s ac_online: {ac}",
        elapsed.as_secs_f64()
    ))?;
    let boost = boost_entries();
    let boost_text = if boost.len() == 1 {
        boost[0].as_str()
    } else {
        "unknown"
    };
    super::line(format_args!(
        "dynamic_boost: {boost_text} (gpus={})",
        boost.len()
    ))?;
    let unit = unit_show();
    let (a, f, l) = (
        show_opt(&unit.active),
        show_opt(&unit.unit_file),
        show_opt(&unit.load),
    );
    super::line(format_args!(
        "nvidia_powerd: active={a} unit_file={f} load={l}"
    ))?;
    let samples = smi_samples();
    if let Some(list) = &samples {
        for (i, gpu) in list.iter().enumerate() {
            super::line(format_args!(
                "gpu[{i}] draw={} limit={} default={} max={} util={} temp={}",
                show_unit(gpu[0], "W"),
                show_unit(gpu[1], "W"),
                show_unit(gpu[2], "W"),
                show_unit(gpu[3], "W"),
                show_unit(gpu[4], "%"),
                show_unit(gpu[5], "°C"),
            ))?;
        }
    }
    super::line(format_args!(
        "boost_state: {}",
        class_label(classify(samples.as_deref()))
    ))?;
    super::line(format_args!(
        "note: 只读采样，不推断原因；未改服务、EC、固件，未生成负载"
    ))?;
    Ok(())
}

/// Read-only report: `0` samples once, otherwise every 2s within `seconds`.
pub fn report(seconds: u32) -> io::Result<()> {
    let start = Instant::now();
    let window = Duration::from_secs(u64::from(seconds));
    loop {
        sample_once(start.elapsed())?;
        if seconds == 0 || start.elapsed() + Duration::from_secs(2) > window {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(())
}

fn systemctl_verb(start: bool) -> &'static str {
    if start { "start" } else { "stop" }
}

fn boost_supported(entries: &[String]) -> bool {
    entries.len() == 1 && entries[0] == "Supported"
}

fn guard_service(start: bool, ac: Ac, unit: &UnitShow, boost: &[String]) -> io::Result<()> {
    if unit.load.as_deref() != Some("loaded") {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "服务未加载或已屏蔽",
        ));
    }
    if unit
        .unit_file
        .as_deref()
        .is_none_or(|v| v == "not-found" || v == "bad" || v.starts_with("masked"))
    {
        return Err(io::Error::other(
            "服务不受支持、已屏蔽或 UnitFileState 未知",
        ));
    }
    if start && !boost_supported(boost) {
        return Err(io::Error::other(
            "需要恰好一个 Supported 的 Nvidia GPU 动态加速项",
        ));
    }
    if start && ac != Some(true) {
        return Err(io::Error::other("仅交流电在线可启动，不自动 enable"));
    }
    Ok(())
}

fn verify_active(start: bool, active: Option<&str>) -> io::Result<()> {
    let expected = if start { "active" } else { "inactive" };
    if active == Some(expected) {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "ActiveState 期望 {expected}，实际 {}",
            active.unwrap_or("unknown")
        )))
    }
}

/// Manual-only fixed `systemctl start|stop nvidia-powerd.service`; never enables or runs `-pl`.
pub fn service(start: bool) -> io::Result<()> {
    let ac = ac_state();
    let before = unit_show();
    let boost = boost_entries();
    guard_service(start, ac, &before, &boost)?;
    let verb = systemctl_verb(start);
    let output = Command::new(SYSTEMCTL)
        .args([verb, SERVICE])
        .output()
        .map_err(|e| io::Error::new(e.kind(), format!("无法运行 {SYSTEMCTL}: {e}")))?;
    if !output.status.success() {
        return Err(io::Error::other(format!("systemctl {verb} {SERVICE} 失败")));
    }
    let checks = if start { 2 } else { 1 };
    let mut last_active = None;
    for attempt in 1..=checks {
        if start {
            std::thread::sleep(START_SETTLE);
        }
        let after = unit_show();
        verify_active(start, after.active.as_deref())
            .map_err(|e| io::Error::new(e.kind(), format!("第{attempt}次校验失败：{e}")))?;
        last_active = after.active;
    }
    let active = show_opt(&last_active);
    super::line(format_args!(
        "nvidia_powerd: {verb} 已请求，ActiveState={active}"
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(active: &str, uf: Option<&str>, load: Option<&str>) -> UnitShow {
        UnitShow {
            active: Some(active.into()),
            unit_file: uf.map(Into::into),
            load: load.map(Into::into),
        }
    }

    #[test]
    fn ac_and_missing_values() {
        let p = |k: &str, o: &str| (Some(k.into()), Some(o.into()));
        assert_eq!(ac_from(&[]), None);
        assert_eq!(ac_from(&[p("Mains", "0")]), Some(false));
        assert_eq!(ac_from(&[p("Mains", "0"), p("Mains", "1")]), Some(true));
        assert_eq!(ac_from(&[(Some("Mains".into()), None)]), None);
        let shown = parse_show("ActiveState=active\nUnitFileState=static\nLoadState=loaded\n");
        assert_eq!(shown.active.as_deref(), Some("active"));
        assert_eq!(shown.unit_file.as_deref(), Some("static"));
        assert_eq!(shown.load.as_deref(), Some("loaded"));
        assert_eq!(parse_show("ActiveState=\n"), UnitShow::default());
        assert_eq!(
            boost_from_power("Dynamic Boost: 15 W\n"),
            Some("15 W".into())
        );
        assert_eq!(boost_from_power("Other: x\n"), None);
        let missing = parse_smi("[N/A], N/A, , [Not Supported], 1, 2\n");
        assert_eq!(
            missing,
            vec![[None, None, None, None, Some(1.0), Some(2.0)]]
        );
        assert_eq!(
            parse_smi("10.5, 55, 50, 60, 20, 45\n"),
            vec![[
                Some(10.5),
                Some(55.0),
                Some(50.0),
                Some(60.0),
                Some(20.0),
                Some(45.0)
            ]]
        );
        assert_eq!(maybe_num("nan"), None);
    }

    #[test]
    fn unavailable_or_partial_measurements() {
        for csv in [
            "-5,N/A,115,140,4,40",
            "N/A,N/A,115,140,4,40",
            "120,125,115",
            "120,125,115,130,40,50,60",
        ] {
            assert_eq!(classify(Some(&parse_smi(csv))), BoostClass::Unavailable);
        }
        assert_eq!(
            classify(Some(&parse_smi("120,N/A,115,140,4,40"))),
            BoostClass::SampledHigher
        );
    }

    #[test]
    fn classification_states() {
        let s = |d: f64, l: f64, def: f64| [Some(d), Some(l), Some(def), None, None, None];
        assert_eq!(
            classify(Some(&[s(60.0, 55.0, 50.0)])),
            BoostClass::SampledHigher
        );
        assert_eq!(
            classify(Some(&[s(40.0, 55.0, 50.0)])),
            BoostClass::EnforcedHigher
        );
        assert_eq!(classify(Some(&[s(40.0, 50.0, 50.0)])), BoostClass::Normal);
        let two = [s(60.0, 55.0, 50.0), s(60.0, 55.0, 50.0)];
        assert_eq!(classify(Some(&two)), BoostClass::Unavailable);
        assert_eq!(classify(None), BoostClass::Unavailable);
        let no_limit = [Some(60.0), None, Some(50.0), None, None, None];
        assert_eq!(classify(Some(&[no_limit])), BoostClass::SampledHigher);
        let no_draw = [None, Some(55.0), Some(50.0), None, None, None];
        assert_eq!(classify(Some(&[no_draw])), BoostClass::EnforcedHigher);
        let bad_draw = [Some(f64::NAN), Some(55.0), Some(50.0), None, None, None];
        assert_eq!(classify(Some(&[bad_draw])), BoostClass::EnforcedHigher);
        let missing = parse_smi("[N/A], [N/A], [N/A], [N/A], [N/A], [N/A]");
        assert_eq!(classify(Some(&missing)), BoostClass::Unavailable);
    }

    #[test]
    fn service_guards_and_fixed_commands() {
        let loaded = unit("inactive", Some("static"), Some("loaded"));
        let ok_boost = ["Supported".to_owned()];
        assert!(guard_service(true, Some(true), &loaded, &ok_boost).is_ok());
        assert!(guard_service(true, Some(false), &loaded, &ok_boost).is_err());
        assert!(guard_service(true, None, &loaded, &ok_boost).is_err());
        for bad in [
            vec![],
            vec!["Unsupported".to_owned()],
            vec!["unknown".to_owned()],
            vec!["Supported".to_owned(), "Supported".to_owned()],
        ] {
            assert!(guard_service(true, Some(true), &loaded, &bad).is_err());
            assert!(guard_service(false, None, &loaded, &bad).is_ok());
            assert!(guard_service(false, Some(false), &loaded, &bad).is_ok());
        }
        for bad in [
            None,
            Some("not-found"),
            Some("masked"),
            Some("masked-runtime"),
        ] {
            assert!(
                guard_service(
                    true,
                    Some(true),
                    &unit("inactive", bad, Some("loaded")),
                    &ok_boost
                )
                .is_err()
            );
            assert!(
                guard_service(
                    true,
                    Some(true),
                    &unit("inactive", Some("static"), bad),
                    &ok_boost
                )
                .is_err()
            );
        }
        assert_eq!(systemctl_verb(true), "start");
        assert_eq!(systemctl_verb(false), "stop");
        assert_eq!(SMI_QUERY.split(',').nth(1), Some("enforced.power.limit"));
        assert!(!SMI_QUERY.contains("-pl"));
        assert_eq!(SMI_QUERY.split(',').count(), 6);
        assert!(verify_active(true, Some("active")).is_ok());
        assert!(verify_active(false, Some("inactive")).is_ok());
        assert!(verify_active(true, Some("inactive")).is_err());
        assert!(verify_active(false, None).is_err());
    }
}
