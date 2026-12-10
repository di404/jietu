//! 日志写到 ~/Library/Logs/Jietu.log（其他平台写到数据目录），方便排查用户遇到的问题。

use std::io::Write;
use std::path::PathBuf;

fn path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let home = PathBuf::from(home);
    if cfg!(target_os = "macos") {
        Some(home.join("Library/Logs/Jietu.log"))
    } else {
        Some(home.join(".jietu.log"))
    }
}

pub fn write(s: &str) {
    let line = format!("{} {}\n", chrono::Local::now().format("%m-%d %H:%M:%S%.3f"), s);
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    let Some(p) = path() else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = f.write_all(line.as_bytes());
    }
}
