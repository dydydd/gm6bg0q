use std::io;

pub const HELP: &str = "gm6bg0q [status|gpu|firmware|sensors]
gm6bg0q policy
gm6bg0q check
gm6bg0q check-keys
gm6bg0q lid
gm6bg0q lid-events
gm6bg0q watch-resume [seconds]  (10..3600, 默认 180)
gm6bg0q cpu-power  (只读 CPU 封装功耗，每两秒一次，最多 1800 次)
gm6bg0q boost [seconds]  (默认 0 单次, 1..3600)
gm6bg0q boost start|stop  (显式控制 nvidia-powerd 服务，会改变系统功耗策略)
gm6bg0q charge-watch [seconds]  (默认 0 单次, 1..86400)
gm6bg0q charge-ec
gm6bg0q curve CPU GPU [seconds]  (只读预览，格式 0:30,80/75:100，省略秒数仅校验曲线)
gm6bg0q curve-check CPU GPU seconds  (只读演练，1..3600 秒)
gm6bg0q curve-run CPU GPU seconds  (限时写入，最低 50%，CPU 87°C 或 GPU 70°C 退出)
gm6bg0q mux
gm6bg0q mux compare A B A2
gm6bg0q mux state
gm6bg0q mux plan hybrid|discrete  (只读预检)
gm6bg0q mux set hybrid|discrete --confirm  (写 UEFI，需本机对照和手动重启)
gm6bg0q mode office|balance|gaming|turbo|cycle [--persist]
gm6bg0q restore
gm6bg0q listen [--persist]
gm6bg0q fan boost|auto|manual CPU GPU|release
gm6bg0q tdp PL1 PL2 PL4|release
gm6bg0q charge high-capacity|balanced|stationary
gm6bg0q fn-lock on|off
gm6bg0q ac-auto-boot on|off
gm6bg0q usb-powershare on|off
gm6bg0q touchpad status|restore
gm6bg0q touchpad on|off|toggle [--persist]
gm6bg0q brightness 0..4
gm6bg0q rgb RRGGBB
gm6bg0q rgb-preview|rgb-effect breathe|fade|cycle RRGGBB RRGGBB seconds  (5..120 秒)
gm6bg0q reset-tdp";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Help,
    Status,
    Gpu,
    Firmware,
    Sensors,
    Policy,
    Check,
    CheckKeys,
    Lid,
    LidEvents,
    WatchResume(u32),
    CpuPower,
    Boost(u32),
    BoostService(bool),
    ChargeWatch(u32),
    ChargeEc,
    Curve(u32),
    CurveCheck(u32),
    CurveRun(u32),
    Mux,
    MuxCompare,
    MuxState,
    MuxSwitch { discrete: bool, write: bool },
    Touchpad(Option<&'static str>),
    TouchpadPersist(&'static str),
    Mode(Option<u8>, bool),
    Restore,
    Listen(bool),
    RgbEffect(crate::effects::Effect, bool),
    RgbPreview(crate::effects::Effect),
    Set(&'static str, u32),
}

fn decimal(value: &str) -> Option<u32> {
    if value.is_empty()
        || !value.bytes().all(|b| b.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return None;
    }
    value.parse().ok()
}

pub fn parse(args: &[&str]) -> io::Result<Action> {
    use Action::*;
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, HELP);
    let (args, persist) = match args {
        [head @ .., "--persist"] => (head, true),
        _ => (args, false),
    };
    Ok(match args {
        ["mode", name] => Mode(
            match *name {
                "office" => Some(0),
                "balance" | "gaming" => Some(1),
                "turbo" => Some(2),
                "cycle" => None,
                _ => return Err(invalid()),
            },
            persist,
        ),
        ["listen"] => Listen(persist),
        ["touchpad", "on"] if persist => TouchpadPersist("on"),
        ["touchpad", "off"] if persist => TouchpadPersist("off"),
        ["touchpad", "toggle"] if persist => TouchpadPersist("toggle"),
        _ if persist => return Err(invalid()),
        ["-h" | "--help" | "help"] => Help,
        [] | ["status"] => Status,
        ["gpu"] => Gpu,
        ["firmware"] => Firmware,
        ["sensors"] => Sensors,
        ["policy"] => Policy,
        ["check"] => Check,
        ["check-keys"] => CheckKeys,
        ["lid"] => Lid,
        ["lid-events"] => LidEvents,
        ["cpu-power"] => CpuPower,
        ["boost"] => Boost(0),
        ["boost", "start"] => BoostService(true),
        ["boost", "stop"] => BoostService(false),
        ["boost", value] => Boost(
            decimal(value)
                .filter(|v| (1..=3600).contains(v))
                .ok_or_else(invalid)?,
        ),
        ["charge-watch"] => ChargeWatch(0),
        ["charge-watch", value] => ChargeWatch(
            decimal(value)
                .filter(|v| (1..=86400).contains(v))
                .ok_or_else(invalid)?,
        ),
        ["charge-ec"] => ChargeEc,
        ["curve", cpu, gpu] if cpu.contains(':') && gpu.contains(':') => Curve(0),
        ["curve", cpu, gpu, value] if cpu.contains(':') && gpu.contains(':') => Curve(
            decimal(value)
                .filter(|v| (1..=3600).contains(v))
                .ok_or_else(invalid)?,
        ),
        [op @ ("curve-check" | "curve-run"), cpu, gpu, value]
            if cpu.contains(':') && gpu.contains(':') =>
        {
            let seconds = decimal(value)
                .filter(|v| (1..=3600).contains(v))
                .ok_or_else(invalid)?;
            if *op == "curve-check" {
                CurveCheck(seconds)
            } else {
                CurveRun(seconds)
            }
        }
        ["mux"] => Mux,
        ["mux", "state"] => MuxState,
        ["mux", "plan", mode @ ("hybrid" | "discrete")] => MuxSwitch {
            discrete: *mode == "discrete",
            write: false,
        },
        ["mux", "set", mode @ ("hybrid" | "discrete"), "--confirm"] => MuxSwitch {
            discrete: *mode == "discrete",
            write: true,
        },
        ["mux", "compare", a, b, c]
            if [a, b, c]
                .iter()
                .all(|p| !p.is_empty() && !p.starts_with("--")) =>
        {
            MuxCompare
        }
        ["watch-resume"] => WatchResume(180),
        ["watch-resume", value] => WatchResume(
            decimal(value)
                .filter(|v| (10..=3600).contains(v))
                .ok_or_else(invalid)?,
        ),
        ["touchpad", "status"] => Touchpad(None),
        ["touchpad", "on"] => Touchpad(Some("on")),
        ["touchpad", "off"] => Touchpad(Some("off")),
        ["touchpad", "toggle"] => Touchpad(Some("toggle")),
        ["touchpad", "restore"] => Touchpad(Some("restore")),
        ["ac-auto-boot", "on"] => Set("ac_auto_boot", 1),
        ["ac-auto-boot", "off"] => Set("ac_auto_boot", 0),
        ["usb-powershare", "on"] => Set("usb_powershare", 1),
        ["usb-powershare", "off"] => Set("usb_powershare", 0),
        ["restore"] => Restore,
        ["fan", "boost"] => Set("boost", 1),
        ["fan", "auto"] => Set("boost", 0),
        ["fan", "manual", cpu, gpu] => {
            let cpu = decimal(cpu)
                .filter(|v| (50..=200).contains(v))
                .ok_or_else(invalid)?;
            let gpu = decimal(gpu)
                .filter(|v| (50..=200).contains(v))
                .ok_or_else(invalid)?;
            Set("manual_fan", (cpu << 8) | gpu)
        }
        ["fan", "release"] => Set("manual_fan", 0),
        ["tdp", pl1, pl2, pl4] => {
            let pl1 = decimal(pl1)
                .filter(|v| (35..=95).contains(v))
                .ok_or_else(invalid)?;
            let pl2 = decimal(pl2)
                .filter(|v| *v >= pl1 && *v <= 95)
                .ok_or_else(invalid)?;
            let pl4 = decimal(pl4)
                .filter(|v| (100..=215).contains(v))
                .ok_or_else(invalid)?;
            Set("tdp", (pl1 << 16) | (pl2 << 8) | pl4)
        }
        ["tdp", "release"] => Set("tdp", 0),
        ["charge", "high-capacity"] => Set("charge", 0),
        ["charge", "balanced"] => Set("charge", 1),
        ["charge", "stationary"] => Set("charge", 2),
        ["fn-lock", "on"] => Set("fn_lock", 1),
        ["fn-lock", "off"] => Set("fn_lock", 0),
        ["brightness", v] if v.len() == 1 && matches!(v.as_bytes()[0], b'0'..=b'4') => {
            Set("brightness", u32::from(v.as_bytes()[0] - b'0'))
        }
        [
            cmd @ ("rgb-preview" | "rgb-effect"),
            pattern,
            a,
            b,
            t,
            tail @ ..,
        ] => {
            use crate::effects::{Effect, Pattern};
            let pattern = match *pattern {
                "breathe" => Pattern::Breathe,
                "fade" => Pattern::Fade,
                "cycle" => Pattern::Cycle,
                _ => return Err(invalid()),
            };
            let color = |s: &str| {
                if s.len() != 6 || !s.bytes().all(|ch| ch.is_ascii_hexdigit()) {
                    return Err(invalid());
                }
                u32::from_str_radix(s, 16).map_err(|_| invalid())
            };
            let effect = Effect::new(
                pattern,
                color(a)?,
                color(b)?,
                decimal(t).ok_or_else(invalid)?,
            )
            .ok_or_else(invalid)?;
            match (*cmd, tail) {
                ("rgb-preview", []) => RgbPreview(effect),
                ("rgb-effect", []) => RgbEffect(effect, false),
                ("rgb-effect", ["--session"]) => RgbEffect(effect, true),
                _ => return Err(invalid()),
            }
        }
        ["rgb", v] if v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let rgb = u32::from_str_radix(v, 16).map_err(|_| invalid())?;
            if rgb.to_be_bytes().iter().all(|&v| v < 6) {
                return Err(invalid());
            }
            Set("rgb", rgb)
        }
        ["reset-tdp"] => Set("reset_tdp", 1),
        _ => return Err(invalid()),
    })
}

#[cfg(test)]
mod tests {
    use super::{Action::*, parse};
    #[test]
    fn explicit_persistence_only() {
        assert_eq!(parse(&[]).unwrap(), Status);
        assert_eq!(parse(&["gpu"]).unwrap(), Gpu);
        assert_eq!(parse(&["listen"]).unwrap(), Listen(false));
        assert_eq!(parse(&["mode", "gaming"]).unwrap(), Mode(Some(1), false));
        assert_eq!(
            parse(&["mode", "balance", "--persist"]).unwrap(),
            Mode(Some(1), true)
        );
        assert_eq!(parse(&["mode", "cycle"]).unwrap(), Mode(None, false));
        assert_eq!(parse(&["rgb", "ff8000"]).unwrap(), Set("rgb", 0xff8000));
        for args in [
            &["--persist"][..],
            &["gpu", "--persist"],
            &["restore", "--persist"],
            &["fan", "boost", "--persist"],
            &["brightness", "5"],
            &["rgb", "000505"],
            &["rgb", "+f0000"],
            &["mode", "custom"],
            &["charge", "3"],
            &["reset-tdp", "1"],
            &["../profile", "2"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn touchpad_persist_and_restore() {
        assert_eq!(parse(&["touchpad", "status"]).unwrap(), Touchpad(None));
        assert_eq!(parse(&["touchpad", "on"]).unwrap(), Touchpad(Some("on")));
        assert_eq!(
            parse(&["touchpad", "toggle"]).unwrap(),
            Touchpad(Some("toggle"))
        );
        assert_eq!(
            parse(&["touchpad", "off", "--persist"]).unwrap(),
            TouchpadPersist("off")
        );
        assert_eq!(
            parse(&["touchpad", "toggle", "--persist"]).unwrap(),
            TouchpadPersist("toggle")
        );
        assert_eq!(
            parse(&["touchpad", "restore"]).unwrap(),
            Touchpad(Some("restore"))
        );
        for args in [
            &["touchpad", "status", "--persist"][..],
            &["touchpad", "restore", "--persist"],
            &["touchpad", "on", "--persist", "extra"],
            &["touchpad", "restore", "extra"],
            &["touchpad", "persist"],
            &["--persist", "touchpad", "on"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn read_only_monitor_commands() {
        assert_eq!(parse(&["cpu-power"]).unwrap(), CpuPower);
        for arg in ["--persist", "0", "/sys", "start"] {
            assert!(parse(&["cpu-power", arg]).is_err());
        }
        assert_eq!(parse(&["boost"]).unwrap(), Boost(0));
        assert_eq!(parse(&["boost", "1"]).unwrap(), Boost(1));
        assert_eq!(parse(&["boost", "3600"]).unwrap(), Boost(3600));
        assert_eq!(parse(&["boost", "start"]).unwrap(), BoostService(true));
        assert_eq!(parse(&["boost", "stop"]).unwrap(), BoostService(false));
        assert_eq!(parse(&["charge-watch"]).unwrap(), ChargeWatch(0));
        assert_eq!(parse(&["charge-watch", "1"]).unwrap(), ChargeWatch(1));
        assert_eq!(
            parse(&["charge-watch", "86400"]).unwrap(),
            ChargeWatch(86400)
        );
        assert_eq!(parse(&["charge-ec"]).unwrap(), ChargeEc);
        assert_eq!(
            parse(&["curve", "0:10,85/75:100", "0:20,80/75:100"]).unwrap(),
            Curve(0)
        );
        assert_eq!(
            parse(&["curve", "0:30,70/60:100", "0:30,80/70:100", "3600"]).unwrap(),
            Curve(3600)
        );
        assert_eq!(parse(&["lid-events"]).unwrap(), LidEvents);
        assert_eq!(parse(&["mux"]).unwrap(), Mux);
        assert_eq!(parse(&["mux", "state"]).unwrap(), MuxState);
        assert_eq!(
            parse(&["mux", "plan", "hybrid"]).unwrap(),
            MuxSwitch {
                discrete: false,
                write: false
            }
        );
        assert_eq!(
            parse(&["mux", "set", "discrete", "--confirm"]).unwrap(),
            MuxSwitch {
                discrete: true,
                write: true
            }
        );
        assert_eq!(
            parse(&["mux", "compare", "before.efi", "test.efi", "after.efi"]).unwrap(),
            MuxCompare
        );
        for args in [
            &["boost", "0"][..],
            &["boost", "3601"],
            &["boost", "01"],
            &["boost", "+1"],
            &["boost", "start", "extra"],
            &["boost", "auto"],
            &["boost", "start", "--persist"],
            &["boost", "3600", "--persist"],
            &["charge-watch", "0"],
            &["charge-watch", "86401"],
            &["charge-watch", "01"],
            &["charge-watch", "1", "--persist"],
            &["charge-watch", "1", "2"],
            &["charge-ec", "extra"],
            &["charge-ec", "--persist"],
            &["curve"],
            &["curve", "1"],
            &["curve", "01", "2"],
            &["curve", "1", "+2"],
            &["curve", "0:30,70/60:100", "0:30,80/70:100", "0"],
            &["curve", "0:30,70/60:100", "0:30,80/70:100", "3601"],
            &["curve", "0:30,70/60:100", "0:30,80/70:100", "01"],
            &["curve", "0:30,70/60:100", "0:30,80/70:100", "3", "4"],
            &[
                "curve",
                "0:30,70/60:100",
                "0:30,80/70:100",
                "3",
                "--persist",
            ],
            &["lid-events", "extra"],
            &["lid-events", "--persist"],
            &["mux", "extra"],
            &["mux", "set", "hybrid"],
            &["mux", "set", "discrete", "--persist"],
            &["mux", "set", "hybrid", "--confirm", "--persist"],
            &["mux", "plan", "hybrid", "--confirm"],
            &["mux", "set", "1", "--confirm"],
            &["mux", "--persist"],
            &["mux", "compare", "1", "2"],
            &["mux", "compare", "1", "2", ""],
            &["mux", "compare", "1", "--persist", "3"],
            &["mux", "compare", "1", "2", "3", "4"],
            &["mux", "compare", "1", "2", "3", "--persist"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn policy_check_and_watch_resume() {
        assert_eq!(parse(&["policy"]).unwrap(), Policy);
        assert_eq!(parse(&["check"]).unwrap(), Check);
        assert_eq!(parse(&["check-keys"]).unwrap(), CheckKeys);
        assert_eq!(parse(&["lid"]).unwrap(), Lid);
        assert!(parse(&["lid", "--persist"]).is_err());
        assert!(parse(&["check-keys", "--persist"]).is_err());
        assert_eq!(parse(&["watch-resume"]).unwrap(), WatchResume(180));
        assert_eq!(parse(&["watch-resume", "10"]).unwrap(), WatchResume(10));
        assert_eq!(parse(&["watch-resume", "180"]).unwrap(), WatchResume(180));
        assert_eq!(parse(&["watch-resume", "3600"]).unwrap(), WatchResume(3600));
        for args in [
            &["watch-resume", "9"][..],
            &["watch-resume", "3601"],
            &["watch-resume", "0"],
            &["watch-resume", "09"],
            &["watch-resume", "010"],
            &["watch-resume", "+10"],
            &["watch-resume", "-10"],
            &["watch-resume", "1.5"],
            &["watch-resume", ""],
            &["watch-resume", "abc"],
            &["watch-resume", "4294967296"],
            &["watch-resume", "180", "1"],
            &["watch-resume", "--persist"],
            &["watch-resume", "180", "--persist"],
            &["policy", "--persist"],
            &["check", "--persist"],
            &["policy", "extra"],
            &["check", "extra"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn live_curves_require_bounded_explicit_duration() {
        for op in ["curve-check", "curve-run"] {
            let args = [op, "0:50,80/70:100", "0:50,60/50:100"];
            for n in ["1", "3600"] {
                let secs = n.parse().unwrap();
                assert_eq!(
                    parse(&[op, args[1], args[2], n]).unwrap(),
                    if op == "curve-run" {
                        CurveRun(secs)
                    } else {
                        CurveCheck(secs)
                    }
                );
            }
            assert!(parse(&args).is_err());
            assert!(parse(&[op, args[1], args[2], "1", "--persist"]).is_err());
            for n in ["", "0", "01", "+3", "3601", "4294967296"] {
                assert!(parse(&[op, args[1], args[2], n]).is_err());
            }
        }
    }

    #[test]
    fn manual_fan_and_tdp_ranges() {
        assert_eq!(
            parse(&["fan", "manual", "50", "200"]).unwrap(),
            Set("manual_fan", (50 << 8) | 200)
        );
        assert_eq!(
            parse(&["fan", "manual", "200", "50"]).unwrap(),
            Set("manual_fan", (200 << 8) | 50)
        );
        assert_eq!(parse(&["fan", "release"]).unwrap(), Set("manual_fan", 0));
        assert_eq!(parse(&["fan", "boost"]).unwrap(), Set("boost", 1));
        assert_eq!(parse(&["fan", "auto"]).unwrap(), Set("boost", 0));
        for args in [
            &["fan", "manual"][..],
            &["fan", "manual", "49", "100"],
            &["fan", "manual", "100", "201"],
            &["fan", "manual", "100", "050"],
            &["fan", "manual", "+100", "100"],
            &["fan", "manual", "100", "-100"],
            &["fan", "manual", "100", "100", "1"],
            &["fan", "manual", "100", "100", "--persist"],
            &["fan", "manual", "4294967296", "100"],
            &["fan", "release", "--persist"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
        assert_eq!(
            parse(&["tdp", "35", "35", "100"]).unwrap(),
            Set("tdp", (35 << 16) | (35 << 8) | 100)
        );
        assert_eq!(
            parse(&["tdp", "95", "95", "215"]).unwrap(),
            Set("tdp", (95 << 16) | (95 << 8) | 215)
        );
        assert_eq!(parse(&["tdp", "release"]).unwrap(), Set("tdp", 0));
        for args in [
            &["tdp"][..],
            &["tdp", "release", "--persist"],
            &["tdp", "34", "40", "100"],
            &["tdp", "96", "96", "100"],
            &["tdp", "80", "79", "100"],
            &["tdp", "80", "96", "100"],
            &["tdp", "80", "80", "99"],
            &["tdp", "80", "80", "216"],
            &["tdp", "080", "80", "100"],
            &["tdp", "+80", "80", "100"],
            &["tdp", "80", "80", "100", "1"],
            &["tdp", "80", "80", "100", "--persist"],
            &["tdp", "4294967296", "80", "100"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn effect_allowlist() {
        for name in ["cycle", "fade", "breathe"] {
            let args = ["rgb-effect", name, "22d3ee", "fb7185", "24"];
            let RgbEffect(effect, false) = parse(&args).unwrap() else {
                panic!()
            };
            assert_eq!(effect.arguments(), args);
            let mut session = args.to_vec();
            session.push("--session");
            assert_eq!(parse(&session).unwrap(), RgbEffect(effect, true));
            session[0] = "rgb-preview";
            assert!(parse(&session).is_err());
            assert_eq!(parse(&session[..5]).unwrap(), RgbPreview(effect));
        }
        for (i, value) in [
            (1, "wave"),
            (2, "+ff000"),
            (3, "000000"),
            (4, "121"),
            (4, "024"),
            (5, "--persist"),
        ] {
            let mut args = ["rgb-effect", "cycle", "ffffff", "abcdef", "12", "--session"];
            args[i] = value;
            assert!(parse(&args).is_err());
        }
    }
}
