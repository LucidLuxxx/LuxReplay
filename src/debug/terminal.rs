//! The debug terminal itself: a console window with a live panel at the bottom and everything that
//! happens scrolling by above it. At the end it offers to save a report made for an AI chat.

use super::checks::level;
use super::link::{read_msg, Listener, Msg, Rates, Snapshot, Verdict};
use super::meter::{pc_facts, Meter};
use super::report::{impact, Alert, Sample, Segment, Session, Transcript, Watch, M};
use crate::app;
use crate::config::{config_dir, known_folder, Config};
use crate::util::{fmt_mmss, local_now, unique_path};
use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Console::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{FOLDERID_Documents, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;

const TITLE: &str = "LuxReplay - Debug terminal";
/// Internal argument: ask whether to keep the report of a terminal that was closed with the X.
pub const SAVE_LATER: &str = "--debug-report";
const TEMP_PREFIX: &str = "luxreplay-debug-";
const CHATGPT: &str = "https://chatgpt.com/";
const CLAUDE: &str = "https://claude.ai/new";
const UPLOAD_HINT: &str = "Upload the file to an AI of your choice, such as ChatGPT or Claude. It begins with instructions for \
    the AI, so you can send it as it is and get a summary with suggestions. Or add what you want, for example \
    \"smoother games\", \"better quality\" or \"smaller files\".";
const PRIVACY_HINT: &str = "The file holds your settings, hardware and measurements. No video, no sound, and your user folder's name is \
    removed. It is only on your PC until you upload it.";

const DIM: &str = "\x1b[90m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[91m";
const GREEN: &str = "\x1b[92m";
const YELLOW: &str = "\x1b[93m";
const CYAN: &str = "\x1b[96m";
const RESET: &str = "\x1b[0m";

enum Event {
    Msg(Msg),
    /// The recorder has gone.
    Gone,
    Key(char),
    /// Ctrl+C
    Stop,
    /// The X of the window: Windows ends this process in a few seconds.
    WindowClosed,
}

static EVENTS: OnceLock<Sender<Event>> = OnceLock::new();
static STOPPED: AtomicBool = AtomicBool::new(false);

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
    session: Session,
    meter: Option<Meter>,
    last: Option<Snapshot>,
    rates: Option<Rates>,
    sample: Sample,
    watch: Watch,
    seconds: u32,
    /// Printed with the next update.
    lines: Vec<String>,
}

pub fn run() {
    unsafe {
        let name = app::instance_name("Local\\LuxReplayDebugTerminal");
        let _one = CreateMutexW(None, true, &name);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(window) = FindWindowW(PCWSTR::null(), &HSTRING::from(TITLE)) {
                let _ = ShowWindow(window, SW_RESTORE);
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
    unsafe {
        let mode = ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        let _ = SetConsoleMode(HANDLE(out.as_raw_handle()), mode);
        let _ = SetConsoleCtrlHandler(Some(on_console_event), true);
    }
    let keys = tx.clone();
    std::thread::spawn(move || read_keys(input, keys));
    std::thread::spawn(move || read_messages(listener, tx));

    let settings = current_settings();
    Terminal {
        screen: Screen { out, panel: 0 },
        events,
        session: Session {
            version: env!("CARGO_PKG_VERSION").into(),
            started: started_text(),
            pc: pc_facts(),
            settings: [settings.clone(), settings],
            segments: vec![Segment::new("settings at the start".into())],
            problems: Vec::new(),
            transcript: Transcript::default(),
        },
        meter: None,
        last: None,
        rates: None,
        sample: Sample::default(),
        watch: Watch::default(),
        seconds: 0,
        lines: Vec::new(),
    }
    .run();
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

/// Always empties the pipe right away, also while the window is busy, and closes it when the user
/// stops: that is the sign for the recorder to stop measuring.
fn read_messages(listener: Listener, events: Sender<Event>) {
    if let Ok(pipe) = listener.accept() {
        let mut pipe = std::io::BufReader::new(pipe);
        while !STOPPED.load(Ordering::Relaxed) {
            let Some(m) = read_msg(&mut pipe) else { break };
            let _ = events.send(Event::Msg(m));
        }
    }
    let _ = events.send(Event::Gone);
}

impl Terminal {
    /// A line on screen and in the report.
    fn say(&mut self, color: &str, text: &str) {
        let text = plain(text);
        let time = local_now().clock();
        self.lines.push(format!("{DIM}{}{RESET} {color}{text}{RESET}", &time[..8]));
        self.session.transcript.push(format!("[{time}] {text}"));
    }

    /// Belongs to the line before.
    fn detail(&mut self, color: &str, text: &str) {
        let text = plain(text);
        self.lines.push(format!("         {color}{text}{RESET}"));
        self.session.transcript.push(format!("    {text}"));
    }

    fn run(mut self) {
        self.lines.push(format!("{BOLD}LuxReplay debug terminal{RESET}"));
        self.lines.push("Shows what LuxReplay does and what it costs your PC. Change a setting and press Apply to see its effect.".into());
        self.lines.push(format!("{DIM}LuxReplay only measures all this while this window is open.{RESET}\n"));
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
                Ok(Event::Msg(m)) => self.message(m),
                Ok(Event::Key('q')) | Ok(Event::Stop) => break,
                Ok(Event::Key(_)) | Err(RecvTimeoutError::Timeout) => {}
                Ok(Event::WindowClosed) => return self.window_closed(),
                Ok(Event::Gone) => {
                    self.say(YELLOW, "LuxReplay has stopped, so there is nothing more to see.");
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        STOPPED.store(true, Ordering::Relaxed);
        if self.meter.take().is_some() {
            self.finish();
        }
        self.screen.write("\x1b[?25h");
    }

    fn message(&mut self, m: Msg) {
        match m {
            Msg::Hello { version, pid } => {
                self.meter = Some(Meter::new(pid));
                self.say(GREEN, &format!("Connected to LuxReplay {version} (process {pid})"));
                self.session.version = version;
            }
            Msg::Log { time, text } => {
                let (time, text) = (plain(&time), plain(&text));
                let bad = ["fail", "error", "refused", "not available"].iter().any(|w| text.to_lowercase().contains(w));
                self.lines.push(format!("{DIM}{}{RESET} {}{text}{RESET}", time.get(..8).unwrap_or(&time), if bad { YELLOW } else { DIM }));
                self.session.transcript.push(format!("[{time}] log: {text}"));
            }
            Msg::Session { facts } => {
                self.say(BOLD, "Now recording with");
                for f in facts {
                    self.detail("", &format!("{:<18}{}", f.name, f.value));
                }
            }
            Msg::Changed { changes, how } => {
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
            self.session.transcript.push(line);
        }
        self.seconds += 1;
        self.last = Some(now);
        self.draw();
    }

    fn draw(&mut self) {
        let panel = self.panel();
        self.screen.update(&std::mem::take(&mut self.lines), &panel);
    }

    fn panel(&self) -> Vec<String> {
        let rule = format!("{DIM}{}{RESET}", "-".repeat(self.screen.size().0 - 1));
        let keys = format!("{BOLD}[Q]{RESET} stop debugging and save a report");
        let Some(now) = &self.last else {
            return vec![rule, "Waiting for LuxReplay...".into(), format!("{BOLD}[Q]{RESET} close")];
        };
        let s = &self.sample;
        let row = |name: &str, text: String| format!("{BOLD}{name:<11}{RESET}{text}");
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
                let gpu = if rec.hardware { format!(" | GPU encoder {} (all programs {})", s.show(M::AppEncoder), s.show(M::PcEncoder)) } else { " | runs on the CPU".into() };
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
                out.push(row("Replay", format!(
                    "{} of {} | {used} MB (video limit {} MB) | sound {sound} | mic {mic}",
                    fmt_mmss(rec.buffered_secs as u32), fmt_mmss(rec.replay_secs), rec.video_limit / 1_048_576
                )));
            }
        }
        out.push(row("LuxReplay", format!(
            "CPU {} | RAM {} | GPU 3D {} | video memory {}",
            s.show(M::AppCpu), s.show(M::AppRam), s.show(M::App3d), s.show(M::AppVram)
        )));
        out.push(row("This PC", format!("CPU {} | RAM {} | GPU 3D {}", s.show(M::PcCpu), s.show(M::PcRam), s.show(M::Pc3d))));
        let lost = if now.lost > 0 { format!("   {DIM}({} messages left out){RESET}", now.lost) } else { String::new() };
        out.push(keys + &lost);
        out
    }

    // ---- the end --------------------------------------------------------------------------------

    /// The next key, or None when the window is being closed.
    fn key(&self) -> Option<char> {
        loop {
            match self.events.recv() {
                Ok(Event::Key(c)) => return Some(c),
                Ok(Event::Stop) => return Some('\x1b'),
                Ok(Event::WindowClosed) | Err(_) => return None,
                Ok(Event::Msg(_)) | Ok(Event::Gone) => {}
            }
        }
    }

    fn finish(&mut self) {
        self.session.settings[1] = current_settings();
        self.say("", "Debugging stopped");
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
        lines.push(format!("\n{BOLD}Save a report of this session to a file?{RESET}"));
        lines.push(format!("An AI such as ChatGPT or Claude can read it and suggest settings for you.\n{DIM}{PRIVACY_HINT}{RESET}\n"));
        lines.push(format!("{BOLD}[Y]{RESET} save   {BOLD}[N]{RESET} close without saving"));
        self.screen.update(&lines, &[]);
        loop {
            match self.key() {
                None => return self.window_closed(),
                Some('y') | Some('\r') => break,
                Some('n') | Some('\x1b') => return,
                Some(_) => {}
            }
        }
        // Saved first and completed afterwards, so that nothing is lost if the window is closed.
        let path = match save(&self.session.report(&[])) {
            Ok(p) => p,
            Err(e) => {
                self.screen.write(&format!("\n{RED}The report could not be saved: {e}{RESET}\nPress any key to close."));
                self.key();
                return;
            }
        };
        self.screen.write("\nChecking which encoders this PC has, so the AI can suggest them...\n");
        let _ = std::fs::write(&path, for_file(&self.session.report(&crate::system::probe_encoders())));
        self.screen.write(&format!(
            "\n{GREEN}Saved:{RESET} {}\n\n{BOLD}What now?{RESET}\n{UPLOAD_HINT}\n\n{BOLD}[1]{RESET} open ChatGPT   {BOLD}[2]{RESET} open Claude   {BOLD}[3]{RESET} show the file   {BOLD}[Enter]{RESET} close\n",
            path.display()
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
                '\r' | '\x1b' | 'q' => return,
                _ => {}
            }
        }
    }

    /// There is no window left to ask in, and only a few seconds: put the report aside and let a
    /// process without a console ask.
    fn window_closed(&mut self) {
        if self.seconds > 0 {
            self.session.settings[1] = current_settings();
            let path = std::env::temp_dir().join(format!("{TEMP_PREFIX}{}.txt", std::process::id()));
            if std::fs::write(&path, for_file(&self.session.report(&[]))).is_ok() {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).arg(SAVE_LATER).arg(path).spawn();
                }
            }
        }
        std::process::exit(0);
    }
}

/// Notepad and browsers recognise UTF-8 more reliably with a mark, and old Notepads need \r\n.
fn for_file(text: &str) -> String {
    format!("\u{feff}{}", text.replace('\n', "\r\n"))
}

/// Documents\LuxReplay-Reports, or next to config.toml if Windows doesn't allow that.
fn save(report: &str) -> std::io::Result<PathBuf> {
    let documents = known_folder(&FOLDERID_Documents).map(|d| PathBuf::from(d).join("LuxReplay-Reports"));
    let mut result = Err(std::io::Error::other("no folder to save in"));
    for dir in documents.into_iter().chain([config_dir().join("reports")]) {
        result = std::fs::create_dir_all(&dir).and_then(|_| {
            let path = unique_path(&dir, &local_now().file_stem("LuxReplay debug report"), "txt");
            std::fs::write(&path, for_file(report)).map(|_| path)
        });
        if result.is_ok() {
            break;
        }
    }
    result
}

fn show_file(path: &Path) {
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

fn open_website(url: &str) {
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
        let saved = std::fs::read_to_string(&file).and_then(|t| save(&t.trim_start_matches('\u{feff}').replace("\r\n", "\n")));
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
