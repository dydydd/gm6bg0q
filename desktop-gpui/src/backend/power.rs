//! CPU package power sampling.
//!
//! The kernel exposes RAPL energy counters at the powercap path
//! `/sys/class/powercap/intel-rapl:0/energy_uj` (the `intel-rapl` name is kept
//! by the kernel even on this AMD CPU). On this machine the file is root-only.
//! Startup and normal refresh are unprivileged. Only an explicit user action
//! starts a fixed, read-only pkexec helper. It streams averages, never raw counters.

use super::process::{INSTALLED_CLI, PKEXEC};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Instant,
};

pub const ENERGY_PATH: &str = "/sys/class/powercap/intel-rapl:0/energy_uj";
pub const MAX_RANGE_PATH: &str = "/sys/class/powercap/intel-rapl:0/max_energy_range_uj";

/// One sampled package-power reading, including the honest reason when the
/// kernel will not let an unprivileged process read the counter.
#[derive(Clone, Debug, PartialEq)]
pub struct PowerReading {
    pub watts: Option<f64>,
    pub detail: String,
}

impl PowerReading {
    fn unavailable(detail: impl Into<String>) -> Self {
        Self {
            watts: None,
            detail: detail.into(),
        }
    }

    pub fn display_watts(&self) -> String {
        match self.watts {
            Some(watts) => format!("{watts:.1} W"),
            None => "不可用".to_owned(),
        }
    }
}

type Reading = Result<(Instant, f64), String>;

fn parse_package(line: &str) -> Result<f64, String> {
    line.strip_prefix("package_w ")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.)
        .ok_or_else(|| "CPU 功耗采样输出格式异常".to_owned())
}

fn monitor(tx: &mpsc::Sender<Reading>) -> Result<(), String> {
    let help = Command::new(INSTALLED_CLI)
        .arg("--help")
        .output()
        .map_err(|e| e.to_string())?;
    if !help.status.success()
        || !String::from_utf8_lossy(&help.stdout)
            .lines()
            .any(|s| s.starts_with("gm6bg0q cpu-power "))
    {
        return Err("授权采样需要安装 gm6bg0q 0.3.1-7 或更新版本".into());
    }
    let mut child = Command::new(PKEXEC)
        .args([INSTALLED_CLI, "cpu-power"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stream = child.stdout.take().expect("piped stdout");
    let result = (|| {
        for line in BufReader::new(stream).lines() {
            let watts = parse_package(&line.map_err(|e| e.to_string())?)?;
            if tx.send(Ok((Instant::now(), watts))).is_err() {
                break;
            }
        }
        Ok::<_, String>(())
    })();
    let status = child.wait().map_err(|e| e.to_string())?;
    result?;
    if !status.success() {
        return Err(format!("CPU 采样授权取消或命令失败（{status}）"));
    }
    Ok(())
}

#[derive(Debug)]
pub struct PowerSampler {
    energy_path: PathBuf,
    max_range_path: PathBuf,
    last: Option<(u64, Instant)>,
    stream: Option<Receiver<Reading>>,
    monitor_error: Option<String>,
}

impl Default for PowerSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl PowerSampler {
    pub fn new() -> Self {
        Self::with_paths(Path::new(ENERGY_PATH), Path::new(MAX_RANGE_PATH))
    }

    pub fn with_paths(energy_path: &Path, max_range_path: &Path) -> Self {
        Self {
            energy_path: energy_path.to_path_buf(),
            max_range_path: max_range_path.to_path_buf(),
            last: None,
            stream: None,
            monitor_error: None,
        }
    }

    pub fn monitoring(&self) -> bool {
        self.stream.is_some()
    }

    pub fn toggle_monitor(&mut self) {
        self.last = None;
        self.monitor_error = None;
        if self.stream.take().is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.stream = Some(rx);
        std::thread::spawn(move || {
            let end = monitor(&tx)
                .err()
                .unwrap_or_else(|| "授权采样已结束".to_owned());
            let _ = tx.send(Err(end));
        });
    }

    /// Read the kernel counter and turn it into watts using the previous
    /// sample. The first sample after startup is explicitly pending.
    pub fn sample(&mut self) -> PowerReading {
        if let Some(rx) = &self.stream {
            match rx.try_iter().last() {
                Some(Ok((at, w))) if at.elapsed() <= Duration::from_secs(6) => {
                    return PowerReading {
                        watts: Some(w),
                        detail: "授权只读 · 最近两秒 RAPL 平均功耗".into(),
                    };
                }
                Some(Err(error)) => {
                    self.stream = None;
                    self.monitor_error = Some(error);
                }
                _ => return PowerReading::unavailable("等待授权或下一次有效采样"),
            }
        }
        if let Some(error) = &self.monitor_error {
            return PowerReading::unavailable(error.clone());
        }
        let energy = read_counter(&self.energy_path);
        let max_range = read_counter(&self.max_range_path).ok();
        self.sample_from(Instant::now(), energy, max_range)
    }

    /// Deterministic sampling core used by tests and by `--check`.
    pub fn sample_from(
        &mut self,
        now: Instant,
        energy: Result<u64, String>,
        max_range: Option<u64>,
    ) -> PowerReading {
        let energy = match energy {
            Ok(energy) => energy,
            Err(error) => {
                self.last = None;
                return PowerReading::unavailable(error);
            }
        };

        let previous = self.last.replace((energy, now));
        let Some((previous_energy, previous_at)) = previous else {
            return PowerReading::unavailable("首次采样，等待下一次刷新");
        };

        let elapsed = now.saturating_duration_since(previous_at);
        if elapsed.is_zero() {
            self.last = Some((previous_energy, previous_at));
            return PowerReading::unavailable("采样间隔过短");
        }

        let delta_uj = if energy >= previous_energy {
            energy - previous_energy
        } else {
            // The counter wrapped at max_energy_range_uj.
            match max_range {
                Some(max) if max > previous_energy => max - previous_energy + energy,
                _ => {
                    self.last = None;
                    return PowerReading::unavailable("能耗计数器回绕，等待重新采样");
                }
            }
        };

        let watts = (delta_uj as f64 / 1_000_000.0) / elapsed.as_secs_f64();
        if !watts.is_finite() || watts < 0.0 {
            return PowerReading::unavailable("能耗差值无效");
        }

        PowerReading {
            watts: Some(watts),
            detail: "RAPL 能耗差分".to_owned(),
        }
    }
}

fn read_counter(path: &Path) -> Result<u64, String> {
    let text = fs::read_to_string(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => format!("不可用：内核未提供 {}", path.display()),
        io::ErrorKind::PermissionDenied => {
            format!(
                "需要 root 读取 {}；可在性能页单独授权只读监测",
                path.display()
            )
        }
        _ => format!("读取 {} 失败：{error}", path.display()),
    })?;
    text.trim()
        .parse::<u64>()
        .map_err(|_| format!("{} 不是有效的能耗计数", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn explicit_stream_rejects_bad_and_stale_values_and_reports_exit() {
        for text in [
            "NaN",
            "package_w NaN",
            "package_w inf",
            "package_w -2",
            "package_w 20 W",
        ] {
            assert!(parse_package(text).is_err());
        }
        assert_eq!(parse_package("package_w 23.41").unwrap(), 23.41);
        let mut sampler = PowerSampler::new();
        assert!(!sampler.monitoring());
        let (tx, rx) = mpsc::channel();
        sampler.stream = Some(rx);
        tx.send(Ok((Instant::now() - Duration::from_secs(9), 23.0)))
            .unwrap();
        assert_eq!(sampler.sample().watts, None);
        tx.send(Ok((Instant::now(), 25.0))).unwrap();
        assert_eq!(sampler.sample().watts, Some(25.0));
        assert_eq!(sampler.sample().watts, None);
        tx.send(Err("cancelled".into())).unwrap();
        assert_eq!(sampler.sample().detail, "cancelled");
        assert!(!sampler.monitoring());
    }

    #[test]
    fn first_sample_is_pending_not_fabricated() {
        let mut sampler = PowerSampler::new();
        let now = Instant::now();
        let reading = sampler.sample_from(now, Ok(1_000_000), Some(10_000_000));
        assert_eq!(reading.watts, None);
        assert!(reading.detail.contains("首次"));
        assert_eq!(reading.display_watts(), "不可用");
    }

    #[test]
    fn two_samples_produce_watts_from_the_delta() {
        let mut sampler = PowerSampler::new();
        let start = Instant::now();
        sampler.sample_from(start, Ok(1_000_000), None);
        // 3 000 000 µJ over one second = 3 W.
        let reading = sampler.sample_from(start + Duration::from_secs(1), Ok(4_000_000), None);
        assert_eq!(reading.watts, Some(3.0));
        assert_eq!(reading.display_watts(), "3.0 W");
    }

    #[test]
    fn counter_wrap_is_handled_with_the_range_file() {
        let mut sampler = PowerSampler::new();
        let start = Instant::now();
        sampler.sample_from(start, Ok(9_500_000), None);
        let reading = sampler.sample_from(
            start + Duration::from_millis(500),
            Ok(500_000),
            Some(10_000_000),
        );
        // 1 000 000 µJ over 0.5 s = 2 W.
        assert_eq!(reading.watts, Some(2.0));
    }

    #[test]
    fn counter_wrap_without_range_is_reported_and_resets() {
        let mut sampler = PowerSampler::new();
        let start = Instant::now();
        sampler.sample_from(start, Ok(9_500_000), None);
        let reading = sampler.sample_from(start + Duration::from_secs(1), Ok(500_000), None);
        assert_eq!(reading.watts, None);
        assert!(reading.detail.contains("回绕"));
        let retry = sampler.sample_from(start + Duration::from_secs(2), Ok(600_000), None);
        assert_eq!(retry.watts, None, "a reset sample must be pending");
    }

    #[test]
    fn permission_error_is_reported_honestly() {
        let mut sampler = PowerSampler::new();
        let reading = sampler.sample_from(
            Instant::now(),
            Err(format!(
                "需要 root 读取 {ENERGY_PATH}；可在性能页单独授权只读监测"
            )),
            None,
        );
        assert_eq!(reading.watts, None);
        assert!(reading.detail.contains("root"));
        assert!(reading.detail.contains("单独授权"));
    }

    #[test]
    fn invalid_counter_text_is_rejected() {
        let path = std::env::temp_dir().join("gm6bg0q-invalid-energy-test");
        fs::write(&path, b"not-a-number\n").unwrap();
        let error = read_counter(&path).unwrap_err();
        assert!(error.contains("不是有效"));
        fs::remove_file(&path).ok();
    }
}
