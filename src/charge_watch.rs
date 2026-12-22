use std::{
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const INTERVAL_SECS: u64 = 15;
const MAX_SECONDS: u32 = 86400;
const PLATEAU_SECS: u64 = 120;
const MAX_GAP_SECS: u64 = 35;
const SUPPLY_ROOT: &str = "/sys/class/power_supply";

#[derive(Clone, Debug)]
struct Reading {
    profile: u8,
    ac_online: bool,
    capacity: u32,
    status: String,
    charge_now: Option<u64>,
    charge_full: Option<u64>,
    charge_full_design: Option<u64>,
    current_now: Option<i64>,
}

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Idle,
    Charging {
        last: u64,
        rising: bool,
    },
    Plateau {
        since: u64,
        capacity: u32,
        charge: u64,
        reported: bool,
    },
}

#[derive(Default)]
struct Tracker {
    profile: Option<u8>,
    ac: Option<bool>,
    charge_full: Option<u64>,
    charge_full_design: Option<u64>,
    last_ts: Option<u64>,
    phase: Phase,
}

fn positive_current(r: &Reading) -> bool {
    r.current_now.is_some_and(|v| v > 0)
}

impl Tracker {
    fn update(&mut self, ts: u64, r: &Reading) -> Option<u64> {
        let mut reset = self
            .last_ts
            .is_some_and(|last| ts < last || ts - last > MAX_GAP_SECS);
        self.last_ts = Some(ts);
        if let (Some(p), Some(a)) = (self.profile, self.ac)
            && (p != r.profile || a != r.ac_online)
        {
            reset = true;
        }
        if self.charge_full != r.charge_full || self.charge_full_design != r.charge_full_design {
            reset = true;
        }
        self.profile = Some(r.profile);
        self.ac = Some(r.ac_online);
        self.charge_full = r.charge_full;
        self.charge_full_design = r.charge_full_design;
        if reset || r.capacity > 100 || !r.ac_online {
            self.phase = Phase::Idle;
        }
        if r.capacity > 100 || !r.ac_online {
            return None;
        }
        let phase = self.phase;
        match phase {
            Phase::Idle => {
                if r.status == "Charging"
                    && let Some(now) = r.charge_now
                {
                    self.phase = Phase::Charging {
                        last: now,
                        rising: false,
                    };
                }
                None
            }
            Phase::Charging { last, rising } => {
                if r.status == "Charging" {
                    if let Some(now) = r.charge_now {
                        let rising = if now > last {
                            true
                        } else if now < last {
                            false
                        } else {
                            rising
                        };
                        self.phase = Phase::Charging { last: now, rising };
                    } else {
                        self.phase = Phase::Idle;
                    }
                    None
                } else if matches!(r.status.as_str(), "Not charging" | "Full") {
                    if rising
                        && r.capacity < 100
                        && !positive_current(r)
                        && let Some(now) = r.charge_now
                        && now >= last
                    {
                        self.phase = Phase::Plateau {
                            since: ts,
                            capacity: r.capacity,
                            charge: now,
                            reported: false,
                        };
                    } else {
                        self.phase = Phase::Idle;
                    }
                    None
                } else {
                    self.phase = Phase::Idle;
                    None
                }
            }
            Phase::Plateau {
                since,
                capacity,
                charge,
                reported,
            } => {
                if matches!(r.status.as_str(), "Not charging" | "Full") {
                    let Some(now) = r.charge_now else {
                        self.phase = Phase::Idle;
                        return None;
                    };
                    if r.capacity >= 100
                        || r.capacity != capacity
                        || now != charge
                        || ts < since
                        || positive_current(r)
                    {
                        self.phase = Phase::Idle;
                        return None;
                    }
                    if !reported && ts - since >= PLATEAU_SECS {
                        self.phase = Phase::Plateau {
                            since,
                            capacity,
                            charge,
                            reported: true,
                        };
                        return Some(ts - since);
                    }
                    None
                } else if r.status == "Charging" {
                    self.phase = match r.charge_now {
                        Some(now) => Phase::Charging {
                            last: now,
                            rising: false,
                        },
                        None => Phase::Idle,
                    };
                    None
                } else {
                    self.phase = Phase::Idle;
                    None
                }
            }
        }
    }
}

fn profile_name(profile: u8) -> &'static str {
    match profile {
        0 => "high-capacity",
        1 => "balanced",
        2 => "stationary",
        _ => "unknown",
    }
}

fn permille(full: Option<u64>, design: Option<u64>) -> Option<u64> {
    let (full, design) = (full?, design?);
    if design == 0 {
        return None;
    }
    let scaled = u128::from(full) * 1000 + u128::from(design) / 2;
    u64::try_from(scaled / u128::from(design)).ok()
}

fn show<T: std::fmt::Display>(value: Option<T>) -> String {
    match value {
        Some(value) => value.to_string(),
        None => "-".to_string(),
    }
}

fn format_record(ts: u64, r: &Reading) -> String {
    let ratio = permille(r.charge_full, r.charge_full_design);
    let mut out = String::new();
    let _ = write!(
        out,
        "ts={ts} ac={} profile={} capacity_norm={}% status=\"{}\" charge_now={} charge_full={} charge_full_design={} current_now={} full_design_permille={}",
        u8::from(r.ac_online),
        profile_name(r.profile),
        r.capacity,
        r.status,
        show(r.charge_now),
        show(r.charge_full),
        show(r.charge_full_design),
        show(r.current_now),
        show(ratio),
    );
    out
}

fn format_candidate(ts: u64, plateau: u64, r: &Reading) -> String {
    let ratio = permille(r.charge_full, r.charge_full_design);
    let mut out = String::new();
    let _ = write!(
        out,
        "ts={ts} candidate_stop=1 profile={} capacity_norm={}% status=\"{}\" plateau_secs={plateau} full_design_permille={} 说明=同档位候选观察，非真实停充阈值",
        profile_name(r.profile),
        r.capacity,
        r.status,
        show(ratio),
    );
    out
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn read_required(root: &Path, key: &str) -> io::Result<String> {
    let text = fs::read_to_string(root.join(key))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(io::Error::other(format!("{key} 为空")));
    }
    Ok(trimmed.to_string())
}

fn read_optional<T: std::str::FromStr>(root: &Path, key: &str) -> Option<T> {
    fs::read_to_string(root.join(key))
        .ok()
        .and_then(|text| text.trim().parse().ok())
}

fn supply_dirs(root: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let mut batteries = Vec::new();
    let mut mains = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if !path.is_dir() {
            continue;
        }
        let Ok(kind) = fs::read_to_string(path.join("type")) else {
            continue;
        };
        match kind.trim() {
            "Battery" => batteries.push(path),
            "Mains" => mains.push(path),
            _ => {}
        }
    }
    if batteries.len() != 1 {
        return Err(io::Error::other("需要唯一的 Battery 电源"));
    }
    if mains.len() != 1 {
        return Err(io::Error::other("需要唯一的 Mains 电源"));
    }
    Ok((batteries.remove(0), mains.remove(0)))
}

fn read_reading(dev: &Path) -> io::Result<Reading> {
    let charge = super::number(dev, "charge")?;
    let profile = match charge {
        0..=2 => charge as u8,
        _ => return Err(io::Error::other("EC 充电档位未知")),
    };
    let (battery, mains) = supply_dirs(Path::new(SUPPLY_ROOT))?;
    let ac_online = match read_required(&mains, "online")?.as_str() {
        "0" => false,
        "1" => true,
        _ => return Err(io::Error::other("Mains online 值无效")),
    };
    let capacity = read_required(&battery, "capacity")?
        .parse()
        .map_err(io::Error::other)?;
    let status = read_required(&battery, "status")?;
    if capacity > 100 {
        return Err(io::Error::other("电量超出范围"));
    }
    let reading = Reading {
        profile,
        ac_online,
        capacity,
        status,
        charge_now: read_optional(&battery, "charge_now"),
        charge_full: read_optional(&battery, "charge_full"),
        charge_full_design: read_optional(&battery, "charge_full_design"),
        current_now: read_optional(&battery, "current_now"),
    };
    if super::number(dev, "charge")? != charge
        || read_required(&mains, "online")? != if ac_online { "1" } else { "0" }
    {
        return Err(io::Error::other("充电档或外接电源在采样中发生变化"));
    }
    Ok(reading)
}

#[doc = "只读采样电池状态并输出保守的候选停充观察记录。"]
pub fn report(seconds: u32) -> io::Result<()> {
    let seconds = seconds.min(MAX_SECONDS);
    let dev = super::discover(Path::new("/sys/bus/wmi/devices"))?;
    let mut tracker = Tracker::default();
    let mut elapsed = 0u64;
    loop {
        let reading = read_reading(&dev)?;
        let ts = timestamp();
        let record = format_record(ts, &reading);
        super::line(format_args!("{record}"))?;
        if let Some(plateau) = tracker.update(ts, &reading) {
            let candidate = format_candidate(ts, plateau, &reading);
            super::line(format_args!("{candidate}"))?;
        }
        if seconds == 0 || elapsed.saturating_add(INTERVAL_SECS) > u64::from(seconds) {
            break;
        }
        thread::sleep(Duration::from_secs(INTERVAL_SECS));
        elapsed += INTERVAL_SECS;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(profile: u8, ac: bool, capacity: u32, status: &str, now: Option<u64>) -> Reading {
        Reading {
            profile,
            ac_online: ac,
            capacity,
            status: status.to_string(),
            charge_now: now,
            charge_full: Some(4800),
            charge_full_design: Some(5000),
            current_now: None,
        }
    }

    fn establish_plateau(tracker: &mut Tracker) {
        for (ts, r) in [
            (0, reading(1, true, 70, "Charging", Some(4000))),
            (15, reading(1, true, 71, "Charging", Some(4010))),
            (30, reading(1, true, 71, "Not charging", Some(4010))),
        ] {
            assert_eq!(tracker.update(ts, &r), None);
        }
    }

    fn assert_no_candidate_15s(tracker: &mut Tracker, start: u64, end: u64, r: &Reading) {
        for ts in (start..=end).step_by(15) {
            assert_eq!(tracker.update(ts, r), None, "ts={ts}");
        }
    }

    #[test]
    fn candidate_requires_rise_then_stable_stop() {
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.update(0, &reading(1, true, 70, "Charging", Some(4000))),
            None
        );
        assert_eq!(
            tracker.update(15, &reading(1, true, 71, "Charging", Some(4010))),
            None
        );
        for ts in (30..=135).step_by(15) {
            assert_eq!(
                tracker.update(ts, &reading(1, true, 71, "Not charging", Some(4010))),
                None,
                "ts={ts}"
            );
        }
        assert_eq!(
            tracker.update(150, &reading(1, true, 71, "Not charging", Some(4010))),
            Some(120)
        );
        assert_eq!(
            tracker.update(165, &reading(1, true, 71, "Not charging", Some(4010))),
            None
        );
    }

    #[test]
    fn initial_unknown_or_full_is_not_candidate() {
        for r in [
            reading(1, true, 80, "Not charging", Some(4000)),
            reading(1, true, 100, "Full", Some(4800)),
            reading(1, true, 100, "Not charging", Some(4800)),
        ] {
            let mut tracker = Tracker::default();
            for ts in (0..=300).step_by(15) {
                assert_eq!(tracker.update(ts, &r), None, "ts={ts}");
            }
        }
    }

    #[test]
    fn flat_charging_and_full_capacity_are_rejected() {
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.update(0, &reading(1, true, 80, "Charging", Some(4000))),
            None
        );
        assert_eq!(
            tracker.update(15, &reading(1, true, 80, "Charging", Some(4000))),
            None
        );
        assert_no_candidate_15s(
            &mut tracker,
            30,
            200,
            &reading(1, true, 80, "Not charging", Some(4000)),
        );

        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.update(0, &reading(1, true, 95, "Charging", Some(4500))),
            None
        );
        assert_eq!(
            tracker.update(15, &reading(1, true, 99, "Charging", Some(4700))),
            None
        );
        assert_no_candidate_15s(
            &mut tracker,
            30,
            200,
            &reading(1, true, 100, "Full", Some(4800)),
        );
    }

    #[test]
    fn profile_ac_and_plateau_changes_reset() {
        let stable = reading(1, true, 71, "Not charging", Some(4010));

        let mut tracker = Tracker::default();
        establish_plateau(&mut tracker);
        assert_eq!(
            tracker.update(45, &reading(2, true, 71, "Not charging", Some(4010))),
            None
        );
        assert_eq!(tracker.update(60, &stable), None);
        assert_no_candidate_15s(&mut tracker, 75, 180, &stable);

        let mut tracker = Tracker::default();
        establish_plateau(&mut tracker);
        for ts in (45..=135).step_by(15) {
            assert_eq!(tracker.update(ts, &stable), None, "ts={ts}");
        }
        assert_eq!(
            tracker.update(150, &reading(2, true, 71, "Not charging", Some(4010))),
            None
        );

        let mut tracker = Tracker::default();
        establish_plateau(&mut tracker);
        assert_eq!(
            tracker.update(45, &reading(1, false, 71, "Not charging", Some(4010))),
            None
        );
        assert_eq!(tracker.update(60, &stable), None);
        assert_no_candidate_15s(&mut tracker, 75, 180, &stable);

        let mut tracker = Tracker::default();
        establish_plateau(&mut tracker);
        let capacity_changed = reading(1, true, 72, "Not charging", Some(4010));
        assert_eq!(tracker.update(45, &capacity_changed), None);
        assert_no_candidate_15s(&mut tracker, 60, 180, &capacity_changed);

        let mut tracker = Tracker::default();
        establish_plateau(&mut tracker);
        let charge_changed = reading(1, true, 71, "Not charging", Some(4009));
        assert_eq!(tracker.update(45, &charge_changed), None);
        assert_no_candidate_15s(&mut tracker, 60, 180, &charge_changed);
    }

    #[test]
    fn full_or_design_change_resets() {
        for change_full in [true, false] {
            let mut tracker = Tracker::default();
            establish_plateau(&mut tracker);
            let mut changed = reading(1, true, 71, "Not charging", Some(4010));
            if change_full {
                changed.charge_full = Some(4900);
            } else {
                changed.charge_full_design = Some(5100);
            }
            assert_eq!(tracker.update(45, &changed), None);
            assert_no_candidate_15s(&mut tracker, 60, 180, &changed);
        }
    }

    #[test]
    fn capacity_over_100_is_rejected() {
        let mut tracker = Tracker::default();
        for (ts, r) in [
            (0, reading(1, true, 101, "Charging", Some(4000))),
            (15, reading(1, true, 101, "Charging", Some(4010))),
            (30, reading(1, true, 101, "Not charging", Some(4010))),
        ] {
            assert_eq!(tracker.update(ts, &r), None);
        }
        assert_no_candidate_15s(
            &mut tracker,
            45,
            180,
            &reading(1, true, 101, "Not charging", Some(4010)),
        );

        let mut tracker = Tracker::default();
        establish_plateau(&mut tracker);
        assert_eq!(
            tracker.update(45, &reading(1, true, 101, "Not charging", Some(4010))),
            None
        );
        assert_no_candidate_15s(
            &mut tracker,
            60,
            180,
            &reading(1, true, 71, "Not charging", Some(4010)),
        );
    }

    #[test]
    fn positive_current_blocks_candidate_but_missing_is_allowed() {
        let mut positive = reading(1, true, 71, "Not charging", Some(4010));
        positive.current_now = Some(1);
        let missing = reading(1, true, 71, "Not charging", Some(4010));

        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.update(0, &reading(1, true, 70, "Charging", Some(4000))),
            None
        );
        assert_eq!(
            tracker.update(15, &reading(1, true, 71, "Charging", Some(4010))),
            None
        );
        assert_eq!(tracker.update(30, &positive), None);
        assert_no_candidate_15s(&mut tracker, 45, 180, &missing);

        let mut tracker = Tracker::default();
        establish_plateau(&mut tracker);
        assert_eq!(tracker.update(45, &positive), None);
        assert_no_candidate_15s(&mut tracker, 60, 180, &missing);
    }

    #[test]
    fn charge_drop_at_transition_is_rejected() {
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.update(0, &reading(1, true, 70, "Charging", Some(4000))),
            None
        );
        assert_eq!(
            tracker.update(15, &reading(1, true, 71, "Charging", Some(4010))),
            None
        );
        let dropped = reading(1, true, 71, "Not charging", Some(4005));
        assert_eq!(tracker.update(30, &dropped), None);
        assert_no_candidate_15s(&mut tracker, 45, 180, &dropped);
    }

    #[test]
    fn wall_clock_backwards_and_time_gap_reset() {
        let stable = reading(1, true, 71, "Not charging", Some(4010));

        let mut tracker = Tracker::default();
        establish_plateau(&mut tracker);
        assert_eq!(tracker.update(45, &stable), None);
        assert_eq!(tracker.update(40, &stable), None);
        for ts in (55..=205).step_by(15) {
            assert_eq!(tracker.update(ts, &stable), None, "ts={ts}");
        }

        let mut tracker = Tracker::default();
        establish_plateau(&mut tracker);
        assert_eq!(tracker.update(45, &stable), None);
        assert_eq!(tracker.update(81, &stable), None);
        for ts in (96..=231).step_by(15) {
            assert_eq!(tracker.update(ts, &stable), None, "ts={ts}");
        }
    }

    #[test]
    fn discharge_and_missing_charge_reset() {
        for then in [
            (60, reading(1, true, 71, "Discharging", Some(4010))),
            (60, reading(1, true, 71, "Not charging", None)),
        ] {
            let mut tracker = Tracker::default();
            establish_plateau(&mut tracker);
            assert_eq!(tracker.update(then.0, &then.1), None);
            assert_no_candidate_15s(
                &mut tracker,
                75,
                200,
                &reading(1, true, 71, "Not charging", Some(4010)),
            );
        }
    }

    #[test]
    fn ratios_and_record_fields_are_separate() {
        let r = reading(0, true, 80, "Not charging", Some(4000));
        assert_eq!(permille(r.charge_full, r.charge_full_design), Some(960));
        assert_eq!(permille(Some(1), Some(0)), None);
        assert_eq!(permille(None, Some(5000)), None);
        let record = format_record(7, &r);
        assert!(record.contains("ts=7"));
        assert!(record.contains("profile=high-capacity"));
        assert!(record.contains("capacity_norm=80%"));
        assert!(record.contains("full_design_permille=960"));
        let candidate = format_candidate(9, 120, &r);
        assert!(candidate.contains("plateau_secs=120"));
        assert!(candidate.contains("非真实停充阈值"));
    }
}
