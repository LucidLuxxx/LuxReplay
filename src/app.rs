//! The always-running part: hidden window + tray icon + global hotkey. It never loads any GUI
//! toolkit; "Settings" launches this same exe with --settings in its own short-lived process.

use crate::config::{Config, CpuPriority, GpuPriority};
use crate::hotkey;
use crate::pipeline::Pipeline;
use crate::util;
use std::cell::RefCell;
use std::time::SystemTime;
use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentProcess, ResetEvent, SetEvent, GetPriorityClass, ProcessPowerThrottling, SetPriorityClass,
    SetProcessInformation, ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS,
    HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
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
const ID_HOTKEY: i32 = 1;
const ID_PAUSE_HOTKEY: i32 = 2;
const TIMER_CFG: usize = 1;
const TIMER_RESUME: usize = 2;
const IDM_SAVE: usize = 1001;
const IDM_SETTINGS: usize = 1002;
const IDM_FOLDER: usize = 1003;
const IDM_PAUSE: usize = 1004;
const IDM_EXIT: usize = 1005;

struct State {
    cfg: Config,
    cfg_mtime: Option<SystemTime>,
    pipeline: Option<Pipeline>,
    paused: bool,
    last_error: Option<String>,
    hotkey_ok: bool,
    tick: u32,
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
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), id);
    }
    match hotkey::parse(s) {
        Some(h) if hotkey::is_acceptable(h) => unsafe {
            RegisterHotKey(Some(hwnd), id, HOT_KEY_MODIFIERS(h.modifiers) | MOD_NOREPEAT, h.vk).is_ok()
        },
        _ => false,
    }
}

/// (Re)register both hotkeys and tell the user about any that Windows refused. The pause hotkey is
/// optional: an empty setting just means none.
fn register_hotkeys(hwnd: HWND, st: &mut State) {
    st.hotkey_ok = register_hotkey(hwnd, ID_HOTKEY, &st.cfg.hotkey);
    if !st.hotkey_ok {
        balloon(hwnd, "Hotkey not available", &format!("{} is invalid or already used by another program.", st.cfg.hotkey));
    }
    if st.cfg.pause_hotkey.is_empty() {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), ID_PAUSE_HOTKEY);
        }
    } else if !register_hotkey(hwnd, ID_PAUSE_HOTKEY, &st.cfg.pause_hotkey) {
        balloon(hwnd, "Pause hotkey not available", &format!("{} is invalid or already used by another program.", st.cfg.pause_hotkey));
    }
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
    if st.paused {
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
    if st.paused {
        return;
    }
    match Pipeline::start(&st.cfg) {
        Ok(p) => {
            crate::log!("recording started: {}", p.summary);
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
        balloon(hwnd, "LuxReplay", "Not recording right now.");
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

/// Apply the recorder process CPU priority live.
fn apply_priority(p: CpuPriority) {
    let class = match p {
        CpuPriority::Idle => IDLE_PRIORITY_CLASS,
        CpuPriority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
        CpuPriority::Normal => NORMAL_PRIORITY_CLASS,
        CpuPriority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
        CpuPriority::High => HIGH_PRIORITY_CLASS,
    };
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

fn apply_gpu_priority(p: GpuPriority) {
    let class: D3DKMT_SCHEDULINGPRIORITYCLASS = match p {
        GpuPriority::Idle => D3DKMT_SCHEDULINGPRIORITYCLASS_IDLE,
        GpuPriority::BelowNormal => D3DKMT_SCHEDULINGPRIORITYCLASS_BELOW_NORMAL,
        GpuPriority::Normal => D3DKMT_SCHEDULINGPRIORITYCLASS_NORMAL,
        GpuPriority::AboveNormal => D3DKMT_SCHEDULINGPRIORITYCLASS_ABOVE_NORMAL,
        GpuPriority::High => D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH,
    };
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
    if new.cpu_priority != st.cfg.cpu_priority {
        apply_priority(new.cpu_priority);
    }
    if new.gpu_priority != st.cfg.gpu_priority {
        apply_gpu_priority(new.gpu_priority);
    }
    let restart = new.needs_restart(&st.cfg);
    st.cfg = new;
    register_hotkeys(hwnd, st);
    if restart {
        st.last_error = None;
        stop_pipeline(st);
        start_pipeline(hwnd, st);
    } else if let Some(p) = &st.pipeline {
        p.set_limits(&st.cfg);
        p.set_mic_boost(st.cfg.mic_boost_percent);
    }
    tray_tip(hwnd, &idle_tip(st));
}

/// Signalled when LuxReplay exits, so an open Settings window (a separate process) closes with it.
pub fn quit_event() -> Option<HANDLE> {
    unsafe { CreateEventW(None, true, false, w!("Local\\LuxReplayQuit")) }.ok()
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

fn launch_settings() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--settings").spawn();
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
    let _ = AppendMenuW(menu, MF_STRING, IDM_FOLDER, w!("Open clips folder"));
    let _ = AppendMenuW(
        menu,
        if paused { MF_STRING | MF_CHECKED } else { MF_STRING },
        IDM_PAUSE,
        w!("Pause recording"),
    );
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
            let id = wp.0 as i32;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if id == ID_PAUSE_HOTKEY {
                        toggle_pause(hwnd, st, true);
                    } else {
                        do_save(hwnd, st);
                    }
                }
            });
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
        WM_TIMER if wp.0 == TIMER_CFG => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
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
                WM_LBUTTONDBLCLK => launch_settings(),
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
                IDM_SETTINGS => launch_settings(),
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
            let _ = UnregisterHotKey(Some(hwnd), ID_HOTKEY);
            let _ = UnregisterHotKey(Some(hwnd), ID_PAUSE_HOTKEY);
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
        let _mutex = CreateMutexW(None, true, w!("Local\\LuxReplaySingleInstance"));
        if windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
            if !autostart {
                launch_settings(); // starting it a second time by hand just opens the settings
            }
            return;
        }
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);

        let hinst = GetModuleHandleW(None).unwrap();
        let class = w!("LuxReplayHidden");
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
        if !crate::config::has_encoder_settings() {
            // New installation or an update from 1.1: start with the encoder this PC has.
            cfg.set_encoder_settings(crate::system::default_encoder_settings(&cfg));
            let _ = cfg.save();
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
            hotkey_ok: true,
            cfg,
            pipeline: None,
            paused: crate::config::load_paused(),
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
