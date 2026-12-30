//! Which settings changed, and did the change really arrive? Everything is compared with what the
//! running recorder, the encoder and Windows report back, not with what was asked for.

use super::link::{Change, Check, Rates, Rec, Verdict};
use crate::config::{Config, CpuPriority, GpuPriority};
use crate::encopts::{fields, AudioEncoder, EncoderSettings};
use crate::pipeline::Running;
use crate::util::fmt_mmss;
use Verdict::{Note, Ok as Good, Problem};

/// (key in config.toml, name in the Settings window)
const NAMES: [(&str, &str); 39] = [
    ("resolution", "Resolution"),
    ("fps", "Frame rate"),
    ("record_format", "Recording format"),
    ("video_encoder", "Video encoder"),
    ("audio_encoder", "Audio encoder"),
    ("audio_bitrate_kbps", "Audio bitrate"),
    ("rate_control", "Rate control"),
    ("bitrate_kbps", "Bitrate"),
    ("max_bitrate_kbps", "Maximum bitrate"),
    ("cqp", "Constant QP"),
    ("target_quality", "Target quality"),
    ("keyint_sec", "Keyframe interval"),
    ("preset", "Preset"),
    ("tuning", "Tuning"),
    ("multipass", "Multipass mode"),
    ("profile", "Profile"),
    ("lookahead", "Look-ahead"),
    ("adaptive_quantization", "Adaptive quantization"),
    ("b_frames", "B-frames"),
    ("custom_encoder_options", "Custom options"),
    ("auto_memory", "Automatic memory limit"),
    ("max_memory_mb", "Memory limit"),
    ("file_prefix", "File name prefix"),
    ("replay_seconds", "Replay length"),
    ("hotkey", "Save hotkey"),
    ("pause_hotkey", "Pause hotkey"),
    ("debug_open_hotkey", "Open debug terminal hotkey"),
    ("debug_toggle_hotkey", "Start / stop logging hotkey"),
    ("save_dir", "Save folder"),
    ("monitor", "Monitor"),
    ("capture_audio", "Desktop sound"),
    ("capture_mic", "Microphone"),
    ("separate_mic_track", "Mic on its own track"),
    ("capture_cursor", "Mouse cursor"),
    ("notify_sound", "Beep"),
    ("hdr_to_sdr", "HDR to SDR"),
    ("hdr_paper_white_nits", "HDR white level"),
    ("debug_log", "Log file"),
    ("mic_boost_percent", "Mic level"),
];
const MORE_NAMES: [(&str, &str); 3] = [("cpu_priority", "CPU priority"), ("gpu_priority", "GPU priority"), ("show_tips", "Tips")];

fn name(key: &str) -> &str {
    NAMES.iter().chain(&MORE_NAMES).find(|(k, _)| *k == key).map_or(key, |(_, n)| n)
}

fn table(c: &Config) -> toml::Table {
    toml::Table::try_from(c).unwrap_or_default()
}

/// The keys of all settings that differ, in the order of config.toml.
pub fn changed_keys(old: &Config, new: &Config) -> Vec<String> {
    let (old, new) = (table(old), table(new));
    new.into_iter().filter(|(k, v)| old.get(k) != Some(v)).map(|(k, _)| k).collect()
}

/// The value as the Settings window shows it.
fn value(c: &Config, key: &str) -> String {
    let choice = |list: &[crate::encopts::Choice], v: &str| list.iter().find(|x| x.0 == v).map_or(v, |x| x.1).to_string();
    let e = c.video_encoder;
    match key {
        "resolution" => c.resolution.label().into(),
        "fps" => format!("{} fps", c.fps),
        "record_format" => c.record_format.label().into(),
        "video_encoder" => e.label().into(),
        "audio_encoder" => c.audio_encoder.label().into(),
        "audio_bitrate_kbps" => format!("{} Kbps", c.audio_bitrate_kbps),
        "rate_control" => c.rate_control.label().into(),
        "bitrate_kbps" => format!("{} Kbps", c.bitrate_kbps),
        "max_bitrate_kbps" => format!("{} Kbps", c.max_bitrate_kbps),
        "keyint_sec" if c.keyint_sec == 0 => "auto".into(),
        "keyint_sec" => format!("{} s", c.keyint_sec),
        "preset" => choice(e.presets(), &c.preset),
        "tuning" => choice(e.tunings(), &c.tuning),
        "multipass" => choice(crate::encopts::MULTIPASS, &c.multipass),
        "profile" => choice(e.profiles(), &c.profile),
        "max_memory_mb" => format!("{} MB", c.max_memory_mb),
        "replay_seconds" => fmt_mmss(c.replay_seconds),
        "monitor" if c.monitor == 0 => "primary".into(),
        "mic_boost_percent" => format!("{} %", c.mic_boost_percent),
        "cpu_priority" => c.cpu_priority.label().into(),
        "gpu_priority" => c.gpu_priority.label().into(),
        _ => match table(c).get(key) {
            Some(toml::Value::Boolean(on)) => if *on { "on" } else { "off" }.into(),
            Some(toml::Value::String(s)) if s.is_empty() => "none".into(),
            Some(toml::Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => String::new(),
        },
    }
}

pub fn describe(keys: &[String], old: &Config, new: &Config) -> Vec<Change> {
    keys.iter().map(|k| Change { setting: name(k).into(), from: value(old, k), to: value(new, k) }).collect()
}

/// The recorder as it is right now.
pub struct State<'a> {
    pub paused: bool,
    pub error: Option<&'a str>,
    pub recording: Option<(&'a Running, &'a Rec)>,
    /// Measured over the last second.
    pub rates: Option<Rates>,
    /// Keys (in config.toml) of the hotkeys Windows didn't accept.
    pub refused_hotkeys: &'a [&'static str],
    /// As reported by Windows.
    pub cpu_priority: Option<CpuPriority>,
    pub gpu_priority: Option<GpuPriority>,
}

/// One line per changed setting, and one about whether recording as a whole works.
pub fn check(keys: &[String], cfg: &Config, st: &State) -> Vec<Check> {
    let mut out: Vec<Check> = keys
        .iter()
        .map(|k| {
            let (verdict, detail) = check_one(k, cfg, st);
            Check { setting: name(k).into(), verdict, detail }
        })
        .collect();
    let (verdict, detail) = recording(cfg, st);
    out.push(Check { setting: "Recording".into(), verdict, detail });
    out
}

type Answer = (Verdict, String);

fn say(verdict: Verdict, detail: impl Into<String>) -> Answer {
    (verdict, detail.into())
}

/// Does the recorder as a whole work?
fn recording(cfg: &Config, st: &State) -> Answer {
    if st.paused {
        return say(Note, "paused, so nothing is recorded. Changes are used once you resume.");
    }
    if let Some(e) = st.error {
        return say(Problem, format!("not running: {e}"));
    }
    let Some((_, rec)) = st.recording else { return say(Problem, "not running") };
    let Some(r) = st.rates else { return say(Note, "running, but too short to measure") };
    if r.encoded < 1.0 {
        return say(Problem, "the encoder isn't producing any frames");
    }
    let measured = format!("{:.1} of {} fps encoded, {:.1} Mbps, {:.1} s in the replay buffer", r.encoded, cfg.fps, r.kbps / 1000.0, rec.buffered_secs);
    if r.skipped >= 1.0 || r.dropped >= 1.0 || r.encoded < cfg.fps as f64 * 0.9 {
        return say(Problem, format!("can't keep up: {measured}, {:.1} frames lost per second", r.skipped + r.dropped));
    }
    say(Good, measured)
}

fn check_one(key: &str, cfg: &Config, st: &State) -> Answer {
    // Settings that have nothing to do with a running recording.
    match key {
        "cpu_priority" => return priority(st.cpu_priority.map(|p| (p == cfg.cpu_priority, p.label()))),
        "hotkey" | "pause_hotkey" | "debug_open_hotkey" | "debug_toggle_hotkey" => {
            let keys = value(cfg, key);
            return if keys == "none" { say(Good, "removed") } else { hotkey(&keys, !st.refused_hotkeys.contains(&key)) };
        }
        "save_dir" => return save_dir(&cfg.save_dir),
        "file_prefix" => {
            let next = crate::util::local_now().file_stem(&cfg.file_prefix);
            return say(Good, format!("a clip saved now would be called \"{next}.{}\"", cfg.record_format.extension()));
        }
        "record_format" => return say(Good, "used for the next clip you save; the replay buffer is kept if the encoders stay the same"),
        "notify_sound" => return say(Good, "used from the next clip on"),
        "show_tips" => return say(Good, "only concerns the Settings window"),
        "debug_log" => return say(Note, "restart LuxReplay to switch the log file on or off"),
        _ => {}
    }
    let Some((run, rec)) = st.recording else {
        return if st.paused { say(Note, "will be used when you resume recording") } else { say(Problem, "saved, but recording isn't running") };
    };
    match key {
        "gpu_priority" => priority(st.gpu_priority.map(|p| (p == cfg.gpu_priority, p.label()))),
        "resolution" | "monitor" => {
            let want = cfg.output_size(run.native.0, run.native.1);
            let text = format!("capturing {}x{}, recording {}x{}", run.native.0, run.native.1, run.size.0, run.size.1);
            say(if run.size == want && run.cfg.monitor == cfg.monitor { Good } else { Problem }, text)
        }
        "fps" => {
            let measured = st.rates.map_or(String::new(), |r| format!(", {:.1} fps measured", r.encoded));
            let slow = st.rates.is_some_and(|r| r.encoded < cfg.fps as f64 * 0.9);
            let verdict = if rec.fps == cfg.fps && !slow { Good } else { Problem };
            say(verdict, format!("the encoder runs at {} fps{measured}", rec.fps))
        }
        "replay_seconds" | "auto_memory" | "max_memory_mb" => {
            let plan = cfg.memory_plan(run.size, crate::system::ram_mb());
            let text = format!("up to {} of footage in at most {} MB for video", fmt_mmss(cfg.replay_seconds), rec.video_limit / 1_048_576);
            if rec.replay_secs != cfg.replay_seconds {
                say(Problem, format!("the replay buffer still keeps {}", fmt_mmss(rec.replay_secs)))
            } else if plan.covers_secs < cfg.replay_seconds {
                say(Note, format!("{text}. In busy scenes only about {} fit", fmt_mmss(plan.covers_secs)))
            } else {
                say(Good, text)
            }
        }
        "capture_audio" => match (cfg.capture_audio, rec.audio, rec.audio_ok) {
            (true, true, true) => say(Good, format!("sound is being captured, {}", level(rec.desktop_peak))),
            (true, ..) => say(Problem, "sound capture isn't delivering. Check your default playback device"),
            (false, false, _) => say(Good, "off, clips have no sound"),
            _ => say(Problem, "sound is still being captured"),
        },
        "capture_mic" | "mic_boost_percent" if !cfg.capture_audio || !cfg.capture_mic => {
            if rec.mic { say(Problem, "the microphone is still being captured") } else { say(Good, "saved; the microphone isn't recorded") }
        }
        "capture_mic" if rec.mic && rec.mic_ok => say(Good, format!("the microphone is being captured, {}", level(rec.mic_peak))),
        "capture_mic" => say(Problem, "the microphone isn't delivering. Check Windows Settings > Privacy & security > Microphone"),
        "mic_boost_percent" if run.cfg.mic_boost_percent != cfg.mic_boost_percent => say(Problem, "the old level is still in use"),
        "mic_boost_percent" => {
            let loud = rec.mic_peak * cfg.mic_boost_percent as f32 / 100.0;
            say(Good, format!("in use. The microphone delivers {}, in clips {}", level(rec.mic_peak), level(loud.min(1.0))))
        }
        "separate_mic_track" => {
            let tracks = if cfg.mic_on_own_track() { "two audio tracks" } else { "one audio track" };
            if cfg.separate_mic_track && !cfg.mic_on_own_track() {
                say(Note, "clips have one audio track: a second needs the microphone switched on and a format that can hold it")
            } else if run.cfg.mic_on_own_track() == cfg.mic_on_own_track() {
                say(Good, format!("clips have {tracks}"))
            } else {
                say(Problem, format!("clips should have {tracks}, but don't yet"))
            }
        }
        "audio_encoder" | "audio_bitrate_kbps" if !cfg.capture_audio => say(Note, "not used while sound is off"),
        "audio_bitrate_kbps" if !cfg.audio_encoder.has_bitrate() => say(Note, format!("not used: {} is lossless", cfg.audio_encoder.label())),
        "audio_encoder" | "audio_bitrate_kbps" => {
            let same = |a: AudioEncoder, b: AudioEncoder| a == b && run.cfg.audio_bitrate_kbps == cfg.audio_bitrate_kbps;
            if same(run.cfg.audio_encoder, cfg.audio_encoder) && rec.audio_ok {
                say(Good, format!("{} is running", cfg.audio_encoder.label()))
            } else {
                say(Problem, "the audio encoder isn't running with this setting")
            }
        }
        "capture_cursor" if run.cfg.capture_cursor == cfg.capture_cursor => say(Good, "capture was restarted with it"),
        "hdr_to_sdr" | "hdr_paper_white_nits" => match (run.hdr, cfg.hdr_to_sdr, run.tone_mapped) {
            (false, ..) => say(Note, "no effect right now: the monitor isn't in HDR mode"),
            (true, true, true) => say(Good, "HDR is being converted to SDR"),
            (true, true, false) => say(Problem, "the conversion could not be started, clips will look washed out"),
            (true, false, _) => say(Note, "off while the monitor is in HDR mode: clips may look washed out"),
        },
        _ => encoder(key, cfg, run),
    }
}

/// The video encoder's own settings: compare with what it was really opened with.
fn encoder(key: &str, cfg: &Config, run: &Running) -> Answer {
    let mut real = cfg.clone();
    real.set_encoder_settings(run.used.clone());
    let want: EncoderSettings = cfg.encoder_settings();
    if key == "video_encoder" {
        return if run.used.encoder == cfg.video_encoder {
            say(Good, format!("{} is running", run.encoder_name))
        } else {
            say(Problem, format!("it did not start, recording with {} instead", run.encoder_name))
        };
    }
    let f = fields(cfg.video_encoder, cfg.rate_control);
    let applies = match key {
        "bitrate_kbps" => f.bitrate,
        "max_bitrate_kbps" => f.max_bitrate,
        "cqp" => f.cqp,
        "target_quality" => f.target_quality,
        "tuning" => f.tuning,
        "multipass" => f.multipass,
        "profile" => f.profile,
        "lookahead" => f.lookahead,
        "adaptive_quantization" => f.adaptive_quantization,
        "b_frames" => f.b_frames,
        _ => true,
    };
    if !applies {
        return say(Note, format!("not used by {} with {}", cfg.video_encoder.label(), cfg.rate_control.label()));
    }
    let (got, wanted) = (value(&real, key), value(cfg, key));
    if table(&real).get(key) != table(cfg).get(key) {
        return say(Problem, format!("the encoder refused your settings and runs with {got} instead of {wanted}"));
    }
    if key == "b_frames" && want.effective_b_frames() != want.b_frames {
        return say(Note, format!("{} are used with this tuning / profile", want.effective_b_frames()));
    }
    say(Good, format!("the encoder accepted {wanted}"))
}

fn priority(reported: Option<(bool, &str)>) -> Answer {
    match reported {
        Some((true, now)) => say(Good, format!("Windows reports {now}")),
        Some((false, now)) => say(Problem, format!("Windows didn't allow it and reports {now}")),
        None => say(Note, "set, but Windows doesn't say what is in force"),
    }
}

fn hotkey(keys: &str, ok: bool) -> Answer {
    if ok { say(Good, format!("{keys} is registered with Windows")) } else { say(Problem, format!("{keys} is used by another program")) }
}

fn save_dir(dir: &str) -> Answer {
    match std::fs::metadata(dir) {
        Ok(m) if m.is_dir() && !m.permissions().readonly() => say(Good, "the folder exists"),
        Ok(m) if m.is_dir() => say(Note, "the folder exists, but is marked read-only"),
        Ok(_) => say(Problem, "this is a file, not a folder"),
        Err(_) => say(Note, "the folder doesn't exist yet and is created with the first clip"),
    }
}

/// "peak -12 dB"
pub fn level(peak: f32) -> String {
    if peak < 0.0001 { "silent right now".into() } else { format!("peak {:.0} dB", 20.0 * peak.log10()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encopts::{RateControl, VideoEncoderKind};

    fn running(cfg: &Config) -> Running {
        Running {
            cfg: cfg.clone(),
            native: (2560, 1440),
            size: cfg.output_size(2560, 1440),
            used: cfg.encoder_settings(),
            encoder_name: cfg.video_encoder.label().into(),
            gpu: "GPU".into(),
            hdr: false,
            tone_mapped: false,
        }
    }

    fn rec(cfg: &Config) -> Rec {
        Rec { fps: cfg.fps, replay_secs: cfg.replay_seconds, audio: true, audio_ok: true, desktop_peak: 0.25, buffered_secs: 3.0, ..Rec::default() }
    }

    fn rates(encoded: f64) -> Option<Rates> {
        Some(Rates { arrived: 60.0, dropped: 0.0, repeated: 0.0, skipped: 0.0, encoded, kbps: 20_000.0, encode_ms: Some(1.0) })
    }

    fn state<'a>(run: &'a Running, rec: &'a Rec) -> State<'a> {
        State {
            paused: false,
            error: None,
            recording: Some((run, rec)),
            rates: rates(60.0),
            refused_hotkeys: &[],
            cpu_priority: Some(CpuPriority::Normal),
            gpu_priority: Some(GpuPriority::Normal),
        }
    }

    #[test]
    fn every_setting_has_a_name() {
        let t = table(&Config::default());
        for key in t.keys() {
            assert_ne!(name(key), key, "{key} is missing in NAMES");
        }
        assert_eq!(t.len(), NAMES.len() + MORE_NAMES.len());
    }

    #[test]
    fn a_config_that_runs_as_asked_has_no_problems() {
        let cfg = Config::default();
        let (run, rec) = (running(&cfg), rec(&cfg));
        let keys: Vec<String> = table(&cfg).keys().cloned().collect();
        for c in check(&keys, &cfg, &state(&run, &rec)) {
            assert_ne!(c.verdict, Verdict::Problem, "{c:?}");
        }
    }

    #[test]
    fn changes_are_named_like_in_settings() {
        let old = Config::default();
        let new = Config { fps: 120, rate_control: RateControl::Cbr, capture_mic: true, ..old.clone() };
        let keys = changed_keys(&old, &new);
        let mut d = describe(&keys, &old, &new);
        d.sort_by(|a, b| a.setting.cmp(&b.setting));
        assert_eq!(d.len(), 3);
        assert_eq!((d[0].setting.as_str(), d[0].from.as_str(), d[0].to.as_str()), ("Frame rate", "60 fps", "120 fps"));
        assert_eq!((d[1].setting.as_str(), d[1].to.as_str()), ("Microphone", "on"));
        assert_eq!(d[2].to, "Constant Bitrate");
        assert!(changed_keys(&old, &old).is_empty());
    }

    #[test]
    fn what_did_not_work_is_a_problem() {
        let verdict = |key: &str, cfg: &Config, st: &State| check_one(key, cfg, st).0;
        let cfg = Config { video_encoder: VideoEncoderKind::NvencAv1, preset: "p7".into(), ..Config::default() };
        let mut run = running(&cfg);
        let rec = rec(&cfg);
        assert_eq!(verdict("video_encoder", &cfg, &state(&run, &rec)), Good);
        run.used = EncoderSettings::defaults(VideoEncoderKind::X264); // a fallback
        assert_eq!(verdict("video_encoder", &cfg, &state(&run, &rec)), Problem);
        assert_eq!(verdict("preset", &cfg, &state(&run, &rec)), Problem);
        assert_eq!(verdict("cqp", &Config { rate_control: RateControl::Cbr, ..cfg.clone() }, &state(&run, &rec)), Note);

        let mut st = state(&run, &rec);
        st.rates = rates(40.0);
        assert_eq!((verdict("fps", &cfg, &st), recording(&cfg, &st).0), (Problem, Problem));
        st.refused_hotkeys = &["hotkey", "debug_toggle_hotkey"];
        assert_eq!(verdict("hotkey", &cfg, &st), Problem);
        let none = Config { debug_toggle_hotkey: String::new(), ..cfg.clone() };
        assert_eq!(verdict("debug_toggle_hotkey", &none, &st), Good, "none was set, so none was refused");
        let toggle = Config { debug_toggle_hotkey: "Alt+F7".into(), ..cfg.clone() };
        assert_eq!(verdict("debug_toggle_hotkey", &toggle, &st), Problem);
        let high = Config { cpu_priority: CpuPriority::High, ..cfg.clone() };
        assert_eq!(verdict("cpu_priority", &high, &st), Problem);
        let mic = Config { capture_mic: true, ..cfg.clone() };
        assert_eq!(verdict("capture_mic", &mic, &st), Problem);

        st.recording = None;
        st.paused = true;
        assert_eq!((verdict("fps", &cfg, &st), recording(&cfg, &st).0), (Note, Note));
        st.paused = false;
        st.error = Some("no GPU");
        assert_eq!((verdict("fps", &cfg, &st), recording(&cfg, &st).0), (Problem, Problem));
    }
}
