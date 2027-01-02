//! LuxReplay: OBS's replay buffer as a small tray app.
#![windows_subsystem = "windows"]

mod ask;
mod autostart;
mod config;
mod engine;
mod hardware;
mod hotkey;
mod monitors;
mod options;
mod overlay;
mod preset;
mod recorder;
mod runtime;
mod shell;
mod tools;
mod tray;
mod update;
mod window;

use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    if std::env::args().nth(1).is_some_and(|a| a == update::ARG) {
        update::run();
    } else if let Some(file) = preset::to_open() {
        preset::open(&file);
    } else if std::env::args().any(|a| a == window::ARG) {
        window::run();
    } else if std::env::args().any(|a| a == engine::ARG) {
        engine::run();
    } else if let Some(other) = tray::running() {
        tray::order(other, tray::WINDOW); // started twice: show the window of the first
    } else {
        tray::run();
    }
}

#[cfg(test)]
mod live_tests;
