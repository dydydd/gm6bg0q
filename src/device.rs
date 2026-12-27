use crate::{
    control::{self, Ec},
    lighting, monitor, power,
};

#[doc = "The complete allowlist for WMI writes."]
pub fn writable(address: u16) -> bool {
    matches!(address, 0x726 | 0x751 | 0x7a6 | 0x74e | 0x783..=0x785 | 0x78c | 0x767 | 0x769..=0x76b)
}

#[doc = "Read one of the numbered sysfs or hwmon channels."]
pub fn read(
    ec: &mut impl Ec,
    index: i32,
    mut ecrr: impl FnMut(u16) -> Result<u8, i32>,
) -> Result<i32, i32> {
    let value = match index {
        0 => match ec.read(0x751)? & 0xb0 {
            0xa0 => 0,
            0 => 1,
            0x10 => 2,
            _ => return Err(-61),
        },
        1 => (ec.read(0x751)? >> 6) & 1,
        2 => {
            if ec.read(0x78e)? & 8 == 0 {
                return Err(-95);
            }
            let profile = (ec.read(0x7a6)? >> 4) & 3;
            if profile == 3 {
                return Err(-61);
            }
            profile
        }
        3 => (ec.read(0x74e)? >> 4) & 1,
        4 => {
            let level = ec.read(0x78c)? >> 5;
            if level > 4 {
                return Err(-61);
            }
            level
        }
        7 => ec.read(0x751)?,
        8..=10 => ec.read(0x783 + (index - 8) as u16)?,
        11 => ec.read(0x1804)?,
        12 => ec.read(0x1809)?,
        13 | 14 => return monitor::temperature((index - 13) as u8, ecrr),
        15 | 16 => return monitor::rpm((index - 15) as u8, ecrr),
        17 => (ec.read(0x726)? >> 3) & 1,
        18 => (ec.read(0x767)? >> 4) & 1,
        // Independent ECRR check of the two WMI-controlled fan mode bytes.
        22 => return Ok(i32::from(u16::from_be_bytes([ecrr(0x7c5)?, ecrr(0x7c6)?]))),
        23 => return Ok(i32::from(u16::from_be_bytes([ecrr(0x461)?, ecrr(0x469)?]))),
        _ => return Err(-22),
    };
    Ok(i32::from(value))
}

#[doc = "Validate a numbered sysfs request and qualify the board before dispatch."]
pub fn write(ec: &mut impl Ec, index: i32, value: u32) -> Result<(), i32> {
    monitor::qualify(|address| ec.read(address))?;
    match index {
        0 if value <= 2 => control::set_mode(ec, value as u8),
        1 if value <= 1 => control::set_boost(ec, value == 1),
        2 if value <= 2 => control::set_charge(ec, value as u8),
        3 if value <= 1 => control::set_fn_lock(ec, value == 1),
        4 if value <= 4 => lighting::set_brightness(ec, value as u8),
        5 if value <= 0xffffff => lighting::set_rgb(ec, value),
        6 if value == 1 => power::reset_tdp(ec),
        17 if value <= 1 => control::set_ac_auto_boot(ec, value == 1),
        18 if value <= 1 => control::set_usb_powershare(ec, value == 1),
        _ => Err(-22),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        mode: u8,
        project: u8,
    }
    impl Ec for Fake {
        fn read(&mut self, address: u16) -> Result<u8, i32> {
            match address {
                0x751 => Ok(self.mode),
                0x740 => Ok(self.project),
                0x78e => Ok(0x6c),
                _ => panic!("unexpected read {address:x}"),
            }
        }
        fn write(&mut self, address: u16, value: u8) -> Result<(), i32> {
            assert_eq!(address, 0x751);
            self.mode = value;
            Ok(())
        }
    }
    #[test]
    fn bios_order_and_mode_bits() {
        let mut bus = Fake {
            mode: 0x51,
            project: 16,
        };
        for (mode, expected) in [(0, 0xe1), (1, 0x41), (2, 0x51)] {
            write(&mut bus, 0, mode).unwrap();
            assert_eq!(bus.mode, expected);
            assert_eq!(read(&mut bus, 0, |_| unreachable!()), Ok(mode as i32));
        }
    }
    #[test]
    fn reject_truncation_wrong_project_and_unsupported_commands() {
        let mut bus = Fake {
            mode: 0,
            project: 16,
        };
        for index in 0..=17 {
            assert_eq!(write(&mut bus, index, u32::MAX), Err(-22));
        }
        for address in [
            0x743, 0x744, 0x745, 0x746, 0x788, 0x7c4, 0x7d0, 0xf00, 0x1804,
        ] {
            assert!(!writable(address));
        }
        bus.project = 17;
        assert_eq!(write(&mut bus, 0, 2), Err(-19));
        assert_eq!(bus.mode, 0);
    }
}
