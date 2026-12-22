use std::{
    fs,
    io::{self, Write as _},
    path::Path,
};

const AMD: u16 = 0x1002;
const NVIDIA: u16 = 0x10de;

fn read(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_owned())
}
fn numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
fn panel_name(n: &str) -> Option<(String, String)> {
    let (c, e) = n.strip_prefix("card")?.split_once("-eDP-")?;
    (numeric(c) && numeric(e)).then(|| (c.into(), e.into()))
}
fn vendor(s: &str) -> Option<u16> {
    let s = s.trim();
    u16::from_str_radix(
        s.strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s),
        16,
    )
    .ok()
}
fn owner(v: Option<u16>) -> &'static str {
    match v {
        Some(AMD) => "AMD",
        Some(NVIDIA) => "NVIDIA",
        _ => "unknown",
    }
}
fn tri(b: Option<bool>) -> &'static str {
    match b {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
}
fn panel_lines(drm: &Path) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(drm)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let (c, n) = panel_name(&name)?;
            Some((c, n, e.path()))
        })
        .collect();
    v.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    v.into_iter()
        .map(|(c, n, p)| {
            let con = match read(&p.join("status")).as_deref() {
                Some("connected") => Some(true),
                Some("disconnected") => Some(false),
                _ => None,
            };
            let ena = match read(&p.join("enabled")).as_deref() {
                Some("enabled") => Some(true),
                Some("disabled") => Some(false),
                _ => None,
            };
            let ven = read(&drm.join(format!("card{c}/device/vendor")))
                .as_deref()
                .and_then(vendor);
            let vtxt = ven.map_or_else(|| "unknown".into(), |x| format!("0x{x:04x}"));
            let own = if con == Some(true) && ena == Some(true) {
                owner(ven)
            } else {
                "unknown"
            };
            format!(
                "panel card{c}-eDP-{n}: connected={} enabled={} vendor={vtxt} owner={own}",
                tri(con),
                tri(ena)
            )
        })
        .collect()
}
fn boost_value(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        let k = k.trim();
        let key = k.eq_ignore_ascii_case("Dynamic Boost")
            || k.eq_ignore_ascii_case("Notebook Dynamic Boost");
        (key && !v.trim().is_empty()).then(|| v.trim().to_owned())
    })
}
fn boost_lines(gpus: &Path) -> Vec<String> {
    let mut d: Vec<_> = fs::read_dir(gpus)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    d.sort();
    if d.is_empty() {
        return vec!["dynamic_boost_support: unknown".into()];
    }
    d.into_iter()
        .enumerate()
        .map(|(i, p)| {
            let v = read(&p.join("power")).and_then(|t| boost_value(&t));
            format!(
                "dynamic_boost_support[{i}]: {}",
                v.as_deref().unwrap_or("unknown")
            )
        })
        .collect()
}
fn ac_line(ps: &Path) -> String {
    let mut entries: Vec<_> = fs::read_dir(ps)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    let mut seen = false;
    for p in entries {
        if read(&p.join("type")).as_deref() != Some("Mains") {
            continue;
        }
        match read(&p.join("online")).as_deref() {
            Some("1") => return "ac_online: yes".into(),
            Some("0") => seen = true,
            _ => {}
        }
    }
    format!("ac_online: {}", if seen { "no" } else { "unknown" })
}
fn powerd_line(procfs: &Path) -> String {
    let visible = fs::read_dir(procfs)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .any(|e| {
            let name = e.file_name();
            let Some(name) = name.to_str() else {
                return false;
            };
            numeric(name) && read(&e.path().join("comm")).as_deref() == Some("nvidia-powerd")
        });
    format!(
        "nvidia-powerd: {}",
        if visible { "visible" } else { "not visible" }
    )
}
fn collect(drm: &Path, gpus: &Path, ps: &Path, procfs: &Path) -> Vec<String> {
    let mut lines = panel_lines(drm);
    lines.extend(boost_lines(gpus));
    lines.push(ac_line(ps));
    lines.push(powerd_line(procfs));
    lines
}
pub fn report() -> io::Result<()> {
    let lines = collect(
        Path::new("/sys/class/drm"),
        Path::new("/proc/driver/nvidia/gpus"),
        Path::new("/sys/class/power_supply"),
        Path::new("/proc"),
    );
    let mut out = io::stdout().lock();
    for line in lines {
        writeln!(out, "{line}")?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU32, Ordering},
    };
    static N: AtomicU32 = AtomicU32::new(0);
    fn root(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "gm6-{}-{tag}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        p
    }
    fn put(p: &Path, s: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    #[test]
    fn fake_tree() {
        let r = root("tree");
        let drm = r.join("drm");
        put(&drm.join("card0-eDP-1/status"), "connected\n");
        put(&drm.join("card0-eDP-1/enabled"), "enabled\n");
        put(&drm.join("card0/device/vendor"), "0x1002\n");
        put(&drm.join("card1-eDP-2/status"), "disconnected\n");
        put(&drm.join("card1-eDP-2/enabled"), "disabled\n");
        put(&drm.join("card1/device/vendor"), "0x10de\n");
        put(&drm.join("card3-eDP-1/status"), "connected\n");
        put(&drm.join("card3-eDP-1/enabled"), "enabled\n");
        put(&drm.join("card3/device/vendor"), "0x10de\n");
        put(&drm.join("card4-eDP-1/status"), "connected\n");
        put(&drm.join("card4/device/vendor"), "0x10de\n");
        put(&drm.join("cardX-eDP-1/status"), "connected\n");
        put(&drm.join("card2-HDMI-A-1/status"), "connected\n");
        let gpus = r.join("gpus");
        put(&gpus.join("0000:01:00.0/power"), "Dynamic Boost: 5 W\n");
        put(
            &gpus.join("0000:02:00.0/power"),
            "Notebook Dynamic Boost: Supported\n",
        );
        put(&gpus.join("0000:03:00.0/power"), "Other: x\n");
        put(&r.join("ps/AC0/type"), "Mains\n");
        put(&r.join("ps/AC0/online"), "1\n");
        put(&r.join("ps/BAT0/type"), "Battery\n");
        put(&r.join("ps/BAT0/online"), "0\n");
        put(&r.join("proc/123/comm"), "nvidia-powerd\n");
        let lines = collect(&drm, &gpus, &r.join("ps"), &r.join("proc"));
        assert!(lines.iter().any(|l| l.contains("card0-eDP-1")
            && l.contains("connected=yes")
            && l.contains("enabled=yes")
            && l.contains("vendor=0x1002")
            && l.contains("owner=AMD")));
        assert!(lines.iter().any(|l| l.contains("card1-eDP-2")
            && l.contains("connected=no")
            && l.contains("enabled=no")
            && l.contains("vendor=0x10de")
            && l.contains("owner=unknown")));
        assert!(
            lines
                .iter()
                .any(|l| l.contains("card3-eDP-1") && l.contains("owner=NVIDIA"))
        );
        assert!(lines.iter().any(|l| l.contains("card4-eDP-1")
            && l.contains("connected=yes")
            && l.contains("enabled=unknown")
            && l.contains("vendor=0x10de")
            && l.contains("owner=unknown")));
        assert!(
            !lines
                .iter()
                .any(|l| l.contains("cardX") || l.contains("HDMI"))
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("dynamic_boost_support[0]: 5 W"))
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("dynamic_boost_support[1]: Supported"))
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("dynamic_boost_support[2]: unknown"))
        );
        assert!(lines.iter().any(|l| l == "ac_online: yes"));
        assert!(lines.iter().any(|l| l == "nvidia-powerd: visible"));
        let _ = fs::remove_dir_all(r);
    }
    #[test]
    fn absent_tree() {
        let r = root("absent");
        let lines = collect(
            &r.join("drm"),
            &r.join("gpus"),
            &r.join("ps"),
            &r.join("proc"),
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("dynamic_boost_support: unknown"))
        );
        assert!(lines.iter().any(|l| l == "ac_online: unknown"));
        assert!(lines.iter().any(|l| l == "nvidia-powerd: not visible"));
        let _ = fs::remove_dir_all(r);
    }
}
