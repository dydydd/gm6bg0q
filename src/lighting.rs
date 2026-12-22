use crate::control::Ec;
const EINVAL: i32 = -22;
const EBUSY: i32 = -16;
const EIO: i32 = -5;
#[doc = "Submit a brightness request, preserving the low nibble."]
pub fn set_brightness(ec: &mut impl Ec, level: u8) -> Result<(), i32> {
    if level > 4 {
        return Err(EINVAL);
    }
    let cur = ec.read(0x078c)?;
    if ((cur >> 5) & 0x07) > 4 || (cur & 0x10) != 0 {
        return Err(EBUSY);
    }
    let val = (cur & 0x0f) | ((level << 5) | 0x10);
    ec.write(0x078c, val)
}
#[doc = "Stage one RGB triple and request application without changing USB power."]
pub fn set_rgb(ec: &mut impl Ec, rgb: u32) -> Result<(), i32> {
    if rgb > 0x00ff_ffff {
        return Err(EINVAL);
    }
    let rr = ((((rgb >> 16) & 0xff) * 50) / 255) as u8;
    let gg = ((((rgb >> 8) & 0xff) * 50) / 255) as u8;
    let bb = (((rgb & 0xff) * 50) / 255) as u8;
    if rr == 0 && gg == 0 && bb == 0 {
        return Err(EINVAL);
    }
    let status = ec.read(0x0767)?;
    if status & 0xa0 != 0 {
        return Err(EBUSY);
    }
    let old_r = ec.read(0x0769)?;
    let old_g = ec.read(0x076a)?;
    let old_b = ec.read(0x076b)?;
    let channels = [(0x769, old_r, rr), (0x76a, old_g, gg), (0x76b, old_b, bb)];
    let mut attempted = 0usize;
    let stage = (|| {
        for &(addr, _, value) in &channels {
            attempted = attempted.saturating_add(1);
            ec.write(addr, value)?;
        }
        for &(addr, _, value) in &channels {
            if ec.read(addr)? != value {
                return Err(EIO);
            }
        }
        let current = ec.read(0x767)?;
        if current & 0xa0 != 0 {
            return Err(EBUSY);
        }
        Ok(current)
    })();
    match stage {
        Ok(current) => ec.write(0x767, current | 0x20).map_err(|_| -117),
        Err(e) => {
            if !matches!(ec.read(0x767),Ok(s) if s & 0xa0 == 0) {
                return Err(-117);
            }
            let mut uncertain = false;
            for &(addr, old, new) in channels.iter().take(attempted).rev() {
                match ec.read(addr) {
                    Ok(v) if v == old => {}
                    Ok(v) if v == new => {
                        if ec.write(addr, old).is_err() || ec.read(addr) != Ok(old) {
                            uncertain = true;
                        }
                    }
                    _ => uncertain = true,
                }
            }
            Err(if uncertain { -117 } else { e })
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct FakeEc {
        status: u8,
        r: u8,
        g: u8,
        b: u8,
        bright: u8,
        fail_w: u16,
        left: u8,
    }
    impl FakeEc {
        fn new() -> Self {
            Self {
                status: 0,
                r: 0,
                g: 0,
                b: 0,
                bright: 0,
                fail_w: 0,
                left: 0,
            }
        }
    }
    impl Ec for FakeEc {
        fn read(&mut self, addr: u16) -> Result<u8, i32> {
            match addr {
                0x0767 => Ok(self.status),
                0x0769 => Ok(self.r),
                0x076a => Ok(self.g),
                0x076b => Ok(self.b),
                0x078c => Ok(self.bright),
                _ => Err(-19),
            }
        }
        fn write(&mut self, addr: u16, value: u8) -> Result<(), i32> {
            if self.left > 0 && addr == self.fail_w {
                self.left -= 1;
                return Err(-5);
            }
            match addr {
                0x0767 => self.status = value,
                0x0769 => self.r = value,
                0x076a => self.g = value,
                0x076b => self.b = value,
                0x078c => self.bright = value,
                _ => return Err(-19),
            }
            Ok(())
        }
    }
    #[test]
    fn brightness_masked_and_rejected() {
        let mut ec = FakeEc::new();
        ec.bright = 0x0b;
        assert_eq!(set_brightness(&mut ec, 3), Ok(()));
        assert_eq!(ec.bright, 0x7b);
        ec.bright = 0x05;
        assert_eq!(set_brightness(&mut ec, 4), Ok(()));
        assert_eq!(ec.bright, 0x95);
        assert_eq!(set_brightness(&mut ec, 5), Err(EINVAL));
        ec.bright = 0x10;
        assert_eq!(set_brightness(&mut ec, 1), Err(EBUSY));
        ec.bright = 0xa0;
        assert_eq!(set_brightness(&mut ec, 1), Err(EBUSY));
    }
    #[test]
    fn rgb_validation_busy_and_masked_status() {
        let mut ec = FakeEc::new();
        ec.status = 0x51;
        ec.r = 1;
        ec.g = 2;
        ec.b = 3;
        assert_eq!(set_rgb(&mut ec, 0x01000000), Err(EINVAL));
        assert_eq!(set_rgb(&mut ec, 0), Err(EINVAL));
        assert_eq!(set_rgb(&mut ec, 0x000101), Err(EINVAL));
        assert_eq!(ec.r, 1);
        assert_eq!(set_rgb(&mut ec, 0xff8000), Ok(()));
        assert_eq!((ec.r, ec.g, ec.b), (50, 25, 0));
        assert_eq!(ec.status, 0x71);
        ec.status = 0x20;
        ec.r = 9;
        assert_eq!(set_rgb(&mut ec, 0xffffff), Err(EBUSY));
        assert_eq!(ec.r, 9);
        ec.status = 0x80;
        ec.r = 9;
        assert_eq!(set_rgb(&mut ec, 0xffffff), Err(EBUSY));
        assert_eq!(ec.r, 9);
    }
    #[test]
    fn rgb_failure_rolls_back() {
        let mut ec = FakeEc::new();
        ec.status = 0x01;
        ec.r = 1;
        ec.g = 2;
        ec.b = 3;
        ec.fail_w = 0x076b;
        ec.left = 1;
        assert_eq!(set_rgb(&mut ec, 0xffffff), Err(-5));
        assert_eq!((ec.r, ec.g, ec.b), (1, 2, 3));
        assert_eq!(ec.status, 0x01);
        ec.fail_w = 0x0767;
        ec.left = 1;
        assert_eq!(set_rgb(&mut ec, 0xff0000), Err(-117));
        assert_eq!((ec.r, ec.g, ec.b), (50, 0, 0));
        assert_eq!(ec.status, 0x01);
    }
}
