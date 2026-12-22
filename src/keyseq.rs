const SEQ: [u8; 8] = [0xe0, 0x5b, 0x1d, 0x76, 0xf6, 0x9d, 0xe0, 0xdb];
const PI: [u8; 8] = [0, 0, 0, 0, 0, 0, 1, 0];
#[doc = "Feed one i8042 byte. Return 1 to consume, 2 to emit F21, or 0 to pass."]
pub fn feed(pos: &mut u8, byte: u8, aux: bool) -> u8 {
    if aux {
        return 0;
    }
    let mut q = *pos as usize;
    if q >= SEQ.len() {
        q = 0;
    }
    loop {
        if SEQ.get(q) == Some(&byte) {
            if q == 7 {
                *pos = 0;
                return 2;
            }
            *pos = (q + 1) as u8;
            return if q == 3 || q == 4 { 1 } else { 0 };
        }
        if q == 0 {
            *pos = 0;
            return 0;
        }
        q = usize::from(PI.get(q - 1).copied().unwrap_or(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_sequence() {
        let seq = [0xe0, 0x5b, 0x1d, 0x76, 0xf6, 0x9d, 0xe0, 0xdb];
        let expect = [0, 0, 0, 1, 1, 0, 0, 2];
        let mut pos = 0;
        for (i, &b) in seq.iter().enumerate() {
            assert_eq!(feed(&mut pos, b, false), expect[i]);
        }
        assert_eq!(pos, 0);
        assert_eq!(feed(&mut pos, 0xdb, false), 0);
        assert_eq!(pos, 0);
    }

    #[test]
    fn overlap() {
        let mut pos = 0;
        for &b in &[0xe0, 0x5b, 0x1d, 0x76] {
            feed(&mut pos, b, false);
        }
        assert_eq!(pos, 4);
        assert_eq!(feed(&mut pos, 0xe0, false), 0);
        assert_eq!(pos, 1);
        assert_eq!(feed(&mut pos, 0x5b, false), 0);
        assert_eq!(pos, 2);
        for (b, expected) in [0x1d, 0x76, 0xf6, 0x9d, 0xe0, 0x5b]
            .into_iter()
            .zip([0, 1, 1, 0, 0, 0])
        {
            assert_eq!(feed(&mut pos, b, false), expected);
        }
        assert_eq!(pos, 2);
    }

    #[test]
    fn repeats_and_spurious() {
        let mut pos = 0;
        assert_eq!(feed(&mut pos, 0xe0, false), 0);
        assert_eq!(feed(&mut pos, 0xe0, false), 0);
        assert_eq!(pos, 1);
        assert_eq!(feed(&mut pos, 0x00, false), 0);
        assert_eq!(feed(&mut pos, 0x5b, false), 0);
        assert_eq!(pos, 0);
    }

    #[test]
    fn bad_state() {
        let mut pos = 255;
        assert_eq!(feed(&mut pos, 0xe0, false), 0);
        assert_eq!(pos, 1);
        pos = 8;
        assert_eq!(feed(&mut pos, 0x5b, false), 0);
        assert_eq!(pos, 0);
        pos = 7;
        assert_eq!(feed(&mut pos, 0xdb, false), 2);
        assert_eq!(pos, 0);
    }

    #[test]
    fn aux_ignored() {
        let mut pos = 0;
        feed(&mut pos, 0xe0, false);
        feed(&mut pos, 0x5b, false);
        assert_eq!(pos, 2);
        assert_eq!(feed(&mut pos, 0x00, true), 0);
        assert_eq!(feed(&mut pos, 0xdb, true), 0);
        assert_eq!(pos, 2);
        assert_eq!(feed(&mut pos, 0x1d, false), 0);
        assert_eq!(pos, 3);
    }
}
