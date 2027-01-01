//! LuxReplay: OBS's replay buffer as a small tray app.
#![windows_subsystem = "windows"]

mod autostart;
mod config;
mod engine;
mod hotkey;
mod monitors;
mod options;
mod overlay;
mod recorder;
mod runtime;
mod tools;
mod tray;
mod window;

use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    if std::env::args().any(|a| a == window::ARG) {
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
