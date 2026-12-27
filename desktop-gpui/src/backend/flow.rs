//! UI-independent write state machine.
//!
//! A request only stages an action. A second explicit confirmation moves it to
//! `Pending`; while pending, every new request and refresh is rejected. After
//! the command finishes the controller always reads a fresh snapshot, including
//! when the command failed, so the UI can show the real post-write state.

use super::{Backend, Snapshot, command::Action};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WritePhase {
    Idle,
    Confirming {
        action: Action,
    },
    Pending {
        action: Action,
    },
    Success {
        action: Action,
        message: String,
    },
    /// The command returned success but the mandatory fresh read failed. The
    /// result must never be presented as a verified success.
    Unverified {
        action: Action,
        message: String,
        error: String,
    },
    /// The command returned success and the fresh read succeeded, but the real
    /// value does not match the requested target.
    Mismatch {
        action: Action,
        expected: String,
        actual: String,
    },
    Failure {
        action: Action,
        error: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadbackCheck {
    Matched,
    WriteOnly,
}

impl WritePhase {
    #[cfg(test)]
    pub const fn action(&self) -> Option<Action> {
        match self {
            Self::Idle => None,
            Self::Confirming { action }
            | Self::Pending { action }
            | Self::Success { action, .. }
            | Self::Unverified { action, .. }
            | Self::Mismatch { action, .. }
            | Self::Failure { action, .. } => Some(*action),
        }
    }

    pub const fn is_confirming(&self) -> bool {
        matches!(self, Self::Confirming { .. })
    }

    #[cfg(test)]
    pub const fn is_pending(&self) -> bool {
        matches!(self, Self::Pending { .. })
    }

    /// Controls other than the confirmation surface are disabled in these
    /// phases. Success/failure remain interactive so the user can dismiss or
    /// start the next explicit action.
    pub const fn controls_locked(&self) -> bool {
        matches!(self, Self::Confirming { .. } | Self::Pending { .. })
    }

    pub const fn can_request(&self) -> bool {
        matches!(
            self,
            Self::Idle
                | Self::Success { .. }
                | Self::Unverified { .. }
                | Self::Mismatch { .. }
                | Self::Failure { .. }
        )
    }
}

/// Verify a successful write against the fresh snapshot. RGB has no reliable
/// device readback, so it is deliberately write-only; every other target is
/// compared with the real post-write value.
fn verify_readback(action: Action, snapshot: &Snapshot) -> Result<ReadbackCheck, (String, String)> {
    let mismatch = |expected: String, actual: String| Err((expected, actual));
    match action {
        Action::SetMux(discrete) => {
            if snapshot.mux_saved == Some(discrete) {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(
                    format!("BIOS 图形模式 {}", u8::from(discrete)),
                    format!("保存值 {:?}", snapshot.mux_saved.map(u8::from)),
                )
            }
        }
        Action::CurveTrial(_) => {
            if snapshot.status.manual_active || snapshot.status.boost {
                mismatch(
                    "固件自动调速".into(),
                    format!(
                        "手动模式 {}，强冷 {}",
                        snapshot.status.manual_active, snapshot.status.boost
                    ),
                )
            } else {
                Ok(ReadbackCheck::Matched)
            }
        }
        Action::SetMode(expected) => {
            let actual = snapshot.status.ec_mode;
            if actual == expected {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(
                    format!("EC 档位「{}」", expected.label()),
                    format!("EC 档位「{}」", actual.label()),
                )
            }
        }
        Action::SetBoost(expected) => {
            let actual = snapshot.status.boost;
            if actual == expected {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(
                    if expected {
                        "风扇 Boost"
                    } else {
                        "风扇自动"
                    }
                    .to_owned(),
                    if actual {
                        "风扇 Boost"
                    } else {
                        "风扇自动"
                    }
                    .to_owned(),
                )
            }
        }
        Action::SetBrightness(expected) => {
            let actual = snapshot.status.brightness;
            if actual == expected {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(
                    format!("亮度 {} 级", expected.get()),
                    format!("亮度 {} 级", actual.get()),
                )
            }
        }
        Action::SetRgb(_) | Action::RgbEffect(_) => Ok(ReadbackCheck::WriteOnly),
        Action::SetCharge(expected) => {
            let actual = snapshot.status.charge;
            if actual == expected {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(
                    format!("充电策略「{}」", expected.label()),
                    format!("充电策略「{}」", actual.label()),
                )
            }
        }
        Action::SetFnLock(expected) => {
            let actual = snapshot.status.fn_lock;
            if actual == expected {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(
                    format!("Fn 锁 {}", on_off(expected)),
                    format!("Fn 锁 {}", on_off(actual)),
                )
            }
        }
        Action::SetAcAutoBoot(expected) => {
            let actual = snapshot.status.ac_auto_boot;
            if actual == expected {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(
                    format!("插电自动开机 {}", on_off(expected)),
                    format!("插电自动开机 {}", on_off(actual)),
                )
            }
        }
        Action::SetUsbPowerShare(expected) => {
            let actual = snapshot.status.usb_powershare;
            if actual == expected {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(
                    format!("USB 关机供电 {}", on_off(expected)),
                    format!("USB 关机供电 {}", on_off(actual)),
                )
            }
        }
        Action::DynamicBoost(start) => {
            let expected = if start { "active" } else { "inactive" };
            let actual = &snapshot.boost.powerd.active;
            if actual == expected {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(expected.to_owned(), actual.clone())
            }
        }
        Action::SetLimits(limits) => {
            let actual = &snapshot.status;
            let actual = [actual.pl1, actual.pl2, actual.pl4];
            if actual == limits.values() {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(format!("{:?} W", limits.values()), format!("{actual:?} W"))
            }
        }
        Action::ResetTdp | Action::ReleaseLimits => {
            let actual = &snapshot.status;
            if actual.pl1 == 0 && actual.pl2 == 0 && actual.pl4 == 0 {
                Ok(ReadbackCheck::Matched)
            } else {
                mismatch(
                    "PL1 / PL2 / PL4 均为 0".to_owned(),
                    format!(
                        "PL1 {} W / PL2 {} W / PL4 {} W",
                        actual.pl1, actual.pl2, actual.pl4
                    ),
                )
            }
        }
    }
}

const fn on_off(value: bool) -> &'static str {
    if value { "开启" } else { "关闭" }
}

pub struct ControlCenter<B: Backend> {
    #[cfg_attr(not(test), allow(dead_code))]
    backend: B,
    snapshot: Option<Snapshot>,
    /// A write may only start from a snapshot read successfully in this
    /// session. A failed refresh marks the old snapshot stale.
    snapshot_fresh: bool,
    phase: WritePhase,
    last_error: Option<String>,
}

impl<B: Backend> ControlCenter<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            snapshot: None,
            snapshot_fresh: false,
            phase: WritePhase::Idle,
            last_error: None,
        }
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    pub fn phase(&self) -> &WritePhase {
        &self.phase
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Read-only refresh. It never writes at startup or on refresh.
    #[cfg(test)]
    pub fn refresh(&mut self) -> Result<(), String> {
        if self.phase.controls_locked() {
            return Err("已有写入等待确认或正在执行，暂时不能刷新".to_owned());
        }
        match self.backend.read_snapshot() {
            Ok(snapshot) => {
                self.snapshot = Some(snapshot);
                self.snapshot_fresh = true;
                self.last_error = None;
                Ok(())
            }
            Err(error) => {
                self.snapshot_fresh = false;
                self.last_error = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Apply an asynchronous read result without touching the write phase.
    pub fn apply_snapshot(&mut self, result: Result<Snapshot, String>) {
        if self.phase.controls_locked() {
            return;
        }
        match result {
            Ok(snapshot) => {
                self.snapshot = Some(snapshot);
                self.snapshot_fresh = true;
                self.last_error = None;
            }
            Err(error) => {
                self.snapshot_fresh = false;
                self.last_error = Some(error);
            }
        }
    }

    pub fn trial_ready(&self) -> Result<(), &'static str> {
        let Some(snapshot) = self.snapshot.as_ref().filter(|_| self.snapshot_fresh) else {
            return Err("等待刷新硬件状态");
        };
        if !snapshot.curve_available {
            return Err("当前驱动未开放限时实控，仍可编辑和保存曲线");
        }
        let status = &snapshot.status;
        if status.boost || status.manual_active {
            return Err("请先恢复固件自动调速");
        }
        if !self.backend.is_mock() && (status.pl1 != 0 || status.pl2 != 0 || status.pl4 != 0) {
            return Err("有功耗覆盖，暂时不能试运行");
        }
        let s = &snapshot.sensors;
        if !(0.0..87.0).contains(&s.cpu_temp_c)
            || !(0.0..70.0).contains(&s.gpu_temp_c)
            || s.cpu_temp_c == 0.0
            || s.gpu_temp_c == 0.0
            || !(1699..=5445).contains(&s.cpu_rpm)
            || !(1699..=5445).contains(&s.gpu_rpm)
        {
            return Err("温度或转速超出试运行范围");
        }
        Ok(())
    }

    pub fn mux_ready(&self, target: bool) -> Result<(), &'static str> {
        let snap = self
            .snapshot
            .as_ref()
            .filter(|_| self.snapshot_fresh)
            .ok_or("等待刷新硬件状态")?;
        let saved = snap
            .mux_saved
            .ok_or("未识别保存值，需支持 mux state 的命令行和匹配的 BIOS")?;
        if target == saved {
            return Err("已保存此模式");
        }
        if !snap.mux_references {
            return Err("未安装本机 BIOS 三份对照样本，只能查看");
        }
        if snap.gpu.ac_online != Some(true) || snap.boost.ac_online != Some(true) {
            return Err("请先接通交流电");
        }
        if snap.boost.powerd.active != "inactive" {
            return Err("需要先停止 nvidia-powerd");
        }
        let st = &snap.status;
        if st.manual_active || [st.pl1, st.pl2, st.pl4] != [0; 3] {
            return Err("请先释放功耗覆盖与手动风扇控制");
        }
        Ok(())
    }

    pub fn power_ready(&self, action: Action) -> Result<(), &'static str> {
        let snap = self
            .snapshot
            .as_ref()
            .filter(|_| self.snapshot_fresh)
            .ok_or("等待刷新硬件状态")?;
        let st = &snap.status;
        let unit = &snap.boost.powerd;
        let occupied = [st.pl1, st.pl2, st.pl4] != [0; 3];
        match action {
            Action::SetLimits(_) | Action::ReleaseLimits if !snap.limits_available => {
                return Err("模块未开放功耗覆盖，需 enable_limits=1");
            }
            Action::ReleaseLimits if !occupied => return Err("当前没有 CPU 功耗覆盖"),
            Action::ReleaseLimits => return Ok(()),
            Action::DynamicBoost(_)
                if unit.load != "loaded"
                    || unit.unit_file.starts_with("masked")
                    || matches!(unit.unit_file.as_str(), "unknown" | "not-found" | "bad") =>
            {
                return Err("nvidia-powerd 未加载或被屏蔽");
            }
            Action::DynamicBoost(false) => {
                return if unit.active == "active" {
                    Ok(())
                } else {
                    Err("服务未运行")
                };
            }
            Action::DynamicBoost(true)
                if snap.boost.dynamic_boost != "Supported"
                    || snap.boost.gpus.len() != 1
                    || snap.gpu.dynamic_boost_support != ["Supported"] =>
            {
                return Err("需要唯一且支持 Dynamic Boost 的 NVIDIA 显卡");
            }
            Action::DynamicBoost(true) | Action::SetLimits(_) => {}
            _ => return Err("未知功耗操作"),
        }
        if occupied || st.manual_active {
            return Err("请先释放功耗覆盖或手动风扇控制");
        }
        if snap.boost.ac_online != Some(true) || snap.gpu.ac_online != Some(true) {
            return Err("需要接通交流电");
        }
        if unit.active != "inactive" {
            return Err("nvidia-powerd 未停止或状态未知");
        }
        Ok(())
    }

    /// First explicit user action: stage the write and show its confirmation.
    pub fn request(&mut self, action: Action) -> Result<(), String> {
        if !self.phase.can_request() {
            return Err("已有写入等待确认或正在执行；请先完成或取消当前操作".to_owned());
        }
        if !self.snapshot_fresh || self.snapshot.is_none() {
            return Err("没有可用的最新状态快照，已阻止写入；请先成功刷新后再试".to_owned());
        }
        if matches!(action, Action::RgbEffect(_))
            && self
                .snapshot
                .as_ref()
                .is_none_or(|s| s.status.brightness.get() == 0 || s.status.manual_active)
        {
            return Err("请先开启背光并退出手动风扇控制".into());
        }
        if matches!(action, Action::CurveTrial(_)) {
            self.trial_ready()?;
        }
        if matches!(
            action,
            Action::SetLimits(_) | Action::ReleaseLimits | Action::DynamicBoost(_)
        ) {
            self.power_ready(action)?;
        }
        if let Action::SetMux(target) = action {
            self.mux_ready(target)?;
        }
        self.phase = WritePhase::Confirming { action };
        Ok(())
    }

    /// Second explicit user action: move the staged action to pending and hand
    /// it to the caller for execution. This method itself never writes.
    pub fn confirm(&mut self) -> Result<Action, String> {
        let action = match &self.phase {
            WritePhase::Confirming { action } => *action,
            _ => return Err("没有待确认的写入".to_owned()),
        };
        if !self.snapshot_fresh || self.snapshot.is_none() {
            self.phase = WritePhase::Idle;
            return Err("状态快照已过期，已取消这次写入；请重新刷新并再次确认".to_owned());
        }
        self.phase = WritePhase::Pending { action };
        Ok(action)
    }

    pub fn cancel(&mut self) -> bool {
        if self.phase.is_confirming() {
            self.phase = WritePhase::Idle;
            true
        } else {
            false
        }
    }

    pub fn clear_status(&mut self) {
        if matches!(
            self.phase,
            WritePhase::Success { .. }
                | WritePhase::Unverified { .. }
                | WritePhase::Mismatch { .. }
                | WritePhase::Failure { .. }
        ) {
            self.phase = WritePhase::Idle;
        }
    }

    /// Finish a pending write with both results. The snapshot read always
    /// happens after the command, including on failure; this is the
    /// refresh-after-write guarantee.
    pub fn complete(
        &mut self,
        write_result: Result<String, String>,
        read_result: Result<Snapshot, String>,
    ) {
        let action = match self.phase {
            WritePhase::Pending { action } => action,
            _ => return,
        };

        match (write_result, read_result) {
            (Ok(message), Ok(snapshot)) => match verify_readback(action, &snapshot) {
                Ok(ReadbackCheck::Matched | ReadbackCheck::WriteOnly) => {
                    self.snapshot = Some(snapshot);
                    self.snapshot_fresh = true;
                    self.last_error = None;
                    self.phase = WritePhase::Success { action, message };
                }
                Err((expected, actual)) => {
                    self.snapshot = Some(snapshot);
                    self.snapshot_fresh = true;
                    let detail = format!("回读不匹配：期望 {expected}，实际 {actual}");
                    self.last_error = Some(detail);
                    self.phase = WritePhase::Mismatch {
                        action,
                        expected,
                        actual,
                    };
                }
            },
            (Ok(message), Err(error)) => {
                self.snapshot_fresh = false;
                let detail = format!(
                    "命令已返回成功，但刷新状态失败，结果未验证：{error}。没有自动重试写入。"
                );
                self.last_error = Some(detail.clone());
                self.phase = WritePhase::Unverified {
                    action,
                    message,
                    error: detail,
                };
            }
            (Err(error), Ok(snapshot)) => {
                self.snapshot = Some(snapshot);
                self.snapshot_fresh = true;
                self.last_error = Some(error.clone());
                self.phase = WritePhase::Failure { action, error };
            }
            (Err(error), Err(read_error)) => {
                self.snapshot_fresh = false;
                self.last_error = Some(format!("{error}；随后刷新状态失败：{read_error}"));
                self.phase = WritePhase::Failure { action, error };
            }
        }
    }

    /// Synchronous completion path used by unit tests and by non-UI callers.
    #[cfg(test)]
    pub fn execute_pending(&mut self) -> Result<(), String> {
        let action = match self.phase {
            WritePhase::Pending { action } => action,
            _ => return Err("没有正在执行的写入".to_owned()),
        };
        let write_result = self.backend.apply(&action);
        let read_result = self.backend.read_snapshot();
        self.complete(write_result, read_result);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::backend::{
        command::{Brightness, ChargeProfile, Mode, RgbColor},
        mock::{MockBackend, MockCall, mock_snapshot},
    };

    fn center() -> (Arc<MockBackend>, ControlCenter<Arc<MockBackend>>) {
        let backend = Arc::new(MockBackend::new());
        let mut center = ControlCenter::new(backend.clone());
        center.refresh().expect("initial read");
        (backend, center)
    }

    #[test]
    fn rgb_session_requires_light_and_automatic_fans_and_is_write_only() {
        let (backend, mut center) = center();
        let action = Action::RgbEffect(
            crate::effects::Effect::new(crate::effects::Pattern::Cycle, 0xff00ff, 0xff, 24)
                .unwrap(),
        );
        center.snapshot.as_mut().unwrap().status.brightness = Brightness::new(0).unwrap();
        assert!(center.request(action).is_err());
        center.snapshot.as_mut().unwrap().status.brightness = Brightness::new(2).unwrap();
        center.snapshot.as_mut().unwrap().status.manual_active = true;
        assert!(center.request(action).is_err());
        assert_eq!(backend.write_count(), 0);
        center.refresh().unwrap();
        center.request(action).unwrap();
        center.confirm().unwrap();
        center.execute_pending().unwrap();
        assert!(matches!(center.phase(), WritePhase::Success { .. }));
        assert_eq!(backend.write_count(), 1);
    }

    #[test]
    fn trial_requires_capability_and_fresh_auto_readback() {
        let (backend, mut center) = center();
        let action = Action::CurveTrial(crate::curves::Curves::trial_preset().trial().unwrap());
        center.snapshot.as_mut().unwrap().curve_available = false;
        assert!(center.request(action).is_err());
        center.refresh().unwrap();
        center.snapshot.as_mut().unwrap().sensors.gpu_temp_c = 70.0;
        assert!(center.request(action).is_err());
        center.refresh().unwrap();
        center.request(action).unwrap();
        center.cancel();
        assert_eq!(backend.write_count(), 0);
        center.request(action).unwrap();
        center.confirm().unwrap();
        let mut stuck = mock_snapshot();
        stuck.status.manual_active = true;
        center.complete(Ok("ok".into()), Ok(stuck));
        assert!(matches!(center.phase(), WritePhase::Mismatch { .. }));
        assert!(center.request(action).is_err());
        center.refresh().unwrap();
        center.request(action).unwrap();
        center.confirm().unwrap();
        center.execute_pending().unwrap();
        assert!(matches!(center.phase(), WritePhase::Success { .. }));
    }

    #[test]
    fn request_does_not_write_until_confirmed() {
        let (backend, mut center) = center();
        assert_eq!(backend.read_count(), 1);
        assert_eq!(backend.write_count(), 0);

        center.request(Action::SetMode(Mode::Turbo)).unwrap();
        assert!(center.phase().is_confirming());
        assert_eq!(backend.write_count(), 0);
        assert_eq!(center.snapshot().unwrap().status.ec_mode, Mode::Office);

        assert_eq!(center.confirm().unwrap(), Action::SetMode(Mode::Turbo));
        assert!(center.phase().is_pending());
        assert_eq!(backend.write_count(), 0);

        center.execute_pending().unwrap();
        assert_eq!(backend.write_count(), 1);
        assert_eq!(backend.read_count(), 2);
        assert_eq!(center.snapshot().unwrap().status.ec_mode, Mode::Turbo);
        assert!(matches!(center.phase(), WritePhase::Success { .. }));
    }

    #[test]
    fn confirmation_gates_every_write_and_cancel_is_safe() {
        let (backend, mut center) = center();
        assert!(center.confirm().is_err());

        center
            .request(Action::SetBrightness(Brightness::new(0).unwrap()))
            .unwrap();
        assert!(center.phase().is_confirming());
        assert!(center.cancel());
        assert_eq!(center.phase(), &WritePhase::Idle);
        assert_eq!(backend.write_count(), 0);

        center
            .request(Action::SetRgb(RgbColor::new(0xff8000).unwrap()))
            .unwrap();
        assert!(center.request(Action::SetMode(Mode::Turbo)).is_err());
        assert_eq!(backend.write_count(), 0);
        assert!(center.confirm().is_ok());
        assert!(center.phase().is_pending());
        assert!(!center.cancel(), "a pending write cannot be cancelled");
        center.execute_pending().unwrap();
        assert_eq!(backend.write_count(), 1);
    }

    #[test]
    fn pending_requests_are_serialized() {
        let (backend, mut center) = center();
        center.request(Action::SetBoost(true)).unwrap();
        center.confirm().unwrap();
        assert!(center.request(Action::SetMode(Mode::Office)).is_err());
        assert!(center.refresh().is_err());
        assert_eq!(backend.write_count(), 0);
        assert!(!center.cancel());

        center.execute_pending().unwrap();
        assert_eq!(backend.write_count(), 1);
        assert!(center.request(Action::SetMode(Mode::Office)).is_ok());
    }

    #[test]
    fn failed_command_is_reported_and_still_refreshes() {
        let backend = Arc::new(MockBackend::new().with_fail_next_write("模拟写入失败"));
        let mut center = ControlCenter::new(backend.clone());
        center.refresh().unwrap();
        let before = center.snapshot().unwrap().status.ec_mode;

        center.request(Action::SetMode(Mode::Turbo)).unwrap();
        center.confirm().unwrap();
        center.execute_pending().unwrap();

        assert_eq!(center.snapshot().unwrap().status.ec_mode, before);
        assert_eq!(center.last_error(), Some("模拟写入失败"));
        assert_eq!(
            center.phase(),
            &WritePhase::Failure {
                action: Action::SetMode(Mode::Turbo),
                error: "模拟写入失败".to_owned(),
            }
        );
        assert_eq!(backend.read_count(), 2);
        assert_eq!(backend.write_count(), 1);
        assert_eq!(
            backend.calls(),
            vec![
                MockCall::Read,
                MockCall::Write(Action::SetMode(Mode::Turbo)),
                MockCall::Read
            ]
        );
    }

    #[test]
    fn success_can_be_dismissed_then_next_write_is_allowed() {
        let (_backend, mut center) = center();
        center.request(Action::ResetTdp).unwrap();
        assert!(center.phase().action().unwrap().destructive());
        center.confirm().unwrap();
        center.execute_pending().unwrap();
        assert!(matches!(center.phase(), WritePhase::Success { .. }));
        center.clear_status();
        assert_eq!(center.phase(), &WritePhase::Idle);
        assert!(center.request(Action::SetMode(Mode::Office)).is_ok());
    }

    #[test]
    fn refresh_is_read_only() {
        let (backend, mut center) = center();
        center.refresh().unwrap();
        assert_eq!(backend.read_count(), 2);
        assert_eq!(backend.write_count(), 0);
    }

    #[test]
    fn write_failure_and_read_failure_are_both_visible() {
        let backend = Arc::new(MockBackend::new().with_fail_next_write("命令失败"));
        let mut center = ControlCenter::new(backend);
        center.refresh().unwrap();
        center.request(Action::SetMode(Mode::Turbo)).unwrap();
        center.confirm().unwrap();
        center.complete(Err("命令失败".to_owned()), Err("读取失败".to_owned()));
        assert_eq!(
            center.last_error(),
            Some("命令失败；随后刷新状态失败：读取失败")
        );
        assert!(matches!(center.phase(), WritePhase::Failure { .. }));
    }
    #[test]
    fn write_success_with_read_failure_is_unverified_never_success() {
        let (backend, mut center) = center();
        center.request(Action::SetMode(Mode::Turbo)).unwrap();
        center.confirm().unwrap();
        center.complete(Ok("已提交".to_owned()), Err("刷新失败".to_owned()));

        assert!(matches!(center.phase(), WritePhase::Unverified { .. }));
        assert!(!matches!(center.phase(), WritePhase::Success { .. }));
        assert!(center.last_error().unwrap().contains("未验证"));
        assert!(center.last_error().unwrap().contains("没有自动重试"));
        assert_eq!(backend.write_count(), 0);
        assert!(
            center.request(Action::SetMode(Mode::Office)).is_err(),
            "a stale snapshot must block the next write"
        );
    }

    #[test]
    fn readback_mismatch_reports_expected_and_actual_values() {
        let (backend, mut center) = center();
        center.request(Action::SetMode(Mode::Turbo)).unwrap();
        center.confirm().unwrap();
        // The command says success but the fresh snapshot still says Office.
        let stale = backend.snapshot();
        center.complete(Ok("已提交".to_owned()), Ok(stale));

        match center.phase() {
            WritePhase::Mismatch {
                action,
                expected,
                actual,
            } => {
                assert_eq!(*action, Action::SetMode(Mode::Turbo));
                assert!(expected.contains("狂暴"));
                assert!(actual.contains("办公"));
            }
            other => panic!("expected mismatch, got {other:?}"),
        }
        assert_eq!(center.snapshot().unwrap().status.ec_mode, Mode::Office);
        assert!(center.last_error().unwrap().contains("回读不匹配"));
        assert!(center.request(Action::SetMode(Mode::Balance)).is_ok());
    }

    #[test]
    fn reset_tdp_requires_all_three_limits_to_be_zero() {
        let mut snapshot = mock_snapshot();
        snapshot.status.pl1 = 0;
        snapshot.status.pl2 = 0;
        snapshot.status.pl4 = 1;
        let (mut center, backend) = {
            let backend = Arc::new(MockBackend::new());
            let mut center = ControlCenter::new(backend.clone());
            center.refresh().unwrap();
            (center, backend)
        };
        center.request(Action::ResetTdp).unwrap();
        center.confirm().unwrap();
        center.complete(Ok("已提交".to_owned()), Ok(snapshot));
        assert!(matches!(center.phase(), WritePhase::Mismatch { .. }));

        let mut zero = mock_snapshot();
        zero.status.pl1 = 0;
        zero.status.pl2 = 0;
        zero.status.pl4 = 0;
        center.clear_status();
        center.request(Action::ResetTdp).unwrap();
        center.confirm().unwrap();
        center.complete(Ok("已提交".to_owned()), Ok(zero));
        assert!(matches!(center.phase(), WritePhase::Success { .. }));
        assert_eq!(backend.write_count(), 0);
    }

    #[test]
    fn mux_requires_references_and_only_verifies_the_saved_mode() {
        let (backend, mut center) = center();
        let set = Action::SetMux(false);
        assert!(set.destructive());
        assert!(center.request(set).is_err());
        center.request(Action::ReleaseLimits).unwrap();
        center.confirm().unwrap();
        center.execute_pending().unwrap();
        assert!(center.request(Action::SetMux(true)).is_err());
        let mut snap = center.snapshot().unwrap().clone();
        snap.mux_references = false;
        center.apply_snapshot(Ok(snap.clone()));
        assert!(center.request(set).is_err());
        center.refresh().unwrap();
        let panels = center.snapshot().unwrap().gpu.panels.clone();
        center.request(set).unwrap();
        center.cancel();
        assert_eq!(backend.write_count(), 1);
        center.request(set).unwrap();
        center.confirm().unwrap();
        center.execute_pending().unwrap();
        assert!(matches!(center.phase(), WritePhase::Success { .. }));
        assert_eq!(center.snapshot().unwrap().gpu.panels, panels);
        assert!(verify_readback(set, &snap).is_err());
        snap.mux_saved = None;
        assert!(verify_readback(set, &snap).is_err());
    }

    #[test]
    fn power_controls_verify_readback_and_exclude_each_other() {
        let (backend, mut center) = center();
        let limits = Action::SetLimits(Default::default());
        let start = Action::DynamicBoost(true);
        let stop = Action::DynamicBoost(false);
        assert!(center.request(start).is_err());
        assert!(center.request(limits).is_err());
        for action in [
            Action::ReleaseLimits,
            start,
            stop,
            limits,
            Action::ReleaseLimits,
        ] {
            center.request(action).unwrap();
            center.confirm().unwrap();
            center.execute_pending().unwrap();
            assert!(matches!(center.phase(), WritePhase::Success { .. }));
            if action == start {
                assert!(center.request(limits).is_err());
            }
            if action == limits {
                assert!(center.request(start).is_err());
            }
        }
        assert_eq!(backend.write_count(), 5);
        let mut wrong = center.snapshot().unwrap().clone();
        assert!(verify_readback(start, &wrong).is_err());
        assert!(verify_readback(limits, &wrong).is_err());
        wrong.status.pl4 = 100;
        assert!(verify_readback(Action::ReleaseLimits, &wrong).is_err());
    }

    #[test]
    fn reject_power_changes_with_missing_permissions_ac_or_devices() {
        let (_, mut center) = center();
        let limits = Action::SetLimits(Default::default());
        let start = Action::DynamicBoost(true);
        let mut baseline = mock_snapshot();
        baseline.status.pl1 = 0;
        baseline.status.pl2 = 0;
        baseline.status.pl4 = 0;
        for index in 0..7 {
            let mut snap = baseline.clone();
            match index {
                0 => snap.boost.ac_online = None,
                1 => snap.gpu.ac_online = Some(false),
                2 => snap.status.manual_active = true,
                3 => snap.boost.powerd.active = "activating".into(),
                4 => snap.boost.gpus.clear(),
                5 => snap.boost.powerd.unit_file = "masked-runtime".into(),
                _ => snap.gpu.dynamic_boost_support.push("Supported".into()),
            }
            center.apply_snapshot(Ok(snap));
            assert!(center.request(start).is_err());
            if index < 4 {
                assert!(center.request(limits).is_err());
            }
        }
        baseline.limits_available = false;
        center.apply_snapshot(Ok(baseline.clone()));
        assert!(center.request(limits).is_err());
        baseline.boost.ac_online = Some(false);
        baseline.boost.powerd.active = "active".into();
        center.apply_snapshot(Ok(baseline));
        assert!(center.request(Action::DynamicBoost(false)).is_ok());
    }

    #[test]
    fn every_target_succeeds_with_the_mock_updated_state() {
        let actions = [
            Action::SetMode(Mode::Turbo),
            Action::SetBoost(true),
            Action::SetBoost(false),
            Action::SetBrightness(Brightness::new(4).unwrap()),
            Action::SetRgb(RgbColor::new(0xff8000).unwrap()),
            Action::SetCharge(ChargeProfile::Stationary),
            Action::SetFnLock(true),
            Action::SetAcAutoBoot(true),
            Action::SetUsbPowerShare(true),
            Action::ResetTdp,
        ];
        for action in actions {
            let (backend, mut center) = center();
            center.request(action).unwrap();
            center.confirm().unwrap();
            center.execute_pending().unwrap();
            assert!(
                matches!(center.phase(), WritePhase::Success { .. }),
                "{action:?} should verify, got {:?}",
                center.phase()
            );
            let snapshot = center.snapshot().unwrap();
            match action {
                Action::SetMux(value) => assert_eq!(snapshot.mux_saved, Some(value)),
                Action::CurveTrial(_) => assert!(!snapshot.status.manual_active),
                Action::SetMode(mode) => assert_eq!(snapshot.status.ec_mode, mode),
                Action::SetBoost(enabled) => assert_eq!(snapshot.status.boost, enabled),
                Action::SetBrightness(level) => assert_eq!(snapshot.status.brightness, level),
                Action::RgbEffect(e) => assert_eq!(snapshot.status.rgb.unwrap().get(), e.base()),
                Action::SetRgb(rgb) => assert_eq!(snapshot.status.rgb, Some(rgb)),
                Action::SetCharge(profile) => assert_eq!(snapshot.status.charge, profile),
                Action::SetFnLock(enabled) => assert_eq!(snapshot.status.fn_lock, enabled),
                Action::SetAcAutoBoot(enabled) => assert_eq!(snapshot.status.ac_auto_boot, enabled),
                Action::SetUsbPowerShare(enabled) => {
                    assert_eq!(snapshot.status.usb_powershare, enabled)
                }
                Action::DynamicBoost(start) => assert_eq!(
                    snapshot.boost.powerd.active,
                    if start { "active" } else { "inactive" }
                ),
                Action::SetLimits(limits) => assert_eq!(
                    [
                        snapshot.status.pl1,
                        snapshot.status.pl2,
                        snapshot.status.pl4
                    ],
                    limits.values()
                ),
                Action::ResetTdp | Action::ReleaseLimits => {
                    assert_eq!(
                        (
                            snapshot.status.pl1,
                            snapshot.status.pl2,
                            snapshot.status.pl4
                        ),
                        (0, 0, 0)
                    )
                }
            }
            assert_eq!(backend.write_count(), 1);
        }
    }

    #[test]
    fn no_initial_snapshot_blocks_a_real_write() {
        let backend = Arc::new(MockBackend::new());
        let mut center = ControlCenter::new(backend);
        let error = center
            .request(Action::SetMode(Mode::Turbo))
            .expect_err("no snapshot must block the request");
        assert!(error.contains("阻止写入"));
        assert_eq!(center.phase(), &WritePhase::Idle);
    }

    #[test]
    fn failed_refresh_marks_the_snapshot_stale_and_blocks_writes() {
        let backend = Arc::new(MockBackend::new().with_fail_next_read("模拟读取失败"));
        let mut center = ControlCenter::new(backend);
        assert!(center.refresh().is_err());
        assert!(center.snapshot().is_none());
        assert!(center.request(Action::SetMode(Mode::Turbo)).is_err());

        center.refresh().unwrap();
        center.request(Action::SetMode(Mode::Turbo)).unwrap();
        center.cancel();
        center.apply_snapshot(Err("刷新失败".to_owned()));
        assert!(center.snapshot().is_some(), "old values may still be shown");
        let error = center
            .request(Action::SetMode(Mode::Office))
            .expect_err("stale data must block writes");
        assert!(error.contains("最新状态快照"));
    }

    #[test]
    fn refresh_failure_after_successful_write_never_retries_or_claims_success() {
        let backend = Arc::new(MockBackend::new());
        let mut center = ControlCenter::new(backend);
        center.refresh().unwrap();
        center.request(Action::SetBoost(true)).unwrap();
        center.confirm().unwrap();
        center.complete(Ok("已提交".to_owned()), Err("读取失败".to_owned()));
        assert_eq!(center.phase().action(), Some(Action::SetBoost(true)));
        assert!(matches!(center.phase(), WritePhase::Unverified { .. }));
        assert_eq!(center.snapshot().unwrap().status.boost, false);
        assert!(center.request(Action::SetBoost(false)).is_err());
    }
}
