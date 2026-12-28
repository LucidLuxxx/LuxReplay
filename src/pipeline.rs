//! Ties capture -> encoder -> ring buffers together and writes clips on demand.

use crate::audio;
use crate::capture::{self, Capture, FrameJob, Nv12Pool, SendCom, Stats, MAX_INFLIGHT};
use crate::config::{Config, AUDIO_BITRATE};
use crate::encoder::VideoEncoder;
use crate::h264::{convert_annexb, split_annexb, ParamSets};
use crate::mux::{self, AudioParams, VideoParams};
use crate::pacer::Pacer;
use crate::ring::{AudioRing, Packet, VideoRing, HNS};
use bytes::Bytes;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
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

struct MmcssGuard {
    handle: Option<HANDLE>,
}

impl MmcssGuard {
    fn register(task: windows::core::PCWSTR, label: &str) -> Self {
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

pub struct Shared {
    pub video: Mutex<VideoRing>,
    pub audio: Mutex<AudioRing>,
    pub params: Mutex<Option<ParamSets>>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub audio_enabled: bool,
    pub audio_ok: AtomicBool,
    pub mic_enabled: bool,
    pub mic_ok: AtomicBool,
    /// Microphone level in percent; read by the audio thread, changeable while recording.
    pub mic_boost_percent: AtomicU32,
}

pub struct SaveInfo {
    pub seconds: f64,
    pub bytes: u64,
    /// AAC frames that went into the file (0 = the clip has no sound).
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
    /// The monitor was in HDR mode when recording started.
    hdr: bool,
    /// Something non-fatal the user should hear about (e.g. HDR conversion unavailable).
    pub warning: Option<String>,
}

impl Pipeline {
    pub fn start(cfg: &Config) -> Result<Pipeline, String> {
        let src = capture::open_source(cfg.monitor, cfg.gpu_priority).map_err(|e| format!("screen capture setup failed: {e}"))?;
        let (w, h) = cfg.output_size(src.native.0, src.native.1);
        let bitrate = cfg.video_bitrate(w, h);
        let encoder = VideoEncoder::new(&src.gpu.device, w, h, cfg.fps, bitrate).map_err(|e| format!("{e}"))?;
        let summary = format!(
            "{}x{} @ {} fps, {:.1} Mbps, encoder: {}, GPU: {}",
            w,
            h,
            cfg.fps,
            bitrate as f64 / 1e6,
            encoder.name,
            src.adapter_name
        );
        crate::log!("pipeline: {} (capturing {}x{})", summary, src.native.0, src.native.1);

        let shared = Arc::new(Shared {
            video: Mutex::new(VideoRing::new(cfg.replay_seconds)),
            audio: Mutex::new(AudioRing::new(cfg.replay_seconds)),
            params: Mutex::new(None),
            width: w,
            height: h,
            fps: cfg.fps,
            audio_enabled: cfg.capture_audio,
            audio_ok: AtomicBool::new(false),
            mic_enabled: cfg.capture_audio && cfg.capture_mic,
            mic_ok: AtomicBool::new(false),
            mic_boost_percent: AtomicU32::new(cfg.mic_boost_percent),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let inflight = Arc::new(AtomicUsize::new(0));

        let audio_thread = if cfg.capture_audio { Some(audio::spawn(shared.clone(), stop.clone())) } else { None };

        let (tx, rx) = sync_channel::<FrameJob>(MAX_INFLIGHT + 3);
        let tone = if cfg.hdr_to_sdr {
            src.hdr.map(|h| {
                let white = if cfg.hdr_paper_white_nits > 0 { cfg.hdr_paper_white_nits as f32 } else { h.sdr_white_nits };
                crate::hdr::ToneParams::new(white, h.peak_nits)
            })
        } else {
            None
        };
        let stats = Arc::new(Stats::default());
        let cap = Capture::start(&src, (w, h), cfg.fps, cfg.capture_cursor, tone, tx, inflight.clone(), stats.clone())
            .map_err(|e| format!("could not start capture: {e}"))?;
        let warning = cap.warning.clone();
        let summary = match (&src.hdr, tone.is_some()) {
            (Some(h), true) => format!("{summary}, HDR->SDR (white {:.0} nits, peak {:.0})", h.sdr_white_nits, h.peak_nits),
            (Some(_), false) => format!("{summary}, HDR monitor (conversion off)"),
            _ => summary,
        };

        let nv12 = cap.nv12.clone();
        let enc = SendCom(encoder);
        let (sh, st, inf, stt) = (shared.clone(), stop.clone(), inflight.clone(), stats.clone());
        let encode_thread = std::thread::Builder::new()
            .name("encode".into())
            .spawn(move || encode_loop(enc, rx, nv12, sh, st, inf, stt))
            .map_err(|e| e.to_string())?;

        Ok(Pipeline {
            shared,
            stop,
            capture: Some(cap),
            encode_thread: Some(encode_thread),
            audio_thread,
            summary,
            hdr: src.hdr.is_some(),
            warning,
        })
    }

    pub fn hdr(&self) -> bool {
        self.hdr
    }

    pub fn set_mic_boost(&self, percent: u32) {
        self.shared.mic_boost_percent.store(percent, Ordering::Relaxed);
    }

    pub fn set_window(&self, secs: u32) {
        self.shared.video.lock().unwrap().set_window(secs);
        self.shared.audio.lock().unwrap().set_window(secs);
    }

    pub fn save(&self, secs: u32, path: &Path) -> Result<SaveInfo, String> {
        let video = self.shared.video.lock().unwrap().snapshot(secs);
        if video.len() < 2 {
            return Err("the buffer is still empty — try again in a few seconds".into());
        }
        let start = video[0].pts;
        let audio = if self.shared.audio_enabled {
            let frame = 1024 * HNS / 48_000;
            self.shared.audio.lock().unwrap().snapshot_from(start - frame)
        } else {
            Vec::new()
        };
        let params = self
            .shared
            .params
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "the encoder has not produced a keyframe yet".to_string())?;
        let vp = VideoParams { width: self.shared.width, height: self.shared.height, fps: self.shared.fps, params };
        let seconds = (video.last().unwrap().pts - start) as f64 / HNS as f64;
        crate::log!(
            "save: {} video packets [{} .. {}], {} audio frames [{} .. {}], audio enabled={}, audio running={}",
            video.len(),
            start,
            video.last().unwrap().pts,
            audio.len(),
            audio.first().map(|p| p.pts).unwrap_or(0),
            audio.last().map(|p| p.pts).unwrap_or(0),
            self.shared.audio_enabled,
            self.shared.audio_ok.load(Ordering::Relaxed)
        );
        let ap = AudioParams { bitrate: AUDIO_BITRATE };
        mux::write_mp4(path, &video, &vp, if audio.is_empty() { None } else { Some((&audio, &ap)) })?;
        let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        Ok(SaveInfo { seconds, bytes, audio_frames: audio.len(), audio_wanted: self.shared.audio_enabled,
            mic_missing: self.shared.mic_enabled && !self.shared.mic_ok.load(Ordering::Relaxed),
        })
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

fn dec(counter: &AtomicUsize, n: usize) {
    let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_sub(n)));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameChoice {
    Previous,
    Pending(usize),
}

fn closest_frame(
    previous_pts: Option<i64>,
    pending: &[capture::FrameJob],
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
    for (index, job) in pending.iter().enumerate() {
        consider(job.pts, FrameChoice::Pending(index));
    }
    best.map(|(_, choice)| choice)
}

fn encode_loop(
    enc: SendCom<VideoEncoder>,
    rx: Receiver<FrameJob>,
    nv12: Arc<Nv12Pool>,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    inflight: Arc<AtomicUsize>,
    stats: Arc<Stats>,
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
    let mut outs = Vec::new();
    let mut incoming: Vec<FrameJob> = Vec::new(); // reused every tick instead of allocating a new Vec
    let mut pending: VecDeque<FrameJob> = VecDeque::new();
    let mut frames_out = 0u64;
    let mut checked_header = false;

    // Output stays on the CFR grid; its two-frame delay gives capture time to deliver candidates.
    let mut pacer = Pacer::new(shared.fps);
    let sleeper = Sleeper::new();
    let mut last_frame: Option<FrameJob> = None;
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
            pending.push_back(j);
        }

        if let Err(e) = enc.pump(&mut outs) {
            crate::log!("encoder error while reading output: {}", e);
            break;
        }
        let now = crate::audio::now_hns();
        while enc.wants_input() {
            let Some(t) = pacer.peek(now) else { break };
            let pending_slice = pending.make_contiguous();
            let Some(choice) =
                closest_frame(last_frame.as_ref().map(|job| job.pts), pending_slice, t)
            else {
                break;
            };
            let job = match choice {
                FrameChoice::Previous => {
                    let pts = last_frame.as_ref().unwrap().pts;
                    while pending.front().map_or(false, |frame| frame.pts <= pts) {
                        pending.pop_front();
                        dec(&inflight, 1);
                        stats.superseded.fetch_add(1, Ordering::Relaxed);
                    }
                    last_frame.as_ref().unwrap()
                }
                FrameChoice::Pending(index) => {
                    for _ in 0..index {
                        pending.pop_front();
                        dec(&inflight, 1);
                        stats.superseded.fetch_add(1, Ordering::Relaxed);
                    }
                    let selected = pending.pop_front().unwrap();
                    if last_frame.replace(selected).is_some() {
                        dec(&inflight, 1);
                    }
                    last_frame.as_ref().unwrap()
                }
            };
            if let Err(e) = enc.feed(&nv12.textures[job.slot], t) {
                crate::log!("encoder rejected a frame: {}", e);
                break 'run;
            }
            if job.pts == last_fed_src {
                stats.duplicated.fetch_add(1, Ordering::Relaxed);
            }
            last_fed_src = job.pts;
            pacer.advance();
        }
        if let Err(e) = enc.pump(&mut outs) {
            crate::log!("encoder error while reading output: {}", e);
            break;
        }

        if crate::logger::enabled() && stats_at.elapsed() >= Duration::from_secs(10) {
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

        for f in outs.drain(..) {
            frames_out += 1;
            let au = convert_annexb(&f.data);
            if let (Some(sps), Some(pps)) = (au.sps, au.pps) {
                *shared.params.lock().unwrap() = Some(ParamSets { sps, pps });
            }
            if !checked_header {
                checked_header = true;
                if shared.params.lock().unwrap().is_none() {
                    if let Some(h) = enc.sequence_header() {
                        let mut sps = None;
                        let mut pps = None;
                        for n in split_annexb(&h) {
                            match n[0] & 0x1f {
                                7 => sps = Some(n.to_vec()),
                                8 => pps = Some(n.to_vec()),
                                _ => {}
                            }
                        }
                        if let (Some(sps), Some(pps)) = (sps, pps) {
                            *shared.params.lock().unwrap() = Some(ParamSets { sps, pps });
                        }
                    }
                }
                crate::log!(
                    "encoder produced its first frame ({} bytes, keyframe={}, parameter sets known={})",
                    f.data.len(),
                    au.key || f.clean_point,
                    shared.params.lock().unwrap().is_some()
                );
            }
            if au.avcc.is_empty() {
                continue;
            }
            shared.video.lock().unwrap().push(Packet {
                pts: f.pts,
                data: Bytes::from(au.avcc),
                key: au.key || f.clean_point,
            });
        }
    }
    enc.shutdown();
    crate::log!("encode thread finished ({} frames encoded)", frames_out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_the_nearest_capture_including_late_arrivals_at_common_rates() {
        for fps in [30, 60, 120] {
            let interval = crate::ring::HNS / fps;
            let tick = 20 * interval;
            let pending = [
                capture::FrameJob {
                    slot: 0,
                    pts: tick - interval / 5,
                },
                capture::FrameJob {
                    slot: 1,
                    pts: tick + interval / 2,
                },
                capture::FrameJob {
                    slot: 2,
                    pts: tick + interval,
                },
            ];
            assert_eq!(closest_frame(None, &pending, tick), Some(FrameChoice::Pending(0)), "{fps} fps");

            let previous = tick - interval / 3;
            assert_eq!(
                closest_frame(Some(previous), &pending[1..], tick),
                Some(FrameChoice::Previous),
                "{fps} fps should repeat the closest earlier capture"
            );
        }
    }
}
