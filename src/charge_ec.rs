use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    thread,
    time::Duration,
};

const CALL: &str = "/proc/acpi/call";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Snapshot {
    project: u8,
    charge_verify: u8,
    cglm: u8,
    design: u16,
    full: u16,
    isdb: u8,
    cycles: u16,
}

fn allowed(addr: u16) -> bool {
    matches!(
        addr,
        0x740 | 0x7a6 | 0x7b9 | 0x402 | 0x403 | 0x404 | 0x405 | 0x497 | 0x4a6 | 0x4a7
    )
}

fn request(addr: u16) -> io::Result<String> {
    if !allowed(addr) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "拒绝非白名单 EC 地址",
        ));
    }
    Ok(format!("\\_SB.INOU.ECRR 0x{addr:04x}"))
}

fn parse_reply(bytes: &[u8]) -> io::Result<u8> {
    let rest = bytes
        .strip_prefix(b"0x")
        .ok_or_else(|| io::Error::other("ACPI 返回格式异常"))?;
    let mut digits = 0;
    let mut value = 0u8;
    let mut index = 0;
    while index < rest.len() && digits < 2 {
        let digit = match rest[index] {
            b'0'..=b'9' => rest[index] - b'0',
            b'a'..=b'f' => rest[index] - b'a' + 10,
            b'A'..=b'F' => rest[index] - b'A' + 10,
            _ => break,
        };
        value = value * 16 + digit;
        digits += 1;
        index += 1;
    }
    if digits == 0 || !rest[index..].iter().all(|&b| b == 0 || b == b'\n') {
        return Err(io::Error::other("ACPI 返回格式异常"));
    }
    Ok(value)
}

fn acpi(addr: u16) -> io::Result<u8> {
    let req = request(addr)?;
    let mut call = File::options().write(true).open(CALL)?;
    if call.write(req.as_bytes())? != req.len() {
        return Err(io::Error::other("ACPI 请求写入不完整"));
    }
    thread::sleep(Duration::from_millis(12));
    let mut buf = [0u8; 64];
    let n = File::open(CALL)?.read(&mut buf)?;
    parse_reply(&buf[..n])
}

fn pass(mut read: impl FnMut(u16) -> io::Result<u8>) -> io::Result<Snapshot> {
    let project = read(0x740)?;
    if project != 16 {
        return Err(io::Error::other("EC 项目标识不符"));
    }
    let charge_verify = (read(0x7a6)? >> 4) & 0b11;
    let cglm = read(0x7b9)? & 0x7f;
    let design = u16::from_le_bytes([read(0x402)?, read(0x403)?]);
    let full = u16::from_le_bytes([read(0x404)?, read(0x405)?]);
    let isdb = read(0x497)? & 1;
    let cycles = u16::from_le_bytes([read(0x4a6)?, read(0x4a7)?]);
    Ok(Snapshot {
        project,
        charge_verify,
        cglm,
        design,
        full,
        isdb,
        cycles,
    })
}

fn merge(first: Snapshot, second: Snapshot) -> io::Result<Snapshot> {
    if first != second {
        return Err(io::Error::other("两次 EC 诊断快照不一致"));
    }
    Ok(first)
}

pub fn report() -> io::Result<()> {
    let dev = super::discover(Path::new("/sys/bus/wmi/devices"))?;
    let before = super::number(&dev, "charge")?;
    if before > 2 {
        return Err(io::Error::other("EC charge 状态未知"));
    }
    let guard = File::open(CALL).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("无法打开 {CALL}，需要 acpi_call 及相应权限：{e}"),
        )
    })?;
    guard
        .try_lock()
        .map_err(|e| io::Error::other(format!("ACPI 锁不可用: {e}")))?;
    let first = pass(acpi)?;
    let second = pass(acpi)?;
    let snap = merge(first, second)?;
    let after_dev = super::discover(Path::new("/sys/bus/wmi/devices"))?;
    let after = super::number(&after_dev, "charge")?;
    if after > 2 || after_dev != dev || after != before || u32::from(snap.charge_verify) != before {
        return Err(io::Error::other("EC 状态在诊断读取期间变化"));
    }
    super::line(format_args!(
        "EC 诊断字段: project={} charge_verify={} CGLM={} design={}mAh full={}mAh ISDB={} cycles={} (sysfs charge={})",
        snap.project,
        snap.charge_verify,
        snap.cglm,
        snap.design,
        snap.full,
        snap.isdb,
        snap.cycles,
        before
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_malformed_acpi_output() {
        let bad: &[&[u8]] = &[
            b"", b"0x", b"0x100", b" 0x10", b"0x10 ", b"0X10", b"0x10abc", b"0x1g", b"0x-1",
            b"0x10\r", b"0x10\nx",
        ];
        for bytes in bad {
            assert!(parse_reply(bytes).is_err(), "{bytes:?}");
        }
        assert_eq!(parse_reply(b"0x0").unwrap(), 0);
        assert_eq!(parse_reply(b"0xFF").unwrap(), 255);
        assert_eq!(parse_reply(b"0x1a\0\n").unwrap(), 0x1a);
    }

    #[test]
    fn whitelist_and_single_request() {
        assert_eq!(request(0x740).unwrap(), "\\_SB.INOU.ECRR 0x0740");
        for addr in [0x7d0, 0x741, 0x406, 0x4a8, 0x000] {
            assert!(request(addr).is_err(), "{addr:#x}");
        }
    }

    #[test]
    fn little_endian_values_and_project_first() {
        let mut seen = Vec::new();
        let snap = pass(|addr| {
            seen.push(addr);
            match addr {
                0x740 => Ok(16),
                0x7a6 => Ok(0x50),
                0x7b9 => Ok(0x8a),
                0x402 => Ok(0x34),
                0x403 => Ok(0x12),
                0x404 => Ok(0x78),
                0x405 => Ok(0x56),
                0x497 => Ok(0x03),
                0x4a6 => Ok(0xcd),
                0x4a7 => Ok(0xab),
                _ => Err(io::Error::other("地址")),
            }
        })
        .unwrap();
        assert_eq!(seen.first(), Some(&0x740));
        assert_eq!(seen.len(), 10);
        assert_eq!((snap.project, snap.charge_verify, snap.cglm), (16, 1, 0x0a));
        assert_eq!(
            (snap.design, snap.full, snap.isdb, snap.cycles),
            (0x1234, 0x5678, 1, 0xabcd)
        );
    }

    #[test]
    fn fake_bus_failure_and_inconsistent_passes() {
        assert!(pass(|_| Err(io::Error::other("bus"))).is_err());
        assert!(pass(|addr| Ok(if addr == 0x740 { 15 } else { 0 })).is_err());
        assert!(
            pass(|addr| match addr {
                0x740 => Ok(16),
                0x7a6 => Err(io::Error::other("bus")),
                _ => Ok(0),
            })
            .is_err()
        );
        let a = Snapshot {
            cglm: 80,
            ..Default::default()
        };
        let b = Snapshot { cglm: 81, ..a };
        assert_eq!(merge(a, a).unwrap(), a);
        assert!(merge(a, b).is_err());
    }
}
