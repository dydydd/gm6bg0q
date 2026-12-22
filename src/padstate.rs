use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process;
const VAR: &str = "/var";
const LEAF: &str = "gm6bg0q";
const FILE: &str = "touchpad";
const O_NOFOLLOW: i32 = 0o400000;
const O_DIRECTORY: i32 = 0o200000;
fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}
fn check_dir(path: &Path, uid: u32, exact: Option<u32>) -> io::Result<()> {
    let md = fs::symlink_metadata(path)?;
    if !md.file_type().is_dir() || md.uid() != uid {
        return Err(bad("untrusted directory"));
    }
    let mode = md.mode() & 0o777;
    match exact {
        Some(m) if mode != m => return Err(bad("bad directory mode")),
        None if mode & 0o022 != 0 => return Err(bad("writable trusted directory")),
        _ => {}
    }
    Ok(())
}
fn check_file(md: &fs::Metadata, uid: u32) -> io::Result<()> {
    if !md.file_type().is_file()
        || md.nlink() != 1
        || md.uid() != uid
        || (md.mode() & 0o777) != 0o600
    {
        return Err(bad("untrusted preference file"));
    }
    Ok(())
}
fn load_in(var: &Path, uid: u32) -> io::Result<Option<bool>> {
    let lib = var.join("lib");
    let leaf = lib.join(LEAF);
    for (p, exact) in [
        (var, None),
        (lib.as_path(), None),
        (leaf.as_path(), Some(0o700)),
    ] {
        match check_dir(p, uid, exact) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    let path = leaf.join(FILE);
    let lmd = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    check_file(&lmd, uid)?;
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(&path)?;
    let md = f.metadata()?;
    check_file(&md, uid)?;
    if md.dev() != lmd.dev() || md.ino() != lmd.ino() {
        return Err(bad("preference file changed"));
    }
    let mut buf = Vec::new();
    f.take(5).read_to_end(&mut buf)?;
    match buf.as_slice() {
        b"on\n" => Ok(Some(true)),
        b"off\n" => Ok(Some(false)),
        _ => Err(bad("corrupt preference")),
    }
}
fn save_in(var: &Path, uid: u32, on: bool) -> io::Result<()> {
    let lib = var.join("lib");
    check_dir(var, uid, None)?;
    check_dir(&lib, uid, None)?;
    let leaf = lib.join(LEAF);
    let newly = match DirBuilder::new().mode(0o700).create(&leaf) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err(e),
    };
    if newly {
        fs::set_permissions(&leaf, Permissions::from_mode(0o700))?;
    }
    check_dir(&leaf, uid, Some(0o700))?;
    let target = leaf.join(FILE);
    match fs::symlink_metadata(&target) {
        Ok(md) => check_file(&md, uid)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let tmp = leaf.join(format!(".touchpad.tmp.{}", process::id()));
    let data: &[u8] = if on { b"on\n" } else { b"off\n" };
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW)
        .open(&tmp)?;
    let res = (|| -> io::Result<()> {
        f.write_all(data)?;
        f.set_permissions(Permissions::from_mode(0o600))?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &target)?;
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW | O_DIRECTORY)
            .open(&leaf)?;
        dir.sync_all()?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}
pub fn save(on: bool) -> io::Result<()> {
    save_in(Path::new(VAR), 0, on)
}
pub fn load() -> io::Result<Option<bool>> {
    load_in(Path::new(VAR), 0)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "gm6-pad-{}-{}",
                process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&p).unwrap();
            let lib = p.join("lib");
            fs::create_dir(&lib).unwrap();
            for d in [&p, &lib] {
                fs::set_permissions(d, Permissions::from_mode(0o755)).unwrap();
            }
            Self(p)
        }
        fn uid(&self) -> u32 {
            fs::metadata(&self.0).unwrap().uid()
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn roundtrip_and_missing() {
        let t = Tmp::new();
        let uid = t.uid();
        assert_eq!(load_in(&t.0, uid).unwrap(), None);
        save_in(&t.0, uid, true).unwrap();
        assert_eq!(load_in(&t.0, uid).unwrap(), Some(true));
        let f = t.0.join("lib/gm6bg0q/touchpad");
        let md = fs::metadata(&f).unwrap();
        assert_eq!((md.uid(), md.nlink(), md.mode() & 0o777), (uid, 1, 0o600));
        save_in(&t.0, uid, false).unwrap();
        assert_eq!(load_in(&t.0, uid).unwrap(), Some(false));
    }
    #[test]
    fn refuses_untrusted_existing_target() {
        let t = Tmp::new();
        let uid = t.uid();
        save_in(&t.0, uid, true).unwrap();
        let leaf = t.0.join("lib/gm6bg0q");
        let f = leaf.join("touchpad");
        let tmp = leaf.join(format!(".touchpad.tmp.{}", process::id()));

        fs::remove_file(&f).unwrap();
        let other = t.0.join("other");
        fs::write(&other, b"on\n").unwrap();
        std::os::unix::fs::symlink(&other, &f).unwrap();
        assert!(save_in(&t.0, uid, false).is_err());
        assert!(fs::symlink_metadata(&f).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&other).unwrap(), b"on\n");
        assert!(!tmp.exists());

        fs::remove_file(&f).unwrap();
        fs::hard_link(&other, &f).unwrap();
        assert!(save_in(&t.0, uid, false).is_err());
        assert_eq!(fs::symlink_metadata(&f).unwrap().nlink(), 2);
        assert_eq!(fs::read(&other).unwrap(), b"on\n");
        assert!(!tmp.exists());

        fs::remove_file(&f).unwrap();
        fs::write(&f, b"on\n").unwrap();
        fs::set_permissions(&f, Permissions::from_mode(0o644)).unwrap();
        assert!(save_in(&t.0, uid, false).is_err());
        assert_eq!(fs::symlink_metadata(&f).unwrap().mode() & 0o777, 0o644);
        assert_eq!(fs::read(&f).unwrap(), b"on\n");
        assert!(!tmp.exists());
    }
    #[test]
    fn does_not_remove_preexisting_temporary() {
        let t = Tmp::new();
        let uid = t.uid();
        save_in(&t.0, uid, true).unwrap();
        let leaf = t.0.join("lib/gm6bg0q");
        let f = leaf.join("touchpad");
        let tmp = leaf.join(format!(".touchpad.tmp.{}", process::id()));
        fs::write(&tmp, b"keep").unwrap();
        assert!(save_in(&t.0, uid, false).is_err());
        assert_eq!(fs::read(&tmp).unwrap(), b"keep");
        assert_eq!(fs::read(&f).unwrap(), b"on\n");
    }
    #[test]
    fn corruption_and_symlinks() {
        let t = Tmp::new();
        let uid = t.uid();
        save_in(&t.0, uid, true).unwrap();
        let leaf = t.0.join("lib/gm6bg0q");
        let f = leaf.join("touchpad");
        fs::write(&f, b"on\r\n").unwrap();
        assert!(load_in(&t.0, uid).is_err());
        fs::remove_file(&f).unwrap();
        let target = t.0.join("target");
        fs::write(&target, b"on\n").unwrap();
        std::os::unix::fs::symlink(&target, &f).unwrap();
        assert!(load_in(&t.0, uid).is_err());
        fs::remove_file(&f).unwrap();
        let outside = t.0.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::remove_dir_all(&leaf).unwrap();
        std::os::unix::fs::symlink(&outside, &leaf).unwrap();
        assert!(load_in(&t.0, uid).is_err());
        assert!(save_in(&t.0, uid, false).is_err());
    }
}
