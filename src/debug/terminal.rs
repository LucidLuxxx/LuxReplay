//! The debug terminal itself: a console window with a live panel at the bottom and everything that
//! happens scrolling by above it. By itself it only shows; nothing is written anywhere.
//!
//! While logging is on, everything also goes into a file in the temp folder. When it is stopped, the
//! terminal offers to save that as a report made for an AI chat. A global hotkey starts and stops
//! logging while the window stays minimized behind a game: the recorder owns the hotkey and passes it
//! on (`link::toggle_logging`), or opens a minimized terminal that logs from the start.

use super::charts::{bar, graph, legend, Moment, HISTORY};
use super::checks::level;
use super::link::{on_toggle, read_msg, Fact, Listener, Msg, Rates, Snapshot, Verdict};
use super::meter::{pc_facts, Meter, Reading};
use super::report::{impact, without_user, Alert, Sample, Segment, Session, Transcript, Watch, M};
use crate::app;
use crate::config::{config_dir, known_folder, Config};
use crate::util::{fmt_mmss, local_now, unique_path};
use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Console::*;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{FOLDERID_Documents, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;

const TITLE: &str = "LuxReplay - Debug terminal";
/// Internal argument: ask whether to keep the report of a terminal that was closed with the X.
pub const SAVE_LATER: &str = "--debug-report";
/// Internal argument, with --debug: opened by the logging hotkey, so start logging right away and
/// never come to the front.
pub const LOG_NOW: &str = "--log";
const REPORT: &str = "LuxReplay debug report";
const TEMP_PREFIX: &str = "luxreplay-debug-";
pub const CHATGPT: &str = "https://chatgpt.com/";
pub const CLAUDE: &str = "https://claude.ai/new";
pub const UPLOAD_HINT: &str = "Upload the file to an AI of your choice, such as ChatGPT or Claude. It begins with instructions for \
    the AI, so you can send it as it is and get a summary with suggestions. Or add what you want, for example \
    \"smoother games\", \"better quality\" or \"smaller files\".";
pub const PRIVACY_HINT: &str = "The file holds your settings, hardware and measurements. No video, no sound, and your user folder's name is \
    removed. It is only on your PC until you upload it.";

/// Columns for the names in the panel, and for the figures behind a chart.
const NAME: usize = 13;
const FIGURES: usize = 38;
/// Rows that stay free for messages; if there are fewer, the panel does without charts.
const ROOM_ABOVE: usize = 8;

const DIM: &str = "\x1b[90m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[91m";
const GREEN: &str = "\x1b[92m";
const YELLOW: &str = "\x1b[93m";
const CYAN: &str = "\x1b[96m";
const RESET: &str = "\x1b[0m";

enum Event {
    /// The number is the value of RUN it belongs to.
    Msg(u32, Msg),
    /// The recorder has gone.
    Gone(u32),
    Key(char),
    /// The hotkey that starts and stops logging.
    Toggle,
    /// Ctrl+C
    Stop,
    /// The X of the window: Windows ends this process in a few seconds.
    WindowClosed,
}

static EVENTS: OnceLock<Sender<Event>> = OnceLock::new();
/// Goes up by one whenever the live view starts or stops: odd while the recorder should report.
static RUN: AtomicU32 = AtomicU32::new(0);

fn is_watching(run: u32) -> bool {
    run % 2 == 1 && RUN.load(Ordering::Relaxed) == run
}

/// The window can't be seen in a game, so hotkeys answer with a sound (if sounds are on).
fn beep(kind: MESSAGEBOX_STYLE) {
    if Config::load().notify_sound {
        unsafe {
            let _ = MessageBeep(kind);
        }
    }
}

const STARTED: MESSAGEBOX_STYLE = MB_ICONASTERISK;
const STOPPED: MESSAGEBOX_STYLE = MB_ICONEXCLAMATION;

/// What to do next.
enum Next {
    /// Show what happens, without logging it.
    Live,
    /// The same, and start a new log.
    Log,
    /// Go on with the log that was just stopped.
    Resume,
    Close,
}

unsafe extern "system" fn on_console_event(kind: u32) -> BOOL {
    let Some(events) = EVENTS.get() else { return BOOL(0) };
    match kind {
        CTRL_C_EVENT | CTRL_BREAK_EVENT => {
            let _ = events.send(Event::Stop);
        }
        CTRL_CLOSE_EVENT => {
            let _ = events.send(Event::WindowClosed);
            // The process ends when this returns; the main thread needs a moment before that.
            std::thread::sleep(Duration::from_secs(4));
        }
        _ => return BOOL(0),
    }
    BOOL(1)
}

/// Text from outside must not be able to control the terminal.
fn plain(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// The console window. Opened by name, because a program without a console has no standard streams.
struct Screen {
    out: File,
    /// Lines of the live panel on screen right now.
    panel: usize,
}

impl Screen {
    fn handle(&self) -> HANDLE {
        HANDLE(self.out.as_raw_handle())
    }

    fn write(&self, text: &str) {
        let text: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().collect();
        for part in text.chunks(8_000) {
            let _ = unsafe { WriteConsoleW(self.handle(), part, None, None) };
        }
    }

    /// (columns, rows) of the visible part.
    fn size(&self) -> (usize, usize) {
        let mut i = CONSOLE_SCREEN_BUFFER_INFO::default();
        match unsafe { GetConsoleScreenBufferInfo(self.handle(), &mut i) } {
            Ok(()) => ((i.srWindow.Right - i.srWindow.Left + 1).max(20) as usize, (i.srWindow.Bottom - i.srWindow.Top + 1).max(1) as usize),
            Err(_) => (100, 30),
        }
    }

    /// Show new lines above the panel, and the panel with its new content.
    fn update(&mut self, lines: &[String], panel: &[String]) {
        let (cols, rows) = self.size();
        let mut o = String::from("\x1b[?25l");
        if self.panel > 0 {
            o.push_str(&format!("\x1b[{}F\x1b[0J", self.panel));
        }
        for l in lines {
            o.push_str(l);
            o.push('\n');
        }
        self.panel = 0;
        if rows > panel.len() + 2 {
            for l in panel {
                o.push_str(&cut(l, cols - 1));
                o.push('\n');
            }
            self.panel = panel.len();
        }
        self.write(&o);
    }
}

/// The first `width` visible characters: a wrapped line would push the panel out of place.
fn cut(line: &str, width: usize) -> String {
    let mut o = String::new();
    let (mut visible, mut escape) = (0, false);
    for c in line.chars() {
        if c == '\x1b' {
            escape = true;
        }
        if escape {
            escape = c != 'm';
        } else {
            visible += 1;
            if visible > width {
                continue;
            }
        }
        o.push(c);
    }
    o
}

struct Terminal {
    screen: Screen,
    events: Receiver<Event>,
    /// The figures since logging started, or since the live view did.
    session: Session,
    logging: bool,
    /// Receives everything as it happens while logging (see `log_path`).
    file: Option<File>,
    /// What the recorder said last about what is running.
    facts: Vec<Fact>,
    meter: Option<Meter>,
    last: Option<Snapshot>,
    rates: Option<Rates>,
    pc: Reading,
    sample: Sample,
    /// The last seconds, for the graphs.
    history: VecDeque<Moment>,
    watch: Watch,
    seconds: u32,
    /// There is something in this session worth a report.
    connected: bool,
    /// The hotkey that starts and stops logging; empty if there is none.
    hotkey: String,
    /// Printed with the next update.
    lines: Vec<String>,
}

/// `log_now`: opened by the logging hotkey, probably during a game.
pub fn run(log_now: bool) {
    unsafe {
        let name = app::instance_name("Local\\LuxReplayDebugTerminal");
        let _one = CreateMutexW(None, true, &name);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if log_now {
                return; // the hotkey was pressed twice while the first terminal was still opening
            }
            if let Ok(window) = FindWindowW(PCWSTR::null(), &HSTRING::from(TITLE)) {
                if IsIconic(window).as_bool() {
                    let _ = ShowWindow(window, SW_RESTORE);
                }
                let _ = SetForegroundWindow(window);
            }
            return;
        }
        if AllocConsole().is_err() {
            return app::fatal("Windows could not open a terminal window.");
        }
        let _ = SetConsoleTitleW(&HSTRING::from(TITLE));
    }
    let console = |name: &str| File::options().read(true).write(true).open(name);
    let (Ok(out), Ok(input)) = (console("CONOUT$"), console("CONIN$")) else {
        return app::fatal("The terminal window could not be used.");
    };
    let listener = match Listener::new() {
        Ok(l) => l,
        Err(e) => return app::fatal(&format!("The debug terminal could not be set up: {e}")),
    };
    let (tx, events) = channel();
    let _ = EVENTS.set(tx.clone());
    let toggles = tx.clone();
    on_toggle(move || {
        let _ = toggles.send(Event::Toggle);
    });
    unsafe {
        let mode = ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        let _ = SetConsoleMode(HANDLE(out.as_raw_handle()), mode);
        let _ = SetConsoleCtrlHandler(Some(on_console_event), true);
    }
    let keys = tx.clone();
    std::thread::spawn(move || read_keys(input, keys));
    std::thread::spawn(move || read_messages(listener, tx));

    if log_now {
        beep(STARTED);
    }
    Terminal {
        screen: Screen { out, panel: 0 },
        events,
        session: new_session(),
        logging: false,
        file: None,
        facts: Vec::new(),
        meter: None,
        last: None,
        rates: None,
        pc: Reading::default(),
        sample: Sample::default(),
        history: VecDeque::new(),
        watch: Watch::default(),
        seconds: 0,
        connected: false,
        hotkey: String::new(),
        lines: Vec::new(),
    }
    .run(log_now);
}

fn new_session() -> Session {
    let settings = current_settings();
    Session {
        version: env!("CARGO_PKG_VERSION").into(),
        started: started_text(),
        pc: pc_facts(),
        settings: [settings.clone(), settings],
        segments: vec![Segment::new("settings at the start".into())],
        problems: Vec::new(),
        transcript: Transcript::default(),
    }
}

fn started_text() -> String {
    let t = local_now();
    format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute)
}

fn current_settings() -> String {
    toml::to_string_pretty(&Config::load()).unwrap_or_default()
}

fn read_keys(input: File, events: Sender<Event>) {
    const KEY_EVENT: u16 = 1;
    let mut records = [INPUT_RECORD::default(); 16];
    let mut n = 0;
    while unsafe { ReadConsoleInputW(HANDLE(input.as_raw_handle()), &mut records, &mut n) }.is_ok() {
        for r in &records[..n as usize] {
            if r.EventType != KEY_EVENT {
                continue;
            }
            let (down, c) = unsafe { (r.Event.KeyEvent.bKeyDown.as_bool(), r.Event.KeyEvent.uChar.UnicodeChar) };
            if let Some(c) = char::from_u32(c as u32).filter(|&c| down && c != '\0') {
                let _ = events.send(Event::Key(c.to_ascii_lowercase()));
            }
        }
    }
}

/// The log of this terminal until the user decides whether to keep it.
fn log_path() -> PathBuf {
    std::env::temp_dir().join(format!("{TEMP_PREFIX}{}.txt", std::process::id()))
}

/// Always empties the pipe right away, also while the window is busy, and closes it when the live
/// view stops: that is the sign for the recorder to stop measuring. Then it waits for the next time.
fn read_messages(first: Listener, events: Sender<Event>) {
    let mut listener = Some(first);
    loop {
        let Some(l) = listener.take().or_else(|| Listener::new().ok()) else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        let Ok(pipe) = l.accept() else { continue };
        let run = RUN.load(Ordering::Relaxed);
        let mut pipe = std::io::BufReader::new(pipe);
        while is_watching(run) {
            let Some(m) = read_msg(&mut pipe) else { break };
            let _ = events.send(Event::Msg(run, m));
        }
        drop(pipe); // before anything reacts to it, so that a new connection finds a new pipe
        if events.send(Event::Gone(run)).is_err() {
            return;
        }
    }
}

impl Terminal {
    /// A line for the log, if there is one.
    fn record(&mut self, line: String) {
        if !self.logging {
            return;
        }
        if let Some(f) = &mut self.file {
            let _ = write!(f, "{}\r\n", without_user(&line));
        }
        self.session.transcript.push(line);
    }

    /// A line on screen and in the log.
    fn say(&mut self, color: &str, text: &str) {
        let text = plain(text);
        let time = local_now().clock();
        self.lines.push(format!("{DIM}{}{RESET} {color}{text}{RESET}", &time[..8]));
        self.record(format!("[{time}] {text}"));
    }

    /// Belongs to the line before.
    fn detail(&mut self, color: &str, text: &str) {
        let text = plain(text);
        self.lines.push(format!("         {color}{text}{RESET}"));
        self.record(format!("    {text}"));
    }

    fn run(mut self, log_now: bool) {
        self.lines.push(format!("{BOLD}LuxReplay debug terminal{RESET}"));
        self.lines.push("Shows what LuxReplay does and what it costs your PC. Change a setting and press Apply to see its effect.".into());
        self.lines.push(format!("{DIM}LuxReplay only measures all this while this window is open.{RESET}\n"));
        let mut next = if log_now { Next::Log } else { Next::Live };
        loop {
            next = match next {
                Next::Close => break,
                Next::Live => {
                    self.start_over();
                    self.watch_recorder()
                }
                Next::Log => {
                    self.start_logging();
                    self.watch_recorder()
                }
                Next::Resume => {
                    self.resume_logging();
                    self.watch_recorder()
                }
            };
        }
        self.screen.write("\x1b[?25h");
    }

    /// Forget the figures so far.
    fn start_over(&mut self) {
        self.session = new_session();
        self.watch = Watch::default(); // so that problems that are still there are mentioned again
        self.connected = self.meter.is_some();
        self.seconds = 0;
    }

    /// Start a new log, also in the middle of the live view.
    fn start_logging(&mut self) {
        self.start_over();
        self.logging = true;
        let file = File::create(log_path()).and_then(|mut f| {
            // This is only ever seen if the PC crashes: stopping replaces it with the full report.
            write!(f, "\u{feff}LuxReplay {} debug log, started {}\r\n\r\n", self.session.version, self.session.started)?;
            Ok(f)
        });
        self.use_file(file);
        self.say(GREEN, "Logging started");
        if self.connected && !self.last.as_ref().is_some_and(|l| l.paused) && !self.facts.is_empty() {
            // It is on screen already, but the log should be complete.
            self.record("Recording with".into());
            for f in std::mem::take(&mut self.facts) {
                self.record(format!("    {}", plain(&format!("{:<18}{}", f.name, f.value))));
                self.facts.push(f);
            }
        }
    }

    /// Logging goes on after a stop, in the same report.
    fn resume_logging(&mut self) {
        self.logging = true;
        self.use_file(File::options().append(true).open(log_path()));
        let before = std::mem::replace(&mut self.session.settings[1], current_settings());
        let changed = if before == self.session.settings[1] { "" } else { ", with settings changed in between" };
        let title = format!("after logging was stopped for a while{changed}");
        let mut segment = Segment::new(title);
        segment.changed = false;
        self.session.segments.push(segment);
        self.watch = Watch::default();
        self.say(GREEN, &format!("Logging resumed{changed}"));
    }

    fn use_file(&mut self, file: std::io::Result<File>) {
        self.file = match file {
            Ok(f) => Some(f),
            Err(e) => {
                self.say(YELLOW, &format!("The log file can't be written ({e}). The log is only kept in this window until you save it."));
                None
            }
        };
    }

    /// " or Ctrl+F9", if there is a hotkey.
    fn or_hotkey(&self) -> String {
        if self.hotkey.is_empty() { String::new() } else { format!(" or {BOLD}{}{RESET}", plain(&self.hotkey)) }
    }

    /// Show what the recorder reports, and log it if logging is on, until the user stops the log or
    /// closes the window.
    fn watch_recorder(&mut self) -> Next {
        self.hotkey = Config::load().debug_toggle_hotkey;
        self.last = None;
        self.rates = None;
        let run = RUN.fetch_add(1, Ordering::Relaxed) + 1;
        let waiting_since = Instant::now();
        let mut asked: Option<Instant> = None;
        let (mut said_not_running, mut said_no_answer) = (false, false);
        let mut found_since: Option<Instant> = None;
        loop {
            let connected = self.meter.is_some();
            if !connected && asked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                asked = Some(Instant::now());
                match app::recorder_window() {
                    Some(window) => {
                        let since = *found_since.get_or_insert_with(Instant::now);
                        app::request_reports(window);
                        if since.elapsed() > Duration::from_secs(10) && !said_no_answer {
                            said_no_answer = true;
                            self.say(YELLOW, "LuxReplay is running but doesn't answer. If you just updated it, choose Exit in its tray menu and start it again.");
                        }
                    }
                    None => {
                        found_since = None;
                        if !said_not_running && waiting_since.elapsed() < Duration::from_secs(60 * 60) {
                            said_not_running = true;
                            self.say(YELLOW, "LuxReplay isn't running. Start it, and this window connects by itself.");
                        }
                    }
                }
            }
            if !self.lines.is_empty() {
                self.draw();
            }
            match self.events.recv_timeout(Duration::from_millis(500)) {
                Ok(Event::Msg(r, m)) if r == run => self.message(m),
                Ok(Event::Key('s')) if !self.logging => self.start_logging(),
                Ok(Event::Toggle) if !self.logging => {
                    self.start_logging();
                    beep(STARTED);
                }
                Ok(Event::Toggle) => {
                    beep(STOPPED);
                    break;
                }
                Ok(Event::Key('q')) | Ok(Event::Stop) => {
                    if self.logging {
                        break;
                    }
                    return Next::Close;
                }
                // (messages of an earlier run are of no use any more)
                Ok(Event::Key(_)) | Ok(Event::Msg(..)) | Err(RecvTimeoutError::Timeout) => {}
                Ok(Event::WindowClosed) => self.window_closed(self.logging),
                Ok(Event::Gone(r)) if r != run => {}
                Ok(Event::Gone(_)) => {
                    self.say(YELLOW, "LuxReplay has stopped.");
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => return Next::Close,
            }
        }
        RUN.fetch_add(1, Ordering::Relaxed);
        self.meter = None;
        if !self.logging {
            return Next::Live; // waits until LuxReplay is back
        }
        if self.connected {
            return self.finish();
        }
        self.say(YELLOW, "Logging stopped. LuxReplay had not connected yet, so there is nothing to save.");
        self.discard_log();
        Next::Live
    }

    fn message(&mut self, m: Msg) {
        match m {
            Msg::Hello { version, pid } => {
                self.meter = Some(Meter::new(pid));
                self.facts.clear();
                self.history.clear();
                self.connected = true;
                self.say(GREEN, &format!("Connected to LuxReplay {version} (process {pid})"));
                self.session.version = version;
            }
            Msg::Log { time, text } => {
                let (time, text) = (plain(&time), plain(&text));
                let bad = ["fail", "error", "refused", "not available"].iter().any(|w| text.to_lowercase().contains(w));
                self.lines.push(format!("{DIM}{}{RESET} {}{text}{RESET}", time.get(..8).unwrap_or(&time), if bad { YELLOW } else { DIM }));
                self.record(format!("[{time}] log: {text}"));
            }
            Msg::Session { facts } => {
                self.say(BOLD, "Now recording with");
                for f in &facts {
                    self.detail("", &format!("{:<18}{}", f.name, f.value));
                }
                self.facts = facts;
            }
            Msg::Changed { changes, how } => {
                self.hotkey = Config::load().debug_toggle_hotkey;
                self.say(CYAN, "Settings changed");
                for c in &changes {
                    self.detail(CYAN, &format!("{}: {} -> {}", c.setting, c.from, c.to));
                }
                self.detail("", &format!("{how} Checking the result..."));
                let title: Vec<String> = changes.iter().map(|c| format!("{} {}", c.setting, c.to)).collect();
                self.session.segments.push(Segment::new(plain(&format!("after changing to {}", title.join(", ")))));
            }
            Msg::Checked { checks } => {
                self.say(CYAN, "Checked the change");
                for c in checks {
                    let (color, word) = match c.verdict {
                        Verdict::Ok => (GREEN, "[ OK ]"),
                        Verdict::Note => (YELLOW, "[NOTE]"),
                        Verdict::Problem => (RED, "[FAIL]"),
                    };
                    self.detail(color, &format!("{word} {}: {}", c.setting, c.detail));
                    if c.verdict == Verdict::Problem {
                        let when = local_now().clock();
                        self.session.problems.push(plain(&format!("[{when}] {}: {}", c.setting, c.detail)));
                    }
                }
            }
            Msg::Stats(now) => self.second(now),
        }
    }

    /// New figures, once a second.
    fn second(&mut self, now: Snapshot) {
        let pc = self.meter.as_mut().map(|m| m.read()).unwrap_or_default();
        self.rates = self.last.as_ref().and_then(|old| Rates::between(old, &now));
        self.sample = Sample::new(&now, self.rates.as_ref(), &pc);
        self.pc = pc;
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(Moment {
            fps: self.sample.get(M::Fps),
            mbps: self.sample.get(M::Mbps),
            lost: self.sample.get(M::Lost).is_some_and(|v| v >= 1.0),
        });
        if now.paused != self.last.as_ref().is_some_and(|l| l.paused) {
            self.say(YELLOW, if now.paused { "Recording is paused" } else { "Recording resumed" });
        }
        for alert in self.watch.update(&now, &self.sample) {
            match alert {
                Alert::Started(name, text) => {
                    self.say(RED, &format!("{name}: {text}"));
                    let when = local_now().clock();
                    self.session.problems.push(plain(&format!("[{when}] {name}: {text}")));
                }
                Alert::Over(name) => self.say(GREEN, &format!("Over: {name}")),
            }
        }
        if now.rec.is_some() {
            if let Some(s) = self.session.segments.last_mut() {
                s.add(&self.sample);
            }
            if let Some(moved) = impact(&self.session.segments) {
                self.say(CYAN, "What the change did (average before -> after; what is on screen matters too)");
                if moved.is_empty() {
                    self.detail("", "no measurable difference");
                }
                for l in moved {
                    self.detail("", &l);
                }
            }
        }
        if self.seconds % 10 == 0 {
            let line = format!("[{}] figures: {}", local_now().clock(), self.sample.line());
            self.record(line);
        }
        self.seconds += 1;
        self.last = Some(now);
        self.draw();
    }

    fn draw(&mut self) {
        // Also while logging: this costs next to nothing, and not in the recorder but in this process.
        let (cols, rows) = self.screen.size();
        let mut panel = self.panel(cols, true);
        if rows < panel.len() + ROOM_ABOVE {
            panel = self.panel(cols, false);
        }
        self.screen.update(&std::mem::take(&mut self.lines), &panel);
    }

    /// The charts are left out if the window is too narrow for them.
    fn panel(&self, cols: usize, charts: bool) -> Vec<String> {
        let charts = Some(cols.saturating_sub(1 + NAME + FIGURES).min(HISTORY)).filter(|w| charts && *w >= 16);
        let rule = format!("{DIM}{}{RESET}", "-".repeat(cols - 1));
        let keys = if self.logging {
            format!("{RED}{BOLD}LOGGING{RESET} {}   {BOLD}[Q]{RESET}{} stop, then choose whether to save", fmt_mmss(self.seconds), self.or_hotkey())
        } else {
            format!("{BOLD}LIVE{RESET}, not logging   {BOLD}[S]{RESET}{} start logging to a file   {BOLD}[Q]{RESET} close", self.or_hotkey())
        };
        let Some(now) = &self.last else {
            return vec![rule, "Waiting for LuxReplay...".into(), keys];
        };
        let s = &self.sample;
        let row = |name: &str, text: String| format!("{BOLD}{name:<NAME$}{RESET}{text}");
        let mut out = vec![rule];
        match &now.rec {
            None if now.paused => out.push(row("Recording", format!("{YELLOW}paused{RESET}"))),
            None => out.push(row("Recording", format!("{RED}{}{RESET}", plain(now.error.as_deref().unwrap_or("not running"))))),
            Some(rec) => {
                let lost = s.get(M::Lost).unwrap_or(0.0);
                let color = if lost >= 1.0 { RED } else { GREEN };
                out.push(row("Recording", format!(
                    "{color}{}{RESET} of {} | screen delivers {} | repeated {} | lost {}",
                    s.show(M::Fps), rec.fps, s.show(M::Delivered), s.show(M::Repeated), s.show(M::Lost)
                )));
                let gpu = if rec.hardware && charts.is_some() { String::new() } else if rec.hardware { format!(" | GPU encoder {} (all programs {})", s.show(M::AppEncoder), s.show(M::PcEncoder)) } else { " | runs on the CPU".into() };
                out.push(row("Encoder", format!("{} per frame, slowest {} | {}{gpu}", s.show(M::EncodeMs), s.show(M::EncodeMaxMs), s.show(M::Mbps))));
                let used = (rec.video_bytes + rec.audio_bytes) / 1_048_576;
                let sound = match (rec.audio, rec.audio_ok) {
                    (true, true) => level(rec.desktop_peak),
                    (true, false) => format!("{RED}not working{RESET}"),
                    _ => "off".into(),
                };
                let mic = match (rec.mic, rec.mic_ok) {
                    (true, true) => level(rec.mic_peak),
                    (true, false) => format!("{RED}not working{RESET}"),
                    _ => "off".into(),
                };
                out.push(if charts.is_some() {
                    row("Sound", format!("desktop {sound} | mic {mic}"))
                } else {
                    row("Replay", format!(
                        "{} of {} | {used} MB (video limit {} MB) | sound {sound} | mic {mic}",
                        fmt_mmss(rec.buffered_secs as u32), fmt_mmss(rec.replay_secs), rec.video_limit / 1_048_576
                    ))
                });
            }
        }
        if let Some(width) = charts {
            out.extend(self.charts(width, now));
        } else {
            out.push(row("LuxReplay", format!(
                "CPU {} | RAM {} | GPU 3D {} | video memory {}",
                s.show(M::AppCpu), s.show(M::AppRam), s.show(M::App3d), s.show(M::AppVram)
            )));
            out.push(row("This PC", format!(
                "CPU {} | RAM {} | GPU 3D {} | video memory {}",
                s.show(M::PcCpu), s.show(M::PcRam), s.show(M::Pc3d), s.show(M::PcVram)
            )));
        }
        let lost = if now.lost > 0 { format!("   {DIM}({} messages left out){RESET}", now.lost) } else { String::new() };
        out.push(keys + &lost);
        out
    }

    fn charts(&self, width: usize, now: &Snapshot) -> Vec<String> {
        let (s, pc) = (&self.sample, &self.pc);
        let row = |name: &str, chart: String, text: String| format!("{BOLD}{name:<NAME$}{RESET}{chart} {text}");
        let mut out = vec![format!("{:<NAME$}{}", "", legend())];
        // What Windows doesn't say has no bar.
        let mut percent = |name: &str, app: M, all: M| {
            if let (Some(a), Some(b)) = (s.get(app), s.get(all)) {
                out.push(row(name, bar(width, a / 100.0, b / 100.0), format!("{}, LuxReplay {}", s.show(all), s.show(app))));
            }
        };
        percent("CPU", M::AppCpu, M::PcCpu);
        percent("GPU 3D", M::App3d, M::Pc3d);
        percent("GPU encoder", M::AppEncoder, M::PcEncoder);
        let mut memory = |name: &str, app: f64, used: f64, total: f64| {
            let text = format!("{:.1} of {:.1} GB, LuxReplay {app:.0} MB", used / 1024.0, total / 1024.0);
            out.push(row(name, bar(width, app / total, used / total), text));
        };
        if let (Some(app), Some(used), Some(total)) = (pc.app_ram_mb, pc.pc_ram, pc.ram_total_mb) {
            memory("RAM", app, used / 100.0 * total, total);
        }
        if let Some(v) = pc.vram {
            memory("Video memory", v.app_mb, v.used_mb, v.total_mb);
        }
        let Some(rec) = &now.rec else { return out };

        let mut own = |name: &str, value: f64, most: f64, text: String| {
            let part = if most > 0.0 { value / most } else { 0.0 };
            out.push(row(name, bar(width, part, part), text));
        };
        let (have, want) = (rec.buffered_secs.min(rec.replay_secs as f64), rec.replay_secs as f64);
        own("Replay ready", have, want, format!("{} of {}", fmt_mmss(rec.buffered_secs as u32), fmt_mmss(rec.replay_secs)));
        let (video, limit) = (rec.video_bytes as f64 / 1_048_576.0, rec.video_limit as f64 / 1_048_576.0);
        own("Memory limit", video, limit, format!("{video:.0} of {limit:.0} MB of video"));
        if let Some(ms) = s.get(M::EncodeMs) {
            let most = 1000.0 / rec.fps.max(1) as f64;
            own("Frame time", ms, most, format!("{ms:.2} of {most:.1} ms per frame"));
        }

        let mut history = |name: &str, top: f64, value: fn(&Moment) -> Option<f64>, text: String, scale: String| {
            let [upper, middle, lower] = graph(width, &self.history, top, value);
            out.push(row(name, upper, text));
            out.push(row("", middle, format!("{DIM}{scale}{RESET}")));
            out.push(row("", lower, String::new()));
        };
        let lost = if s.get(M::Lost).is_some_and(|v| v >= 1.0) { format!(", {RED}lost {}{RESET}", s.show(M::Lost)) } else { String::new() };
        history("Frame rate", rec.fps as f64, |m| m.fps, s.show(M::Fps) + &lost, format!("last {width} s, red = frames lost"));
        let top = self.history.iter().rev().take(width).filter_map(|m| m.mbps).fold(0.0, f64::max);
        history("Bitrate", top, |m| m.mbps, s.show(M::Mbps), format!("last {width} s, highest {top:.1} Mbps"));
        out
    }

    // ---- the end --------------------------------------------------------------------------------

    /// The next key, or None when the window is being closed. The hotkey counts as S, because this
    /// is only used after logging was stopped.
    fn key(&self) -> Option<char> {
        loop {
            match self.events.recv() {
                Ok(Event::Key(c)) => return Some(c),
                Ok(Event::Stop) => return Some('\x1b'),
                Ok(Event::WindowClosed) | Err(_) => return None,
                Ok(Event::Toggle) => {
                    beep(STARTED);
                    return Some('s');
                }
                Ok(Event::Msg(..)) | Ok(Event::Gone(_)) => {}
            }
        }
    }

    fn finish(&mut self) -> Next {
        self.session.settings[1] = current_settings();
        self.say("", "Logging stopped");
        self.logging = false;
        self.file = None;
        // Until the user has decided, so that nothing is lost whatever happens to this window.
        let kept = std::fs::write(log_path(), for_file(&self.session.report(&[])));
        let mut lines = std::mem::take(&mut self.lines);
        if let Some(s) = self.session.segments.iter().rev().find(|s| s.seconds > 0) {
            lines.push(format!("\n{BOLD}Summary: {}, {} seconds{RESET}", s.title, s.seconds));
            lines.extend(s.table());
        }
        if self.session.problems.is_empty() {
            lines.push(format!("\n{GREEN}No problems were noticed.{RESET}"));
        } else {
            lines.push(format!("\n{YELLOW}Problems that were noticed:{RESET}"));
            let n = self.session.problems.len();
            lines.extend(self.session.problems.iter().skip(n.saturating_sub(8)).map(|p| format!("  {p}")));
        }
        if let Err(e) = kept {
            lines.push(format!("\n{YELLOW}The log is only kept in this window until you save it: {e}{RESET}"));
        }
        lines.push(format!("\n{BOLD}Save this log as a report?{RESET}"));
        lines.push(format!("An AI such as ChatGPT or Claude can read it and suggest settings for you.\n{DIM}{PRIVACY_HINT}{RESET}\n"));
        lines.push(format!("{BOLD}[Y]{RESET} save   {BOLD}[N]{RESET} don't save   {BOLD}[S]{RESET}{} go on logging", self.or_hotkey()));
        self.screen.update(&lines, &[]);
        let path = loop {
            match self.key() {
                None => self.window_closed(true),
                Some('n') => {
                    self.discard_log();
                    self.lines.push(format!("\n{DIM}Not saved. Back to the live view.{RESET}\n"));
                    return Next::Live;
                }
                Some('s') => return Next::Resume,
                // Saved first and completed afterwards, so that nothing is lost if the window is closed.
                Some('y') | Some('\r') => match save(&self.session.report(&[]), REPORT) {
                    Ok(p) => break p,
                    Err(e) => self.screen.write(&format!(
                        "\n{RED}The report could not be saved: {e}{RESET}\n{BOLD}[Y]{RESET} try again   {BOLD}[N]{RESET} don't save   {BOLD}[S]{RESET} go on logging\n"
                    )),
                },
                Some(_) => {}
            }
        };
        self.discard_log();
        self.screen.write("\nChecking which encoders this PC has, so the AI can suggest them...\n");
        let _ = std::fs::write(&path, for_file(&self.session.report(&crate::system::probe_encoders())));
        self.screen.write(&format!(
            "\n{GREEN}Saved:{RESET} {}\n\n{BOLD}What now?{RESET}\n{UPLOAD_HINT}\n\n{BOLD}[1]{RESET} open ChatGPT   {BOLD}[2]{RESET} open Claude   {BOLD}[3]{RESET} show the file   {BOLD}[S]{RESET}{} start a new log   {BOLD}[Enter]{RESET} back to the live view   {BOLD}[Q]{RESET} close\n",
            path.display(), self.or_hotkey()
        ));
        while let Some(c) = self.key() {
            match c {
                '1' => {
                    show_file(&path); // ready to be dragged into the chat
                    open_website(CHATGPT);
                }
                '2' => {
                    show_file(&path);
                    open_website(CLAUDE);
                }
                '3' => show_file(&path),
                's' => return Next::Log,
                '\r' | '\x1b' => {
                    self.lines.push(String::new());
                    return Next::Live;
                }
                'q' => return Next::Close,
                _ => {}
            }
        }
        Next::Close
    }

    /// Stop logging and delete the file in the temp folder.
    fn discard_log(&mut self) {
        self.logging = false;
        self.file = None;
        let _ = std::fs::remove_file(log_path());
    }

    /// There is no window left to ask in, and only a few seconds: let a process without a console ask
    /// whether to save the log, if there is one (`unsaved`).
    fn window_closed(&mut self, unsaved: bool) -> ! {
        if unsaved && self.seconds > 0 {
            self.session.settings[1] = current_settings();
            self.file = None;
            let path = log_path();
            if std::fs::write(&path, for_file(&self.session.report(&[]))).is_ok() {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).arg(SAVE_LATER).arg(path).spawn();
                }
            }
        } else if unsaved {
            self.discard_log();
        }
        std::process::exit(0);
    }
}

/// Notepad and browsers recognise UTF-8 more reliably with a mark, and old Notepads need \r\n.
fn for_file(text: &str) -> String {
    format!("\u{feff}{}", text.replace('\n', "\r\n"))
}

/// Documents\LuxReplay-Reports, or next to config.toml if Windows doesn't allow that.
pub fn save(report: &str, name: &str) -> std::io::Result<PathBuf> {
    let documents = known_folder(&FOLDERID_Documents).map(|d| PathBuf::from(d).join("LuxReplay-Reports"));
    let mut result = Err(std::io::Error::other("no folder to save in"));
    for dir in documents.into_iter().chain([config_dir().join("reports")]) {
        result = std::fs::create_dir_all(&dir).and_then(|_| {
            let path = unique_path(&dir, &local_now().file_stem(name), "txt");
            std::fs::write(&path, for_file(report)).map(|_| path)
        });
        if result.is_ok() {
            break;
        }
    }
    result
}

pub fn show_file(path: &Path) {
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

pub fn open_website(url: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// `--debug-report <file>`: the terminal was closed with the X, which left its report in the temp
/// folder.
pub fn offer_to_save(file: Option<&String>) {
    let Some(file) = file.map(PathBuf::from) else { return };
    let ours = file.parent() == Some(std::env::temp_dir().as_path().components().as_path())
        && file.file_name().is_some_and(|n| n.to_string_lossy().starts_with(TEMP_PREFIX));
    if !ours {
        return; // only ever touch files this program made
    }
    let ask = |text: String, style| unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("LuxReplay"), style | MB_SETFOREGROUND) };
    let question = format!("Save a report of this debug session?\n\nAn AI such as ChatGPT or Claude can read it and suggest settings for you.\n\n{PRIVACY_HINT}");
    if ask(question, MB_YESNO | MB_ICONQUESTION) == IDYES {
        let saved = std::fs::read_to_string(&file).and_then(|t| save(&t.trim_start_matches('\u{feff}').replace("\r\n", "\n"), REPORT));
        match saved {
            Ok(path) => {
                show_file(&path);
                ask(format!("Saved to\n{}\n\n{UPLOAD_HINT}", path.display()), MB_OK | MB_ICONINFORMATION);
            }
            Err(e) => {
                ask(format!("The report could not be saved: {e}\n\nIt is still here:\n{}", file.display()), MB_OK | MB_ICONERROR);
                return;
            }
        }
    }
    let _ = std::fs::remove_file(&file);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_lines_are_cut_by_what_is_visible() {
        assert_eq!(cut("abcdef", 3), "abc");
        assert_eq!(cut("\x1b[1mab\x1b[0mcdef", 3), "\x1b[1mab\x1b[0mc");
        assert_eq!(cut("\x1b[91mabcdef\x1b[0m", 2), "\x1b[91mab\x1b[0m", "colors are always switched off again");
    }

    #[test]
    fn text_from_outside_cannot_control_the_terminal() {
        assert_eq!(plain("a\x1b[2Jb\r\nc"), "a [2Jb  c");
    }
}
