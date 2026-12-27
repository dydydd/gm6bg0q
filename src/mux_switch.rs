//! Reversible, opt-in UEFI selection for the one qualified BIOS.
//! Never provision references from the live variable or accept a path from a writer.
use crate::{
    mux::FILE_OFF,
    persist::{Firmware, Variable},
};
use gm6bg0q::firmware::{self, SIZE};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const ROOT: &str = "/var/lib/gm6bg0q-mux";
type Image = [u8; SIZE];

fn check(ok: bool, msg: &'static str) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other(msg))
    }
}

fn validate(data: &[u8]) -> io::Result<u8> {
    firmware::saved(data).map_err(io::Error::other)?;
    check(data[FILE_OFF] <= 1, "未知图形模式，拒绝操作")?;
    Ok(data[FILE_OFF])
}

pub fn state() -> io::Result<()> {
    let current = validate(&Firmware.read()?)?;
    super::line(format_args!("mux_saved {current}"))
}

fn references(root: &Path, uid: u32) -> io::Result<[Image; 2]> {
    let dir = fs::symlink_metadata(root)?;
    check(
        dir.is_dir() && dir.uid() == uid && dir.mode() & 0o777 == 0o700,
        "图形模式样本目录权限异常",
    )?;
    let mut ids = Vec::new();
    let mut read = |name: &str| -> io::Result<Image> {
        let path = root.join(name);
        let meta = fs::symlink_metadata(&path)?;
        check(
            meta.is_file()
                && meta.uid() == uid
                && meta.nlink() == 1
                && meta.mode() & 0o777 == 0o600
                && meta.len() == SIZE as u64,
            "图形模式样本必须是受保护的 184 字节独立文件",
        )?;
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(0o400000)
            .open(&path)?;
        let actual = file.metadata()?;
        let id = (actual.dev(), actual.ino());
        check(
            id == (meta.dev(), meta.ino()) && !ids.contains(&id),
            "图形模式样本被替换或重复",
        )?;
        ids.push(id);
        let mut data = [0; SIZE];
        file.read_exact(&mut data)?;
        validate(&data)?;
        Ok(data)
    };
    let a = read("A.efivar")?;
    let b = read("B.efivar")?;
    let restored = read("A2.efivar")?;
    check(
        a == restored && a[FILE_OFF] == 1 && b[FILE_OFF] == 0,
        "需要独显、混合、独显三次 BIOS 对照",
    )?;
    let mut other = a;
    other[FILE_OFF] = 0;
    check(other == b, "对照样本存在图形模式以外的差异")?;
    Ok([b, a])
}

fn backup(root: &Path, data: &Image) -> io::Result<PathBuf> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let path = root.join(format!("before-{stamp}.efivar"));
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    out.write_all(data)?;
    out.sync_all()?;
    File::open(root)?.sync_all()?;
    check(fs::read(&path)? == *data, "UEFI 备份复核失败")?;
    Ok(path)
}

fn switch(
    var: &mut impl Variable,
    root: &Path,
    uid: u32,
    target: bool,
    write: bool,
) -> io::Result<()> {
    let references = references(root, uid)?;
    let original: Image = var
        .read()?
        .try_into()
        .map_err(|_| io::Error::other("UEFI 长度异常"))?;
    let old = validate(&original)?;
    check(
        original == references[old as usize],
        "当前 UEFI 与本机对照样本不符，拒绝改写",
    )?;
    check(var.immutable()?, "UEFI 未处于只读保护状态")?;
    let new = u8::from(target);
    if old == new {
        return super::line(format_args!("图形模式已为目标值 {new}，没有写入"));
    }
    // Only change this byte of the live image, never flash a reference file.
    let mut next = original;
    next[FILE_OFF] = new;
    check(
        next == references[new as usize],
        "目标不符合已验证的 BIOS 样本",
    )?;
    if !write {
        return super::line(format_args!(
            "只读检查通过，文件 0x66 将从 {old} 改为 {new}，未写入"
        ));
    }
    let path = backup(root, &original)?;
    super::line(format_args!("原始变量已备份并复核 {}", path.display()))?;
    check(var.immutable()?, "UEFI 保护状态发生变化")?;
    crate::persist::replace_verified(var, &original, &next, true)?;
    check(
        var.immutable()? && var.read()? == next,
        "图形模式写入后复核失败，请勿重启，先核对 UEFI",
    )?;
    super::line(format_args!(
        "已核对保存值 {new} 和只读保护。需要手动重启并核对实际显示路径。"
    ))
}

pub fn run(target: bool, write: bool) -> io::Result<()> {
    let root = Path::new(ROOT);
    for name in ["/var", "/var/lib"] {
        let meta = fs::symlink_metadata(name)?;
        check(
            meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
            "不可信的恢复目录",
        )?;
    }
    switch(&mut Firmware, root, 0, target, write)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    struct Fake {
        image: Image,
        locked: bool,
        writes: usize,
        fail: bool,
        corrupt: bool,
        concurrent: bool,
        relock_fail: bool,
    }
    impl Variable for Fake {
        fn read(&self) -> io::Result<Vec<u8>> {
            Ok(self.image.to_vec())
        }
        fn immutable(&self) -> io::Result<bool> {
            Ok(self.locked)
        }
        fn protect(&mut self, on: bool) -> io::Result<()> {
            if !on && self.concurrent {
                self.image[12] ^= 1;
            }
            if on && self.relock_fail {
                return Err(io::Error::other("relock"));
            }
            self.locked = on;
            Ok(())
        }
        fn replace(&mut self, data: &Image) -> io::Result<()> {
            assert!(!self.locked);
            self.writes += 1;
            if self.fail {
                return Err(io::Error::other("device error"));
            }
            self.image = *data;
            if self.corrupt {
                self.image[13] ^= 1;
            }
            Ok(())
        }
    }
    fn fixture(tag: &str, test: impl FnOnce(&Path, u32, &mut Fake, Image, Image)) {
        let dir = std::env::temp_dir().join(format!("gm6-mux-{tag}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        let mut a = [0xa5; SIZE];
        a[..4].copy_from_slice(&[7, 0, 0, 0]);
        a[10] = 16;
        a[firmware::POWER] = 0;
        a[FILE_OFF] = 1;
        let mut b = a;
        b[FILE_OFF] = 0;
        for (name, data) in [("A", a), ("B", b), ("A2", a)] {
            let path = dir.join(format!("{name}.efivar"));
            fs::write(&path, data).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let mut fake = Fake {
            image: a,
            locked: true,
            writes: 0,
            fail: false,
            corrupt: false,
            concurrent: false,
            relock_fail: false,
        };
        test(&dir, uid, &mut fake, a, b);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn plan_noop_and_reversible_change_keep_both_backups() {
        fixture("toggle", |root, uid, var, a, b| {
            switch(var, root, uid, false, false).unwrap();
            switch(var, root, uid, true, true).unwrap();
            assert_eq!(var.writes, 0);
            assert_eq!(fs::read_dir(root).unwrap().count(), 3);
            switch(var, root, uid, false, true).unwrap();
            assert!(var.locked && var.image == b);
            switch(var, root, uid, true, true).unwrap();
            assert!(var.locked && var.image == a);
            assert_eq!(var.writes, 2);
            let backups: Vec<_> = fs::read_dir(root)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("before-"))
                .map(|e| {
                    assert_eq!(e.metadata().unwrap().mode() & 0o777, 0o600);
                    fs::read(e.path()).unwrap()
                })
                .collect();
            assert_eq!(backups.len(), 2);
            assert!(backups.contains(&a.to_vec()) && backups.contains(&b.to_vec()));
        })
    }
    #[test]
    fn reject_untrusted_or_unmatched_references_and_layouts() {
        fixture("reject", |root, uid, var, a, mut b| {
            for pos in [0, 10, 12, firmware::POWER, FILE_OFF] {
                var.image = a;
                var.image[pos] = 9;
                assert!(switch(var, root, uid, false, true).is_err());
            }
            var.image = a;
            var.locked = false;
            assert!(switch(var, root, uid, false, true).is_err());
            var.locked = true;
            assert!(switch(var, root, uid.wrapping_add(1), false, true).is_err());
            let path = root.join("B.efivar");
            b[13] ^= 1;
            fs::write(&path, b).unwrap();
            assert!(switch(var, root, uid, false, true).is_err());
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(root.join("A.efivar"), path).unwrap();
            assert!(switch(var, root, uid, false, true).is_err());
            assert!(var.locked && var.writes == 0);
        });
    }
    #[test]
    fn never_retry_an_uncertain_firmware_write() {
        for fault in 0..4 {
            fixture("fault", |root, uid, var, _, _| {
                var.concurrent = fault == 0;
                var.fail = fault == 1;
                var.corrupt = fault == 2;
                var.relock_fail = fault == 3;
                let err = switch(var, root, uid, false, true).unwrap_err();
                assert_eq!(var.writes, usize::from(fault != 0));
                assert_eq!(var.locked, fault != 3);
                if fault == 3 {
                    assert!(err.to_string().contains("immutable"));
                }
                assert_eq!(fs::read_dir(root).unwrap().count(), 4);
            });
        }
    }
}
