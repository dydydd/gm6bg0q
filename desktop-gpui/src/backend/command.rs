//! Write-side model for the GM6BG0Q CLI.
//!
//! The UI never builds a shell command. It only creates the small, closed set
//! of [`Action`] values below, and this module turns them into the exact argv
//! that the CLI documents. That keeps the write allowlist testable and keeps
//! arbitrary commands, privilege escalation, fan tables and TDP values out of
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

/// Every write the console is allowed to request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    CurveTrial(crate::curves::Trial),
    SetMode(Mode),
    SetBoost(bool),
    SetBrightness(Brightness),
    SetRgb(RgbColor),
    SetCharge(ChargeProfile),
    SetFnLock(bool),
    SetAcAutoBoot(bool),
    SetUsbPowerShare(bool),
    ResetTdp,
}

impl Action {
    /// The strict argv allowlist. No shell, sudo, fan table, manual fan,
    /// arbitrary TDP value, nvidia-smi or powerd start/stop can be produced.
    pub fn arguments(self) -> Vec<String> {
        let pair = |first: &str, second: &str| vec![first.to_owned(), second.to_owned()];
        match self {
            Self::CurveTrial(pair) => pair.arguments(),
            Self::SetMode(mode) => pair("mode", mode.cli()),
            Self::SetBoost(enabled) => pair("fan", if enabled { "boost" } else { "auto" }),
            Self::SetBrightness(level) => vec!["brightness".to_owned(), level.to_string()],
            Self::SetRgb(rgb) => vec!["rgb".to_owned(), rgb.hex()],
            Self::SetCharge(profile) => pair("charge", profile.cli()),
            Self::SetFnLock(enabled) => pair("fn-lock", if enabled { "on" } else { "off" }),
            Self::SetAcAutoBoot(enabled) => {
                pair("ac-auto-boot", if enabled { "on" } else { "off" })
            }
            Self::SetUsbPowerShare(enabled) => {
                pair("usb-powershare", if enabled { "on" } else { "off" })
            }
            Self::ResetTdp => vec!["reset-tdp".to_owned()],
        }
    }

    pub const fn destructive(self) -> bool {
        matches!(self, Self::ResetTdp)
    }

    pub fn summary(self) -> String {
        match self {
            Self::CurveTrial(_) => "双风扇曲线试运行 9 秒".to_owned(),
            Self::SetMode(mode) => format!("切换性能档位为「{}」", mode.label()),
            Self::SetBoost(true) => "临时开启风扇 Boost".to_owned(),
            Self::SetBoost(false) => "恢复风扇自动控制".to_owned(),
            Self::SetBrightness(level) => format!("设置键盘背光为 {level} 档"),
            Self::SetRgb(rgb) => format!("设置键盘 RGB 为 #{}", rgb.hex()),
            Self::SetCharge(profile) => format!("切换充电策略为「{}」", profile.label()),
            Self::SetFnLock(true) => "开启 Fn 锁".to_owned(),
            Self::SetFnLock(false) => "关闭 Fn 锁".to_owned(),
            Self::SetAcAutoBoot(true) => "开启插电自动开机".to_owned(),
            Self::SetAcAutoBoot(false) => "关闭插电自动开机".to_owned(),
            Self::SetUsbPowerShare(true) => "开启 USB 关机供电".to_owned(),
            Self::SetUsbPowerShare(false) => "关闭 USB 关机供电".to_owned(),
            Self::ResetTdp => "重置 TDP 持久化设置".to_owned(),
        }
    }

    pub fn confirmation_body(self) -> &'static str {
        if matches!(self, Self::CurveTrial(_)) {
            "将临时接管两路风扇，准备和恢复共约 55 秒。CPU 达 87°C 或 GPU 达 70°C 会退出。关闭窗口后限时任务可能继续，结束自动交回固件。"
        } else if self.destructive() {
            "此操作会清除 TDP 持久化设置，属于高风险写入。它不会自动恢复，也不会修改风扇表。默认取消；只有明确点击高风险确认按钮后才会执行。"
        } else {
            "将修改 EC、键盘或电源设置。确认后执行，并在完成后重新读取状态；默认取消。"
        }
    }

    pub const fn command_name(self) -> &'static str {
        match self {
            Self::CurveTrial(_) => "curve-run",
            Self::SetMode(_) => "mode",
            Self::SetBoost(_) => "fan",
            Self::SetBrightness(_) => "brightness",
            Self::SetRgb(_) => "rgb",
            Self::SetCharge(_) => "charge",
            Self::SetFnLock(_) => "fn-lock",
            Self::SetAcAutoBoot(_) => "ac-auto-boot",
            Self::SetUsbPowerShare(_) => "usb-powershare",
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
                "only reset-tdp may mention TDP: {action:?}"
            );
            assert!(
                !args.iter().any(|arg| arg == "start" || arg == "stop"),
                "powerd service control is not allowed: {action:?}"
            );
        }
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
