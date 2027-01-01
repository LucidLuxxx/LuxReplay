//! The recorder as a process of its own, and the thread of the tray program that looks after it.
//!
//! Every start of the recorder is a new process. libobs can't be started in one process over and over (after about a
//! dozen times it crashes in its Windows capture), and this way a crash costs the replay but not the program.
//!
//! The tray writes "save" to the recorder's input; closing the input ends it. The recorder answers in lines.

use crate::config::{self, Config};
use crate::overlay::Recording;
use crate::recorder::Recorder;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Internal argument.
pub const ARG: &str = "--record";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// What a line from the recorder starts with. Anything else is chatter of a library.
const RECORDING: &str = "LuxReplay recording ";
const FAILED: &str = "LuxReplay failed ";
const SAVED: &str = "LuxReplay saved ";
const NOT_SAVED: &str = "LuxReplay not saved ";
const STATS: &str = "LuxReplay stats ";
/// Between the lines of the details.
const NEXT: char = '\u{1f}';

fn say(kind: &str, text: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{kind}{}", text.replace(['\r', '\n'], " "));
    let _ = out.flush();
}

/// The recorder's process.
pub fn run() {
    let mut cfg = Config::load();
    let recorder = match Recorder::start(&mut cfg) {
        Ok(r) => r,
        Err(e) => return say(FAILED, &e),
    };
    say(RECORDING, &[std::slice::from_ref(&recorder.summary), &recorder.details].concat().join(&NEXT.to_string()));
    let mut ticks = 0;
    let (tx, orders) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if line.is_err() || tx.send(()).is_err() {
                break;
            }
        }
    });
    loop {
        match orders.recv_timeout(Duration::from_secs(1)) {
            Ok(()) => match recorder.save() {
                Ok(p) => say(SAVED, &p.display().to_string()),
                Err(e) => say(NOT_SAVED, &e),
            },
            Err(RecvTimeoutError::Timeout) => {
                if let Some((frames, lost)) = recorder.frames().filter(|_| ticks > 0) {
                    say(STATS, &format!("{frames} {lost}"));
                }
                ticks += 1;
                if !recorder.running() {
                    return say(FAILED, "OBS stopped recording.");
                }
                if ticks % 2 == 0 && recorder.monitor_changed() {
                    return; // the next one starts with the new size
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // If libobs hangs while it stops, nobody waits for it.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        std::process::exit(1);
    });
}

pub enum Event {
    /// What the recorder does now, and whether that is a problem the user should hear about.
    State { text: String, problem: bool },
    /// It records now: in a few words, and the encoder with its settings line by line.
    Recording { text: String, details: Vec<String> },
    Stats(Recording),
    /// After `Task::Stop`, once nothing is being recorded any more.
    Stopped,
    Saved(Result<PathBuf, String>),
}

pub enum Task {
    /// With the saved settings.
    Start,
    Stop,
    Save,
    Exit,
    /// From recorder number n: a line, or that it has ended.
    Heard(u32, Option<String>),
}

struct Running {
    child: Child,
    input: Option<ChildStdin>,
    number: u32,
    recording: bool,
}

impl Running {
    fn spawn(number: u32, tasks: &Sender<Task>) -> Result<Running, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        // What libobs says when it crashes.
        let _ = std::fs::create_dir_all(config::dir());
        let errors = std::fs::File::create(config::dir().join("errors.log")).map_or(Stdio::null(), Stdio::from);
        let mut child = Command::new(exe)
            .arg(ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(errors)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("The recorder could not be started: {e}"))?;
        let input = child.stdin.take();
        if let Some(out) = child.stdout.take() {
            let tasks = tasks.clone();
            std::thread::spawn(move || {
                let mut lines = BufReader::new(out);
                let mut line = Vec::new();
                while lines.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                    let _ = tasks.send(Task::Heard(number, Some(String::from_utf8_lossy(&line).trim_end().into())));
                    line.clear();
                }
                let _ = tasks.send(Task::Heard(number, None));
            });
        }
        Ok(Running { child, input, number, recording: false })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.input = None;
        let since = Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) {
            if since.elapsed() > Duration::from_secs(7) {
                let _ = self.child.kill();
                let _ = self.child.wait();
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Starts the thread. It keeps a recorder running from `Start` to `Stop`, whatever happens to it.
pub fn start(tell: impl Fn(Event) + Send + 'static) -> (Sender<Task>, std::thread::JoinHandle<()>) {
    let (tasks, todo) = channel();
    let own = tasks.clone();
    let thread = std::thread::spawn(move || {
        let mut recorder: Option<Running> = None;
        let mut number = 0;
        // When to try (again), and how long to wait after the next failure.
        let mut next: Option<Instant> = None;
        let mut pause = Duration::ZERO;
        let mut last_problem = String::new();
        loop {
            let wait = next.map_or(Duration::from_secs(3600), |n| n.saturating_duration_since(Instant::now()));
            let task = match todo.recv_timeout(wait) {
                Ok(t) => t,
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    if next.take().is_some() {
                        drop(recorder.take()); // there is only ever one
                        number += 1;
                        match Running::spawn(number, &own) {
                            Ok(r) => recorder = Some(r),
                            Err(e) => {
                                tell(Event::State { text: format!("Not recording: {e}"), problem: true });
                                next = Some(Instant::now() + Duration::from_secs(60));
                            }
                        }
                    }
                    continue;
                }
            };
            match task {
                Task::Start => {
                    (next, pause) = (Some(Instant::now()), Duration::ZERO);
                    last_problem.clear();
                }
                Task::Stop => {
                    next = None;
                    drop(recorder.take());
                    tell(Event::Stopped);
                }
                Task::Exit => return,
                Task::Save => {
                    let sent = recorder.as_mut().filter(|r| r.recording).and_then(|r| r.input.as_mut()).is_some_and(|i| i.write_all(b"save\n").is_ok());
                    if !sent {
                        tell(Event::Saved(Err("Nothing is being recorded.".into())));
                    }
                }
                Task::Heard(n, line) => {
                    let Some(r) = recorder.as_mut().filter(|r| r.number == n) else { continue };
                    let Some(line) = line else {
                        // It ended by itself. At once the first time, then less and less often.
                        let was_recording = r.recording;
                        drop(recorder.take());
                        if was_recording {
                            tell(Event::State { text: "Starting again".into(), problem: false });
                        } else if last_problem.is_empty() {
                            last_problem = "OBS ended unexpectedly.".into();
                            tell(Event::State { text: format!("Not recording: {last_problem}"), problem: true });
                        }
                        next = Some(Instant::now() + pause);
                        pause = (pause * 2).clamp(Duration::from_secs(5), Duration::from_secs(60));
                        continue;
                    };
                    if let Some(what) = line.strip_prefix(RECORDING) {
                        r.recording = true;
                        last_problem.clear();
                        let mut lines = what.split(NEXT).map(String::from);
                        let text = format!("Recording: {}", lines.next().unwrap_or_default());
                        tell(Event::Recording { text, details: lines.collect() });
                    } else if let Some(s) = line.strip_prefix(STATS) {
                        if let Some((frames, lost)) = s.split_once(' ').and_then(|(f, l)| f.parse().ok().zip(l.parse().ok())) {
                            tell(Event::Stats(Recording { frames, lost, mbps: None }));
                        }
                    } else if let Some(e) = line.strip_prefix(FAILED) {
                        r.recording = false;
                        tell(Event::State { text: format!("Not recording: {e}"), problem: e != last_problem });
                        last_problem = e.into();
                    } else if let Some(path) = line.strip_prefix(SAVED) {
                        pause = Duration::ZERO; // it works
                        tell(Event::Saved(Ok(path.into())));
                    } else if let Some(e) = line.strip_prefix(NOT_SAVED) {
                        tell(Event::Saved(Err(e.into())));
                    }
                }
            }
        }
    });
    (tasks, thread)
}
