#[doc = "Check both project and universal fan capability."]
pub fn qualify(mut read: impl FnMut(u16) -> Result<u8, i32>) -> Result<(), i32> {
    if read(0x740)? != 0x10 || (read(0x78e)? & 0x40) == 0 {
        return Err(-19);
    }
    Ok(())
}

#[doc = "Read CPU or GPU temperature in millidegrees Celsius."]
pub fn temperature(channel: u8, mut read: impl FnMut(u16) -> Result<u8, i32>) -> Result<i32, i32> {
    let addr = match channel {
        0 => 0x43e,
        1 => 0x44f,
        _ => return Err(-22),
    };
    let value = read(addr)?;
    if value > 125 {
        return Err(-61);
    }
    Ok(i32::from(value) * 1000)
}

#[doc = "Sample a big-endian tachometer with rollover detection."]
pub fn rpm(channel: u8, mut read: impl FnMut(u16) -> Result<u8, i32>) -> Result<i32, i32> {
    let (hi_addr, lo_addr) = match channel {
        0 => (0x464, 0x465),
        1 => (0x46c, 0x46d),
        _ => return Err(-22),
    };
    for _ in 0..3 {
        let hi_first = read(hi_addr)?;
        let lo = read(lo_addr)?;
        if hi_first == read(hi_addr)? {
            return Ok((i32::from(hi_first) << 8) | i32::from(lo));
        }
    }
    Err(-11)
}

#[doc = "Encode the eight-byte BC method 4 payload."]
pub fn wmi_request(address: u16, write: Option<u8>) -> [u8; 8] {
    [
        address as u8,
        (address >> 8) as u8,
        write.unwrap_or(0),
        0,
        0,
        u8::from(write.is_none()),
        0,
        0,
    ]
}

#[doc = "Validate the ACPI buffer and decode the first data byte."]
pub fn wmi_reply(data: &[u8]) -> Result<u8, i32> {
    if data.len() < 4 || data.len() > 40 || data.starts_with(&[0xFE; 4]) {
        return Err(-5);
    }
    data.first().copied().ok_or(-5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualify_cases() {
        assert_eq!(
            qualify(|a| Ok(if a == 0x740 { 0x10 } else { 0x40 })),
            Ok(())
        );
        assert_eq!(
            qualify(|a| Ok(if a == 0x740 { 0x11 } else { 0x40 })),
            Err(-19)
        );
        assert_eq!(qualify(|a| Ok(if a == 0x740 { 0x10 } else { 0 })), Err(-19));
        assert_eq!(qualify(|_| Err(-5)), Err(-5));
    }

    #[test]
    fn temperature_cases() {
        assert_eq!(
            temperature(0, |a| Ok(if a == 0x43e { 45 } else { 0 })),
            Ok(45000)
        );
        assert_eq!(
            temperature(1, |a| Ok(if a == 0x44f { 125 } else { 0 })),
            Ok(125000)
        );
        assert_eq!(temperature(0, |_| Ok(126)), Err(-61));
        assert_eq!(temperature(1, |_| Ok(255)), Err(-61));
        assert_eq!(temperature(2, |_| Ok(20)), Err(-22));
        assert_eq!(temperature(0, |_| Err(-5)), Err(-5));
    }

    #[test]
    fn rpm_cases() {
        assert_eq!(
            rpm(0, |a| Ok(if a == 0x464 { 0x12 } else { 0x34 })),
            Ok(0x1234)
        );
        assert_eq!(
            rpm(1, |a| Ok(if a == 0x46c { 0xab } else { 0xcd })),
            Ok(0xabcd)
        );
        let mut calls = 0;
        let mut read = |a: u16| {
            calls += 1;
            match (calls, a) {
                (1, 0x464) => Ok(0x12),
                (2, 0x465) => Ok(0x34),
                (3, 0x464) => Ok(0x13),
                (4, 0x464) => Ok(0x13),
                (5, 0x465) => Ok(0x35),
                (6, 0x464) => Ok(0x13),
                _ => Err(-5),
            }
        };
        assert_eq!(rpm(0, &mut read), Ok(0x1335));
        let mut calls = 0;
        let mut read = |_: u16| {
            calls += 1;
            Ok(if calls % 3 == 0 { 1 } else { 0 })
        };
        assert_eq!(rpm(0, &mut read), Err(-11));
        assert_eq!(calls, 9);
        assert_eq!(rpm(2, |_| Ok(0)), Err(-22));
        assert_eq!(rpm(0, |_| Err(-5)), Err(-5));
    }

    #[test]
    fn wmi_cases() {
        assert_eq!(wmi_request(0x1234, None), [0x34, 0x12, 0, 0, 0, 1, 0, 0]);
        assert_eq!(
            wmi_request(0xabcd, Some(0x7f)),
            [0xcd, 0xab, 0x7f, 0, 0, 0, 0, 0]
        );
        assert_eq!(wmi_request(0, Some(0)), [0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(wmi_reply(&[1, 2, 3, 4]), Ok(1));
        let mut long = [0u8; 40];
        long[0] = 7;
        assert_eq!(wmi_reply(&long), Ok(7));
        assert_eq!(wmi_reply(&[1, 2, 3]), Err(-5));
        assert_eq!(wmi_reply(&[0u8; 41]), Err(-5));
        assert_eq!(wmi_reply(&[0xFE, 0xFE, 0xFE, 0xFE]), Err(-5));
        assert_eq!(wmi_reply(&[0xFE, 0xFE, 0xFE, 0xFE, 1]), Err(-5));
        assert_eq!(wmi_reply(&[0xFE, 0xFE, 0xFE, 0]), Ok(0xFE));
        assert_eq!(wmi_reply(&[]), Err(-5));
    }
}
