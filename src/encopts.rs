//! What can be recorded and how: file formats, encoders, and which encoder settings exist for each
//! encoder / rate control combination. Pure data and logic (no FFmpeg calls), shared by the
//! recorder and the Settings window so the two can never disagree.

use serde::{Deserialize, Serialize};

pub type Opts = Vec<(&'static str, String)>;

/// One entry of a drop-down whose value goes to the encoder as is: (value, label).
pub type Choice = (&'static str, &'static str);

// ---- file formats -------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum RecordFormat {
    Flv,
    Mkv,
    Mp4,
    Mov,
    HybridMp4,
    HybridMov,
    FragmentedMp4,
    FragmentedMov,
    MpegTs,
    Hls,
}

impl RecordFormat {
    pub const ALL: [RecordFormat; 10] = [
        RecordFormat::Flv,
        RecordFormat::Mkv,
        RecordFormat::Mp4,
        RecordFormat::Mov,
        RecordFormat::HybridMp4,
        RecordFormat::HybridMov,
        RecordFormat::FragmentedMp4,
        RecordFormat::FragmentedMov,
        RecordFormat::MpegTs,
        RecordFormat::Hls,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RecordFormat::Flv => "Flash Video (.flv)",
            RecordFormat::Mkv => "Matroska Video (.mkv)",
            RecordFormat::Mp4 => "MPEG-4 (.mp4)",
            RecordFormat::Mov => "QuickTime (.mov)",
            RecordFormat::HybridMp4 => "Hybrid MP4 (.mp4)",
            RecordFormat::HybridMov => "Hybrid MOV (.mov)",
            RecordFormat::FragmentedMp4 => "Fragmented MP4 (.mp4)",
            RecordFormat::FragmentedMov => "Fragmented MOV (.mov)",
            RecordFormat::MpegTs => "MPEG-TS (.ts)",
            RecordFormat::Hls => "HLS (.m3u8 + .ts)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            RecordFormat::Flv => "flv",
            RecordFormat::Mkv => "mkv",
            RecordFormat::Mp4 | RecordFormat::HybridMp4 | RecordFormat::FragmentedMp4 => "mp4",
            RecordFormat::Mov | RecordFormat::HybridMov | RecordFormat::FragmentedMov => "mov",
            RecordFormat::MpegTs => "ts",
            RecordFormat::Hls => "m3u8",
        }
    }

    /// FFmpeg's name for the muxer.
    pub fn muxer(self) -> &'static str {
        match self {
            RecordFormat::Flv => "flv",
            RecordFormat::Mkv => "matroska",
            RecordFormat::MpegTs => "mpegts",
            RecordFormat::Hls => "hls",
            _ => self.extension(),
        }
    }

    pub fn muxer_options(self) -> Opts {
        match self {
            // Written in fragments, so a crash while saving still leaves a playable file, and turned
            // into a completely ordinary MP4/MOV when finished.
            RecordFormat::HybridMp4 | RecordFormat::HybridMov => vec![("movflags", "+hybrid_fragmented+frag_keyframe+delay_moov".into())],
            RecordFormat::FragmentedMp4 | RecordFormat::FragmentedMov => {
                vec![("movflags", "+frag_keyframe+empty_moov+delay_moov".into())]
            }
            RecordFormat::Hls => vec![
                ("hls_time", "2".into()),
                ("hls_list_size", "0".into()),
                ("hls_playlist_type", "vod".into()),
                ("hls_flags", "independent_segments".into()),
            ],
            _ => Vec::new(),
        }
    }

    // The two tables below were verified by writing every combination with FFmpeg 9.1 and decoding
    // the result. (MPEG-TS accepts ALAC/FLAC/PCM without an error, but nothing can play the file.)

    pub fn supports_video(self, codec: VideoCodec) -> bool {
        match self {
            RecordFormat::Mov | RecordFormat::HybridMov | RecordFormat::FragmentedMov | RecordFormat::MpegTs | RecordFormat::Hls => {
                codec != VideoCodec::Av1
            }
            _ => true,
        }
    }

    /// Can the microphone get an audio track of its own? FFmpeg can write a second track into FLV too,
    /// but hardly any program finds it there.
    pub fn supports_two_audio_tracks(self) -> bool {
        self != RecordFormat::Flv
    }

    pub fn supports_audio(self, enc: AudioEncoder) -> bool {
        use AudioEncoder::*;
        match self {
            RecordFormat::Flv => matches!(enc, Aac | Opus | Flac),
            RecordFormat::Mov | RecordFormat::HybridMov | RecordFormat::FragmentedMov => !matches!(enc, Opus | Flac),
            RecordFormat::MpegTs | RecordFormat::Hls => matches!(enc, Aac | Opus),
            _ => true,
        }
    }
}

// ---- audio encoders -----------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum AudioEncoder {
    Aac,
    Alac,
    Flac,
    Opus,
    PcmS16,
    PcmS24,
    PcmF32,
}

impl AudioEncoder {
    pub const ALL: [AudioEncoder; 7] = [
        AudioEncoder::Aac,
        AudioEncoder::Alac,
        AudioEncoder::Flac,
        AudioEncoder::Opus,
        AudioEncoder::PcmS16,
        AudioEncoder::PcmS24,
        AudioEncoder::PcmF32,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AudioEncoder::Aac => "FFmpeg AAC",
            AudioEncoder::Alac => "FFmpeg ALAC (24-bit)",
            AudioEncoder::Flac => "FFmpeg FLAC (16-bit)",
            AudioEncoder::Opus => "FFmpeg Opus",
            AudioEncoder::PcmS16 => "FFmpeg PCM (16-bit)",
            AudioEncoder::PcmS24 => "FFmpeg PCM (24-bit)",
            AudioEncoder::PcmF32 => "FFmpeg PCM (32-bit float)",
        }
    }

    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            AudioEncoder::Aac => "aac",
            AudioEncoder::Alac => "alac",
            AudioEncoder::Flac => "flac",
            AudioEncoder::Opus => "libopus",
            AudioEncoder::PcmS16 => "pcm_s16le",
            AudioEncoder::PcmS24 => "pcm_s24le",
            AudioEncoder::PcmF32 => "pcm_f32le",
        }
    }

    /// Only the lossy encoders have a bitrate to choose.
    pub fn has_bitrate(self) -> bool {
        matches!(self, AudioEncoder::Aac | AudioEncoder::Opus)
    }

    /// Bits per second for 48 kHz stereo; an upper bound for the lossless compressors.
    pub fn bits_per_second(self, chosen_kbps: u32) -> u64 {
        match self {
            AudioEncoder::Aac | AudioEncoder::Opus => chosen_kbps as u64 * 1000,
            AudioEncoder::Flac | AudioEncoder::PcmS16 => 48_000 * 2 * 16,
            AudioEncoder::Alac | AudioEncoder::PcmS24 => 48_000 * 2 * 24,
            AudioEncoder::PcmF32 => 48_000 * 2 * 32,
        }
    }
}

pub const AUDIO_BITRATES: [u32; 9] = [64, 96, 128, 160, 192, 224, 256, 288, 320];

// ---- video encoders -----------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

impl VideoCodec {
    /// File size for the same quality, compared to H.264.
    fn relative_size(self) -> f64 {
        match self {
            VideoCodec::H264 => 1.0,
            VideoCodec::Hevc => 0.7,
            VideoCodec::Av1 => 0.6,
        }
    }
}

/// Pixels per second; frames beyond 60 fps differ little from each other and count half.
fn pixel_rate(w: u32, h: u32, fps: u32) -> f64 {
    let fps = fps.min(60) as f64 + fps.saturating_sub(60) as f64 / 2.0;
    w as f64 * h as f64 * fps
}

/// What a picture needs to look good in games, in kbps.
pub fn good_kbps(codec: VideoCodec, w: u32, h: u32, fps: u32) -> f64 {
    pixel_rate(w, h, fps) * 0.2 * codec.relative_size() / 1000.0
}

/// The same as a sensible setting.
pub fn suggested_bitrate_kbps(codec: VideoCodec, w: u32, h: u32, fps: u32) -> u32 {
    let kbps = good_kbps(codec, w, h, fps);
    ((kbps / 1000.0).round() as u32 * 1000).clamp(3000, MAX_BITRATE)
}

/// And as a ceiling, with room for busy scenes.
pub fn suggested_max_bitrate_kbps(codec: VideoCodec, w: u32, h: u32, fps: u32) -> u32 {
    (suggested_bitrate_kbps(codec, w, h, fps) * 3 / 2).div_ceil(5000) * 5000
}

/// Encoders that share the same set of settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    Nvenc,
    Amf,
    Qsv,
    X264,
    Svt,
    Aom,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum VideoEncoderKind {
    AomAv1,
    NvencH264,
    NvencHevc,
    NvencAv1,
    AmfH264,
    AmfHevc,
    AmfAv1,
    QsvH264,
    QsvHevc,
    QsvAv1,
    SvtAv1,
    X264,
}

use VideoEncoderKind as Enc;

impl VideoEncoderKind {
    pub const ALL: [Enc; 12] = [
        Enc::AomAv1,
        Enc::NvencH264,
        Enc::NvencHevc,
        Enc::NvencAv1,
        Enc::AmfH264,
        Enc::AmfHevc,
        Enc::AmfAv1,
        Enc::QsvH264,
        Enc::QsvHevc,
        Enc::QsvAv1,
        Enc::SvtAv1,
        Enc::X264,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Enc::AomAv1 => "AOM AV1",
            Enc::NvencH264 => "NVIDIA NVENC H.264",
            Enc::NvencHevc => "NVIDIA NVENC HEVC",
            Enc::NvencAv1 => "NVIDIA NVENC AV1",
            Enc::AmfH264 => "AMD HW H.264 (AMF)",
            Enc::AmfHevc => "AMD HW HEVC (AMF)",
            Enc::AmfAv1 => "AMD HW AV1 (AMF)",
            Enc::QsvH264 => "Intel QuickSync H.264",
            Enc::QsvHevc => "Intel QuickSync HEVC",
            Enc::QsvAv1 => "Intel QuickSync AV1",
            Enc::SvtAv1 => "SVT-AV1",
            Enc::X264 => "x264",
        }
    }

    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            Enc::AomAv1 => "libaom-av1",
            Enc::NvencH264 => "h264_nvenc",
            Enc::NvencHevc => "hevc_nvenc",
            Enc::NvencAv1 => "av1_nvenc",
            Enc::AmfH264 => "h264_amf",
            Enc::AmfHevc => "hevc_amf",
            Enc::AmfAv1 => "av1_amf",
            Enc::QsvH264 => "h264_qsv",
            Enc::QsvHevc => "hevc_qsv",
            Enc::QsvAv1 => "av1_qsv",
            Enc::SvtAv1 => "libsvtav1",
            Enc::X264 => "libx264",
        }
    }

    pub fn family(self) -> Family {
        match self {
            Enc::NvencH264 | Enc::NvencHevc | Enc::NvencAv1 => Family::Nvenc,
            Enc::AmfH264 | Enc::AmfHevc | Enc::AmfAv1 => Family::Amf,
            Enc::QsvH264 | Enc::QsvHevc | Enc::QsvAv1 => Family::Qsv,
            Enc::X264 => Family::X264,
            Enc::SvtAv1 => Family::Svt,
            Enc::AomAv1 => Family::Aom,
        }
    }

    pub fn codec(self) -> VideoCodec {
        match self {
            Enc::NvencH264 | Enc::AmfH264 | Enc::QsvH264 | Enc::X264 => VideoCodec::H264,
            Enc::NvencHevc | Enc::AmfHevc | Enc::QsvHevc => VideoCodec::Hevc,
            _ => VideoCodec::Av1,
        }
    }

    /// Runs on the GPU's dedicated encoder instead of the CPU.
    pub fn is_hardware(self) -> bool {
        matches!(self.family(), Family::Nvenc | Family::Amf | Family::Qsv)
    }

    /// Can read the captured D3D11 texture directly. (Quick Sync goes through system memory.)
    pub fn takes_d3d11(self) -> bool {
        matches!(self.family(), Family::Nvenc | Family::Amf)
    }

    /// The H.264 encoder of the same vendor, for formats that can't hold this codec.
    pub fn h264_sibling(self) -> Enc {
        match self.family() {
            Family::Nvenc => Enc::NvencH264,
            Family::Amf => Enc::AmfH264,
            Family::Qsv => Enc::QsvH264,
            _ => Enc::X264,
        }
    }

    pub fn rate_controls(self) -> &'static [RateControl] {
        use RateControl::*;
        match self {
            Enc::NvencH264 | Enc::NvencHevc => &[Cbr, Cqp, Vbr, Cqvbr, Lossless],
            Enc::NvencAv1 => &[Cbr, Cqp, Vbr, Cqvbr],
            _ => match self.family() {
                Family::Amf | Family::Qsv => &[Cbr, Cqp, Vbr, Cqvbr],
                Family::X264 | Family::Svt => &[Cbr, Cqp, Vbr, Crf],
                _ => &[Cbr, Vbr, Crf],
            },
        }
    }

    pub fn presets(self) -> &'static [Choice] {
        match self.family() {
            Family::Nvenc => &[
                ("p1", "P1: Fastest (Lowest Quality)"),
                ("p2", "P2: Faster (Lower Quality)"),
                ("p3", "P3: Fast (Low Quality)"),
                ("p4", "P4: Medium (Medium Quality)"),
                ("p5", "P5: Slow (Good Quality)"),
                ("p6", "P6: Slower (Better Quality)"),
                ("p7", "P7: Slowest (Best Quality)"),
            ],
            Family::Amf => &[("speed", "Speed"), ("balanced", "Balanced"), ("quality", "Quality")],
            Family::Qsv => &[
                ("veryfast", "TU7: Fastest (Lowest Quality)"),
                ("faster", "TU6: Faster (Lower Quality)"),
                ("fast", "TU5: Fast (Low Quality)"),
                ("medium", "TU4: Balanced (Medium Quality)"),
                ("slow", "TU3: Slow (Good Quality)"),
                ("slower", "TU2: Slower (Better Quality)"),
                ("veryslow", "TU1: Slowest (Best Quality)"),
            ],
            Family::X264 => &[
                ("ultrafast", "ultrafast (least CPU)"),
                ("superfast", "superfast"),
                ("veryfast", "veryfast"),
                ("faster", "faster"),
                ("fast", "fast"),
                ("medium", "medium"),
                ("slow", "slow"),
                ("slower", "slower"),
                ("veryslow", "veryslow (most CPU)"),
            ],
            Family::Svt => &[
                ("12", "12 (least CPU)"),
                ("11", "11"),
                ("10", "10"),
                ("9", "9"),
                ("8", "8"),
                ("7", "7"),
                ("6", "6 (most CPU)"),
            ],
            Family::Aom => &[("8", "8 (least CPU)"), ("7", "7"), ("6", "6"), ("5", "5 (most CPU)")],
        }
    }

    pub fn tunings(self) -> &'static [Choice] {
        match self {
            Enc::NvencH264 => &[("ull", "Ultra Low Latency"), ("ll", "Low Latency"), ("hq", "High Quality")],
            Enc::NvencHevc | Enc::NvencAv1 => {
                &[("ull", "Ultra Low Latency"), ("ll", "Low Latency"), ("hq", "High Quality"), ("uhq", "Ultra High Quality")]
            }
            Enc::X264 => &[
                ("none", "(None)"),
                ("film", "film"),
                ("animation", "animation"),
                ("grain", "grain"),
                ("stillimage", "stillimage"),
                ("psnr", "psnr"),
                ("ssim", "ssim"),
                ("fastdecode", "fastdecode"),
                ("zerolatency", "zerolatency"),
            ],
            _ => &[],
        }
    }

    pub fn profiles(self) -> &'static [Choice] {
        match self {
            Enc::NvencH264 | Enc::QsvH264 => &[("high", "High"), ("main", "Main"), ("baseline", "Baseline")],
            Enc::AmfH264 => &[("high", "High"), ("main", "Main"), ("constrained_baseline", "Baseline")],
            Enc::X264 => &[("none", "(None)"), ("baseline", "Baseline"), ("main", "Main"), ("high", "High")],
            Enc::NvencHevc => &[("main", "Main"), ("main10", "Main 10")],
            _ => &[],
        }
    }

    /// Highest number of consecutive B-frames, None when the encoder has no such setting.
    pub fn max_b_frames(self) -> Option<u32> {
        match self {
            Enc::NvencH264 => Some(4),
            Enc::NvencHevc | Enc::NvencAv1 => Some(5),
            Enc::AmfH264 => Some(3),
            Enc::QsvH264 | Enc::QsvHevc | Enc::QsvAv1 => Some(3),
            Enc::X264 => Some(16),
            _ => None,
        }
    }

    /// Top of the CQP scale shown to the user. AV1 hardware encoders use 0-255 internally; like OBS
    /// we show a 1-63 scale and multiply by four.
    pub fn max_qp(self) -> u32 {
        if self.codec() == VideoCodec::Av1 {
            63
        } else {
            51
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum RateControl {
    Cbr,
    Cqp,
    Vbr,
    Cqvbr,
    Crf,
    Lossless,
}

impl RateControl {
    pub fn label(self) -> &'static str {
        match self {
            RateControl::Cbr => "Constant Bitrate",
            RateControl::Cqp => "Constant QP",
            RateControl::Vbr => "Variable Bitrate",
            RateControl::Cqvbr => "Variable Bitrate with Target Quality",
            RateControl::Crf => "Constant Rate Factor",
            RateControl::Lossless => "Lossless",
        }
    }

    /// The size of the recording is (roughly) known in advance.
    pub fn has_target_bitrate(self) -> bool {
        matches!(self, RateControl::Cbr | RateControl::Vbr)
    }
}

pub const MULTIPASS: &[Choice] = &[
    ("disabled", "Single Pass"),
    ("qres", "Two Passes (Quarter Resolution)"),
    ("fullres", "Two Passes (Full Resolution)"),
];

pub const MIN_BITRATE: u32 = 500;
pub const MAX_BITRATE: u32 = 500_000;
pub const MAX_KEYINT: u32 = 20;
/// "0 = auto" means this many frames between keyframes, like OBS and most encoders do.
const AUTO_GOP: u32 = 250;

/// All encoder settings. Stored flat in config.toml; only the ones listed by `fields()` for the
/// current encoder and rate control have any effect.
#[derive(Clone, PartialEq, Debug)]
pub struct EncoderSettings {
    pub encoder: Enc,
    pub rate_control: RateControl,
    pub bitrate_kbps: u32,
    pub max_bitrate_kbps: u32,
    pub cqp: u32,
    pub target_quality: u32,
    pub keyint_sec: u32,
    pub preset: String,
    pub tuning: String,
    pub multipass: String,
    pub profile: String,
    pub lookahead: bool,
    pub adaptive_quantization: bool,
    pub b_frames: u32,
    pub custom: String,
    /// Not a user setting: the GPU has adaptive quantization, but not its temporal half.
    pub spatial_aq_only: bool,
}

/// Which settings apply right now (= which rows the Settings window shows).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Fields {
    pub bitrate: bool,
    pub max_bitrate: bool,
    pub cqp: bool,
    pub target_quality: bool,
    pub tuning: bool,
    pub multipass: bool,
    pub profile: bool,
    pub lookahead: bool,
    pub adaptive_quantization: bool,
    pub b_frames: bool,
}

pub fn fields(enc: Enc, rc: RateControl) -> Fields {
    let nvenc = enc.family() == Family::Nvenc;
    let lossless = rc == RateControl::Lossless;
    Fields {
        bitrate: rc.has_target_bitrate(),
        // SVT-AV1's VBR and Quick Sync's quality mode (ICQ) have no upper limit to set.
        max_bitrate: (rc == RateControl::Vbr && enc.family() != Family::Svt) || (rc == RateControl::Cqvbr && enc.family() != Family::Qsv),
        cqp: rc == RateControl::Cqp,
        target_quality: matches!(rc, RateControl::Cqvbr | RateControl::Crf),
        tuning: !enc.tunings().is_empty() && !lossless,
        multipass: nvenc && !lossless,
        profile: !enc.profiles().is_empty() && !lossless,
        lookahead: nvenc && !lossless,
        adaptive_quantization: (nvenc && !lossless) || (enc.family() == Family::Amf && rc != RateControl::Cqp),
        b_frames: enc.max_b_frames().is_some(),
    }
}

fn has(list: &[Choice], v: &str) -> bool {
    list.iter().any(|(k, _)| *k == v)
}

impl EncoderSettings {
    /// LuxReplay's recommended default settings: every encoder has its own (as of 2026-12-31).
    ///
    /// H.264 and x264: OBS's guide, https://obsproject.com/kb/advanced-recording-settings-guide, with 20 out of its range
    /// of 16 to 23.
    /// HEVC and AV1 on graphics cards: the guide says nothing about them, so what OBS itself does with them in its source
    /// (frontend/utility/SimpleOutput.cpp for the rate control, and each encoder's own defaults for the rest).
    /// SVT-AV1 and AOM: speed 8, as in OBS. OBS only streams with them, so the quality is the usual advice for files,
    /// https://trac.ffmpeg.org/wiki/Encode/AV1.
    pub fn defaults(encoder: Enc) -> EncoderSettings {
        // Rate control, quality, preset, tuning, profile, adaptive quantization, B-frames
        let (rate_control, quality, preset, tuning, profile, adaptive_quantization, b_frames) = match encoder {
            Enc::NvencH264 => (RateControl::Cqp, 20, "p5", "hq", "high", true, 2),
            Enc::NvencHevc => (RateControl::Cqp, 20, "p5", "hq", "main", true, 2),
            Enc::NvencAv1 => (RateControl::Cqp, 20, "p5", "hq", "", true, 2),
            Enc::AmfH264 => (RateControl::Cqp, 20, "quality", "", "high", true, 0),
            Enc::AmfHevc | Enc::AmfAv1 => (RateControl::Cqp, 20, "quality", "", "", true, 0),
            // Quick Sync's quality mode, ICQ, which its AV1 encoder doesn't have.
            Enc::QsvH264 => (RateControl::Cqvbr, 20, "medium", "", "high", true, 3),
            Enc::QsvHevc => (RateControl::Cqvbr, 20, "medium", "", "", true, 3),
            Enc::QsvAv1 => (RateControl::Cqp, 20, "medium", "", "", true, 3),
            Enc::X264 => (RateControl::Crf, 20, "veryfast", "none", "high", true, 2),
            Enc::SvtAv1 | Enc::AomAv1 => (RateControl::Crf, 30, "8", "", "", true, 0),
        };
        EncoderSettings {
            encoder,
            rate_control,
            bitrate_kbps: 25_000,
            max_bitrate_kbps: 60_000,
            cqp: quality,
            target_quality: quality,
            keyint_sec: 2,
            preset: preset.into(),
            tuning: tuning.into(),
            multipass: "qres".into(),
            profile: profile.into(),
            lookahead: false,
            adaptive_quantization,
            b_frames,
            custom: String::new(),
            spatial_aq_only: false,
        }
    }

    /// `defaults` with bitrates that suit the size of the clips.
    pub fn defaults_for(encoder: Enc, (w, h): (u32, u32), fps: u32) -> EncoderSettings {
        EncoderSettings {
            bitrate_kbps: suggested_bitrate_kbps(encoder.codec(), w, h, fps),
            max_bitrate_kbps: suggested_max_bitrate_kbps(encoder.codec(), w, h, fps),
            ..EncoderSettings::defaults(encoder)
        }
    }

    /// Change the encoder and load the settings recommended for it, like OBS does. Values of the old
    /// encoder would often still be valid but no longer the best choice (HEVC's "Main" profile in
    /// H.264, say). Only the bitrates carry over; `defaults_for` has some that suit the clips.
    pub fn switch_encoder(&mut self, encoder: Enc) {
        if encoder == self.encoder {
            return;
        }
        *self = EncoderSettings {
            bitrate_kbps: self.bitrate_kbps,
            max_bitrate_kbps: self.max_bitrate_kbps,
            ..EncoderSettings::defaults(encoder)
        };
    }

    /// Replace anything the chosen encoder doesn't have with that encoder's default.
    pub fn sanitize(&mut self) {
        let e = self.encoder;
        let d = EncoderSettings::defaults(e);
        if !e.rate_controls().contains(&self.rate_control) {
            self.rate_control = d.rate_control;
        }
        self.bitrate_kbps = self.bitrate_kbps.clamp(MIN_BITRATE, MAX_BITRATE);
        self.max_bitrate_kbps = self.max_bitrate_kbps.clamp(MIN_BITRATE, MAX_BITRATE);
        self.cqp = self.cqp.clamp(1, e.max_qp());
        self.target_quality = self.target_quality.clamp(1, e.max_qp());
        self.keyint_sec = self.keyint_sec.min(MAX_KEYINT);
        if !has(e.presets(), &self.preset) {
            self.preset = d.preset;
        }
        if !has(e.tunings(), &self.tuning) {
            self.tuning = d.tuning;
        }
        if !has(e.profiles(), &self.profile) {
            self.profile = d.profile;
        }
        if !has(MULTIPASS, &self.multipass) {
            self.multipass = d.multipass;
        }
        self.b_frames = self.b_frames.min(e.max_b_frames().unwrap_or(0));
        self.custom = self.custom.trim().to_string();
    }

    /// The same encoder with every optional feature older GPUs may lack switched off.
    pub fn safe_variant(&self) -> EncoderSettings {
        let mut s = EncoderSettings::defaults(self.encoder);
        s.keyint_sec = self.keyint_sec;
        if s.encoder.is_hardware() {
            s.rate_control = RateControl::Cqp; // the one mode every generation has
        }
        s.b_frames = 0;
        s.adaptive_quantization = false;
        s.multipass = "disabled".into();
        s
    }

    /// B-frames as really used: some modes don't allow every number.
    pub fn effective_b_frames(&self) -> u32 {
        let n = self.b_frames.min(self.encoder.max_b_frames().unwrap_or(0));
        if !fields(self.encoder, self.rate_control).profile {
            return n;
        }
        if self.profile.contains("baseline") {
            return 0; // the Baseline profile has no B-frames
        }
        // NVIDIA's "Ultra High Quality" mode refuses fewer than 4.
        if self.encoder.family() == Family::Nvenc && self.tuning == "uhq" && n < 4 {
            return 4;
        }
        n
    }

    /// Bits per second to expect while a lot moves; decides how much memory a replay needs. With
    /// quality-based rate control this is an estimate on the high side.
    pub fn busy_bps(&self, w: u32, h: u32, fps: u32) -> u64 {
        let f = fields(self.encoder, self.rate_control);
        let kbps = |v: u32| v as u64 * 1000;
        match self.rate_control {
            RateControl::Cbr => return kbps(self.bitrate_kbps),
            // Can go over its target for a while, but not for minutes.
            RateControl::Vbr => {
                let above = kbps(self.bitrate_kbps) * 3 / 2;
                return if f.max_bitrate { above.min(kbps(self.max_bitrate_kbps.max(self.bitrate_kbps))) } else { above };
            }
            _ if f.max_bitrate => return kbps(self.max_bitrate_kbps),
            _ => {}
        }
        let bits_per_pixel = if self.rate_control == RateControl::Lossless {
            6.0
        } else {
            let q = if f.cqp { self.cqp } else { self.target_quality } as f64;
            let q = q * 51.0 / self.encoder.max_qp() as f64;
            // Six steps of quality double the size.
            (0.45 * ((22.0 - q) / 6.0).exp2() * self.encoder.codec().relative_size()).min(6.0)
        };
        (pixel_rate(w, h, fps) * bits_per_pixel) as u64
    }

    pub fn gop_frames(&self, fps: u32) -> u32 {
        if self.keyint_sec == 0 {
            AUTO_GOP
        } else {
            self.keyint_sec * fps
        }
    }

    /// How many captured frames the encoder may keep hold of at once.
    pub fn frames_held(&self) -> usize {
        if !self.encoder.takes_d3d11() {
            return 1; // copied right away
        }
        let b = self.effective_b_frames() as usize;
        // (Two more for the one frame that P6 and P7 of H.264 look ahead; see `options`.)
        let mut n = (b + 1) * 4 + 2;
        if self.lookahead || self.tuning == "uhq" {
            n = n.max(LOOKAHEAD_FRAMES + b + 6);
        }
        if self.tuning == "uhq" && !self.lookahead {
            n = n.max(36); // its own look-ahead
        }
        let own = self.parse_custom().unwrap_or_default().into_iter().rev().find(|(k, _)| k == "rc-lookahead").and_then(|(_, v)| v.parse::<usize>().ok());
        if let Some(frames) = own {
            n = n.max(frames.min(64) + b + 8);
        }
        if self.encoder.family() == Family::Amf {
            n = n.max(16);
        }
        n
    }

    /// The user's "Custom encoder options": `name=value` pairs separated by spaces.
    pub fn parse_custom(&self) -> Result<Vec<(String, String)>, String> {
        self.custom
            .split_whitespace()
            .map(|t| match t.split_once('=') {
                Some((k, v)) if !k.is_empty() && !v.is_empty() => Ok((k.trim_start_matches('-').to_string(), v.to_string())),
                _ => Err(format!("custom encoder option \"{t}\" is not of the form name=value")),
            })
            .collect()
    }

    /// Everything the encoder is told, as FFmpeg option names and values.
    pub fn options(&self, fps: u32) -> Result<Vec<(String, String)>, String> {
        let e = self.encoder;
        let f = fields(e, self.rate_control);
        let b = self.effective_b_frames();
        let mut o: Opts = vec![("g", self.gop_frames(fps).to_string())];
        let kbps = |v: u32| format!("{}", v as u64 * 1000);
        let onoff = |v: bool| if v { "1" } else { "0" }.to_string();
        let bitrate = self.bitrate_kbps;
        let peak = if self.rate_control == RateControl::Cbr { bitrate } else { self.max_bitrate_kbps.max(if f.bitrate { bitrate } else { 0 }) };
        // Parameters for the encoder library's own option string (x264-params and friends).
        let mut lib: Vec<(String, String)> = Vec::new();

        if f.bitrate {
            o.push(("b", kbps(bitrate)));
        }
        if f.max_bitrate || self.rate_control == RateControl::Cbr {
            o.push(("maxrate", kbps(peak)));
            o.push(("bufsize", kbps(peak)));
        }
        let av1_scale = if e.codec() == VideoCodec::Av1 { 4 } else { 1 };
        match e.family() {
            Family::Nvenc => {
                o.push(("preset", self.preset.clone()));
                o.push(("tune", if f.tuning { self.tuning.clone() } else { "lossless".into() }));
                match self.rate_control {
                    RateControl::Cbr => o.push(("rc", "cbr".into())),
                    RateControl::Vbr => o.push(("rc", "vbr".into())),
                    RateControl::Cqvbr => {
                        o.push(("rc", "vbr".into()));
                        o.push(("b", "0".into()));
                        o.push(("cq", self.target_quality.to_string()));
                    }
                    RateControl::Lossless => {
                        o.push(("rc", "constqp".into()));
                        o.push(("qp", "0".into()));
                    }
                    _ => {
                        o.push(("rc", "constqp".into()));
                        o.push(("qp", (self.cqp * av1_scale).to_string()));
                    }
                }
                if f.multipass {
                    o.push(("multipass", self.multipass.clone()));
                }
                if f.profile {
                    o.push(("profile", self.profile.clone()));
                    if self.profile == "main10" {
                        o.push(("highbitdepth", "1".into()));
                    }
                }
                if f.lookahead && self.lookahead {
                    o.push(("rc-lookahead", LOOKAHEAD_FRAMES.to_string()));
                } else if e == Enc::NvencH264 && matches!(self.preset.as_str(), "p6" | "p7") {
                    // These presets look 12 and 24 frames ahead by themselves. One is as good as none.
                    o.push(("rc-lookahead", "1".into()));
                }
                if f.adaptive_quantization && self.adaptive_quantization {
                    o.push(("spatial-aq", "1".into()));
                    if !self.spatial_aq_only {
                        o.push(("temporal-aq", "1".into()));
                    }
                }
                o.push(("bf", b.to_string()));
            }
            Family::Amf => {
                o.push(("usage", "transcoding".into()));
                o.push(("quality", self.preset.clone()));
                match self.rate_control {
                    RateControl::Cbr => o.push(("rc", "cbr".into())),
                    RateControl::Vbr => o.push(("rc", "vbr_peak".into())),
                    RateControl::Cqvbr => {
                        o.push(("rc", "qvbr".into()));
                        o.push(("b", kbps(peak)));
                        o.push(("qvbr_quality_level", self.target_quality.min(51).to_string()));
                    }
                    _ => {
                        let qp = (self.cqp * av1_scale).to_string();
                        o.push(("rc", "cqp".into()));
                        o.push(("qp_i", qp.clone()));
                        o.push(("qp_p", qp.clone()));
                        if e == Enc::AmfH264 {
                            o.push(("qp_b", qp));
                        }
                    }
                }
                if f.profile {
                    o.push(("profile", self.profile.clone()));
                }
                if f.adaptive_quantization {
                    if e == Enc::AmfAv1 {
                        o.push(("aq_mode", if self.adaptive_quantization { "caq" } else { "none" }.into()));
                    } else {
                        o.push(("vbaq", onoff(self.adaptive_quantization)));
                    }
                }
                if f.b_frames {
                    o.push(("max_b_frames", b.to_string()));
                    o.push(("bf", b.to_string()));
                }
            }
            Family::Qsv => {
                o.push(("preset", self.preset.clone()));
                match self.rate_control {
                    RateControl::Cqp => {
                        const QP2LAMBDA: u32 = 118;
                        o.push(("flags", "+qscale".into()));
                        o.push(("global_quality", (self.cqp * av1_scale * QP2LAMBDA).to_string()));
                    }
                    RateControl::Cqvbr => o.push(("global_quality", self.target_quality.min(51).to_string())),
                    _ => {}
                }
                if f.profile {
                    o.push(("profile", self.profile.clone()));
                }
                o.push(("bf", b.to_string()));
            }
            Family::X264 => {
                o.push(("preset", self.preset.clone()));
                if self.tuning != "none" {
                    o.push(("tune", self.tuning.clone()));
                }
                if self.profile != "none" {
                    o.push(("profile", self.profile.clone()));
                }
                match self.rate_control {
                    RateControl::Crf => o.push(("crf", self.target_quality.to_string())),
                    RateControl::Cqp => o.push(("qp", self.cqp.to_string())),
                    _ => {}
                }
                o.push(("bf", b.to_string()));
            }
            Family::Svt => {
                o.push(("preset", self.preset.clone()));
                match self.rate_control {
                    RateControl::Crf => o.push(("crf", self.target_quality.to_string())),
                    RateControl::Cqp => o.push(("qp", self.cqp.to_string())),
                    _ => {}
                }
                // Low-delay prediction: without it the encoder sits on more than a second of video,
                // which would be missing from the end of every clip. (Its VBR mode doesn't support it.)
                if self.rate_control != RateControl::Vbr {
                    lib.push(("pred-struct".into(), "1".into()));
                }
            }
            Family::Aom => {
                o.push(("usage", "realtime".into()));
                o.push(("cpu-used", self.preset.clone()));
                o.push(("row-mt", "1".into()));
                o.push(("tiles", "4x2".into()));
                o.push(("lag-in-frames", "0".into()));
                match self.rate_control {
                    RateControl::Crf => {
                        o.push(("crf", self.target_quality.to_string()));
                        o.push(("b", "0".into()));
                    }
                    RateControl::Cbr => o.push(("minrate", kbps(bitrate))),
                    _ => {}
                }
            }
        }

        let mut out: Vec<(String, String)> = o.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let custom = self.parse_custom()?;
        let lib_key = match e.family() {
            Family::X264 => Some("x264-params"),
            Family::Svt => Some("svtav1-params"),
            Family::Aom => Some("aom-params"),
            _ => None,
        };
        match lib_key {
            Some(key) => {
                lib.extend(custom);
                if !lib.is_empty() {
                    let joined: Vec<String> = lib.iter().map(|(k, v)| format!("{k}={v}")).collect();
                    out.push((key.to_string(), joined.join(":")));
                }
            }
            None => out.extend(custom),
        }
        Ok(out)
    }

    /// Expected video bitrate in bits per second, if the rate control has one.
    pub fn target_bps(&self) -> Option<u64> {
        self.rate_control.has_target_bitrate().then_some(self.bitrate_kbps as u64 * 1000)
    }
}

pub const LOOKAHEAD_FRAMES: usize = 8;

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(s: &EncoderSettings, key: &str) -> Option<String> {
        // later entries win, exactly like av_dict_set
        s.options(60).unwrap().into_iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    #[test]
    fn every_encoder_has_its_own_recommended_settings() {
        let s = EncoderSettings::defaults(Enc::NvencH264);
        assert_eq!(s.rate_control, RateControl::Cqp);
        assert_eq!((s.target_quality, s.cqp, s.keyint_sec, s.b_frames), (20, 20, 2, 2));
        assert_eq!((s.preset.as_str(), s.tuning.as_str(), s.multipass.as_str(), s.profile.as_str()), ("p5", "hq", "qres", "high"));
        assert!(!s.lookahead && s.adaptive_quantization && s.custom.is_empty());
        assert_eq!(opt(&s, "rc").as_deref(), Some("constqp"));
        assert_eq!(opt(&s, "qp").as_deref(), Some("20"));
        assert_eq!(opt(&s, "g").as_deref(), Some("120"));
        // aiming for a quality with a ceiling
        let q = EncoderSettings { rate_control: RateControl::Cqvbr, ..s.clone() };
        assert_eq!((opt(&q, "cq").as_deref(), opt(&q, "rc").as_deref()), (Some("20"), Some("vbr")));
        assert_eq!(opt(&q, "maxrate").as_deref(), Some("60000000"));
        assert_eq!(opt(&q, "b").as_deref(), Some("0")); // no average, or it would win over the quality
        let of = |e| {
            let d = EncoderSettings::defaults(e);
            (d.rate_control, d.cqp, d.target_quality, d.preset, d.profile, d.keyint_sec)
        };
        let high = || "high".to_string();
        assert_eq!(of(Enc::X264), (RateControl::Crf, 20, 20, "veryfast".into(), high(), 2));
        assert_eq!(of(Enc::AmfH264), (RateControl::Cqp, 20, 20, "quality".into(), high(), 2));
        assert_eq!(of(Enc::QsvH264), (RateControl::Cqvbr, 20, 20, "medium".into(), high(), 2));
        assert_eq!((EncoderSettings::defaults(Enc::AmfH264).b_frames, EncoderSettings::defaults(Enc::QsvH264).b_frames), (0, 3));
        // OBS treats HEVC and AV1 like H.264, but with their own profile.
        for e in [Enc::NvencHevc, Enc::NvencAv1] {
            let d = EncoderSettings::defaults(e);
            assert_eq!(EncoderSettings { encoder: s.encoder, profile: s.profile.clone(), ..d.clone() }, s);
        }
        assert_eq!(opt(&EncoderSettings::defaults(Enc::NvencHevc), "profile").as_deref(), Some("main"));
        assert_eq!(opt(&EncoderSettings::defaults(Enc::NvencAv1), "qp").as_deref(), Some("80"), "20 on the scale of AV1");
        for e in [Enc::AmfHevc, Enc::AmfAv1] {
            assert_eq!(of(e), (RateControl::Cqp, 20, 20, "quality".into(), String::new(), 2));
        }
        assert_eq!((of(Enc::QsvHevc).0, of(Enc::QsvAv1).0), (RateControl::Cqvbr, RateControl::Cqp));
        for e in [Enc::SvtAv1, Enc::AomAv1] {
            assert_eq!(of(e), (RateControl::Crf, 30, 30, "8".into(), String::new(), 2));
        }
        assert_eq!(s.safe_variant().rate_control, RateControl::Cqp);
    }

    #[test]
    fn rate_control_decides_which_settings_exist() {
        let f = |rc| fields(Enc::NvencH264, rc);
        assert!(f(RateControl::Cqp).cqp && !f(RateControl::Cqp).bitrate);
        assert!(f(RateControl::Cbr).bitrate && !f(RateControl::Cbr).cqp && !f(RateControl::Cbr).max_bitrate);
        assert!(f(RateControl::Vbr).bitrate && f(RateControl::Vbr).max_bitrate);
        let q = f(RateControl::Cqvbr);
        assert!(q.target_quality && q.max_bitrate && !q.bitrate && !q.cqp);
        let l = f(RateControl::Lossless);
        assert!(!l.bitrate && !l.cqp && !l.target_quality && !l.tuning && !l.multipass && !l.adaptive_quantization);
    }

    #[test]
    fn every_encoder_has_valid_defaults_and_options() {
        for e in Enc::ALL {
            let d = EncoderSettings::defaults(e);
            let mut s = d.clone();
            s.sanitize();
            assert_eq!(s, d, "{e:?}: defaults must already be valid");
            for &rc in e.rate_controls() {
                s.rate_control = rc;
                assert!(s.options(60).is_ok());
            }
        }
    }

    #[test]
    fn switching_encoders_never_leaves_foreign_values_behind() {
        for from in Enc::ALL {
            for to in Enc::ALL {
                let mut s = EncoderSettings::defaults(from);
                (s.bitrate_kbps, s.keyint_sec) = (12_345, 4);
                s.switch_encoder(to);
                let mut clean = s.clone();
                clean.sanitize();
                assert_eq!(s, clean, "{from:?} -> {to:?}");
                assert_eq!((s.encoder, s.bitrate_kbps), (to, 12_345));
                assert!(from == to || EncoderSettings { bitrate_kbps: 25_000, ..s.clone() } == EncoderSettings::defaults(to));
            }
        }
        // there and back again: each encoder gets its own best profile and settings
        let mut s = EncoderSettings::defaults(Enc::NvencH264);
        (s.preset, s.cqp, s.rate_control) = ("p1".into(), 40, RateControl::Lossless);
        s.switch_encoder(Enc::NvencHevc);
        assert_eq!(s, EncoderSettings::defaults(Enc::NvencHevc));
        assert_eq!(s.profile, "main");
        s.switch_encoder(Enc::NvencH264);
        assert_eq!(s.profile, "high");
        s.switch_encoder(Enc::X264);
        assert_eq!((s.profile.as_str(), s.preset.as_str()), ("high", "veryfast"));
    }

    #[test]
    fn combinations_the_driver_rejects_are_avoided() {
        let mut s = EncoderSettings::defaults(Enc::NvencHevc);
        s.tuning = "uhq".into();
        assert_eq!(s.effective_b_frames(), 4);
        s.b_frames = 5;
        assert_eq!(s.effective_b_frames(), 5);
        let mut s = EncoderSettings::defaults(Enc::NvencH264);
        s.profile = "baseline".into();
        assert_eq!(s.effective_b_frames(), 0);
        // the peak can't be below the average
        s.rate_control = RateControl::Vbr;
        (s.bitrate_kbps, s.max_bitrate_kbps) = (50_000, 10_000);
        assert_eq!(opt(&s, "maxrate").as_deref(), Some("50000000"));
    }

    #[test]
    fn custom_options_override_and_are_checked() {
        let mut s = EncoderSettings::defaults(Enc::NvencH264);
        s.custom = "aq-strength=12  qp=30".into();
        assert_eq!(opt(&s, "aq-strength").as_deref(), Some("12"));
        assert_eq!(opt(&s, "qp").as_deref(), Some("30"));
        s.custom = "nonsense".into();
        assert!(s.options(60).unwrap_err().contains("nonsense"));
        let mut s = EncoderSettings::defaults(Enc::X264);
        s.custom = "ref=2 me=hex".into();
        assert_eq!(opt(&s, "x264-params").as_deref(), Some("ref=2:me=hex"));
    }

    #[test]
    fn auto_keyframe_interval() {
        let mut s = EncoderSettings::defaults(Enc::NvencH264);
        s.keyint_sec = 0;
        assert_eq!(s.gop_frames(60), 250);
        s.keyint_sec = 3;
        assert_eq!(s.gop_frames(120), 360);
    }

    #[test]
    fn format_compatibility() {
        use RecordFormat::*;
        for f in RecordFormat::ALL {
            // the fallbacks used when something doesn't fit must fit everywhere
            assert!(f.supports_audio(AudioEncoder::Aac) && f.supports_video(VideoCodec::H264));
        }
        assert!(HybridMp4.supports_audio(AudioEncoder::PcmF32)); // the default pair
        assert!(!Flv.supports_audio(AudioEncoder::PcmF32) && !MpegTs.supports_audio(AudioEncoder::PcmF32));
        assert!(!Mov.supports_video(VideoCodec::Av1) && Mkv.supports_video(VideoCodec::Av1));
    }
}
