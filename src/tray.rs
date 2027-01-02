//! The program that stays: an icon in the tray, the hotkeys, and the recorder's keeper (see engine.rs).
//!
//! The window with the settings is a process of its own, so that nothing of it stays in memory once it is closed. It
//! talks to this one with window messages, and reads the state from the title of the (invisible) window here.

use crate::config::{Config, Hotkey};
use crate::engine::{self, Event, Task};
use crate::overlay::{Overlay, Tell};
use crate::runtime;
use crate::update::{self, Update};
use std::cell::RefCell;
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("LuxReplayTray");

const WM_TRAY: u32 = WM_APP + 1;
/// From the recorder's thread; lParam is a `Box<Event>`.
const WM_EVENT: u32 = WM_APP + 2;
/// From the window: one of the commands below as wParam.
const WM_ORDER: u32 = WM_APP + 3;

pub const SAVE: usize = 1;
pub const PAUSE: usize = 2;
/// The settings have changed.
pub const RELOAD: usize = 3;
pub const WINDOW: usize = 4;
pub const FOLDER: usize = 5;
pub const EXIT: usize = 6;
pub const OVERLAY: usize = 7;
/// Test My Game, or not after all.
pub const TEST: usize = 8;
pub const CANCEL_TEST: usize = 9;
/// What the key of the test does.
pub const TEST_KEY: usize = 14;
/// From the test itself: it needs the recorder off, then on, and then no longer.
pub const TEST_OFF: usize = 10;
pub const TEST_ON: usize = 11;
pub const TEST_END: usize = 12;
/// The key of the test isn't needed any more.
pub const TEST_FREE: usize = 13;
/// A newer version has been downloaded.
const UPDATE: usize = 15;

/// Later than this after the start, an update waits for the next one: a new replay would begin in the middle of a game.
const UPDATE_WITHIN: Duration = Duration::from_secs(120);

const HOTKEY: i32 = 1;
const OVERLAY_HOTKEY: i32 = 2;
const PAUSE_HOTKEY: i32 = 3;
const TEST_HOTKEY: i32 = 4;

struct App {
    cfg: Config,
    tasks: Sender<Task>,
    overlay: Overlay,
    /// By the user.
    paused: bool,
    /// Test My Game decides whether something is recorded, whatever the user has chosen.
    test: Option<bool>,
    text: String,
    taskbar_created: u32,
    started: Instant,
}

impl App {
    fn off(&self) -> bool {
        self.test.map_or(self.paused, |on| !on)
    }

    fn stop(&self) {
        let _ = self.tasks.send(Task::Stop);
        self.overlay.tell(Tell::Recording(Vec::new()));
    }
}

/// Ready to be installed.
static FOUND: Mutex<Option<Update>> = Mutex::new(None);

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

/// The running program, if there is one.
pub fn running() -> Option<HWND> {
    unsafe { FindWindowW(CLASS, PCWSTR::null()) }.ok().filter(|h| !h.is_invalid())
}

pub fn order(to: HWND, what: usize) {
    unsafe {
        let _ = PostMessageW(Some(to), WM_ORDER, WPARAM(what), LPARAM(0));
    }
}

/// Lets the program of this window put something in front, which Windows allows only the one that is in use.
pub fn let_forward(of: HWND) {
    unsafe {
        let mut process = 0;
        GetWindowThreadProcessId(of, Some(&mut process));
        let _ = AllowSetForegroundWindow(process);
    }
}

/// What the recorder does, in words.
pub fn state(of: HWND) -> String {
    let mut text = [0u16; 512];
    let n = unsafe { GetWindowTextW(of, &mut text) };
    String::from_utf16_lossy(&text[..n as usize])
}

pub fn run() {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() };
        RegisterClassW(&class);
        // (Not a message-only window: those don't hear that the taskbar was restarted.)
        let Ok(hwnd) = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!("Starting"), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None) else { return };
        let target = hwnd.0 as isize;
        let (tasks, worker) = engine::start(move |e| {
            let p = Box::into_raw(Box::new(e));
            if PostMessageW(Some(HWND(target as _)), WM_EVENT, WPARAM(0), LPARAM(p as isize)).is_err() {
                drop(Box::from_raw(p));
            }
        });
        let cfg = Config::load();
        let first = !cfg.start_minimized || !runtime::ready();
        let look = cfg.auto_update && runtime::ready();
        let overlay = Overlay::new(&cfg);
        APP.set(Some(App { cfg, tasks, overlay, paused: false, test: None, text: "Starting".into(), taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")), started: Instant::now() }));
        icon(hwnd, NIM_ADD, "LuxReplay", None);
        register(hwnd);
        begin(hwnd);
        if first {
            open_window();
        }
        if let Some((title, text)) = update::outcome() {
            balloon(hwnd, NIM_MODIFY, "LuxReplay", Some((&title, &text)), NIIF_INFO);
        }
        if look {
            std::thread::spawn(move || {
                if let Some(u) = update::find() {
                    *FOUND.lock().unwrap() = Some(u);
                    order(HWND(target as _), UPDATE);
                }
            });
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        icon(hwnd, NIM_DELETE, "", None);
        with(|a| a.tasks.send(Task::Exit));
        let _ = worker.join();
    }
}

fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.borrow_mut().as_mut().map(f))
}

fn set_text(hwnd: HWND, text: &str) {
    with(|a| a.text = text.into());
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
    }
    icon(hwnd, NIM_MODIFY, &format!("LuxReplay\n{text}"), None);
}

/// Starts recording with the current settings, unless it is paused.
fn begin(hwnd: HWND) {
    let text = with(|a| {
        if !runtime::ready() {
            "OBS has to be downloaded first"
        } else if a.off() {
            if a.test.is_some() { "Paused for the test" } else { "Paused" }
        } else {
            let _ = a.tasks.send(Task::Start);
            "Starting"
        }
    });
    set_text(hwnd, text.unwrap_or_default());
}

fn register(hwnd: HWND) {
    let Some(keys) = with(|a| [(HOTKEY, a.cfg.hotkey), (OVERLAY_HOTKEY, a.cfg.overlay_hotkey), (PAUSE_HOTKEY, a.cfg.pause_hotkey)]) else { return };
    for (id, key) in keys {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), id);
            if key.key != 0 && RegisterHotKey(Some(hwnd), id, key.modifiers(), key.key).is_err() {
                icon(hwnd, NIM_MODIFY, "LuxReplay", Some(("Hotkey not available", &format!("{} is already in use. Choose another one in the settings.", key.label()))));
            }
        }
    }
}

/// Takes the first key that no other program has, from F8 on, and says which.
fn take_test_key(hwnd: HWND) -> String {
    free_test_key(hwnd);
    let keys = (0x77..=0x7A).chain(0x71..=0x76).map(|key| Hotkey { key, ..Default::default() });
    keys.into_iter().find(|k| unsafe { RegisterHotKey(Some(hwnd), TEST_HOTKEY, k.modifiers(), k.key) }.is_ok()).map_or(String::new(), |k| k.label())
}

fn free_test_key(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), TEST_HOTKEY);
    }
}

fn do_order(hwnd: HWND, what: usize) {
    match what {
        SAVE => {
            with(|a| a.tasks.send(Task::Save));
        }
        PAUSE => {
            with(|a| {
                a.paused = !a.off();
                // (A test can't go on then. It hears of it first, and what it says about its end comes too late.)
                if a.test.take().is_some() {
                    a.overlay.tell(Tell::CancelTest);
                }
                if a.paused {
                    a.stop();
                }
            });
            begin(hwnd);
        }
        TEST => {
            let key = take_test_key(hwnd);
            with(|a| a.overlay.tell(Tell::Test(key)));
        }
        TEST_KEY => {
            with(|a| a.overlay.tell(Tell::TestKey));
        }
        TEST_FREE => free_test_key(hwnd),
        CANCEL_TEST => {
            with(|a| a.overlay.tell(Tell::CancelTest));
        }
        TEST_OFF => {
            with(|a| {
                a.test = Some(false);
                a.stop();
            });
            begin(hwnd);
        }
        TEST_ON => {
            with(|a| a.test = Some(true));
            begin(hwnd);
        }
        TEST_END => match with(|a| (a.test.take(), a.paused)) {
            // It records already, as it should.
            None | Some((None, _) | (Some(true), false)) => {}
            Some((Some(on), paused)) => {
                if on && paused {
                    with(|a| a.stop());
                }
                begin(hwnd);
            }
        },
        RELOAD => {
            let new = Config::load();
            let Some(restart) = with(|a| {
                let same = new.records_like(&a.cfg);
                a.overlay.tell(Tell::Config(Box::new(new.clone())));
                a.cfg = new;
                !same || !a.text.starts_with("Recording")
            }) else { return };
            register(hwnd);
            if restart {
                begin(hwnd);
            }
        }
        OVERLAY => {
            with(|a| a.overlay.tell(Tell::Toggle));
        }
        UPDATE => {
            // Not in the way of anything the user does.
            let now = with(|a| a.test.is_none() && !a.paused && a.started.elapsed() < UPDATE_WITHIN) == Some(true);
            if let Some(u) = FOUND.lock().unwrap().take().filter(|_| now) {
                let _ = u.install();
            }
        }
        WINDOW => open_window(),
        FOLDER => {
            if let Some(dir) = with(|a| a.cfg.save_dir.clone()) {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
            }
        }
        EXIT => unsafe {
            if let Some(w) = crate::window::find() {
                let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            let _ = DestroyWindow(hwnd);
        },
        _ => {}
    }
}

pub fn open_window() {
    if let Some(w) = crate::window::find() {
        unsafe {
            let _ = ShowWindow(w, SW_RESTORE);
            let _ = SetForegroundWindow(w);
        }
    } else if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg(crate::window::ARG).spawn();
    }
}

fn icon(hwnd: HWND, what: NOTIFY_ICON_MESSAGE, tip: &str, message: Option<(&str, &str)>) {
    balloon(hwnd, what, tip, message, NIIF_WARNING);
}

fn balloon(hwnd: HWND, what: NOTIFY_ICON_MESSAGE, tip: &str, message: Option<(&str, &str)>, kind: NOTIFY_ICON_INFOTIP_FLAGS) {
    fn put<const N: usize>(into: &mut [u16; N], text: &str) {
        for (to, from) in into[..N - 1].iter_mut().zip(text.encode_utf16()) {
            *to = from;
        }
    }
    unsafe {
        let mut d = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP, uCallbackMessage: WM_TRAY, ..Default::default() };
        // (The build script gives the icon number 1.)
        d.hIcon = GetModuleHandleW(None).ok().and_then(|m| LoadIconW(Some(m.into()), PCWSTR(1 as _)).ok()).unwrap_or_default();
        put(&mut d.szTip, tip);
        if let Some((title, text)) = message {
            d.uFlags |= NIF_INFO;
            d.dwInfoFlags = kind;
            put(&mut d.szInfoTitle, title);
            put(&mut d.szInfo, text);
        }
        let _ = Shell_NotifyIconW(what, &d);
    }
}

fn menu(hwnd: HWND) {
    let Some((text, key, overlay, pause, paused)) = with(|a| (a.text.clone(), a.cfg.hotkey.label(), a.cfg.overlay_hotkey.label(), a.cfg.pause_hotkey.label(), a.paused)) else { return };
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let add = |id: usize, flags: MENU_ITEM_FLAGS, text: &str| {
            let _ = AppendMenuW(m, flags, id, &HSTRING::from(text));
        };
        add(0, MF_STRING | MF_GRAYED, &text.replace('&', "&&"));
        add(0, MF_SEPARATOR, "");
        add(SAVE, MF_STRING, &format!("Save replay\t{key}"));
        add(OVERLAY, MF_STRING, &format!("Show or hide overlay\t{overlay}"));
        add(PAUSE, if paused { MF_STRING | MF_CHECKED } else { MF_STRING }, &format!("Pause\t{pause}"));
        add(FOLDER, MF_STRING, "Open replay folder");
        add(WINDOW, MF_STRING, "Settings");
        add(0, MF_SEPARATOR, "");
        add(EXIT, MF_STRING, "Exit");
        let _ = SetMenuDefaultItem(m, WINDOW as u32, 0);
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let _ = SetForegroundWindow(hwnd); // or the menu wouldn't close when something else is clicked
        let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, hwnd, None);
        let _ = DestroyMenu(m);
        do_order(hwnd, chosen.0 as usize);
    }
}

fn heard(hwnd: HWND, e: Event) {
    match e {
        Event::Recording { text, details } => {
            if with(|a| a.off()) != Some(true) {
                set_text(hwnd, &text);
                with(|a| a.overlay.tell(Tell::Recording(details)));
            }
        }
        Event::Stats(r) => {
            with(|a| a.overlay.tell(Tell::Stats(r)));
        }
        Event::Stopped => {
            with(|a| a.overlay.tell(Tell::Stopped));
        }
        Event::State { text, problem } => {
            if with(|a| a.off()) == Some(true) {
                return; // it was still starting when it was paused
            }
            with(|a| a.overlay.tell(Tell::Recording(Vec::new())));
            set_text(hwnd, &text);
            if problem {
                icon(hwnd, NIM_MODIFY, "LuxReplay", Some(("LuxReplay isn't recording", text.trim_start_matches("Not recording: "))));
            }
        }
        Event::Saved(result) => {
            if with(|a| a.cfg.sounds) == Some(true) {
                unsafe {
                    let _ = MessageBeep(if result.is_ok() { MB_ICONASTERISK } else { MB_ICONERROR });
                }
            }
            if let Err(e) = result {
                icon(hwnd, NIM_MODIFY, "LuxReplay", Some(("The replay could not be saved", &e)));
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => match wp.0 as i32 {
            OVERLAY_HOTKEY => do_order(hwnd, OVERLAY),
            TEST_HOTKEY => do_order(hwnd, TEST_KEY),
            PAUSE_HOTKEY => {
                do_order(hwnd, PAUSE);
                // Nothing else tells in a game that it worked: one sound for pausing, another one for going on.
                if let Some((true, paused)) = with(|a| (a.cfg.sounds, a.paused)) {
                    let _ = MessageBeep(if paused { MB_ICONWARNING } else { MB_OK });
                }
            }
            _ => do_order(hwnd, SAVE),
        },
        WM_ORDER => do_order(hwnd, wp.0),
        WM_EVENT => heard(hwnd, *Box::from_raw(lp.0 as *mut Event)),
        WM_TRAY => match lp.0 as u32 {
            WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
            WM_LBUTTONUP => open_window(),
            _ => {}
        },
        WM_DESTROY => PostQuitMessage(0),
        // Explorer was restarted and has forgotten all icons.
        m if with(|a| a.taskbar_created) == Some(m) && m != 0 => {
            let text = with(|a| a.text.clone()).unwrap_or_default();
            icon(hwnd, NIM_ADD, &format!("LuxReplay\n{text}"), None);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}
