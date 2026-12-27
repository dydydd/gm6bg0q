mod boost;
mod charge_ec;
mod charge_watch;
mod cli;
mod cpu_power;
mod curve;
mod effects;
mod gpu;
mod health;
mod keycheck;
mod lid;
mod lid_events;
mod mux;
mod mux_switch;
mod pad;
mod padstate;
mod persist;
mod policy;
mod rgb_effect;
#[cfg(test)]
mod tests;
use cli::{Action, HELP};
use gm6bg0q::firmware::{self, MODES};
use persist::{Firmware, Variable};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const WMI: &str = "ABBC0F72-8EA1-11D1-00A0-C90629100000";
const WRITES: &str = "/sys/module/gm6bg0q/parameters/enable_writes";
const HOTKEYS: &str = "/sys/module/gm6bg0q/parameters/enable_hotkeys";
fn line(args: std::fmt::Arguments<'_>) -> io::Result<()> {
    let mut out = io::stdout().lock();
    if let Err(error) = out.write_fmt(args).and_then(|()| out.write_all(b"\n"))
        && error.kind() != io::ErrorKind::BrokenPipe
    {
        return Err(error);
    }
    Ok(())
}

macro_rules! outln {
    ($($arg:tt)*) => {
        line(format_args!($($arg)*))?
    };
}

const HOTKEY_HINT: &str = "listen 需要以 enable_writes=1 enable_hotkeys=1 加载模块且 ap_status 为 1、5 或 129，本程序不会自动写入模块参数或寄存器";

fn ap_status_valid(value: &str) -> bool {
    matches!(value.trim(), "1" | "5" | "129")
}

fn hotkey_access(hotkeys: &Path, writes: &Path, dev: &Path) -> io::Result<()> {
    let hotkeys_value = fs::read_to_string(hotkeys).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("无法读取 {} {e}，{HOTKEY_HINT}", hotkeys.display()),
        )
    })?;
    if hotkeys_value.trim() != "Y" {
        return Err(io::Error::other(format!(
            "内核模块未启用热键 enable_hotkeys={}，{HOTKEY_HINT}",
            hotkeys_value.trim()
        )));
    }
    let writes_value = fs::read_to_string(writes).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("无法读取 {} {e}，{HOTKEY_HINT}", writes.display()),
        )
    })?;
    if writes_value.trim() != "Y" {
        return Err(io::Error::other(format!(
            "内核模块为只读模式 enable_writes={}，{HOTKEY_HINT}",
            writes_value.trim()
        )));
    }
    let status = fs::read_to_string(dev.join("ap_status"))
        .map_err(|e| io::Error::new(e.kind(), format!("无法读取 ap_status {e}，{HOTKEY_HINT}")))?;
    if !ap_status_valid(&status) {
        return Err(io::Error::other(format!(
            "ap_status 不支持 {}，应为十进制 1、5 或 129",
            status.trim()
        )));
    }
    Ok(())
}

fn identify(root: &Path) -> io::Result<()> {
    for (key, expected) in [
        ("sys_vendor", "MECHREVO"),
        ("board_name", "GM6BG0Q"),
        ("product_name", "Jiaolong16K Series GM6BG0Q"),
        ("bios_version", "N.1.19MRO15"),
    ] {
        if fs::read_to_string(root.join(key))?.trim_end_matches('\n') != expected {
            return Err(io::Error::other(format!("不支持的 {key}")));
        }
    }
    Ok(())
}

fn unique(root: &Path, accept: impl Fn(&str) -> bool) -> io::Result<PathBuf> {
    let mut found = None;
    for item in fs::read_dir(root)? {
        let item = item?;
        if accept(&item.file_name().to_string_lossy()) && item.path().is_dir() {
            if found.is_some() {
                return Err(io::Error::other("找到多个设备，拒绝选择"));
            }
            found = Some(item.path());
        }
    }
    found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "找不到设备"))
}

fn discover(root: &Path) -> io::Result<PathBuf> {
    let dev = unique(root, |name| {
        name.to_ascii_uppercase()
            .strip_prefix(WMI)
            .is_some_and(|s| s.is_empty() || s.starts_with('-'))
    })?;
    let path = dev.join("gm6bg0q");
    if !path.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "gm6bg0q 新驱动未绑定",
        ));
    }
    if !fs::metadata(&path)?.is_dir() {
        return Err(io::Error::other("无效的驱动目录"));
    }
    Ok(path)
}

fn number(dev: &Path, key: &str) -> io::Result<u32> {
    fs::read_to_string(dev.join(key))?
        .trim()
        .parse()
        .map_err(io::Error::other)
}
fn profile(dev: &Path) -> io::Result<u8> {
    match number(dev, "profile")? {
        n @ 0..=2 => Ok(n as u8),
        _ => Err(io::Error::other("EC 档位未知")),
    }
}
fn saved(var: &impl Variable) -> io::Result<u8> {
    firmware::saved(&var.read()?).map_err(io::Error::other)
}

fn submit(dev: &Path, key: &str, value: u32) -> io::Result<()> {
    let data = format!("{value}\n");
    let mut node = OpenOptions::new().write(true).open(dev.join(key))?;
    if node.write(data.as_bytes())? != data.len() {
        return Err(io::Error::other("sysfs 写入不完整"));
    }
    Ok(())
}

fn change(dev: &Path, var: &mut impl Variable, mode: Option<u8>, persist: bool) -> io::Result<()> {
    let old = profile(dev)?;
    let target = mode.unwrap_or((old + 1) % 3);
    let before = if persist {
        let data = var.read()?;
        firmware::plan(&data, target).map_err(io::Error::other)?;
        Some(data)
    } else {
        None
    };
    if old != target {
        submit(dev, "profile", target.into())?;
    }
    if profile(dev)? != target {
        return Err(io::Error::other("EC 档位回读不符，未保存"));
    }
    if let Some(original) = before
        && let Err(e) = persist::save(var, &original, target)
    {
        if var.read().is_ok_and(|now| now == original)
            && old != target
            && profile(dev).ok() == Some(target)
        {
            let ok = submit(dev, "profile", old.into()).is_ok() && profile(dev).ok() == Some(old);
            return Err(io::Error::other(format!(
                "{e}，UEFI 内容未变，EC 回滚确认 {ok}"
            )));
        }
        return Err(io::Error::other(format!(
            "{e}，请复查 EC 和 UEFI，未强制回滚"
        )));
    }
    outln!("EC {}，请求保存 {persist}", MODES[target as usize]);
    Ok(())
}

fn lock(name: &str) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(Path::new("/run").join(name))?;
    file.try_lock()?;
    Ok(file)
}

fn presses(file: &File) -> io::Result<u32> {
    let mut bytes = [0; 16];
    let n = file.read_at(&mut bytes, 0)?;
    std::str::from_utf8(&bytes[..n])
        .map_err(io::Error::other)?
        .trim()
        .parse()
        .map_err(io::Error::other)
}

fn triggered(previous: &mut u32, latest: u32, last: &mut Option<Instant>, now: Instant) -> bool {
    if *previous == latest {
        return false;
    }
    *previous = latest;
    if last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(350)) {
        return false;
    }
    *last = Some(now);
    true
}

fn listen(dev: &Path, persist: bool) -> io::Result<()> {
    let _listener = lock("gm6bg0q-listener.lock")?;
    let counter = File::open(dev.join("mode_key"))?;
    let mut previous = presses(&counter)?;
    let mut last = None;
    loop {
        thread::sleep(Duration::from_millis(75));
        if triggered(&mut previous, presses(&counter)?, &mut last, Instant::now()) {
            let _guard = match lock("gm6bg0q.lock") {
                Ok(guard) => guard,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    eprintln!("其他命令正在执行，忽略本次按键");
                    continue;
                }
                Err(error) => return Err(error),
            };
            change(dev, &mut Firmware, None, persist)?;
        }
    }
}

fn sensors(dev: &Path) -> io::Result<()> {
    let hw = unique(&dev.with_file_name("hwmon"), |s| s.starts_with("hwmon"))?;
    if fs::read_to_string(hw.join("name"))?.trim() != "gm6bg0q" {
        return Err(io::Error::other("未知 hwmon 设备"));
    }
    for (channel, label) in [(1, "CPU"), (2, "GPU")] {
        let temp = number(&hw, &format!("temp{channel}_input"))?;
        let rpm = number(&hw, &format!("fan{channel}_input"))?;
        outln!("{label} {} °C  {rpm} RPM", temp as f64 / 1000.);
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let action = cli::parse(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    if action == Action::Help {
        outln!("{HELP}");
        return Ok(());
    }
    if action == Action::MuxCompare {
        let [_, _, a, b, restored] = args.as_slice() else {
            return Err(io::Error::other("需要三份固件样本"));
        };
        return mux::compare(a, b, restored);
    }
    identify(Path::new("/sys/class/dmi/id"))?;
    let positional = |index: usize| -> io::Result<&str> {
        args.get(index)
            .map(String::as_str)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "参数无效"))
    };
    match action {
        Action::RgbPreview(effect) => {
            outln!("预览 {}", effect.arguments().join(" "));
            for ms in (0..=u64::from(effect.seconds()) * 1000).step_by(500) {
                outln!("{ms} ms #{:06x}", effect.frame(ms));
            }
            return Ok(());
        }
        Action::Policy => return policy::report(),
        Action::Check => return health::check(),
        Action::CheckKeys => return keycheck::watch(),
        Action::Lid => return lid::report(),
        Action::LidEvents => return lid_events::report(),
        Action::WatchResume(seconds) => return health::watch_resume(seconds),
        Action::CpuPower => return cpu_power::report(),
        Action::Boost(seconds) => return boost::report(seconds),
        Action::BoostService(false) => return boost::service(false),
        Action::ChargeWatch(seconds) => return charge_watch::report(seconds),
        Action::ChargeEc => return charge_ec::report(),
        Action::Curve(seconds) => {
            return curve::preview(positional(1)?, positional(2)?, seconds);
        }
        Action::Mux => return mux::report(),
        Action::MuxState => return mux_switch::state(),
        _ => {}
    }
    if action == Action::Gpu {
        gpu::report()?;
        return Ok(());
    }
    if action == Action::Touchpad(None) {
        return pad::control(None);
    }
    if matches!(action, Action::Firmware | Action::Status) {
        match saved(&Firmware) {
            Ok(mode) => outln!("UEFI {} ({mode})", MODES[mode as usize]),
            Err(e) if action == Action::Status => eprintln!("UEFI 未知 ({e})"),
            Err(e) => return Err(e),
        }
        if action == Action::Firmware {
            return Ok(());
        }
    }
    let waiting = matches!(action, Action::Listen(_) | Action::Restore);
    let start = Instant::now();
    let dev = loop {
        match discover(Path::new("/sys/bus/wmi/devices")) {
            Ok(dev) => break dev,
            Err(error)
                if waiting
                    && start.elapsed() < Duration::from_secs(5)
                    && matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotConnected
                    ) =>
            {
                thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error),
        }
    };
    if let Action::CurveCheck(seconds) | Action::CurveRun(seconds) = action {
        let live = matches!(action, Action::CurveRun(_));
        let _guard = if live {
            if !dev.join("curve_target").try_exists()? || fs::read_to_string(WRITES)?.trim() != "Y"
            {
                return Err(io::Error::other(
                    "需要支持 curve_target 的模块并启用 enable_writes=1 enable_curve=1",
                ));
            }
            Some(lock("gm6bg0q.lock")?)
        } else {
            None
        };
        return curve::guarded(&dev, positional(1)?, positional(2)?, seconds, live);
    }
    if action == Action::Status {
        outln!("EC {}", MODES[profile(&dev)? as usize]);
        for key in [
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
        ] {
            outln!("{key} {}", number(&dev, key)?);
        }
        return Ok(());
    }
    if action == Action::Sensors {
        return sensors(&dev);
    }
    if let Action::MuxSwitch { discrete, write } = action {
        let _guard = lock("gm6bg0q.lock")?;
        boost::guard_cpu_limits()?;
        for key in ["pl1", "pl2", "pl4", "manual_active"] {
            if number(&dev, key)? != 0 {
                return Err(io::Error::other("请先释放功耗覆盖和手动风扇控制"));
            }
        }
        return mux_switch::run(discrete, write);
    }
    if action == Action::BoostService(true) {
        let _guard = lock("gm6bg0q.lock")?;
        for key in ["pl1", "pl2", "pl4", "manual_active"] {
            if number(&dev, key)? != 0 {
                return Err(io::Error::other("请先释放 CPU 功耗覆盖和手动风扇控制"));
            }
        }
        return boost::service(true);
    }
    if let Action::Listen(persist) = action {
        hotkey_access(Path::new(HOTKEYS), Path::new(WRITES), &dev)?;
        return listen(&dev, persist);
    }
    if fs::read_to_string(WRITES)?.trim() != "Y" {
        return Err(io::Error::other("内核模块为只读模式"));
    }
    if let Action::RgbEffect(effect, session) = action {
        return rgb_effect::run(&dev, effect, session);
    }
    let _rgb = matches!(action, Action::Set("rgb", _))
        .then(|| lock("gm6bg0q-rgb.lock"))
        .transpose()?;
    let _guard = lock("gm6bg0q.lock")?;
    match action {
        Action::Touchpad(Some("restore")) => {
            let _pad = lock("mechrevo-touchpad.lock")?;
            let Some(on) = padstate::load()? else {
                return Ok(());
            };
            pad::control(Some(if on { "on" } else { "off" }))
        }
        Action::Touchpad(operation) => {
            let _pad = lock("mechrevo-touchpad.lock")?;
            pad::control(operation)
        }
        Action::TouchpadPersist(operation) => {
            let _pad = lock("mechrevo-touchpad.lock")?;
            pad::persist(operation)
        }
        Action::Mode(mode, persist) => change(&dev, &mut Firmware, mode, persist),
        Action::Restore => change(&dev, &mut Firmware, Some(saved(&Firmware)?), false),
        Action::Set(key, value) => {
            if key == "tdp" && value != 0 {
                boost::guard_cpu_limits()?;
            }
            submit(&dev, key, value)
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod hotkey_tests {
    use super::*;

    #[test]
    fn ap_status_requires_one_five_or_129() {
        for (value, expected) in [
            ("0\n", false),
            ("1\n", true),
            ("5\n", true),
            (" 5 \n", true),
            (" 129 \n", true),
            ("4\n", false),
            ("0xb0\n", false),
            ("176\n", false),
            ("128", false),
            ("133", false),
            ("3\n", false),
            ("257\n", false),
            ("garbage", false),
        ] {
            assert_eq!(ap_status_valid(value), expected, "{value:?}");
        }
    }

    #[test]
    fn listen_requires_both_flags_and_ap_status() {
        let path = env::temp_dir().join(format!("gm6bg0q-hotkeys-{}", std::process::id()));
        let dev = path.join("dev");
        fs::create_dir(&path).unwrap();
        fs::create_dir(&dev).unwrap();
        let hotkeys = path.join("enable_hotkeys");
        let writes = path.join("enable_writes");
        fs::write(&hotkeys, "Y\n").unwrap();
        fs::write(&writes, "Y\n").unwrap();
        fs::write(dev.join("ap_status"), "1\n").unwrap();
        hotkey_access(&hotkeys, &writes, &dev).unwrap();
        fs::write(dev.join("ap_status"), "5\n").unwrap();
        hotkey_access(&hotkeys, &writes, &dev).unwrap();
        fs::write(dev.join("ap_status"), "129\n").unwrap();
        hotkey_access(&hotkeys, &writes, &dev).unwrap();

        for (file, value) in [(&hotkeys, "N\n"), (&writes, "N\n")] {
            fs::write(file, value).unwrap();
            let error = hotkey_access(&hotkeys, &writes, &dev).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("enable_writes=1 enable_hotkeys=1")
            );
            fs::write(file, "Y\n").unwrap();
        }
        for value in ["4\n", "133\n", "0xb0\n", "176\n", "128\n", "3\n", "257\n"] {
            fs::write(dev.join("ap_status"), value).unwrap();
            let error = hotkey_access(&hotkeys, &writes, &dev).unwrap_err();
            assert!(error.to_string().contains("1、5 或 129"));
        }
        fs::remove_file(dev.join("ap_status")).unwrap();
        let error = hotkey_access(&hotkeys, &writes, &dev).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("enable_writes=1 enable_hotkeys=1")
        );
        fs::remove_dir_all(path).unwrap();
    }
}
