use gm6bg0q::firmware;
use std::{fs, io, path::Path};

pub(crate) const FILE_OFF: usize = 0x66;
const LEN: usize = firmware::SIZE;
const DRM: &str = "/sys/class/drm";
const AMD_VENDOR: u16 = 0x1002;
const NVIDIA_VENDOR: u16 = 0x10de;
type Display = (&'static str, String, Option<u16>);

#[derive(Clone, Copy)]
struct Mode {
    name: &'static str,
    vendor: u16,
}

fn mode(v: u8) -> Option<Mode> {
    match v {
        0 => Some(Mode {
            name: "MSHybrid（AMD 核显）",
            vendor: AMD_VENDOR,
        }),
        1 => Some(Mode {
            name: "NVIDIA 独显直连",
            vendor: NVIDIA_VENDOR,
        }),
        _ => None,
    }
}

fn saved_line(v: u8) -> String {
    match mode(v) {
        Some(m) => format!(
            "BIOS 保存的图形模式为 {}（数据 0x62，文件 0x66，值 0x{v:02x}）",
            m.name
        ),
        None => format!("BIOS 保存的图形模式未知（数据 0x62，文件 0x66，值 0x{v:02x}）"),
    }
}

fn compare_msg(a: u8, b: u8) -> String {
    format!(
        "A/B/A2 仅数据 0x62（文件 0x66）可逆变化 0x{a:02x} → 0x{b:02x} → 0x{a:02x}。性能档未变，A2 与 A 逐字节一致。"
    )
}

fn require(ok: bool, msg: &'static str) -> io::Result<()> {
    ok.then_some(()).ok_or_else(|| io::Error::other(msg))
}

fn sample(path: &str) -> io::Result<[u8; LEN]> {
    let meta = fs::symlink_metadata(path).map_err(|_| io::Error::other("样本无法读取"))?;
    require(
        meta.file_type().is_file() && meta.len() == LEN as u64,
        "样本须为常规文件",
    )?;
    let bytes = fs::read(path).map_err(|_| io::Error::other("样本读取失败"))?;
    let data: [u8; LEN] = bytes
        .try_into()
        .map_err(|_| io::Error::other("样本须为 184 字节"))?;
    firmware::saved(&data).map_err(io::Error::other)?;
    Ok(data)
}

pub fn compare(a: &str, b: &str, c: &str) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let mut ids = Vec::new();
    for path in [a, b, c] {
        let meta = fs::symlink_metadata(path)?;
        let id = (meta.dev(), meta.ino());
        require(!ids.contains(&id), "请使用三份独立采集的样本")?;
        ids.push(id);
    }
    let (a, b, c) = (sample(a)?, sample(b)?, sample(c)?);
    let mode = a[firmware::POWER];
    require(
        b[firmware::POWER] == mode && c[firmware::POWER] == mode,
        "PowerMode 变化",
    )?;
    require(a == c, "还原样本与基线不一致")?;
    let changed: Vec<_> = (0..LEN).filter(|&i| a[i] != b[i]).collect();
    require(!changed.is_empty(), "A/B 无差异，未观察候选位变化")?;
    require(changed == [FILE_OFF], "A/B 仅允许文件 0x66 单字节变化")?;
    require(a[FILE_OFF] <= 1 && b[FILE_OFF] <= 1, "候选字节不是 0/1")?;
    super::line(format_args!("{}", compare_msg(a[FILE_OFF], b[FILE_OFF])))
}

fn text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

fn internal(name: &str) -> bool {
    let Some((card, port)) = name.split_once("-eDP-") else {
        return false;
    };
    let Some(card) = card.strip_prefix("card") else {
        return false;
    };
    [card, port]
        .iter()
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

fn vendor(drm: &Path, name: &str) -> Option<u16> {
    let card = name.split('-').next()?;
    let s = text(&drm.join(card).join("device/vendor"))?;
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(&s);
    u16::from_str_radix(hex, 16).ok()
}

fn display(drm: &Path) -> Display {
    let mut found = Vec::new();
    for e in fs::read_dir(drm).into_iter().flatten().flatten() {
        let Ok(n) = e.file_name().into_string() else {
            continue;
        };
        if internal(&n) {
            found.push((n, e.path()));
        }
    }
    if found.len() > 1 {
        found.retain(|(_, path)| {
            text(&path.join("status")).as_deref() != Some("disconnected")
                || text(&path.join("enabled")).as_deref() != Some("disabled")
        });
    }
    if found.len() > 1 {
        return ("ambiguous", String::new(), None);
    }
    let Some((name, path)) = found.first() else {
        return ("unknown", String::new(), None);
    };
    let status = text(&path.join("status"));
    let enabled = text(&path.join("enabled"));
    let kind = match (status.as_deref(), enabled.as_deref()) {
        (Some("connected"), Some("enabled")) => "enabled",
        (Some("connected"), Some("disabled")) => "inactive",
        (Some("disconnected"), Some("disabled")) => "off",
        _ => "unknown",
    };
    (kind, name.clone(), vendor(drm, name))
}

fn vtext(v: Option<u16>) -> String {
    v.map_or_else(|| "unknown".into(), |x| format!("0x{x:04x}"))
}

fn relation(vendor: Option<u16>, saved: Option<Mode>) -> String {
    match (vendor, saved) {
        (Some(v), Some(m)) if v == m.vendor => {
            format!("连接的显卡与 {} 一致", m.name)
        }
        (Some(_), Some(m)) => {
            format!("连接的显卡与 {} 不一致，请核对 BIOS 和内屏状态", m.name)
        }
        (None, Some(m)) => {
            format!("显卡厂商未知，无法与 {} 比对", m.name)
        }
        _ => "固件保存模式未知，无法比对显卡厂商".into(),
    }
}

fn panel_line(p: &Display, saved: Option<Mode>) -> String {
    let (kind, name, vendor) = p;
    match *kind {
        "enabled" => format!(
            "内屏 {name} 已启用（PCI 厂商 {}）。{}。",
            vtext(*vendor),
            relation(*vendor, saved)
        ),
        "inactive" => format!(
            "内屏 {name} 已连接但未启用（PCI 厂商 {}）。{}。当前无法验证内屏实际输出。",
            vtext(*vendor),
            relation(*vendor, saved)
        ),
        "off" => format!("内屏 {name} 未连接（PCI 厂商 {}）。", vtext(*vendor)),
        "ambiguous" => "检测到多个可能的内屏接口，无法确定哪一个在使用。".into(),
        _ => "内屏的连接或启用状态未知。".into(),
    }
}

pub fn report() -> io::Result<()> {
    let data = fs::read(super::persist::EFI)?;
    firmware::saved(&data).map_err(io::Error::other)?;
    let panel = display(Path::new(DRM));
    super::line(format_args!("{}", saved_line(data[FILE_OFF])))?;
    super::line(format_args!("{}", panel_line(&panel, mode(data[FILE_OFF]))))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root(tag: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("gm6-mux-{}-{tag}", std::process::id()));
        fs::create_dir(&p).unwrap();
        p
    }
    fn base() -> [u8; LEN] {
        let mut b = [0xaa; LEN];
        b[..4].copy_from_slice(&7u32.to_le_bytes());
        b[10] = 0x10;
        b[firmware::POWER] = 1;
        b[FILE_OFF] = 0;
        b
    }
    fn put(r: &Path, rel: &str, data: impl AsRef<[u8]>) {
        let p = r.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }
    fn cmp(r: &Path, a: &[u8], b: &[u8], c: &[u8]) -> io::Result<()> {
        for (n, d) in [("a", a), ("b", b), ("c", c)] {
            put(r, n, d);
        }
        let p = |n: &str| r.join(n).to_str().unwrap().to_owned();
        compare(&p("a"), &p("b"), &p("c"))
    }
    #[test]
    fn compare_cases() {
        let r = root("compare");
        let (a, mut b, mut c) = (base(), base(), base());
        b[FILE_OFF] = 1;
        cmp(&r, &a, &b, &a).unwrap();
        let path = |n: &str| r.join(n).to_str().unwrap().to_owned();
        assert!(compare(&path("a"), &path("b"), &path("a")).is_err());
        assert!(cmp(&r, &a, &a, &a).is_err());
        for off in [0x52, 0x2f, 0x41] {
            let mut bad = a;
            bad[4 + off] ^= 1;
            assert!(cmp(&r, &a, &bad, &a).is_err());
        }
        let mut bad = b;
        bad[4 + 0x41] ^= 1;
        assert!(cmp(&r, &a, &bad, &a).is_err());
        c[0x55] = 1;
        assert!(cmp(&r, &a, &b, &c).is_err());
        let _ = fs::remove_dir_all(r);
    }
    #[test]
    fn modes_and_unknown() {
        assert_eq!(mode(0).unwrap().name, "MSHybrid（AMD 核显）");
        assert_eq!(mode(0).unwrap().vendor, AMD_VENDOR);
        assert_eq!(mode(1).unwrap().name, "NVIDIA 独显直连");
        assert_eq!(mode(1).unwrap().vendor, NVIDIA_VENDOR);
        assert!(mode(2).is_none() && mode(0xff).is_none());
        assert!(saved_line(0).contains("MSHybrid（AMD 核显）") && saved_line(0).contains("0x62"));
        assert!(saved_line(1).contains("NVIDIA 独显直连") && saved_line(1).contains("0x66"));
        assert!(saved_line(2).contains("未知") && saved_line(2).contains("0x02"));
        let p = ("enabled", "card0-eDP-1".into(), Some(AMD_VENDOR));
        assert!(panel_line(&p, mode(2)).contains("无法比对"));
        let msg = compare_msg(0, 1);
        assert!(msg.contains("0x62") && msg.contains("可逆"));
        assert!(!msg.contains("MSHybrid") && !msg.contains("NVIDIA"));
    }
    #[test]
    fn panel_vendor_relations() {
        let nv = ("enabled", "card0-eDP-1".into(), Some(NVIDIA_VENDOR));
        assert!(panel_line(&nv, mode(1)).contains(" 一致"));
        assert!(panel_line(&nv, mode(0)).contains(" 不一致"));
        assert!(panel_line(&nv, mode(0)).contains("与 MSHybrid（AMD 核显） 不一致"));
        let off = ("inactive", "card0-eDP-1".into(), Some(AMD_VENDOR));
        let s = panel_line(&off, mode(0));
        assert!(s.contains("已连接但未启用") && s.contains("无法验证内屏实际输出"));
        assert!(s.contains(" 一致"));
        let unknown = ("enabled", "card0-eDP-1".into(), None);
        assert!(panel_line(&unknown, mode(1)).contains("显卡厂商未知"));
        let amb = ("ambiguous", String::new(), None);
        let s = panel_line(&amb, mode(1));
        assert!(s.contains("多个可能的内屏接口") && !s.contains(" 一致"));
    }
    #[test]
    fn display_states() {
        let r = root("disp");
        let drm = r.join("drm");
        put(&drm, "card0-eDP-1/status", "connected\n");
        put(&drm, "card0-eDP-1/enabled", "enabled\n");
        put(&drm, "card0/device/vendor", "0x1002\n");
        assert_eq!(display(&drm).0, "enabled");
        put(&drm, "card0-eDP-1/enabled", "disabled\n");
        assert_eq!(display(&drm).0, "inactive");
        put(&drm, "card1-eDP-2/status", "disconnected\n");
        put(&drm, "card1-eDP-2/enabled", "disabled\n");
        assert_eq!(
            display(&drm),
            ("inactive", "card0-eDP-1".into(), Some(0x1002))
        );
        put(&drm, "card1-eDP-2/status", "connected\n");
        put(&drm, "card1-eDP-2/enabled", "enabled\n");
        assert_eq!(display(&drm).0, "ambiguous");
        let _ = fs::remove_dir_all(r);
    }
}
