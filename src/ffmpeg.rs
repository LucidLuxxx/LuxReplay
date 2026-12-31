//! Safe wrapper around src/ff/shim.c (which in turn wraps the FFmpeg libraries).

use crate::encopts::{AudioEncoder, EncoderSettings, RecordFormat, VideoEncoderKind};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr::{null, null_mut, NonNull};
use std::sync::{Arc, OnceLock};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

#[repr(C)]
struct Kv {
    key: *const c_char,
    value: *const c_char,
}

#[repr(C)]
struct RawPacket {
    data: *const u8,
    size: c_int,
    key: c_int,
    pts: i64,
    dts: i64,
    duration: i64,
}

#[repr(C)]
struct RawEnc(c_void);
#[repr(C)]
struct RawDec(c_void);
#[repr(C)]
struct RawParams(c_void);
#[repr(C)]
struct RawMux(c_void);
#[repr(C)]
struct RawAudio {
    par: *const RawParams,
    title: *const c_char,
}

type Release = unsafe extern "C" fn(*mut c_void, *mut u8);

unsafe extern "C" {
    fn lux_init(log: extern "C" fn(c_int, *const c_char));
    fn lux_venc_open(codec: *const c_char, w: c_int, h: c_int, fps: c_int, device: *mut c_void, opts: *const Kv, n: c_int, err: *mut c_char, errlen: c_int) -> *mut RawEnc;
    fn lux_venc_send_texture(e: *mut RawEnc, tex: *mut c_void, pts: i64, opaque: *mut c_void, release: Release) -> c_int;
    fn lux_venc_send_nv12(e: *mut RawEnc, y: *const u8, uv: *const u8, pitch: c_int, pts: i64) -> c_int;
    fn lux_aenc_open(codec: *const c_char, rate: c_int, bitrate: i64, err: *mut c_char, errlen: c_int) -> *mut RawEnc;
    fn lux_aenc_send(e: *mut RawEnc, pcm: *const f32, frames: c_int, pts: i64) -> c_int;
    fn lux_aenc_step(e: *mut RawEnc) -> c_int;
    fn lux_enc_receive(e: *mut RawEnc, out: *mut RawPacket) -> c_int;
    fn lux_enc_params(e: *mut RawEnc) -> *mut RawParams;
    fn lux_enc_free(e: *mut RawEnc);
    fn lux_params_free(p: *mut RawParams);
    fn lux_mux_open(path: *const c_char, format: *const c_char, video: *const RawParams, fps: c_int, audio: *const RawAudio, naudio: c_int, opts: *const Kv, n: c_int, err: *mut c_char, errlen: c_int) -> *mut RawMux;
    fn lux_mux_write(m: *mut RawMux, stream: c_int, data: *const u8, size: c_int, pts: i64, dts: i64, duration: i64, key: c_int, err: *mut c_char, errlen: c_int) -> c_int;
    fn lux_mux_close(m: *mut RawMux, err: *mut c_char, errlen: c_int) -> c_int;
    fn lux_enc_flush(e: *mut RawEnc) -> c_int;
    fn lux_dec_open(codecs: *const c_char, par: *const RawParams) -> *mut RawDec;
    fn lux_dec_send(d: *mut RawDec, data: *const u8, size: c_int, pts: i64) -> c_int;
    fn lux_dec_receive(d: *mut RawDec, y: *mut *const u8, pitch: *mut c_int, w: *mut c_int, h: *mut c_int, pts: *mut i64) -> c_int;
    fn lux_dec_free(d: *mut RawDec);
    #[cfg(test)]
    fn lux_check_option(codec: *const c_char, key: *const c_char, value: *const c_char) -> c_int;
}

extern "C" fn on_log(_level: c_int, msg: *const c_char) {
    if crate::logger::enabled() {
        let text = unsafe { CStr::from_ptr(msg) }.to_string_lossy();
        crate::log!("ffmpeg: {}", text);
    }
}

/// Load the FFmpeg DLLs from the folder of the exe. They are delay-loaded, so this must succeed
/// before anything else in this module is used; the error text is meant for the user.
pub fn load() -> Result<(), String> {
    static RESULT: OnceLock<Result<(), String>> = OnceLock::new();
    RESULT
        .get_or_init(|| {
            use windows::core::HSTRING;
            use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
            #[cfg(not(test))]
            let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
            #[cfg(test)]
            let dir = Path::new(env!("LUX_FFMPEG_TEST_DIR")).to_path_buf();
            for dll in env!("LUX_FFMPEG_DLLS").split(';') {
                let path = dir.join(dll);
                unsafe { LoadLibraryExW(&HSTRING::from(path.as_path()), None, LOAD_WITH_ALTERED_SEARCH_PATH) }.map_err(|e| {
                    format!(
                        "{dll} could not be loaded from {} ({}). It belongs in the same folder as LuxReplay.exe: \
                         run the installer again, or unzip the complete portable download.",
                        dir.display(),
                        e.message()
                    )
                })?;
            }
            unsafe { lux_init(on_log) };
            Ok(())
        })
        .clone()
}

/// Buffer for the shim's error messages.
struct ErrBuf([u8; 512]);

impl ErrBuf {
    fn new() -> Self {
        ErrBuf([0; 512])
    }
    fn ptr(&mut self) -> *mut c_char {
        self.0.as_mut_ptr() as *mut c_char
    }
    fn len(&self) -> c_int {
        self.0.len() as c_int
    }
    fn text(&self) -> String {
        let end = self.0.iter().position(|&b| b == 0).unwrap_or(self.0.len());
        String::from_utf8_lossy(&self.0[..end]).into_owned()
    }
}

fn cstr(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| "text contains a NUL character".to_string())
}

/// Calls `f` with the options as C strings.
fn with_opts<R>(opts: &[(String, String)], f: impl FnOnce(*const Kv, c_int) -> R) -> Result<R, String> {
    let owned = opts.iter().map(|(k, v)| Ok((cstr(k)?, cstr(v)?))).collect::<Result<Vec<_>, String>>()?;
    let kv: Vec<Kv> = owned.iter().map(|(k, v)| Kv { key: k.as_ptr(), value: v.as_ptr() }).collect();
    Ok(f(kv.as_ptr(), kv.len() as c_int))
}

/// What a muxer needs to know about an encoded stream.
pub struct CodecParams(NonNull<RawParams>);
unsafe impl Send for CodecParams {}
unsafe impl Sync for CodecParams {} // never modified after creation

impl Drop for CodecParams {
    fn drop(&mut self) {
        unsafe { lux_params_free(self.0.as_ptr()) }
    }
}

pub struct Encoded<'a> {
    pub data: &'a [u8],
    pub key: bool,
    pub pts: i64,
    pub dts: i64,
    pub duration: i64,
}

/// An open encoder. Used from one thread at a time.
struct Encoder(NonNull<RawEnc>);
unsafe impl Send for Encoder {}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { lux_enc_free(self.0.as_ptr()) }
    }
}

impl Encoder {
    fn params(&self) -> Result<Arc<CodecParams>, String> {
        let p = NonNull::new(unsafe { lux_enc_params(self.0.as_ptr()) }).ok_or("out of memory")?;
        Ok(Arc::new(CodecParams(p)))
    }

    fn receive(&mut self, mut each: impl FnMut(Encoded)) -> Result<(), String> {
        loop {
            let mut p = RawPacket { data: null(), size: 0, key: 0, pts: 0, dts: 0, duration: 0 };
            match unsafe { lux_enc_receive(self.0.as_ptr(), &mut p) } {
                1 => {
                    if p.size > 0 {
                        let data = unsafe { std::slice::from_raw_parts(p.data, p.size as usize) };
                        each(Encoded { data, key: p.key != 0, pts: p.pts, dts: p.dts, duration: p.duration });
                    }
                }
                0 => return Ok(()),
                e => return Err(format!("the encoder stopped working (error {e})")),
            }
        }
    }
}

/// With every texture it was given: NVIDIA's encoder still looks at them when it closes, and must not find freed memory.
/// (Fields are dropped in this order.)
pub struct VideoEncoder(Encoder, Vec<ID3D11Texture2D>);

/// `Full` = take the finished packets out first, then send the same frame again.
#[derive(PartialEq, Eq, Debug)]
pub enum Sent {
    Ok,
    Full,
}

fn sent(r: c_int) -> Result<Sent, String> {
    match r {
        0 => Ok(Sent::Ok),
        1 => Ok(Sent::Full),
        e => Err(format!("the encoder rejected a frame (error {e})")),
    }
}

unsafe extern "C" fn drop_box<T>(opaque: *mut c_void, _data: *mut u8) {
    drop(unsafe { Box::from_raw(opaque as *mut T) });
}

impl VideoEncoder {
    /// With a `device` the encoder reads D3D11 textures directly, otherwise frames come from memory.
    pub fn open(s: &EncoderSettings, w: u32, h: u32, fps: u32, device: Option<&ID3D11Device>) -> Result<VideoEncoder, String> {
        load()?;
        let codec = cstr(s.encoder.ffmpeg_name())?;
        let mut err = ErrBuf::new();
        let raw = with_opts(&s.options(fps)?, |kv, n| unsafe {
            let len = err.len();
            lux_venc_open(codec.as_ptr(), w as c_int, h as c_int, fps as c_int, device.map_or(null_mut(), |d| d.as_raw()), kv, n, err.ptr(), len)
        })?;
        NonNull::new(raw).map(|p| VideoEncoder(Encoder(p), Vec::new())).ok_or_else(|| err.text())
    }

    /// `keep` is dropped once the encoder is completely done with the texture.
    pub fn send_texture<T: Send + 'static>(&mut self, tex: &ID3D11Texture2D, pts: i64, keep: T) -> Result<Sent, String> {
        if !self.1.contains(tex) {
            self.1.push(tex.clone());
        }
        let opaque = Box::into_raw(Box::new(keep)) as *mut c_void;
        sent(unsafe { lux_venc_send_texture(self.0 .0.as_ptr(), tex.as_raw(), pts, opaque, drop_box::<T>) })
    }

    /// `data` is an NV12 image: `height` rows of Y followed by `height / 2` rows of UV.
    pub fn send_nv12(&mut self, data: &[u8], pitch: usize, height: usize, pts: i64) -> Result<Sent, String> {
        assert!(data.len() >= pitch * (height + height / 2));
        let uv = &data[pitch * height..];
        sent(unsafe { lux_venc_send_nv12(self.0 .0.as_ptr(), data.as_ptr(), uv.as_ptr(), pitch as c_int, pts) })
    }

    pub fn receive(&mut self, each: impl FnMut(Encoded)) -> Result<(), String> {
        self.0.receive(each)
    }

    pub fn params(&self) -> Result<Arc<CodecParams>, String> {
        self.0.params()
    }

    /// No more frames will come; `receive` then has the rest.
    pub fn flush(&mut self) {
        unsafe { lux_enc_flush(self.0 .0.as_ptr()) };
    }
}

/// Turns encoded video back into pictures.
pub struct Decoder(NonNull<RawDec>);

impl Decoder {
    pub fn open(kind: VideoEncoderKind, params: &CodecParams) -> Result<Decoder, String> {
        use crate::encopts::VideoCodec::*;
        let names = cstr(match kind.codec() { H264 => "h264", Hevc => "hevc", Av1 => "libdav1d av1" })?;
        NonNull::new(unsafe { lux_dec_open(names.as_ptr(), params.0.as_ptr()) }).map(Decoder).ok_or("no decoder".to_string())
    }

    /// An empty `data` ends it. `each` gets the brightness of every finished picture: data, bytes per row, width,
    /// height, and its number.
    pub fn decode(&mut self, data: &[u8], pts: i64, mut each: impl FnMut(&[u8], usize, usize, usize, i64)) -> Result<(), String> {
        let failed = |r: c_int| format!("the clip can't be decoded (error {r})");
        let r = unsafe { lux_dec_send(self.0.as_ptr(), data.as_ptr(), data.len() as c_int, pts) };
        if r < 0 {
            return Err(failed(r));
        }
        loop {
            let (mut y, mut pitch, mut w, mut h, mut pts) = (null(), 0, 0, 0, 0);
            match unsafe { lux_dec_receive(self.0.as_ptr(), &mut y, &mut pitch, &mut w, &mut h, &mut pts) } {
                1 if pitch >= w && w > 0 && h > 0 => {
                    let picture = unsafe { std::slice::from_raw_parts(y, pitch as usize * (h as usize - 1) + w as usize) };
                    each(picture, pitch as usize, w as usize, h as usize, pts);
                }
                0 => return Ok(()),
                e => return Err(failed(e)),
            }
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { lux_dec_free(self.0.as_ptr()) }
    }
}

/// Can this encoder be used on this PC? Opens it for a moment, which is the only reliable check.
pub fn encoder_works(kind: VideoEncoderKind) -> bool {
    settings_work(&EncoderSettings::defaults(kind).safe_variant())
}

/// Does the driver accept these settings?
pub fn settings_work(s: &EncoderSettings) -> bool {
    match VideoEncoder::open(s, 640, 360, 60, None) {
        Ok(_) => true,
        Err(e) => {
            crate::log!("probe: {} refused: {}", s.encoder.label(), e);
            false
        }
    }
}

pub struct AudioEnc(Encoder);

impl AudioEnc {
    pub fn open(kind: AudioEncoder, rate: u32, kbps: u32) -> Result<AudioEnc, String> {
        load()?;
        let codec = cstr(kind.ffmpeg_name())?;
        let bitrate = if kind.has_bitrate() { kbps as i64 * 1000 } else { 0 };
        let mut err = ErrBuf::new();
        let len = err.len();
        let raw = unsafe { lux_aenc_open(codec.as_ptr(), rate as c_int, bitrate, err.ptr(), len) };
        NonNull::new(raw).map(|p| AudioEnc(Encoder(p))).ok_or_else(|| err.text())
    }

    /// Interleaved stereo samples whose first frame is at sample position `pts`.
    pub fn encode(&mut self, pcm: &[f32], pts: i64, mut each: impl FnMut(Encoded)) -> Result<(), String> {
        let check = |r: c_int| if r < 0 { Err(format!("the audio encoder failed (error {r})")) } else { Ok(r) };
        check(unsafe { lux_aenc_send(self.0 .0.as_ptr(), pcm.as_ptr(), (pcm.len() / 2) as c_int, pts) })?;
        while check(unsafe { lux_aenc_step(self.0 .0.as_ptr()) })? == 1 {
            self.0.receive(&mut each)?;
        }
        Ok(())
    }

    pub fn params(&self) -> Result<Arc<CodecParams>, String> {
        self.0.params()
    }
}

/// An audio track to create in a file.
pub struct AudioStream<'a> {
    pub params: &'a CodecParams,
    /// Name shown by editors and players, if the format can store one.
    pub title: Option<&'a str>,
}

/// Writes one clip.
pub struct Muxer(*mut RawMux);

impl Muxer {
    pub fn create(path: &Path, format: RecordFormat, video: &CodecParams, fps: u32, audio: &[AudioStream]) -> Result<Muxer, String> {
        load()?;
        let mut opts: Vec<(String, String)> = format.muxer_options().into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        if format == RecordFormat::Hls {
            let stem = path.with_extension("").to_string_lossy().into_owned();
            opts.push(("hls_segment_filename".into(), format!("{stem}_%03d.ts")));
        }
        let (cpath, cfmt) = (cstr(&path.to_string_lossy())?, cstr(format.muxer())?);
        let titles = audio.iter().map(|a| a.title.map(cstr).transpose()).collect::<Result<Vec<_>, String>>()?;
        let tracks: Vec<RawAudio> = audio
            .iter()
            .zip(&titles)
            .map(|(a, t)| RawAudio { par: a.params.0.as_ptr(), title: t.as_ref().map_or(null(), |t| t.as_ptr()) })
            .collect();
        let mut err = ErrBuf::new();
        let raw = with_opts(&opts, |kv, n| unsafe {
            let len = err.len();
            let (a, na) = (tracks.as_ptr(), tracks.len() as c_int);
            lux_mux_open(cpath.as_ptr(), cfmt.as_ptr(), video.0.as_ptr(), fps as c_int, a, na, kv, n, err.ptr(), len)
        })?;
        if raw.is_null() {
            Err(err.text())
        } else {
            Ok(Muxer(raw))
        }
    }

    /// Stream 0 is video (timestamps in frames), the audio tracks follow from 1 (timestamps in samples).
    pub fn write(&mut self, stream: usize, data: &[u8], pts: i64, dts: i64, duration: i64, key: bool) -> Result<(), String> {
        let mut err = ErrBuf::new();
        let len = err.len();
        let r = unsafe { lux_mux_write(self.0, stream as c_int, data.as_ptr(), data.len() as c_int, pts, dts, duration, key as c_int, err.ptr(), len) };
        if r < 0 { Err(err.text()) } else { Ok(()) }
    }

    pub fn finish(mut self) -> Result<(), String> {
        let mut err = ErrBuf::new();
        let len = err.len();
        let r = unsafe { lux_mux_close(std::mem::replace(&mut self.0, null_mut()), err.ptr(), len) };
        if r < 0 { Err(err.text()) } else { Ok(()) }
    }
}

impl Drop for Muxer {
    fn drop(&mut self) {
        let mut err = ErrBuf::new();
        let len = err.len();
        unsafe { lux_mux_close(self.0, err.ptr(), len) }; // null after finish(), which is fine
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encopts::RateControl;

    /// FFmpeg must know every option we can ever send, and accept its value. This covers the AMD
    /// and Intel encoders too, which need no hardware just to have their options checked.
    #[test]
    fn ffmpeg_knows_every_option_of_every_encoder() {
        load().unwrap();
        let mut bad = Vec::new();
        for enc in VideoEncoderKind::ALL {
            let mut variants = Vec::new();
            for &rc in enc.rate_controls() {
                let base = EncoderSettings { rate_control: rc, lookahead: true, ..EncoderSettings::defaults(enc) };
                for (p, _) in enc.presets() {
                    variants.push(EncoderSettings { preset: p.to_string(), ..base.clone() });
                }
                for (t, _) in enc.tunings() {
                    variants.push(EncoderSettings { tuning: t.to_string(), ..base.clone() });
                }
                for (p, _) in enc.profiles() {
                    variants.push(EncoderSettings { profile: p.to_string(), ..base.clone() });
                }
                variants.push(EncoderSettings { cqp: enc.max_qp(), target_quality: enc.max_qp(), b_frames: enc.max_b_frames().unwrap_or(0), ..base });
            }
            let codec = cstr(enc.ffmpeg_name()).unwrap();
            for s in variants {
                for (k, v) in s.options(60).unwrap() {
                    let (ck, cv) = (cstr(&k).unwrap(), cstr(&v).unwrap());
                    let r = unsafe { lux_check_option(codec.as_ptr(), ck.as_ptr(), cv.as_ptr()) };
                    let line = format!("{} {k}={v} -> {r}", enc.ffmpeg_name());
                    if r < 0 && !bad.contains(&line) {
                        bad.push(line);
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// The most textures the encoder kept at once.
    fn most_held(gpu: &crate::capture::Gpu, s: &EncoderSettings) -> Result<usize, String> {
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 640,
            Height: 360,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut enc = VideoEncoder::open(s, 640, 360, 60, Some(&gpu.device))?;
        // Like the recorder, which uses the same textures again.
        let mut pool = Vec::new();
        for _ in 0..56 {
            let mut tex = None;
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex)) }.map_err(|e| e.to_string())?;
            pool.push((tex.unwrap(), Arc::new(())));
        }
        let mut most = 0;
        for pts in 0..80 {
            let (tex, user) = pool.iter().find(|t| Arc::strong_count(&t.1) == 1).ok_or("it keeps them all")?;
            while enc.send_texture(tex, pts, user.clone())? == Sent::Full {
                enc.receive(|_| ())?;
            }
            // Slower than it can encode them, as in a recording: what is still there is there on purpose.
            std::thread::sleep(std::time::Duration::from_millis(3));
            enc.receive(|_| ())?;
            most = most.max(pool.iter().filter(|t| Arc::strong_count(&t.1) > 1).count());
        }
        Ok(most)
    }

    /// If it keeps more than expected, the recorder runs out of textures and loses frames, as it did with P6 and P7.
    #[test]
    fn no_encoder_keeps_more_frames_than_expected() {
        load().unwrap();
        let Ok(source) = crate::capture::open_source(0) else { return }; // no monitor
        let mut wrong = Vec::new();
        for enc in VideoEncoderKind::ALL.into_iter().filter(|e| e.takes_d3d11() && encoder_works(*e)) {
            let base = EncoderSettings::defaults(enc);
            let mut all = Vec::new();
            for (p, _) in enc.presets() {
                let s = EncoderSettings { preset: p.to_string(), ..base.clone() };
                all.push(EncoderSettings { lookahead: true, ..s.clone() });
                for b_frames in [0, 2, 4].into_iter().filter(|b| *b <= enc.max_b_frames().unwrap_or(0)) {
                    all.push(EncoderSettings { b_frames, ..s.clone() });
                }
                if enc.rate_controls().contains(&RateControl::Lossless) {
                    all.push(EncoderSettings { rate_control: RateControl::Lossless, ..s.clone() });
                }
            }
            for (t, _) in enc.tunings() {
                all.push(EncoderSettings { tuning: t.to_string(), ..base.clone() });
            }
            all.push(EncoderSettings { custom: "rc-lookahead=20".into(), ..base.clone() });
            for s in all {
                // (Not every graphics card has every option.)
                match most_held(&source.gpu, &s) {
                    Ok(n) if n <= s.frames_held() => {}
                    Err(e) if VideoEncoder::open(&s, 640, 360, 60, None).is_err() => eprintln!("{e}"),
                    other => wrong.push(format!("{} {} {} b={} la={} {:?}: {other:?} instead of {}", enc.label(), s.preset, s.tuning, s.b_frames, s.lookahead, s.rate_control, s.frames_held())),
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_bad_custom_option_is_reported_by_name() {

        let mut s = EncoderSettings::defaults(VideoEncoderKind::X264);
        s.rate_control = RateControl::Crf;
        assert!(VideoEncoder::open(&s, 320, 240, 30, None).is_ok());
        let mut s = EncoderSettings::defaults(VideoEncoderKind::SvtAv1);
        s.custom = "broken".into();
        assert!(VideoEncoder::open(&s, 320, 240, 30, None).err().unwrap().contains("broken"));
    }
}
