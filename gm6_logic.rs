#![doc = "GM6BG0Q Linux EC transactions"]

#[path = "src/control.rs"]
#[doc = "EC register updates preserving unrelated bits."]
pub mod control;
#[path = "src/device.rs"]
#[doc = "Sysfs and hwmon dispatch shared with the test harness."]
pub mod device;
#[path = "src/keyseq.rs"]
#[doc = "Optional touchpad shortcut translation."]
pub mod keyseq;
#[path = "src/lighting.rs"]
#[doc = "Asynchronous single-zone keyboard lighting."]
pub mod lighting;
#[path = "src/limits.rs"]
#[doc = "Manual TDP limit overrides."]
pub mod limits;
#[path = "src/manual.rs"]
#[doc = "Manual EC control with a restricted write set."]
pub mod manual;
#[path = "src/monitor.rs"]
#[doc = "Board qualification, WMI framing and ECRR telemetry."]
pub mod monitor;
#[path = "src/power.rs"]
#[doc = "Restricted legacy power override recovery."]
pub mod power;
#[path = "src/resume.rs"]
#[doc = "Resume and adapter-event restoration of validated EC preferences."]
pub mod resume;

use control::Ec;

unsafe extern "C" {
    fn gm6_ecrr(address: u16) -> i32;
    fn gm6_fan_fault(address: u16, expected: i32, actual: i32);
    fn gm6_wmi(request: *const u8, reply: *mut u8) -> i32;
}

struct Bus;

struct ManualBus {
    polling: bool,
}

struct Shared<T>(core::cell::UnsafeCell<Option<T>>);

// SAFETY: All access is serialized by the Linux driver's gm6_lock mutex with a
// single binding, so no concurrent references can exist.
unsafe impl<T> Sync for Shared<T> {}

impl<T> Shared<T> {
    const fn new() -> Self {
        Self(core::cell::UnsafeCell::new(None))
    }

    // SAFETY: The caller must hold gm6_lock and have a single binding.
    unsafe fn with<R>(&self, init: impl FnOnce() -> T, f: impl FnOnce(&mut T) -> R) -> R {
        let slot = unsafe { &mut *self.0.get() };
        let value = slot.get_or_insert_with(init);
        f(value)
    }
}

static MANUAL: Shared<manual::Manual> = Shared::new();
static LIMITS: Shared<limits::Limits> = Shared::new();

fn manual_writable(address: u16) -> bool {
    matches!(address, 0x7c5 | 0x7c6 | 0xf00..=0xf5f | 0x1804 | 0x1809)
}

#[unsafe(no_mangle)]
extern "C" fn gm6_key_step(mut pos: u8, data: u8, aux: u8) -> u16 {
    let action = keyseq::feed(&mut pos, data, aux != 0);
    (u16::from(pos) << 8) | u16::from(action)
}

fn transaction(address: u16, value: Option<u8>) -> Result<u8, i32> {
    let request = monitor::wmi_request(address, value);
    let mut data = [0u8; 40];
    let size = unsafe { gm6_wmi(request.as_ptr(), data.as_mut_ptr()) };
    if size < 0 {
        return Err(size);
    }
    monitor::wmi_reply(data.get(..size as usize).ok_or(-5)?)
}

impl Ec for Bus {
    fn read(&mut self, address: u16) -> Result<u8, i32> {
        transaction(address, None)
    }

    fn write(&mut self, address: u16, value: u8) -> Result<(), i32> {
        if !device::writable(address) {
            return Err(-1);
        }
        transaction(address, Some(value)).map(|_| ())
    }
}

impl Ec for ManualBus {
    fn read(&mut self, address: u16) -> Result<u8, i32> {
        // The board's RKBC method sleeps 50 ms per WMI read. Keep staging
        // and cleanup on WMI, use known ECRR bytes for active safety polls.
        let result = if self.polling
            && matches!(
                address,
                0x740 | 0x78e | 0x751 | 0x783..=0x785 | 0x7c5 | 0x7c6 | 0xf20 | 0xf50
            ) {
            ecrr(address)
        } else {
            transaction(address, None)
        };
        result.inspect_err(|&err| unsafe { gm6_fan_fault(address, -1, err) })
    }

    fn mismatch(&mut self, address: u16, expected: u8, actual: u8) {
        unsafe { gm6_fan_fault(address, i32::from(expected), i32::from(actual)) }
    }

    fn write(&mut self, address: u16, value: u8) -> Result<(), i32> {
        if !manual_writable(address) {
            return Err(-1);
        }
        transaction(address, Some(value))
            .map(|_| ())
            .inspect_err(|&err| unsafe { gm6_fan_fault(address, i32::from(value), err) })
    }
}

fn ecrr(address: u16) -> Result<u8, i32> {
    let result = unsafe { gm6_ecrr(address) };
    u8::try_from(result).map_err(|_| if result < 0 { result } else { -34 })
}

#[unsafe(no_mangle)]
extern "C" fn gm6_qualify() -> i32 {
    monitor::qualify(ecrr)
        .and_then(|()| monitor::qualify(|address| Bus.read(address)))
        .map_or_else(|error| error, |()| 0)
}

#[unsafe(no_mangle)]
extern "C" fn gm6_read(index: i32) -> i32 {
    device::read(&mut Bus, index, ecrr).unwrap_or_else(|error| error)
}

#[unsafe(no_mangle)]
extern "C" fn gm6_write(index: i32, value: u32) -> i32 {
    if index == 21 {
        // SAFETY: The Linux caller holds gm6_lock and has a single binding.
        return unsafe {
            LIMITS.with(limits::Limits::new, |limits| {
                limits
                    .apply(&mut Bus, value)
                    .map_or_else(|error| error, |()| 0)
            })
        };
    }
    if index == 6 && value == 1 {
        // SAFETY: The Linux caller holds gm6_lock and has a single binding.
        let active = unsafe { LIMITS.with(limits::Limits::new, |limits| limits.active()) };
        if active {
            return -16;
        }
    }
    device::write(&mut Bus, index, value).map_or_else(|error| error, |()| 0)
}

#[unsafe(no_mangle)]
extern "C" fn gm6_restore(values: *const u32, valid: u32, adapter: i32) -> i32 {
    if values.is_null() {
        return -22;
    }
    let mut prefs = resume::Preferences::new();
    for index in 2..=5usize {
        if valid & (1u32 << index) != 0 {
            let value = unsafe { *values.add(index) };
            prefs.remember(index as i32, value);
        }
    }
    prefs
        .restore(&mut Bus, adapter != 0)
        .map_or_else(|error| error, |()| 0)
}

#[unsafe(no_mangle)]
extern "C" fn gm6_manual(value: u32) -> i32 {
    // SAFETY: The Linux caller holds gm6_lock and has a single binding.
    unsafe {
        MANUAL.with(manual::Manual::new, |manual| {
            manual
                .apply(&mut ManualBus { polling: false }, value)
                .map_or_else(|error| error, |()| 0)
        })
    }
}

fn curve_sample() -> Result<(), i32> {
    manual::check_sample(
        monitor::temperature(0, ecrr)? as u32,
        monitor::temperature(1, ecrr)? as u32,
        monitor::rpm(0, ecrr)? as u32,
        monitor::rpm(1, ecrr)? as u32,
    )
}

#[unsafe(no_mangle)]
extern "C" fn gm6_curve(start: i32, target: u16) -> i32 {
    // SAFETY: The Linux caller holds gm6_lock and releases on every error.
    unsafe {
        MANUAL.with(manual::Manual::new, |manual| {
            manual
                .curve(
                    &mut ManualBus {
                        polling: start == 0,
                    },
                    start != 0,
                    (target != 0).then_some(target),
                    || {
                        if start != 0 {
                            let [cpu, gpu] = target.to_be_bytes();
                            if !(50..=cpu).contains(&ecrr(0x461)?)
                                || !(50..=gpu).contains(&ecrr(0x469)?)
                            {
                                return Err(-16);
                            }
                        }
                        curve_sample()
                    },
                )
                .map_or_else(|error| error, |()| 0)
        })
    }
}

#[unsafe(no_mangle)]
extern "C" fn gm6_manual_active() -> i32 {
    // SAFETY: The Linux caller holds gm6_lock and has a single binding.
    unsafe { MANUAL.with(manual::Manual::new, |manual| i32::from(manual.active())) }
}

#[unsafe(no_mangle)]
extern "C" fn gm6_limits_active() -> i32 {
    // SAFETY: The Linux caller holds gm6_lock and has a single binding.
    unsafe { LIMITS.with(limits::Limits::new, |limits| i32::from(limits.active())) }
}
