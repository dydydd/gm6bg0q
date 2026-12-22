use super::*;

struct Sandbox(PathBuf);
impl Sandbox {
    fn new(case: &str) -> Self {
        let path = env::temp_dir().join(format!("gm6bg0q-{}-{case}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Fake {
    bytes: Vec<u8>,
    fail: bool,
}
impl Variable for Fake {
    fn read(&self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }
    fn immutable(&self) -> io::Result<bool> {
        Ok(false)
    }
    fn protect(&mut self, _: bool) -> io::Result<()> {
        unreachable!()
    }
    fn replace(&mut self, data: &[u8; firmware::SIZE]) -> io::Result<()> {
        if self.fail {
            return Err(io::Error::other("injected"));
        }
        self.bytes.copy_from_slice(data);
        Ok(())
    }
}

#[test]
fn persistence_only_by_request_and_rolls_back_ec() {
    let Sandbox(ref path) = Sandbox::new("mode");
    fs::write(path.join("profile"), "0\n").unwrap();
    let mut var = Fake {
        bytes: vec![],
        fail: false,
    };
    assert!(change(path, &mut var, None, true).is_err());
    assert_eq!(profile(path).unwrap(), 0);
    change(path, &mut var, None, false).unwrap();
    assert_eq!(profile(path).unwrap(), 1);
    var.bytes = vec![0; firmware::SIZE];
    var.bytes[0] = 7;
    var.bytes[10] = 16;
    var.bytes[0x56] = 2;
    var.fail = true;
    assert!(change(path, &mut var, None, true).is_err());
    assert_eq!(profile(path).unwrap(), 1);
    var.fail = false;
    change(path, &mut var, None, true).unwrap();
    assert_eq!(profile(path).unwrap(), 2);
    assert_eq!(var.bytes[0x33], 2);
    change(path, &mut var, None, true).unwrap();
    assert_eq!(profile(path).unwrap(), 0);
    assert_eq!(var.bytes[0x33], 0);
    assert_eq!(var.bytes[0x56], 2);
    fs::write(path.join("profile"), "3\n").unwrap();
    assert!(change(path, &mut var, Some(0), false).is_err());
}

#[test]
fn require_one_bound_device_and_exact_bios() {
    let Sandbox(ref path) = Sandbox::new("discovery");
    for (key, value) in [
        ("sys_vendor", "MECHREVO"),
        ("product_name", "Jiaolong16K Series GM6BG0Q"),
        ("board_name", "GM6BG0Q"),
        ("bios_version", "N.1.19MRO15"),
    ] {
        fs::write(path.join(key), format!("{value}\n")).unwrap();
    }
    identify(path).unwrap();
    fs::write(path.join("bios_version"), "N.1.19MRO150").unwrap();
    assert!(identify(path).is_err());
    let dev = path.join(format!("{WMI}-0"));
    fs::create_dir(&dev).unwrap();
    assert!(discover(path).is_err());
    fs::create_dir(dev.join("gm6bg0q")).unwrap();
    assert_eq!(discover(path).unwrap(), dev.join("gm6bg0q"));
    fs::create_dir(path.join(format!("{WMI}-1"))).unwrap();
    assert!(discover(path).is_err());
}

#[test]
fn no_phantom_keypress_and_no_double_cycle() {
    let now = Instant::now();
    let mut previous = u32::MAX;
    let mut last = None;
    for (value, ms, expected) in [
        (u32::MAX, 0, false),
        (0, 10, true),
        (2, 100, false),
        (2, 380, false),
        (3, 390, true),
    ] {
        assert_eq!(
            triggered(
                &mut previous,
                value,
                &mut last,
                now + Duration::from_millis(ms)
            ),
            expected
        );
    }
}
