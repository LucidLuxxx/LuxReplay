//! Optional append-only log in %APPDATA%\\LuxReplay\\luxreplay.log. Off by default: while
//! disabled, `log!` is a single atomic load (the message isn't even formatted) and no file is
//! created. Turn it on with `debug_log = true` in config.toml when diagnosing a problem.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static ENABLED: AtomicBool = AtomicBool::new(false);
static LOG: OnceLock<Mutex<File>> = OnceLock::new();

pub fn init(enabled: bool) {
    if !enabled {
        return;
    }
    let dir = crate::config::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("luxreplay.log");
    // start fresh once it gets big
    if std::fs::metadata(&path).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(f) = OpenOptions::new().create(true).append(true).open(&path) {
        if LOG.set(Mutex::new(f)).is_ok() {
            ENABLED.store(true, Ordering::Relaxed);
            write("---- started ----");
        }
    }
}

#[inline]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn write(msg: &str) {
    if let Some(m) = LOG.get() {
        if let Ok(mut f) = m.lock() {
            let _ = writeln!(f, "[{}] {}", crate::util::local_now().clock(), msg);
        }
    }
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        if $crate::logger::enabled() {
            $crate::logger::write(&format!($($arg)*))
        }
    };
}
