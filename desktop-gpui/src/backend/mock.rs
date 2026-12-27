//! Deterministic in-process backend used by `GM6BG0Q_MOCK=1` and by tests.

#[cfg(test)]
use std::sync::Arc;
use std::sync::Mutex;

use super::{
    Backend,
    command::{Action, Brightness, ChargeProfile, Mode, RgbColor},
    parser::{
        BoostSnapshot, CurveLevel, CurveSnapshot, GpuPanel, GpuSnapshot, GpuTelemetry, PowerdState,
        SensorsSnapshot, Snapshot, StatusSnapshot,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MockCall {
    Read,
    Write(Action),
}

#[derive(Debug)]
struct MockState {
    snapshot: Snapshot,
    calls: Vec<MockCall>,
    fail_next_write: Option<String>,
    fail_next_read: Option<String>,
}

#[derive(Debug)]
pub struct MockBackend {
    state: Mutex<MockState>,
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MockBackend {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(MockState {
                snapshot: mock_snapshot(),
                calls: Vec::new(),
                fail_next_write: None,
                fail_next_read: None,
            }),
        }
    }

    #[cfg(test)]
    pub fn with_fail_next_write(mut self, message: impl Into<String>) -> Self {
        self.state
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .fail_next_write = Some(message.into());
        self
    }

    #[cfg(test)]
    pub fn with_fail_next_read(mut self, message: impl Into<String>) -> Self {
        self.state
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .fail_next_read = Some(message.into());
        self
    }

    #[cfg(test)]
    pub fn calls(&self) -> Vec<MockCall> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .calls
            .clone()
    }

    #[cfg(test)]
    pub fn write_count(&self) -> usize {
        self.calls()
            .into_iter()
            .filter(|call| matches!(call, MockCall::Write(_)))
            .count()
    }

    #[cfg(test)]
    pub fn read_count(&self) -> usize {
        self.calls()
            .into_iter()
            .filter(|call| matches!(call, MockCall::Read))
            .count()
    }

    #[cfg(test)]
    pub fn snapshot(&self) -> Snapshot {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .snapshot
            .clone()
    }
}

impl Backend for MockBackend {
    fn read_snapshot(&self) -> Result<Snapshot, String> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.calls.push(MockCall::Read);
        if let Some(error) = state.fail_next_read.take() {
            return Err(error);
        }
        Ok(state.snapshot.clone())
    }

    fn apply(&self, action: &Action) -> Result<String, String> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.calls.push(MockCall::Write(*action));
        if let Some(error) = state.fail_next_write.take() {
            return Err(error);
        }
        apply_mock(&mut state.snapshot, *action);
        Ok(format!("mock: {}", action.summary()))
    }

    fn cli_description(&self) -> String {
        "mock (GM6BG0Q_MOCK=1)".to_owned()
    }

    fn is_mock(&self) -> bool {
        true
    }
}

fn apply_mock(snapshot: &mut Snapshot, action: Action) {
    match action {
        Action::SetMux(discrete) => snapshot.mux_saved = Some(discrete),
        Action::CurveTrial(_) => {}
        Action::SetMode(mode) => {
            snapshot.status.ec_mode = mode;
            snapshot.status.uefi_mode = Some(mode);
            snapshot.status.mode_byte =
                mode.mode_byte() | if snapshot.status.boost { 0x40 } else { 0 };
        }
        Action::SetBoost(enabled) => {
            snapshot.status.boost = enabled;
            snapshot.status.mode_byte =
                (snapshot.status.mode_byte & !0x40) | if enabled { 0x40 } else { 0 };
            snapshot.boost.boost_state = if enabled {
                "sampled_draw_above_default（仅采样值，不证明原因）".to_owned()
            } else {
                "not_above_default（可用读数未超过默认值）".to_owned()
            };
        }
        Action::SetBrightness(level) => snapshot.status.brightness = level,
        Action::RgbEffect(e) => snapshot.status.rgb = super::RgbColor::new(e.base()).ok(),
        Action::SetRgb(rgb) => snapshot.status.rgb = Some(rgb),
        Action::SetCharge(profile) => snapshot.status.charge = profile,
        Action::SetFnLock(enabled) => snapshot.status.fn_lock = enabled,
        Action::SetAcAutoBoot(enabled) => snapshot.status.ac_auto_boot = enabled,
        Action::SetUsbPowerShare(enabled) => snapshot.status.usb_powershare = enabled,
        Action::DynamicBoost(start) => {
            snapshot.boost.powerd.active = if start { "active" } else { "inactive" }.into();
            snapshot.gpu.powerd_visible = start;
        }
        Action::SetLimits(limits) => {
            [
                snapshot.status.pl1,
                snapshot.status.pl2,
                snapshot.status.pl4,
            ] = limits.values();
        }
        Action::ResetTdp | Action::ReleaseLimits => {
            snapshot.status.pl1 = 0;
            snapshot.status.pl2 = 0;
            snapshot.status.pl4 = 0;
        }
    }
}

pub fn mock_snapshot() -> Snapshot {
    Snapshot {
        curve_available: true,
        limits_available: true,
        mux_saved: Some(true),
        mux_references: true,
        status: StatusSnapshot {
            uefi_mode: Some(Mode::Office),
            ec_mode: Mode::Office,
            mode_byte: 0xa0,
            boost: false,
            charge: ChargeProfile::HighCapacity,
            fn_lock: false,
            brightness: Brightness::new(2).expect("valid mock brightness"),
            pl1: 35,
            pl2: 45,
            pl4: 100,
            cpu_fan_raw: 64,
            gpu_fan_raw: 60,
            manual_active: false,
            mode_key: 3,
            usb_powershare: false,
            ac_auto_boot: false,
            rgb: Some(RgbColor::new(0x40c8e0).expect("valid mock rgb")),
        },
        sensors: SensorsSnapshot {
            cpu_temp_c: 52.0,
            gpu_temp_c: 39.5,
            cpu_rpm: 2200,
            gpu_rpm: 1900,
        },
        gpu: GpuSnapshot {
            panels: vec![
                GpuPanel {
                    name: "card0-eDP-1".to_owned(),
                    connected: Some(true),
                    enabled: Some(true),
                    vendor: Some(0x1002),
                    owner: "AMD".to_owned(),
                },
                GpuPanel {
                    name: "card1-eDP-2".to_owned(),
                    connected: Some(false),
                    enabled: Some(false),
                    vendor: Some(0x10de),
                    owner: "unknown".to_owned(),
                },
            ],
            dynamic_boost_support: vec!["Supported".to_owned()],
            ac_online: Some(true),
            powerd_visible: false,
        },
        boost: BoostSnapshot {
            elapsed_secs: Some(0.0),
            ac_online: Some(true),
            dynamic_boost: "Supported".to_owned(),
            gpus: vec![GpuTelemetry {
                draw_w: Some(18.4),
                limit_w: Some(80.0),
                default_w: Some(70.0),
                max_w: Some(115.0),
                util_percent: Some(10.0),
                temp_c: Some(39.0),
            }],
            powerd: PowerdState {
                active: "inactive".to_owned(),
                unit_file: "static".to_owned(),
                load: "loaded".to_owned(),
            },
            boost_state: "not_above_default（可用读数未超过默认值）".to_owned(),
            note: Some("只读采样，不推断原因；未改服务、EC、固件，未生成负载".to_owned()),
        },
        curve: CurveSnapshot {
            cpu: vec![
                CurveLevel {
                    rise: 0,
                    fall: 0,
                    duty: 30,
                },
                CurveLevel {
                    rise: 55,
                    fall: 50,
                    duty: 45,
                },
                CurveLevel {
                    rise: 75,
                    fall: 70,
                    duty: 80,
                },
                CurveLevel {
                    rise: 85,
                    fall: 80,
                    duty: 100,
                },
            ],
            gpu: vec![
                CurveLevel {
                    rise: 0,
                    fall: 0,
                    duty: 30,
                },
                CurveLevel {
                    rise: 50,
                    fall: 45,
                    duty: 50,
                },
                CurveLevel {
                    rise: 70,
                    fall: 65,
                    duty: 80,
                },
                CurveLevel {
                    rise: 80,
                    fall: 75,
                    duty: 100,
                },
            ],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_snapshot_is_deterministic() {
        assert_eq!(mock_snapshot(), mock_snapshot());
        let snapshot = mock_snapshot();
        assert_eq!(snapshot.status.ec_mode, Mode::Office);
        assert_eq!(snapshot.status.brightness.get(), 2);
        assert_eq!(snapshot.sensors.cpu_rpm, 2200);
        assert_eq!(snapshot.curve.cpu.len(), 4);
        assert!(!snapshot.gpu.powerd_visible);
    }

    #[test]
    fn mock_backend_records_reads_and_writes() {
        let backend = Arc::new(MockBackend::new());
        assert!(backend.calls().is_empty());
        backend.read_snapshot().unwrap();
        backend
            .apply(&Action::SetMode(Mode::Turbo))
            .expect("mock write");
        assert_eq!(
            backend.calls(),
            vec![
                MockCall::Read,
                MockCall::Write(Action::SetMode(Mode::Turbo))
            ]
        );
        assert_eq!(backend.snapshot().status.ec_mode, Mode::Turbo);
    }

    #[test]
    fn mock_applies_every_action_in_memory() {
        let backend = Arc::new(MockBackend::new());
        for action in [
            Action::SetMode(Mode::Turbo),
            Action::SetBoost(true),
            Action::SetBrightness(Brightness::new(4).unwrap()),
            Action::SetRgb(RgbColor::new(0xff8000).unwrap()),
            Action::SetCharge(ChargeProfile::Stationary),
            Action::SetFnLock(true),
            Action::SetAcAutoBoot(true),
            Action::SetUsbPowerShare(true),
        ] {
            backend.apply(&action).expect("in-memory mock write");
        }

        let snapshot = backend.snapshot();
        assert_eq!(snapshot.status.ec_mode, Mode::Turbo);
        assert!(snapshot.status.boost);
        assert_eq!(snapshot.status.brightness.get(), 4);
        assert_eq!(snapshot.status.rgb.unwrap().hex(), "ff8000");
        assert_eq!(snapshot.status.charge, ChargeProfile::Stationary);
        assert!(snapshot.status.fn_lock);
        assert!(snapshot.status.ac_auto_boot);
        assert!(snapshot.status.usb_powershare);
        assert_eq!(backend.write_count(), 8);
    }

    #[test]
    fn mock_backend_can_fail_one_write_without_mutating() {
        let backend = Arc::new(MockBackend::new().with_fail_next_write("模拟写入失败"));
        let before = backend.snapshot().status.ec_mode;
        let error = backend
            .apply(&Action::SetMode(Mode::Turbo))
            .expect_err("injected failure");
        assert_eq!(error, "模拟写入失败");
        assert_eq!(backend.snapshot().status.ec_mode, before);
        assert!(backend.apply(&Action::SetMode(Mode::Turbo)).is_ok());
        assert_eq!(backend.write_count(), 2);
    }
}
