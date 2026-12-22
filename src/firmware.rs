pub const SIZE: usize = 184;
pub const POWER: usize = 4 + 0x2f;
pub const MODES: [&str; 3] = ["office", "balance", "turbo"];

pub fn saved(data: &[u8]) -> Result<u8, &'static str> {
    if data.len() != SIZE || data[..4] != [7, 0, 0, 0] || data[10] != 0x10 {
        return Err("unexpected UniWillVariable layout");
    }
    match data[POWER] {
        value @ 0..=2 => Ok(value),
        _ => Err("custom or unknown firmware mode"),
    }
}

pub fn plan(data: &[u8], target: u8) -> Result<Option<[u8; SIZE]>, &'static str> {
    if target > 2 {
        return Err("invalid profile");
    }
    if saved(data)? == target {
        return Ok(None);
    }
    let mut next: [u8; SIZE] = data.try_into().map_err(|_| "invalid size")?;
    next[POWER] = target;
    Ok(Some(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(mode: u8) -> [u8; SIZE] {
        let mut bytes = [0xaa; SIZE];
        bytes[..4].copy_from_slice(&7u32.to_le_bytes());
        bytes[10] = 16;
        bytes[0x33] = mode;
        bytes[0x56] = 2;
        bytes[0x66] = 1;
        bytes
    }

    #[test]
    fn all_bios_transitions() {
        for start in 0..=2 {
            for end in 0..=2 {
                let proposed = plan(&sample(start), end).unwrap();
                assert_eq!(proposed, (start != end).then(|| sample(end)));
            }
        }
    }

    #[test]
    fn refuse_unknown_firmware() {
        let mut bytes = sample(2);
        assert!(plan(&bytes[..183], 1).is_err());
        assert!(plan(&bytes, 3).is_err());
        for byte in [3, 4, 255] {
            assert!(plan(&sample(byte), 1).is_err());
        }
        bytes[10] = 1;
        assert!(plan(&bytes, 1).is_err());
        bytes = sample(2);
        bytes[0] = 3;
        assert!(plan(&bytes, 1).is_err());
    }
}
