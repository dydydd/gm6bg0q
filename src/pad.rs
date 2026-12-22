use std::io::{Error, ErrorKind, Result};
use std::path::PathBuf;
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{FileExt, MetadataExt},
    process::Command,
};

fn state(file: &File) -> Result<bool> {
    let mut buffer = [0u8; 8];
    let n = file.read_at(&mut buffer, 0)?;
    enabled(std::str::from_utf8(&buffer[..n]).map_err(Error::other)?)
}

fn update(file: &File, operation: Option<&str>) -> Result<bool> {
    let old = state(file)?;
    let target = match operation {
        None => return Ok(old),
        Some("on") => true,
        Some("off") => false,
        Some("toggle") => !old,
        _ => return Err(Error::other("unknown touchpad request")),
    };
    if target != old {
        let command = if target { b"0\n" } else { b"1\n" };
        if file.write_at(command, 0)? != command.len() || state(file)? != target {
            return Err(Error::other("触摸板状态写入未确认"));
        }
    }
    Ok(target)
}

fn pinned(write: bool) -> Result<(File, bool)> {
    let output = Command::new("/usr/bin/udevadm")
        .env_clear()
        .args(["info", "--export-db"])
        .output()?;
    if !output.status.success() || output.stdout.len() > 16 * 1024 * 1024 {
        return Err(Error::other("udev 查询失败"));
    }
    let path = select(std::str::from_utf8(&output.stdout).map_err(Error::other)?)?;
    let parent = path
        .parent()
        .ok_or_else(|| Error::other("无效的触摸板路径"))?;
    let attr = parent.join("inhibited");
    if path.canonicalize()? != path || attr.canonicalize()? != attr || !path.is_dir() {
        return Err(Error::other("触摸板节点发生变化"));
    }
    let file = OpenOptions::new().read(true).write(write).open(&attr)?;
    let identity = file.metadata()?;
    if !identity.is_file()
        || identity.uid() != 0
        || identity.mode() & 0o022 != 0
        || fs::read_to_string(parent.join("name"))?.trim_end() != "UNIW0001:00 093A:0255 Touchpad"
        || fs::metadata(&attr)?.ino() != identity.ino()
        || !path.is_dir()
    {
        return Err(Error::other("触摸板身份校验失败"));
    }
    let old = state(&file)?;
    Ok((file, old))
}

pub fn control(operation: Option<&str>) -> Result<()> {
    let (file, _) = pinned(operation.is_some())?;
    let on = update(&file, operation)?;
    println!("touchpad {}", if on { "on" } else { "off" });
    Ok(())
}

pub fn persist(operation: &str) -> Result<()> {
    let (file, old) = pinned(true)?;
    let on = update(&file, Some(operation))?;
    let previous = crate::padstate::load();
    if let Err(error) = crate::padstate::save(on) {
        let after = crate::padstate::load();
        let disk_changed = match (&previous, &after) {
            (Ok(before), Ok(after)) => after != before,
            _ => true,
        };
        if disk_changed {
            return Err(Error::other(format!(
                "保存触摸板偏好失败，磁盘状态未确认或已更新，未回滚触摸板 ({error})"
            )));
        }
        if on == old {
            return Err(Error::other(format!("保存触摸板偏好失败 ({error})")));
        }
        if state(&file).ok() != Some(on) {
            return Err(Error::other(format!(
                "保存触摸板偏好失败，触摸板状态已变化，未回滚 ({error})"
            )));
        }
        let rollback = update(&file, Some(if old { "on" } else { "off" }));
        return Err(match rollback {
            Ok(_) => Error::other(format!("保存触摸板偏好失败，已回滚触摸板 ({error})")),
            Err(rollback_error) => Error::other(format!(
                "保存触摸板偏好失败 ({error})，触摸板回滚失败 ({rollback_error})"
            )),
        });
    }
    println!("touchpad {}", if on { "on" } else { "off" });
    Ok(())
}

pub fn select(db: &str) -> Result<PathBuf> {
    let mut found = None;
    let mut seen: Vec<&str> = Vec::new();
    for block in db.split("\n\n") {
        let mut p = None;
        let mut props: Vec<(&str, &str)> = Vec::new();
        for line in block.lines() {
            if let Some(v) = line.strip_prefix("P: ") {
                if p.replace(v).is_some() {
                    return Err(Error::new(ErrorKind::InvalidData, "multiple paths"));
                }
            } else if let Some(kv) = line.strip_prefix("E: ")
                && let Some((k, v)) = kv.split_once('=')
            {
                props.push((k, v));
            }
        }
        let Some(path) = p else { continue };
        if !candidate_path(path) {
            continue;
        }
        if seen.contains(&path) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "duplicate touchpad record",
            ));
        }
        seen.push(path);
        for key in [
            "SUBSYSTEM",
            "ID_SEAT",
            "ID_INPUT_TOUCHPAD",
            "ID_INPUT_KEYBOARD",
            "ID_INPUT_TOUCHSCREEN",
            "ID_INPUT_TOUCHPAD_INTEGRATION",
        ] {
            if props.iter().filter(|(k, _)| *k == key).count() > 1 {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "duplicate device property",
                ));
            }
        }
        let get = |k: &str| props.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
        if get("SUBSYSTEM") != Some("input")
            || get("ID_INPUT_TOUCHPAD") != Some("1")
            || get("ID_INPUT_KEYBOARD") == Some("1")
            || get("ID_INPUT_TOUCHSCREEN") == Some("1")
            || !matches!(
                get("ID_INPUT_TOUCHPAD_INTEGRATION"),
                None | Some("internal")
            )
            || !matches!(get("ID_SEAT"), None | Some("seat0"))
        {
            continue;
        }
        if found.is_some() {
            return Err(Error::new(ErrorKind::InvalidData, "ambiguous touchpad"));
        }
        found = Some(PathBuf::from(format!("/sys{path}")));
    }
    found.ok_or_else(|| Error::new(ErrorKind::NotFound, "no GM6BG0Q touchpad"))
}

fn candidate_path(p: &str) -> bool {
    let Some(rest) = p.strip_prefix("/devices/platform/AMDI0010:01/i2c-") else {
        return false;
    };
    let mut it = rest.split('/');
    let (Some(i2c), Some(bus), Some(addr), Some("input"), Some(inp), Some(ev), None) = (
        it.next(),
        it.next(),
        it.next(),
        it.next(),
        it.next(),
        it.next(),
        it.next(),
    ) else {
        return false;
    };
    digits(i2c)
        && bus == "i2c-UNIW0001:00"
        && addr
            .strip_prefix("0018:093A:0255.")
            .is_some_and(|h| h.len() == 4 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        && inp.strip_prefix("input").is_some_and(digits)
        && ev.strip_prefix("event").is_some_and(digits)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

pub fn enabled(raw: &str) -> Result<bool> {
    match raw.strip_suffix('\n').unwrap_or(raw) {
        "0" => Ok(true),
        "1" => Ok(false),
        _ => Err(Error::new(
            ErrorKind::InvalidData,
            "invalid inhibited value",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_attribute_and_verified_state() {
        let path = std::env::temp_dir().join(format!("gm6pad-{}", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        fs::remove_file(path).unwrap();
        file.write_at(b"0\n", 0).unwrap();
        assert!(update(&file, None).unwrap());
        assert!(!update(&file, Some("off")).unwrap());
        assert!(!update(&file, Some("off")).unwrap());
        assert!(update(&file, Some("toggle")).unwrap());
        file.write_at(b"2\n", 0).unwrap();
        assert!(update(&file, Some("on")).is_err());
    }

    fn rec(path: &str, props: &str) -> String {
        format!("P: {path}\n{props}\n")
    }

    const P15: &str = "/devices/platform/AMDI0010:01/i2c-3/i2c-UNIW0001:00/0018:093A:0255.abcd/input/input19/event15";
    const E15: &str = "E: SUBSYSTEM=input\nE: ID_INPUT_TOUCHPAD=1\nE: ID_SEAT=seat0\n";

    #[test]
    fn selects_exact_touchpad_and_defaults_seat() {
        let db = format!("P: /devices/other\nE: SUBSYSTEM=input\n\n{}", rec(P15, E15));
        assert_eq!(select(&db).unwrap(), PathBuf::from(format!("/sys{P15}")));
        let default = "E: SUBSYSTEM=input\nE: ID_INPUT_TOUCHPAD=1\n";
        assert!(select(&rec(P15, default)).is_ok());
    }

    #[test]
    fn rejects_bad_properties() {
        for extra in [
            "E: SUBSYSTEM=input\nE: ID_INPUT_TOUCHPAD=0\n",
            "E: SUBSYSTEM=input\nE: ID_INPUT_TOUCHPAD=1\nE: ID_SEAT=seat1\n",
            "E: SUBSYSTEM=input\nE: ID_INPUT_TOUCHPAD=1\nE: ID_INPUT_KEYBOARD=1\n",
            "E: SUBSYSTEM=input\nE: ID_INPUT_TOUCHPAD=1\nE: ID_INPUT_TOUCHSCREEN=1\n",
            "E: SUBSYSTEM=usb\nE: ID_INPUT_TOUCHPAD=1\n",
        ] {
            assert_eq!(
                select(&rec(P15, extra)).unwrap_err().kind(),
                ErrorKind::NotFound
            );
        }
    }

    #[test]
    fn rejects_bad_paths_duplicates_and_ambiguity() {
        let bad = P15.replace("i2c-3", "i2c-3/..");
        assert!(select(&rec(&bad, E15)).is_err());
        let twice = format!("{}{}", rec(P15, E15), rec(P15, E15));
        assert_eq!(select(&twice).unwrap_err().kind(), ErrorKind::InvalidData);
        let p2 = P15.replace("event15", "event16");
        let amb = format!("{}{}", rec(P15, E15), rec(&p2, E15));
        assert_eq!(select(&amb).unwrap_err().kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn parses_inhibited_strictly() {
        assert!(enabled("0").unwrap() && enabled("0\n").unwrap());
        assert!(!enabled("1").unwrap() && !enabled("1\n").unwrap());
        for raw in ["", "2", "0 ", "00", "0\n\n", "0\r\n"] {
            assert_eq!(enabled(raw).unwrap_err().kind(), ErrorKind::InvalidData);
        }
    }
}
