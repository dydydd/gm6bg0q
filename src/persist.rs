use gm6bg0q::firmware::{self, SIZE};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    process::Command,
};

pub const EFI: &str =
    "/sys/firmware/efi/efivars/UniWillVariable-9f33f85c-13ca-4fd1-9c4a-96217722c593";

pub trait Variable {
    fn read(&self) -> io::Result<Vec<u8>>;
    fn immutable(&self) -> io::Result<bool>;
    fn protect(&mut self, on: bool) -> io::Result<()>;
    fn replace(&mut self, data: &[u8; SIZE]) -> io::Result<()>;
}

pub struct Firmware;
impl Variable for Firmware {
    fn read(&self) -> io::Result<Vec<u8>> {
        fs::read(EFI)
    }
    fn immutable(&self) -> io::Result<bool> {
        let out = Command::new("/usr/bin/lsattr")
            .env_clear()
            .args(["-d", EFI])
            .output()?;
        if out.status.success()
            && let Some(flags) = String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .next()
        {
            return Ok(flags.contains('i'));
        }
        Err(io::Error::other("无法确认 UEFI immutable 标记"))
    }
    fn protect(&mut self, on: bool) -> io::Result<()> {
        let status = Command::new("/usr/bin/chattr")
            .env_clear()
            .args([if on { "+i" } else { "-i" }, EFI])
            .status()?;
        if !status.success() || self.immutable()? != on {
            return Err(io::Error::other("修改 UEFI immutable 标记失败"));
        }
        Ok(())
    }
    fn replace(&mut self, data: &[u8; SIZE]) -> io::Result<()> {
        let mut file = OpenOptions::new().write(true).open(EFI)?;
        if file.write(data)? != SIZE {
            return Err(io::Error::other("UEFI 写入不完整"));
        }
        Ok(())
    }
}

pub fn save(var: &mut impl Variable, original: &[u8], target: u8) -> io::Result<()> {
    let next = firmware::plan(original, target).map_err(io::Error::other)?;
    if var.read()? != original {
        return Err(io::Error::other("UEFI 已发生变化"));
    }
    let Some(next) = next else { return Ok(()) };
    replace_verified(var, original, &next, false)
}

pub(crate) fn replace_verified(
    var: &mut impl Variable,
    original: &[u8],
    next: &[u8; SIZE],
    require_protected: bool,
) -> io::Result<()> {
    let protected = var.immutable()?;
    if require_protected && !protected {
        return Err(io::Error::other("UEFI 保护已改变"));
    }
    if var.read()? != original {
        return Err(io::Error::other("UEFI 已发生变化"));
    }

    let result = (|| {
        if protected {
            var.protect(false)?;
        }
        if var.read()? != original {
            return Err(io::Error::other("UEFI 写入前检测到并发修改"));
        }
        var.replace(next)?;
        if var.read()? != *next {
            return Err(io::Error::other("UEFI 写入回读不一致"));
        }
        Ok(())
    })();
    if protected && let Err(e) = var.protect(true) {
        return Err(io::Error::other(format!(
            "UEFI immutable 恢复未确认 ({e})，写入结果 {result:?}"
        )));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Mock {
        bytes: Vec<u8>,
        protected: bool,
        collision: bool,
        bad_write: bool,
        bad_lock: bool,
        writes: usize,
        changes: usize,
    }
    impl Mock {
        fn new() -> Self {
            let mut bytes = vec![0u8; SIZE];
            bytes[0] = 7;
            bytes[10] = 16;
            bytes[0x56] = 2;
            Self {
                bytes,
                protected: true,
                ..Self::default()
            }
        }
        fn run(&mut self, target: u8) -> io::Result<()> {
            let baseline = self.bytes.clone();
            save(self, &baseline, target)
        }
    }
    impl Variable for Mock {
        fn read(&self) -> io::Result<Vec<u8>> {
            Ok(self.bytes.clone())
        }
        fn immutable(&self) -> io::Result<bool> {
            Ok(self.protected)
        }
        fn protect(&mut self, on: bool) -> io::Result<()> {
            self.changes += 1;
            if on && self.bad_lock {
                return Err(io::Error::other("failed"));
            }
            self.protected = on;
            if !on && self.collision {
                self.bytes[110] = 1;
            }
            Ok(())
        }
        fn replace(&mut self, data: &[u8; SIZE]) -> io::Result<()> {
            assert!(!self.protected);
            self.writes += 1;
            if !self.bad_write {
                self.bytes.copy_from_slice(data);
            }
            Ok(())
        }
    }
    #[test]
    fn preserves_flags_and_avoids_redundant_writes() {
        let mut m = Mock::new();
        m.run(0).unwrap();
        assert_eq!(m.changes, 0);
        m.run(1).unwrap();
        assert_eq!(m.bytes[0x33], 1);
        assert_eq!(m.bytes[0x56], 2);
        assert!(m.protected);
        assert_eq!(m.changes, 2);
        m.protected = false;
        m.run(2).unwrap();
        assert_eq!(m.changes, 2);
        assert_eq!(m.writes, 2);
    }
    #[test]
    fn fail_closed_on_collision_or_bad_readback() {
        let mut m = Mock::new();
        m.collision = true;
        assert!(m.run(1).is_err());
        assert_eq!(m.writes, 0);
        assert!(m.protected);
        m.collision = false;
        m.bad_write = true;
        assert!(m.run(1).is_err());
        assert!(m.protected);
        m.bad_write = false;
        m.bad_lock = true;
        assert!(m.run(1).is_err());
        assert!(!m.protected);
    }
}
