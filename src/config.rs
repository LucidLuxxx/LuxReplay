//! The settings, in `%APPDATA%\LuxReplay\settings.json`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub type Values = Map<String, Value>;

/// Containers the replay buffer can write without encoding anything again.
pub const CONTAINERS: [&str; 4] = ["mp4", "mkv", "mov", "ts"];

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Config {
    pub replay_seconds: u32,
    /// The replay is shorter than that if it would need more memory.
    pub max_memory_mb: u32,
    /// Instead, as much as this PC can spare; see `memory_mb`.
    pub max_memory_auto: bool,
    pub save_dir: String,
    pub file_prefix: String,
    pub container: String,
    pub hotkey: Hotkey,
    pub pause_hotkey: Hotkey,

    /// Windows' name for the monitor; empty for the main one.
    pub monitor: String,
    pub cursor: bool,
    /// Capture an HDR monitor as if it were a normal one: an option of OBS's monitor capture.
    pub force_sdr: bool,
    pub fps: u32,
    /// Height of the video, 0 for the monitor's.
    pub height: u32,
    pub color: Color,
    pub full_range: bool,

    /// libobs' name for it; empty until one has been chosen.
    pub video_encoder: String,
    pub audio_encoder: String,
    /// What differs from libobs' defaults, for every encoder that was used, so that trying another one loses nothing.
    pub encoder_settings: BTreeMap<String, Values>,

    pub desktop_audio: bool,
    pub desktop_device: String,
    pub mic: bool,
    pub mic_device: String,
    pub mic_volume_percent: u32,
    pub mic_own_track: bool,

    pub start_minimized: bool,
    /// See update.rs.
    pub auto_update: bool,
    pub sounds: bool,
    /// The tour for new users was finished or skipped.
    pub tour_seen: bool,

    pub overlay_hotkey: Hotkey,
    pub overlay_corner: Corner,
    /// The figures are averages over this many seconds.
    pub overlay_live_seconds: u32,
    /// The 1 % and 0.1 % lows need more frames than that, and so does comparing two settings.
    pub overlay_seconds: u32,
    /// Measure with admin rights; see overlay/mod.rs.
    pub overlay_admin: bool,
    pub overlay_gpu: bool,
    pub overlay_cpu: bool,
    pub overlay_recording: bool,
    /// Warn about micro stutters, and go on with it while the overlay is hidden.
    pub stutter_warning: bool,
    pub stutter_hidden: bool,
    /// How long Test My Game measures, without and again with recording.
    pub test_seconds: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Color {
    #[serde(alias = "NV12")]
    Nv12,
    I444,
    P010,
    /// HDR, 10 bits.
    #[serde(alias = "HDR")]
    Hdr,
}

impl Color {
    pub const ALL: [Color; 4] = [Color::Nv12, Color::I444, Color::P010, Color::Hdr];

    pub fn label(self) -> &'static str {
        match self {
            Color::Nv12 => "NV12 (8-bit, 4:2:0)",
            Color::I444 => "I444 (8-bit, 4:4:4)",
            Color::P010 => "P010 (10-bit, 4:2:0)",
            Color::Hdr => "P010 HDR (Rec. 2100 PQ)",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Hotkey {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Virtual key code, 0 for none.
    pub key: u32,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            replay_seconds: 60,
            max_memory_mb: 2048,
            max_memory_auto: true,
            save_dir: videos().join("LuxReplay").display().to_string(),
            file_prefix: "Replay".into(),
            container: "mp4".into(),
            hotkey: Hotkey { ctrl: true, shift: true, alt: false, key: 0x79 }, // F10
            pause_hotkey: Hotkey { ctrl: true, shift: true, alt: false, key: 0x78 }, // F9
            monitor: String::new(),
            cursor: true,
            force_sdr: false,
            fps: 60,
            height: 0,
            color: Color::Nv12,
            full_range: false,
            video_encoder: String::new(),
            audio_encoder: "ffmpeg_aac".into(),
            encoder_settings: BTreeMap::new(),
            desktop_audio: true,
            desktop_device: "default".into(),
            mic: false,
            mic_device: "default".into(),
            mic_volume_percent: 100,
            mic_own_track: false,
            start_minimized: false,
            auto_update: false,
            sounds: true,
            tour_seen: false,
            overlay_hotkey: Hotkey { ctrl: true, shift: true, alt: false, key: 0x76 }, // F7
            overlay_corner: Corner::TopLeft,
            overlay_live_seconds: 5,
            overlay_seconds: 30,
            overlay_admin: true,
            overlay_gpu: true,
            overlay_cpu: true,
            overlay_recording: true,
            stutter_warning: true,
            stutter_hidden: false,
            test_seconds: 30,
        }
    }
}

fn videos() -> PathBuf {
    known(&windows::Win32::UI::Shell::FOLDERID_Videos, "Videos")
}

pub fn documents() -> PathBuf {
    known(&windows::Win32::UI::Shell::FOLDERID_Documents, "Documents")
}

/// One of the user's folders, which may have been moved elsewhere.
fn known(id: &windows::core::GUID, usual: &str) -> PathBuf {
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) {
            let path = p.to_string();
            CoTaskMemFree(Some(p.0 as _));
            if let Ok(path) = path {
                return path.into();
            }
        }
    }
    std::env::var("USERPROFILE").map(|p| PathBuf::from(p).join(usual)).unwrap_or_else(|_| ".".into())
}

pub fn dir() -> PathBuf {
    std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| ".".into()).join("LuxReplay")
}

fn path() -> PathBuf {
    dir().join("settings.json")
}

impl Config {
    pub fn load() -> Config {
        let mut c = std::fs::read_to_string(path()).ok().and_then(|t| Config::parse(&t)).unwrap_or_default();
        c.sanitize();
        c
    }

    /// A value that makes no sense costs only that one setting.
    fn parse(text: &str) -> Option<Config> {
        let given: Values = serde_json::from_str(text).ok()?;
        // Before there was an automatic limit, another number than the usual one was the user's choice.
        let chosen = !given.contains_key("max_memory_auto") && given.get("max_memory_mb").is_some_and(|m| *m != 2048);
        let mut c = Config::default().with(given).0;
        c.max_memory_auto &= !chosen;
        Some(c)
    }

    /// With these values in it, and the names of those that made no sense.
    pub fn with(&self, given: Values) -> (Config, Vec<String>) {
        let (mut config, mut wrong) = (self.clone(), Vec::new());
        for (key, value) in given {
            let mut all = serde_json::to_value(&config).unwrap_or_default();
            all[&key] = value;
            match serde_json::from_value(all) {
                Ok(c) => config = c,
                Err(_) => wrong.push(key),
            }
        }
        (config, wrong)
    }

    pub fn save(&self) -> Result<(), String> {
        let write = || {
            std::fs::create_dir_all(dir())?;
            let tmp = path().with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
            std::fs::rename(tmp, path())
        };
        write().map_err(|e| format!("The settings could not be saved: {e}"))
    }

    pub fn sanitize(&mut self) {
        let d = Config::default();
        self.replay_seconds = self.replay_seconds.clamp(5, 3600);
        self.max_memory_mb = self.max_memory_mb.clamp(64, 65536);
        self.overlay_live_seconds = self.overlay_live_seconds.clamp(1, 60);
        self.overlay_seconds = self.overlay_seconds.clamp(5, 300).max(self.overlay_live_seconds);
        self.test_seconds = self.test_seconds.clamp(10, 300);
        self.fps = self.fps.clamp(1, 240);
        self.mic_volume_percent = self.mic_volume_percent.min(1000);
        if self.height != 0 {
            self.height = self.height.clamp(144, 8640) & !1;
        }
        if !CONTAINERS.contains(&self.container.as_str()) {
            self.container = d.container;
        }
        if self.save_dir.trim().is_empty() {
            self.save_dir = d.save_dir;
        }
        // libobs puts these into a file name and would take % for a placeholder.
        self.file_prefix.retain(|c| !r#"\/:*?"<>|%"#.contains(c) && !c.is_control());
    }

    /// The most memory the replay may take. It only takes what it needs, so a high limit costs nothing by itself.
    pub fn memory_mb(&self) -> u32 {
        if self.max_memory_auto { automatic_memory(crate::hardware::memory_mb()) } else { self.max_memory_mb }
    }

    /// Whether the recorder has to start anew for the other settings.
    pub fn records_like(&self, other: &Config) -> bool {
        let d = Config::default();
        let only_recording = |c: &Config| Config {
            hotkey: d.hotkey,
            pause_hotkey: d.pause_hotkey,
            start_minimized: d.start_minimized,
            auto_update: d.auto_update,
            sounds: d.sounds,
            tour_seen: d.tour_seen,
            overlay_hotkey: d.overlay_hotkey,
            overlay_corner: d.overlay_corner,
            overlay_live_seconds: d.overlay_live_seconds,
            overlay_seconds: d.overlay_seconds,
            overlay_admin: d.overlay_admin,
            overlay_gpu: d.overlay_gpu,
            overlay_cpu: d.overlay_cpu,
            overlay_recording: d.overlay_recording,
            stutter_warning: d.stutter_warning,
            stutter_hidden: d.stutter_hidden,
            test_seconds: d.test_seconds,
            ..c.clone()
        };
        only_recording(self) == only_recording(other)
    }

    /// The settings of an encoder. One that is used for the first time gets what suits recordings; libobs' own defaults
    /// are meant for streaming.
    pub fn settings_of(&mut self, encoder: &str) -> &mut Values {
        self.encoder_settings.entry(encoder.into()).or_insert_with(|| for_recording(encoder))
    }
}

/// A quarter of the PC's memory: the game and Windows need the rest.
fn automatic_memory(all_mb: u64) -> u32 {
    (all_mb / 4).clamp(512, 16384) as u32
}

pub fn downloads() -> PathBuf {
    known(&windows::Win32::UI::Shell::FOLDERID_Downloads, "Downloads")
}

/// Constant quality instead of 2500 Kbps, and a keyframe every two seconds: a replay starts at one, so with OBS's
/// automatic distance it can be many seconds longer than asked for.
pub fn for_recording(encoder: &str) -> Values {
    let v = match encoder {
        e if e.contains("nvenc") => json!({ "rate_control": "CQP", "cqp": 20, "keyint_sec": 2, "lookahead": false }),
        e if e.contains("amf") => json!({ "rate_control": "CQP", "cqp": 20, "keyint_sec": 2 }),
        "obs_qsv11_av1" | "obs_qsv11_v2" | "obs_qsv11_hevc" => json!({ "rate_control": "CQP", "cqp": 20, "keyint_sec": 2 }),
        "obs_x264" => json!({ "rate_control": "CRF", "crf": 20, "keyint_sec": 2 }),
        "ffmpeg_svt_av1" | "ffmpeg_aom_av1" => json!({ "rate_control": "CQP", "cqp": 30, "keyint_sec": 2 }),
        "ffmpeg_aac" | "ffmpeg_opus" | "CoreAudio_AAC" => json!({ "bitrate": 192 }),
        _ => json!({}),
    };
    v.as_object().cloned().unwrap_or_default()
}

/// Why these can't be used together, if they can't.
pub fn clash(c: &Config, video: &str, audio: &str) -> Option<String> {
    let ten_bits = matches!(c.color, Color::P010 | Color::Hdr);
    if ten_bits && video == "h264" {
        return Some("H.264 can't be recorded with 10 bits. Choose an HEVC or AV1 encoder, or an 8-bit color format.".into());
    }
    let fits = match c.container.as_str() {
        "ts" => video != "av1" && matches!(audio, "aac" | "opus"),
        "mov" => video != "av1" && !matches!(audio, "opus" | "flac"),
        _ => true,
    };
    (!fits).then(|| format!("{} files can't hold this combination of encoders. MKV takes everything.", c.container.to_uppercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_recorded_starts_a_new_replay() {
        let a = Config::default();
        let other = Hotkey { key: 65, ..Default::default() };
        assert!(Config { hotkey: other, pause_hotkey: other, overlay_live_seconds: 3, sounds: false, tour_seen: true, auto_update: true, ..a.clone() }.records_like(&a));
        assert!(!Config { force_sdr: true, ..a.clone() }.records_like(&a));
        assert!(!Config { replay_seconds: 90, ..a.clone() }.records_like(&a));
    }

    #[test]
    fn a_broken_value_costs_only_that_setting() {
        let c = Config::parse(r#"{"fps": "many", "replay_seconds": 90, "unknown": 1, "hotkey": {"key": 65}}"#).unwrap();
        assert_eq!((c.fps, c.replay_seconds, c.hotkey), (60, 90, Hotkey { key: 65, ..Default::default() }));
        assert!(Config::parse("not json").is_none());
    }

    #[test]
    fn the_memory_limit_is_automatic_unless_one_was_chosen() {
        assert_eq!([2000, 16384, 32700, 131072].map(automatic_memory), [512, 4096, 8175, 16384]);
        let auto = |t: &str| Config::parse(t).unwrap().max_memory_auto;
        assert!(auto("{}") && auto(r#"{"max_memory_mb": 2048}"#) && auto(r#"{"max_memory_mb": 6000, "max_memory_auto": true}"#));
        assert!(!auto(r#"{"max_memory_mb": 6000}"#));
        assert_eq!(Config { max_memory_auto: false, max_memory_mb: 700, ..Default::default() }.memory_mb(), 700);
    }

    #[test]
    fn settings_survive_saving() {
        let mut c = Config { color: Color::Hdr, monitor: r"\\?\DISPLAY#X".into(), ..Default::default() };
        c.settings_of("obs_nvenc_h264_tex").insert("lookahead".into(), true.into());
        assert_eq!(Config::parse(&serde_json::to_string(&c).unwrap()).unwrap(), c);
    }

    #[test]
    fn nonsense_is_put_right() {
        let mut c = Config { replay_seconds: 0, height: 1081, container: "exe".into(), file_prefix: "a/b%CCYY:".into(), save_dir: " ".into(), ..Default::default() };
        c.sanitize();
        assert_eq!((c.replay_seconds, c.height, c.container.as_str(), c.file_prefix.as_str()), (5, 1080, "mp4", "abCCYY"));
        assert!(!c.save_dir.trim().is_empty());
    }
}
