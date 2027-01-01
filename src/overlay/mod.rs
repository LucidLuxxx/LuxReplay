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
mod trial;

pub use stats::Recording;
pub use trial::{Report, Status};

use crate::config::{Config, Corner};
use crate::{monitors, tools, tray};
use paint::{bitmap, render, render_from, span, Color, Image, Row, Size, Span, DIM, WHITE};
use stats::{Game, Reader, Rolling, Stutters, Summary};
use std::io::{BufRead, BufReader};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use trial::{Do, Trial};
use windows::core::{w, Result, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Seconds that don't count after recording has started anew, and after coming back to the game.
const SETTLE: u32 = 4;
const SETTLE_BACK: u32 = 2;
/// So many seconds make figures that are worth comparing with the next settings.
const COMPARABLE: usize = 8;
/// The helper goes on for so long after the overlay was hidden.
const KEEP: Duration = Duration::from_secs(600);
const CANCELLED: &str = "The test was cancelled.";
/// By then the helper has said if it can't measure.
const READY: u32 = 3;
/// Frames in a second that a game has, and hardly anything else.
const PLAYING: usize = 20;
/// They come in bursts: a second without any says nothing, but this long without them does.
const QUIET: Duration = Duration::from_secs(4);
/// How long something is shown although no game is in front.
const NOTICE: Duration = Duration::from_secs(8);
/// A warning about stutter goes away so long after the last one.
const WARNING: Duration = Duration::from_millis(2500);
/// A test that was asked for, but not started, is forgotten after this time.
const ARMED: Duration = Duration::from_secs(1800);
/// The results of a test stay in the game for so long. (LuxReplay's window has them too.)
const RESULTS: Duration = Duration::from_secs(180);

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
    /// The recorder has ended because it was told to.
    Stopped,
    /// Test My Game, with the name of the key that starts it in the game: it has one of its own, for as long as needed.
    Test(String),
    TestKey,
    CancelTest,
    /// From helper number n.
    Line(u32, String),
    /// The helper didn't start (or has ended, without a reason).
    Helper(u32, Option<String>),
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
        number: 0,
        admin: false,
        seconds: 0,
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
        stutters: Stutters::default(),
        warned: None,
        warning: None,
        armed: None,
        trial: None,
        report: None,
        test_key: String::new(),
        played: None,
        pressed: None,
        missed: None,
        message: None,
        cfg,
    };
    loop {
        // Asleep until it is wanted.
        let wait = if s.shown() || s.helper.is_some() { Duration::from_millis(100) } else { Duration::from_secs(3600) };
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
    /// Counts the helpers, as the last one may still have something to say.
    number: u32,
    /// It was started with admin rights.
    admin: bool,
    /// How many it has measured.
    seconds: u32,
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
    stutters: Stutters,
    /// The last stutter, while there is a warning.
    warned: Option<Instant>,
    warning: Option<Window>,
    /// Test My Game: asked for, running, and done.
    armed: Option<Instant>,
    trial: Option<Trial>,
    report: Option<(Report, Instant)>,
    /// What starts it, cancels it and closes the results; empty without a test.
    test_key: String,
    /// Before the test: the last program in front that had frames like a game, and when.
    played: Option<(u32, Instant)>,
    /// The key was pressed, and frames of a game are still awaited.
    pressed: Option<Instant>,
    /// None came.
    missed: Option<Instant>,
    /// Shown for a while instead of the figures.
    message: Option<(String, Instant)>,
}

impl State {
    fn hear(&mut self, t: Tell) {
        match t {
            Tell::Test(key) => self.arm(key),
            Tell::CancelTest => {
                if self.trial.is_some() {
                    self.end_test(Some(CANCELLED.into()));
                } else if self.armed.take().is_some() {
                    Status::Failed(CANCELLED.into()).save();
                    self.draw();
                }
            }
            Tell::TestKey if self.trial.is_some() => self.end_test(Some(CANCELLED.into())),
            Tell::TestKey | Tell::Toggle if self.report.is_some() => {
                self.report = None;
                self.draw();
            }
            // (Before it can measure, the screen doesn't ask for the key yet.)
            Tell::TestKey if self.armed.is_some() && self.seconds >= READY => {
                (self.pressed, self.missed) = (Some(Instant::now()), None);
                self.begin_test();
                self.draw();
            }
            Tell::TestKey => {}
            // (It would be in the way of the measuring.)
            Tell::Toggle if self.trial.is_some() => {}
            Tell::Toggle => {
                self.on = !self.on;
                if self.on {
                    self.pinned = front().filter(|f| !f.shell).map(|f| f.process);
                    self.notice = Some(Instant::now());
                    self.settle = SETTLE_BACK;
                    // (One that can't measure never will: switching the overlay off and on is a new try.)
                    if self.helper.is_none() || (self.admin && self.reader.no_frames.is_some()) {
                        self.start_helper(self.cfg.overlay_admin);
                    }
                }
                self.draw();
            }
            Tell::Config(c) => {
                if self.trial.is_some() && !c.records_like(&self.cfg) {
                    self.end_test(Some("The test was cancelled because the recording settings have changed.".into()));
                }
                self.rolling.length = c.overlay_seconds.max(1) as usize;
                self.rolling.live = c.overlay_live_seconds.max(1) as usize;
                self.cfg = *c;
                // One without admin rights never gets them.
                if self.helper.is_some() && self.cfg.overlay_admin && !self.admin {
                    self.start_helper(true);
                }
                self.draw();
            }
            Tell::Stopped => {
                if let Some(t) = &mut self.trial {
                    t.stopped();
                }
            }
            Tell::Recording(what) => {
                if let Some(d) = self.trial.as_mut().and_then(|t| t.records(&what)) {
                    self.go_on(d);
                }
                if what != self.recording {
                    self.recording = what;
                    self.start_over();
                }
                self.settle = SETTLE;
                self.stats = None;
            }
            Tell::Stats(r) => self.stats = Some(r),
            Tell::Line(n, _) | Tell::Helper(n, _) if n != self.number => {}
            Tell::Line(_, l) => {
                if self.reader.line(&l) {
                    self.second();
                }
            }
            Tell::Helper(_, why) => {
                self.helper = None;
                if self.trial.is_some() {
                    self.end_test(Some("The measuring stopped.".into()));
                } else if self.armed.take().is_some() {
                    let why = match &why {
                        Some(w) if w.contains("refused") => no_permission().into(),
                        Some(w) => w.clone(),
                        None => format!("The measuring stopped. {GAME_LAST}"),
                    };
                    Status::Failed(why).save();
                }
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

    /// Stutters are looked for although the overlay is hidden.
    fn watching(&self) -> bool {
        self.cfg.stutter_warning && self.cfg.stutter_hidden && self.helper.is_some()
    }

    /// Everything that can go wrong goes wrong now, and not in the game: Windows asks for admin rights, which the test needs
    /// even if the overlay does without.
    fn arm(&mut self, key: String) {
        if self.trial.is_some() {
            self.end_test(None);
        }
        (self.report, self.message) = (None, None);
        (self.played, self.pressed, self.missed) = (None, None, None);
        if key.is_empty() {
            return Status::Failed("All keys for the test are used by other programs.".into()).save();
        }
        self.test_key = key;
        self.armed = Some(Instant::now());
        if self.helper.is_none() || !self.admin || self.reader.no_frames.is_some() {
            self.start_helper(true);
        } else if self.seconds >= READY {
            Status::Ready(self.test_key.clone()).save();
        }
        self.draw();
    }

    /// Once the key was pressed: starts the test as soon as there is a game, or says that there is none.
    fn begin_test(&mut self) {
        let Some(pressed) = self.pressed else { return };
        let game = front().filter(|f| !f.shell && self.played.is_some_and(|p| p.0 == f.process && p.1.elapsed() < QUIET));
        let Some(f) = game else {
            if pressed.elapsed() > QUIET {
                (self.pressed, self.missed) = (None, Some(Instant::now()));
                self.draw();
            }
            return;
        };
        (self.armed, self.pressed) = (None, None);
        self.message = None;
        (self.pinned, self.game, self.last_game) = (Some(f.process), Some(f.process), Some(f.process));
        self.rolling.clear();
        self.before = None;
        self.trial = Some(Trial::new(f.process, program(f.process), self.cfg.test_seconds, Instant::now()));
        Status::Running.save();
        order(tray::TEST_OFF);
        self.draw();
    }

    fn end_test(&mut self, why: Option<String>) {
        self.trial = None;
        if let Some(w) = &why {
            Status::Failed(w.clone()).save();
        }
        self.message = why.map(|w| (w, Instant::now()));
        self.settle = SETTLE;
        order(tray::TEST_END);
        self.draw();
    }

    fn go_on(&mut self, d: Do) {
        match d {
            Do::Record => order(tray::TEST_ON),
            Do::GiveUp(why) => return self.end_test(Some(why)),
            Do::Show(mut r) => {
                let t = unsafe { GetLocalTime() };
                r.when = format!("{:04}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute);
                r.save();
                self.report = Some((*r, Instant::now()));
                Status::Done.save();
                return self.end_test(None);
            }
        }
        self.draw();
    }

    /// Looks for stutters in what has come since the last time.
    fn stutter(&mut self) {
        let frames = self.reader.fresh();
        if !self.cfg.stutter_warning || self.game.is_none() || self.settle > 0 || self.testing() {
            self.stutters = Stutters::default();
            if self.warned.take().is_some() {
                self.warn();
            }
            return;
        }
        let found = frames.iter().filter(|f| self.stutters.push(**f)).count() > 0;
        if found {
            self.warned = Some(Instant::now());
            self.warn();
        } else if self.warned.is_some_and(|w| w.elapsed() > WARNING) {
            self.warned = None;
            self.warn();
        }
    }

    /// Shows the warning, or hides it: at the top of the screen, apart from the figures.
    fn warn(&mut self) {
        let place = self.warned.and_then(|_| front()).and_then(|f| rect(f.monitor));
        let Some(r) = place else {
            if let Some(w) = &mut self.warning {
                w.hide();
            }
            return;
        };
        if self.warning.is_none() {
            self.warning = Window::new().ok();
        }
        let image = render_from(0, &warning(&self.stutters), (r.bottom - r.top) as u32);
        if let (Some(w), Ok(i)) = (&mut self.warning, image) {
            let _ = w.show(&i, (r.left + (r.right - r.left - i.width) / 2, r.top + (r.bottom - r.top) / 20 - i.margin));
        }
    }

    /// Something is to be seen, or will be once a game is in front.
    fn shown(&self) -> bool {
        self.on || self.testing() || self.message.is_some()
    }

    fn testing(&self) -> bool {
        self.armed.is_some() || self.trial.is_some() || self.report.is_some()
    }

    fn look(&mut self) {
        if self.armed.take_if(|a| a.elapsed() > ARMED).is_some() {
            Status::Failed("The test was not started.".into()).save();
            self.draw();
        }
        if self.armed.is_some() {
            self.begin_test();
            if self.missed.take_if(|m| m.elapsed() > NOTICE).is_some() {
                self.draw();
            }
        }
        if self.report.take_if(|r| r.1.elapsed() > RESULTS).is_some() {
            self.draw();
        }
        if !self.testing() && !std::mem::take(&mut self.test_key).is_empty() {
            order(tray::TEST_FREE);
        }
        if self.shown() {
            self.hidden = Instant::now();
        } else if !self.watching() {
            self.game = None;
            self.stutter();
            if self.helper.is_some() && self.hidden.elapsed() > KEEP {
                if let Some(stop) = self.helper.take() {
                    stop.store(true, Relaxed);
                }
            }
            return;
        }
        let game = front().filter(|f| !f.shell && (f.fills || self.pinned == Some(f.process) || self.armed.is_some())).map(|f| f.process);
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
        } else if self.notice.is_some_and(|n| n.elapsed() > NOTICE) || self.message.as_ref().is_some_and(|m| m.1.elapsed() > NOTICE) {
            self.notice = None;
            self.message = None;
            self.draw();
        }
        self.stutter();
        let now = Instant::now();
        let here = self.trial.as_ref().is_some_and(|t| self.game == Some(t.game));
        if let Some(d) = self.trial.as_mut().and_then(|t| t.tick(now, here)) {
            self.go_on(d);
        } else if self.trial.as_mut().is_some_and(|t| t.changed(now)) {
            self.draw();
        }
        if self.trial.is_some() && self.reader.no_frames.is_some() {
            self.end_test(Some("The game's frames could not be measured. Start the test again from LuxReplay's window.".into()));
        }
    }

    fn second(&mut self) {
        let (frames, pc) = self.reader.take(self.game.unwrap_or(0));
        let stats = self.stats.take();
        self.seconds += 1;
        if self.armed.is_some() {
            if let Some(g) = self.game.filter(|_| frames.len() >= PLAYING) {
                self.played = Some((g, Instant::now()));
            }
            if let Some(why) = &self.reader.no_frames {
                self.armed = None;
                Status::Failed(blocked(why, crate::hardware::asks_for_permission())).save();
            } else if self.seconds == READY {
                Status::Ready(self.test_key.clone()).save();
            }
            return self.draw();
        }
        if (!self.shown() && !self.watching()) || self.game.is_none() {
            return; // other windows say nothing about the game
        }
        if let Some(t) = &mut self.trial {
            if self.game == Some(t.game) {
                if let Some(d) = t.second(frames, pc, stats, Instant::now()) {
                    self.go_on(d);
                }
            }
            return;
        }
        if self.settle > 0 {
            self.settle -= 1;
        } else {
            self.rolling.push(frames, pc, stats);
        }
        self.draw();
    }

    /// In place of the one before.
    fn start_helper(&mut self, admin: bool) {
        let last = self.helper.take();
        self.reader = Reader::default();
        self.number += 1;
        (self.admin, self.seconds) = (admin, 0);
        self.problem = None;
        let stop = Arc::new(AtomicBool::new(false));
        self.helper = Some(stop.clone());
        let (tx, number) = (self.tx.clone(), self.number);
        std::thread::spawn(move || {
            if let Some(last) = last {
                last.store(true, Relaxed);
                // When it ends, it ends the trace, which has the same name for all of them.
                std::thread::sleep(Duration::from_secs(3));
            }
            if let Err(e) = help(&tx, number, admin && !pretend("no-admin"), &stop) {
                let _ = tx.send(Tell::Helper(number, Some(e)));
            }
        });
    }

    fn draw(&mut self) {
        // Nothing is drawn while a test measures: what it costs would be in the result.
        let place = if !self.shown() || self.trial.as_ref().is_some_and(Trial::measuring) {
            None
        } else if self.game.is_some() {
            front().map(|f| f.monitor)
        } else if self.notice.is_some() || self.message.is_some() {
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
        let testing = self.testing();
        let image = render(&self.rows(), (r.bottom - r.top) as u32);
        let (Some(window), Ok(image)) = (&mut self.window, image) else { return };
        let edge = (r.bottom - r.top) / 54 - image.margin;
        if testing {
            let y = if self.report.is_none() { r.top + edge } else { r.top + (r.bottom - r.top - image.height) / 2 };
            let _ = window.show(&image, (r.left + (r.right - r.left - image.width) / 2, y));
            return;
        }
        let x = if matches!(self.cfg.overlay_corner, Corner::TopLeft | Corner::BottomLeft) { r.left + edge } else { r.right - edge - image.width };
        let y = if matches!(self.cfg.overlay_corner, Corner::TopLeft | Corner::TopRight) { r.top + edge } else { r.bottom - edge - image.height };
        let _ = window.show(&image, (x, y));
    }

    fn rows(&self) -> Vec<Row> {
        let small = |t: &str, c: Color| Row::Text(vec![span(t, Size::Small, c)], Vec::new());
        let key = &self.test_key;
        if self.armed.is_some() {
            return invitation(key, self.seconds >= READY, self.pressed.is_some(), self.missed.is_some());
        }
        if let Some(t) = &self.trial {
            return t.rows(Instant::now(), key);
        }
        if let Some((r, _)) = &self.report {
            return r.rows(key);
        }
        if let Some((m, _)) = &self.message {
            return wrapped(m).iter().map(|l| small(l, WHITE)).collect();
        }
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
            let text = if why == "access denied" { if self.admin { "The frame rate is blocked. Close the game, switch the overlay off and on, and open the game again." } else { "Frame rates need admin rights: see Settings > Overlay." } } else { why };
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

fn order(what: usize) {
    if let Some(t) = tray::running() {
        tray::order(t, what);
    }
}

fn warning(s: &Stutters) -> Vec<Row> {
    let (n, longest) = s.recent();
    let text = if n < 3 { format!("{longest:.0} ms frame, usually {:.0} ms", s.usual) } else { format!("{n} in 5 s, up to {longest:.0} ms") };
    vec![Row::Text(vec![span("Micro stutter", Size::Normal, ORANGE)], vec![span(text, Size::Small, WHITE)])]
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
fn help(tx: &Sender<Tell>, number: u32, admin: bool, stop: &AtomicBool) -> std::result::Result<(), String> {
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
        if stop.load(Relaxed) || tx.send(Tell::Line(number, String::from_utf8_lossy(&line).trim_end().into())).is_err() {
            return Ok(()); // closing the pipe ends the helper
        }
        line.clear();
    }
    let _ = tx.send(Tell::Helper(number, None));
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

/// Anti-cheat programs can keep others from measuring if the game was there first.
const GAME_LAST: &str = "If your game is open, close it. Then click Try again, and open the game when LuxReplay says Ready. Some games block measuring that starts after them.";

/// Why there are no frames although the helper has started, and so wasn't refused admin rights. `asks`: Windows asks for them.
fn blocked(why: &str, asks: bool) -> String {
    match why {
        "access denied" if !asks => no_permission().into(),
        "access denied" => format!("The measuring was blocked, although Windows allowed it. {GAME_LAST}"),
        // (Warnings may come before it.)
        _ => format!("The game can't be measured: {} {GAME_LAST}", why.find("error:").map_or(why, |i| &why[i..]).trim()),
    }
}

/// Admin rights were refused.
fn no_permission() -> &'static str {
    if crate::hardware::asks_for_permission() {
        "Windows needs your permission to measure the game. Try again and choose Yes."
    } else {
        "LuxReplay may not measure the game, and Windows can't ask you because User Account Control (UAC) is turned off on this PC. Exit LuxReplay, right-click it and choose Run as administrator. Or turn UAC on and restart the PC."
    }
}

/// The file name of a process.
fn program(process: u32) -> String {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else { return String::new() };
        let (mut path, mut n) = ([0u16; 1024], 1024);
        let done = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        done.map_or(String::new(), |_| monitors::text(&path).rsplit('\\').next().unwrap_or_default().into())
    }
}

/// Before the test. It stays the same whatever is in front, so that nobody has to wait for the right moment.
fn invitation(key: &str, ready: bool, pressed: bool, missed: bool) -> Vec<Row> {
    let text = |t: &str, size: Size, c: Color| Row::Text(vec![span(t, size, c)], Vec::new());
    let mut rows = vec![text("Test My Game", Size::Normal, WHITE)];
    if !ready {
        rows.push(text("One moment...", Size::Small, DIM));
        return rows;
    }
    rows.push(text("1. Get into the game itself first", Size::Normal, WHITE));
    rows.push(text("Go where you can move around, not a menu or lobby.", Size::Small, WHITE));
    rows.push(text(&format!("2. Press {key} when you are ready"), Size::Big, GREEN));
    if pressed {
        rows.push(text("Looking for your game...", Size::Small, WHITE));
    } else if missed {
        rows.push(text(&format!("No game found. Click into your game, then press {key} again."), Size::Small, ORANGE));
    }
    rows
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

    #[test]
    fn the_key_is_always_in_the_invitation() {
        for (pressed, missed) in [(false, false), (true, false), (false, true)] {
            let text = words(&invitation("F8", true, pressed, missed));
            assert!(text.contains("2. Press F8 when") && text.contains("1. Get into the game"), "{text}");
            assert_eq!(text.contains("No game found"), missed);
        }
        assert!(!words(&invitation("F8", false, false, false)).contains("F8"));
    }

    #[test]
    fn a_blocked_test_says_what_helps() {
        let text = blocked("access denied", true);
        assert!(text.contains("close it") && !text.contains("choose Yes"), "{text}");
        let text = blocked("warning: something else. error: failed to start trace session: 1450", true);
        assert!(text.contains("1450") && !text.contains("something else") && text.contains("close it"), "{text}");
    }

    /// Writes pictures of the panel to look at, as target/overlay-*.bmp.
    #[test]
    #[ignore = "only for looking at it"]
    fn pictures() {
        let (s, recording) = example();
        let note = [("Average of 5 s, lows of 30 s".to_string(), DIM)];
        let before = Some(Game { fps: 152.0, average: 152.0, low: Some(110.0), low01: None });
        let half = |fps, stutters| trial::Figures { fps, low: Some(fps * 0.7), low01: Some(fps * 0.5), stutters, longest_ms: 31.0, gpu_percent: Some(97.0), encoder_percent: Some(stutters as f64), cpu_percent: Some(30.0), lost_percent: Some(0.0) };
        let report = Report { game: "game.exe".into(), when: String::new(), seconds: 30, recording: vec![], without: half(152.0, 1), with: half(141.0, 4) };
        let mut trial = Trial::new(1, String::new(), 30, Instant::now());
        trial.stopped();
        trial.second(vec![10.0; 100], Pc::default(), None, Instant::now());
        trial.tick(Instant::now(), true);
        let mut stutters = Stutters::default();
        std::iter::repeat_n(7.0, 60).chain([41.0]).for_each(|f| {
            stutters.push(f);
        });
        for (name, rows) in [
            ("full", rows(&s, before, &recording, &Config::default(), &note)),
            ("empty", rows(&Summary::default(), None, &[], &Config::default(), &note)),
            ("report", report.rows("F7")),
            ("countdown", trial.rows(Instant::now(), "F7")),
            ("warning", warning(&stutters)),
        ] {
            let i = render_from(if name == "warning" { 0 } else { 24 }, &rows, 1080).unwrap();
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
        let thread = std::thread::spawn(move || help(&tx, 1, false, &s));
        let (mut reader, mut seconds) = (Reader::default(), 0);
        while seconds < 3 {
            match rx.recv_timeout(Duration::from_secs(15)).expect("it says something") {
                Tell::Line(_, l) => {
                    if reader.line(&l) {
                        seconds += 1;
                        let (_, pc) = reader.take(0);
                        println!("{pc:?}");
                        assert!(pc.ram.is_some() && pc.cpu.is_some() && pc.own_mb.is_some());
                    }
                }
                Tell::Helper(_, e) => panic!("{e:?}"),
                _ => {}
            }
        }
        println!("frames: {:?}, sensors: {:?}", reader.no_frames, reader.no_sensors);
        stop.store(true, Relaxed);
        thread.join().unwrap().unwrap();
    }
}
