//! Low-rate package averages for an explicitly authorized console session.
//! No user paths, raw counter output, permission changes or background service.
use std::{
    fs,
    io::{self, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};

const PACKAGE: &str = "/sys/class/powercap/intel-rapl:0";

fn watts(before: u64, after: u64, range: u64, elapsed: Duration) -> io::Result<f64> {
    if range == 0 || before > range || after > range || elapsed.is_zero() {
        return Err(io::Error::other("无效的 RAPL 计数或时间间隔"));
    }
    let delta = if after < before {
        range - before + after
    } else {
        after - before
    };
    Ok(delta as f64 / 1_000_000. / elapsed.as_secs_f64())
}

fn counter(path: &Path) -> io::Result<u64> {
    fs::read_to_string(path)?
        .trim()
        .parse()
        .map_err(io::Error::other)
}

fn stream(root: &Path, out: &mut impl Write, interval: Duration, count: usize) -> io::Result<()> {
    if fs::read_to_string(root.join("name"))?.trim() != "package-0" {
        return Err(io::Error::other("RAPL 域不是 CPU package-0"));
    }
    let path = root.join("energy_uj");
    let range = counter(&root.join("max_energy_range_uj"))?;
    let mut before = counter(&path)?;
    let mut start = Instant::now();
    for _ in 0..count {
        thread::sleep(interval);
        let after = counter(&path)?;
        let now = Instant::now();
        let elapsed = now.duration_since(start);
        if elapsed > interval * 2 {
            return Err(io::Error::other("采样中断，请重新开始监测"));
        }
        let power = watts(before, after, range, elapsed)?;
        // Propagate a closed pipe instead of running after the GUI exits.
        writeln!(out, "package_w {power:.3}")?;
        out.flush()?;
        before = after;
        start = now;
    }
    Ok(())
}

pub fn report() -> io::Result<()> {
    match stream(
        Path::new(PACKAGE),
        &mut io::stdout().lock(),
        Duration::from_secs(2),
        1800,
    ) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn average_wrap_and_bad_counters() {
        let elapsed = Duration::from_secs(2);
        assert_eq!(watts(2, 70_000_002, 100_000_000, elapsed).unwrap(), 35.);
        assert_eq!(
            watts(99_000_000, 1_000_000, 100_000_000, elapsed).unwrap(),
            1.
        );
        for (a, b, r) in [(0, 0, 0), (2, 0, 1), (0, 2, 1)] {
            assert!(watts(a, b, r, elapsed).is_err());
        }
        assert!(watts(0, 1, 2, Duration::ZERO).is_err());
    }

    #[test]
    fn no_output_for_the_wrong_domain_or_a_missing_counter() {
        let dir = std::env::temp_dir().join(format!("gm6-rapl-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut out = Vec::new();
        let interval = Duration::from_millis(30);
        fs::write(dir.join("name"), "core").unwrap();
        fs::write(dir.join("max_energy_range_uj"), "99").unwrap();
        fs::write(dir.join("energy_uj"), "5").unwrap();
        assert!(stream(&dir, &mut out, interval, 1).is_err());
        fs::write(dir.join("name"), "package-0").unwrap();
        stream(&dir, &mut out, interval, 1).unwrap();
        assert_eq!(out, b"package_w 0.000\n");
        fs::remove_file(dir.join("energy_uj")).unwrap();
        assert!(stream(&dir, &mut out, interval, 1).is_err());
        assert_eq!(out, b"package_w 0.000\n");
        fs::remove_dir_all(dir).unwrap();
    }
}
