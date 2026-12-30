//! Game/desktop audio: WASAPI loopback capture of the default output device plus the microphone, mixed
//! and encoded with the chosen FFmpeg audio encoder. Costs next to nothing (one small thread that
//! wakes every few milliseconds).

use crate::ffmpeg::AudioEnc;
use crate::mixer::{Mixer, Src, RATE as MIX_RATE};
use crate::pipeline::Shared;
use crate::ring::{Packet, HNS};
use bytes::Bytes;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, Result as WinResult};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};

const RATE: i64 = 48_000;
const CHANNELS: u32 = 2;
const BYTES_PER_FRAME: usize = 8; // 32-bit float stereo
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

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

pub fn spawn(shared: Arc<Shared>, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            let thread_priority = unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                windows::Win32::System::Threading::SetThreadPriority(
                    windows::Win32::System::Threading::GetCurrentThread(),
                    windows::Win32::System::Threading::THREAD_PRIORITY_ABOVE_NORMAL,
                )
            };
            match thread_priority {
                Ok(()) => crate::log!("audio thread priority: SetThreadPriority(Above Normal) succeeded"),
                Err(e) => crate::log!("audio thread priority: SetThreadPriority(Above Normal) failed: {}", e),
            }
            let _mmcss = MmcssGuard::register(w!("Pro Audio"), "Pro Audio");
            let mut failures = 0u32;
            while !stop.load(Ordering::Relaxed) {
                match run_session(&shared, &stop) {
                    Ok(()) => break,
                    Err(e) => {
                        failures += 1;
                        if failures <= 3 || failures % 30 == 0 {
                            crate::log!("audio session ended: {} (retrying in 2 s, failure #{})", e, failures);
                        }
                        shared.audio_ok.store(false, Ordering::Relaxed);
                        shared.mic_ok.store(false, Ordering::Relaxed);
                        for _ in 0..20 {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            }
        })
        .expect("spawn audio thread")
}

/// One WASAPI capture stream: the default output device in loopback mode (what you hear),
/// or the default microphone.
struct Source {
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Source {
    unsafe fn open(loopback: bool) -> WinResult<Source> {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(if loopback { eRender } else { eCapture }, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

        // Ask the audio engine to hand us 48 kHz / 32-bit float / stereo whatever the device runs at.
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * BYTES_PER_FRAME as u32,
            nBlockAlign: BYTES_PER_FRAME as u16,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if loopback {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &fmt, None)?;
        if let Ok(mf) = client.GetMixFormat() {
            let f = std::ptr::read_unaligned(mf);
            let (tag, ch, rate, bits) = (f.wFormatTag, f.nChannels, f.nSamplesPerSec, f.wBitsPerSample);
            crate::log!(
                "audio: default {} device mixes at {} Hz, {} ch, {} bit (format tag {:#x})",
                if loopback { "output" } else { "microphone" },
                rate,
                ch,
                bits,
                tag
            );
            CoTaskMemFree(Some(mf as *const _));
        }
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        Ok(Source { client, capture })
    }

    /// Move everything the device has captured so far into the mixer.
    unsafe fn drain(&self, which: Src, mixer: &mut Mixer, base: i64, peak: &AtomicU32) -> WinResult<()> {
        loop {
            if self.capture.GetNextPacketSize()? == 0 {
                return Ok(());
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            let mut qpc = 0u64;
            self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
            let ts_frame = ((qpc as i64 - base) as i128 * MIX_RATE as i128 / HNS as i128) as i64;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
            if silent {
                mixer.push(which, ts_frame, frames as usize, None);
            } else {
                let bytes = std::slice::from_raw_parts(data, frames as usize * BYTES_PER_FRAME);
                let pcm: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                if crate::logger::live() {
                    // positive floats sort like their bits
                    let loudest = pcm.iter().fold(0f32, |a, s| a.max(s.abs()));
                    peak.fetch_max(loudest.to_bits(), Ordering::Relaxed);
                }
                mixer.push(which, ts_frame, frames as usize, Some(&pcm));
            }
            self.capture.ReleaseBuffer(frames)?;
        }
    }

    fn stop(&self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

pub fn now_hns() -> i64 {
    let (mut c, mut f) = (0i64, 0i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    (c as i128 * HNS as i128 / f.max(1) as i128) as i64
}

fn run_session(shared: &Shared, stop: &AtomicBool) -> Result<(), String> {
    unsafe {
        let mut encoders = Vec::new();
        for track in &shared.audio {
            let enc = AudioEnc::open(shared.audio_encoder, MIX_RATE as u32, shared.audio_kbps)?;
            *track.params.lock().unwrap() = Some(enc.params()?);
            encoders.push(enc);
        }
        let separate = encoders.len() > 1;
        let desktop = Source::open(true).map_err(|e| e.to_string())?;
        crate::log!("audio: loopback capture running, {} ready, {} track(s)", shared.audio_encoder.label(), encoders.len());
        shared.audio_ok.store(true, Ordering::Relaxed);

        // The microphone is optional: if it can't be opened (no mic, or Windows' microphone
        // privacy switch is off) the desktop sound is still recorded, and we retry now and then.
        let mut mic: Option<Source> = None;
        let mut mic_retry_at = Instant::now();

        let base = now_hns();
        let mut mixer = Mixer::new();
        let mut packets = 0u64;
        // Wait this long past a moment before mixing it, so late packets from either device
        // have arrived. Costs nothing but delays the newest 100 ms of audio.
        let margin = MIX_RATE / 10;

        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));

            mixer.set_mic_gain(shared.mic_boost_percent.load(Ordering::Relaxed) as f32 / 100.0);
            desktop.drain(Src::Desktop, &mut mixer, base, &shared.desktop_peak).map_err(|e| e.to_string())?;

            if shared.mic_enabled {
                if mic.is_none() && Instant::now() >= mic_retry_at {
                    match Source::open(false) {
                        Ok(m) => {
                            crate::log!("audio: microphone capture running");
                            shared.mic_ok.store(true, Ordering::Relaxed);
                            mic = Some(m);
                        }
                        Err(e) => {
                            crate::log!("audio: microphone not available: {}", e);
                            shared.mic_ok.store(false, Ordering::Relaxed);
                            mic_retry_at = Instant::now() + Duration::from_secs(10);
                        }
                    }
                }
                let mut mic_failed = false;
                if let Some(m) = &mic {
                    if let Err(e) = m.drain(Src::Mic, &mut mixer, base, &shared.mic_peak) {
                        crate::log!("audio: microphone stopped: {}", e);
                        mic_failed = true;
                    }
                }
                if mic_failed {
                    if let Some(m) = mic.take() {
                        m.stop();
                    }
                    shared.mic_ok.store(false, Ordering::Relaxed);
                    mic_retry_at = Instant::now() + Duration::from_secs(5);
                }
            }

            let target = (now_hns() - base) * MIX_RATE / HNS - margin;
            if target - mixer.out_pos() > 60 * MIX_RATE {
                // The PC was asleep or the thread was starved for a minute: don't fill the hole,
                // just start a fresh stretch (the old audio is stale by now anyway).
                for track in &shared.audio {
                    track.ring.lock().unwrap().clear();
                }
                mixer.skip_to(target);
            }
            loop {
                // One buffer per track, in the order of `shared.audio`.
                let next = if separate {
                    mixer.next_separate(target).map(|(start, desktop, mic)| (start, vec![desktop, mic]))
                } else {
                    mixer.next_chunk(target).map(|(start, mixed)| (start, vec![mixed]))
                };
                let Some((start, buffers)) = next else { break };
                for ((enc, track), pcm) in encoders.iter_mut().zip(&shared.audio).zip(&buffers) {
                    enc.encode(pcm, start, |e| {
                        packets += 1;
                        let pts = base + e.pts * HNS / MIX_RATE;
                        track.ring.lock().unwrap().push(Packet {
                            pts,
                            dts: pts,
                            duration: e.duration,
                            data: Bytes::copy_from_slice(e.data),
                            key: true,
                        });
                    })?;
                }
            }
        }
        desktop.stop();
        if let Some(m) = mic {
            m.stop();
        }
        crate::log!("audio: stopped after {} packets", packets);
        Ok(())
    }
}
