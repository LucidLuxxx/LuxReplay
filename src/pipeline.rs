//! Ties capture -> encoder -> ring buffers together and writes clips on demand.

use crate::audio;
use crate::capture::{self, Capture, FrameJob, SendCom, Stats, SPARE_SLOTS};
use crate::config::Config;
use crate::debug::link::{Fact, Rec};
use crate::encoder::VideoEncoder;
use crate::encopts::{AudioEncoder, EncoderSettings, RecordFormat};
use crate::ffmpeg::CodecParams;
use crate::mux;
use crate::pacer::{Pacer, Saver};
use crate::ring::{AudioRing, Packet, VideoRing, HNS};
use bytes::Bytes;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateWaitableTimerExW,
    GetCurrentThread, SetThreadPriority, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, THREAD_PRIORITY_ABOVE_NORMAL, TIMER_ALL_ACCESS,
};

/// Sleeps with ~0.5 ms precision. A plain `thread::sleep` is quantised to the system timer tick
/// (often 15.6 ms), which is too coarse to hit every frame at 120 fps. This uses a high-resolution
/// waitable timer (Windows 10 1803+) without changing any system-wide timer settings.
struct Sleeper {
    timer: Option<HANDLE>,
}

impl Sleeper {
    fn new() -> Self {
        let timer = unsafe {
            CreateWaitableTimerExW(None, windows::core::PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
        }
        .ok();
        Sleeper { timer }
    }

    fn sleep_hns(&self, hns: i64) {
        if let Some(t) = self.timer {
            let due = -hns; // negative = relative
            unsafe {
                if SetWaitableTimer(t, &due, 0, None, None, false).is_ok() {
                    WaitForSingleObject(t, 100);
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_micros((hns / 10).max(0) as u64));
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        if let Some(t) = self.timer {
            unsafe {
                let _ = CloseHandle(t);
            }
        }
    }
}

/// Tells Windows that this thread does multimedia work, until it is dropped.
pub struct MmcssGuard {
    handle: Option<HANDLE>,
}

impl MmcssGuard {
    pub fn register(task: windows::core::PCWSTR, label: &str) -> Self {
        let mut task_index = 0u32;
        let handle = match unsafe { AvSetMmThreadCharacteristicsW(task, &mut task_index) } {
            Ok(handle) => {
                crate::log!("MMCSS {} registration succeeded (task index {})", label, task_index);
                Some(handle)
            }
            Err(e) => {
                crate::log!("MMCSS {} registration failed: {}", label, e);
                None
            }
        };
        MmcssGuard { handle }
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.handle {
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(handle);
            }
        }
    }
}

/// One audio track of the clips.
pub struct AudioTrack {
    /// Its name in the file; None when it is the only one.
    pub title: Option<&'static str>,
    pub ring: Mutex<AudioRing>,
    /// Known once the audio thread has opened its encoder.
    pub params: Mutex<Option<Arc<CodecParams>>>,
}

pub struct Shared {
    pub video: Mutex<VideoRing>,
    /// Everything mixed together, or desktop sound and microphone (in this order: many players
    /// only play the first track).
    pub audio: Vec<AudioTrack>,
    pub video_params: Arc<CodecParams>,
    pub audio_encoder: AudioEncoder,
    pub audio_kbps: u32,
    pub fps: u32,
    /// Why the encode thread gave up, if it did (GPU driver reset, encoder error, ...).
    pub failure: Mutex<Option<String>>,
    pub audio_enabled: bool,
    pub audio_ok: AtomicBool,
    pub mic_enabled: bool,
    pub mic_ok: AtomicBool,
    /// Microphone level in percent; read by the audio thread, changeable while recording.
    pub mic_boost_percent: AtomicU32,
    /// Loudest sample since the last look (as f32 bits), only while a debug terminal is open.
    pub desktop_peak: AtomicU32,
    pub mic_peak: AtomicU32,
}

/// What a recording really runs with, for the checks of the debug terminal.
#[derive(Clone, Debug)]
pub struct Running {
    /// The settings in force.
    pub cfg: Config,
    pub native: (u32, u32),
    /// Size of the clips.
    pub size: (u32, u32),
    /// What the encoder accepted. A fallback may need more memory than the user's choice.
    pub used: EncoderSettings,
    pub encoder_name: String,
    pub gpu: String,
    /// The monitor was in HDR mode when recording started.
    pub hdr: bool,
    pub tone_mapped: bool,
}

pub struct SaveInfo {
    pub seconds: f64,
    pub bytes: u64,
    /// Audio packets of all tracks that went into the file (0 = the clip has no sound).
    pub audio_frames: usize,
    /// Whether audio recording is switched on in the settings.
    pub audio_wanted: bool,
    /// The microphone is switched on but wasn't delivering when the clip was saved.
    pub mic_missing: bool,
}

pub struct Pipeline {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    capture: Option<Capture>,
    encode_thread: Option<JoinHandle<()>>,
    audio_thread: Option<JoinHandle<()>>,
    pub summary: String,
    stats: Arc<Stats>,
    /// Number of this recording, counting up with every (re)start.
    run: u32,
    pub running: Running,
    /// Something non-fatal the user should hear about (e.g. HDR conversion unavailable).
    pub warning: Option<String>,
}

impl Pipeline {
    pub fn start(cfg: &Config) -> Result<Pipeline, String> {
        let src = capture::open_source(cfg.monitor).map_err(|e| format!("screen capture setup failed: {e}"))?;
        let (w, h) = cfg.output_size(src.native.0, src.native.1);
        let (encoder, encoder_warning) = VideoEncoder::open_or_fallback(&src.gpu, w, h, cfg.fps, &cfg.encoder_settings())?;
        let summary = format!(
            "{}x{} @ {} fps, encoder: {}, {}, GPU: {}",
            w,
            h,
            cfg.fps,
            encoder.name(),
            encoder.settings.rate_control.label(),
            src.adapter_name
        );
        crate::log!("pipeline: {} (capturing {}x{})", summary, src.native.0, src.native.1);

        let used = encoder.settings.clone();
        let encoder_name = encoder.name();
        let titles: &[Option<&str>] = if cfg.mic_on_own_track() { &[Some("Desktop"), Some("Microphone")] } else { &[None] };
        let shared = Arc::new(Shared {
            video: Mutex::new(VideoRing::new(cfg.replay_seconds, video_memory(cfg, (w, h), &used))),
            audio: titles
                .iter()
                .map(|&title| AudioTrack {
                    title,
                    ring: Mutex::new(AudioRing::new(cfg.replay_seconds, cfg.max_gop_secs())),
                    params: Mutex::new(None),
                })
                .collect(),
            video_params: encoder.params.clone(),
            audio_encoder: cfg.audio_encoder,
            audio_kbps: cfg.audio_bitrate_kbps,
            failure: Mutex::new(None),
            fps: cfg.fps,
            audio_enabled: cfg.capture_audio,
            audio_ok: AtomicBool::new(false),
            mic_enabled: cfg.capture_audio && cfg.capture_mic,
            mic_ok: AtomicBool::new(false),
            mic_boost_percent: AtomicU32::new(cfg.mic_boost_percent),
            desktop_peak: AtomicU32::new(0),
            mic_peak: AtomicU32::new(0),
        });
        let stop = Arc::new(AtomicBool::new(false));

        let slots = encoder.settings.frames_held() + SPARE_SLOTS;
        let (tx, rx) = sync_channel::<FrameJob>(slots);
        let tone = if cfg.hdr_to_sdr {
            src.hdr.map(|h| {
                let white = if cfg.hdr_paper_white_nits > 0 { cfg.hdr_paper_white_nits as f32 } else { h.sdr_white_nits };
                crate::hdr::ToneParams::new(white, h.peak_nits)
            })
        } else {
            None
        };
        let stats = Arc::new(Stats::default());
        let cap = Capture::start(&src, (w, h), cfg.fps, cfg.capture_cursor, tone, slots, tx, stats.clone())
            .map_err(|e| format!("could not start capture: {e}"))?;
        let tone_mapped = tone.is_some() && cap.warning.is_none();
        let warning = encoder_warning.or_else(|| cap.warning.clone());
        let summary = match (&src.hdr, tone.is_some()) {
            (Some(h), true) => format!("{summary}, HDR->SDR (white {:.0} nits, peak {:.0})", h.sdr_white_nits, h.peak_nits),
            (Some(_), false) => format!("{summary}, HDR monitor (conversion off)"),
            _ => summary,
        };

        let enc = SendCom(encoder);
        let (sh, st, stt) = (shared.clone(), stop.clone(), stats.clone());
        let gate = cap.gate.clone();
        let encode_thread = std::thread::Builder::new()
            .name("encode".into())
            .spawn(move || encode_loop(enc, rx, sh, st, stt, gate))
            .map_err(|e| e.to_string())?;
        let audio_thread = cfg.capture_audio.then(|| audio::spawn(shared.clone(), stop.clone()));

        Ok(Pipeline {
            shared,
            stop,
            capture: Some(cap),
            encode_thread: Some(encode_thread),
            audio_thread,
            summary,
            stats,
            run: RUNS.fetch_add(1, Ordering::Relaxed),
            running: Running {
                cfg: cfg.clone(),
                native: src.native,
                size: (w, h),
                used,
                encoder_name,
                gpu: src.adapter_name.clone(),
                hdr: src.hdr.is_some(),
                tone_mapped,
            },
            warning,
        })
    }

    pub fn hdr(&self) -> bool {
        self.running.hdr
    }

    /// The numbers for the debug terminal. Costs nothing while nobody asks.
    pub fn numbers(&self) -> Rec {
        let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let peak = |a: &AtomicU32| f32::from_bits(a.swap(0, Ordering::Relaxed));
        let (s, sh) = (&self.stats, &self.shared);
        let mut rec = Rec {
            run: self.run,
            fps: sh.fps,
            hardware: self.running.used.encoder.is_hardware(),
            arrived: get(&s.arrived),
            late_us: get(&s.late_us),
            kept: get(&s.kept),
            dropped: get(&s.dropped_busy),
            superseded: get(&s.superseded),
            repeated: get(&s.duplicated),
            skipped: get(&s.skipped),
            encoded: get(&s.encoded),
            encoded_bytes: get(&s.encoded_bytes),
            encode_us: get(&s.encode_us),
            encode_max_us: s.encode_max_us.swap(0, Ordering::Relaxed),
            audio_bytes: sh.audio.iter().map(|t| t.ring.lock().unwrap().bytes() as u64).sum(),
            replay_secs: self.running.cfg.replay_seconds,
            audio: sh.audio_enabled,
            audio_ok: sh.audio_ok.load(Ordering::Relaxed),
            mic: sh.mic_enabled,
            mic_ok: sh.mic_ok.load(Ordering::Relaxed),
            desktop_peak: peak(&sh.desktop_peak),
            mic_peak: peak(&sh.mic_peak),
            ..Rec::default()
        };
        let ring = sh.video.lock().unwrap();
        rec.video_bytes = ring.bytes() as u64;
        rec.video_limit = ring.max_bytes() as u64;
        rec.buffered_secs = ring.seconds();
        rec.delay_ms = ring.newest_pts().map_or(0, |p| (audio::now_hns() - p) / 10_000);
        rec
    }

    /// A description of this recording for the debug terminal.
    pub fn facts(&self) -> Vec<Fact> {
        let (r, sh) = (&self.running, &self.shared);
        let options = r.used.options(sh.fps).unwrap_or_default();
        let options: Vec<String> = options.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let hdr = match (r.hdr, r.tone_mapped) {
            (true, true) => "monitor in HDR mode, converted to SDR",
            (true, false) => "monitor in HDR mode, not converted",
            _ => "monitor in SDR mode",
        };
        let sound = if sh.audio_enabled {
            let sources = if sh.mic_enabled { "desktop and microphone" } else { "desktop" };
            let rate = if sh.audio_encoder.has_bitrate() { format!(" at {} Kbps", sh.audio_kbps) } else { String::new() };
            format!("{sources}, {}{rate}, {} track(s)", sh.audio_encoder.label(), sh.audio.len())
        } else {
            "off".to_string()
        };
        [
            ("Graphics card", r.gpu.clone()),
            ("Picture", format!("{}x{} captured, {}x{} recorded at {} fps, {hdr}", r.native.0, r.native.1, r.size.0, r.size.1, sh.fps)),
            ("Encoder", format!("{} ({})", r.encoder_name, r.used.encoder.ffmpeg_name())),
            ("Rate control", r.used.rate_control.label().to_string()),
            ("Encoder options", options.join(" ")),
            ("Sound", sound),
            ("Memory for video", format!("up to {} MB", sh.video.lock().unwrap().max_bytes() / 1_048_576)),
        ]
        .into_iter()
        .map(|(name, value)| Fact { name: name.into(), value })
        .collect()
    }

    pub fn set_mic_boost(&mut self, percent: u32) {
        self.running.cfg.mic_boost_percent = percent;
        self.shared.mic_boost_percent.store(percent, Ordering::Relaxed);
    }

    /// Recording stopped by itself; the caller should start a new pipeline.
    pub fn failure(&self) -> Option<String> {
        self.shared.failure.lock().unwrap().clone()
    }

    pub fn set_limits(&mut self, cfg: &Config) {
        self.running.cfg.replay_seconds = cfg.replay_seconds;
        self.shared.video.lock().unwrap().set_limits(cfg.replay_seconds, video_memory(cfg, self.running.size, &self.running.used));
        for track in &self.shared.audio {
            track.ring.lock().unwrap().set_window(cfg.replay_seconds);
        }
    }

    pub fn save(&self, secs: u32, format: RecordFormat, path: &Path) -> Result<SaveInfo, String> {
        self.wait_until_encoded(audio::now_hns());
        let video = self.shared.video.lock().unwrap().snapshot(secs);
        if video.len() < 2 {
            return Err("the buffer is still empty — try again in a few seconds".into());
        }
        let start = video[0].pts;
        // Tracks without any sound yet are left out.
        let mut audio = Vec::new();
        for track in &self.shared.audio {
            let packets = track.ring.lock().unwrap().snapshot_from(start);
            let params = track.params.lock().unwrap().clone();
            if let Some(params) = params.filter(|_| !packets.is_empty()) {
                audio.push((track.title, packets, params));
            }
        }
        let audio_frames = audio.iter().map(|t| t.1.len()).sum();
        let seconds = (video.last().unwrap().pts - start) as f64 / HNS as f64;
        crate::log!(
            "save: {} video packets [{} .. {}], {} audio frames in {} track(s) [{} .. {}], audio enabled={}, audio running={}",
            video.len(),
            start,
            video.last().unwrap().pts,
            audio_frames,
            audio.len(),
            audio.first().and_then(|t| t.1.first()).map_or(0, |p| p.pts),
            audio.first().and_then(|t| t.1.last()).map_or(0, |p| p.pts),
            self.shared.audio_enabled,
            self.shared.audio_ok.load(Ordering::Relaxed)
        );
        let sound: Vec<_> = audio.iter().map(|(title, packets, params)| mux::Sound { title: *title, packets, params }).collect();
        mux::write_clip(path, format, &video, self.shared.fps, &self.shared.video_params, &sound)?;
        let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        Ok(SaveInfo { seconds, bytes, audio_frames, audio_wanted: self.shared.audio_enabled,
            mic_missing: self.shared.mic_enabled && !self.shared.mic_ok.load(Ordering::Relaxed),
        })
    }

    /// Encoders hand out a frame only after seeing some of the following ones (B-frames, look-ahead,
    /// frame threads). Give them a moment, so the clip really ends when the key was pressed.
    fn wait_until_encoded(&self, pressed: i64) {
        let give_up = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < give_up && self.failure().is_none() {
            match self.shared.video.lock().unwrap().newest_pts() {
                Some(newest) if newest < pressed => {}
                _ => return,
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(c) = self.capture.take() {
            c.stop();
        }
        if let Some(t) = self.encode_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.audio_thread.take() {
            let _ = t.join();
        }
    }
}

static RUNS: AtomicU32 = AtomicU32::new(1);

fn video_memory(cfg: &Config, size: (u32, u32), used: &EncoderSettings) -> usize {
    let mut cfg = cfg.clone();
    cfg.set_encoder_settings(used.clone());
    let plan = cfg.memory_plan(size, crate::system::ram_mb());
    crate::log!("memory limit: {} MB ({} MB needed)", plan.limit_mb, plan.needed_mb);
    cfg.video_memory_bytes(plan.limit_mb)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameChoice {
    Previous,
    Pending(usize),
}

fn closest_frame(
    previous_pts: Option<i64>,
    pending: impl Iterator<Item = i64>,
    tick: i64,
) -> Option<FrameChoice> {
    let mut best: Option<((u64, bool, i64), FrameChoice)> = None;
    let mut consider = |pts: i64, choice: FrameChoice| {
        let key = (pts.abs_diff(tick), pts > tick, pts);
        if best.as_ref().map_or(true, |(old, _)| key < *old) {
            best = Some((key, choice));
        }
    };
    if let Some(pts) = previous_pts {
        consider(pts, FrameChoice::Previous);
    }
    for (index, pts) in pending.enumerate() {
        consider(pts, FrameChoice::Pending(index));
    }
    best.map(|(_, choice)| choice)
}

fn encode_loop(
    enc: SendCom<VideoEncoder>,
    rx: Receiver<FrameJob>,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    stats: Arc<Stats>,
    gate: Arc<capture::Gate>,
) {
    let thread_priority = unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL)
    };
    match thread_priority {
        Ok(()) => crate::log!("encode thread priority: SetThreadPriority(Above Normal) succeeded"),
        Err(e) => crate::log!("encode thread priority: SetThreadPriority(Above Normal) failed: {}", e),
    }
    let _mmcss = MmcssGuard::register(w!("Playback"), "Playback");
    let mut stats_at = Instant::now();
    let mut stats_prev = [0u64; 6];
    let mut stats_frames_prev = 0u64;
    let mut enc = enc.0;
    let mut incoming: Vec<FrameJob> = Vec::new(); // reused every tick instead of allocating a new Vec
    let mut pending: VecDeque<FrameJob> = VecDeque::new();
    let mut frames_out = 0u64;
    let fail = |what: &str, e: String| {
        crate::log!("{}: {}", what, e);
        *shared.failure.lock().unwrap() = Some(e);
    };

    // Output stays on the CFR grid; its two-frame delay gives capture time to deliver candidates.
    let mut pacer = Pacer::new(shared.fps);
    let sleeper = Sleeper::new();
    let mut last_frame: Option<FrameJob> = None;
    let mut saver = Saver::new(shared.fps);
    let mut saving = false;
    let mut last_fed_src: i64 = i64::MIN; // capture time of the frame used for the previous tick

    'run: loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        // Sleep (precisely) until the next frame tick; captured frames just queue up meanwhile.
        let wait = pacer.wait_hns(crate::audio::now_hns()).unwrap_or(200_000).clamp(5_000, 200_000);
        sleeper.sleep_hns(wait);
        loop {
            match rx.try_recv() {
                Ok(j) => incoming.push(j),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'run,
            }
        }
        for j in incoming.drain(..) {
            pacer.on_frame(j.pts);
            pacer.follow(j.pts);
            pending.push_back(j);
        }

        let now = crate::audio::now_hns();
        while let Some(t) = pacer.peek(now) {
            let Some(choice) =
                closest_frame(last_frame.as_ref().map(|job| job.pts), pending.iter().map(|j| j.pts), t)
            else {
                break;
            };
            let job = match choice {
                FrameChoice::Previous => {
                    let pts = last_frame.as_ref().unwrap().pts;
                    while pending.front().map_or(false, |frame| frame.pts <= pts) {
                        pending.pop_front();
                        stats.superseded.fetch_add(1, Ordering::Relaxed);
                    }
                    last_frame.as_ref().unwrap()
                }
                FrameChoice::Pending(index) => {
                    for _ in 0..index {
                        pending.pop_front();
                        stats.superseded.fetch_add(1, Ordering::Relaxed);
                    }
                    let selected = pending.pop_front().unwrap();
                    last_frame = Some(selected);
                    last_frame.as_ref().unwrap()
                }
            };
            let repeated = job.pts == last_fed_src;
            let save = saver.tick(now, repeated, gate.arrived.load(Ordering::Relaxed));
            if save != saving {
                saving = save;
                pacer.set_saving(save);
                crate::log!("now capturing {}", if save { "only the frames the clip needs" } else { "every frame" });
            }
            gate.tick(save);
            // Reading the clock and counting is only worth it while a debug terminal is open.
            let live = crate::logger::live();
            let started = live.then(Instant::now);
            let result = enc.feed(&job.slot, pacer.index(), |p| {
                if frames_out == 0 {
                    crate::log!("encoder produced its first frame ({} bytes, keyframe={})", p.data.len(), p.key);
                }
                frames_out += 1;
                if live {
                    stats.encoded_bytes.fetch_add(p.data.len() as u64, Ordering::Relaxed);
                }
                shared.video.lock().unwrap().push(Packet {
                    pts: pacer.time_of(p.pts),
                    dts: pacer.time_of(p.dts),
                    duration: 1,
                    data: Bytes::copy_from_slice(p.data),
                    key: p.key,
                });
            });
            if let Err(e) = result {
                fail("encoding stopped", e);
                break 'run;
            }
            if let Some(t) = started {
                let us = t.elapsed().as_micros() as u64;
                stats.encode_us.fetch_add(us, Ordering::Relaxed);
                stats.encode_max_us.fetch_max(us, Ordering::Relaxed);
                stats.encoded.store(frames_out, Ordering::Relaxed);
                stats.skipped.store(pacer.skipped, Ordering::Relaxed);
            }
            if repeated {
                stats.duplicated.fetch_add(1, Ordering::Relaxed);
            }
            last_fed_src = job.pts;
            pacer.advance();
        }

        if crate::logger::to_file() && stats_at.elapsed() >= Duration::from_secs(10) {
            let now_stats = [
                stats.arrived.load(Ordering::Relaxed),
                stats.kept.load(Ordering::Relaxed),
                stats.dropped_busy.load(Ordering::Relaxed),
                pacer.skipped,
                stats.duplicated.load(Ordering::Relaxed),
                stats.superseded.load(Ordering::Relaxed),
            ];
            let secs = stats_at.elapsed().as_secs_f64();
            let per = |i: usize| (now_stats[i] - stats_prev[i]) as f64 / secs;
            crate::log!(
                "frames/s over {:.0}s: windows delivered {:.1}, captured {:.1}, dropped (backlog) {:.1}, skipped ticks {:.1}, repeated {:.1}, superseded (never encoded) {:.1}, encoded {:.1}",
                secs,
                per(0),
                per(1),
                per(2),
                per(3),
                per(4),
                per(5),
                (frames_out - stats_frames_prev) as f64 / secs
            );
            stats_prev = now_stats;
            stats_frames_prev = frames_out;
            stats_at = Instant::now();
        }
    }
    drop(enc);
    crate::log!("encode thread finished ({} frames encoded)", frames_out);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repeated frames per second when a game at `game` fps is recorded, for each second. Windows' timestamps
    /// are those of a monitor with `hz`.
    fn repeats(game: f64, hz: f64, fps: u32) -> Vec<u32> {
        use crate::pacer::{FrameClock, Limiter};
        const SECONDS: usize = 30;
        let (mut clock, mut limiter, mut pacer) = (FrameClock::new(fps), Limiter::new(fps), Pacer::new(fps));
        let (mut pending, mut previous, mut out) = (VecDeque::new(), None, vec![0; SECONDS + 1]);
        let hns = HNS as f64;
        for n in 0..(SECONDS as f64 * game) as i64 {
            let now = 5 * HNS + (n as f64 * hns / game) as i64;
            let stamp = ((now as f64 * hz / hns).ceil() * hns / hz) as i64;
            let pts = clock.time(stamp, now);
            if limiter.accept(pts) {
                pacer.on_frame(pts);
                pending.push_back(pts);
            }
            while let Some(tick) = pacer.peek(now) {
                match closest_frame(previous, pending.iter().copied(), tick).unwrap() {
                    FrameChoice::Previous => {
                        out[((now - 5 * HNS) / HNS) as usize] += 1;
                        pending.retain(|&p| p > previous.unwrap());
                    }
                    FrameChoice::Pending(i) => previous = pending.drain(..=i).last(),
                }
                pacer.advance();
            }
        }
        out
    }

    #[test]
    fn timestamps_of_a_slower_monitor_do_not_repeat_frames() {
        // Apex Legends at 300 fps next to a 75 Hz monitor: every fourth frame was a repeat, for seconds at a time
        for (game, hz) in [(299.9, 74.97), (299.9, 60.0), (240.0, 75.0), (144.0, 60.0), (299.9, 360.0), (237.0, 240.0)] {
            let r = repeats(game, hz, 60);
            // (the first second is for noticing it)
            assert!(r[1..].iter().all(|&n| n == 0), "{game} fps, {hz} Hz: {r:?}");
        }
    }

    #[test]
    fn selects_the_nearest_capture_including_late_arrivals_at_common_rates() {
        for fps in [30, 60, 120] {
            let interval = crate::ring::HNS / fps;
            let tick = 20 * interval;
            let pending = [tick - interval / 5, tick + interval / 2, tick + interval];
            assert_eq!(closest_frame(None, pending.into_iter(), tick), Some(FrameChoice::Pending(0)), "{fps} fps");

            let previous = tick - interval / 3;
            assert_eq!(
                closest_frame(Some(previous), pending[1..].iter().copied(), tick),
                Some(FrameChoice::Previous),
                "{fps} fps should repeat the closest earlier capture"
            );
        }
    }
}
