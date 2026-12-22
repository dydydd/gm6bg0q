//! Resume and adapter-event restoration of validated EC preferences.

/// Validated user preferences that are safe to replay on resume.
pub struct Preferences {
    charge: Option<u32>,
    fn_lock: Option<u32>,
    brightness: Option<u32>,
    rgb: Option<u32>,
}

fn rgb_valid(value: u32) -> bool {
    let r = (value >> 16) & 0xff;
    let g = (value >> 8) & 0xff;
    let b = value & 0xff;
    value < 0x0100_0000 && (r >= 6 || g >= 6 || b >= 6)
}

impl Preferences {
    /// Creates an empty preference set.
    pub const fn new() -> Self {
        Self {
            charge: None,
            fn_lock: None,
            brightness: None,
            rgb: None,
        }
    }

    /// Records a validated successful sysfs request for replay.
    pub fn remember(&mut self, index: i32, value: u32) {
        match index {
            2 if value <= 2 => self.charge = Some(value),
            3 if value <= 1 => self.fn_lock = Some(value),
            4 if value <= 4 => self.brightness = Some(value),
            5 if rgb_valid(value) => self.rgb = Some(value),
            _ => {}
        }
    }

    /// Restores remembered settings on resume; adapter events also restore charge, brightness, and lights.
    pub fn restore(&self, ec: &mut impl crate::control::Ec, adapter: bool) -> Result<(), i32> {
        write_opt(ec, 2, self.charge)?;
        if !adapter {
            write_opt(ec, 3, self.fn_lock)?;
        }
        write_opt(ec, 4, self.brightness)?;
        write_opt(ec, 5, self.rgb)?;
        Ok(())
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self::new()
    }
}

fn write_opt(ec: &mut impl crate::control::Ec, index: i32, value: Option<u32>) -> Result<(), i32> {
    match value {
        Some(value) => crate::device::write(ec, index, value),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::Preferences;

    struct Mock {
        regs: [u8; 0x800],
        fail: u16,
        code: i32,
    }

    impl Mock {
        fn new() -> Self {
            Self {
                regs: [0; 0x800],
                fail: 0,
                code: 0,
            }
        }
    }

    impl crate::control::Ec for Mock {
        fn read(&mut self, addr: u16) -> Result<u8, i32> {
            match addr {
                0x740 => Ok(16),
                0x78e => Ok(0x6c),
                a if (a as usize) < self.regs.len() => Ok(self.regs[a as usize]),
                _ => Ok(0),
            }
        }

        fn write(&mut self, addr: u16, value: u8) -> Result<(), i32> {
            if addr == self.fail {
                return Err(self.code);
            }
            if let Some(slot) = self.regs.get_mut(addr as usize) {
                *slot = value;
            }
            Ok(())
        }
    }

    #[test]
    fn ignores_invalid_and_restores_valid() {
        let mut prefs = Preferences::new();
        for (i, v) in [(2, 3), (3, 2), (4, 5), (5, 0x0005_0505), (5, 0x0100_0000)] {
            prefs.remember(i, v);
        }
        let mut ec = Mock::new();
        assert_eq!(prefs.restore(&mut ec, false), Ok(()));
        assert_eq!(ec.regs[0x7a6] & 0x30, 0);

        prefs.remember(2, 2);
        prefs.remember(3, 1);
        prefs.remember(4, 4);
        prefs.remember(5, 0x0000_0006);
        let mut ec = Mock::new();
        assert_eq!(prefs.restore(&mut ec, false), Ok(()));
        assert_eq!(ec.regs[0x7a6] & 0x30, 0x20);
        assert_ne!(ec.regs[0x74e] & 0x10, 0);
        assert_eq!(ec.regs[0x78c], 0x90);
        assert_eq!(&ec.regs[0x769..=0x76b], &[0, 0, 1]);
        assert_eq!(ec.regs[0x767], 0x20);
    }

    #[test]
    fn adapter_event_updates_charge_brightness_and_lights() {
        let mut prefs = Preferences::new();
        prefs.remember(2, 1);
        prefs.remember(3, 1);
        prefs.remember(4, 4);
        prefs.remember(5, 0x0000_0006);
        let mut ec = Mock::new();
        assert_eq!(prefs.restore(&mut ec, true), Ok(()));
        assert_eq!(ec.regs[0x7a6] & 0x30, 0x10);
        assert_eq!(ec.regs[0x74e] & 0x10, 0);
        assert_eq!(ec.regs[0x78c], 0x90);
        assert_eq!(&ec.regs[0x769..=0x76b], &[0, 0, 1]);
        assert_eq!(ec.regs[0x767], 0x20);
    }

    #[test]
    fn stops_on_first_error() {
        let mut prefs = Preferences::new();
        prefs.remember(2, 1);
        prefs.remember(3, 1);
        let mut ec = Mock::new();
        ec.fail = 0x7a6;
        ec.code = -5;
        assert_eq!(prefs.restore(&mut ec, false), Err(-5));
        assert_eq!(ec.regs[0x74e] & 0x10, 0);
    }
}
