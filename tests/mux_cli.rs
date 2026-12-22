use std::{
    env, fs,
    process::{self, Command},
};

#[test]
fn compare_three_files_from_command_line() {
    let dir = env::temp_dir().join(format!("gm6-mux-cli-{}", process::id()));
    fs::create_dir(&dir).unwrap();
    let mut base = [0u8; 184];
    base[0] = 7;
    base[10] = 16;
    let mut other = base;
    other[0x66] = 1;
    for (name, data) in [("A", base), ("B", other), ("A2", base)] {
        fs::write(dir.join(name), data).unwrap();
    }
    let run = |last: &str| {
        Command::new(env!("CARGO_BIN_EXE_gm6bg0q"))
            .current_dir(&dir)
            .args(["mux", "compare", "A", "B", last])
            .output()
            .unwrap()
    };
    let success = run("A2");
    let failed = run("B");
    base[0x33] = 2;
    fs::write(dir.join("A2"), base).unwrap();
    let moved = run("A2");
    fs::remove_dir_all(dir).unwrap();
    assert!(success.status.success(), "{:?}", success.stderr);
    assert!(String::from_utf8_lossy(&success.stdout).contains("0x62"));
    assert!(!failed.status.success());
    assert!(!moved.status.success());
    assert!(String::from_utf8_lossy(&moved.stderr).contains("PowerMode"));
}
