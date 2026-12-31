//! What this PC can do: monitors, graphics cards, working encoders and their optional features, and
//! audio devices. The Settings window only offers what is listed here, and a new installation starts
//! with settings that suit the machine.

use crate::capture::{self, MonitorEntry};
use crate::config::{resolve_monitor, Config, Resolution, FPS_CHOICES};
use crate::encopts::{EncoderSettings, Family, RateControl, RecordFormat, VideoCodec, VideoEncoderKind as Enc};
use crate::ffmpeg;

/// Features of an encoder that depend on the GPU generation and driver. Found out by asking the
/// driver to start the encoder with them.
#[derive(Clone, Debug, PartialEq)]
pub struct EncoderCaps {
    pub kind: Enc,
    pub max_b_frames: u32,
    pub lookahead: bool,
    pub adaptive_quantization: bool,
    pub ultra_high_quality: bool,
    pub main10: bool,
    pub rate_controls: Vec<RateControl>,
}

impl EncoderCaps {
    /// Everything the encoder can have in principle.
    pub fn full(kind: Enc) -> EncoderCaps {
        EncoderCaps {
            kind,
            max_b_frames: kind.max_b_frames().unwrap_or(0),
            lookahead: true,
            adaptive_quantization: true,
            ultra_high_quality: true,
            main10: true,
            rate_controls: kind.rate_controls().to_vec(),
        }
    }

    /// None when the encoder doesn't work on this PC at all.
    fn probe(kind: Enc) -> Option<EncoderCaps> {
        if !kind.is_hardware() {
            return Some(EncoderCaps::full(kind)); // runs on the CPU, so always and with everything
        }
        if !ffmpeg::encoder_works(kind) {
            return None;
        }
        let plain = EncoderSettings::defaults(kind).safe_variant();
        let works = |change: &dyn Fn(&mut EncoderSettings)| {
            let mut s = plain.clone();
            change(&mut s);
            ffmpeg::settings_work(&s)
        };
        let nvenc = kind.family() == Family::Nvenc;
        let top = kind.max_b_frames().unwrap_or(0);
        Some(EncoderCaps {
            kind,
            max_b_frames: (1..=top).rev().find(|&n| works(&|s| s.b_frames = n)).unwrap_or(0),
            lookahead: nvenc && works(&|s| s.lookahead = true),
            adaptive_quantization: works(&|s| {
                s.rate_control = RateControl::Vbr;
                s.adaptive_quantization = true;
                s.spatial_aq_only = true;
            }),
            ultra_high_quality: kind.tunings().iter().any(|t| t.0 == "uhq") && works(&|s| s.tuning = "uhq".into()),
            main10: kind.profiles().iter().any(|p| p.0 == "main10") && works(&|s| s.profile = "main10".into()),
            rate_controls: kind.rate_controls().iter().copied().filter(|&rc| works(&|s| s.rate_control = rc)).collect(),
        })
    }

    pub fn has_tuning(&self, value: &str) -> bool {
        value != "uhq" || self.ultra_high_quality
    }

    pub fn has_profile(&self, value: &str) -> bool {
        value != "main10" || self.main10
    }

    /// Drop anything from the settings that this GPU can't do.
    pub fn fit(&self, s: &mut EncoderSettings) {
        s.b_frames = s.b_frames.min(self.max_b_frames);
        s.lookahead &= self.lookahead;
        s.adaptive_quantization &= self.adaptive_quantization;
        let d = EncoderSettings::defaults(self.kind);
        if !self.has_tuning(&s.tuning) {
            s.tuning = d.tuning;
        }
        if !self.has_profile(&s.profile) {
            s.profile = d.profile;
        }
        if !self.rate_controls.contains(&s.rate_control) {
            s.rate_control = if self.rate_controls.contains(&RateControl::Cqp) { RateControl::Cqp } else { self.rate_controls.first().copied().unwrap_or(d.rate_control) };
        }
    }
}

/// All encoders that work here. Takes a moment (every hardware encoder is really started), so call
/// it off the UI thread.
pub fn probe_encoders() -> Vec<EncoderCaps> {
    if ffmpeg::load().is_err() {
        return Vec::new();
    }
    Enc::ALL.into_iter().filter_map(EncoderCaps::probe).collect()
}

/// PCI vendor id -> the encoder family of that vendor.
pub fn vendor_family(vendor: u32) -> Option<Family> {
    match vendor {
        0x10DE => Some(Family::Nvenc),
        0x1002 | 0x1022 => Some(Family::Amf),
        0x8086 => Some(Family::Qsv),
        _ => None,
    }
}

/// The best H.264 encoder: preferably on the GPU the recorded monitor is connected to, because then
/// frames never leave it; otherwise any hardware encoder; x264 as the last resort.
/// Graphics cards can't encode H.264 beyond 4096 pixels (very wide monitors), so HEVC comes first there.
pub fn best_encoder(gpu_vendor: u32, size: (u32, u32), works: impl Fn(Enc) -> bool) -> Enc {
    let mut order = vec![Enc::NvencH264, Enc::AmfH264, Enc::QsvH264];
    if size.0.max(size.1) > 4096 {
        order.splice(0..0, [Enc::NvencHevc, Enc::AmfHevc, Enc::QsvHevc]);
        order.sort_by_key(|e| (e.codec() != VideoCodec::Hevc, Some(e.family()) != vendor_family(gpu_vendor)));
    } else {
        order.sort_by_key(|e| Some(e.family()) != vendor_family(gpu_vendor));
    }
    order.into_iter().find(|e| works(*e)).unwrap_or(Enc::X264)
}

/// The monitor a config records from.
pub fn chosen_monitor<'a>(monitors: &'a [MonitorEntry], cfg: &Config) -> Option<&'a MonitorEntry> {
    let primary = monitors.iter().position(|m| m.primary).unwrap_or(0);
    monitors.get(resolve_monitor(cfg.monitor, monitors.len(), primary))
}

/// First start, or first start after an update from a version without encoder settings.
pub fn default_encoder_settings(cfg: &Config) -> EncoderSettings {
    let monitors = capture::monitor_entries();
    let monitor = chosen_monitor(&monitors, cfg);
    let size = clip_size(monitor, cfg);
    let best = best_encoder(monitor.map_or(0, |m| m.gpu_vendor), size, ffmpeg::encoder_works);
    let s = EncoderSettings::defaults_for(best, size, cfg.fps);
    // Older Intel graphics don't have the recommended ICQ, but all have constant QP.
    if best.family() == Family::Qsv && !ffmpeg::settings_work(&s) {
        return EncoderSettings { rate_control: RateControl::Cqp, ..s };
    }
    s
}

/// Size of the clips recorded from this monitor.
pub fn clip_size(monitor: Option<&MonitorEntry>, cfg: &Config) -> (u32, u32) {
    let (w, h) = monitor.map_or((1920, 1080), |m| (m.width, m.height));
    cfg.output_size(w, h)
}

/// Frame rates worth offering: more than the monitor shows would only repeat frames.
pub fn fps_choices(monitor: Option<&MonitorEntry>) -> Vec<u32> {
    let hz = monitor.map_or(60, |m| m.refresh_hz);
    FPS_CHOICES.into_iter().filter(|&f| f <= 60 || f <= hz + 1).collect()
}

/// Resolutions below the monitor's own, plus "native". (Clips are never upscaled.)
pub fn resolution_choices(monitor: Option<&MonitorEntry>) -> Vec<Resolution> {
    let height = monitor.map_or(u32::MAX, |m| m.height);
    Resolution::ALL.into_iter().filter(|r| r.target_height().is_none_or(|h| h < height)).collect()
}

/// Memory of this PC in MB, 0 if unknown.
pub fn ram_mb() -> u32 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    static RAM: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *RAM.get_or_init(|| {
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        match unsafe { GlobalMemoryStatusEx(&mut m) } {
            Ok(()) => (m.ullTotalPhys / 1_048_576) as u32,
            Err(_) => 0,
        }
    })
}

/// Is there a microphone (or any other recording device)?
pub fn has_microphone() -> bool {
    use windows::Win32::Media::Audio::{eCapture, eConsole, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); // harmless if already done
        let Ok(e) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return false };
        e.GetDefaultAudioEndpoint(eCapture, eConsole).is_ok()
    }
}

/// Change whatever in the config this PC can't do. Returns a note for the user if the video encoder
/// itself had to be replaced. `encoders` may be empty (= not known yet), then they're left alone.
pub fn fit_config(cfg: &mut Config, monitors: &[MonitorEntry], encoders: &[EncoderCaps]) -> Option<String> {
    let monitor = chosen_monitor(monitors, cfg);
    if monitor.is_some() {
        if !fps_choices(monitor).contains(&cfg.fps) {
            cfg.fps = 60;
        }
        if !resolution_choices(monitor).contains(&cfg.resolution) {
            cfg.resolution = Resolution::Native; // the same thing: it is never upscaled
        }
    }
    let mut note = None;
    if !encoders.is_empty() {
        let mut s = cfg.encoder_settings();
        let find = |k: Enc| encoders.iter().find(|c| c.kind == k);
        if find(s.encoder).is_none() {
            let new = best_encoder(monitor.map_or(0, |m| m.gpu_vendor), clip_size(monitor, cfg), |k| find(k).is_some());
            note = Some(format!("{} isn't available on this PC, so {} was selected.", s.encoder.label(), new.label()));
            s.switch_encoder(new);
        }
        if let Some(caps) = find(s.encoder) {
            caps.fit(&mut s);
        }
        cfg.set_encoder_settings(s);
    }
    note
}

/// The encoders to offer for a file format.
pub fn encoder_choices(encoders: &[EncoderCaps], format: RecordFormat) -> Vec<Enc> {
    encoders.iter().map(|c| c.kind).filter(|k| format.supports_video(k.codec())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: (u32, u32) = (1920, 1080);

    fn monitor(height: u32, hz: u32, vendor: u32) -> MonitorEntry {
        MonitorEntry { number: 1, name: "M".into(), width: height * 16 / 9, height, primary: true, refresh_hz: hz, hdr_capable: false, gpu_vendor: vendor }
    }

    #[test]
    fn each_vendor_gets_its_own_encoder() {
        let all = |_: Enc| true;
        assert_eq!(best_encoder(0x10DE, HD, all), Enc::NvencH264);
        assert_eq!(best_encoder(0x1002, HD, all), Enc::AmfH264);
        assert_eq!(best_encoder(0x8086, HD, all), Enc::QsvH264);
        // a laptop: screen on the Intel GPU whose encoder is disabled, NVIDIA present
        assert_eq!(best_encoder(0x8086, HD, |e| e == Enc::NvencH264), Enc::NvencH264);
        assert_eq!(best_encoder(0x1414, HD, |_| false), Enc::X264); // no GPU at all (virtual machine)
    }

    #[test]
    fn very_wide_monitors_get_an_encoder_that_can_handle_them() {
        let wide = (5120, 1440);
        assert_eq!(best_encoder(0x10DE, wide, |_| true), Enc::NvencHevc);
        assert_eq!(best_encoder(0x1002, wide, |_| true), Enc::AmfHevc);
        assert_eq!(best_encoder(0x1002, wide, |e| e == Enc::AmfH264), Enc::AmfH264);
        assert_eq!(best_encoder(0x10DE, (3840, 2160), |_| true), Enc::NvencH264);
        // on the real hardware, if there is any
        if ffmpeg::encoder_works(Enc::NvencHevc) {
            let opens = |e| ffmpeg::VideoEncoder::open(&EncoderSettings::defaults(e).safe_variant(), 5120, 1440, 60, None).is_ok();
            assert!(opens(Enc::NvencHevc));
            eprintln!("NVENC H.264 at 5120x1440 works: {}", opens(Enc::NvencH264));
        }
    }

    #[test]
    fn recommended_bitrates_follow_the_picture_size() {
        let max = |size| EncoderSettings::defaults_for(Enc::NvencH264, size, 60).max_bitrate_kbps;
        assert_eq!((max((1920, 1080)), max((2560, 1440)), max((3840, 2160))), (40_000, 70_000, 150_000));
    }

    #[test]
    fn choices_follow_the_monitor() {
        let m = monitor(1440, 60, 0x10DE);
        assert_eq!(fps_choices(Some(&m)), [30, 60]);
        assert_eq!(fps_choices(Some(&monitor(1440, 119, 0))), [30, 60, 120]); // 119.88 Hz
        let r = resolution_choices(Some(&m));
        assert!(r.contains(&Resolution::Native) && r.contains(&Resolution::P1080));
        assert!(!r.contains(&Resolution::P1440) && !r.contains(&Resolution::P2160));
    }

    #[test]
    fn a_config_from_another_pc_is_made_to_fit() {
        // written on an RTX 4090 with a 4K 144 Hz monitor ...
        let mut cfg = Config { fps: 120, resolution: Resolution::P1440, ..Config::default() };
        let mut s = EncoderSettings::defaults(Enc::NvencAv1);
        s.tuning = "uhq".into();
        cfg.set_encoder_settings(s);
        // ... opened on an AMD PC with a 1080p60 monitor
        let encoders = [EncoderCaps { max_b_frames: 0, ..EncoderCaps::full(Enc::AmfH264) }, EncoderCaps::full(Enc::X264)];
        let note = fit_config(&mut cfg, &[monitor(1080, 60, 0x1002)], &encoders).unwrap();
        assert!(note.contains("NVENC AV1") && note.contains("AMD"), "{note}");
        let s = cfg.encoder_settings();
        assert_eq!((cfg.fps, cfg.resolution, s.encoder, s.b_frames), (60, Resolution::Native, Enc::AmfH264, 0));
        let before = cfg.clone();
        assert!(fit_config(&mut cfg, &[monitor(1080, 60, 0x1002)], &encoders).is_none());
        assert_eq!(cfg, before, "fitting twice changes nothing");
    }

    #[test]
    fn features_the_gpu_lacks_are_dropped() {
        // e.g. a GTX 1060: HEVC without B-frames or Ultra High Quality
        let caps = EncoderCaps { max_b_frames: 0, ultra_high_quality: false, main10: false, ..EncoderCaps::full(Enc::NvencHevc) };
        let mut s = EncoderSettings { tuning: "uhq".into(), profile: "main10".into(), ..EncoderSettings::defaults(Enc::NvencHevc) };
        caps.fit(&mut s);
        assert_eq!((s.b_frames, s.tuning.as_str(), s.profile.as_str()), (0, "hq", "main"));
        assert!(!caps.has_tuning("uhq") && caps.has_tuning("hq") && !caps.has_profile("main10"));
    }

    #[test]
    fn formats_limit_the_encoders() {
        let encoders = [EncoderCaps::full(Enc::NvencHevc), EncoderCaps::full(Enc::SvtAv1)];
        assert_eq!(encoder_choices(&encoders, RecordFormat::HybridMov), [Enc::NvencHevc]);
        assert_eq!(encoder_choices(&encoders, RecordFormat::Mkv).len(), 2);
    }

    /// Runs against the real hardware: whatever is reported must be usable.
    #[test]
    fn probing_this_pc() {
        let t = std::time::Instant::now();
        let found = probe_encoders();
        eprintln!("probed in {:?}: {found:#?}", t.elapsed());
        for k in [Enc::X264, Enc::SvtAv1, Enc::AomAv1] {
            assert!(found.iter().any(|c| c.kind == k), "{k:?} runs on every PC");
        }
        for caps in &found {
            assert!(!caps.rate_controls.is_empty(), "{caps:?}");
            let mut s = EncoderSettings::defaults(caps.kind);
            caps.fit(&mut s);
            assert!(ffmpeg::settings_work(&s) || ffmpeg::settings_work(&EncoderSettings { spatial_aq_only: true, ..s }));
        }
    }
}
