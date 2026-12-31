//! What the recorder tells the debug terminal, and the pipe it travels through.
//!
//! The recorder must never wait for the terminal: messages go into a bounded queue that a thread of
//! its own empties into the pipe, and when the queue is full they are dropped and counted.

use crate::logger;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Mutex;
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, SECURITY_IDENTIFICATION};
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
use windows::Win32::System::Threading::{CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Msg {
    /// Always the first message.
    Hello { version: String, pid: u32 },
    /// A line of the ordinary log.
    Log { time: String, text: String },
    /// What is running now; sent at the start and whenever recording (re)starts.
    Session { facts: Vec<Fact> },
    Stats(Snapshot),
    /// Settings were changed; `how` says what the recorder did about it.
    Changed { changes: Vec<Change>, how: String },
    /// A few seconds later: did the changes work?
    Checked { checks: Vec<Check> },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Fact {
    pub name: String,
    pub value: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Change {
    pub setting: String,
    pub from: String,
    pub to: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// Fine, but there is something to know about it.
    Note,
    Problem,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Check {
    pub setting: String,
    pub verdict: Verdict,
    pub detail: String,
}

/// The state of the recorder at one moment. Counters only ever go up while the same recording runs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Snapshot {
    pub at_ms: i64,
    pub paused: bool,
    pub error: Option<String>,
    /// Messages dropped because the terminal didn't keep up.
    pub lost: u32,
    pub rec: Option<Rec>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Rec {
    /// Changes when recording restarts, and all counters start again.
    pub run: u32,
    pub fps: u32,
    pub hardware: bool,
    pub arrived: u64,
    /// Time from the moment pictures were shown until LuxReplay had them, all together.
    pub late_us: u64,
    pub kept: u64,
    pub dropped: u64,
    pub superseded: u64,
    pub repeated: u64,
    pub skipped: u64,
    pub encoded: u64,
    pub encoded_bytes: u64,
    /// Time spent handing frames to the encoder and collecting its output.
    pub encode_us: u64,
    /// The slowest frame since the previous snapshot.
    pub encode_max_us: u64,
    /// Age of the newest frame in the replay buffer.
    pub delay_ms: i64,
    pub video_bytes: u64,
    pub video_limit: u64,
    pub audio_bytes: u64,
    pub buffered_secs: f64,
    pub replay_secs: u32,
    pub audio: bool,
    pub audio_ok: bool,
    pub mic: bool,
    pub mic_ok: bool,
    /// Loudest sample since the previous snapshot, 0 to 1. The microphone before "Mic level".
    pub desktop_peak: f32,
    pub mic_peak: f32,
}

/// Per second, between two snapshots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rates {
    pub arrived: f64,
    pub dropped: f64,
    pub repeated: f64,
    pub skipped: f64,
    pub encoded: f64,
    pub kbps: f64,
    /// Average milliseconds from the moment a picture is shown until LuxReplay has it.
    pub late_ms: Option<f64>,
    /// Average milliseconds per frame.
    pub encode_ms: Option<f64>,
}

impl Rates {
    /// None when recording restarted in between, or they are too close together to say anything.
    pub fn between(old: &Snapshot, new: &Snapshot) -> Option<Rates> {
        let (a, b) = (old.rec.as_ref()?, new.rec.as_ref()?);
        let secs = (new.at_ms - old.at_ms) as f64 / 1000.0;
        if a.run != b.run || secs < 0.2 {
            return None;
        }
        let per = |x: u64, y: u64| y.saturating_sub(x) as f64 / secs;
        let frames = b.encoded.saturating_sub(a.encoded);
        let pictures = b.arrived.saturating_sub(a.arrived);
        Some(Rates {
            arrived: per(a.arrived, b.arrived),
            dropped: per(a.dropped, b.dropped),
            repeated: per(a.repeated, b.repeated),
            skipped: per(a.skipped, b.skipped),
            encoded: per(a.encoded, b.encoded),
            kbps: per(a.encoded_bytes, b.encoded_bytes) * 8.0 / 1000.0,
            late_ms: (pictures > 0).then(|| b.late_us.saturating_sub(a.late_us) as f64 / pictures as f64 / 1000.0),
            encode_ms: (frames > 0).then(|| b.encode_us.saturating_sub(a.encode_us) as f64 / frames as f64 / 1000.0),
        })
    }
}

// ---- recorder side ------------------------------------------------------------------------------

struct Link {
    id: u32,
    queue: SyncSender<Msg>,
}

static LINK: Mutex<Option<Link>> = Mutex::new(None);
static NEXT_ID: AtomicU32 = AtomicU32::new(0);
static LOST: AtomicU32 = AtomicU32::new(0);

fn pipe_name(terminal_pid: u32) -> String {
    format!(r"\\.\pipe\LuxReplayDebug-{terminal_pid}")
}

/// Start reporting to the terminal with this process id.
pub fn connect(terminal_pid: u32) -> std::io::Result<()> {
    // Whoever owns the pipe may see who we are, but not act on our behalf.
    let mut pipe = File::options().write(true).security_qos_flags(SECURITY_IDENTIFICATION.0).open(pipe_name(terminal_pid))?;
    let (queue, messages) = sync_channel::<Msg>(1024);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    *LINK.lock().unwrap() = Some(Link { id, queue });
    LOST.store(0, Ordering::Relaxed);
    logger::set_live(true);
    let spawned = std::thread::Builder::new().name("debug link".into()).spawn(move || {
        for m in messages {
            if write_msg(&mut pipe, &m).is_err() {
                disconnect(id); // the terminal was closed
                return;
            }
        }
    });
    spawned.map(|_| ()).inspect_err(|_| disconnect(id))
}

fn disconnect(id: u32) {
    let mut link = LINK.lock().unwrap();
    if link.as_ref().is_some_and(|l| l.id == id) {
        *link = None;
        logger::set_live(false);
    }
}

/// Never waits. Does nothing when no terminal is open.
pub fn send(msg: Msg) {
    if let Some(l) = LINK.lock().unwrap().as_ref() {
        if l.queue.try_send(msg).is_err() {
            LOST.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub fn lost() -> u32 {
    LOST.load(Ordering::Relaxed)
}

const TOGGLE: &str = "Local\\LuxReplayDebugToggle";

/// Let the open terminal start or stop logging. False when there is none.
pub fn toggle_logging() -> bool {
    signal(TOGGLE)
}

/// Wakes whoever waits for this event. False when nobody does.
pub fn signal(event: &str) -> bool {
    unsafe {
        let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, &crate::app::instance_name(event)) else { return false };
        let done = SetEvent(event).is_ok();
        let _ = CloseHandle(event);
        done
    }
}

// ---- terminal side ------------------------------------------------------------------------------

/// Calls `f` each time the recorder wants logging started or stopped (`toggle_logging`).
pub fn on_toggle(f: impl Fn() + Send + 'static) {
    // Created before the thread starts, so that no key press is missed.
    if let Some(event) = open_event(TOGGLE) {
        std::thread::spawn(move || wait_for(event, f));
    }
}

/// An event for `signal`. It stays open until the process ends.
pub struct Event(usize);

pub fn open_event(name: &str) -> Option<Event> {
    unsafe { CreateEventW(None, false, false, &crate::app::instance_name(name)) }.ok().map(|h| Event(h.0 as usize))
}

/// Calls `f` each time the event is signalled. Does not return.
pub fn wait_for(event: Event, mut f: impl FnMut()) {
    while unsafe { WaitForSingleObject(HANDLE(event.0 as *mut _), INFINITE) } == WAIT_OBJECT_0 {
        f();
    }
}

/// The pipe of this terminal, before the recorder has connected.
pub struct Listener(File);

impl Listener {
    pub fn new() -> Result<Listener, String> {
        let name = HSTRING::from(pipe_name(std::process::id()));
        let h = unsafe {
            CreateNamedPipeW(
                &name,
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                64 * 1024,
                0,
                None,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(windows::core::Error::from_thread().to_string());
        }
        Ok(Listener(unsafe { File::from_raw_handle(h.0) }))
    }

    /// Waits until the recorder connects.
    pub fn accept(self) -> Result<File, String> {
        use std::os::windows::io::AsRawHandle;
        let h = HANDLE(self.0.as_raw_handle());
        unsafe {
            if let Err(e) = ConnectNamedPipe(h, None) {
                if GetLastError() != ERROR_PIPE_CONNECTED && e.code() != ERROR_PIPE_CONNECTED.to_hresult() {
                    return Err(e.to_string());
                }
            }
        }
        Ok(self.0)
    }
}

// ---- format: length (4 bytes, little endian), then TOML ------------------------------------------

const MAX_MESSAGE: usize = 1 << 20;

fn write_msg(out: &mut impl Write, m: &Msg) -> std::io::Result<()> {
    let Ok(text) = toml::to_string(m) else { return Ok(()) };
    let mut bytes = (text.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(text.as_bytes());
    out.write_all(&bytes)
}

/// None when the recorder is gone.
pub fn read_msg(from: &mut impl Read) -> Option<Msg> {
    let mut len = [0u8; 4];
    from.read_exact(&mut len).ok()?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return None;
    }
    let mut text = vec![0u8; len];
    from.read_exact(&mut text).ok()?;
    toml::from_str(std::str::from_utf8(&text).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<Msg> {
        let rec = Rec { run: 3, fps: 60, encoded: 600, encoded_bytes: 5_000_000, buffered_secs: 10.0, mic_peak: 0.5, ..Rec::default() };
        vec![
            Msg::Hello { version: "1".into(), pid: 7 },
            Msg::Log { time: "00:00:00.000".into(), text: "quotes \" and \\ and\nnew lines ü".into() },
            Msg::Session { facts: vec![Fact { name: "Encoder".into(), value: "x".into() }] },
            Msg::Stats(Snapshot { at_ms: 5, rec: Some(rec), ..Snapshot::default() }),
            Msg::Stats(Snapshot { paused: true, error: Some("e".into()), ..Snapshot::default() }),
            Msg::Changed { changes: vec![Change { setting: "a".into(), from: "1".into(), to: "2".into() }], how: "live".into() },
            Msg::Checked { checks: vec![Check { setting: "a".into(), verdict: Verdict::Problem, detail: "d".into() }] },
            Msg::Checked { checks: vec![] },
        ]
    }

    #[test]
    fn every_message_survives_the_trip() {
        let mut wire = Vec::new();
        for m in samples() {
            write_msg(&mut wire, &m).unwrap();
        }
        let mut wire = wire.as_slice();
        for m in samples() {
            assert_eq!(read_msg(&mut wire), Some(m));
        }
        assert_eq!(read_msg(&mut wire), None);
        assert_eq!(read_msg(&mut [255u8, 255, 255, 255, 0].as_slice()), None);
    }

    /// The whole life of a connection. One test, because the link is global.
    #[test]
    fn reports_only_while_a_terminal_is_open() {
        assert!(!logger::live());
        assert!(connect(0).is_err() && !logger::live(), "no terminal, no reporting");
        let listener = Listener::new().unwrap();
        assert!(Listener::new().is_err(), "one terminal per process");
        let reader = std::thread::spawn(move || {
            let mut pipe = listener.accept().unwrap();
            loop {
                // other tests may be logging at the same time
                if let Msg::Hello { pid, .. } = read_msg(&mut pipe).unwrap() {
                    return pid; // and closes the pipe
                }
            }
        });
        connect(std::process::id()).unwrap();
        assert!(logger::live());
        send(Msg::Hello { version: String::new(), pid: 42 });
        assert_eq!(reader.join().unwrap(), 42);
        for _ in 0..200 {
            if !logger::live() {
                break;
            }
            send(Msg::Checked { checks: vec![] });
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!logger::live(), "closing the terminal ends the reporting");
        assert!(LINK.lock().unwrap().is_none());
    }

    #[test]
    fn rates_need_two_moments_of_the_same_recording() {
        let at = |at_ms, run, encoded, bytes| Snapshot {
            at_ms,
            rec: Some(Rec { run, encoded, encoded_bytes: bytes, encode_us: encoded * 1500, ..Rec::default() }),
            ..Snapshot::default()
        };
        let r = Rates::between(&at(0, 1, 100, 0), &at(2000, 1, 220, 1_000_000)).unwrap();
        assert_eq!((r.encoded, r.kbps, r.encode_ms), (60.0, 4000.0, Some(1.5)));
        assert!(Rates::between(&at(0, 1, 100, 0), &at(2000, 2, 10, 10)).is_none());
        assert!(Rates::between(&at(0, 1, 100, 0), &at(5, 1, 110, 10)).is_none());
        assert!(Rates::between(&Snapshot::default(), &at(2000, 1, 1, 1)).is_none());
    }
}
