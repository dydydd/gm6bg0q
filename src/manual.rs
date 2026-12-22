use crate::control::Ec;

const ERR_INVAL: i32 = -22;
const ERR_BUSY: i32 = -16;
const ERR_IO: i32 = -5;
const ERR_UNCERTAIN: i32 = -117;

const ADDR_FULL_FAN: u16 = 0x751;
const FULL_FAN_BIT: u8 = 0x40;

const ADDR_TABLE_CTRL: u16 = 0x7c5;
const TABLE_CTRL_BIT: u8 = 0x80;
const ADDR_TABLE_ENABLE: u16 = 0x7c6;
const TABLE_ENABLE_BIT: u8 = 0x04;

const TABLE_BASE: u16 = 0xf00;
const TABLE_LEN: u16 = 96;
const BANK_LEN: u16 = 48;

const ADDR_CPU_REQUEST: u16 = 0x1804;
const ADDR_GPU_REQUEST: u16 = 0x1809;

fn staged_byte(request: u16, offset: u16) -> u8 {
    let (is_gpu, pos) = if offset < BANK_LEN {
        (false, offset)
    } else if offset < TABLE_LEN {
        (true, offset - BANK_LEN)
    } else {
        return 0;
    };
    if pos < 16 {
        if pos == 0 {
            if is_gpu { 120 } else { 115 }
        } else {
            (116 + pos) as u8
        }
    } else if pos < 32 {
        let entry = pos - 16;
        if entry == 0 { 0 } else { (115 + entry) as u8 }
    } else {
        let entry = pos - 32;
        if entry == 0 {
            if is_gpu {
                (request & 0xff) as u8
            } else {
                (request >> 8) as u8
            }
        } else {
            200
        }
    }
}

#[doc = "Own the legacy universal fan table between an active request and its cleanup."]
pub struct Manual {
    active: bool,
    request: u16,
    attempted: u16,
    ctrl_attempted: bool,
    enable_attempted: bool,
}

impl Default for Manual {
    fn default() -> Self {
        Self::new()
    }
}

impl Manual {
    #[doc = "Create an inactive owner with no staged request."]
    pub const fn new() -> Self {
        Self {
            active: false,
            request: 0,
            attempted: 0,
            ctrl_attempted: false,
            enable_attempted: false,
        }
    }

    #[doc = "Report whether this owner still owns a started or partially cleaned table."]
    pub fn active(&self) -> bool {
        self.active
    }

    fn wrote_any(&self) -> bool {
        self.attempted != 0 || self.ctrl_attempted || self.enable_attempted
    }

    fn reset(&mut self) {
        self.active = false;
        self.request = 0;
        self.attempted = 0;
        self.ctrl_attempted = false;
        self.enable_attempted = false;
    }

    fn check_idle(ec: &mut impl Ec) -> Result<(), i32> {
        let ctrl = ec.read(ADDR_TABLE_CTRL)?;
        if ctrl != 0 {
            return Err(ERR_BUSY);
        }
        let enable = ec.read(ADDR_TABLE_ENABLE)?;
        if enable & TABLE_ENABLE_BIT != 0 {
            return Err(ERR_UNCERTAIN);
        }
        if enable != 0 {
            return Err(ERR_BUSY);
        }
        if ec.read(ADDR_FULL_FAN)? & FULL_FAN_BIT != 0 {
            return Err(ERR_BUSY);
        }
        Ok(())
    }

    #[doc = "Apply packed CPU/GPU duty requests, or release with zero."]
    pub fn apply(&mut self, ec: &mut impl Ec, value: u32) -> Result<(), i32> {
        if value == 0 {
            if !self.active {
                return Ok(());
            }
            return if self.cleanup(ec).is_ok() {
                self.reset();
                Ok(())
            } else {
                Err(ERR_UNCERTAIN)
            };
        }

        let cpu = value >> 8;
        let gpu = value & 0xff;
        if value > 0xffff || !(50..=200).contains(&cpu) || !(50..=200).contains(&gpu) {
            return Err(ERR_INVAL);
        }
        if self.active {
            return Err(ERR_BUSY);
        }

        crate::monitor::qualify(|address| ec.read(address))?;
        if ec.read(ADDR_FULL_FAN)? & FULL_FAN_BIT != 0 {
            return Err(ERR_BUSY);
        }
        if ec.read(ADDR_TABLE_CTRL)? != 0 || ec.read(ADDR_TABLE_ENABLE)? != 0 {
            return Err(ERR_BUSY);
        }
        for offset in 0..TABLE_LEN {
            if ec.read(TABLE_BASE.saturating_add(offset))? != 0 {
                return Err(ERR_BUSY);
            }
        }
        Self::check_idle(ec)?;

        self.request = value as u16;
        match self.start(ec) {
            Ok(()) => {
                self.active = true;
                Ok(())
            }
            Err(error) => {
                if !self.wrote_any() {
                    self.reset();
                    return Err(error);
                }
                if self.cleanup(ec).is_ok() {
                    self.reset();
                    Err(error)
                } else {
                    self.active = true;
                    Err(ERR_UNCERTAIN)
                }
            }
        }
    }

    fn start(&mut self, ec: &mut impl Ec) -> Result<(), i32> {
        let cur5 = ec.read(ADDR_TABLE_CTRL)?;
        if cur5 != 0 {
            return Err(ERR_BUSY);
        }
        self.ctrl_attempted = true;
        ec.write(ADDR_TABLE_CTRL, TABLE_CTRL_BIT)?;
        if ec.read(ADDR_TABLE_CTRL)? & TABLE_CTRL_BIT == 0 {
            return Err(ERR_IO);
        }

        for offset in 0..TABLE_LEN {
            if ec.read(ADDR_TABLE_ENABLE)? & TABLE_ENABLE_BIT != 0 {
                return Err(ERR_UNCERTAIN);
            }
            let address = TABLE_BASE.saturating_add(offset);
            if ec.read(address)? != 0 {
                return Err(ERR_BUSY);
            }
            self.attempted = self.attempted.saturating_add(1);
            ec.write(address, staged_byte(self.request, offset))?;
        }
        for offset in 0..TABLE_LEN {
            let address = TABLE_BASE.saturating_add(offset);
            if ec.read(address)? != staged_byte(self.request, offset) {
                return Err(ERR_IO);
            }
        }

        let ctrl = ec.read(ADDR_TABLE_CTRL)?;
        if ctrl & TABLE_CTRL_BIT == 0 {
            return Err(ERR_IO);
        }
        if ctrl != TABLE_CTRL_BIT {
            return Err(ERR_BUSY);
        }
        let cur6 = ec.read(ADDR_TABLE_ENABLE)?;
        if cur6 & TABLE_ENABLE_BIT != 0 {
            return Err(ERR_UNCERTAIN);
        }
        if cur6 != 0 {
            return Err(ERR_BUSY);
        }
        if ec.read(ADDR_FULL_FAN)? & FULL_FAN_BIT != 0 {
            return Err(ERR_BUSY);
        }

        self.enable_attempted = true;
        ec.write(ADDR_TABLE_ENABLE, TABLE_ENABLE_BIT)?;
        if ec.read(ADDR_TABLE_ENABLE)? & TABLE_ENABLE_BIT == 0 {
            return Err(ERR_IO);
        }

        ec.write(ADDR_CPU_REQUEST, (self.request >> 8) as u8)?;
        ec.write(ADDR_GPU_REQUEST, (self.request & 0xff) as u8)?;
        Ok(())
    }

    fn cleanup(&mut self, ec: &mut impl Ec) -> Result<(), i32> {
        if !self.wrote_any() {
            return Ok(());
        }
        let mut failed = false;

        match ec.read(ADDR_TABLE_ENABLE) {
            Ok(cur6) => {
                if cur6 & TABLE_ENABLE_BIT != 0 {
                    if !self.enable_attempted {
                        return Err(ERR_UNCERTAIN);
                    }
                    if ec
                        .write(ADDR_TABLE_ENABLE, cur6 & !TABLE_ENABLE_BIT)
                        .is_err()
                    {
                        failed = true;
                    }
                }
                match ec.read(ADDR_TABLE_ENABLE) {
                    Ok(value) if value & TABLE_ENABLE_BIT == 0 => {
                        self.enable_attempted = false;
                    }
                    _ => return Err(ERR_UNCERTAIN),
                }
            }
            Err(_) => return Err(ERR_UNCERTAIN),
        }

        let limit = self.attempted.min(TABLE_LEN);
        for offset in 0..limit {
            let address = TABLE_BASE.saturating_add(offset);
            let ours = staged_byte(self.request, offset);
            let current = match ec.read(address) {
                Ok(value) => value,
                Err(_) => {
                    failed = true;
                    continue;
                }
            };
            if current == 0 {
                continue;
            }
            if current != ours {
                failed = true;
                continue;
            }
            match ec.read(ADDR_TABLE_ENABLE) {
                Ok(value) if value & TABLE_ENABLE_BIT == 0 => {}
                _ => {
                    failed = true;
                    continue;
                }
            }
            if ec.write(address, 0).is_err() {
                failed = true;
            }
            if ec.read(address) != Ok(0) {
                failed = true;
            }
        }

        if self.ctrl_attempted {
            match ec.read(ADDR_TABLE_CTRL) {
                Ok(cur5) => {
                    if cur5 & TABLE_CTRL_BIT != 0 {
                        match ec.read(ADDR_TABLE_ENABLE) {
                            Ok(value) if value & TABLE_ENABLE_BIT == 0 => {
                                if ec.write(ADDR_TABLE_CTRL, cur5 & !TABLE_CTRL_BIT).is_err() {
                                    failed = true;
                                }
                            }
                            _ => failed = true,
                        }
                    }
                    match ec.read(ADDR_TABLE_CTRL) {
                        Ok(value) if value & TABLE_CTRL_BIT == 0 => {
                            self.ctrl_attempted = false;
                        }
                        _ => failed = true,
                    }
                }
                Err(_) => failed = true,
            }
        }

        if failed { Err(ERR_UNCERTAIN) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, VecDeque};

    struct MockEc {
        regs: BTreeMap<u16, u8>,
        writes: Vec<(u16, u8)>,
        attempts: usize,
        fail_write: Option<(usize, i32, bool)>,
        fail_read: Option<(u16, i32)>,
        mutation: Option<(u16, usize, u16, u8)>,
        read_counts: BTreeMap<u16, usize>,
        read_script: BTreeMap<(u16, usize), VecDeque<Result<u8, i32>>>,
    }

    impl MockEc {
        fn new() -> Self {
            let mut regs = BTreeMap::new();
            regs.insert(0x740, 0x10);
            regs.insert(0x78e, 0x40);
            regs.insert(0x751, 0x01);
            Self {
                regs,
                writes: Vec::new(),
                attempts: 0,
                fail_write: None,
                fail_read: None,
                mutation: None,
                read_counts: BTreeMap::new(),
                read_script: BTreeMap::new(),
            }
        }

        fn reg(&self, address: u16) -> u8 {
            self.regs.get(&address).copied().unwrap_or(0)
        }

        fn set(&mut self, address: u16, value: u8) {
            self.regs.insert(address, value);
        }

        fn script_read(&mut self, address: u16, occurrence: usize, result: Result<u8, i32>) {
            self.read_script
                .entry((address, occurrence))
                .or_default()
                .push_back(result);
        }

        fn mutate_on_read(&mut self, trigger: u16, occurrence: usize, target: u16, value: u8) {
            self.mutation = Some((trigger, occurrence, target, value));
        }

        fn table_is_zero(&self) -> bool {
            (0..TABLE_LEN).all(|offset| self.reg(TABLE_BASE + offset) == 0)
        }

        fn position_of_last_write(&self, address: u16, value: u8) -> Option<usize> {
            self.writes
                .iter()
                .rposition(|&(addr, val)| addr == address && val == value)
        }
    }

    impl Ec for MockEc {
        fn read(&mut self, address: u16) -> Result<u8, i32> {
            let count = self.read_counts.entry(address).or_insert(0);
            *count += 1;
            let occurrence = *count;
            if let Some((failed_addr, error)) = self.fail_read
                && failed_addr == address
            {
                return Err(error);
            }
            if let Some((trigger, at, target, value)) = self.mutation
                && trigger == address
                && at == occurrence
            {
                self.mutation = None;
                self.regs.insert(target, value);
            }
            if let Some(result) = self
                .read_script
                .get_mut(&(address, occurrence))
                .and_then(VecDeque::pop_front)
            {
                return result;
            }
            Ok(self.reg(address))
        }

        fn write(&mut self, address: u16, value: u8) -> Result<(), i32> {
            self.attempts += 1;
            if let Some((call, error, accepted)) = self.fail_write
                && call == self.attempts
            {
                self.fail_write = None;
                if accepted {
                    self.writes.push((address, value));
                    self.regs.insert(address, value);
                }
                return Err(error);
            }
            self.writes.push((address, value));
            self.regs.insert(address, value);
            Ok(())
        }
    }

    #[test]
    fn roundtrip_stages_and_cleans_up() {
        let mut ec = MockEc::new();
        ec.set(0x1804, 0x11);
        ec.set(0x1809, 0x22);
        let mut manual = Manual::new();
        assert!(!manual.active());

        assert_eq!(manual.apply(&mut ec, 0x5078), Ok(()));
        assert!(manual.active());
        assert_eq!(ec.reg(0x7c5), 0x80);
        assert_eq!(ec.reg(0x7c6), 0x04);
        assert_eq!(ec.reg(0x1804), 80);
        assert_eq!(ec.reg(0x1809), 120);

        assert_eq!(ec.reg(0xf00), 115);
        assert_eq!(ec.reg(0xf01), 117);
        assert_eq!(ec.reg(0xf0f), 131);
        assert_eq!(ec.reg(0xf10), 0);
        assert_eq!(ec.reg(0xf11), 116);
        assert_eq!(ec.reg(0xf1f), 130);
        assert_eq!(ec.reg(0xf20), 80);
        assert_eq!(ec.reg(0xf21), 200);
        assert_eq!(ec.reg(0xf2f), 200);
        assert_eq!(ec.reg(0xf30), 120);
        assert_eq!(ec.reg(0xf31), 117);
        assert_eq!(ec.reg(0xf40), 0);
        assert_eq!(ec.reg(0xf41), 116);
        assert_eq!(ec.reg(0xf50), 120);
        assert_eq!(ec.reg(0xf51), 200);
        assert_eq!(ec.reg(0xf5f), 200);

        ec.set(0x7c5, 0x92);
        ec.set(0x7c6, 0x05);
        assert_eq!(manual.apply(&mut ec, 0), Ok(()));
        assert!(!manual.active());
        assert_eq!(ec.reg(0x7c5), 0x12);
        assert_eq!(ec.reg(0x7c6), 0x01);
        assert!(ec.table_is_zero());
        assert_eq!(ec.reg(0x1804), 80);
        assert_eq!(ec.reg(0x1809), 120);
        assert!(!ec.writes.iter().any(|&(addr, _)| addr == ADDR_FULL_FAN));
        assert!(
            !ec.writes
                .iter()
                .any(
                    |&(addr, val)| (addr == ADDR_CPU_REQUEST || addr == ADDR_GPU_REQUEST)
                        && val == 0
                )
        );
        let disable = ec.position_of_last_write(0x7c6, 0x01).unwrap();
        let restore = ec
            .writes
            .iter()
            .enumerate()
            .skip(disable + 1)
            .find(|&(_, &(addr, val))| {
                (TABLE_BASE..TABLE_BASE + TABLE_LEN).contains(&addr) && val == 0
            })
            .map(|(index, _)| index)
            .unwrap();
        assert!(disable < restore);

        let writes = ec.writes.len();
        assert_eq!(manual.apply(&mut ec, 0), Ok(()));
        assert_eq!(ec.writes.len(), writes);
    }

    #[test]
    fn rejects_invalid_busy_and_bad_state() {
        let mut ec = MockEc::new();
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0), Ok(()));
        for value in [0x0032_0031, 0x00c9_00c8, 0x0001_0000, 0xffff_ffff] {
            assert_eq!(manual.apply(&mut ec, value), Err(ERR_INVAL));
        }
        assert!(ec.writes.is_empty());

        ec.set(0x740, 0x11);
        assert_eq!(manual.apply(&mut ec, 0x5050), Err(-19));
        ec.set(0x740, 0x10);
        ec.set(0x78e, 0x00);
        assert_eq!(manual.apply(&mut ec, 0x5050), Err(-19));
        ec.set(0x78e, 0x40);
        assert!(ec.writes.is_empty());

        for (address, value) in [(0x751, 0x41), (0x7c5, 0x01), (0x7c6, 0x04), (0x7c6, 0x01)] {
            let mut bad = MockEc::new();
            bad.set(address, value);
            let full_fan = bad.reg(0x751);
            assert_eq!(manual.apply(&mut bad, 0x5050), Err(ERR_BUSY));
            assert!(bad.writes.is_empty());
            assert_eq!(bad.reg(0x751), full_fan);
        }
        let mut nonempty = MockEc::new();
        nonempty.set(0xf5f, 1);
        assert_eq!(manual.apply(&mut nonempty, 0x5050), Err(ERR_BUSY));
        assert!(nonempty.writes.is_empty());

        assert_eq!(manual.apply(&mut ec, 0x5050), Ok(()));
        let writes = ec.writes.len();
        assert_eq!(manual.apply(&mut ec, 0x6464), Err(ERR_BUSY));
        assert_eq!(ec.writes.len(), writes);
        assert_eq!(manual.apply(&mut ec, 0), Ok(()));
        assert!(ec.table_is_zero());
    }

    #[test]
    fn failed_writes_disable_first_then_restore() {
        let mut ec = MockEc::new();
        ec.fail_write = Some((98, -5, true));
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Err(-5));
        assert!(!manual.active());
        assert!(ec.table_is_zero());
        assert_eq!(ec.reg(0x7c5), 0);
        assert_eq!(ec.reg(0x7c6), 0);
        let enable = ec.position_of_last_write(0x7c6, 0x04).unwrap();
        let disable = ec.position_of_last_write(0x7c6, 0x00).unwrap();
        assert!(enable < disable);
        let restore = ec
            .writes
            .iter()
            .enumerate()
            .skip(disable + 1)
            .find(|&(_, &(addr, val))| {
                (TABLE_BASE..TABLE_BASE + TABLE_LEN).contains(&addr) && val == 0
            })
            .map(|(index, _)| index)
            .unwrap();
        assert!(disable < restore);

        let mut ec = MockEc::new();
        ec.fail_write = Some((10, -5, true));
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Err(-5));
        assert!(!manual.active());
        assert!(ec.table_is_zero());
        assert_eq!(ec.reg(0x7c5), 0);
        assert_eq!(ec.reg(0x7c6), 0);
        assert_eq!(ec.reg(0x1804), 0);
        assert_eq!(ec.reg(0x1809), 0);

        let mut ec = MockEc::new();
        ec.fail_write = Some((100, -5, true));
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Err(-5));
        assert!(!manual.active());
        assert!(ec.table_is_zero());
        assert_eq!(ec.reg(0x7c5), 0);
        assert_eq!(ec.reg(0x7c6), 0);
        assert_eq!(ec.reg(0x1804), 80);
        assert_eq!(ec.reg(0x1809), 120);

        let mut ec = MockEc::new();
        ec.script_read(0xf00, 3, Ok(0));
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Err(-5));
        assert!(!manual.active());
        assert!(ec.table_is_zero());
        assert_eq!(ec.reg(0x7c5), 0);
        assert_eq!(ec.reg(0x7c6), 0);
    }

    #[test]
    fn failed_cleanup_retains_ownership_and_preserves_foreign_data() {
        let mut ec = MockEc::new();
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Ok(()));

        ec.set(0xf00, 0x99);
        assert_eq!(manual.apply(&mut ec, 0), Err(ERR_UNCERTAIN));
        assert!(manual.active());
        assert_eq!(ec.reg(0xf00), 0x99);
        assert_eq!(ec.reg(0x7c6), 0);
        assert_eq!(ec.reg(0x7c5), 0);
        assert_eq!(ec.reg(0xf30), 0);
        assert_eq!(ec.reg(0xf5f), 0);

        ec.set(0xf00, 0);
        assert_eq!(manual.apply(&mut ec, 0), Ok(()));
        assert!(!manual.active());
        assert!(ec.table_is_zero());

        let mut ec = MockEc::new();
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Ok(()));
        ec.fail_write = Some((ec.attempts + 1, -5, false));
        assert_eq!(manual.apply(&mut ec, 0), Err(ERR_UNCERTAIN));
        assert!(manual.active());
        assert_eq!(ec.reg(0x7c6), 0x04);
        assert_eq!(ec.reg(0xf00), 115);
        assert_eq!(manual.apply(&mut ec, 0), Ok(()));
        assert!(!manual.active());
        assert!(ec.table_is_zero());
        assert_eq!(ec.reg(0x7c6), 0);
        assert_eq!(ec.reg(0x7c5), 0);

        let mut ec = MockEc::new();
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Ok(()));
        ec.fail_read = Some((0x7c6, -5));
        assert_eq!(manual.apply(&mut ec, 0), Err(ERR_UNCERTAIN));
        assert!(manual.active());
        assert_eq!(ec.reg(0x7c6), 0x04);
        assert_eq!(ec.reg(0xf00), 115);
        ec.fail_read = None;
        assert_eq!(manual.apply(&mut ec, 0), Ok(()));
        assert!(!manual.active());
        assert!(ec.table_is_zero());
        assert_eq!(ec.reg(0x7c5), 0);
        assert_eq!(ec.reg(0x7c6), 0);
    }

    #[test]
    fn takeover_enable_after_scan_fails_without_writes_or_clearing() {
        let mut ec = MockEc::new();
        ec.mutate_on_read(0x7c6, 2, 0x7c6, 0x04);
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Err(ERR_UNCERTAIN));
        assert!(!manual.active());
        assert!(ec.writes.is_empty());
        assert_eq!(ec.reg(0x7c6), 0x04);
        assert_eq!(ec.reg(0x7c5), 0);
        assert!(ec.table_is_zero());
    }

    #[test]
    fn takeover_enable_before_staging_keeps_foreign_enable_and_retries() {
        let mut ec = MockEc::new();
        ec.mutate_on_read(0x7c6, 3, 0x7c6, 0x04);
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Err(ERR_UNCERTAIN));
        assert!(manual.active());
        assert_eq!(ec.writes, [(ADDR_TABLE_CTRL, TABLE_CTRL_BIT)]);
        assert_eq!(ec.reg(0x7c6), 0x04);
        assert_eq!(ec.reg(0x7c5), TABLE_CTRL_BIT);
        assert!(ec.table_is_zero());

        ec.set(0x7c6, 0);
        assert_eq!(manual.apply(&mut ec, 0), Ok(()));
        assert!(!manual.active());
        assert_eq!(ec.reg(0x7c5), 0);
        assert_eq!(ec.reg(0x7c6), 0);
    }

    #[test]
    fn takeover_enable_mid_staging_preserves_live_table_and_retries() {
        let mut ec = MockEc::new();
        ec.mutate_on_read(0x7c6, 4, 0x7c6, 0x04);
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Err(ERR_UNCERTAIN));
        assert!(manual.active());
        assert_eq!(ec.reg(0x7c6), 0x04);
        assert_eq!(ec.reg(0xf00), 115);
        assert_eq!(ec.reg(0xf01), 0);
        assert_eq!(ec.reg(0x7c5), TABLE_CTRL_BIT);

        ec.set(0x7c6, 0);
        assert_eq!(manual.apply(&mut ec, 0), Ok(()));
        assert!(!manual.active());
        assert_eq!(ec.reg(0x7c5), 0);
        assert_eq!(ec.reg(0x7c6), 0);
        assert!(ec.table_is_zero());
    }

    #[test]
    fn newly_nonzero_byte_is_not_overwritten_and_rollback_stops_at_attempted() {
        let mut ec = MockEc::new();
        ec.mutate_on_read(0xf01, 2, 0xf01, 0x77);
        let mut manual = Manual::new();
        assert_eq!(manual.apply(&mut ec, 0x5078), Err(ERR_BUSY));
        assert!(!manual.active());
        assert_eq!(ec.reg(0xf00), 0);
        assert_eq!(ec.reg(0xf01), 0x77);
        assert_eq!(ec.reg(0x7c5), 0);
        assert_eq!(ec.reg(0x7c6), 0);
    }
}
