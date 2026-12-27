//! Standalone fan-curve model for a custom CPU/GPU fan editor.
//!
//! Each channel has four rows.  A row is `[rise, fall, duty]`:
//! * `rise`  – rising threshold, 1..=100 °C (row 0 is fixed at 0)
//! * `fall`  – falling threshold, 0..=99 °C (row 0 is fixed at 0)
//! * `duty`  – fan duty, 0..=100 % (row 3 is fixed at 100)
//!
//! The model is deliberately free of hardware access and dependencies. It is
//! a *custom preview*, not an OEM fan table: nothing here writes to the EC.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

const CHANNELS: usize = 2;
const ROWS: usize = 4;

/// One point on a CPU or GPU heating curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurveHandle {
    pub row: usize,
    pub channel: usize,
}

/// Two independent four-level fan curves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Curves {
    curves: [[[u8; 3]; ROWS]; CHANNELS],
    /// Current hysteresis level per channel, 0..=3.
    level: [usize; CHANNELS],
}

impl Default for Curves {
    fn default() -> Self {
        Self {
            curves: [
                // CPU
                [[0, 0, 30], [55, 50, 45], [75, 70, 80], [85, 80, 100]],
                // GPU
                [[0, 0, 30], [50, 45, 50], [70, 65, 80], [80, 75, 100]],
            ],
            level: [0, 0],
        }
    }
}

/// Validated, immutable copy of the two channels shown at confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trial(Curves);

impl Trial {
    pub fn arguments(self) -> Vec<String> {
        vec![
            "curve-run".into(),
            self.0.encode(0),
            self.0.encode(1),
            "9".into(),
        ]
    }
}

impl Curves {
    pub fn trial_preset() -> Self {
        Self {
            curves: [
                [[0, 0, 90], [55, 50, 90], [75, 70, 90], [83, 80, 100]],
                [[0, 0, 90], [45, 40, 90], [55, 50, 90], [65, 60, 100]],
            ],
            level: [0, 0],
        }
    }

    pub fn trial(&self) -> Result<Trial, &'static str> {
        for (rows, limit) in self.curves.iter().zip([87, 70]) {
            if !Self::validate(rows)
                || rows[0][2] < 50
                || !rows
                    .iter()
                    .any(|[rise, _, duty]| *duty == 100 && *rise < limit)
            {
                return Err("试运行要求最低 50%，CPU 在 87°C 前、GPU 在 70°C 前达到 100%");
            }
        }
        Ok(Trial(*self))
    }

    /// Adjust one field by `delta`.
    ///
    /// `field` is `0 = rise`, `1 = fall`, `2 = duty`.
    /// Returns `true` only when the edit is in range and the whole resulting
    /// curve is valid.  Invalid edits leave the model untouched.
    pub fn step(&mut self, channel: usize, row: usize, field: usize, delta: i16) -> bool {
        if channel >= CHANNELS || row >= ROWS || field >= 3 {
            return false;
        }

        // Row 0 has fixed thresholds; row 3 has fixed duty.
        if row == 0 && (field == 0 || field == 1) {
            return false;
        }
        if row == 3 && field == 2 {
            return false;
        }

        let current = self.curves[channel][row][field] as i32;
        let (min, max) = match field {
            0 => (1, 100), // row 0 already rejected above
            1 => (0, 99),
            2 => (0, 100),
            _ => return false,
        };

        let next = current + delta as i32;
        if next < min || next > max {
            return false;
        }

        let mut candidate = self.curves[channel];
        candidate[row][field] = next as u8;

        if !Self::validate(&candidate) {
            return false;
        }

        self.curves[channel] = candidate;
        true
    }

    /// Move just one fan level. Preserve its original hysteresis width
    /// where possible, including when returning from a clamped position.
    pub fn drag(&mut self, handle: CurveHandle, temp: i16, duty: i16, gap: u8) -> bool {
        let Some(rows) = self.curves.get_mut(handle.channel) else {
            return false;
        };
        let i = handle.row;
        if i >= ROWS {
            return false;
        }
        let mut next = *rows;
        if i > 0 {
            let previous = rows[i - 1];
            let max_rise = rows.get(i + 1).map_or(100, |r| r[0] - 1);
            let rise = temp.clamp(
                (previous[0] + 1).max(previous[1] + 2).into(),
                max_rise.into(),
            ) as u8;
            let max_fall = rows.get(i + 1).map_or(99, |r| r[1] - 1).min(rise - 1);
            next[i][0] = rise;
            next[i][1] = rise.saturating_sub(gap).clamp(previous[1] + 1, max_fall);
        }
        if i + 1 < ROWS {
            let lo = if i == 0 { 0 } else { rows[i - 1][2] };
            next[i][2] = duty.clamp(lo.into(), rows[i + 1][2].into()) as u8;
        }
        if next == *rows || !Self::validate(&next) {
            return false;
        }
        *rows = next;
        true
    }

    /// Return a channel's rows as `[[rise, fall, duty]; 4]`.
    ///
    /// An invalid channel yields an all-zero array instead of panicking.
    pub fn rows(&self, channel: usize) -> [[u8; 3]; ROWS] {
        self.curves.get(channel).copied().unwrap_or([[0; 3]; ROWS])
    }

    /// Compute fan duty for a temperature, with per-channel hysteresis.
    ///
    /// Rising temperatures cross `rise` thresholds; falling temperatures cross
    /// `fall` thresholds.  Returns `None` for an invalid channel or a
    /// non-finite temperature.
    pub fn duty(&mut self, channel: usize, temp: f32) -> Option<u8> {
        if channel >= CHANNELS || !temp.is_finite() {
            return None;
        }

        let rows = self.curves[channel];
        let mut level = self.level[channel];

        // Heat up at the next rise threshold.
        while level + 1 < ROWS && temp >= rows[level + 1][0] as f32 {
            level += 1;
        }

        // Cool down at the current level's fall threshold.
        while level > 0 && temp <= rows[level][1] as f32 {
            level -= 1;
        }

        self.level[channel] = level;
        Some(rows[level][2])
    }

    /// Encode one channel in the CLI sample format.
    ///
    /// Row 0 is emitted as `0:duty`; the other rows as `rise/fall:duty`.
    /// An invalid channel yields an empty string.
    pub fn encode(&self, channel: usize) -> String {
        let Some(rows) = self.curves.get(channel) else {
            return String::new();
        };

        let mut out = String::new();
        for (i, row) in rows.iter().enumerate() {
            let [rise, fall, duty] = *row;
            if i > 0 {
                out.push(',');
            }
            if rise == 0 && fall == 0 {
                out.push_str(&format!("0:{duty}"));
            } else {
                out.push_str(&format!("{rise}/{fall}:{duty}"));
            }
        }
        out
    }

    /// Return a normalized staircase for drawing.
    ///
    /// Coordinates are `(temperature / 100, duty / 100)` in `0.0..=1.0`.
    /// The `falling` flag selects the fall thresholds instead of the rise
    /// thresholds.  Invalid channels return an empty vector.
    pub fn points(&self, channel: usize, falling: bool) -> Vec<(f32, f32)> {
        let Some(rows) = self.curves.get(channel) else {
            return Vec::new();
        };

        let threshold_index = if falling { 1 } else { 0 };
        let norm = |value: u8| value as f32 / 100.0;

        let mut out = Vec::with_capacity(ROWS * 2 - 1);
        let mut y = norm(rows[0][2]);
        out.push((norm(rows[0][threshold_index]), y));

        for row in &rows[1..] {
            let x = norm(row[threshold_index]);
            out.push((x, y)); // horizontal run up to the threshold
            y = norm(row[2]);
            out.push((x, y)); // vertical step
        }

        // The last 100 % step holds all the way to 100 °C.
        out.push((1.0, y));
        out
    }

    /// Hysteresis preview for one channel at `temp`.
    ///
    /// Returns the duty approached from a cool state and the duty approached
    /// from a hot state, so the UI can show the real band rather than a single
    /// misleading value.
    pub fn preview(&self, channel: usize, temp: f32) -> Option<(u8, u8)> {
        if channel >= CHANNELS || !temp.is_finite() {
            return None;
        }
        let mut cool = *self;
        cool.level[channel] = 0;
        let rising = cool.duty(channel, temp)?;
        let mut hot = *self;
        hot.level[channel] = ROWS - 1;
        let falling = hot.duty(channel, temp)?;
        Some((rising, falling))
    }

    /// Local user configuration path, never a shell expansion.
    pub fn config_path() -> Option<PathBuf> {
        let base = env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".config"))
            })?;
        Some(base.join("gm6bg0q-center").join("fan-curve.txt"))
    }

    /// Save the custom preview to the user configuration directory.
    pub fn save_default(&self) -> Result<PathBuf, String> {
        let path = Self::config_path()
            .ok_or_else(|| "无法确定用户配置目录：XDG_CONFIG_HOME 与 HOME 均未设置".to_owned())?;
        self.save_to(&path)?;
        Ok(path)
    }

    /// Load a saved custom preview. A missing file is not an error.
    pub fn load_default() -> Result<Option<Self>, String> {
        let Some(path) = Self::config_path() else {
            return Ok(None);
        };
        if !path.exists() {
            return Ok(None);
        }
        Self::load_from(&path).map(Some)
    }

    /// Write the small, validated text format. No command, shell or EC table is
    /// involved; the file is only a local preview.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
        }
        let text = format!(
            "# GM6BG0Q 自定义风扇曲线预览（非 OEM，不写入 EC）\nversion=1\ncpu={}\ngpu={}\n",
            self.encode(0),
            self.encode(1)
        );
        fs::write(path, text).map_err(|error| format!("保存曲线失败：{error}"))
    }

    /// Parse the validated local preview format.
    pub fn load_from(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|error| format!("读取曲线失败：{error}"))?;
        Self::from_text(&text)
    }

    fn from_text(text: &str) -> Result<Self, String> {
        let mut version = None;
        let mut cpu = None;
        let mut gpu = None;
        for (line_number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| format!("第 {} 行缺少等号", line_number + 1))?;
            match key {
                "version" => {
                    if version.replace(value).is_some() {
                        return Err("version 重复".to_owned());
                    }
                    if value != "1" {
                        return Err(format!("不支持的曲线版本：{value}"));
                    }
                }
                "cpu" => {
                    if cpu.replace(Self::parse_encoded(value)?).is_some() {
                        return Err("cpu 曲线重复".to_owned());
                    }
                }
                "gpu" => {
                    if gpu.replace(Self::parse_encoded(value)?).is_some() {
                        return Err("gpu 曲线重复".to_owned());
                    }
                }
                other => return Err(format!("未知配置字段：{other}")),
            }
        }
        version.ok_or_else(|| "缺少 version".to_owned())?;
        Ok(Self {
            curves: [
                cpu.ok_or_else(|| "缺少 cpu 曲线".to_owned())?,
                gpu.ok_or_else(|| "缺少 gpu 曲线".to_owned())?,
            ],
            level: [0, 0],
        })
    }

    fn parse_encoded(text: &str) -> Result<[[u8; 3]; ROWS], String> {
        let parts: Vec<_> = text.split(',').collect();
        if parts.len() != ROWS {
            return Err(format!("曲线必须为 {ROWS} 档，收到 {}", parts.len()));
        }
        let mut rows = [[0u8; 3]; ROWS];
        for (index, part) in parts.into_iter().enumerate() {
            let (thresholds, duty) = part
                .split_once(':')
                .ok_or_else(|| format!("第 {index} 档缺少冒号"))?;
            let duty = duty
                .parse::<u8>()
                .map_err(|_| format!("第 {index} 档占空比无效：{duty}"))?;
            if index == 0 {
                if thresholds != "0" {
                    return Err("首档阈值必须为 0".to_owned());
                }
                rows[0] = [0, 0, duty];
            } else {
                let (rise, fall) = thresholds
                    .split_once('/')
                    .ok_or_else(|| format!("第 {index} 档缺少 rise/fall"))?;
                rows[index] = [
                    rise.parse::<u8>()
                        .map_err(|_| format!("第 {index} 档升温阈值无效：{rise}"))?,
                    fall.parse::<u8>()
                        .map_err(|_| format!("第 {index} 档降温阈值无效：{fall}"))?,
                    duty,
                ];
            }
        }
        if !Self::validate(&rows) {
            return Err("曲线不满足升温/降温与占空比约束".to_owned());
        }
        Ok(rows)
    }

    fn validate(rows: &[[u8; 3]; ROWS]) -> bool {
        // Fixed endpoints.
        if rows[0][0] != 0 || rows[0][1] != 0 {
            return false;
        }
        if rows[3][2] != 100 {
            return false;
        }

        for (i, row) in rows.iter().enumerate() {
            let [rise, fall, duty] = *row;

            if rise > 100 || fall > 99 || duty > 100 {
                return false;
            }
            if i > 0 && (rise == 0 || rise <= fall) {
                return false;
            }
        }

        // Both threshold sequences must strictly increase.
        for i in 1..ROWS {
            if rows[i][0] <= rows[i - 1][0] || rows[i][1] <= rows[i - 1][1] {
                return false;
            }
        }

        // Duty must never decrease as the rows get hotter.
        for i in 1..ROWS {
            if rows[i][2] < rows[i - 1][2] {
                return false;
            }
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_cpu_and_gpu_preserves_independent_curves() {
        let mut curves = Curves::default();
        let gpu = curves.rows(1);
        let handle = CurveHandle { channel: 0, row: 1 };
        assert!(curves.drag(handle, 62, 56, 5));
        assert_eq!(curves.rows(0)[1], [62, 57, 56]);
        assert_eq!(curves.preview(0, 58.), Some((30, 56)));
        assert_eq!(curves.rows(1), gpu);
        assert!(!curves.drag(handle, 62, 56, 5));
        assert!(curves.drag(
            CurveHandle {
                channel: 1,
                ..handle
            },
            40,
            38,
            5
        ));
        assert_eq!(curves.encode(0), "0:30,62/57:56,75/70:80,85/80:100");
        assert_eq!(curves.encode(1), "0:30,40/35:38,70/65:80,80/75:100");
    }

    #[test]
    fn dragging_clamps_both_axes_and_preserves_endpoints() {
        let mut curves = Curves::default();
        let gpu = |row| CurveHandle { row, channel: 1 };
        assert!(curves.drag(gpu(0), 60, 110, 0));
        assert_eq!(curves.rows(1)[0], [0, 0, 50]);
        assert!(curves.drag(gpu(1), -50, 120, 5));
        assert_eq!(curves.rows(1)[1], [2, 1, 80]);
        assert!(curves.drag(gpu(1), 50, -50, 5));
        assert_eq!(curves.rows(1)[1], [50, 45, 50]);
        assert!(curves.drag(gpu(1), 100, 70, 5));
        assert_eq!(curves.rows(1)[1], [69, 64, 70]);
        assert!(curves.drag(gpu(3), 200, 0, 5));
        assert_eq!(curves.rows(1)[3], [100, 95, 100]);
        assert!(!curves.drag(gpu(4), 30, 0, 5));
        assert!(!curves.drag(CurveHandle { row: 1, channel: 2 }, 30, 0, 5));
    }

    #[test]
    fn dragging_never_crosses_neighboring_cooling_thresholds() {
        let mut curves = Curves::default();
        assert!(curves.step(0, 2, 1, -18));
        let original = curves;
        let h = CurveHandle { channel: 0, row: 2 };
        assert!(curves.drag(h, 56, 70, 23));
        assert_eq!(curves.rows(0)[2], [56, 51, 70]);
        assert!(curves.drag(h, 75, 80, 23));
        assert_eq!(curves, original);
    }

    #[test]
    fn edits_cannot_bypass_trial_limits_or_change_a_captured_trial() {
        let mut curves = Curves::trial_preset();
        let trial = curves.trial().unwrap();
        let original = trial.arguments();
        let cpu = CurveHandle { channel: 0, row: 0 };
        assert!(curves.drag(cpu, 0, 49, 0));
        assert!(curves.trial().is_err());
        assert!(curves.drag(cpu, 0, 50, 0));
        assert!(curves.trial().is_ok());
        let gpu = CurveHandle { channel: 1, row: 3 };
        assert!(curves.drag(gpu, 70, 100, 5));
        assert!(curves.trial().is_err());
        assert!(curves.drag(gpu, 69, 100, 5));
        assert_ne!(curves.trial().unwrap().arguments(), original);
        assert_eq!(trial.arguments(), original);
    }

    #[test]
    fn only_validated_pairs_can_enter_a_trial() {
        assert!(Curves::default().trial().is_err());
        let mut curves = Curves::trial_preset();
        let captured = curves.trial().unwrap();
        assert!(curves.step(0, 0, 2, -40));
        assert!(curves.trial().is_ok());
        assert_ne!(captured.arguments(), curves.trial().unwrap().arguments());
        assert!(curves.step(0, 0, 2, -1));
        assert!(curves.trial().is_err());
        for (channel, delta) in [(0, 4), (1, 5)] {
            let mut c = Curves::trial_preset();
            assert!(c.step(channel, 3, 0, delta));
            assert!(c.trial().is_err());
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn defaults_and_encoding() {
        let c = Curves::default();

        assert_eq!(
            c.rows(0),
            [[0, 0, 30], [55, 50, 45], [75, 70, 80], [85, 80, 100]]
        );
        assert_eq!(
            c.rows(1),
            [[0, 0, 30], [50, 45, 50], [70, 65, 80], [80, 75, 100]]
        );

        assert_eq!(c.encode(0), "0:30,55/50:45,75/70:80,85/80:100");
        assert_eq!(c.encode(1), "0:30,50/45:50,70/65:80,80/75:100");
    }

    #[test]
    fn valid_edits_are_applied() {
        let mut c = Curves::default();

        assert!(c.step(0, 1, 2, 10));
        assert_eq!(c.rows(0)[1][2], 55);

        assert!(c.step(0, 1, 0, 5));
        assert_eq!(c.rows(0)[1][0], 60);

        assert!(c.step(0, 2, 1, -5));
        assert_eq!(c.rows(0)[2][1], 65);

        assert!(c.step(0, 0, 2, 5));
        assert_eq!(c.rows(0)[0][2], 35);

        assert!(c.step(0, 3, 0, 10));
        assert_eq!(c.rows(0)[3][0], 95);
    }

    #[test]
    fn invalid_edits_do_not_mutate() {
        let mut c = Curves::default();
        let before = c.rows(0);

        // Fixed fields.
        assert!(!c.step(0, 0, 0, 1));
        assert!(!c.step(0, 0, 1, 1));
        assert!(!c.step(0, 3, 2, -1));

        // Out of range.
        assert!(!c.step(0, 1, 2, 100));
        assert!(!c.step(0, 1, 0, -100));
        assert!(!c.step(0, 1, 1, -100));

        // rise must be > fall.
        assert!(!c.step(0, 1, 1, 10));

        // Thresholds must strictly increase.
        assert!(!c.step(0, 1, 0, -5));
        assert!(!c.step(0, 2, 1, 10));

        // Duty must be nondecreasing.
        assert!(!c.step(0, 1, 2, 50));
        assert!(!c.step(0, 2, 2, -50));

        // Bad indices.
        assert!(!c.step(9, 0, 0, 1));
        assert!(!c.step(0, 4, 0, 1));
        assert!(!c.step(0, 0, 3, 1));

        assert_eq!(c.rows(0), before);
    }

    #[test]
    fn channels_are_independent() {
        let mut c = Curves::default();

        assert!(c.step(0, 1, 2, 10));
        assert_eq!(c.rows(0)[1][2], 55);
        assert_eq!(c.rows(1)[1][2], 50);

        assert!(c.step(1, 1, 0, 10));
        assert_eq!(c.rows(1)[1][0], 60);
        assert_eq!(c.rows(0)[1][0], 55);

        // Duty state is per-channel too.
        assert_eq!(c.duty(0, 90.0), Some(100));
        assert_eq!(c.duty(1, 20.0), Some(30));
        assert_eq!(c.duty(0, 79.0), Some(80));
        assert_eq!(c.duty(1, 79.0), Some(80));
        assert_eq!(c.duty(0, 69.0), Some(55));
        assert_eq!(c.duty(1, 64.0), Some(50));
    }

    #[test]
    fn cooling_and_warming_hysteresis() {
        let mut c = Curves::default();

        // Heat up.
        assert_eq!(c.duty(0, 90.0), Some(100));
        assert_eq!(c.duty(0, 82.0), Some(100));
        assert_eq!(c.duty(0, 80.1), Some(100));

        // Cross fall thresholds on the way down.
        assert_eq!(c.duty(0, 79.9), Some(80));
        assert_eq!(c.duty(0, 69.9), Some(45));
        assert_eq!(c.duty(0, 49.9), Some(30));

        // The rising band holds the lower duty until the rise threshold.
        assert_eq!(c.duty(0, 52.0), Some(30));
        assert_eq!(c.duty(0, 54.9), Some(30));
        assert_eq!(c.duty(0, 55.0), Some(45));
        assert_eq!(c.duty(0, 74.9), Some(45));
        assert_eq!(c.duty(0, 75.0), Some(80));
        assert_eq!(c.duty(0, 85.0), Some(100));
    }

    #[test]
    fn points_are_normalized_staircases() {
        let c = Curves::default();

        let rising = c.points(0, false);
        assert_eq!(rising.len(), 8);
        assert!(close(rising[0].0, 0.0));
        assert!(close(rising[0].1, 0.30));
        assert!(close(rising[1].0, 0.55));
        assert!(close(rising[1].1, 0.30));
        assert!(close(rising[2].0, 0.55));
        assert!(close(rising[2].1, 0.45));
        assert!(close(rising[6].0, 0.85));
        assert!(close(rising[6].1, 1.0));
        assert!(close(rising[7].0, 1.0));
        assert!(close(rising[7].1, 1.0));

        let falling = c.points(0, true);
        assert_eq!(falling.len(), 8);
        assert!(close(falling[1].0, 0.50));
        assert!(close(falling[2].1, 0.45));
        assert!(close(falling[6].0, 0.80));
        assert!(close(falling[7].0, 1.0));
        assert!(close(falling[7].1, 1.0));

        for (x, y) in rising.into_iter().chain(falling) {
            assert!((0.0..=1.0).contains(&x));
            assert!((0.0..=1.0).contains(&y));
        }
    }

    #[test]
    fn preview_shows_the_real_hysteresis_band() {
        let c = Curves::default();
        // Between fall 50 and rise 55 the bands are genuinely different.
        assert_eq!(c.preview(0, 52.0), Some((30, 45)));
        assert_eq!(c.preview(0, 90.0), Some((100, 100)));
        assert_eq!(c.preview(9, 52.0), None);
    }

    #[test]
    fn save_load_round_trip_uses_local_validated_text() {
        let mut c = Curves::default();
        assert!(c.step(0, 1, 2, 10));
        assert!(c.step(1, 2, 0, 5));

        let path = env::temp_dir().join(format!(
            "gm6bg0q-curve-test-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        c.save_to(&path).expect("save");
        let loaded = Curves::load_from(&path).expect("load");
        assert_eq!(loaded.rows(0), c.rows(0));
        assert_eq!(loaded.rows(1), c.rows(1));
        assert_eq!(loaded.level, [0, 0]);
        fs::remove_file(&path).ok();
    }

    #[test]
    fn load_rejects_unknown_and_invalid_text() {
        let dir = env::temp_dir().join(format!("gm6bg0q-curve-invalid-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (name, text) in [
            ("missing.txt", ""),
            (
                "unknown.txt",
                "version=1\ncpu=0:30,55/50:45,75/70:80,85/80:100\n",
            ),
            (
                "bad-version.txt",
                "version=2\ncpu=0:30,55/50:45,75/70:80,85/80:100\ngpu=0:30,50/45:50,70/65:80,80/75:100\n",
            ),
            (
                "bad-curve.txt",
                "version=1\ncpu=0:30,50/55:45,75/70:80,85/80:100\ngpu=0:30,50/45:50,70/65:80,80/75:100\n",
            ),
            (
                "duplicate.txt",
                "version=1\ncpu=0:30,55/50:45,75/70:80,85/80:100\ncpu=0:30,55/50:45,75/70:80,85/80:100\ngpu=0:30,50/45:50,70/65:80,80/75:100\n",
            ),
        ] {
            let path = dir.join(name);
            fs::write(&path, text).unwrap();
            assert!(Curves::load_from(&path).is_err(), "{name}");
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn saved_text_is_not_a_shell_program() {
        let c = Curves::default();
        let path = env::temp_dir().join(format!("gm6bg0q-curve-format-{}.txt", std::process::id()));
        c.save_to(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("version=1"));
        assert!(text.contains("cpu=0:30,55/50:45,75/70:80,85/80:100"));
        assert!(!text.contains("sh -c"));
        assert!(!text.contains("/bin/"));
        fs::remove_file(&path).ok();
    }

    #[test]
    fn bad_inputs_never_panic() {
        let mut c = Curves::default();

        assert_eq!(c.rows(99), [[0; 3]; 4]);
        assert!(c.encode(99).is_empty());
        assert!(c.points(99, false).is_empty());
        assert!(c.points(99, true).is_empty());
        assert_eq!(c.duty(99, 50.0), None);
        assert_eq!(c.duty(0, f32::NAN), None);
        assert_eq!(c.duty(0, f32::INFINITY), None);
        assert!(!c.step(99, 99, 99, i16::MIN));
    }
}
