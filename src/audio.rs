//! Game/desktop audio: WASAPI loopback capture of the default output device, encoded to
//! AAC with the built-in Media Foundation encoder. Costs next to nothing (one small thread
//! that wakes every few milliseconds).

use crate::config::AUDIO_BITRATE;
use crate::mixer::{Mixer, Src, CHUNK, RATE as MIX_RATE};
use crate::pipeline::Shared;
use crate::ring::{Packet, HNS};
use bytes::Bytes;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, Result, GUID};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};

const RATE: i64 = 48_000;
const CHANNELS: u32 = 2;
const BYTES_PER_FRAME: usize = 4; // 16-bit stereo

/// CLSID of the Microsoft AAC encoder MFT (CLSID_AACMFTEncoder).
const CLSID_AAC_ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);

struct AacEncoder {
    mft: IMFTransform,
    out_size: u32,
}

impl AacEncoder {
    fn new() -> Result<Self> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&CLSID_AAC_ENCODER, None, CLSCTX_INPROC_SERVER)?;

            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
            out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AUDIO_BITRATE / 8)?;
            out.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?; // raw AAC, no ADTS headers
            out.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
            mft.SetOutputType(0, &out, 0)?;

            let inp = MFCreateMediaType()?;
            inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            inp.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            inp.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            inp.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            inp.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
            inp.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, BYTES_PER_FRAME as u32)?;
            inp.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE as u32 * BYTES_PER_FRAME as u32)?;
            mft.SetInputType(0, &inp, 0)?;

            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let info = mft.GetOutputStreamInfo(0)?;
            Ok(AacEncoder { mft, out_size: info.cbSize.max(4096) })
        }
    }

    /// Feed PCM, collect any finished AAC frames.
    /// `pts` is the stream position of the first PCM frame in `pcm`, in 100 ns units.
    fn encode(&mut self, pcm: &[u8], pts: i64, out: &mut Vec<Vec<u8>>) -> Result<()> {
        unsafe {
            let buffer = MFCreateMemoryBuffer(pcm.len() as u32)?;
            let mut ptr = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr(), ptr, pcm.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(pcm.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            // The Microsoft AAC encoder rejects samples without a timestamp (0xC00D36C8).
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration((pcm.len() / BYTES_PER_FRAME) as i64 * HNS / RATE)?;

            match self.mft.ProcessInput(0, &sample, 0) {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_NOTACCEPTING => {
                    self.drain(out)?;
                    self.mft.ProcessInput(0, &sample, 0)?;
                }
                Err(e) => return Err(e),
            }
            self.drain(out)
        }
    }

    unsafe fn drain(&mut self, out: &mut Vec<Vec<u8>>) -> Result<()> {
        loop {
            let s = MFCreateSample()?;
            s.AddBuffer(&MFCreateMemoryBuffer(self.out_size)?)?;
            let mut buf = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(Some(s)),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            };
            let mut status = 0u32;
            let r = self.mft.ProcessOutput(0, std::slice::from_mut(&mut buf), &mut status);
            let sample = std::mem::ManuallyDrop::take(&mut buf.pSample);
            let _events = std::mem::ManuallyDrop::take(&mut buf.pEvents);
            match r {
                Ok(()) => {
                    if let Some(sample) = sample {
                        let media = sample.ConvertToContiguousBuffer()?;
                        let mut ptr = std::ptr::null_mut();
                        let mut len = 0u32;
                        media.Lock(&mut ptr, None, Some(&mut len))?;
                        out.push(std::slice::from_raw_parts(ptr, len as usize).to_vec());
                        media.Unlock()?;
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) => return Err(e),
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
    unsafe fn open(loopback: bool) -> Result<Source> {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(if loopback { eRender } else { eCapture }, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

        // Ask the audio engine to hand us 48 kHz / 16-bit / stereo whatever the device runs at.
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * BYTES_PER_FRAME as u32,
            nBlockAlign: BYTES_PER_FRAME as u16,
            wBitsPerSample: 16,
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
    unsafe fn drain(&self, which: Src, mixer: &mut Mixer, base: i64) -> Result<()> {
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
                let pcm: Vec<i16> = bytes.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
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

fn run_session(shared: &Shared, stop: &AtomicBool) -> Result<()> {
    unsafe {
        let desktop = Source::open(true)?;
        let mut aac = AacEncoder::new()?;
        crate::log!("audio: loopback capture running, AAC encoder ready");
        shared.audio_ok.store(true, Ordering::Relaxed);

        // The microphone is optional: if it can't be opened (no mic, or Windows' microphone
        // privacy switch is off) the desktop sound is still recorded, and we retry now and then.
        let mut mic: Option<Source> = None;
        let mut mic_retry_at = Instant::now();

        let base = now_hns();
        let mut mixer = Mixer::new();
        let mut pts_origin: i64 = 0; // frame index the first AAC frame of this stretch corresponds to
        let mut aac_out: i64 = 0;
        let mut encoded: Vec<Vec<u8>> = Vec::new();
        // Wait this long past a moment before mixing it, so late packets from either device
        // have arrived. Costs nothing but delays the newest 100 ms of audio.
        let margin = MIX_RATE / 10;

        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));

            mixer.set_mic_gain(shared.mic_boost_percent.load(Ordering::Relaxed) as f32 / 100.0);
            desktop.drain(Src::Desktop, &mut mixer, base)?;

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
                    if let Err(e) = m.drain(Src::Mic, &mut mixer, base) {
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
                shared.audio.lock().unwrap().clear();
                mixer.skip_to(target);
                pts_origin = target;
                aac_out = 0;
            }
            while let Some((start, pcm)) = mixer.next_chunk(target) {
                aac.encode(&pcm, start * HNS / MIX_RATE, &mut encoded)?;
                for frame in encoded.drain(..) {
                    let pts = base + (pts_origin + aac_out * CHUNK) * HNS / MIX_RATE;
                    if aac_out == 0 && pts_origin == 0 {
                        crate::log!("audio: first AAC frame encoded ({} bytes)", frame.len());
                    }
                    aac_out += 1;
                    shared.audio.lock().unwrap().push(Packet { pts, data: Bytes::from(frame), key: true });
                }
            }
        }
        desktop.stop();
        if let Some(m) = mic {
            m.stop();
        }
        crate::log!("audio: stopped after {} AAC frames", aac_out);
        Ok(())
    }
}
