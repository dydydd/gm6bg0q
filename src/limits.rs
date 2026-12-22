#[doc = "Legacy TDP override state owned by one serialized caller."]
#[derive(Default)]
pub struct Limits {
    ours: [u8; 3],
}
impl Limits {
    #[doc = "Create an inactive legacy TDP override tracker."]
    pub const fn new() -> Self {
        Self { ours: [0; 3] }
    }
    #[doc = "Return whether an override or uncertain cleanup remains."]
    pub fn active(&self) -> bool {
        self.ours.iter().any(|&v| v != 0)
    }
    #[doc = "Apply packed PL1/PL2/PL4 limits, or release with zero."]
    pub fn apply(&mut self, ec: &mut impl crate::control::Ec, value: u32) -> Result<(), i32> {
        if value == 0 {
            if !self.active() {
                return Ok(());
            }
            gate(ec)?;
            return if self.rollback(ec) { Err(-117) } else { Ok(()) };
        }
        let pl1 = ((value >> 16) & 0xff) as u8;
        let pl2 = ((value >> 8) & 0xff) as u8;
        let pl4 = (value & 0xff) as u8;
        if value > 0x00ff_ffff
            || !(35..=95).contains(&pl1)
            || !(pl1..=95).contains(&pl2)
            || !(100..=215).contains(&pl4)
        {
            return Err(-22);
        }
        if self.active() {
            return Err(-16);
        }
        gate(ec)?;
        for addr in 0x783..=0x785 {
            if ec.read(addr)? != 0 {
                return Err(-16);
            }
        }
        let mut err = 0;
        for (i, value) in [pl1, pl2, pl4].into_iter().enumerate() {
            if let Some(slot) = self.ours.get_mut(i) {
                *slot = value;
            }
            if let Err(e) = ec.write(0x783u16.saturating_add(i as u16), value) {
                err = e;
                break;
            }
        }
        if err == 0 {
            for (i, value) in self.ours.iter().copied().enumerate() {
                match ec.read(0x783u16.saturating_add(i as u16)) {
                    Ok(v) if v == value => {}
                    Ok(_) => {
                        err = -5;
                        break;
                    }
                    Err(e) => {
                        err = e;
                        break;
                    }
                }
            }
        }
        if err != 0 {
            return if self.rollback(ec) {
                Err(-117)
            } else {
                Err(err)
            };
        }
        Ok(())
    }
    fn rollback(&mut self, ec: &mut impl crate::control::Ec) -> bool {
        let mut remaining = self.ours;
        let mut uncertain = false;
        for (i, target) in self.ours.iter().copied().enumerate().rev() {
            if target == 0 {
                continue;
            }
            let addr = 0x783u16.saturating_add(i as u16);
            let done = match ec.read(addr) {
                Ok(0) => true,
                Ok(v) if v == target => {
                    let _ = ec.write(addr, 0);
                    ec.read(addr) == Ok(0)
                }
                _ => false,
            };
            if done {
                if let Some(slot) = remaining.get_mut(i) {
                    *slot = 0;
                }
            } else {
                uncertain = true;
            }
        }
        self.ours = remaining;
        uncertain
    }
}
fn gate(ec: &mut impl crate::control::Ec) -> Result<(), i32> {
    crate::monitor::qualify(|a| ec.read(a))?;
    if ec.read(0x727)? & 0x80 != 0 {
        return Err(-19);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Ec;
    struct Mock {
        regs: [u8; 3],
        r727: u8,
        r740: u8,
        r78e: u8,
        fail: Option<(u16, bool)>,
        writes: usize,
    }
    impl Mock {
        fn new() -> Self {
            Self {
                regs: [0; 3],
                r727: 0,
                r740: 0x10,
                r78e: 0x40,
                fail: None,
                writes: 0,
            }
        }
        fn idx(a: u16) -> Option<usize> {
            match a {
                0x783 => Some(0),
                0x784 => Some(1),
                0x785 => Some(2),
                _ => None,
            }
        }
    }
    impl Ec for Mock {
        fn read(&mut self, a: u16) -> Result<u8, i32> {
            match a {
                0x727 => Ok(self.r727),
                0x740 => Ok(self.r740),
                0x78e => Ok(self.r78e),
                _ => Self::idx(a)
                    .and_then(|i| self.regs.get(i).copied())
                    .ok_or(-19),
            }
        }
        fn write(&mut self, a: u16, v: u8) -> Result<(), i32> {
            self.writes += 1;
            let i = Self::idx(a).ok_or(-19)?;
            if let Some((f, land)) = self.fail
                && f == a
            {
                self.fail = None;
                if land && let Some(s) = self.regs.get_mut(i) {
                    *s = v;
                }
                return Err(-5);
            }
            if let Some(s) = self.regs.get_mut(i) {
                *s = v;
            }
            Ok(())
        }
    }
    const fn pack(pl1: u8, pl2: u8, pl4: u8) -> u32 {
        ((pl1 as u32) << 16) | ((pl2 as u32) << 8) | pl4 as u32
    }
    #[test]
    fn apply_and_release() {
        let (mut ec, mut limits) = (Mock::new(), Limits::new());
        assert!(!limits.active());
        assert_eq!(limits.apply(&mut ec, 0), Ok(()));
        assert_eq!(ec.writes, 0);
        assert_eq!(limits.apply(&mut ec, pack(45, 55, 150)), Ok(()));
        assert!(limits.active());
        assert_eq!(ec.regs, [45, 55, 150]);
        assert_eq!(limits.apply(&mut ec, pack(50, 50, 120)), Err(-16));
        assert_eq!(ec.regs, [45, 55, 150]);
        assert_eq!(limits.apply(&mut ec, 0), Ok(()));
        assert!(!limits.active());
        assert_eq!(ec.regs, [0, 0, 0]);
    }
    #[test]
    fn boundaries_and_gate() {
        for (v, ok) in [
            (pack(35, 35, 100), true),
            (pack(95, 95, 215), true),
            (pack(34, 35, 100), false),
            (pack(96, 95, 215), false),
            (pack(60, 59, 100), false),
            (pack(60, 96, 100), false),
            (pack(60, 60, 99), false),
            (pack(60, 60, 216), false),
            (0x0100_0000 | pack(60, 60, 150), false),
        ] {
            let (mut ec, mut limits) = (Mock::new(), Limits::new());
            assert_eq!(limits.apply(&mut ec, v), if ok { Ok(()) } else { Err(-22) });
            if ok {
                assert_eq!(limits.apply(&mut ec, 0), Ok(()));
            }
        }
        let mut ec = Mock::new();
        ec.r727 = 0x80;
        assert_eq!(Limits::new().apply(&mut ec, pack(60, 60, 150)), Err(-19));
        ec.r727 = 0;
        ec.r740 = 0;
        assert_eq!(Limits::new().apply(&mut ec, pack(60, 60, 150)), Err(-19));
        ec.r740 = 0x10;
        ec.regs = [1, 0, 0];
        assert_eq!(Limits::new().apply(&mut ec, pack(60, 60, 150)), Err(-16));
        assert_eq!(ec.writes, 0);
    }
    #[test]
    fn failing_write_and_landing_rollback() {
        for land in [false, true] {
            let (mut ec, mut limits) = (Mock::new(), Limits::new());
            ec.fail = Some((0x784, land));
            assert_eq!(limits.apply(&mut ec, pack(50, 60, 150)), Err(-5));
            assert_eq!(ec.regs, [0, 0, 0]);
            assert!(!limits.active());
        }
    }
    #[test]
    fn foreign_modification_and_release_retry() {
        let (mut ec, mut limits) = (Mock::new(), Limits::new());
        assert_eq!(limits.apply(&mut ec, pack(50, 60, 150)), Ok(()));
        ec.regs = [50, 99, 150];
        assert_eq!(limits.apply(&mut ec, 0), Err(-117));
        assert_eq!(ec.regs, [0, 99, 0]);
        assert!(limits.active());
        ec.regs = [0, 0, 0];
        assert_eq!(limits.apply(&mut ec, 0), Ok(()));
        assert!(!limits.active());
    }
}
