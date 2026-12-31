//! Video encoding. Hardware encoders get the captured GPU texture directly; CPU encoders (and
//! hardware ones that can't read our textures) get a copy in system memory.

use crate::capture::{fail, Gpu, Slot};
use crate::encopts::{EncoderSettings, VideoEncoderKind};
use crate::ffmpeg::{self, CodecParams, Encoded, Sent};
use std::sync::Arc;
use windows::core::Result as WinResult;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};

/// Copies in flight between "GPU, please copy" and "CPU reads it". Reading a copy only two frames
/// later means the GPU has long finished it, so neither side ever waits for the other.
const READBACK_DEPTH: usize = 3;

struct Readback {
    gpu: Gpu,
    staging: Vec<ID3D11Texture2D>,
    height: usize,
    /// Copies made so far / read so far; `written - read` is how many are waiting.
    written: u64,
    read: u64,
    pts: [i64; READBACK_DEPTH],
}

impl Readback {
    fn new(gpu: &Gpu, w: u32, h: u32) -> WinResult<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = Vec::new();
        for _ in 0..READBACK_DEPTH {
            let mut tex = None;
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex))? };
            staging.push(tex.ok_or_else(|| fail("no staging texture"))?);
        }
        Ok(Readback { gpu: gpu.clone(), staging, height: h as usize, written: 0, read: 0, pts: [0; READBACK_DEPTH] })
    }

    fn copy(&mut self, tex: &ID3D11Texture2D, pts: i64) {
        let i = (self.written % READBACK_DEPTH as u64) as usize;
        unsafe { self.gpu.context.CopyResource(&self.staging[i], tex) };
        self.pts[i] = pts;
        self.written += 1;
    }

    /// Hand the oldest copy to `f` once enough newer ones exist.
    fn take(&mut self, f: impl FnOnce(&[u8], usize, usize, i64) -> Result<(), String>) -> Result<(), String> {
        if self.written - self.read < READBACK_DEPTH as u64 {
            return Ok(());
        }
        let i = (self.read % READBACK_DEPTH as u64) as usize;
        self.read += 1;
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.gpu
                .context
                .Map(&self.staging[i], 0, D3D11_MAP_READ, 0, Some(&mut map))
                .map_err(|e| format!("could not read a frame back from the GPU: {e}"))?;
            let pitch = map.RowPitch as usize;
            let data = std::slice::from_raw_parts(map.pData as *const u8, pitch * (self.height + self.height / 2));
            let r = f(data, pitch, self.height, self.pts[i]);
            self.gpu.context.Unmap(&self.staging[i], 0);
            r
        }
    }
}

pub struct VideoEncoder {
    enc: ffmpeg::VideoEncoder,
    readback: Option<Readback>,
    pub settings: EncoderSettings,
    pub params: Arc<CodecParams>,
}

impl VideoEncoder {
    fn open(gpu: &Gpu, w: u32, h: u32, fps: u32, s: &EncoderSettings) -> Result<VideoEncoder, String> {
        let mut direct_error = None;
        let mut opened = None;
        if s.encoder.takes_d3d11() {
            match ffmpeg::VideoEncoder::open(s, w, h, fps, Some(&gpu.device)) {
                Ok(e) => opened = Some((e, None)),
                Err(e) => direct_error = Some(e),
            }
        }
        // Also the way out when the monitor hangs off a different GPU than the encoder lives on.
        let (enc, readback) = match opened {
            Some(o) => o,
            None => {
                let e = ffmpeg::VideoEncoder::open(s, w, h, fps, None).map_err(|e| direct_error.clone().unwrap_or(e))?;
                if let Some(why) = &direct_error {
                    crate::log!("{}: no direct GPU input ({}), copying frames through RAM", s.encoder.label(), why);
                }
                (e, Some(Readback::new(gpu, w, h).map_err(|e| format!("no readback texture: {e}"))?))
            }
        };
        let params = enc.params()?;
        Ok(VideoEncoder { enc, readback, settings: s.clone(), params })
    }

    /// Open the encoder from the settings. If that fails, keep recording with the closest thing that
    /// works and return a message about it: the same encoder with plain settings, then another
    /// hardware H.264 encoder, then x264.
    pub fn open_or_fallback(gpu: &Gpu, w: u32, h: u32, fps: u32, s: &EncoderSettings) -> Result<(VideoEncoder, Option<String>), String> {
        let first = match VideoEncoder::open(gpu, w, h, fps, s) {
            Ok(e) => return Ok((e, None)),
            Err(e) => e,
        };
        crate::log!("{} failed to start: {}", s.encoder.label(), first);
        // Older NVIDIA GPUs have only the spatial half of adaptive quantization; not worth a message.
        if s.adaptive_quantization {
            if let Ok(e) = VideoEncoder::open(gpu, w, h, fps, &EncoderSettings { spatial_aq_only: true, ..s.clone() }) {
                return Ok((e, None));
            }
        }
        let mut attempts = vec![s.safe_variant()];
        for e in [VideoEncoderKind::NvencH264, VideoEncoderKind::AmfH264, VideoEncoderKind::QsvH264, VideoEncoderKind::X264] {
            if e != s.encoder {
                attempts.push(EncoderSettings { keyint_sec: s.keyint_sec, ..EncoderSettings::defaults(e) });
                if e.is_hardware() {
                    attempts.push(EncoderSettings { keyint_sec: s.keyint_sec, ..EncoderSettings::defaults(e).safe_variant() });
                }
            }
        }
        for a in &attempts {
            match VideoEncoder::open(gpu, w, h, fps, a) {
                Ok(e) => {
                    let instead = if a.encoder == s.encoder { "its basic settings".to_string() } else { a.encoder.label().to_string() };
                    return Ok((e, Some(format!("{} did not start ({first}). Recording with {instead} instead.", s.encoder.label()))));
                }
                Err(e) => crate::log!("fallback {} failed too: {}", a.encoder.label(), e),
            }
        }
        Err(format!("{} did not start: {first}", s.encoder.label()))
    }

    pub fn name(&self) -> String {
        format!("{}{}", self.settings.encoder.label(), if self.readback.is_some() { " (via RAM)" } else { "" })
    }

    /// Encode one frame; finished packets (of this or earlier frames) go to `each`.
    pub fn feed(&mut self, slot: &Slot, pts: i64, mut each: impl FnMut(Encoded)) -> Result<(), String> {
        let enc = &mut self.enc;
        match &mut self.readback {
            None => {
                while enc.send_texture(slot.texture(), pts, slot.clone())? == Sent::Full {
                    enc.receive(&mut each)?;
                }
            }
            Some(rb) => {
                rb.copy(slot.texture(), pts);
                rb.take(|data, pitch, height, pts| {
                    while enc.send_nv12(data, pitch, height, pts)? == Sent::Full {
                        enc.receive(&mut each)?;
                    }
                    Ok(())
                })?;
            }
        }
        enc.receive(each)
    }
}
