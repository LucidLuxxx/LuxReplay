#![cfg_attr(windows, windows_subsystem = "windows")]
#![allow(non_snake_case)]

mod advice;
mod config;
mod encopts;
mod hdr;
mod hotkey;
mod logger;
mod mixer;
mod pacer;
mod ring;
mod util;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod encoder;
#[cfg(windows)]
mod ffmpeg;
#[cfg(windows)]
mod folderpick;
#[cfg(windows)]
mod mux;
#[cfg(windows)]
mod pipeline;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod system;
mod startup;

#[cfg(windows)]
fn main() {
    if let Err(e) = ffmpeg::load() {
        app::fatal(&e);
        return;
    }
    if std::env::args().any(|a| a == "--settings") {
        settings::run();
    } else {
        logger::init(config::Config::load().debug_log);
        // --autostart is what the Task Scheduler entry passes: if LuxReplay is already running
        // (e.g. the PC was just unlocked) it should do nothing instead of opening Settings.
        app::run(std::env::args().any(|a| a == "--autostart"));
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("LuxReplay only runs on Windows.");
}
