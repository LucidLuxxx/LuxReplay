//! Settings: stored as TOML in %APPDATA%\LuxReplay\config.toml

use crate::encopts::{AudioEncoder, EncoderSettings, RateControl, RecordFormat, VideoEncoderKind, AUDIO_BITRATES};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Resolution {
    Native,
    P2160,
    P1440,
    P1080,
    P900,
    P720,
    P480,
}

impl Resolution {
    pub const ALL: [Resolution; 7] = [
        Resolution::Native,
        Resolution::P2160,
        Resolution::P1440,
        Resolution::P1080,
        Resolution::P900,
        Resolution::P720,
        Resolution::P480,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Resolution::Native => "Native (monitor resolution)",
            Resolution::P2160 => "2160p (4K)",
            Resolution::P1440 => "1440p",
            Resolution::P1080 => "1080p",
            Resolution::P900 => "900p",
            Resolution::P720 => "720p",
            Resolution::P480 => "480p",
        }
    }

    pub fn target_height(self) -> Option<u32> {
        match self {
            Resolution::Native => None,
            Resolution::P2160 => Some(2160),
            Resolution::P1440 => Some(1440),
            Resolution::P1080 => Some(1080),
            Resolution::P900 => Some(900),
            Resolution::P720 => Some(720),
            Resolution::P480 => Some(480),
        }
    }
}

/// CPU priority class of the always-running recorder process (the Settings window is unaffected).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum CpuPriority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
}

impl CpuPriority {
    pub const ALL: [CpuPriority; 5] = [
        CpuPriority::Idle,
        CpuPriority::BelowNormal,
        CpuPriority::Normal,
        CpuPriority::AboveNormal,
        CpuPriority::High,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CpuPriority::Idle => "Idle",
            CpuPriority::BelowNormal => "Below normal",
            CpuPriority::Normal => "Normal (default)",
            CpuPriority::AboveNormal => "Above normal",
            CpuPriority::High => "High",
        }
    }
}

/// GPU scheduling priority of the recorder's own (small) GPU jobs.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum GpuPriority {
    /// Runs GPU work only after most other GPU work.
    Idle,
    /// Uses a lower GPU scheduling class than normal work.
    BelowNormal,
    /// Uses the ordinary GPU scheduling class.
    Normal,
    /// Uses a higher GPU scheduling class than normal work.
    AboveNormal,
    /// Jump ahead of the game's GPU work so frames are never late.
    High,
}

impl GpuPriority {
    pub const ALL: [GpuPriority; 5] = [
        GpuPriority::Idle,
        GpuPriority::BelowNormal,
        GpuPriority::Normal,
        GpuPriority::AboveNormal,
        GpuPriority::High,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GpuPriority::Idle => "Idle",
            GpuPriority::BelowNormal => "Below normal",
            GpuPriority::Normal => "Normal (default)",
            GpuPriority::AboveNormal => "Above normal",
            GpuPriority::High => "High",
        }
    }

    /// Value for IDXGIDevice::SetGPUThreadPriority (range -7..=7, 0 = default).
    pub fn dxgi_value(self) -> i32 {
        match self {
            GpuPriority::Idle => -7,
            GpuPriority::BelowNormal => -3,
            GpuPriority::Normal => 0,
            GpuPriority::AboveNormal => 3,
            GpuPriority::High => 7,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Config {
    pub resolution: Resolution,
    pub fps: u32,
    pub record_format: RecordFormat,
    pub video_encoder: VideoEncoderKind,
    pub audio_encoder: AudioEncoder,
    /// Only used by the lossy audio encoders (AAC, Opus).
    pub audio_bitrate_kbps: u32,
    // Encoder settings; which of them matter depends on the encoder and rate control (encopts.rs).
    pub rate_control: RateControl,
    pub bitrate_kbps: u32,
    pub max_bitrate_kbps: u32,
    pub cqp: u32,
    pub target_quality: u32,
    /// Seconds between keyframes, 0 = automatic.
    pub keyint_sec: u32,
    pub preset: String,
    pub tuning: String,
    pub multipass: String,
    pub profile: String,
    pub lookahead: bool,
    pub adaptive_quantization: bool,
    pub b_frames: u32,
    /// Extra `name=value` options for the encoder, separated by spaces.
    pub custom_encoder_options: String,
    /// Work out the memory limit from the other settings and this PC's RAM (see `memory_plan`).
    pub auto_memory: bool,
    /// RAM the replay buffer may use when `auto_memory` is off. The oldest footage is dropped when
    /// it is full.
    pub max_memory_mb: u32,
    /// Start of every file name, before the date and time.
    pub file_prefix: String,
    /// How much gameplay a save keeps, in seconds (5..=300).
    pub replay_seconds: u32,
    /// e.g. "Ctrl+Shift+F10"
    pub hotkey: String,
    /// Optional hotkey that pauses and resumes recording. Empty = none.
    pub pause_hotkey: String,
    /// Optional hotkey that opens the debug terminal minimized, ready to log. Empty = none.
    pub debug_open_hotkey: String,
    /// Optional hotkey that starts and stops logging in the debug terminal. Empty = none.
    pub debug_toggle_hotkey: String,
    pub save_dir: String,
    /// 0 = primary monitor, otherwise the monitor number shown in Settings (1, 2, 3, ... in
    /// Windows' display order). A number that no longer exists falls back to the primary monitor.
    pub monitor: u32,
    pub capture_audio: bool,
    /// Record the default microphone too (needs capture_audio).
    pub capture_mic: bool,
    /// Give the microphone an audio track of its own instead of mixing it into the desktop sound.
    /// Ignored while the recording format can't hold two tracks; see `mic_on_own_track`.
    pub separate_mic_track: bool,
    pub capture_cursor: bool,
    pub notify_sound: bool,
    /// When the monitor is in HDR mode, tone-map to SDR for the clip (like OBS "Force SDR").
    pub hdr_to_sdr: bool,
    /// Brightness (nits) treated as SDR white when converting; 0 = use Windows' SDR content
    /// brightness setting. Raise it if clips look too bright, lower it if they look too dark.
    pub hdr_paper_white_nits: u32,
    /// Write %APPDATA%\\LuxReplay\\luxreplay.log. Off by default (nothing is written or formatted).
    pub debug_log: bool,
    /// Microphone level in the clips, in percent (100 = exactly what Windows delivers). Only the
    /// recording is affected, not Windows' mic volume and so not what Discord etc. hear. 0..=400.
    pub mic_boost_percent: u32,
    /// CPU process priority: idle, below_normal, normal (default), above_normal, or high.
    /// Applied live.
    pub cpu_priority: CpuPriority,
    /// GPU scheduling priority: idle, below_normal, normal (default), above_normal, or high.
    /// Needs a capture restart.
    pub gpu_priority: GpuPriority,
    /// Settings explains a change and suggests what goes well with it.
    pub show_tips: bool,
}

/// How much RAM the replay buffer needs with the current settings, and what it gets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MemoryPlan {
    /// Enough for the whole replay length, even when a lot moves.
    pub needed_mb: u64,
    /// The limit in force: automatic or the user's own.
    pub limit_mb: u32,
    /// Seconds of busy footage that fit into the limit, at most the replay length.
    pub covers_secs: u32,
}

/// `max_memory_mb` of new installations, also from before the automatic limit existed.
const DEFAULT_MEMORY_MB: u32 = 2048;

pub const MIN_SECONDS: u32 = 5;
pub const MAX_SECONDS: u32 = 300;
pub const FPS_CHOICES: [u32; 3] = [30, 60, 120];
pub const MIN_MEMORY_MB: u32 = 256;
pub const MAX_MEMORY_MB: u32 = 16_384;
pub const MAX_MIC_BOOST: u32 = 400;

impl Default for Config {
    fn default() -> Self {
        let e = EncoderSettings::defaults(VideoEncoderKind::NvencH264);
        Config {
            resolution: Resolution::Native,
            fps: 60,
            record_format: RecordFormat::HybridMp4,
            video_encoder: e.encoder,
            audio_encoder: AudioEncoder::Aac, // plays everywhere; PCM in MP4 is silent in many players
            audio_bitrate_kbps: 192,
            rate_control: e.rate_control,
            bitrate_kbps: e.bitrate_kbps,
            max_bitrate_kbps: e.max_bitrate_kbps,
            cqp: e.cqp,
            target_quality: e.target_quality,
            keyint_sec: e.keyint_sec,
            preset: e.preset,
            tuning: e.tuning,
            multipass: e.multipass,
            profile: e.profile,
            lookahead: e.lookahead,
            adaptive_quantization: e.adaptive_quantization,
            b_frames: e.b_frames,
            custom_encoder_options: e.custom,
            auto_memory: true,
            max_memory_mb: DEFAULT_MEMORY_MB,
            file_prefix: "LuxReplay".to_string(),
            replay_seconds: 60,
            hotkey: "Ctrl+Shift+F10".to_string(),
            // Side by side, and with modifiers so that no game control sets them off. Not F12: Windows
            // reserves it for debuggers.
            pause_hotkey: "Ctrl+Shift+F9".to_string(),
            debug_open_hotkey: "Ctrl+Shift+F7".to_string(),
            debug_toggle_hotkey: "Ctrl+Shift+F8".to_string(),
            save_dir: default_save_dir(),
            monitor: 0,
            capture_audio: true,
            capture_mic: false, // nobody should find their voice in a clip by surprise
            separate_mic_track: false, // most players only play the first track
            capture_cursor: true, // games that aim with the mouse hide it themselves
            notify_sound: true,
            hdr_to_sdr: true,
            hdr_paper_white_nits: 0,
            debug_log: false,
            mic_boost_percent: 100,
            cpu_priority: CpuPriority::Normal,
            gpu_priority: GpuPriority::Normal,
            show_tips: true,
        }
    }
}

/// Which entry of the (numbered, Windows-ordered) monitor list a `Config::monitor` value means.
/// 0 = primary; 1..=count = that monitor; a number that no longer exists falls back to primary.
pub fn resolve_monitor(index: u32, count: usize, primary: usize) -> usize {
    let i = index as usize;
    if i >= 1 && i <= count {
        i - 1
    } else {
        primary
    }
}

fn default_save_dir() -> String {
    const FOLDER: &str = "LuxReplay-Clips";
    #[cfg(windows)]
    if let Some(videos) = known_folder(&windows::Win32::UI::Shell::FOLDERID_Videos) {
        return format!("{}\\{FOLDER}", videos.trim_end_matches('\\'));
    }
    match std::env::var("USERPROFILE") {
        Ok(p) => format!("{p}\\Videos\\{FOLDER}"),
        Err(_) => FOLDER.to_string(),
    }
}

/// The user's Videos (or Documents, ...) folder, wherever it is: OneDrive or the user may have moved it.
#[cfg(windows)]
pub fn known_folder(id: &windows::core::GUID) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        path.filter(|p| !p.is_empty())
    }
}

pub fn config_dir() -> PathBuf {
    match std::env::var("APPDATA") {
        Ok(p) => PathBuf::from(p).join("LuxReplay"),
        Err(_) => PathBuf::from("."),
    }
}

/// Settings older versions had. `quality` was replaced by the encoder settings in 1.2.
const RETIRED_KEYS: [&str; 1] = ["quality"];

/// "Pause recording" survives a restart: while paused, an empty marker file `paused` sits next to
/// config.toml. (A separate file, so saving settings can never overwrite it.)
const PAUSED_FLAG: &str = "paused";

fn paused_get(dir: &std::path::Path) -> bool {
    dir.join(PAUSED_FLAG).exists()
}

fn paused_set(dir: &std::path::Path, paused: bool) {
    let f = dir.join(PAUSED_FLAG);
    if paused {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(f, b"");
    } else {
        let _ = std::fs::remove_file(f);
    }
}

pub fn load_paused() -> bool {
    paused_get(&config_dir())
}

pub fn save_paused(paused: bool) {
    paused_set(&config_dir(), paused);
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

/// True on the first start and right after an update from a version that had quality presets.
pub fn needs_encoder_settings() -> bool {
    lacks_encoder_settings(std::fs::read_to_string(config_path()))
}

/// A file that can't be read or has a typo in it is left alone: writing a new one would throw away
/// all of the user's settings.
fn lacks_encoder_settings(file: std::io::Result<String>) -> bool {
    match file {
        Ok(text) => without_bom(&text).parse::<toml::Table>().is_ok_and(|t| !t.contains_key("video_encoder")),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Some editors put an invisible mark at the start of a file.
fn without_bom(text: &str) -> &str {
    text.trim_start_matches('\u{feff}')
}

/// Replaces the file in one step, so that nobody ever reads half of it (the recorder watches it) and
/// a crash can't leave a broken one behind.
fn replace_file(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension(format!("{}.tmp", std::process::id()));
    let r = std::fs::write(&new, text).and_then(|_| std::fs::rename(&new, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    r
}

impl Config {
    pub fn load() -> Config {
        Config::load_with_report().0
    }

    /// Like `load`, plus a list of problems found in config.toml (shown in Settings).
    pub fn load_with_report() -> (Config, Vec<String>) {
        let (mut cfg, problems) = match std::fs::read_to_string(config_path()) {
            Ok(text) => Config::parse_lenient(&text),
            Err(_) => (Config::default(), Vec::new()),
        };
        cfg.sanitize();
        (cfg, problems)
    }

    /// Read config.toml text, keeping every setting that is fine and falling back to the default
    /// for only the ones that are not (a wrong value or a typo must not reset everything else).
    pub fn parse_lenient(text: &str) -> (Config, Vec<String>) {
        let Ok(user) = without_bom(text).parse::<toml::Table>() else {
            return (Config::default(), vec!["the file is not valid TOML, so all defaults are used".into()]);
        };
        let mut merged = toml::to_string(&Config::default())
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .unwrap_or_default();
        let mut problems = Vec::new();
        let has_auto_memory = user.contains_key("auto_memory");
        for (key, value) in user {
            if RETIRED_KEYS.contains(&key.as_str()) {
                continue; // written by an older version, not a mistake
            }
            if !merged.contains_key(&key) {
                problems.push(format!("`{key}` is not a LuxReplay setting"));
                continue;
            }
            let mut candidate = merged.clone();
            candidate.insert(key.clone(), value);
            if toml::Value::Table(candidate.clone()).try_into::<Config>().is_ok() {
                merged = candidate;
            } else {
                problems.push(format!("`{key}` has an invalid value"));
            }
        }
        let mut cfg = toml::Value::Table(merged).try_into::<Config>().unwrap_or_default();
        if !has_auto_memory && cfg.max_memory_mb != DEFAULT_MEMORY_MB {
            cfg.auto_memory = false; // a limit chosen in an older version stays in force
        }
        (cfg, problems)
    }

    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(config_dir())?;
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        replace_file(&config_path(), &text)
    }

    pub fn sanitize(&mut self) {
        self.replay_seconds = self.replay_seconds.clamp(MIN_SECONDS, MAX_SECONDS);
        self.mic_boost_percent = self.mic_boost_percent.min(MAX_MIC_BOOST);
        if !FPS_CHOICES.contains(&self.fps) {
            self.fps = 60;
        }
        if self.save_dir.trim().is_empty() {
            self.save_dir = default_save_dir();
        }
        self.file_prefix = clean_prefix(&self.file_prefix);
        self.max_memory_mb = self.max_memory_mb.clamp(MIN_MEMORY_MB, MAX_MEMORY_MB);
        if !AUDIO_BITRATES.contains(&self.audio_bitrate_kbps) {
            self.audio_bitrate_kbps = 192;
        }
        let mut e = self.encoder_settings();
        e.sanitize();
        self.set_encoder_settings(e);
        self.fit_codecs_to_format();
        if self.hotkey.trim().is_empty() {
            self.hotkey = Config::default().hotkey;
        }
        let mut taken = vec![self.hotkey.trim().to_ascii_lowercase()];
        for keys in [&mut self.pause_hotkey, &mut self.debug_open_hotkey, &mut self.debug_toggle_hotkey] {
            *keys = keys.trim().to_string();
            let same = keys.to_ascii_lowercase();
            if taken.contains(&same) {
                keys.clear(); // one key combination can't do two things
            } else if !same.is_empty() {
                taken.push(same);
            }
        }
    }

    /// Output video size for a monitor of the given native size. Always even
    /// (NV12 needs it) and never upscaled past native.
    pub fn output_size(&self, native_w: u32, native_h: u32) -> (u32, u32) {
        let native_h = native_h.max(2);
        let native_w = native_w.max(2);
        let h = match self.resolution.target_height() {
            Some(t) if t < native_h => t,
            _ => native_h,
        };
        let w = (native_w as f64 * h as f64 / native_h as f64).round() as u32;
        (even(w), even(h))
    }

    pub fn encoder_settings(&self) -> EncoderSettings {
        EncoderSettings {
            encoder: self.video_encoder,
            rate_control: self.rate_control,
            bitrate_kbps: self.bitrate_kbps,
            max_bitrate_kbps: self.max_bitrate_kbps,
            cqp: self.cqp,
            target_quality: self.target_quality,
            keyint_sec: self.keyint_sec,
            preset: self.preset.clone(),
            tuning: self.tuning.clone(),
            multipass: self.multipass.clone(),
            profile: self.profile.clone(),
            lookahead: self.lookahead,
            adaptive_quantization: self.adaptive_quantization,
            b_frames: self.b_frames,
            custom: self.custom_encoder_options.clone(),
            spatial_aq_only: false,
        }
    }

    pub fn set_encoder_settings(&mut self, e: EncoderSettings) {
        self.video_encoder = e.encoder;
        self.rate_control = e.rate_control;
        self.bitrate_kbps = e.bitrate_kbps;
        self.max_bitrate_kbps = e.max_bitrate_kbps;
        self.cqp = e.cqp;
        self.target_quality = e.target_quality;
        self.keyint_sec = e.keyint_sec;
        self.preset = e.preset;
        self.tuning = e.tuning;
        self.multipass = e.multipass;
        self.profile = e.profile;
        self.lookahead = e.lookahead;
        self.adaptive_quantization = e.adaptive_quantization;
        self.b_frames = e.b_frames;
        self.custom_encoder_options = e.custom;
    }

    /// The file format decides: replace encoders whose output it can't hold.
    pub fn fit_codecs_to_format(&mut self) {
        if !self.record_format.supports_video(self.video_encoder.codec()) {
            let mut e = self.encoder_settings();
            e.switch_encoder(self.video_encoder.h264_sibling());
            self.set_encoder_settings(e);
        }
        if !self.record_format.supports_audio(self.audio_encoder) {
            self.audio_encoder = AudioEncoder::Aac;
        }
    }

    /// Do clips really get a second audio track with the microphone?
    pub fn mic_on_own_track(&self) -> bool {
        self.capture_audio && self.capture_mic && self.separate_mic_track && self.record_format.supports_two_audio_tracks()
    }

    /// All audio tracks together.
    pub fn audio_bps(&self) -> u64 {
        if self.capture_audio {
            let tracks = if self.mic_on_own_track() { 2 } else { 1 };
            self.audio_encoder.bits_per_second(self.audio_bitrate_kbps) * tracks
        } else {
            0
        }
    }

    /// RAM left for video once the audio has its share.
    pub fn video_memory_bytes(&self, limit_mb: u32) -> usize {
        let audio = self.audio_bps() * (self.replay_seconds + self.max_gop_secs()) as u64 / 8;
        (limit_mb as u64 * 1_048_576).saturating_sub(audio).max(64 * 1_048_576) as usize
    }

    /// `size` is the size of the clips, `ram_mb` the memory this PC has (0 = unknown). The automatic
    /// limit is what the settings need, but never more than a quarter of the PC's memory.
    pub fn memory_plan(&self, size: (u32, u32), ram_mb: u32) -> MemoryPlan {
        let video = self.encoder_settings().busy_bps(size.0, size.1, self.fps).max(1);
        let gop = self.max_gop_secs();
        let bytes = (video + self.audio_bps()) * (self.replay_seconds + gop) as u64 / 8;
        // 10 % spare, in steps of 64 MB
        let needed_mb = (bytes * 11 / 10).div_ceil(64 * 1_048_576) * 64;
        let needed_mb = needed_mb.max(MIN_MEMORY_MB as u64);
        let limit_mb = if self.auto_memory {
            let cap = if ram_mb == 0 { 4096 } else { (ram_mb / 4).clamp(MIN_MEMORY_MB, MAX_MEMORY_MB) };
            needed_mb.min(cap as u64) as u32
        } else {
            self.max_memory_mb
        };
        let fits = self.video_memory_bytes(limit_mb) as u64 * 8 / video;
        let covers_secs = fits.saturating_sub(gop as u64).clamp(1, self.replay_seconds.max(1) as u64) as u32;
        MemoryPlan { needed_mb, limit_mb, covers_secs }
    }

    /// Longest possible distance between two keyframes, in whole seconds, rounded up.
    pub fn max_gop_secs(&self) -> u32 {
        self.encoder_settings().gop_frames(self.fps).div_ceil(self.fps) + 2
    }

    /// Expected clip size in MB; None when the picture decides (quality-based rate control).
    pub fn est_clip_mb(&self) -> Option<u64> {
        let video = self.encoder_settings().target_bps()?;
        Some((video + self.audio_bps()) * self.replay_seconds as u64 / 8 / 1_000_000)
    }

    /// Does switching from `old` to `self` require rebuilding the capture pipeline?
    /// (Hotkeys, save folder, length and memory limit can change live, and so can the file format unless
    /// it changes the number of audio tracks.)
    pub fn needs_restart(&self, old: &Config) -> bool {
        self.resolution != old.resolution
            || self.fps != old.fps
            || self.encoder_settings() != old.encoder_settings()
            || self.audio_encoder != old.audio_encoder
            || (self.audio_encoder.has_bitrate() && self.audio_bitrate_kbps != old.audio_bitrate_kbps)
            || self.monitor != old.monitor
            || self.capture_audio != old.capture_audio
            || self.capture_mic != old.capture_mic
            || self.mic_on_own_track() != old.mic_on_own_track()
            || self.capture_cursor != old.capture_cursor
            || self.hdr_to_sdr != old.hdr_to_sdr
            || self.hdr_paper_white_nits != old.hdr_paper_white_nits
            || self.gpu_priority != old.gpu_priority
    }
}

/// Windows doesn't allow these in file names.
fn clean_prefix(p: &str) -> String {
    let s: String = p.chars().filter(|c| !c.is_control() && !"<>:\"/\\|?*%".contains(*c)).take(60).collect();
    let s = s.trim();
    if s.is_empty() {
        "LuxReplay".to_string()
    } else {
        s.to_string()
    }
}

fn even(v: u32) -> u32 {
    (v + 1) & !1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_installs_capture_at_native_resolution_and_100_percent_mic() {
        let c = Config::default();
        assert_eq!(c.resolution, Resolution::Native);
        assert_eq!(c.mic_boost_percent, 100);
        // an old config that predates the setting keeps working and gets the default
        let old: Config = toml::from_str("resolution = \"p1080\"\n").unwrap();
        assert_eq!(old.resolution, Resolution::P1080);
        assert_eq!(old.mic_boost_percent, 100);
        // out-of-range values are pulled back
        let mut wild = Config { mic_boost_percent: 9999, ..Config::default() };
        wild.sanitize();
        assert_eq!(wild.mic_boost_percent, MAX_MIC_BOOST);
    }

    #[test]
    fn a_separate_mic_track_counts_only_when_it_is_really_recorded() {
        let mixed = Config { capture_mic: true, ..Config::default() };
        let separate = Config { separate_mic_track: true, ..mixed.clone() };
        assert!(!mixed.mic_on_own_track() && separate.mic_on_own_track());
        assert_eq!(separate.audio_bps(), 2 * mixed.audio_bps());
        assert!(separate.needs_restart(&mixed));
        // FLV holds one track: the choice is kept, but the microphone is mixed in
        let flv = Config { record_format: RecordFormat::Flv, ..separate.clone() };
        assert!(flv.separate_mic_track && !flv.mic_on_own_track());
        assert!(flv.needs_restart(&separate));
        // without a microphone the option changes nothing
        let off = Config { separate_mic_track: true, ..Config::default() };
        assert!(!off.mic_on_own_track() && !off.needs_restart(&Config::default()));
    }

    #[test]
    fn clips_go_to_the_users_own_videos_folder() {
        let dir = Config::default().save_dir;
        assert!(dir.ends_with("\\LuxReplay-Clips"), "{dir}");
        assert!(std::path::Path::new(&dir).is_absolute() && std::path::Path::new(&dir).parent().unwrap().is_dir(), "{dir}");
        assert!(!Config::default().capture_mic); // recording a voice is the user's decision
    }

    #[test]
    fn paused_state_is_remembered_in_a_marker_file() {
        let dir = std::env::temp_dir().join(format!("luxreplay-paused-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!paused_get(&dir)); // nothing there yet = not paused (also when the folder doesn't exist)
        paused_set(&dir, true);
        assert!(paused_get(&dir));
        paused_set(&dir, true); // idempotent
        assert!(paused_get(&dir));
        paused_set(&dir, false);
        assert!(!paused_get(&dir));
        paused_set(&dir, false); // removing a missing file is fine
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pause_hotkey_is_optional_and_never_equals_the_save_hotkey() {
        let mut cleared = Config::parse_lenient("pause_hotkey = \"\"\n").0;
        cleared.sanitize();
        assert!(cleared.pause_hotkey.is_empty(), "a removed hotkey stays removed");
        // someone who already saves clips with what is now the default pause hotkey
        let mut old = Config::parse_lenient("hotkey = \"Ctrl+Shift+F9\"\n").0;
        old.sanitize();
        assert_eq!((old.hotkey.as_str(), old.pause_hotkey.as_str()), ("Ctrl+Shift+F9", ""));
        let mut same = Config { hotkey: "Alt+F9".into(), pause_hotkey: " alt+f9 ".into(), ..Config::default() };
        same.sanitize();
        assert!(same.pause_hotkey.is_empty());
        let mut ok = Config { pause_hotkey: " Ctrl+Shift+F11 ".into(), ..Config::default() };
        ok.sanitize();
        assert_eq!(ok.pause_hotkey, "Ctrl+Shift+F11");
    }

    #[test]
    fn a_config_with_a_typo_is_never_overwritten_at_startup() {
        let file = |t: &str| Ok(t.to_string());
        assert!(lacks_encoder_settings(Err(std::io::ErrorKind::NotFound.into())), "first start");
        assert!(lacks_encoder_settings(file("quality = \"high\"\n")), "update from 1.1");
        assert!(!lacks_encoder_settings(file("video_encoder = \"x264\"\n")));
        assert!(!lacks_encoder_settings(file("\u{feff}video_encoder = \"x264\"\n")));
        assert!(!lacks_encoder_settings(file("fps = 30\nfile_prefix = \"MyGame\n")), "a missing quote");
        assert!(!lacks_encoder_settings(Err(std::io::ErrorKind::PermissionDenied.into())), "in use by another program");
        let (c, problems) = Config::parse_lenient("\u{feff}fps = 30\n");
        assert_eq!((c.fps, problems.len()), (30, 0));
    }

    #[test]
    fn saving_replaces_the_file_and_leaves_nothing_else_behind() {
        let dir = std::env::temp_dir().join(format!("luxreplay-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        for text in ["fps = 30\n", "fps = 60\n"] {
            replace_file(&path, text).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_hotkeys_are_valid_different_and_need_modifiers() {
        let d = Config::default();
        let mut c = d.clone();
        c.sanitize();
        assert!(c == d, "none of them is dropped as a duplicate");
        for keys in [&d.hotkey, &d.pause_hotkey, &d.debug_open_hotkey, &d.debug_toggle_hotkey] {
            let h = crate::hotkey::parse(keys).unwrap();
            assert!(h.modifiers.count_ones() >= 2, "{keys} is too easy to press by accident");
            assert_eq!(&crate::hotkey::format(h), keys);
        }
    }

    #[test]
    fn debug_hotkeys_are_optional_and_every_hotkey_does_one_thing() {
        let cleared = Config::parse_lenient("debug_open_hotkey = \"\"\ndebug_toggle_hotkey = \"\"\n").0;
        assert!(cleared.debug_open_hotkey.is_empty() && cleared.debug_toggle_hotkey.is_empty());
        let mut c = Config {
            pause_hotkey: "Alt+F8".into(),
            debug_open_hotkey: "alt+f8".into(),
            debug_toggle_hotkey: " Alt+F7 ".into(),
            ..Config::default()
        };
        c.sanitize();
        assert_eq!((c.pause_hotkey.as_str(), c.debug_open_hotkey.as_str(), c.debug_toggle_hotkey.as_str()), ("Alt+F8", "", "Alt+F7"));
        assert!(!c.needs_restart(&Config::default()));
    }

    #[test]
    fn recorder_defaults_to_normal_priority() {
        assert_eq!(Config::default().cpu_priority, CpuPriority::Normal);
        assert_eq!(Config::default().gpu_priority, GpuPriority::Normal);
        // a config.toml written before this setting existed gets the default
        let old: Config = toml::from_str("fps = 60\nmonitor = 1\n").unwrap();
        assert_eq!(old.cpu_priority, CpuPriority::Normal);
        let c: Config = toml::from_str("cpu_priority = \"normal\"\n").unwrap();
        assert_eq!(c.cpu_priority, CpuPriority::Normal);
        assert!(toml::to_string(&Config::default()).unwrap().contains("cpu_priority = \"normal\""));
    }

    #[test]
    fn monitor_numbers_resolve_with_primary_fallback() {
        // three monitors, the second one (index 1) is the primary
        assert_eq!(resolve_monitor(0, 3, 1), 1); // 0 = primary
        assert_eq!(resolve_monitor(1, 3, 1), 0);
        assert_eq!(resolve_monitor(3, 3, 1), 2);
        assert_eq!(resolve_monitor(4, 3, 1), 1); // unplugged monitor -> primary
        assert_eq!(resolve_monitor(2, 1, 0), 0);
    }

    #[test]
    fn sizes_are_even_and_not_upscaled() {
        let mut c = Config::default();
        c.resolution = Resolution::P1080;
        assert_eq!(c.output_size(2560, 1440), (1920, 1080));
        assert_eq!(c.output_size(1920, 1080), (1920, 1080));
        assert_eq!(c.output_size(1366, 768), (1366, 768)); // no upscale
        c.resolution = Resolution::P720;
        assert_eq!(c.output_size(3440, 1440), (1720, 720)); // ultrawide keeps aspect
        c.resolution = Resolution::Native;
        let (w, h) = c.output_size(1921, 1081);
        assert!(w % 2 == 0 && h % 2 == 0);
    }

    #[test]
    fn default_recording_settings() {
        let mut c = Config::default();
        assert_eq!(c.record_format, RecordFormat::HybridMp4);
        assert_eq!(c.video_encoder, VideoEncoderKind::NvencH264);
        assert_eq!(c.audio_encoder, AudioEncoder::Aac);
        assert_eq!((c.rate_control, c.target_quality, c.keyint_sec), (RateControl::Cqvbr, 20, 2));
        assert_eq!(c.audio_bitrate_kbps, 192);
        let before = c.clone();
        c.sanitize();
        assert_eq!(c, before);
    }

    #[test]
    fn a_1_1_2_config_loads_without_complaints() {
        let (c, problems) = Config::parse_lenient("quality = \"high\"\nreplay_seconds = 120\n");
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(c.replay_seconds, 120);
        assert_eq!(c.rate_control, RateControl::Cqvbr);
    }

    #[test]
    fn the_format_replaces_encoders_it_cannot_hold() {
        let mut c = Config { record_format: RecordFormat::HybridMov, ..Config::default() };
        c.set_encoder_settings(EncoderSettings::defaults(VideoEncoderKind::NvencAv1));
        c.audio_encoder = AudioEncoder::Opus;
        c.sanitize();
        assert_eq!((c.video_encoder, c.audio_encoder), (VideoEncoderKind::NvencH264, AudioEncoder::Aac));
    }

    #[test]
    fn size_estimates() {
        let mut c = Config::default();
        assert_eq!(c.est_clip_mb(), None); // target quality: depends on the picture
        c.rate_control = RateControl::Cbr;
        c.bitrate_kbps = 40_000;
        assert_eq!(c.est_clip_mb(), Some(301)); // 60 s of 40 Mbps + 0.2 Mbps audio
        assert!(c.video_memory_bytes(MIN_MEMORY_MB) >= 64 * 1_048_576);
    }

    #[test]
    fn the_automatic_memory_limit_follows_the_settings_and_the_pc() {
        let qhd = (2560, 1440);
        let mut c = Config::default();
        let one_minute = c.memory_plan(qhd, 32_768);
        assert_eq!((one_minute.limit_mb as u64, one_minute.covers_secs), (one_minute.needed_mb, 60));
        assert!((450..800).contains(&one_minute.limit_mb), "{one_minute:?}"); // 60 s at up to 60 Mbps
        c.replay_seconds = 300;
        let five = c.memory_plan(qhd, 32_768);
        assert!(five.limit_mb > one_minute.limit_mb * 4 && five.covers_secs == 300, "{five:?}");
        // a small PC keeps three quarters of its memory for the game
        let small = c.memory_plan(qhd, 8192);
        assert_eq!(small.limit_mb, 2048);
        assert!(small.needed_mb > 2048 && small.covers_secs < 300, "{small:?}");
        // the user's own limit is left alone
        c.auto_memory = false;
        c.max_memory_mb = 512;
        let own = c.memory_plan(qhd, 32_768);
        assert_eq!(own.limit_mb, 512);
        assert!(own.covers_secs < 90, "{own:?}");
    }

    #[test]
    fn whenever_the_automatic_limit_is_not_capped_it_covers_the_replay_length() {
        for encoder in VideoEncoderKind::ALL {
            for &rate_control in encoder.rate_controls() {
                for replay_seconds in [5, 60, 300] {
                    for audio_encoder in [AudioEncoder::Aac, AudioEncoder::PcmF32] {
                        let mut c = Config { replay_seconds, audio_encoder, ..Config::default() };
                        c.set_encoder_settings(EncoderSettings { rate_control, ..EncoderSettings::defaults(encoder) });
                        let p = c.memory_plan((3840, 2160), 65_536);
                        assert!(p.covers_secs == replay_seconds || (p.limit_mb as u64) < p.needed_mb, "{encoder:?} {rate_control:?}: {p:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_memory_limit_from_an_older_version_is_kept() {
        assert!(Config::parse_lenient("max_memory_mb = 2048\n").0.auto_memory); // never touched
        let (own, problems) = Config::parse_lenient("max_memory_mb = 6000\n");
        assert!(!own.auto_memory && own.max_memory_mb == 6000 && problems.is_empty());
        assert!(Config::parse_lenient("auto_memory = true\nmax_memory_mb = 6000\n").0.auto_memory);
    }

    #[test]
    fn file_prefix_is_always_a_legal_name() {
        assert_eq!(clean_prefix("  My: clips? "), "My clips");
        assert_eq!(clean_prefix("..\\up/there"), "..upthere");
        assert_eq!(clean_prefix("***"), "LuxReplay");
    }

    #[test]
    fn roundtrip_and_sanitize() {
        let mut c = Config::default();
        c.replay_seconds = 9999;
        c.fps = 17;
        c.sanitize();
        assert_eq!(c.replay_seconds, MAX_SECONDS);
        assert_eq!(c.fps, 60);
        let text = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back, c);
        // partial files fall back to defaults
        let partial: Config = toml::from_str("replay_seconds = 30").unwrap();
        assert_eq!(partial.replay_seconds, 30);
        assert_eq!(partial.fps, 60);
    }

    #[test]
    fn restart_rules() {
        let a = Config::default();
        let mut b = a.clone();
        b.replay_seconds = 120;
        b.hotkey = "Alt+F9".into();
        assert!(!b.needs_restart(&a));
        b.record_format = RecordFormat::Mkv; // only matters when a clip is written
        assert!(!b.needs_restart(&a));
        b.cqp = 18;
        assert!(b.needs_restart(&a));
    }

    #[test]
    fn gpu_priority_setting() {
        let old: Config = toml::from_str("fps = 60\n").unwrap();
        assert_eq!(old.gpu_priority, GpuPriority::Normal);
        let c: Config = toml::from_str("gpu_priority = \"high\"\n").unwrap();
        assert_eq!(c.gpu_priority, GpuPriority::High);
        assert!(toml::to_string(&Config::default()).unwrap().contains("gpu_priority = \"normal\""));
        assert_eq!(GpuPriority::Idle.dxgi_value(), -7);
        assert_eq!(GpuPriority::BelowNormal.dxgi_value(), -3);
        assert_eq!(GpuPriority::Normal.dxgi_value(), 0);
        assert_eq!(GpuPriority::AboveNormal.dxgi_value(), 3);
        assert_eq!(GpuPriority::High.dxgi_value(), 7);
        // The device is created when capture starts, so a change must rebuild the pipeline.
        assert!(c.needs_restart(&Config::default()));
    }

    #[test]
    fn one_bad_value_does_not_reset_the_other_settings() {
        let (c, problems) = Config::parse_lenient(
            "fps = 120\nhotkey = \"Ctrl+F9\"\ngpu_priority = \"lowest\"\ncpu_priority = \"normal\"\n",
        );
        assert_eq!(c.fps, 120);
        assert_eq!(c.hotkey, "Ctrl+F9");
        assert_eq!(c.cpu_priority, CpuPriority::Normal);
        assert_eq!(c.gpu_priority, GpuPriority::Normal, "the bad one falls back to its default");
        assert_eq!(problems, vec!["`gpu_priority` has an invalid value".to_string()]);
    }

    #[test]
    fn typo_in_a_key_and_wrong_type_are_reported() {
        let (c, problems) = Config::parse_lenient("fpss = 30\nfps = \"fast\"\nmic_boost_percent = 150\n");
        assert_eq!(c.fps, 60);
        assert_eq!(c.mic_boost_percent, 150);
        assert_eq!(problems.len(), 2);
        assert!(problems.iter().any(|p| p.contains("fpss")));
        assert!(problems.iter().any(|p| p.contains("`fps` has an invalid")));
    }

    #[test]
    fn valid_file_has_no_problems_and_broken_syntax_uses_defaults() {
        let text = toml::to_string_pretty(&Config { fps: 30, ..Config::default() }).unwrap();
        let (c, problems) = Config::parse_lenient(&text);
        assert!(problems.is_empty());
        assert_eq!(c.fps, 30);
        let (c, problems) = Config::parse_lenient("fps = = 30");
        assert_eq!(c, Config::default());
        assert_eq!(problems.len(), 1);
        let (c, problems) = Config::parse_lenient("");
        assert_eq!(c, Config::default());
        assert!(problems.is_empty());
    }

    #[test]
    fn priority_dropdowns_cover_every_choice_with_distinct_labels() {
        let cpu: Vec<_> = CpuPriority::ALL.iter().map(|p| p.label()).collect();
        let gpu: Vec<_> = GpuPriority::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(cpu.len(), 5);
        assert_eq!(gpu.len(), 5);
        assert_ne!(cpu[0], cpu[1]);
        assert_ne!(gpu[0], gpu[1]);
        // The entry marked "(default)" is the real default.
        assert!(Config::default().cpu_priority.label().contains("default"));
        assert!(Config::default().gpu_priority.label().contains("default"));
    }
}
