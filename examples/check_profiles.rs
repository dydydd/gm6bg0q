use gm6bg0q::firmware::{plan, saved};
use std::{env, fs, io};

fn main() -> io::Result<()> {
    let files: Vec<_> = env::args_os().skip(1).collect();
    if files.len() != 3 {
        return Err(io::Error::other(
            "依次提供 Office、Balance、Turbo 三份含属性的 efivarfs 样本",
        ));
    }
    let data = files.iter().map(fs::read).collect::<io::Result<Vec<_>>>()?;
    for (i, bytes) in data.iter().enumerate() {
        if saved(bytes).map_err(io::Error::other)? as usize != i {
            return Err(io::Error::other("样本档位或顺序不符"));
        }
        for (j, expected) in data.iter().enumerate() {
            let next = plan(bytes, j as u8).map_err(io::Error::other)?;
            if next.is_none() != (i == j)
                || next.as_ref().map_or(bytes.as_slice(), |v| v.as_slice()) != expected
            {
                return Err(io::Error::other(format!("转换 {i} -> {j} 与实测不符")));
            }
        }
    }
    println!("9/9 档位转换逐字节匹配，未写入固件");
    Ok(())
}
