use std::collections::BTreeMap;

use gm6bg0q::control::Ec;
use gm6bg0q::device::{read, write};

struct MockEc {
    regs: BTreeMap<u16, u8>,
    writes: Vec<(u16, u8)>,
}

impl MockEc {
    fn new() -> Self {
        Self {
            regs: BTreeMap::new(),
            writes: Vec::new(),
        }
    }

    fn gated() -> Self {
        let mut ec = Self::new();
        ec.set(0x740, 16);
        ec.set(0x78e, 0x6c);
        ec
    }

    fn set(&mut self, addr: u16, value: u8) {
        self.regs.insert(addr, value);
    }

    fn peek(&self, addr: u16) -> u8 {
        self.regs.get(&addr).copied().unwrap_or(0)
    }
}

impl Ec for MockEc {
    fn read(&mut self, addr: u16) -> Result<u8, i32> {
        Ok(self.peek(addr))
    }

    fn write(&mut self, addr: u16, value: u8) -> Result<(), i32> {
        self.regs.insert(addr, value);
        self.writes.push((addr, value));
        Ok(())
    }
}

#[test]
fn mode_write_preserves_all_other_bits_for_every_byte_value() {
    let patterns = [(0u32, 0xa0u8), (1, 0x00), (2, 0x10)];

    for old in 0..=u8::MAX {
        for &(mode, pattern) in &patterns {
            let mut ec = MockEc::gated();
            ec.set(0x751, old);

            if !matches!(old & 0xb0, 0xa0 | 0x00 | 0x10) {
                assert!(write(&mut ec, 0, mode).is_err());
                assert!(ec.writes.is_empty());
                continue;
            }
            assert!(write(&mut ec, 0, mode).is_ok());
            assert_eq!(ec.peek(0x751), (old & !0xb0u8) | pattern);
            assert!(ec.writes.iter().all(|&(addr, _)| addr == 0x751));
            assert_eq!(ec.peek(0x740), 16);
            assert_eq!(ec.peek(0x78e), 0x6c);
        }
    }
}

#[test]
fn write_gate_rejects_bad_project_and_missing_bit6() {
    for (project, mode_reg) in [(0u8, 0x6cu8), (15, 0x6c), (16, 0x2c)] {
        let mut ec = MockEc::new();
        ec.set(0x740, project);
        ec.set(0x78e, mode_reg);
        ec.set(0x751, 0x55);

        assert!(write(&mut ec, 0, 0).is_err());
        assert!(ec.writes.is_empty());
        assert_eq!(ec.peek(0x751), 0x55);
    }
}

#[test]
fn bad_write_requests_fail_without_touching_registers() {
    let mut ec = MockEc::gated();

    for (index, value) in [(0i32, 3u32), (4, 5), (99, 0)] {
        assert!(write(&mut ec, index, value).is_err());
    }

    assert!(ec.writes.is_empty());
}

#[test]
fn charge_write_requires_support_signal() {
    let mut ec = MockEc::new();
    ec.set(0x740, 16);
    ec.set(0x78e, 0x64);
    ec.set(0x7a6, 0xcf);

    assert!(write(&mut ec, 2, 1).is_err());
    assert!(ec.writes.is_empty());
    assert_eq!(ec.peek(0x7a6), 0xcf);

    let mut supported = MockEc::gated();
    supported.set(0x7a6, 0xcf);
    assert!(write(&mut supported, 2, 1).is_ok());
    assert!(supported.writes.iter().all(|&(addr, _)| addr == 0x7a6));
}

#[test]
fn fn_and_brightness_writes_are_bit_accurate() {
    let mut ec = MockEc::gated();
    ec.set(0x74e, 0x0f);

    assert!(write(&mut ec, 3, 1).is_ok());
    assert_eq!(ec.peek(0x74e), 0x1f);

    assert!(write(&mut ec, 3, 0).is_ok());
    assert_eq!(ec.peek(0x74e), 0x0f);

    ec.writes.clear();
    assert!(write(&mut ec, 4, 4).is_ok());
    assert_eq!(ec.peek(0x78c), 0x90);
    assert!(ec.writes.iter().all(|&(addr, _)| addr == 0x78c));
}

#[test]
fn status_reads_decode_documented_fields() {
    let mut ec = MockEc::new();
    let no_sensor = |_: u16| -> Result<u8, i32> { Err(-1) };

    for (mode_reg, profile) in [(0xa0u8, 0i32), (0x00, 1), (0x10, 2)] {
        ec.set(0x751, mode_reg);
        assert_eq!(read(&mut ec, 0, no_sensor), Ok(profile));
    }

    ec.set(0x751, 0x40);
    assert_eq!(read(&mut ec, 1, no_sensor), Ok(1));
    ec.set(0x751, 0x00);
    assert_eq!(read(&mut ec, 1, no_sensor), Ok(0));

    ec.set(0x74e, 0x10);
    assert_eq!(read(&mut ec, 3, no_sensor), Ok(1));

    ec.set(0x78c, 0x88);
    assert_eq!(read(&mut ec, 4, no_sensor), Ok(4));
}

#[test]
fn raw_and_platform_read_indexes_map_to_registers() {
    let mut ec = MockEc::new();
    for (addr, value) in [
        (0x783, 11),
        (0x784, 22),
        (0x785, 44),
        (0x1804, 0x4a),
        (0x1809, 0x9b),
        (0x751, 0xdb),
    ] {
        ec.set(addr, value);
    }

    let no_sensor = |_: u16| -> Result<u8, i32> { Err(-1) };
    assert_eq!(read(&mut ec, 8, no_sensor), Ok(11));
    assert_eq!(read(&mut ec, 9, no_sensor), Ok(22));
    assert_eq!(read(&mut ec, 10, no_sensor), Ok(44));
    assert_eq!(read(&mut ec, 11, no_sensor), Ok(0x4a));
    assert_eq!(read(&mut ec, 12, no_sensor), Ok(0x9b));
    assert_eq!(read(&mut ec, 7, no_sensor), Ok(0xdb));
}

#[test]
fn sensor_reads_use_ecrr_without_using_ec_transport() {
    let mut ec = MockEc::gated();
    for (addr, value) in [
        (0x043e, 99),
        (0x044f, 98),
        (0x0464, 0xaa),
        (0x0465, 0xbb),
        (0x046c, 0xcc),
        (0x046d, 0xdd),
    ] {
        ec.set(addr, value);
    }

    let sensors = BTreeMap::from([
        (0x043eu16, 42u8),
        (0x044fu16, 37u8),
        (0x0464u16, 0x12u8),
        (0x0465u16, 0x34u8),
        (0x046cu16, 0x56u8),
        (0x046du16, 0x78u8),
    ]);

    let mut seen = Vec::new();
    let temp1 = read(&mut ec, 13, |addr| {
        seen.push(addr);
        sensors.get(&addr).copied().ok_or(-1)
    });
    assert_eq!(temp1, Ok(42_000));
    assert_eq!(seen, vec![0x043e]);

    seen.clear();
    let temp2 = read(&mut ec, 14, |addr| {
        seen.push(addr);
        sensors.get(&addr).copied().ok_or(-1)
    });
    assert_eq!(temp2, Ok(37_000));
    assert_eq!(seen, vec![0x044f]);

    seen.clear();
    let rpm1 = read(&mut ec, 15, |addr| {
        seen.push(addr);
        sensors.get(&addr).copied().ok_or(-1)
    });
    assert_eq!(rpm1, Ok(0x1234));
    assert_eq!(seen, vec![0x0464, 0x0465, 0x0464]);

    seen.clear();
    let rpm2 = read(&mut ec, 16, |addr| {
        seen.push(addr);
        sensors.get(&addr).copied().ok_or(-1)
    });
    assert_eq!(rpm2, Ok(0x5678));
    assert_eq!(seen, vec![0x046c, 0x046d, 0x046c]);

    assert!(ec.writes.is_empty());
}
