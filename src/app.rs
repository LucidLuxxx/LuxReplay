//! The always-running part: hidden window + tray icon + global hotkey. It never loads any GUI
//! toolkit; "Settings" launches this same exe with --settings in its own short-lived process.

use crate::config::{Config, CpuPriority, GpuPriority};
use crate::debug::{checks, link, terminal};
use crate::hotkey;
use crate::pipeline::Pipeline;
use crate::util;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;
use windows::core::{w, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentProcess, OpenProcess, ResetEvent, SetEvent, WaitForSingleObject, GetPriorityClass, ProcessPowerThrottling, SetPriorityClass,
    SetProcessInformation, ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS,
    HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_CREATION_FLAGS, PROCESS_SYNCHRONIZE,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
};
use windows::Wdk::Graphics::Direct3D::{
    D3DKMTGetProcessSchedulingPriorityClass, D3DKMTSetProcessSchedulingPriorityClass,
    D3DKMT_SCHEDULINGPRIORITYCLASS,
    D3DKMT_SCHEDULINGPRIORITYCLASS_ABOVE_NORMAL, D3DKMT_SCHEDULINGPRIORITYCLASS_BELOW_NORMAL,
    D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH, D3DKMT_SCHEDULINGPRIORITYCLASS_IDLE,
    D3DKMT_SCHEDULINGPRIORITYCLASS_NORMAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_RESTART: u32 = WM_APP + 2;
/// Sent by a debug terminal that wants reports; wParam is its process id.
const WM_DEBUG: u32 = WM_APP + 3;
/// Sent by the optimizer, which needs the graphics card for itself; wParam is its process id. Answers 1.
const WM_HOLD: u32 = WM_APP + 4;
const ID_HOTKEY: i32 = 1;
const ID_PAUSE_HOTKEY: i32 = 2;
const ID_DEBUG_TOGGLE_HOTKEY: i32 = 3;
const TIMER_CFG: usize = 1;
const TIMER_RESUME: usize = 2;
/// Only runs while a debug terminal is open.
const TIMER_DEBUG: usize = 3;
const IDM_SAVE: usize = 1001;
const IDM_SETTINGS: usize = 1002;
const IDM_FOLDER: usize = 1003;
const IDM_PAUSE: usize = 1004;
const IDM_EXIT: usize = 1005;
const IDM_DEBUG: usize = 1006;
const IDM_RESET: usize = 1007;
const IDM_OPTIMIZE: usize = 1008;

struct State {
    cfg: Config,
    cfg_mtime: Option<SystemTime>,
    pipeline: Option<Pipeline>,
    paused: bool,
    /// The optimizer is running: nothing is recorded until this process ends.
    held_by: Option<HANDLE>,
    last_error: Option<String>,
    /// Keys (in config.toml) of the hotkeys Windows didn't accept.
    refused_hotkeys: Vec<&'static str>,
    tick: u32,
    debug: DebugReports,
}

/// What the reports to an open debug terminal need to remember.
#[derive(Default)]
struct DebugReports {
    last: Option<link::Snapshot>,
    /// Changed settings that are checked in this many seconds.
    pending: Option<(Vec<String>, u32)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// For problems that make running pointless.
pub fn fatal(text: &str) {
    let text = wide(text);
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), w!("LuxReplay"), MB_OK | MB_ICONERROR);
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_wide<const N: usize>(dst: &mut [u16; N], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(N - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

fn cfg_mtime() -> Option<SystemTime> {
    std::fs::metadata(crate::config::config_path()).and_then(|m| m.modified()).ok()
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW::default();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid
}

/// The icon embedded in the exe (resource id 1, see build.rs), at the tray's small size.
fn load_icon() -> HICON {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let h = LoadImageW(
            Some(hinst.into()),
            PCWSTR(1 as *const u16), // MAKEINTRESOURCE(1)
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR | LR_SHARED,
        );
        match h {
            Ok(h) => HICON(h.0),
            Err(_) => LoadIconW(None, IDI_APPLICATION).unwrap_or_default(), // e.g. built without the icon
        }
    }
}

fn tray_add(hwnd: HWND) {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = load_icon();
    copy_wide(&mut nid.szTip, "LuxReplay");
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn tray_tip(hwnd: HWND, tip: &str) {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_TIP;
    copy_wide(&mut nid.szTip, tip);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn balloon(hwnd: HWND, title: &str, text: &str) {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
    copy_wide(&mut nid.szInfoTitle, title);
    copy_wide(&mut nid.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn register_hotkey(hwnd: HWND, id: i32, s: &str) -> bool {
    match hotkey::parse(s) {
        Some(h) if hotkey::is_acceptable(h) => unsafe {
            RegisterHotKey(Some(hwnd), id, HOT_KEY_MODIFIERS(h.modifiers) | MOD_NOREPEAT, h.vk).is_ok()
        },
        _ => false,
    }
}

fn unregister_hotkeys(hwnd: HWND) {
    for id in [ID_HOTKEY, ID_PAUSE_HOTKEY, ID_DEBUG_TOGGLE_HOTKEY] {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
    }
}

/// (Re)register all hotkeys and tell the user about any that Windows refused. All but the save
/// hotkey are optional: an empty setting just means none.
fn register_hotkeys(hwnd: HWND, st: &mut State) {
    unregister_hotkeys(hwnd); // all of them first, because two may have swapped their keys
    st.refused_hotkeys.clear();
    for (id, key, title, keys) in [
        (ID_HOTKEY, "hotkey", "Hotkey not available", &st.cfg.hotkey),
        (ID_PAUSE_HOTKEY, "pause_hotkey", "Pause hotkey not available", &st.cfg.pause_hotkey),
        (ID_DEBUG_TOGGLE_HOTKEY, "debug_toggle_hotkey", "Debug logging hotkey not available", &st.cfg.debug_toggle_hotkey),
    ] {
        if !keys.is_empty() && !register_hotkey(hwnd, id, keys) {
            st.refused_hotkeys.push(key);
            balloon(hwnd, title, &format!("{keys} is invalid or already used by another program."));
        }
    }
}

// ---- optimizer ----------------------------------------------------------------------------------

/// Ask a running recorder to stand aside until this process ends, and wait until it has.
pub fn hold_recorder() {
    let Some(recorder) = recorder_window() else { return };
    let mut answer = 0;
    unsafe {
        SendMessageTimeoutW(recorder, WM_HOLD, WPARAM(std::process::id() as usize), LPARAM(0), SMTO_NORMAL, 10_000, Some(&mut answer));
    }
    crate::log!("the running recorder {}", if answer == 1 { "stands aside" } else { "could not be stopped and takes part in the measurements" });
}

/// Run this process like the recorder itself.
pub fn use_recorder_priorities(cfg: &Config) {
    opt_out_of_power_throttling();
    apply_priority(cfg.cpu_priority);
    apply_gpu_priority(cfg.gpu_priority);
}

fn hold(hwnd: HWND, st: &mut State, pid: u32) -> bool {
    let Ok(process) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else { return false };
    if let Some(old) = st.held_by.replace(process) {
        unsafe {
            let _ = CloseHandle(old);
        }
    }
    stop_pipeline(st);
    tray_tip(hwnd, &idle_tip(st));
    true
}

/// Record again once the optimizer has ended, however it did.
fn release_hold(hwnd: HWND, st: &mut State) {
    let Some(process) = st.held_by.filter(|p| unsafe { WaitForSingleObject(*p, 0) } == WAIT_OBJECT_0) else { return };
    st.held_by = None;
    unsafe {
        let _ = CloseHandle(process);
    }
    start_pipeline(hwnd, st);
    tray_tip(hwnd, &idle_tip(st));
}

// ---- debug terminal -----------------------------------------------------------------------------

/// The window the debug terminal sends its request to, if LuxReplay is running.
pub fn recorder_window() -> Option<HWND> {
    unsafe { FindWindowW(&instance_name("LuxReplayHidden"), PCWSTR::null()) }.ok().filter(|h| !h.is_invalid())
}

/// Ask the recorder to report to the debug terminal running in this process.
pub fn request_reports(recorder: HWND) {
    unsafe {
        let _ = PostMessageW(Some(recorder), WM_DEBUG, WPARAM(std::process::id() as usize), LPARAM(0));
    }
}

fn start_reports(hwnd: HWND, st: &mut State, terminal_pid: u32) {
    if link::connect(terminal_pid).is_err() {
        return; // closed again already, or it asked twice
    }
    st.debug = DebugReports::default();
    link::send(link::Msg::Hello { version: env!("CARGO_PKG_VERSION").into(), pid: std::process::id() });
    if let Some(p) = &st.pipeline {
        link::send(link::Msg::Session { facts: p.facts() });
    }
    unsafe {
        SetTimer(Some(hwnd), TIMER_DEBUG, 1000, None);
    }
}

/// Once a second while a debug terminal is open.
fn report(hwnd: HWND, st: &mut State) {
    if !crate::logger::live() {
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_DEBUG);
        }
        st.debug = DebugReports::default();
        return;
    }
    let now = link::Snapshot {
        at_ms: crate::audio::now_hns() / 10_000,
        paused: st.paused || st.held_by.is_some(),
        error: st.last_error.clone().filter(|_| st.pipeline.is_none()),
        lost: link::lost(),
        rec: st.pipeline.as_ref().map(|p| p.numbers()),
    };
    let rates = st.debug.last.as_ref().and_then(|old| link::Rates::between(old, &now));
    link::send(link::Msg::Stats(now.clone()));
    if let Some((_, wait)) = &mut st.debug.pending {
        *wait = wait.saturating_sub(1);
    }
    if let Some((keys, _)) = st.debug.pending.take_if(|(_, wait)| *wait == 0) {
        let state = checks::State {
            paused: st.paused,
            error: now.error.as_deref(),
            recording: st.pipeline.as_ref().map(|p| &p.running).zip(now.rec.as_ref()),
            rates,
            refused_hotkeys: &st.refused_hotkeys,
            cpu_priority: cpu_priority_in_force(),
            gpu_priority: gpu_priority_in_force(),
        };
        link::send(link::Msg::Checked { checks: checks::check(&keys, &st.cfg, &state) });
    }
    st.debug.last = Some(now);
}

/// Tell an open debug terminal about changed settings, and check in a few seconds whether they work.
fn report_changes(st: &mut State, new: &Config, restart: bool) {
    let mut keys = checks::changed_keys(&st.cfg, new);
    let how = if st.paused {
        "Recording is paused, so this is used once you resume."
    } else if restart {
        "Recording restarts for this, and the replay buffer starts empty."
    } else {
        "No restart needed, the replay buffer is kept."
    };
    link::send(link::Msg::Changed { changes: checks::describe(&keys, &st.cfg, new), how: how.into() });
    if let Some((earlier, _)) = st.debug.pending.take() {
        keys.extend(earlier.into_iter().filter(|k| !keys.contains(k)).collect::<Vec<_>>());
    }
    st.debug.pending = Some((keys, 4));
}

fn cpu_priority_in_force() -> Option<CpuPriority> {
    let class = unsafe { GetPriorityClass(GetCurrentProcess()) };
    CpuPriority::ALL.into_iter().find(|p| cpu_class(*p).0 == class)
}

fn gpu_priority_in_force() -> Option<GpuPriority> {
    let mut class = D3DKMT_SCHEDULINGPRIORITYCLASS::default();
    let status = unsafe { D3DKMTGetProcessSchedulingPriorityClass(GetCurrentProcess(), &mut class) };
    GpuPriority::ALL.into_iter().find(|p| status.0 >= 0 && gpu_class(*p) == class)
}

/// Pause or resume recording (tray menu or pause hotkey). The state is remembered across restarts.
/// From the hotkey there's also a beep (if beeps are on), since you can't see the tray in a game.
fn toggle_pause(hwnd: HWND, st: &mut State, from_hotkey: bool) {
    st.paused = !st.paused;
    crate::config::save_paused(st.paused);
    if st.paused {
        stop_pipeline(st);
    } else {
        st.last_error = None;
        start_pipeline(hwnd, st);
    }
    tray_tip(hwnd, &idle_tip(st));
    if from_hotkey {
        if st.cfg.notify_sound {
            unsafe {
                let _ = MessageBeep(if st.paused { MB_ICONEXCLAMATION } else { MB_ICONASTERISK });
            }
        }
        balloon(hwnd, "LuxReplay", if st.paused { "Recording paused." } else { "Recording resumed." });
    }
}

fn idle_tip(st: &State) -> String {
    if st.held_by.is_some() {
        "LuxReplay - optimizing, not recording".to_string()
    } else if st.paused {
        "LuxReplay - paused".to_string()
    } else if let Some(e) = &st.last_error {
        format!("LuxReplay - problem: {}", e.chars().take(60).collect::<String>())
    } else {
        format!(
            "LuxReplay - last {} saved with {}",
            util::fmt_mmss(st.cfg.replay_seconds),
            st.cfg.hotkey
        )
    }
}

fn start_pipeline(hwnd: HWND, st: &mut State) {
    if st.paused || st.held_by.is_some() {
        return;
    }
    match Pipeline::start(&st.cfg) {
        Ok(p) => {
            crate::log!("recording started: {}", p.summary);
            if crate::logger::live() {
                link::send(link::Msg::Session { facts: p.facts() });
            }
            if let Some(w) = &p.warning {
                balloon(hwnd, "LuxReplay", w);
            }
            st.pipeline = Some(p);
            st.last_error = None;
        }
        Err(e) => {
            crate::log!("could not start recording: {}", e);
            // It is retried every few seconds; say so only once.
            if st.last_error.as_ref() != Some(&e) {
                balloon(hwnd, "LuxReplay can't record", &e);
            }
            st.last_error = Some(e);
        }
    }
}

fn stop_pipeline(st: &mut State) {
    if let Some(p) = st.pipeline.take() {
        p.stop();
    }
}

fn do_save(hwnd: HWND, st: &mut State) {
    let Some(p) = &st.pipeline else {
        balloon(hwnd, "LuxReplay", if st.held_by.is_some() { "Not recording while your PC is being tested." } else { "Not recording right now." });
        return;
    };
    let dir = std::path::PathBuf::from(&st.cfg.save_dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = util::unique_path(&dir, &util::local_now().file_stem(&st.cfg.file_prefix), st.cfg.record_format.extension());
    let started = std::time::Instant::now();
    match p.save(st.cfg.replay_seconds, st.cfg.record_format, &path) {
        Ok(info) => {
            crate::log!(
                "saved {} ({:.1}s, {:.1} MB, took {} ms)",
                path.display(),
                info.seconds,
                info.bytes as f64 / 1e6,
                started.elapsed().as_millis()
            );
            if st.cfg.notify_sound {
                unsafe {
                    let _ = MessageBeep(MB_OK);
                }
            }
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let len = util::fmt_mmss(info.seconds.round() as u32);
            if info.audio_wanted && info.audio_frames == 0 {
                balloon(
                    hwnd,
                    "Clip saved WITHOUT sound",
                    &format!("{} ({}) - audio capture isn't delivering sound. Set debug_log = true in config.toml to find out why.", name, len),
                );
            } else if info.mic_missing {
                balloon(
                    hwnd,
                    "Clip saved (no microphone)",
                    &format!("{} ({}) - mic unavailable; check Windows Settings > Privacy > Microphone.", name, len),
                );
            } else {
                balloon(hwnd, "Clip saved", &format!("{} ({})", name, len));
            }
        }
        Err(e) => {
            crate::log!("save failed: {}", e);
            balloon(hwnd, "Couldn't save clip", &e);
        }
    }
}

fn cpu_class(p: CpuPriority) -> PROCESS_CREATION_FLAGS {
    match p {
        CpuPriority::Idle => IDLE_PRIORITY_CLASS,
        CpuPriority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
        CpuPriority::Normal => NORMAL_PRIORITY_CLASS,
        CpuPriority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
        CpuPriority::High => HIGH_PRIORITY_CLASS,
    }
}

/// Apply the recorder process CPU priority live.
fn apply_priority(p: CpuPriority) {
    let class = cpu_class(p);
    let set_result = unsafe { SetPriorityClass(GetCurrentProcess(), class) };
    let actual = unsafe { GetPriorityClass(GetCurrentProcess()) };
    let actual_name = match actual {
        value if value == IDLE_PRIORITY_CLASS.0 => "Idle",
        value if value == BELOW_NORMAL_PRIORITY_CLASS.0 => "Below Normal",
        value if value == NORMAL_PRIORITY_CLASS.0 => "Normal",
        value if value == ABOVE_NORMAL_PRIORITY_CLASS.0 => "Above Normal",
        value if value == HIGH_PRIORITY_CLASS.0 => "High",
        0 => "unavailable",
        _ => "unknown",
    };
    match (set_result, actual) {
        (Ok(()), value) if value == class.0 => {
            crate::log!("CPU priority: requested {:?}; SetPriorityClass succeeded; Windows reports {}", p, actual_name);
        }
        (Ok(()), 0) => crate::log!("CPU priority: requested {:?}; SetPriorityClass succeeded, but GetPriorityClass failed", p),
        (Ok(()), _) => crate::log!("CPU priority: requested {:?}; SetPriorityClass succeeded, but Windows reports {} (0x{:08X})", p, actual_name, actual),
        (Err(e), _) => crate::log!("CPU priority: requested {:?}; SetPriorityClass failed: {}; Windows reports {} (0x{:08X})", p, e, actual_name, actual),
    }
}

fn opt_out_of_power_throttling() {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    unsafe {
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

fn gpu_class(p: GpuPriority) -> D3DKMT_SCHEDULINGPRIORITYCLASS {
    match p {
        GpuPriority::Idle => D3DKMT_SCHEDULINGPRIORITYCLASS_IDLE,
        GpuPriority::BelowNormal => D3DKMT_SCHEDULINGPRIORITYCLASS_BELOW_NORMAL,
        GpuPriority::Normal => D3DKMT_SCHEDULINGPRIORITYCLASS_NORMAL,
        GpuPriority::AboveNormal => D3DKMT_SCHEDULINGPRIORITYCLASS_ABOVE_NORMAL,
        GpuPriority::High => D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH,
    }
}

fn apply_gpu_priority(p: GpuPriority) {
    let class = gpu_class(p);
    let status = unsafe {
        D3DKMTSetProcessSchedulingPriorityClass(GetCurrentProcess(), class)
    };
    if status.0 < 0 {
        crate::log!(
            "GPU process priority: requested {:?}; D3DKMT setter failed with NTSTATUS 0x{:08X} (often access denied without elevation)",
            p,
            status.0 as u32
        );
    } else {
        let mut actual = D3DKMT_SCHEDULINGPRIORITYCLASS::default();
        let read_status = unsafe {
            D3DKMTGetProcessSchedulingPriorityClass(GetCurrentProcess(), &mut actual)
        };
        if read_status.0 < 0 {
            crate::log!(
                "GPU process priority: requested {:?}; setter succeeded; readback failed with NTSTATUS 0x{:08X}",
                p,
                read_status.0 as u32
            );
        } else {
            let actual_name = match actual {
                D3DKMT_SCHEDULINGPRIORITYCLASS_IDLE => "Idle",
                D3DKMT_SCHEDULINGPRIORITYCLASS_BELOW_NORMAL => "Below Normal",
                D3DKMT_SCHEDULINGPRIORITYCLASS_NORMAL => "Normal",
                D3DKMT_SCHEDULINGPRIORITYCLASS_ABOVE_NORMAL => "Above Normal",
                D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH => "High",
                _ => "unknown",
            };
            crate::log!(
                "GPU process priority: requested {:?}; D3DKMT setter succeeded; Windows reports {} ({}){}",
                p,
                actual_name,
                actual.0,
                if actual == class { "" } else { " (mismatch)" }
            );
        }
    }
}

fn reload_config(hwnd: HWND, st: &mut State) {
    let new = Config::load();
    if new == st.cfg {
        return;
    }
    let restart = new.needs_restart(&st.cfg);
    if crate::logger::live() {
        report_changes(st, &new, restart);
    }
    if new.cpu_priority != st.cfg.cpu_priority {
        apply_priority(new.cpu_priority);
    }
    if new.gpu_priority != st.cfg.gpu_priority {
        apply_gpu_priority(new.gpu_priority);
    }
    st.cfg = new;
    let started = std::time::Instant::now();
    register_hotkeys(hwnd, st);
    if restart {
        st.last_error = None;
        stop_pipeline(st);
        start_pipeline(hwnd, st);
    } else if let Some(p) = &mut st.pipeline {
        p.set_limits(&st.cfg);
        p.set_mic_boost(st.cfg.mic_boost_percent);
    }
    crate::log!("new settings applied in {} ms", started.elapsed().as_millis());
    tray_tip(hwnd, &idle_tip(st));
}

/// Names Windows knows this program by. Development aid: debug builds started with LUXREPLAY_INSTANCE
/// set don't get in the way of an installed LuxReplay (set APPDATA too, for separate settings).
pub fn instance_name(name: &str) -> HSTRING {
    #[cfg(debug_assertions)]
    if let Ok(instance) = std::env::var("LUXREPLAY_INSTANCE") {
        return HSTRING::from(format!("{name}-{instance}"));
    }
    HSTRING::from(name)
}

/// Signalled when LuxReplay exits, so an open Settings window (a separate process) closes with it.
pub fn quit_event() -> Option<HANDLE> {
    unsafe { CreateEventW(None, true, false, &instance_name("Local\\LuxReplayQuit")) }.ok()
}

fn close_settings_windows() {
    if let Some(ev) = quit_event() {
        unsafe {
            let _ = SetEvent(ev);
        }
    }
}

/// Let the tray menu follow the Windows light/dark setting. There is no documented way for classic
/// menus; these two uxtheme functions (by ordinal, Windows 10 1903+) are what other tray apps use.
/// If they are missing the menu simply stays light.
fn follow_system_theme() {
    unsafe {
        let Ok(ux) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        let by_ordinal = |n: usize| GetProcAddress(ux, PCSTR(n as *const u8));
        if let (Some(set_mode), Some(flush)) = (by_ordinal(135), by_ordinal(136)) {
            const ALLOW_DARK: i32 = 1;
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            let flush: extern "system" fn() = std::mem::transmute(flush);
            set_mode(ALLOW_DARK);
            flush();
        }
    }
}

/// A new config.toml with the defaults, and the encoder settings that suit this PC.
fn create_config() -> (Config, std::io::Result<()>) {
    let mut cfg = Config::load();
    cfg.set_encoder_settings(crate::system::default_encoder_settings(&cfg));
    let saved = cfg.save();
    (cfg, saved)
}

/// "Reset to default" in the tray menu: asks first, then starts over with a new config.toml.
/// Must be called without borrowing STATE, because messages are handled while the question is open.
fn reset_to_default(hwnd: HWND) {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, Ordering::Relaxed) {
        return; // the question is already on the screen
    }
    let answer = unsafe {
        MessageBoxW(
            None,
            w!("Reset all LuxReplay settings to their defaults?\n\n\
                This deletes your settings file and creates a new one. It resets everything, including your hotkeys, \
                save folder and \"Start with Windows\". This can't be undone.\n\n\
                Your saved clips are not touched. The current replay buffer may be lost."),
            w!("LuxReplay - Reset to default"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND,
        )
    };
    ASKING.store(false, Ordering::Relaxed);
    if answer != IDYES || STATE.with(|s| s.borrow().is_none()) {
        return; // (no state: LuxReplay was closed in the meantime)
    }
    // An open Settings window still shows the old settings, and Apply would bring them back.
    close_settings_windows();
    if let Some(ev) = quit_event() {
        unsafe {
            let _ = ResetEvent(ev); // windows opened from now on stay open
        }
    }
    let mut problem = None;
    match std::fs::remove_file(crate::config::config_path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => problem = Some(format!("The settings file could not be deleted: {e}")),
        _ => {
            if let Err(e) = create_config().1 {
                problem = Some(format!("The new settings file could not be written: {e}"));
            }
            // The startup entry of another copy of LuxReplay is not ours to remove.
            let startup = crate::startup::status();
            if startup.enabled && !startup.stale {
                if let Err(e) = crate::startup::set(false) {
                    problem = Some(format!("Your settings were reset, but \"Start with Windows\" could not be switched off: {e}"));
                }
            }
        }
    }
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.cfg_mtime = cfg_mtime();
            reload_config(hwnd, st);
            match &problem {
                Some(p) => {
                    crate::log!("reset to default: {}", p);
                    balloon(hwnd, "Reset to default", p);
                }
                None => balloon(hwnd, "LuxReplay", &format!("All settings are back to their defaults. Press {} to save a clip.", st.cfg.hotkey)),
            }
        }
    });
}

fn launch_settings(page: Option<&str>) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--settings").args(page).spawn();
    }
}

/// Open the debug terminal, or bring it to the front if it is open already; see src/debug.
pub fn launch_debug_terminal() -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?).arg("--debug").spawn().map(|_| ())
}

/// Open the debug terminal and start logging. From the hotkey, so probably in the middle of a game:
/// the window must not take the focus.
fn launch_debug_terminal_logging() {
    use std::os::windows::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return };
    let mut c = std::process::Command::new(exe);
    c.args(["--debug", terminal::LOG_NOW]).show_window(SW_SHOWMINNOACTIVE.0 as u16);
    if let Err(e) = c.spawn() {
        crate::log!("could not open the debug terminal: {}", e);
    }
}

fn open_folder(dir: &str) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
}

unsafe fn show_menu(hwnd: HWND) {
    follow_system_theme();
    let paused = STATE.with(|s| s.borrow().as_ref().map(|s| s.paused).unwrap_or(false));
    let hk = STATE.with(|s| s.borrow().as_ref().map(|s| s.cfg.hotkey.clone()).unwrap_or_default());
    let menu = CreatePopupMenu().unwrap();
    let save = wide(&format!("Save clip now\t{}", hk));
    let _ = AppendMenuW(menu, MF_STRING, IDM_SAVE, PCWSTR(save.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, IDM_SETTINGS, w!("Settings..."));
    let _ = AppendMenuW(menu, MF_STRING, IDM_OPTIMIZE, w!("Optimize for this PC..."));
    let _ = AppendMenuW(menu, MF_STRING, IDM_FOLDER, w!("Open clips folder"));
    let _ = AppendMenuW(menu, MF_STRING, IDM_DEBUG, w!("Debug terminal..."));
    let _ = AppendMenuW(
        menu,
        if paused { MF_STRING | MF_CHECKED } else { MF_STRING },
        IDM_PAUSE,
        w!("Pause recording"),
    );
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, IDM_RESET, w!("Reset to default..."));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, w!("Exit"));
    let mut pt = windows::Win32::Foundation::POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd); // required so the menu closes when clicking elsewhere
    let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, Some(0), hwnd, None);
    let _ = DestroyMenu(menu);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            match wp.0 as i32 {
                ID_DEBUG_TOGGLE_HOTKEY => {
                    // Without a terminal, one key press is enough to open it and start.
                    if !link::toggle_logging() {
                        launch_debug_terminal_logging();
                    }
                }
                id => STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        if id == ID_PAUSE_HOTKEY {
                            toggle_pause(hwnd, st, true);
                        } else {
                            do_save(hwnd, st);
                        }
                    }
                }),
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            // Back from sleep: the display, GPU and audio devices have been reset underneath us.
            // Give Windows a few seconds to settle, then restart capture from scratch.
            if wp.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                SetTimer(Some(hwnd), TIMER_RESUME, 4000, None);
            }
            LRESULT(1) // TRUE
        }
        WM_TIMER if wp.0 == TIMER_RESUME => {
            let _ = KillTimer(Some(hwnd), TIMER_RESUME);
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if !st.paused {
                        stop_pipeline(st);
                        start_pipeline(hwnd, st);
                        tray_tip(hwnd, &idle_tip(st));
                    }
                }
            });
            LRESULT(0)
        }
        WM_DEBUG => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    start_reports(hwnd, st, wp.0 as u32);
                }
            });
            LRESULT(0)
        }
        WM_HOLD => {
            let held = STATE.with(|s| s.try_borrow_mut().is_ok_and(|mut s| s.as_mut().is_some_and(|st| hold(hwnd, st, wp.0 as u32))));
            LRESULT(held as isize)
        }
        WM_TIMER if wp.0 == TIMER_DEBUG => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    report(hwnd, st);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_CFG => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    release_hold(hwnd, st);
                    let m = cfg_mtime();
                    if m != st.cfg_mtime {
                        st.cfg_mtime = m;
                        reload_config(hwnd, st);
                    }
                    // HDR switched on/off (Win+Alt+B, or a game toggling it): the capture format has to
                    // change, which needs a restart of the capture pipeline.
                    st.tick = st.tick.wrapping_add(1);
                    if st.tick % 2 == 0 && !st.paused {
                        let flipped = st.pipeline.as_ref().map(|p| p.hdr() != crate::capture::monitor_is_hdr(st.cfg.monitor)).unwrap_or(false);
                        if flipped {
                            stop_pipeline(st);
                            start_pipeline(hwnd, st);
                            tray_tip(hwnd, &idle_tip(st));
                        }
                    }
                    // e.g. the graphics driver was updated or crashed: start over
                    if let Some(why) = st.pipeline.as_ref().and_then(|p| p.failure()) {
                        stop_pipeline(st);
                        st.last_error = Some(why);
                    }
                    // a failed start (e.g. encoder busy) is retried every few seconds
                    if st.tick % 4 == 0 && st.pipeline.is_none() && !st.paused && st.last_error.is_some() {
                        start_pipeline(hwnd, st);
                        tray_tip(hwnd, &idle_tip(st));
                    }
                }
            });
            LRESULT(0)
        }
        WM_TRAY => {
            match (lp.0 as u32) & 0xFFFF {
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                WM_LBUTTONDBLCLK => launch_settings(None),
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wp.0 & 0xFFFF {
                IDM_SAVE => STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        do_save(hwnd, st);
                    }
                }),
                IDM_SETTINGS => launch_settings(None),
                IDM_OPTIMIZE => launch_settings(Some(crate::settings::OPTIMIZE)),
                IDM_DEBUG => {
                    let _ = launch_debug_terminal();
                }
                IDM_FOLDER => STATE.with(|s| {
                    if let Some(st) = s.borrow().as_ref() {
                        open_folder(&st.cfg.save_dir);
                    }
                }),
                IDM_PAUSE => STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        toggle_pause(hwnd, st, false);
                    }
                }),
                IDM_RESET => reset_to_default(hwnd),
                IDM_EXIT => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_RESTART => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if !st.paused {
                        stop_pipeline(st);
                        start_pipeline(hwnd, st);
                        tray_tip(hwnd, &idle_tip(st));
                    }
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            unregister_hotkeys(hwnd);
            let nid = tray_data(hwnd);
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            STATE.with(|s| {
                if let Some(mut st) = s.borrow_mut().take() {
                    stop_pipeline(&mut st);
                }
            });
            close_settings_windows();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn run(autostart: bool) {
    unsafe {
        // Only one recorder at a time.
        let name = instance_name("Local\\LuxReplaySingleInstance");
        let _mutex = CreateMutexW(None, true, &name);
        if windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
            if !autostart {
                launch_settings(None); // starting it a second time by hand just opens the settings
            }
            return;
        }
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);

        let hinst = GetModuleHandleW(None).unwrap();
        let class = instance_name("LuxReplayHidden");
        let class = PCWSTR(class.as_ptr());
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("LuxReplay"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("create window");

        let mut cfg = Config::load();
        if crate::config::needs_encoder_settings() {
            // New installation or an update from 1.1: start with the encoder this PC has.
            cfg = create_config().0;
        }
        if let Some(ev) = quit_event() {
            let _ = ResetEvent(ev); // the handle stays open on purpose, that keeps the event alive
        }
        opt_out_of_power_throttling();
        apply_priority(cfg.cpu_priority);
        apply_gpu_priority(cfg.gpu_priority);
        tray_add(hwnd);
        let mut st = State {
            cfg_mtime: cfg_mtime(),
            refused_hotkeys: Vec::new(),
            debug: DebugReports::default(),
            cfg,
            pipeline: None,
            paused: crate::config::load_paused(),
            held_by: None,
            last_error: None,
            tick: 0,
        };
        register_hotkeys(hwnd, &mut st);
        start_pipeline(hwnd, &mut st);
        tray_tip(hwnd, &idle_tip(&st));
        if st.pipeline.is_some() {
            balloon(hwnd, "LuxReplay is recording", &format!("Press {} to save the last {}.", st.cfg.hotkey, util::fmt_mmss(st.cfg.replay_seconds)));
        } else if st.paused {
            balloon(hwnd, "LuxReplay is paused", "Recording stays off until you choose Pause recording again in the tray menu.");
        }
        STATE.with(|s| *s.borrow_mut() = Some(st));
        SetTimer(Some(hwnd), TIMER_CFG, 1500, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
