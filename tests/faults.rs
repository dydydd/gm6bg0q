use gm6bg0q::{control::Ec, power::reset_tdp};
fn idx(a: u16) -> usize {
    match a {
        0x740 => 0,
        0x727 => 1,
        0x783 => 2,
        0x784 => 3,
        0x785 => 4,
        _ => panic!("unexpected address {a:#x}"),
    }
}
struct FaultBus {
    registers: [u8; 6],
    writes: Vec<(u16, u8)>,
    fail_write: Option<(u16, bool)>,
    fail_read: Option<u16>,
    foreign: Option<u16>,
    fail_rollback: Option<u16>,
}
impl FaultBus {
    fn new() -> Self {
        Self {
            registers: [16, 0, 95, 95, 215, 0],
            writes: Vec::new(),
            fail_write: None,
            fail_read: None,
            foreign: None,
            fail_rollback: None,
        }
    }
}
impl Ec for FaultBus {
    fn read(&mut self, a: u16) -> Result<u8, i32> {
        let i = idx(a);
        if self.fail_read == Some(a) && self.registers[i] == 0 && self.writes.len() >= 3 {
            self.fail_read = None;
            return Err(-5);
        }
        if self.foreign == Some(a) && self.registers[i] == 0 && self.writes.len() >= 3 {
            self.foreign = None;
            self.registers[i] = 77;
            return Ok(77);
        }
        Ok(self.registers[i])
    }
    fn write(&mut self, a: u16, v: u8) -> Result<(), i32> {
        if matches!(self.fail_write, Some((fa, _)) if fa == a) {
            let (_, after) = self.fail_write.take().unwrap();
            if after {
                self.registers[idx(a)] = v;
                self.writes.push((a, v));
            }
            return Err(-5);
        }
        if self.fail_rollback == Some(a) && v != 0 {
            self.fail_rollback = None;
            return Err(-5);
        }
        self.registers[idx(a)] = v;
        self.writes.push((a, v));
        Ok(())
    }
}
#[test]
fn write_faults_restore_every_index() {
    for a in [0x783, 0x784, 0x785] {
        for after in [false, true] {
            let mut bus = FaultBus::new();
            bus.fail_write = Some((a, after));
            assert_eq!(reset_tdp(&mut bus), Err(-5));
            assert_eq!(&bus.registers[2..5], &[95, 95, 215]);
        }
    }
}
#[test]
fn verification_read_error_rolls_back() {
    let mut bus = FaultBus::new();
    bus.fail_read = Some(0x784);
    assert_eq!(reset_tdp(&mut bus), Err(-5));
    assert_eq!(&bus.registers[2..5], &[95, 95, 215]);
}
#[test]
fn failed_rollback_is_unconfirmed() {
    let mut bus = FaultBus::new();
    bus.fail_write = Some((0x785, true));
    bus.fail_rollback = Some(0x784);
    assert_eq!(reset_tdp(&mut bus), Err(-117));
    assert_eq!(&bus.registers[2..5], &[95, 0, 215]);
}
#[test]
fn foreign_verification_value_is_not_overwritten() {
    let mut bus = FaultBus::new();
    bus.foreign = Some(0x784);
    assert_eq!(reset_tdp(&mut bus), Err(-117));
    assert_eq!(&bus.registers[2..5], &[95, 77, 215]);
    assert!(!bus.writes.iter().any(|&(a, v)| a == 0x784 && v == 95));
}
#[test]
fn mixed_templates_do_not_write() {
    let mut bus = FaultBus::new();
    bus.registers[4] = 95;
    assert_eq!(reset_tdp(&mut bus), Err(-16));
    assert!(bus.writes.is_empty());
}
