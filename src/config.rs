//! Settings: stored as TOML in %APPDATA%\LuxReplay\config.toml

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

    fn target_height(self) -> Option<u32> {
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

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Low,
    Medium,
    High,
    Ultra,
}

impl Quality {
    pub const ALL: [Quality; 4] = [Quality::Low, Quality::Medium, Quality::High, Quality::Ultra];

    pub fn label(self) -> &'static str {
        match self {
            Quality::Low => "Low (smallest files)",
            Quality::Medium => "Medium",
            Quality::High => "High",
            Quality::Ultra => "Ultra (largest files)",
        }
    }

    /// Bits per pixel per frame fed to the encoder. 1080p60 works out to roughly
    /// 8 / 15 / 25 / 40 Mbps.
    fn bits_per_pixel(self) -> f64 {
        match self {
            Quality::Low => 0.065,
            Quality::Medium => 0.12,
            Quality::High => 0.20,
            Quality::Ultra => 0.32,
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
    pub quality: Quality,
    /// How much gameplay a save keeps, in seconds (5..=300).
    pub replay_seconds: u32,
    /// e.g. "Ctrl+Shift+F10"
    pub hotkey: String,
    /// Optional hotkey that pauses and resumes recording. Empty = none.
    pub pause_hotkey: String,
    pub save_dir: String,
    /// 0 = primary monitor, otherwise the monitor number shown in Settings (1, 2, 3, ... in
    /// Windows' display order). A number that no longer exists falls back to the primary monitor.
    pub monitor: u32,
    pub capture_audio: bool,
    /// Mix the default microphone into the same audio track (needs capture_audio).
    pub capture_mic: bool,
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
}

pub const MIN_SECONDS: u32 = 5;
pub const MAX_SECONDS: u32 = 300;
pub const FPS_CHOICES: [u32; 3] = [30, 60, 120];
pub const AUDIO_BITRATE: u32 = 128_000;
pub const MAX_MIC_BOOST: u32 = 400;

impl Default for Config {
    fn default() -> Self {
        Config {
            resolution: Resolution::Native,
            fps: 60,
            quality: Quality::High,
            replay_seconds: 60,
            hotkey: "Ctrl+Shift+F10".to_string(),
            pause_hotkey: String::new(),
            save_dir: default_save_dir(),
            monitor: 0,
            capture_audio: true,
            capture_mic: true,
            capture_cursor: false,
            notify_sound: true,
            hdr_to_sdr: true,
            hdr_paper_white_nits: 0,
            debug_log: false,
            mic_boost_percent: 100,
            cpu_priority: CpuPriority::Normal,
            gpu_priority: GpuPriority::Normal,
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
    match std::env::var("USERPROFILE") {
        Ok(p) => format!("{}\\Videos\\LuxReplay", p),
        Err(_) => "LuxReplay".to_string(),
    }
}

pub fn config_dir() -> PathBuf {
    match std::env::var("APPDATA") {
        Ok(p) => PathBuf::from(p).join("LuxReplay"),
        Err(_) => PathBuf::from("."),
    }
}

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
        let Ok(user) = text.parse::<toml::Table>() else {
            return (Config::default(), vec!["the file is not valid TOML, so all defaults are used".into()]);
        };
        let mut merged = toml::to_string(&Config::default())
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .unwrap_or_default();
        let mut problems = Vec::new();
        for (key, value) in user {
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
        let cfg = toml::Value::Table(merged).try_into::<Config>().unwrap_or_default();
        (cfg, problems)
    }

    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(config_dir())?;
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(config_path(), text)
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
        self.pause_hotkey = self.pause_hotkey.trim().to_string();
        if self.pause_hotkey.eq_ignore_ascii_case(self.hotkey.trim()) {
            self.pause_hotkey.clear(); // one key combination can't do two things
        }
        if self.hotkey.trim().is_empty() {
            self.hotkey = Config::default().hotkey;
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

    pub fn video_bitrate(&self, w: u32, h: u32) -> u32 {
        let bps = w as f64 * h as f64 * self.fps as f64 * self.quality.bits_per_pixel();
        (bps as u32).clamp(2_000_000, 100_000_000)
    }

    /// Rough RAM needed to hold the replay buffer, in MB.
    pub fn est_ram_mb(&self, w: u32, h: u32) -> u32 {
        let video = self.video_bitrate(w, h) as f64;
        let audio = if self.capture_audio { AUDIO_BITRATE as f64 } else { 0.0 };
        ((video + audio) * (self.replay_seconds as f64 + 2.0) / 8.0 / 1_048_576.0).ceil() as u32
    }

    /// Does switching from `old` to `self` require rebuilding the capture pipeline?
    /// (Hotkey, save folder, length and sound can change live.)
    pub fn needs_restart(&self, old: &Config) -> bool {
        self.resolution != old.resolution
            || self.fps != old.fps
            || self.quality != old.quality
            || self.monitor != old.monitor
            || self.capture_audio != old.capture_audio
            || self.capture_mic != old.capture_mic
            || self.capture_cursor != old.capture_cursor
            || self.hdr_to_sdr != old.hdr_to_sdr
            || self.hdr_paper_white_nits != old.hdr_paper_white_nits
            || self.gpu_priority != old.gpu_priority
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
        let c = Config::default();
        assert!(c.pause_hotkey.is_empty());
        let old: Config = toml::from_str("hotkey = \"Alt+F9\"\n").unwrap();
        assert!(old.pause_hotkey.is_empty());
        let mut same = Config { hotkey: "Alt+F9".into(), pause_hotkey: " alt+f9 ".into(), ..Config::default() };
        same.sanitize();
        assert!(same.pause_hotkey.is_empty());
        let mut ok = Config { pause_hotkey: " Ctrl+Shift+F11 ".into(), ..Config::default() };
        ok.sanitize();
        assert_eq!(ok.pause_hotkey, "Ctrl+Shift+F11");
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
    fn bitrate_presets_are_sane() {
        let mut c = Config::default();
        c.fps = 60;
        c.quality = Quality::Low;
        let low = c.video_bitrate(1920, 1080);
        c.quality = Quality::Ultra;
        let ultra = c.video_bitrate(1920, 1080);
        assert!((7_000_000..9_500_000).contains(&low), "{low}");
        assert!((38_000_000..42_000_000).contains(&ultra), "{ultra}");
        assert_eq!(c.video_bitrate(7680, 4320), 100_000_000); // capped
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
        b.quality = Quality::Ultra;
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
