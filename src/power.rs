use crate::control::Ec;
#[doc = "Clear only complete legacy presets. Report EUCLEAN if rollback cannot be confirmed."]
pub fn reset_tdp(ec: &mut impl Ec) -> Result<(), i32> {
    if ec.read(0x740)? != 0x10 || ec.read(0x727)? & 0x80 != 0 {
        return Err(-19);
    }
    let pl1 = ec.read(0x783)?;
    let pl2 = ec.read(0x784)?;
    let pl4 = ec.read(0x785)?;
    if pl1 == 0 && pl2 == 0 && pl4 == 0 {
        return Ok(());
    }
    if !matches!(
        (pl1, pl2, pl4),
        (35, 35, 215) | (80, 80, 215) | (95, 95, 215)
    ) {
        return Err(-16);
    }
    let plan = [(0x783u16, pl1), (0x784, pl2), (0x785, pl4)];
    let mut attempted = 0usize;
    let mut err = 0i32;
    for &(addr, _) in &plan {
        attempted = attempted.saturating_add(1);
        if let Err(error) = ec.write(addr, 0) {
            err = error;
            break;
        }
    }
    if err == 0 {
        for &(addr, _) in &plan {
            match ec.read(addr) {
                Ok(0) => {}
                Ok(_) => {
                    err = -5;
                    break;
                }
                Err(error) => {
                    err = error;
                    break;
                }
            }
        }
    }
    if err == 0 {
        return Ok(());
    }
    let mut uncertain = false;
    for &(addr, orig) in plan.iter().take(attempted).rev() {
        match ec.read(addr) {
            Ok(value) if value == orig => {}
            Ok(0) => {
                if ec.write(addr, orig).is_err() {
                    uncertain = true;
                }
            }
            _ => uncertain = true,
        }
    }
    for &(addr, orig) in &plan {
        match ec.read(addr) {
            Ok(value) if value == orig => {}
            _ => uncertain = true,
        }
    }
    if uncertain { Err(-117) } else { Err(err) }
}
#[cfg(test)]
mod tests {
    use super::{Ec, reset_tdp};
    struct Mock {
        r740: u8,
        r727: u8,
        pl1: u8,
        pl2: u8,
        pl4: u8,
        writes: u8,
        fail: Option<u16>,
        fail_write: bool,
    }
    impl Ec for Mock {
        fn read(&mut self, addr: u16) -> Result<u8, i32> {
            match addr {
                0x740 => Ok(self.r740),
                0x727 => Ok(self.r727),
                0x783 => Ok(self.pl1),
                0x784 => Ok(self.pl2),
                0x785 => Ok(self.pl4),
                _ => Err(-22),
            }
        }
        fn write(&mut self, addr: u16, value: u8) -> Result<(), i32> {
            self.writes += 1;
            if self.fail == Some(addr) {
                self.fail = None;
                if self.fail_write {
                    match addr {
                        0x783 => self.pl1 = value,
                        0x784 => self.pl2 = value,
                        _ => self.pl4 = value,
                    }
                }
                return Err(-5);
            }
            match addr {
                0x783 => self.pl1 = value,
                0x784 => self.pl2 = value,
                0x785 => self.pl4 = value,
                _ => return Err(-22),
            }
            Ok(())
        }
    }
    #[test]
    fn clears_legacy_and_noops_zero() {
        let mut ec = Mock {
            r740: 0x10,
            r727: 0,
            pl1: 80,
            pl2: 80,
            pl4: 215,
            writes: 0,
            fail: None,
            fail_write: false,
        };
        assert_eq!(reset_tdp(&mut ec), Ok(()));
        assert_eq!((ec.pl1, ec.pl2, ec.pl4), (0, 0, 0));
        assert_eq!(ec.writes, 3);
        ec.pl1 = 0;
        ec.pl2 = 0;
        ec.pl4 = 0;
        assert_eq!(reset_tdp(&mut ec), Ok(()));
        assert_eq!((ec.pl1, ec.pl2, ec.pl4), (0, 0, 0));
        assert_eq!(ec.writes, 3);
    }
    #[test]
    fn failure_rolls_back_attempted() {
        let mut ec = Mock {
            r740: 0x10,
            r727: 0,
            pl1: 35,
            pl2: 35,
            pl4: 215,
            writes: 0,
            fail: Some(0x784),
            fail_write: true,
        };
        assert_eq!(reset_tdp(&mut ec), Err(-5));
        assert_eq!((ec.pl1, ec.pl2, ec.pl4), (35, 35, 215));
    }
    #[test]
    fn guards_and_mixed_templates() {
        let mut ec = Mock {
            r740: 16,
            r727: 0,
            pl1: 95,
            pl2: 80,
            pl4: 215,
            writes: 0,
            fail: None,
            fail_write: false,
        };
        assert_eq!(reset_tdp(&mut ec), Err(-16));
        ec.pl2 = 95;
        ec.r727 = 0x80;
        assert_eq!(reset_tdp(&mut ec), Err(-19));
        ec.r727 = 0;
        ec.r740 = 0;
        assert_eq!(reset_tdp(&mut ec), Err(-19));
        assert_eq!(ec.writes, 0);
        ec.r740 = 16;
        assert_eq!(reset_tdp(&mut ec), Ok(()));
        assert_eq!(ec.writes, 3);
    }
}
