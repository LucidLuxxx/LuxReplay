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
mod debug;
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
    // The debug terminal doesn't need FFmpeg, and is most useful when something is wrong.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--debug") {
        // Opened by hand it logs right away; opened by a hotkey it waits, unless told otherwise.
        let has = |arg| args.iter().any(|a| a == arg);
        let minimized = has(debug::terminal::MINIMIZED);
        return debug::terminal::run(minimized, !minimized || has(debug::terminal::LOG_NOW));
    }
    if let Some(i) = args.iter().position(|a| a == debug::terminal::SAVE_LATER) {
        return debug::terminal::offer_to_save(args.get(i + 1));
    }
    if let Err(e) = ffmpeg::load() {
        app::fatal(&e);
        return;
    }
    if args.iter().any(|a| a == "--settings") {
        settings::run();
    } else {
        logger::init(config::Config::load().debug_log);
        // --autostart is what the Task Scheduler entry passes: if LuxReplay is already running
        // (e.g. the PC was just unlocked) it should do nothing instead of opening Settings.
        app::run(args.iter().any(|a| a == "--autostart"));
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("LuxReplay only runs on Windows.");
}
