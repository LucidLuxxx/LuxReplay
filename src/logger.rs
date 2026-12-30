//! Diagnostic messages. They have two possible readers, both off by default: the log file
//! %APPDATA%\\LuxReplay\\luxreplay.log (`debug_log = true` in config.toml) and an open debug
//! terminal (src/debug). Without either, `log!` is a single atomic load: the message isn't even
//! formatted.
//! The optimizer (src/optimize) keeps the messages of its own process for its report.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

const FILE: u8 = 1;
const TERMINAL: u8 = 2;
/// The optimizer (src/optimize) keeps the messages for its report.
const COLLECTED: u8 = 4;

static READERS: AtomicU8 = AtomicU8::new(0);
static LOG: OnceLock<Mutex<File>> = OnceLock::new();
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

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
            READERS.fetch_or(FILE, Ordering::Relaxed);
            write("---- started ----");
        }
    }
}

#[inline]
pub fn enabled() -> bool {
    READERS.load(Ordering::Relaxed) != 0
}

/// Is the log file on? For messages a debug terminal shows in a better way.
#[inline]
pub fn to_file() -> bool {
    READERS.load(Ordering::Relaxed) & FILE != 0
}

/// Is a debug terminal watching, or the optimizer at work? Everything that is only measured for them
/// hangs on this.
#[inline]
pub fn live() -> bool {
    READERS.load(Ordering::Relaxed) & (TERMINAL | COLLECTED) != 0
}

pub fn set_live(on: bool) {
    if on {
        READERS.fetch_or(TERMINAL, Ordering::Relaxed);
    } else {
        READERS.fetch_and(!TERMINAL, Ordering::Relaxed);
    }
}

/// Keep all messages of this process from now on: in memory, and in this file in case it ends badly.
pub fn collect(path: &std::path::Path) {
    if let Ok(f) = File::create(path) {
        if LOG.set(Mutex::new(f)).is_ok() {
            READERS.fetch_or(FILE, Ordering::Relaxed);
        }
    }
    READERS.fetch_or(COLLECTED, Ordering::Relaxed);
}

/// Let go of the log file, so that it can be deleted.
pub fn close_file() {
    READERS.fetch_and(!FILE, Ordering::Relaxed);
}

pub fn collected() -> Vec<String> {
    LINES.lock().map(|l| l.clone()).unwrap_or_default()
}

pub fn write(msg: &str) {
    let time = crate::util::local_now().clock();
    if let Some(m) = LOG.get() {
        if let Ok(mut f) = m.lock() {
            let _ = writeln!(f, "[{time}] {msg}");
        }
    }
    if READERS.load(Ordering::Relaxed) & COLLECTED != 0 {
        if let Ok(mut l) = LINES.lock() {
            l.push(format!("[{time}] {msg}"));
        }
    }
    #[cfg(windows)]
    if live() {
        crate::debug::link::send(crate::debug::link::Msg::Log { time, text: msg.to_string() });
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
