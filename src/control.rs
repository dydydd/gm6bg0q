#[doc = "Serialized one-byte EC bus returning negative Linux errno on failure."]
pub trait Ec {
    #[doc = "Read a register."]
    fn read(&mut self, addr: u16) -> Result<u8, i32>;
    #[doc = "Issue one write. An error may occur after the EC accepted it."]
    fn write(&mut self, addr: u16, value: u8) -> Result<(), i32>;
    /// Report a readback mismatch before another poll or rollback.
    fn mismatch(&mut self, _addr: u16, _expected: u8, _actual: u8) {}
}

const ERR_INVAL: i32 = -22;
const ERR_NOTSUPP: i32 = -95;
const ERR_UNCERTAIN: i32 = -117;

const ADDR_MODE: u16 = 0x751;
const MODE_MASK: u8 = 0xb0;
const BOOST_MASK: u8 = 0x40;
const CHARGE_ADDR: u16 = 0x7a6;
const CHARGE_MASK: u8 = 0x30;
const CHARGE_SUPPORT_ADDR: u16 = 0x78e;
const CHARGE_SUPPORT_BIT: u8 = 0x08;
const FN_LOCK_ADDR: u16 = 0x74e;
const FN_LOCK_MASK: u8 = 0x10;

fn valid_mode_field(value: u8) -> bool {
    matches!(value, 0x00 | 0x10 | 0xa0)
}

fn always_valid(_value: u8) -> bool {
    true
}

fn update_field(
    ec: &mut impl Ec,
    addr: u16,
    mask: u8,
    value: u8,
    validate: impl FnOnce(u8) -> bool,
) -> Result<(), i32> {
    let original = ec.read(addr)?;
    let orig = original & mask;
    if !validate(original) {
        return Err(ERR_INVAL);
    }
    let want = value & mask;
    if orig == want {
        return Ok(());
    }
    let target = (original & !mask) | want;
    let write_result = ec.write(addr, target);
    let current = match ec.read(addr) {
        Ok(v) => v,
        Err(_) => return Err(ERR_UNCERTAIN),
    };
    if current == target && write_result.is_ok() {
        return Ok(());
    }
    if current == original {
        return Err(write_result.err().unwrap_or(-5));
    }
    if current != target {
        return Err(ERR_UNCERTAIN);
    }
    if ec.write(addr, original).is_err() || ec.read(addr) != Ok(original) {
        return Err(ERR_UNCERTAIN);
    }
    write_result
}

#[doc = "Select a BIOS profile, keeping full-fan and other flags."]
pub fn set_mode(ec: &mut impl Ec, mode: u8) -> Result<(), i32> {
    let value = match mode {
        0 => 0xa0,
        1 => 0x00,
        2 => 0x10,
        _ => return Err(ERR_INVAL),
    };
    update_field(ec, ADDR_MODE, MODE_MASK, value, |old| {
        valid_mode_field(old & MODE_MASK)
    })
}

#[doc = "Set or clear the full-fan bit."]
pub fn set_boost(ec: &mut impl Ec, enable: bool) -> Result<(), i32> {
    let value = if enable { BOOST_MASK } else { 0x00 };
    update_field(ec, ADDR_MODE, BOOST_MASK, value, always_valid)
}

#[doc = "Select a supported charge policy."]
pub fn set_charge(ec: &mut impl Ec, profile: u8) -> Result<(), i32> {
    let value = match profile {
        0 => 0x00,
        1 => 0x10,
        2 => 0x20,
        _ => return Err(ERR_INVAL),
    };
    let support = ec.read(CHARGE_SUPPORT_ADDR)?;
    if (support & CHARGE_SUPPORT_BIT) == 0 {
        return Err(ERR_NOTSUPP);
    }
    update_field(ec, CHARGE_ADDR, CHARGE_MASK, value, |old| {
        old & CHARGE_MASK != CHARGE_MASK
    })
}

#[doc = "Update the Fn lock bit."]
pub fn set_fn_lock(ec: &mut impl Ec, enabled: bool) -> Result<(), i32> {
    let value = if enabled { FN_LOCK_MASK } else { 0x00 };
    update_field(ec, FN_LOCK_ADDR, FN_LOCK_MASK, value, always_valid)
}

#[doc = "Select automatic startup on AC attach."]
pub fn set_ac_auto_boot(ec: &mut impl Ec, enabled: bool) -> Result<(), i32> {
    update_field(ec, 0x726, 8, u8::from(enabled) << 3, always_valid)
}

#[doc = "Leave the shared RGB apply strobe untouched while a request is pending."]
pub fn set_usb_powershare(ec: &mut impl Ec, enabled: bool) -> Result<(), i32> {
    update_field(ec, 0x767, 0x10, u8::from(enabled) << 4, |old| {
        old & 0x20 == 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, VecDeque};

    #[test]
    fn ac_and_usb_preserve_other_bits() {
        let mut ec = MockEc::new(&[(0x726, 0xf7), (0x767, 0x81), (0x78e, 0x6c), (0x7a6, 0xf1)]);
        set_ac_auto_boot(&mut ec, true).unwrap();
        set_usb_powershare(&mut ec, true).unwrap();
        assert_eq!(ec.reg(0x726), 0xff);
        assert_eq!(ec.reg(0x767), 0x91);
        ec.set_reg(0x767, 0xb1);
        assert!(set_usb_powershare(&mut ec, false).is_err());
        assert!(set_charge(&mut ec, 1).is_err());
        assert_eq!(ec.write_count(), 2);
    }

    struct MockEc {
        regs: BTreeMap<u16, u8>,
        writes: Vec<(u16, u8)>,
        scripted_reads: VecDeque<Result<u8, i32>>,
        fail_write_call: Option<(usize, i32)>,
    }

    impl MockEc {
        fn new(initial: &[(u16, u8)]) -> Self {
            Self {
                regs: initial.iter().copied().collect(),
                writes: Vec::new(),
                scripted_reads: VecDeque::new(),
                fail_write_call: None,
            }
        }

        fn reg(&self, addr: u16) -> u8 {
            self.regs.get(&addr).copied().unwrap_or(0)
        }

        fn set_reg(&mut self, addr: u16, value: u8) {
            self.regs.insert(addr, value);
        }

        fn write_count(&self) -> usize {
            self.writes.len()
        }

        fn script_read(&mut self, result: Result<u8, i32>) {
            self.scripted_reads.push_back(result);
        }
    }

    impl Ec for MockEc {
        fn read(&mut self, addr: u16) -> Result<u8, i32> {
            if let Some(result) = self.scripted_reads.pop_front() {
                return result;
            }
            Ok(self.reg(addr))
        }

        fn write(&mut self, addr: u16, value: u8) -> Result<(), i32> {
            let call = self.writes.len() + 1;
            if let Some((fail_at, err)) = self.fail_write_call
                && call == fail_at
            {
                return Err(err);
            }
            self.writes.push((addr, value));
            self.regs.insert(addr, value);
            Ok(())
        }
    }

    #[test]
    fn mode_maps_preserves_and_skips() {
        let mut ec = MockEc::new(&[(0x751, 0x05)]);
        assert_eq!(set_mode(&mut ec, 2), Ok(()));
        assert_eq!(ec.reg(0x751), 0x15);
        assert_eq!(ec.write_count(), 1);
        assert_eq!(set_mode(&mut ec, 2), Ok(()));
        assert_eq!(ec.write_count(), 1);
        assert_eq!(set_mode(&mut ec, 0), Ok(()));
        assert_eq!(ec.reg(0x751), 0xa5);
        assert_eq!(set_mode(&mut ec, 1), Ok(()));
        assert_eq!(ec.reg(0x751), 0x05);
        assert_eq!(set_mode(&mut ec, 3), Err(-22));
        assert_eq!(set_mode(&mut ec, 9), Err(-22));
        assert_eq!(ec.write_count(), 3);
    }

    #[test]
    fn rejects_unknown_mode_and_bad_request() {
        let mut ec = MockEc::new(&[(0x751, 0x30)]);
        assert_eq!(set_mode(&mut ec, 0), Err(-22));
        assert_eq!(ec.write_count(), 0);
        assert_eq!(ec.reg(0x751), 0x30);
    }

    #[test]
    fn boost_and_fn_lock_bits() {
        let mut ec = MockEc::new(&[(0x751, 0xa5), (0x74e, 0xeb)]);
        assert_eq!(set_boost(&mut ec, true), Ok(()));
        assert_eq!(ec.reg(0x751), 0xe5);
        assert_eq!(set_boost(&mut ec, true), Ok(()));
        assert_eq!(set_boost(&mut ec, false), Ok(()));
        assert_eq!(ec.reg(0x751), 0xa5);
        assert_eq!(set_fn_lock(&mut ec, true), Ok(()));
        assert_eq!(ec.reg(0x74e), 0xfb);
        assert_eq!(set_fn_lock(&mut ec, true), Ok(()));
        assert_eq!(set_fn_lock(&mut ec, false), Ok(()));
        assert_eq!(ec.reg(0x74e), 0xeb);
        assert_eq!(ec.write_count(), 4);
    }

    #[test]
    fn charge_feature_gate_and_profile() {
        let mut ec = MockEc::new(&[(0x78e, 0x00), (0x7a6, 0x0d)]);
        assert_eq!(set_charge(&mut ec, 3), Err(-22));
        assert_eq!(set_charge(&mut ec, 1), Err(-95));
        assert_eq!(ec.write_count(), 0);
        ec.set_reg(0x78e, 0x08);
        assert_eq!(set_charge(&mut ec, 1), Ok(()));
        assert_eq!(ec.reg(0x7a6), 0x1d);
        assert_eq!(set_charge(&mut ec, 1), Ok(()));
        assert_eq!(ec.write_count(), 1);
        assert_eq!(set_charge(&mut ec, 2), Ok(()));
        assert_eq!(ec.reg(0x7a6), 0x2d);
        assert_eq!(set_charge(&mut ec, 0), Ok(()));
        assert_eq!(ec.reg(0x7a6), 0x0d);
        assert_eq!(ec.write_count(), 3);
    }

    #[test]
    fn third_party_change_is_not_rolled_back() {
        let mut ec = MockEc::new(&[(0x751, 0x05)]);
        ec.script_read(Ok(0x05));
        ec.script_read(Ok(0xa9));
        assert_eq!(set_mode(&mut ec, 2), Err(-117));
        assert_eq!(ec.writes, [(0x751, 0x15)]);
    }

    #[test]
    fn readback_failures_and_rollback_failure() {
        let mut ec = MockEc::new(&[(0x751, 0x05)]);
        ec.script_read(Ok(0x05));
        ec.script_read(Err(-5));
        assert_eq!(set_mode(&mut ec, 2), Err(-117));
        assert_eq!(ec.write_count(), 1);

        let mut ec2 = MockEc::new(&[(0x751, 0x05)]);
        ec2.script_read(Ok(0x05));
        ec2.script_read(Ok(0x15));
        ec2.fail_write_call = Some((1, -5));
        assert_eq!(set_mode(&mut ec2, 2), Err(-117));

        let mut ec3 = MockEc::new(&[(0x751, 0x05)]);
        ec3.script_read(Ok(0x05));
        ec3.script_read(Ok(0x45));
        assert_eq!(set_mode(&mut ec3, 2), Err(-117));
        assert_eq!(ec3.write_count(), 1);
    }

    #[test]
    fn write_and_initial_read_errors() {
        let mut ec = MockEc::new(&[(0x74e, 0x01)]);
        ec.fail_write_call = Some((1, -5));
        assert_eq!(set_fn_lock(&mut ec, true), Err(-5));
        assert_eq!(ec.write_count(), 0);
        assert_eq!(ec.reg(0x74e), 0x01);

        let mut ec2 = MockEc::new(&[(0x74e, 0x01)]);
        ec2.script_read(Err(-19));
        assert_eq!(set_fn_lock(&mut ec2, true), Err(-19));
        assert_eq!(ec2.write_count(), 0);
    }
}
