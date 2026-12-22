use super::persist;
use std::{
    fs, io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

const MODE_MASK: u32 = 0xb0;
const PRESS_TIMEOUT: Duration = Duration::from_secs(30);
const APPLY_TIMEOUT: Duration = Duration::from_secs(2);
const APPLY_TIMEOUT_MS: u64 = APPLY_TIMEOUT.as_millis() as u64;
const POLL: Duration = Duration::from_millis(50);
const STABLE_FOR: Duration = Duration::from_millis(500);
const PRESSES: u32 = 3;
const MODES: [&str; 3] = ["office", "balance", "turbo"];

#[derive(Clone)]
struct Snapshot {
    mode_key: u32,
    profile: u32,
    mode_byte: u32,
    boost: u32,
    pl1: u32,
    pl2: u32,
    pl4: u32,
    ap_status: u32,
    efi: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    Idle,
    Next,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Apply {
    Pending,
    Applied,
}

fn mode_bits(profile: u32) -> Option<u32> {
    match profile {
        0 => Some(0xa0),
        1 => Some(0x00),
        2 => Some(0x10),
        _ => None,
    }
}

fn validate(snapshot: &Snapshot) -> io::Result<()> {
    if !matches!(snapshot.ap_status, 1 | 5 | 129) {
        return Err(io::Error::other("ap_status 不支持"));
    }
    let Some(expected) = mode_bits(snapshot.profile) else {
        return Err(io::Error::other("EC 档位未知"));
    };
    if snapshot.mode_byte > u32::from(u8::MAX) {
        return Err(io::Error::other("mode_byte 超出范围"));
    }
    if (snapshot.mode_byte & MODE_MASK) != expected {
        return Err(io::Error::other("档位与模式字节不符"));
    }
    if snapshot.boost > 1 {
        return Err(io::Error::other("boost 无效"));
    }
    if ((snapshot.mode_byte >> 6) & 1) != snapshot.boost {
        return Err(io::Error::other("强冷位与模式字节不符"));
    }
    Ok(())
}

fn check_static(base: &Snapshot, current: &Snapshot) -> io::Result<()> {
    if (current.mode_byte & !MODE_MASK) != (base.mode_byte & !MODE_MASK) {
        return Err(io::Error::other("非模式位变化"));
    }
    if current.boost != base.boost {
        return Err(io::Error::other("强冷位变化"));
    }
    if (current.pl1, current.pl2, current.pl4) != (base.pl1, base.pl2, base.pl4) {
        return Err(io::Error::other("PL 变化"));
    }
    if current.efi != base.efi {
        return Err(io::Error::other("UEFI 内容变化"));
    }
    Ok(())
}

fn press_outcome(previous: u32, current: u32) -> Press {
    match current.wrapping_sub(previous) {
        0 => Press::Idle,
        1 => Press::Next,
        _ => Press::Skipped,
    }
}

fn apply_observation(
    base: &Snapshot,
    previous_profile: u32,
    expected_profile: u32,
    expected_key: u32,
    current: &Snapshot,
    elapsed_ms: u64,
) -> io::Result<Apply> {
    if elapsed_ms > APPLY_TIMEOUT_MS {
        return Err(io::Error::other("异步切档超时"));
    }
    validate(current)?;
    check_static(base, current)?;
    if current.mode_key != expected_key {
        return Err(io::Error::other("按键计数异常"));
    }
    if current.profile == expected_profile {
        Ok(Apply::Applied)
    } else if current.profile == previous_profile {
        Ok(Apply::Pending)
    } else {
        Err(io::Error::other("EC 档位跳变"))
    }
}

fn snapshot(dev: &Path) -> io::Result<Snapshot> {
    let mut snapshot = Snapshot {
        mode_key: super::number(dev, "mode_key")?,
        profile: super::number(dev, "profile")?,
        mode_byte: super::number(dev, "mode_byte")?,
        boost: super::number(dev, "boost")?,
        pl1: super::number(dev, "pl1")?,
        pl2: super::number(dev, "pl2")?,
        pl4: super::number(dev, "pl4")?,
        ap_status: super::number(dev, "ap_status")?,
        efi: fs::read(persist::EFI)?,
    };
    let last_profile = super::number(dev, "profile")?;
    if last_profile != snapshot.profile {
        snapshot.profile = last_profile;
        snapshot.mode_byte = super::number(dev, "mode_byte")?;
    }
    if super::number(dev, "mode_key")? != snapshot.mode_key {
        return Err(io::Error::other("采样时收到额外按键"));
    }
    validate(&snapshot)?;
    Ok(snapshot)
}

fn wait_press(dev: &Path, previous: u32) -> io::Result<u32> {
    let start = Instant::now();
    loop {
        let current = super::number(dev, "mode_key")?;
        match press_outcome(previous, current) {
            Press::Next => return Ok(current),
            Press::Skipped => {
                return Err(io::Error::other(format!(
                    "按键计数跳过 {previous}->{current}"
                )));
            }
            Press::Idle => {}
        }
        let elapsed = start.elapsed();
        if elapsed >= PRESS_TIMEOUT {
            return Err(io::Error::other("等待按键超时"));
        }
        thread::sleep(POLL.min(PRESS_TIMEOUT - elapsed));
    }
}

fn wait_apply(
    dev: &Path,
    base: &Snapshot,
    previous_profile: u32,
    expected_profile: u32,
    expected_key: u32,
) -> io::Result<Snapshot> {
    let start = Instant::now();
    let mut stable_since = None;
    loop {
        let current = snapshot(dev)?;
        let now = Instant::now();
        let elapsed = now.duration_since(start);
        let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        match apply_observation(
            base,
            previous_profile,
            expected_profile,
            expected_key,
            &current,
            elapsed_ms,
        )? {
            Apply::Pending => {
                if stable_since.is_some() {
                    return Err(io::Error::other("切档后回退"));
                }
            }
            Apply::Applied => match stable_since {
                Some(since) if now.duration_since(since) >= STABLE_FOR => return Ok(current),
                Some(_) => {}
                None => stable_since = Some(now),
            },
        }
        if elapsed >= APPLY_TIMEOUT {
            return Err(io::Error::other("等待切档超时"));
        }
        thread::sleep(POLL.min(APPLY_TIMEOUT - elapsed));
    }
}

pub fn watch() -> io::Result<()> {
    let dev = super::discover(Path::new("/sys/bus/wmi/devices"))?;
    super::health::check()?;
    let base = snapshot(&dev)?;
    gm6bg0q::firmware::saved(&base.efi).map_err(io::Error::other)?;
    let mut current = base.clone();
    let mut key = base.mode_key;
    for step in 1..=PRESSES {
        let expected_profile = (current.profile + 1) % 3;
        super::line(format_args!(
            "请单独按一次模式键（{step}/{PRESSES}）：{} -> {}",
            MODES[current.profile as usize], MODES[expected_profile as usize]
        ))?;
        key = wait_press(&dev, key)?;
        current = wait_apply(&dev, &base, current.profile, expected_profile, key)?;
    }
    if current.profile != base.profile {
        return Err(io::Error::other("未回到初始档位"));
    }
    super::line(format_args!("模式键验证通过（{PRESSES} 次）"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(profile: u32) -> Snapshot {
        Snapshot {
            mode_key: 7,
            profile,
            mode_byte: mode_bits(profile).unwrap() | 0x45,
            boost: 1,
            pl1: 35,
            pl2: 45,
            pl4: 215,
            ap_status: 5,
            efi: vec![7, 0, 0, 0, 0x10, 0xaa, 0x33],
        }
    }

    #[test]
    fn counter_wraparound() {
        assert_eq!(press_outcome(u32::MAX, 0), Press::Next);
        assert_eq!(press_outcome(0, 1), Press::Next);
        assert_eq!(press_outcome(u32::MAX, 1), Press::Skipped);
        assert_eq!(press_outcome(5, 5), Press::Idle);
        assert_eq!(press_outcome(5, 4), Press::Skipped);
    }

    #[test]
    fn rejects_pl_and_uefi_mutation() {
        let base = sample(0);
        let mut next = sample(1);
        next.mode_key = 8;
        assert_eq!(
            apply_observation(&base, 0, 1, 8, &next, 0).unwrap(),
            Apply::Applied
        );
        for field in ["pl1", "pl2", "pl4"] {
            let mut changed = next.clone();
            match field {
                "pl1" => changed.pl1 += 1,
                "pl2" => changed.pl2 += 1,
                _ => changed.pl4 += 1,
            }
            assert!(apply_observation(&base, 0, 1, 8, &changed, 0).is_err());
        }
        let mut changed = next.clone();
        changed.efi[5] ^= 1;
        let error = apply_observation(&base, 0, 1, 8, &changed, 0).unwrap_err();
        assert!(error.to_string().contains("UEFI"));
    }

    #[test]
    fn rejects_boost_changes_and_mismatch() {
        let base = sample(0);
        let mut next = sample(1);
        next.mode_key = 8;
        let mut changed = next.clone();
        changed.mode_byte &= !0x40;
        changed.boost = 0;
        let error = apply_observation(&base, 0, 1, 8, &changed, 0).unwrap_err();
        assert!(error.to_string().contains("非模式位"));
        let mut changed = next.clone();
        changed.mode_byte &= !0x40;
        let error = apply_observation(&base, 0, 1, 8, &changed, 0).unwrap_err();
        assert!(error.to_string().contains("强冷位"));
        let mut changed = next;
        changed.boost = 2;
        assert!(validate(&changed).is_err());
    }

    #[test]
    fn rejects_invalid_snapshot() {
        assert!(validate(&sample(0)).is_ok());
        let mut bad = sample(0);
        bad.ap_status = 4;
        assert!(validate(&bad).is_err());
        for valid in [1, 5, 129] {
            let mut ok = sample(0);
            ok.ap_status = valid;
            assert!(validate(&ok).is_ok());
        }
        let mut bad = sample(0);
        bad.profile = 3;
        assert!(validate(&bad).is_err());
        let mut bad = sample(0);
        bad.mode_byte ^= 0x10;
        assert!(validate(&bad).is_err());
        let mut bad = sample(0);
        bad.mode_byte = 0x1a0;
        assert!(validate(&bad).is_err());
        let mut bad = sample(0);
        bad.boost = 2;
        assert!(validate(&bad).is_err());
    }

    #[test]
    fn rejects_missed_press_and_skipped_profile() {
        assert_eq!(press_outcome(7, 9), Press::Skipped);
        let base = sample(0);
        let mut next = sample(2);
        next.mode_key = 8;
        let error = apply_observation(&base, 0, 1, 8, &next, 0).unwrap_err();
        assert!(error.to_string().contains("跳变"));
        let mut next = sample(1);
        next.mode_key = 9;
        let error = apply_observation(&base, 0, 1, 8, &next, 0).unwrap_err();
        assert!(error.to_string().contains("按键计数"));
    }

    #[test]
    fn pending_then_late_switching() {
        let base = sample(0);
        let mut next = sample(1);
        next.mode_key = 8;
        assert_eq!(
            apply_observation(
                &base,
                0,
                1,
                8,
                &Snapshot {
                    mode_key: 8,
                    ..sample(0)
                },
                0
            )
            .unwrap(),
            Apply::Pending
        );
        assert_eq!(
            apply_observation(&base, 0, 1, 8, &next, APPLY_TIMEOUT_MS).unwrap(),
            Apply::Applied
        );
        let late = apply_observation(&base, 0, 1, 8, &next, APPLY_TIMEOUT_MS + 1).unwrap_err();
        assert!(late.to_string().contains("超时"));
    }
}
