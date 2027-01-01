//! The overlay: what the game, the PC and the encoder do, on top of the game.
//!
//! An ordinary window above the others that lets every click through. Nothing is loaded into the game. The price: a game
//! in exclusive fullscreen covers it.
//!
//! Everything is measured by PresentMon and LibreHardwareMonitor in a program of its own (sensors/Sensors.cs), which
//! gets admin rights if the user wants that. It is kept for a while after the overlay was hidden, so that Windows
//! doesn't ask again each time.

mod paint;
mod stats;

pub use stats::Recording;

use crate::config::{Config, Corner};
use crate::{monitors, tools};
use paint::{bitmap, render, span, Color, Image, Row, Size, Span, DIM, WHITE};
use stats::{Game, Reader, Rolling, Summary};
use std::io::{BufRead, BufReader};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Seconds that don't count after recording has started anew, and after coming back to the game.
const SETTLE: u32 = 4;
const SETTLE_BACK: u32 = 2;
/// So many seconds make figures that are worth comparing with the next settings.
const COMPARABLE: usize = 8;
/// The helper goes on for so long after the overlay was hidden.
const KEEP: Duration = Duration::from_secs(600);
/// How long something is shown although no game is in front.
const NOTICE: Duration = Duration::from_secs(8);

const GREEN: Color = [120, 220, 140];
const ORANGE: Color = [245, 175, 95];
const RED: Color = [250, 115, 110];

/// Development aid, in debug builds: LUXREPLAY_OVERLAY=show lets screenshots show the overlay.
fn pretend(what: &str) -> bool {
    cfg!(debug_assertions) && std::env::var("LUXREPLAY_OVERLAY").is_ok_and(|v| v.contains(what))
}

pub enum Tell {
    Toggle,
    Config(Box<Config>),
    /// What is being recorded: the encoder, and its settings line by line. Empty if nothing is.
    Recording(Vec<String>),
    Stats(Recording),
    /// From the helper.
    Line(String),
    /// The helper didn't start (or has ended, without a reason).
    Helper(Option<String>),
}

pub struct Overlay(Sender<Tell>);

impl Overlay {
    /// Costs nothing until it is toggled for the first time.
    pub fn new(cfg: &Config) -> Overlay {
        let (tx, rx) = channel();
        let (own, cfg) = (tx.clone(), cfg.clone());
        std::thread::spawn(move || run(rx, own, cfg));
        Overlay(tx)
    }

    pub fn tell(&self, t: Tell) {
        let _ = self.0.send(t);
    }
}

fn run(rx: Receiver<Tell>, tx: Sender<Tell>, cfg: Config) {
    let mut s = State {
        tx,
        window: None,
        on: false,
        hidden: Instant::now(),
        helper: None,
        reader: Reader::default(),
        recording: Vec::new(),
        stats: None,
        game: None,
        last_game: None,
        pinned: None,
        settle: 0,
        notice: None,
        rolling: Rolling::new(cfg.overlay_live_seconds, cfg.overlay_seconds),
        before: None,
        problem: None,
        cfg,
    };
    loop {
        // Asleep until it is wanted.
        let wait = if s.on || s.helper.is_some() { Duration::from_millis(100) } else { Duration::from_secs(3600) };
        match rx.recv_timeout(wait) {
            Ok(t) => s.hear(t),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        unsafe {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
        }
        s.look();
    }
}

struct State {
    tx: Sender<Tell>,
    cfg: Config,
    window: Option<Window>,
    on: bool,
    hidden: Instant,
    /// Set to true it ends the helper.
    helper: Option<Arc<AtomicBool>>,
    reader: Reader,
    recording: Vec<String>,
    stats: Option<Recording>,
    /// The process of the game in front.
    game: Option<u32>,
    /// What the figures are about.
    last_game: Option<u32>,
    /// A program that counts as a game although it doesn't fill the screen: the one the overlay was switched on in.
    pinned: Option<u32>,
    settle: u32,
    notice: Option<Instant>,
    rolling: Rolling,
    /// The figures with the settings before the current ones.
    before: Option<Game>,
    problem: Option<String>,
}

impl State {
    fn hear(&mut self, t: Tell) {
        match t {
            Tell::Toggle => {
                self.on = !self.on;
                if self.on {
                    self.pinned = front().filter(|f| !f.shell).map(|f| f.process);
                    self.notice = Some(Instant::now());
                    self.settle = SETTLE_BACK;
                    if self.helper.is_none() {
                        self.start_helper();
                    }
                } else {
                    self.hidden = Instant::now();
                }
                self.draw();
            }
            Tell::Config(c) => {
                self.rolling.length = c.overlay_seconds.max(1) as usize;
                self.rolling.live = c.overlay_live_seconds.max(1) as usize;
                self.cfg = *c;
                self.draw();
            }
            Tell::Recording(what) => {
                if what != self.recording {
                    self.recording = what;
                    self.start_over();
                }
                self.settle = SETTLE;
                self.stats = None;
            }
            Tell::Stats(r) => self.stats = Some(r),
            Tell::Line(l) => {
                if self.reader.line(&l) {
                    self.second();
                }
            }
            Tell::Helper(why) => {
                self.helper = None;
                self.problem = Some(why.unwrap_or("The measuring stopped. Switch the overlay off and on to start it again.".into()));
                self.notice = Some(Instant::now());
                self.draw();
            }
        }
    }

    /// Other settings: the averages begin anew, and the old ones are kept to compare with.
    fn start_over(&mut self) {
        if self.rolling.len() >= COMPARABLE {
            self.before = self.rolling.summary().game.or(self.before);
        }
        self.rolling.clear();
    }

    fn look(&mut self) {
        if !self.on {
            if self.helper.is_some() && self.hidden.elapsed() > KEEP {
                if let Some(stop) = self.helper.take() {
                    stop.store(true, Relaxed);
                }
            }
            return;
        }
        let game = front().filter(|f| !f.shell && (f.fills || self.pinned == Some(f.process))).map(|f| f.process);
        if game != self.game {
            if let Some(g) = game {
                self.settle = self.settle.max(SETTLE_BACK);
                if self.last_game != Some(g) {
                    self.rolling.clear();
                    self.before = None;
                }
                self.last_game = game;
            }
            self.game = game;
            self.draw();
        } else if self.notice.is_some_and(|n| n.elapsed() > NOTICE) {
            self.notice = None;
            self.draw();
        }
    }

    fn second(&mut self) {
        let (frames, pc) = self.reader.take(self.game.unwrap_or(0));
        let stats = self.stats.take();
        if !self.on || self.game.is_none() {
            return; // other windows say nothing about the game
        }
        if self.settle > 0 {
            self.settle -= 1;
        } else {
            self.rolling.push(frames, pc, stats);
        }
        self.draw();
    }

    fn start_helper(&mut self) {
        self.reader = Reader::default();
        self.problem = None;
        let stop = Arc::new(AtomicBool::new(false));
        self.helper = Some(stop.clone());
        let (tx, admin) = (self.tx.clone(), self.cfg.overlay_admin);
        std::thread::spawn(move || {
            if let Err(e) = help(&tx, admin, &stop) {
                let _ = tx.send(Tell::Helper(Some(e)));
            }
        });
    }

    fn draw(&mut self) {
        let place = if !self.on {
            None
        } else if self.game.is_some() {
            front().map(|f| f.monitor)
        } else if self.notice.is_some() {
            Some(unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY) })
        } else {
            None
        };
        let Some(r) = place.and_then(rect) else {
            if let Some(w) = &mut self.window {
                w.hide();
            }
            return;
        };
        if self.window.is_none() {
            self.window = Window::new().ok();
        }
        let image = render(&self.rows(), (r.bottom - r.top) as u32);
        let (Some(window), Ok(image)) = (&mut self.window, image) else { return };
        let edge = (r.bottom - r.top) / 54 - image.margin;
        let x = if matches!(self.cfg.overlay_corner, Corner::TopLeft | Corner::BottomLeft) { r.left + edge } else { r.right - edge - image.width };
        let y = if matches!(self.cfg.overlay_corner, Corner::TopLeft | Corner::TopRight) { r.top + edge } else { r.bottom - edge - image.height };
        let _ = window.show(&image, (x, y));
    }

    fn rows(&self) -> Vec<Row> {
        let small = |t: &str, c: Color| Row::Text(vec![span(t, Size::Small, c)], Vec::new());
        if let Some(p) = &self.problem {
            return wrapped(p).iter().map(|l| small(l, ORANGE)).collect();
        }
        if self.game.is_none() {
            return vec![
                Row::Text(vec![span("Overlay is on", Size::Normal, WHITE)], Vec::new()),
                small("It appears when a game is in front.", DIM),
            ];
        }
        let notes = self.notes();
        rows(&self.rolling.summary(), self.before, &self.recording, &self.cfg, &notes)
    }

    fn notes(&self) -> Vec<(String, Color)> {
        let mut n = Vec::new();
        if let Some(why) = &self.reader.no_frames {
            let text = if why == "access denied" { "Frame rates need admin rights: see Settings > Overlay." } else { why };
            n.extend(wrapped(text).into_iter().map(|l| (l, ORANGE)));
        }
        if let Some(why) = &self.reader.no_sensors {
            n.extend(wrapped(&format!("No sensors: {why}")).into_iter().map(|l| (l, ORANGE)));
        }
        let have = self.rolling.len();
        let text = if have == 0 { "Measuring...".into() } else { format!("Average of {} s, lows of {have} s", have.min(self.rolling.live)) };
        n.push((text, DIM));
        n
    }
}

/// Lines of about the width of the panel.
fn wrapped(text: &str) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let last = lines.len() - 1;
        if !lines[last].is_empty() && lines[last].chars().count() + word.chars().count() > 44 {
            lines.push(word.into());
        } else {
            if !lines[last].is_empty() {
                lines[last].push(' ');
            }
            lines[last] += word;
        }
    }
    lines
}

fn rows(s: &Summary, before: Option<Game>, recording: &[String], cfg: &Config, notes: &[(String, Color)]) -> Vec<Row> {
    let whole = |v: Option<f64>| v.map_or("-".into(), |v| format!("{v:.0}"));
    let value = |name: &str, v: String| vec![span(format!("{name}  "), Size::Small, DIM), span(v, Size::Normal, WHITE)];
    // "62 °C   310 W", what there is of it
    let extras = |parts: &[(Option<f64>, &str)]| -> Vec<Span> {
        let text: Vec<String> = parts.iter().filter_map(|(v, unit)| v.map(|v| format!("{v:.0} {unit}"))).collect();
        if text.is_empty() { Vec::new() } else { vec![span(text.join("   "), Size::Small, DIM)] }
    };
    let load = |name: &str, v: Option<f64>| {
        let color = if v.is_some_and(|v| v >= 95.0) { ORANGE } else { WHITE };
        vec![span(format!("{name}  "), Size::Small, DIM), span(v.map_or("-".into(), |v| format!("{v:.0}%")), Size::Normal, color)]
    };
    let g = s.game;
    let mut rows = vec![
        Row::Text(
            vec![span(whole(g.map(|g| g.fps)), Size::Big, WHITE), span(" FPS", Size::Big, [165, 166, 168])],
            g.map(|g| span(format!("{:.1} ms", 1000.0 / g.fps), Size::Small, DIM)).into_iter().collect(),
        ),
        Row::Text(value("1% low", whole(g.and_then(|g| g.low))), value("0.1% low", whole(g.and_then(|g| g.low01)))),
    ];
    if let Some(b) = before {
        let change = g.map(|g| (g.average / b.average - 1.0) * 100.0);
        let color = match change {
            Some(c) if c >= 1.5 => GREEN,
            Some(c) if c <= -1.5 => RED,
            _ => DIM,
        };
        rows.push(Row::Text(
            vec![span(format!("Settings before: {:.0} FPS, 1% low {}", b.average, whole(b.low)), Size::Small, DIM)],
            change.map(|c| span(format!("{c:+.0}%"), Size::Small, color)).into_iter().collect(),
        ));
    }
    let pc = &s.pc;
    if cfg.overlay_gpu {
        rows.push(Row::Line);
        rows.push(Row::Text(load("GPU 3D (D3D)", pc.gpu), extras(&[(pc.gpu_temperature, "°C"), (pc.gpu_watts, "W")])));
        let vram = pc.vram.map(|v| span(pc.vram_total.map_or(format!("VRAM {v:.1} GB"), |t| format!("VRAM {v:.1} / {t:.0} GB")), Size::Small, DIM));
        rows.push(Row::Text(load("GPU encoder", pc.encoder), vram.into_iter().collect()));
    }
    if cfg.overlay_cpu {
        rows.push(Row::Line);
        rows.push(Row::Text(load("CPU", pc.cpu), extras(&[(pc.cpu_temperature, "°C"), (pc.cpu_watts, "W")])));
        let ram = pc.ram.map_or("-".into(), |v| pc.ram_total.map_or(format!("{v:.1} GB"), |t| format!("{v:.1} / {t:.0} GB")));
        rows.push(Row::Text(value("RAM", ram), Vec::new()));
        rows.push(Row::Text(value("LuxReplay", pc.own_mb.map_or("-".into(), |v| format!("{v:.0} MB"))), pc.own_cpu.map(|v| span(format!("{v:.1}% CPU"), Size::Small, DIM)).into_iter().collect()));
    }
    if cfg.overlay_recording {
        rows.push(Row::Line);
        match recording.split_first() {
            None => rows.push(Row::Text(vec![span("Not recording", Size::Normal, ORANGE)], Vec::new())),
            Some((encoder, settings)) => {
                rows.push(Row::Text(vec![span(encoder.as_str(), Size::Normal, WHITE)], s.mbps.map(|v| span(format!("{v:.0} Mbps"), Size::Small, DIM)).into_iter().collect()));
                rows.extend(settings.iter().map(|l| Row::Text(vec![span(l.as_str(), Size::Small, DIM)], Vec::new())));
                if let Some(lost) = s.lost_percent {
                    let (text, color) = if lost >= 0.05 { (format!("{lost:.1}% of the replay's frames lost"), RED) } else { ("No frames lost in the replay".into(), DIM) };
                    rows.push(Row::Text(vec![span(text, Size::Small, color)], Vec::new()));
                }
            }
        }
    }
    rows.push(Row::Line);
    rows.extend(notes.iter().map(|(t, c)| Row::Text(vec![span(t.as_str(), Size::Small, *c)], Vec::new())));
    rows
}

// ---- the helper -------------------------------------------------------------------------------------------

/// Starts it, and passes on what it says until it ends or nobody listens any more.
fn help(tx: &Sender<Tell>, admin: bool, stop: &AtomicBool) -> std::result::Result<(), String> {
    if !tools::ready() {
        return Err("The overlay's measuring tools aren't downloaded yet: see Settings > Overlay.".into());
    }
    let exe = tools::sensors()?;
    let name = format!("LuxReplay-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64));
    let pipe = unsafe {
        let p = CreateNamedPipeW(&HSTRING::from(format!(r"\\.\pipe\{name}")), PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS, 1, 0, 65536, 0, None);
        if p.is_invalid() {
            return Err("The overlay could not prepare the measuring.".into());
        }
        std::fs::File::from_raw_handle(p.0 as _)
    };
    if admin {
        let started = unsafe { ShellExecuteW(None, w!("runas"), &HSTRING::from(exe.as_os_str()), &HSTRING::from(name.as_str()), None, SW_HIDE) };
        if started.0 as usize <= 32 {
            return Err("The overlay measures with admin rights, which were refused. Switch it off and on to be asked again, or see Settings > Overlay.".into());
        }
    } else {
        std::process::Command::new(exe).arg(&name).creation_flags(0x0800_0000).spawn().map_err(|e| format!("The overlay's helper could not be started: {e}"))?;
    }
    // (If it ended before it got here, this would wait forever; the thread is all that costs.)
    unsafe {
        let _ = ConnectNamedPipe(windows::Win32::Foundation::HANDLE(pipe.as_raw_handle() as _), None);
    }
    let mut lines = BufReader::new(pipe);
    let mut line = Vec::new();
    while lines.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        if stop.load(Relaxed) || tx.send(Tell::Line(String::from_utf8_lossy(&line).trim_end().into())).is_err() {
            return Ok(()); // closing the pipe ends the helper
        }
        line.clear();
    }
    let _ = tx.send(Tell::Helper(None));
    Ok(())
}

// ---- windows ----------------------------------------------------------------------------------------------

struct Front {
    process: u32,
    monitor: HMONITOR,
    /// It covers its monitor, as games do.
    fills: bool,
    /// The desktop or the taskbar, or LuxReplay.
    shell: bool,
}

fn rect(m: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(m, &mut info) }.as_bool().then_some(info.rcMonitor)
}

fn front() -> Option<Front> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut process));
        let mut class = [0u16; 64];
        GetClassNameW(hwnd, &mut class);
        let class = monitors::text(&class);
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let (mut r, m) = (RECT::default(), rect(monitor)?);
        GetWindowRect(hwnd, &mut r).ok()?;
        // (Maximized windows cover the monitor too if the taskbar hides itself, but have a title.)
        let titled = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        let fills = !titled && r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom;
        let shell = process == std::process::id() || crate::window::find() == Some(hwnd) || ["Progman", "WorkerW", "Shell_TrayWnd", "XamlExplorerHostIslandWindow"].contains(&class.as_str());
        Some(Front { process, monitor, fills, shell })
    }
}

struct Window {
    hwnd: HWND,
    visible: bool,
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

impl Window {
    fn new() -> Result<Window> {
        unsafe {
            let module = GetModuleHandleW(None)?;
            let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: module.into(), lpszClassName: w!("LuxReplayOverlay"), ..Default::default() };
            RegisterClassW(&class);
            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let hwnd = CreateWindowExW(style, class.lpszClassName, w!("LuxReplay overlay"), WS_POPUP, 0, 0, 1, 1, None, None, Some(module.into()), None)?;
            // Replays show the game, not this. (Windows 10 2004 and later; before that it is in them.)
            if !pretend("show") {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            Ok(Window { hwnd, visible: false })
        }
    }

    fn show(&mut self, image: &Image, (x, y): (i32, i32)) -> Result<()> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let shown = bitmap(dc, image.width, image.height).and_then(|(b, bits)| {
                std::ptr::copy_nonoverlapping(image.pixels.as_ptr(), bits, image.pixels.len());
                let old = SelectObject(dc, b.into());
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
                let (at, size) = (POINT { x, y }, SIZE { cx: image.width, cy: image.height });
                let done = UpdateLayeredWindow(self.hwnd, None, Some(&at), Some(&size), Some(dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA);
                SelectObject(dc, old);
                let _ = DeleteObject(b.into());
                done
            });
            let _ = DeleteDC(dc);
            shown?;
            // Each time, because a game may have put itself on top meanwhile.
            SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
            self.visible = true;
            Ok(())
        }
    }

    fn hide(&mut self) {
        if std::mem::take(&mut self.visible) {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stats::Pc;

    fn words(rows: &[Row]) -> String {
        let text = |s: &[Span]| s.iter().map(|s| s.text.as_str()).collect::<String>();
        rows.iter().map(|r| if let Row::Text(a, b) = r { format!("{} | {}\n", text(a), text(b)) } else { "--\n".into() }).collect()
    }

    fn example() -> (Summary, Vec<String>) {
        let pc = Pc {
            gpu: Some(97.2), encoder: Some(23.4), gpu_temperature: Some(71.0), gpu_watts: Some(312.0), vram: Some(7.25), vram_total: Some(12.0), cpu: Some(34.0),
            cpu_temperature: Some(74.0), cpu_watts: Some(88.0), ram: Some(17.1), ram_total: Some(31.9), own_mb: Some(310.0), own_cpu: Some(0.84),
        };
        let game = Some(Game { fps: 143.6, average: 143.6, low: Some(98.2), low01: Some(71.0) });
        let recording = ["NVIDIA NVENC H.264", "CQP 20, 2 B-frames, AQ", "P5: Slow (Good Quality), High Quality", "Two Passes (Quarter Resolution)", "1920x1080 at 60 fps"];
        (Summary { game, pc, mbps: None, lost_percent: Some(0.0) }, recording.map(String::from).to_vec())
    }

    #[test]
    fn everything_is_shown_and_can_be_left_out() {
        let (s, recording) = example();
        let all = words(&rows(&s, Some(Game { fps: 130.0, average: 130.0, low: Some(80.0), low01: None }), &recording, &Config::default(), &[]));
        for part in ["144 FPS | 7.0 ms", "1% low  98 | 0.1% low  71", "130 FPS, 1% low 80 | +10%", "GPU 3D (D3D)  97% | 71 °C   312 W", "encoder  23% | VRAM 7.2 / 12 GB", "RAM  17.1 / 32 GB", "LuxReplay  310 MB | 0.8% CPU", "CQP 20", "No frames lost"] {
            assert!(all.contains(part), "{part} isn't in\n{all}");
        }
        let cfg = Config { overlay_gpu: false, overlay_cpu: false, overlay_recording: false, ..Default::default() };
        let few = words(&rows(&s, None, &recording, &cfg, &[]));
        assert!(!few.contains("GPU") && !few.contains("RAM") && !few.contains("NVENC") && few.contains("144 FPS"));
        let nothing = words(&rows(&Summary::default(), None, &[], &Config::default(), &[]));
        assert!(nothing.starts_with("- FPS") && nothing.contains("Not recording"), "{nothing}");
    }

    /// Writes pictures of the panel to look at, as target/overlay-*.bmp.
    #[test]
    #[ignore = "only for looking at it"]
    fn pictures() {
        let (s, recording) = example();
        let note = [("Average of 5 s, lows of 30 s".to_string(), DIM)];
        let before = Some(Game { fps: 152.0, average: 152.0, low: Some(110.0), low01: None });
        for (name, rows) in [("full", rows(&s, before, &recording, &Config::default(), &note)), ("empty", rows(&Summary::default(), None, &[], &Config::default(), &note))] {
            let i = render(&rows, 1080).unwrap();
            // On a grey background, as a bitmap file with 32 bits per pixel.
            let pixels = i.pixels.iter().flat_map(|p| {
                let under = (255 - (p >> 24)) * 110 / 255;
                [(p & 255) + under, (p >> 8 & 255) + under, (p >> 16 & 255) + under, 255].map(|c| c.min(255) as u8)
            });
            let mut file = b"BM".to_vec();
            for v in [54 + i.pixels.len() as i32 * 4, 0, 54, 40, i.width, -i.height, 32 << 16 | 1, 0, 0, 0, 0, 0, 0] {
                file.extend(v.to_le_bytes());
            }
            file.extend(pixels);
            std::fs::write(format!("target/overlay-{name}.bmp"), file).unwrap();
        }
    }

    /// The real download and the real helper, without admin rights.
    #[test]
    #[ignore = "downloads 8 MB"]
    fn the_helper_measures() {
        if !tools::ready() {
            tools::install().unwrap();
        }
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::spawn(move || help(&tx, false, &s));
        let (mut reader, mut seconds) = (Reader::default(), 0);
        while seconds < 3 {
            match rx.recv_timeout(Duration::from_secs(15)).expect("it says something") {
                Tell::Line(l) => {
                    if reader.line(&l) {
                        seconds += 1;
                        let (_, pc) = reader.take(0);
                        println!("{pc:?}");
                        assert!(pc.ram.is_some() && pc.cpu.is_some() && pc.own_mb.is_some());
                    }
                }
                Tell::Helper(e) => panic!("{e:?}"),
                _ => {}
            }
        }
        println!("frames: {:?}, sensors: {:?}", reader.no_frames, reader.no_sensors);
        stop.store(true, Relaxed);
        thread.join().unwrap().unwrap();
    }
}
