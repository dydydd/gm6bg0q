//! Write-side model for the GM6BG0Q CLI.
//!
//! The UI never builds a shell command. It only creates the small, closed set
//! of [`Action`] values below, and this module turns them into the exact argv
//! that the CLI documents. That keeps the write allowlist testable and keeps
//! arbitrary commands, manual fan tables and unvalidated power limits out of
//! the process boundary.

use std::fmt;

/// EC performance profile understood by the CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Office,
    Balance,
    Turbo,
}

impl Mode {
    pub const ALL: [Self; 3] = [Self::Office, Self::Balance, Self::Turbo];

    pub const fn cli(self) -> &'static str {
        match self {
            Self::Office => "office",
            Self::Balance => "balance",
            Self::Turbo => "turbo",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Office => "办公",
            Self::Balance => "均衡",
            Self::Turbo => "狂暴",
        }
    }

    pub const fn mode_byte(self) -> u32 {
        match self {
            Self::Office => 0xa0,
            Self::Balance => 0x00,
            Self::Turbo => 0x10,
        }
    }

    pub fn from_status(value: &str) -> Option<Self> {
        match value {
            "office" => Some(Self::Office),
            // `gaming` is an accepted CLI alias; status prints `balance`.
            "balance" | "gaming" => Some(Self::Balance),
            "turbo" => Some(Self::Turbo),
            _ => None,
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.cli())
    }
}

/// Charging profile understood by the CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeProfile {
    HighCapacity,
    Balanced,
    Stationary,
}

impl ChargeProfile {
    pub const ALL: [Self; 3] = [Self::HighCapacity, Self::Balanced, Self::Stationary];

    pub const fn cli(self) -> &'static str {
        match self {
            Self::HighCapacity => "high-capacity",
            Self::Balanced => "balanced",
            Self::Stationary => "stationary",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::HighCapacity => "高容量",
            Self::Balanced => "均衡",
            Self::Stationary => "固定供电",
        }
    }

    pub fn from_index(value: u32) -> Option<Self> {
        Self::ALL.get(usize::try_from(value).ok()?).copied()
    }
}

impl fmt::Display for ChargeProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.cli())
    }
}

/// Validated 0..=4 keyboard backlight level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Brightness(u8);

impl Brightness {
    pub fn new(level: u8) -> Result<Self, String> {
        (level <= 4)
            .then_some(Self(level))
            .ok_or_else(|| format!("亮度必须为 0 到 4，收到 {level}"))
    }

    pub const fn get(self) -> u8 {
        self.0
    }
}

impl fmt::Display for Brightness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Validated 24-bit RGB color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RgbColor(u32);

impl RgbColor {
    pub fn new(rgb: u32) -> Result<Self, String> {
        if rgb > 0x00ff_ffff {
            return Err(format!("RGB 颜色必须为 24 位，收到 {rgb:#08x}"));
        }
        let [_, red, green, blue] = rgb.to_be_bytes();
        if [red, green, blue].into_iter().all(|channel| channel < 6) {
            return Err("颜色过暗，CLI 会拒绝接近黑色的值".to_owned());
        }
        Ok(Self(rgb))
    }

    pub const fn get(self) -> u32 {
        self.0
    }

    pub fn hex(self) -> String {
        format!("{:06x}", self.0)
    }

    #[cfg(test)]
    pub fn from_hex(text: &str) -> Result<Self, String> {
        if text.len() != 6 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!("RGB 必须为 6 位十六进制，收到 {text:?}"));
        }
        let value = u32::from_str_radix(text, 16).map_err(|_| "RGB 十六进制无效".to_owned())?;
        Self::new(value)
    }

    pub const fn channels(self) -> (u8, u8, u8) {
        (
            ((self.0 >> 16) & 0xff) as u8,
            ((self.0 >> 8) & 0xff) as u8,
            (self.0 & 0xff) as u8,
        )
    }
}

impl fmt::Display for RgbColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

/// Only the GM6BG0Q range exercised on this machine. PL4 has one tested value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuLimits(u8, u8);

impl CpuLimits {
    pub fn new(pl1: u8, pl2: u8) -> Option<Self> {
        ((35..=80).contains(&pl1) && (pl1..=80).contains(&pl2)).then_some(Self(pl1, pl2))
    }

    pub fn values(self) -> [u32; 3] {
        [self.0.into(), self.1.into(), 100]
    }

    pub fn step(self, index: usize, delta: i8) -> Option<Self> {
        match index {
            0 => Self::new(self.0.checked_add_signed(delta)?, self.1),
            1 => Self::new(self.0, self.1.checked_add_signed(delta)?),
            _ => None,
        }
    }
}

impl Default for CpuLimits {
    fn default() -> Self {
        Self(35, 35)
    }
}

/// Every write the console is allowed to request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    CurveTrial(crate::curves::Trial),
    SetMode(Mode),
    SetBoost(bool),
    SetBrightness(Brightness),
    SetRgb(RgbColor),
    RgbEffect(crate::effects::Effect),
    SetCharge(ChargeProfile),
    SetFnLock(bool),
    SetAcAutoBoot(bool),
    SetUsbPowerShare(bool),
    SetLimits(CpuLimits),
    ReleaseLimits,
    DynamicBoost(bool),
    SetMux(bool),
    ResetTdp,
}

impl Action {
    /// The strict argv allowlist. No shell, sudo, fan table, manual fan,
    /// arbitrary TDP value, service name or nvidia-smi command can be produced.
    pub fn arguments(self) -> Vec<String> {
        let pair = |first: &str, second: &str| vec![first.to_owned(), second.to_owned()];
        match self {
            Self::SetMux(discrete) => vec![
                "mux".into(),
                "set".into(),
                if discrete { "discrete" } else { "hybrid" }.into(),
                "--confirm".into(),
            ],
            Self::CurveTrial(pair) => pair.arguments(),
            Self::SetMode(mode) => pair("mode", mode.cli()),
            Self::SetBoost(enabled) => pair("fan", if enabled { "boost" } else { "auto" }),
            Self::SetBrightness(level) => vec!["brightness".to_owned(), level.to_string()],
            Self::RgbEffect(effect) => {
                let mut args = effect.arguments();
                args.push("--session".into());
                args
            }
            Self::SetRgb(rgb) => vec!["rgb".to_owned(), rgb.hex()],
            Self::SetCharge(profile) => pair("charge", profile.cli()),
            Self::SetFnLock(enabled) => pair("fn-lock", if enabled { "on" } else { "off" }),
            Self::SetAcAutoBoot(enabled) => {
                pair("ac-auto-boot", if enabled { "on" } else { "off" })
            }
            Self::SetUsbPowerShare(enabled) => {
                pair("usb-powershare", if enabled { "on" } else { "off" })
            }
            Self::DynamicBoost(start) => pair("boost", if start { "start" } else { "stop" }),
            Self::SetLimits(limits) => {
                let [pl1, pl2, pl4] = limits.values();
                vec![
                    "tdp".into(),
                    pl1.to_string(),
                    pl2.to_string(),
                    pl4.to_string(),
                ]
            }
            Self::ReleaseLimits => pair("tdp", "release"),
            Self::ResetTdp => vec!["reset-tdp".to_owned()],
        }
    }

    pub const fn destructive(self) -> bool {
        matches!(self, Self::ResetTdp | Self::SetMux(_))
    }

    pub fn summary(self) -> String {
        match self {
            Self::SetMux(true) => "保存 NVIDIA 独显直连，需手动重启".into(),
            Self::SetMux(false) => "保存 MSHybrid 混合模式，需手动重启".into(),
            Self::CurveTrial(_) => "双风扇曲线试运行 9 秒".to_owned(),
            Self::SetMode(mode) => format!("切换性能档位为「{}」", mode.label()),
            Self::SetBoost(true) => "临时开启风扇 Boost".to_owned(),
            Self::SetBoost(false) => "恢复风扇自动控制".to_owned(),
            Self::SetBrightness(level) => format!("设置键盘背光为 {level} 档"),
            Self::RgbEffect(effect) => format!(
                "单区灯效 · {} · {} 秒 · 结束色 #{:06x}",
                effect.pattern.label(),
                effect.seconds(),
                effect.base()
            ),
            Self::SetRgb(rgb) => format!("设置键盘 RGB 为 #{}", rgb.hex()),
            Self::SetCharge(profile) => format!("切换充电策略为「{}」", profile.label()),
            Self::SetFnLock(true) => "开启 Fn 锁".to_owned(),
            Self::SetFnLock(false) => "关闭 Fn 锁".to_owned(),
            Self::SetAcAutoBoot(true) => "开启插电自动开机".to_owned(),
            Self::SetAcAutoBoot(false) => "关闭插电自动开机".to_owned(),
            Self::SetUsbPowerShare(true) => "开启 USB 关机供电".to_owned(),
            Self::SetUsbPowerShare(false) => "关闭 USB 关机供电".to_owned(),
            Self::SetLimits(limits) => {
                let [a, b, c] = limits.values();
                format!("应用 CPU 功耗覆盖  PL1 {a} W / PL2 {b} W / PL4 {c} W")
            }
            Self::ReleaseLimits => "释放本模块的 CPU 功耗覆盖".into(),
            Self::DynamicBoost(true) => "启动 NVIDIA Dynamic Boost 服务".into(),
            Self::DynamicBoost(false) => "停止 NVIDIA Dynamic Boost 服务".into(),
            Self::ResetTdp => "清除旧版功耗覆盖".to_owned(),
        }
    }

    pub fn confirmation_body(self) -> &'static str {
        if matches!(self, Self::RgbEffect(_)) {
            "整块键盘同步变色。正常停止或到时会提交指定基色。无法读取原色，出错时立即停写，可能停在中间色。"
        } else if matches!(self, Self::SetMux(_)) {
            "将备份并写入 UEFI 图形模式。Linux 写入尚未实机验收，有黑屏风险。保持供电，确认能进入 BIOS 恢复。不会自动重启。"
        } else if matches!(self, Self::SetLimits(_)) {
            "仅在接通电源且 Dynamic Boost 服务停止时应用。覆盖会保留到主动释放或驱动清理，关闭控制台不会释放。PL2、PL4 的短时限制效果未确认。"
        } else if matches!(self, Self::ReleaseLimits) {
            "仅释放当前模块设置且仍匹配的功耗值，完成后核对三项读数是否归零。"
        } else if matches!(self, Self::DynamicBoost(_)) {
            "只启停 nvidia-powerd，不改变开机设置。运行时可能调整 CPU 与 GPU 的功耗分配，服务状态不能证明实际增益。"
        } else if matches!(self, Self::CurveTrial(_)) {
            "将临时接管两路风扇，准备和恢复共约 55 秒。CPU 达 87°C 或 GPU 达 70°C 会退出。关闭窗口后限时任务可能继续，结束自动交回固件。"
        } else if self.destructive() {
            "此操作会清除匹配旧版预设的功耗覆盖，属于高风险写入。它不会自动恢复，也不会修改风扇表。默认取消；只有明确点击高风险确认按钮后才会执行。"
        } else {
            "将修改 EC、键盘或电源设置。确认后执行，并在完成后重新读取状态；默认取消。"
        }
    }

    pub const fn command_name(self) -> &'static str {
        match self {
            Self::SetMux(_) => "mux",
            Self::CurveTrial(_) => "curve-run",
            Self::SetMode(_) => "mode",
            Self::SetBoost(_) => "fan",
            Self::SetBrightness(_) => "brightness",
            Self::SetRgb(_) => "rgb",
            Self::RgbEffect(_) => "rgb-effect",
            Self::SetCharge(_) => "charge",
            Self::SetFnLock(_) => "fn-lock",
            Self::SetAcAutoBoot(_) => "ac-auto-boot",
            Self::SetUsbPowerShare(_) => "usb-powershare",
            Self::DynamicBoost(_) => "boost",
            Self::SetLimits(_) | Self::ReleaseLimits => "tdp",
            Self::ResetTdp => "reset-tdp",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brightness(level: u8) -> Brightness {
        Brightness::new(level).expect("valid brightness")
    }

    fn rgb(value: u32) -> RgbColor {
        RgbColor::new(value).expect("valid rgb")
    }

    #[test]
    fn allowlist_is_exact() {
        let cases = [
            (Action::SetMode(Mode::Office), vec!["mode", "office"]),
            (Action::SetMode(Mode::Balance), vec!["mode", "balance"]),
            (Action::SetMode(Mode::Turbo), vec!["mode", "turbo"]),
            (Action::SetBoost(true), vec!["fan", "boost"]),
            (Action::SetBoost(false), vec!["fan", "auto"]),
            (
                Action::SetBrightness(brightness(0)),
                vec!["brightness", "0"],
            ),
            (
                Action::SetBrightness(brightness(4)),
                vec!["brightness", "4"],
            ),
            (Action::SetRgb(rgb(0xff_8000)), vec!["rgb", "ff8000"]),
            (
                Action::SetCharge(ChargeProfile::HighCapacity),
                vec!["charge", "high-capacity"],
            ),
            (
                Action::SetCharge(ChargeProfile::Balanced),
                vec!["charge", "balanced"],
            ),
            (
                Action::SetCharge(ChargeProfile::Stationary),
                vec!["charge", "stationary"],
            ),
            (Action::SetFnLock(true), vec!["fn-lock", "on"]),
            (Action::SetFnLock(false), vec!["fn-lock", "off"]),
            (Action::SetAcAutoBoot(true), vec!["ac-auto-boot", "on"]),
            (Action::SetAcAutoBoot(false), vec!["ac-auto-boot", "off"]),
            (Action::SetUsbPowerShare(true), vec!["usb-powershare", "on"]),
            (
                Action::SetUsbPowerShare(false),
                vec!["usb-powershare", "off"],
            ),
            (Action::ResetTdp, vec!["reset-tdp"]),
        ];

        for (action, expected) in cases {
            let args = action.arguments();
            assert_eq!(args, expected, "{action:?}");
            for arg in &args {
                assert!(!arg.contains("sudo"), "{action:?}");
                assert!(!arg.contains("manual"), "{action:?}");
                assert!(!arg.contains("--persist"), "{action:?}");
                assert!(!arg.contains(' '), "{action:?}");
                assert!(!arg.contains('/'), "{action:?}");
                assert!(!arg.contains(".."), "{action:?}");
            }
            assert!(
                !args.iter().any(|arg| arg == "tdp"),
                "unexpected limits command: {action:?}"
            );
            assert!(
                !args.iter().any(|arg| arg == "start" || arg == "stop"),
                "unexpected service command: {action:?}"
            );
        }
    }

    #[test]
    fn power_arguments_are_bounded_and_distinct_from_fan_boost() {
        for (a, b) in [(34, 35), (36, 35), (35, 81), (81, 81)] {
            assert!(CpuLimits::new(a, b).is_none());
        }
        let limits = CpuLimits::default();
        assert!(limits.step(0, 1).is_none());
        assert!(limits.step(1, -1).is_none());
        assert_eq!(limits.step(1, 1).unwrap().values(), [35, 36, 100]);
        assert_eq!(
            Action::SetLimits(CpuLimits::new(80, 80).unwrap()).arguments(),
            ["tdp", "80", "80", "100"]
        );
        assert_eq!(Action::ReleaseLimits.arguments(), ["tdp", "release"]);
        assert_eq!(Action::DynamicBoost(true).arguments(), ["boost", "start"]);
        assert_eq!(Action::DynamicBoost(false).arguments(), ["boost", "stop"]);
    }

    #[test]
    fn invalid_values_are_rejected_before_command_construction() {
        for level in [5, 6, 255] {
            assert!(Brightness::new(level).is_err(), "{level}");
        }
        for value in [0x0100_0000, u32::MAX] {
            assert!(RgbColor::new(value).is_err(), "{value:#x}");
        }
        for value in [0, 0x000001, 0x000505] {
            assert!(RgbColor::new(value).is_err(), "{value:#x}");
        }
        for text in ["", "12345", "1234567", "gggggg", "+ff000"] {
            assert!(RgbColor::from_hex(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn rgb_round_trips_as_lowercase_hex() {
        let color = RgbColor::new(0x40c8e0).unwrap();
        assert_eq!(color.hex(), "40c8e0");
        assert_eq!(color.channels(), (0x40, 0xc8, 0xe0));
        assert_eq!(RgbColor::from_hex("40C8E0").unwrap(), color);
    }

    #[test]
    fn destructive_action_is_marked() {
        assert!(Action::ResetTdp.destructive());
        assert!(!Action::SetBoost(true).destructive());
        assert!(Action::ResetTdp.confirmation_body().contains("高风险"));
        assert_eq!(Action::ResetTdp.command_name(), "reset-tdp");
    }
}
