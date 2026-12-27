use std::{fs, io, path::Path, thread, time::Duration};
const MIN_LEVELS: usize = 2;
const MAX_LEVELS: usize = 16;
const MAX_VALUE: u8 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Level {
    rise: u8,
    fall: u8,
    duty: u8,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Curve {
    levels: Vec<Level>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FanState {
    level: usize,
}
impl FanState {
    fn new() -> Self {
        Self { level: 0 }
    }
    fn update(&mut self, curve: &Curve, temp: u32) -> u8 {
        let n = curve.levels.len();
        while self.level + 1 < n && temp >= u32::from(curve.levels[self.level + 1].rise) {
            self.level += 1;
        }
        while self.level > 0 && temp <= u32::from(curve.levels[self.level].fall) {
            self.level -= 1;
        }
        curve.levels[self.level].duty
    }
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn parse_num(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}
fn parse_curve(text: &str) -> io::Result<Curve> {
    let parts: Vec<&str> = text.split(',').collect();
    if !(MIN_LEVELS..=MAX_LEVELS).contains(&parts.len()) {
        return Err(invalid("曲线档位必须为 2 到 16 档"));
    }
    let mut levels = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        let (temp_part, duty_part) = part
            .split_once(':')
            .ok_or_else(|| invalid("曲线档位缺少冒号"))?;
        let duty = parse_num(duty_part).ok_or_else(|| invalid("占空比不是十进制整数"))?;
        if duty > u32::from(MAX_VALUE) {
            return Err(invalid("占空比必须在 0 到 100 之间"));
        }
        if index == 0 {
            if temp_part != "0" {
                return Err(invalid("首档必须为 0:duty"));
            }
            levels.push(Level {
                rise: 0,
                fall: 0,
                duty: duty as u8,
            });
            continue;
        }
        let (rise_part, fall_part) = temp_part
            .split_once('/')
            .ok_or_else(|| invalid("后续档位必须为 rise/fall:duty"))?;
        let rise = parse_num(rise_part).ok_or_else(|| invalid("升温阈值不是十进制整数"))?;
        let fall = parse_num(fall_part).ok_or_else(|| invalid("降温阈值不是十进制整数"))?;
        if rise > u32::from(MAX_VALUE) || fall > u32::from(MAX_VALUE) {
            return Err(invalid("温度阈值必须在 0 到 100 之间"));
        }
        if rise <= fall {
            return Err(invalid("每档升温阈值必须大于降温阈值"));
        }
        let prev = *levels.last().ok_or_else(|| invalid("缺少首档"))?;
        if rise < u32::from(prev.rise) || fall < u32::from(prev.fall) {
            return Err(invalid("温度阈值必须单调不减"));
        }
        if duty < u32::from(prev.duty) {
            return Err(invalid("占空比必须单调不减"));
        }
        levels.push(Level {
            rise: rise as u8,
            fall: fall as u8,
            duty: duty as u8,
        });
    }
    let last = *levels.last().ok_or_else(|| invalid("缺少末档"))?;
    if last.duty != MAX_VALUE {
        return Err(invalid("末档占空比必须为 100"));
    }
    Ok(Curve { levels })
}
fn print_offline(name: &str, curve: &Curve) -> io::Result<()> {
    super::line(format_args!(
        "{name} 离线曲线 {} 档（未访问硬件）",
        curve.levels.len()
    ))?;
    for (index, level) in curve.levels.iter().enumerate() {
        let raw = u16::from(level.duty) * 2;
        if index == 0 {
            super::line(format_args!(
                "  {index}: 0°C -> {}%（raw {raw}）",
                level.duty
            ))?;
        } else {
            super::line(format_args!(
                "  {index}: {}/{}°C -> {}%（raw {raw}）",
                level.rise, level.fall, level.duty
            ))?;
        }
    }
    Ok(())
}
fn interactive(cpu: &Curve, gpu: &Curve, seconds: u32) -> io::Result<()> {
    let dev = super::discover(Path::new("/sys/bus/wmi/devices"))?;
    let hw = super::unique(&dev.with_file_name("hwmon"), |s| s.starts_with("hwmon"))?;
    if fs::read_to_string(hw.join("name"))?.trim() != "gm6bg0q" {
        return Err(io::Error::other("未知 hwmon 设备"));
    }
    let mut cpu_state = FanState::new();
    let mut gpu_state = FanState::new();
    for second in 0..seconds {
        let cpu_milli = super::number(&hw, "temp1_input")?;
        let gpu_milli = super::number(&hw, "temp2_input")?;
        let cpu_rpm = super::number(&hw, "fan1_input")?;
        let gpu_rpm = super::number(&hw, "fan2_input")?;
        let cpu_duty = cpu_state.update(cpu, cpu_milli / 1000);
        let gpu_duty = gpu_state.update(gpu, gpu_milli / 1000);
        let cpu_raw = u16::from(cpu_duty) * 2;
        let gpu_raw = u16::from(gpu_duty) * 2;
        super::line(format_args!(
            "CPU {:.1}°C {cpu_rpm} RPM -> {}%（raw {cpu_raw}）；GPU {:.1}°C {gpu_rpm} RPM -> {}%（raw {gpu_raw}）；仅只读预览，不写 EC",
            cpu_milli as f64 / 1000.0,
            cpu_duty,
            gpu_milli as f64 / 1000.0,
            gpu_duty
        ))?;
        if second + 1 < seconds {
            thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
}
pub fn preview(cpu: &str, gpu: &str, seconds: u32) -> io::Result<()> {
    let cpu_curve = parse_curve(cpu)?;
    let gpu_curve = parse_curve(gpu)?;
    if seconds == 0 {
        print_offline("CPU", &cpu_curve)?;
        return print_offline("GPU", &gpu_curve);
    }
    interactive(&cpu_curve, &gpu_curve, seconds)
}

fn live_curve(text: &str, cutoff: u32) -> io::Result<Curve> {
    let curve = parse_curve(text)?;
    if curve.levels[0].duty < 50
        || !curve
            .levels
            .iter()
            .any(|level| level.duty == 100 && u32::from(level.rise) < cutoff)
    {
        return Err(invalid(
            "实控要求最低 50%，CPU 在 87°C 前、GPU 在 70°C 前达到 100%",
        ));
    }
    Ok(curve)
}

fn session(
    mut tick: impl FnMut(u32) -> io::Result<u32>,
    mut send: impl FnMut(u32) -> io::Result<()>,
    seconds: u32,
    interval: Duration,
) -> io::Result<()> {
    let first = tick(0)?;
    send(0x10000 | first)?;
    let start = std::time::Instant::now();
    let until = start + interval * seconds;
    let result = (|| {
        for step in 1..=seconds {
            thread::sleep(
                (start + interval * step).saturating_duration_since(std::time::Instant::now()),
            );
            if step == seconds {
                break;
            }
            let pair = tick(step)?;
            if !interval.is_zero() && std::time::Instant::now() >= until {
                break;
            }
            send(pair)?;
        }
        Ok(())
    })();
    if let Err(e) = send(0) {
        return Err(io::Error::other(format!(
            "结束时目标确认或释放失败 ({e})，运行结果 {result:?}"
        )));
    }
    result
}

pub fn guarded(dev: &Path, cpu: &str, gpu: &str, seconds: u32, live: bool) -> io::Result<()> {
    use gm6bg0q::manual::{CPU_CUTOFF, GPU_CUTOFF, check_sample};
    use std::io::Write;
    let cpu = live_curve(cpu, CPU_CUTOFF)?;
    let gpu = live_curve(gpu, GPU_CUTOFF)?;
    let hw = super::unique(&dev.with_file_name("hwmon"), |s| s.starts_with("hwmon"))?;
    if fs::read_to_string(hw.join("name"))?.trim() != "gm6bg0q" {
        return Err(io::Error::other("未知 hwmon 设备"));
    }
    for attr in ["boost", "manual_active", "pl1", "pl2", "pl4"] {
        if super::number(dev, attr)? != 0 {
            return Err(io::Error::other(format!("{attr} 非零，无法接管")));
        }
    }
    let request = dev.join("fan_request_raw").try_exists()?;
    if live && !request {
        return Err(io::Error::other(
            "实控需要可读取 fan_request_raw 的新版内核模块",
        ));
    }
    let initial = if request {
        super::number(dev, "fan_request_raw")?
    } else {
        0
    };
    let floor = (
        super::number(dev, "cpu_fan_raw")?.max(initial >> 8),
        super::number(dev, "gpu_fan_raw")?.max(initial & 255),
    );
    if floor.0 > 200 || floor.1 > 200 {
        return Err(io::Error::other("初始风扇请求越界"));
    }
    let (mut cs, mut gs) = (FanState::new(), FanState::new());
    let label = if live { "实控目标" } else { "只读演练" };
    let result = session(
        |step| {
            let t1 = super::number(&hw, "temp1_input")?;
            let t2 = super::number(&hw, "temp2_input")?;
            let r1 = super::number(&hw, "fan1_input")?;
            let r2 = super::number(&hw, "fan2_input")?;
            check_sample(t1, t2, r1, r2).map_err(|_| {
                io::Error::other(format!(
                    "风扇保护触发，CPU {t1} m°C {r1} RPM，GPU {t2} m°C {r2} RPM"
                ))
            })?;
            let a = floor.0.max(2 * u32::from(cs.update(&cpu, t1 / 1000)));
            let b = floor.1.max(2 * u32::from(gs.update(&gpu, t2 / 1000)));
            let measured = if request {
                let pair = super::number(dev, "fan_request_raw")?;
                format!("  采样时 EC 请求 {}/{}", pair >> 8, pair & 255)
            } else {
                String::new()
            };
            writeln!(
                io::stdout().lock(),
                "{label} {step} CPU {}°C {r1} RPM -> raw {a}  GPU {}°C {r2} RPM -> raw {b}{measured}",
                t1 / 1000,
                t2 / 1000
            )?;
            Ok((a << 8) | b)
        },
        |target| {
            if live {
                super::submit(dev, "curve_target", target)?;
            }
            Ok(())
        },
        seconds,
        Duration::from_secs(1),
    );
    if live {
        if super::number(dev, "manual_active")? != 0 || super::number(dev, "fan_control_raw")? != 0
        {
            return Err(io::Error::other(format!(
                "手动状态或 EC 控制字节未清零，运行结果 {result:?}"
            )));
        }
        super::line(format_args!(
            "曲线结束，已核对 manual_active=0 和 EC 控制字节清零"
        ))?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    const VALID: &str = "0:30,55/50:45,75/70:80,85/80:100";

    #[test]
    fn parses_valid_curve() {
        let curve = parse_curve(VALID).unwrap();
        assert_eq!(curve.levels.len(), 4);
        assert_eq!(
            curve.levels[0],
            Level {
                rise: 0,
                fall: 0,
                duty: 30
            }
        );
        assert_eq!(
            curve.levels[1],
            Level {
                rise: 55,
                fall: 50,
                duty: 45
            }
        );
        assert_eq!(curve.levels[3].duty, 100);
        assert!(parse_curve("0:0,1/0:100").is_ok());
    }

    #[test]
    fn rejects_invalid_curves() {
        for text in [
            "",
            "0:100",
            "0:30,55/50:45",
            "0:30,55:45,85/80:100",
            "0:30,50/55:45,85/80:100",
            "0:30,55/50:45,50/40:80,85/80:100",
            "0:30,55/50:45,70/60:40,85/80:100",
            "0:30,101/50:45,101/80:100",
            "0:30,-55/50:45,85/80:100",
            "0:101,55/50:100",
            "1:30,55/50:100",
            "0:30,55/50:45,85/80:99",
            "0:30,55/50:100,60/55:100,65/60:100,70/65:100,75/70:100,80/75:100,85/80:100,90/85:100,95/90:100,96/91:100,97/92:100,98/93:100,99/94:100,99/95:100,99/96:100,99/97:100",
            "0:30 ,55/50:100",
        ] {
            assert!(parse_curve(text).is_err(), "{text}");
        }
    }

    #[test]
    fn hysteresis_boundaries_warming() {
        let curve = parse_curve(VALID).unwrap();
        let mut state = FanState::new();
        for (temp, duty) in [
            (0, 30),
            (54, 30),
            (55, 45),
            (74, 45),
            (75, 80),
            (84, 80),
            (85, 100),
            (200, 100),
        ] {
            assert_eq!(state.update(&curve, temp), duty, "{temp}");
        }
    }

    #[test]
    fn hysteresis_boundaries_cooling() {
        let curve = parse_curve(VALID).unwrap();
        let mut state = FanState::new();
        for (temp, duty) in [
            (100, 100),
            (81, 100),
            (80, 80),
            (71, 80),
            (70, 45),
            (51, 45),
            (50, 30),
            (0, 30),
        ] {
            assert_eq!(state.update(&curve, temp), duty, "{temp}");
        }
    }

    #[test]
    fn cpu_and_gpu_hysteresis_are_independent() {
        let cpu = parse_curve(VALID).unwrap();
        let gpu = parse_curve("0:20,60/45:50,80/70:100").unwrap();
        let (mut cs, mut gs) = (FanState::new(), FanState::new());
        assert_eq!((cs.update(&cpu, 55), gs.update(&gpu, 55)), (45, 20));
        assert_eq!((cs.update(&cpu, 51), gs.update(&gpu, 60)), (45, 50));
        assert_eq!((cs.update(&cpu, 50), gs.update(&gpu, 60)), (30, 50));
        assert_eq!((cs.update(&cpu, 30), gs.update(&gpu, 45)), (30, 20));
    }
    #[test]
    fn live_requires_minimum_and_full_speed_before_cutoff() {
        assert!(live_curve("0:50,86/80:100", 87).is_ok());
        for text in ["0:49,86/80:100", "0:50,87/80:100", "0:0,60/50:100"] {
            assert!(live_curve(text, 87).is_err());
        }
        assert!(live_curve("0:50,70/65:100", 70).is_err());
        assert!(parse_curve("0:0,70/65:100").is_ok());
    }

    #[test]
    fn only_one_start_and_release_on_every_running_error() {
        for error_at in 0..=5 {
            let mut writes = Vec::new();
            let result = session(
                |step| {
                    if step == error_at {
                        Err(io::Error::other("sensor"))
                    } else {
                        Ok(0x6496 + step)
                    }
                },
                |pair| {
                    writes.push(pair);
                    if (error_at == 2 && pair == 0x6497)
                        || (error_at == 3 && pair == 0x16496)
                        || (error_at == 4 && pair == 0)
                    {
                        return Err(io::Error::other("write"));
                    }
                    Ok(())
                },
                3,
                Duration::ZERO,
            );
            assert_eq!(result.is_ok(), error_at == 5);
            match error_at {
                0 => assert!(writes.is_empty()),
                1 => assert_eq!(writes, [0x16496, 0]),
                2 => assert_eq!(writes, [0x16496, 0x6497, 0]),
                3 => assert_eq!(writes, [0x16496]),
                _ => assert_eq!(writes, [0x16496, 0x6497, 0x6498, 0]),
            }
        }
    }
}
