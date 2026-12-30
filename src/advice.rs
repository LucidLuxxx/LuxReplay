//! The tips in the Settings window: what a changed setting means in plain words, what else depends on
//! it, and one-click suggestions. Pure logic; settings.rs only draws the result.

use crate::config::*;
use crate::encopts::*;
use crate::util::fmt_mmss;

/// The setting a tip is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Topic {
    ReplayLength,
    Memory,
    Picture,
    FrameRate,
    Hdr,
    Format,
    VideoEncoder,
    RateControl,
    Bitrate,
    MaxBitrate,
    Quality,
    Keyframes,
    Preset,
    Tuning,
    Multipass,
    Profile,
    Lookahead,
    BFrames,
    AudioSources,
    MicTrack,
    MicLevel,
    AudioEncoder,
    AudioBitrate,
    CpuPriority,
    GpuPriority,
}

/// A button: what it says and the settings after pressing it.
pub struct Fix {
    pub label: String,
    pub cfg: Config,
}

pub struct Tip {
    pub title: &'static str,
    pub text: Vec<String>,
    /// The settings don't go well together (instead of just an explanation).
    pub warning: bool,
    pub fixes: Vec<Fix>,
}

/// What the advice needs to know about this PC.
pub struct Pc {
    /// Size of the recorded monitor.
    pub native: (u32, u32),
    pub ram_mb: u32,
    /// Encoders that work here; empty = not known yet.
    pub encoders: Vec<VideoEncoderKind>,
    /// The encoder recommended for this PC.
    pub best_encoder: VideoEncoderKind,
}

/// Which setting did the user just change? Settings that change along with another one (a new encoder
/// brings its own presets) come after it.
pub fn changed(old: &Config, new: &Config) -> Option<Topic> {
    let checks = [
        (old.replay_seconds != new.replay_seconds, Topic::ReplayLength),
        (old.auto_memory != new.auto_memory || old.max_memory_mb != new.max_memory_mb, Topic::Memory),
        (old.monitor != new.monitor || old.resolution != new.resolution, Topic::Picture),
        (old.fps != new.fps, Topic::FrameRate),
        (old.hdr_to_sdr != new.hdr_to_sdr, Topic::Hdr),
        (old.record_format != new.record_format, Topic::Format),
        (old.video_encoder != new.video_encoder, Topic::VideoEncoder),
        (old.rate_control != new.rate_control, Topic::RateControl),
        (old.bitrate_kbps != new.bitrate_kbps, Topic::Bitrate),
        (old.max_bitrate_kbps != new.max_bitrate_kbps, Topic::MaxBitrate),
        (old.cqp != new.cqp || old.target_quality != new.target_quality, Topic::Quality),
        (old.keyint_sec != new.keyint_sec, Topic::Keyframes),
        (old.preset != new.preset, Topic::Preset),
        (old.tuning != new.tuning, Topic::Tuning),
        (old.multipass != new.multipass, Topic::Multipass),
        (old.profile != new.profile, Topic::Profile),
        (old.lookahead != new.lookahead, Topic::Lookahead),
        (old.b_frames != new.b_frames, Topic::BFrames),
        (old.capture_audio != new.capture_audio || old.capture_mic != new.capture_mic, Topic::AudioSources),
        (old.separate_mic_track != new.separate_mic_track, Topic::MicTrack),
        (old.mic_boost_percent != new.mic_boost_percent, Topic::MicLevel),
        (old.audio_encoder != new.audio_encoder, Topic::AudioEncoder),
        (old.audio_bitrate_kbps != new.audio_bitrate_kbps, Topic::AudioBitrate),
        (old.cpu_priority != new.cpu_priority, Topic::CpuPriority),
        (old.gpu_priority != new.gpu_priority, Topic::GpuPriority),
    ];
    checks.into_iter().find(|c| c.0).map(|c| c.1)
}

/// The tip for a setting as things are now. None = nothing useful to say.
pub fn tip(topic: Topic, cfg: &Config, pc: &Pc) -> Option<Tip> {
    let mut a = Advisor { cfg, pc, text: Vec::new(), warning: false, fixes: Vec::new() };
    let title = a.explain(topic);
    if a.text.is_empty() {
        return None;
    }
    Some(Tip { title, text: a.text, warning: a.warning, fixes: a.fixes })
}

struct Advisor<'a> {
    cfg: &'a Config,
    pc: &'a Pc,
    text: Vec<String>,
    warning: bool,
    fixes: Vec<Fix>,
}

impl Advisor<'_> {
    fn say(&mut self, text: impl Into<String>) {
        self.text.push(text.into());
    }

    fn warn(&mut self, text: impl Into<String>) {
        self.warning = true;
        self.say(text);
    }

    /// Offer a change, unless it is already the case.
    fn offer(&mut self, label: impl Into<String>, change: impl FnOnce(&mut Config)) {
        let mut cfg = self.cfg.clone();
        change(&mut cfg);
        if cfg != *self.cfg && !self.fixes.iter().any(|f| f.cfg == cfg) {
            self.fixes.push(Fix { label: label.into(), cfg });
        }
    }

    fn offer_encoder(&mut self, encoder: VideoEncoderKind) {
        let works = self.pc.encoders.contains(&encoder);
        if works && encoder != self.cfg.video_encoder && self.cfg.record_format.supports_video(encoder.codec()) {
            self.offer(format!("Use {}", encoder.label()), |c| {
                let mut e = c.encoder_settings();
                e.switch_encoder(encoder);
                c.set_encoder_settings(e);
            });
        }
    }

    fn size(&self, cfg: &Config) -> (u32, u32) {
        cfg.output_size(self.pc.native.0, self.pc.native.1)
    }

    fn plan(&self, cfg: &Config) -> MemoryPlan {
        cfg.memory_plan(self.size(cfg), self.pc.ram_mb)
    }

    fn picture(&self) -> String {
        let (w, h) = self.size(self.cfg);
        format!("{w}x{h} at {} fps", self.cfg.fps)
    }

    fn fields(&self) -> Fields {
        fields(self.cfg.video_encoder, self.cfg.rate_control)
    }

    fn explain(&mut self, topic: Topic) -> &'static str {
        let cfg = self.cfg;
        let defaults = EncoderSettings::defaults(cfg.video_encoder);
        match topic {
            Topic::ReplayLength => {
                self.memory();
                "Replay length"
            }
            Topic::Memory => {
                if cfg.auto_memory {
                    self.say("LuxReplay now picks the limit itself and adjusts it whenever you change the length or quality.");
                } else {
                    let needed = self.plan(cfg).needed_mb;
                    self.say(format!("You choose the limit now. For your current settings {needed} MB is enough; more has no benefit."));
                    if needed <= MAX_MEMORY_MB as u64 {
                        self.offer(format!("Set to {needed} MB"), |c| c.max_memory_mb = needed as u32);
                    }
                }
                self.memory();
                "Memory limit"
            }
            Topic::Picture => {
                self.say(format!("Clips are now {}. A larger picture is sharper, but needs a higher bitrate and more memory.", self.picture()));
                self.bitrate_fits();
                self.memory();
                "Picture size"
            }
            Topic::FrameRate => {
                match cfg.fps {
                    0..=30 => self.say("30 fps is light on your PC, but fast games look less smooth. 60 fps suits most games."),
                    120.. => self.say("120 fps is great for slow motion, but it is more work for the graphics card and most websites play only 60. If games stutter, go back to 60 fps."),
                    _ => self.say("60 fps is the best choice for most games and plays everywhere."),
                }
                self.offer("Use 60 fps", |c| c.fps = 60);
                self.bitrate_fits();
                self.memory();
                "Frame rate"
            }
            Topic::Hdr => {
                if !cfg.hdr_to_sdr {
                    self.warn("Without the conversion, clips recorded while the monitor is in HDR mode look pale and washed out.");
                    self.offer("Convert to SDR", |c| c.hdr_to_sdr = true);
                }
                "HDR"
            }
            Topic::Format => {
                self.format();
                "Recording format"
            }
            Topic::VideoEncoder => {
                self.video_encoder();
                self.memory();
                "Video encoder"
            }
            Topic::RateControl => {
                self.rate_control();
                self.memory();
                "Rate control"
            }
            Topic::Bitrate => {
                self.say("A higher bitrate looks better, but clips are larger and need more memory.");
                self.bitrate_fits();
                self.memory();
                "Bitrate"
            }
            Topic::MaxBitrate => {
                self.say("The ceiling for busy scenes. Quiet scenes use less by themselves.");
                self.bitrate_fits();
                self.memory();
                "Maximum bitrate"
            }
            Topic::Quality => {
                self.quality(&defaults);
                self.memory();
                "Quality"
            }
            Topic::Keyframes => {
                let secs = cfg.encoder_settings().gop_frames(cfg.fps).div_ceil(cfg.fps.max(1));
                self.say(format!("A clip can only start at a keyframe, so it can be up to {secs} s longer than the replay length."));
                if cfg.keyint_sec != defaults.keyint_sec {
                    self.say(format!("{} seconds is a good balance.", defaults.keyint_sec));
                    self.offer(format!("Use {} s", defaults.keyint_sec), |c| c.keyint_sec = defaults.keyint_sec);
                }
                "Keyframe interval"
            }
            Topic::Preset => {
                self.preset(&defaults);
                "Preset"
            }
            Topic::Tuning => {
                match cfg.tuning.as_str() {
                    "ull" | "ll" | "zerolatency" => self.warn("Low latency is meant for live streaming. For clips it only lowers the quality."),
                    "uhq" => self.say("Ultra High Quality is noticeably more work for the graphics card. If games lose fps, go back to High Quality."),
                    "psnr" | "ssim" | "stillimage" | "fastdecode" => self.say("This tuning is for tests and special cases, not for games."),
                    _ => {}
                }
                if !self.text.is_empty() {
                    self.offer("Use the recommended tuning", |c| c.tuning = defaults.tuning.clone());
                }
                "Tuning"
            }
            Topic::Multipass => {
                match cfg.multipass.as_str() {
                    "fullres" => self.say("Two full passes are the most work for the graphics card, for a small gain. A quarter-resolution first pass is nearly as good."),
                    "disabled" => self.say("A single pass is the lightest on the graphics card, but busy scenes can look worse."),
                    _ => {}
                }
                if !self.text.is_empty() {
                    self.offer("Use quarter resolution", |c| c.multipass = defaults.multipass.clone());
                }
                "Multipass mode"
            }
            Topic::Profile => {
                if cfg.profile == "main10" {
                    self.say("10-bit video has smoother color gradients, but some players and websites can't show it.");
                } else if cfg.profile.contains("baseline") {
                    self.warn("Baseline is for very old devices. It looks worse at the same size and switches B-frames off.");
                }
                if !self.text.is_empty() {
                    self.offer("Use the recommended profile", |c| c.profile = defaults.profile.clone());
                }
                "Profile"
            }
            Topic::Lookahead => {
                if cfg.lookahead {
                    self.say("Look-ahead helps in changing scenes, but takes some graphics memory and power. Switch it off if games lose fps.");
                }
                "Look-ahead"
            }
            Topic::BFrames => {
                if cfg.b_frames != defaults.b_frames {
                    self.say(format!("B-frames make files smaller for the same quality. {} is recommended for this encoder; more rarely helps with games.", defaults.b_frames));
                    self.offer(format!("Use {}", defaults.b_frames), |c| c.b_frames = defaults.b_frames);
                }
                "B-frames"
            }
            Topic::AudioSources => {
                if !cfg.capture_audio {
                    self.warn("Clips will have no sound at all, and that includes your microphone.");
                    self.offer("Record sound", |c| c.capture_audio = true);
                } else if cfg.capture_mic {
                    self.mic_track();
                    self.say("Use headphones, or the microphone picks up the game a second time.");
                }
                "Sound"
            }
            Topic::MicTrack => {
                if cfg.capture_audio && cfg.capture_mic {
                    self.mic_track();
                }
                "Mic track"
            }
            Topic::MicLevel => {
                match cfg.mic_boost_percent {
                    0 => self.warn("At 0% your voice can't be heard in clips."),
                    1..=200 => self.say("Save a short test clip to check how loud you are compared to the game."),
                    _ => self.warn("Above 200% background noise gets loud too and your voice may distort. If you are still too quiet, raise the microphone level in Windows first."),
                }
                self.offer("Use 100%", |c| c.mic_boost_percent = 100);
                "Mic level"
            }
            Topic::AudioEncoder => {
                match cfg.audio_encoder {
                    AudioEncoder::Aac => {}
                    AudioEncoder::Opus => self.say("Opus sounds good at low bitrates, but some video editors and players can't read it. AAC plays everywhere."),
                    _ => self.warn("Lossless sound is hard to tell from AAC, takes more space, and stays silent in some players, browsers and chat apps."),
                }
                if !self.text.is_empty() {
                    self.offer("Use AAC", |c| c.audio_encoder = AudioEncoder::Aac);
                }
                "Audio encoder"
            }
            Topic::AudioBitrate => {
                match cfg.audio_bitrate_kbps {
                    0..=127 => self.say("Music and effects can sound dull below 128 Kbps, and sound is only a tiny part of the file."),
                    128..=192 => {}
                    _ => self.say("More than 192 Kbps is rarely audible. It does no harm either: sound is only a tiny part of the file."),
                }
                if !self.text.is_empty() {
                    self.offer("Use 192 Kbps", |c| c.audio_bitrate_kbps = 192);
                }
                "Audio bitrate"
            }
            Topic::CpuPriority => {
                match cfg.cpu_priority {
                    CpuPriority::Idle | CpuPriority::BelowNormal => self.say("Other programs go first now. If clips stutter while the processor is busy, go back to Normal."),
                    CpuPriority::Normal => {}
                    _ => self.say("Recording goes first now. If games stutter, go back to Normal."),
                }
                if !self.text.is_empty() {
                    self.offer("Use Normal", |c| c.cpu_priority = CpuPriority::Normal);
                }
                "CPU priority"
            }
            Topic::GpuPriority => {
                match cfg.gpu_priority {
                    GpuPriority::Idle | GpuPriority::BelowNormal => self.say("The game goes first now. If clips stutter in demanding games, go back to Normal."),
                    GpuPriority::Normal => {}
                    _ => self.say("Recording goes first now, which keeps clips smooth but can cost the game some fps."),
                }
                if !self.text.is_empty() {
                    self.offer("Use Normal", |c| c.gpu_priority = GpuPriority::Normal);
                }
                "GPU priority"
            }
        }
    }

    /// Is the voice mixed into the game sound or not, and what does that mean?
    fn mic_track(&mut self) {
        if self.cfg.mic_on_own_track() {
            self.say("Your voice gets an audio track of its own, so you can change its volume or mute it in a video editor.");
            self.say("Most players, websites and chat apps only play the first track, which is the desktop sound. If you share clips without editing them, mix your voice in instead.");
            self.offer("Mix into one track", |c| c.separate_mic_track = false);
        } else {
            self.say("Your voice is mixed into the desktop sound. It is heard in every player, but can't be separated later.");
            if self.cfg.record_format.supports_two_audio_tracks() {
                self.offer("Use a separate track", |c| c.separate_mic_track = true);
            }
        }
    }

    /// Does the replay fit into memory? If not, what would help?
    fn memory(&mut self) {
        let cfg = self.cfg;
        let plan = self.plan(cfg);
        let length = fmt_mmss(cfg.replay_seconds);
        if plan.covers_secs >= cfg.replay_seconds {
            if cfg.auto_memory {
                self.say(format!("Memory: up to {} MB for a {length} replay, set automatically.", plan.limit_mb));
            }
            return;
        }
        let covers = fmt_mmss(plan.covers_secs);
        let automatic = Config { auto_memory: true, ..cfg.clone() };
        if !cfg.auto_memory && self.plan(&automatic).covers_secs > plan.covers_secs {
            self.warn(format!("Your memory limit of {} MB holds only about {covers} of a busy scene, not the full {length}.", plan.limit_mb));
            self.offer("Set the memory limit automatically", |c| c.auto_memory = true);
            return;
        }
        self.warn(format!(
            "Busy scenes could need {} MB, more than the {} MB that is sensible on this PC. Such clips may be only about {covers} long instead of {length}.",
            plan.needed_mb, plan.limit_mb
        ));
        let shorter = (plan.covers_secs / 5 * 5).max(MIN_SECONDS);
        if shorter < cfg.replay_seconds {
            self.offer(format!("Shorten the replay to {}", fmt_mmss(shorter)), |c| c.replay_seconds = shorter);
        }
        if self.size(cfg).1 > 1080 {
            self.offer("Record in 1080p", |c| c.resolution = Resolution::P1080);
        }
    }

    /// Compare the bitrates in use with what the picture size needs.
    fn bitrate_fits(&mut self) {
        let cfg = self.cfg;
        let f = self.fields();
        let ((w, h), codec, picture) = (self.size(cfg), cfg.video_encoder.codec(), self.picture());
        if f.bitrate {
            let good = suggested_bitrate_kbps(codec, w, h, cfg.fps);
            self.compare_bitrate("bitrate", cfg.bitrate_kbps, good, &picture, |c| {
                c.bitrate_kbps = good;
                c.max_bitrate_kbps = c.max_bitrate_kbps.max(good);
            });
            if f.max_bitrate && cfg.max_bitrate_kbps < cfg.bitrate_kbps {
                self.warn("The maximum bitrate is lower than the bitrate, so it has no effect.");
                let max = suggested_max_bitrate_kbps(codec, w, h, cfg.fps).max(cfg.bitrate_kbps);
                self.offer(format!("Set the maximum to {max} Kbps"), |c| c.max_bitrate_kbps = max);
            }
        } else if f.max_bitrate {
            let good = suggested_max_bitrate_kbps(codec, w, h, cfg.fps);
            self.compare_bitrate("maximum bitrate", cfg.max_bitrate_kbps, good, &picture, |c| c.max_bitrate_kbps = good);
        }
    }

    fn compare_bitrate(&mut self, name: &str, now: u32, good: u32, picture: &str, set: impl FnOnce(&mut Config)) {
        let (now64, good64) = (now as u64, good as u64);
        if now64 * 4 < good64 * 3 {
            self.warn(format!("A {name} of {now} Kbps is low for {picture}: fast scenes may look blocky. About {good} Kbps is recommended."));
        } else if now64 > good64 * 2 {
            self.say(format!("A {name} of {now} Kbps is more than {picture} needs. About {good} Kbps looks nearly the same and saves memory."));
        } else {
            self.say(format!("A {name} of {now} Kbps suits {picture}."));
            return;
        }
        self.offer(format!("Use {good} Kbps"), set);
    }

    fn format(&mut self) {
        use RecordFormat::*;
        match self.cfg.record_format {
            HybridMp4 => self.say("The best choice for most people: plays everywhere and survives a crash while saving."),
            Mp4 | Mov => self.warn("If the PC crashes while a clip is being saved, the file can't be opened. The hybrid formats don't have this problem and play just as well."),
            HybridMov | FragmentedMov => self.say("MOV is mainly for Apple programs and video editors. MP4 is easier to share."),
            FragmentedMp4 => self.say("Some players and editors have trouble with fragmented files. Hybrid MP4 is as safe and more compatible."),
            Mkv => self.say("MKV is very robust, but chat apps, browsers and some editors can't open it."),
            Flv => self.say("FLV is an old streaming format that few programs still open."),
            MpegTs => self.say("MPEG-TS is made for broadcasting. Few programs outside of video players open it."),
            Hls => self.warn("HLS saves many small files per clip instead of one. It is meant for web servers."),
        }
        let cfg = self.cfg;
        if cfg.capture_audio && cfg.capture_mic && cfg.separate_mic_track && !cfg.mic_on_own_track() {
            self.warn("This format can't hold a separate microphone track, so your voice is mixed into the desktop sound.");
        }
        self.offer("Use Hybrid MP4", |c| c.record_format = HybridMp4);
    }

    fn video_encoder(&mut self) {
        let encoder = self.cfg.video_encoder;
        let best = self.pc.best_encoder;
        if !encoder.is_hardware() && best.is_hardware() {
            self.warn("This encoder runs on the processor and can cost a lot of fps in games. Your graphics card can do the work almost for free.");
            self.offer_encoder(best);
        } else if !encoder.is_hardware() {
            self.say("This encoder runs on the processor and takes performance away from games.");
            self.offer_encoder(VideoEncoderKind::X264);
        }
        match encoder.codec() {
            VideoCodec::H264 if encoder.is_hardware() => self.say("H.264 plays everywhere, which makes it the best choice for sharing clips."),
            VideoCodec::H264 => {}
            codec => {
                let name = if codec == VideoCodec::Hevc { "HEVC" } else { "AV1" };
                self.say(format!("{name} files are smaller for the same quality, but older devices, some editors and some chat apps can't play them. H.264 plays everywhere."));
                self.offer_encoder(encoder.h264_sibling());
            }
        }
        self.say("The settings recommended for this encoder are filled in.");
    }

    fn rate_control(&mut self) {
        let d = EncoderSettings::defaults(self.cfg.video_encoder);
        match self.cfg.rate_control {
            RateControl::Cbr => self.say("Every second gets the same bitrate, so the file size is predictable. Quiet scenes waste space."),
            RateControl::Vbr => self.say("Busy scenes get more than the bitrate and quiet ones less."),
            RateControl::Cqvbr => self.say("Keeps the picture equally good and only uses the bits it needs. Set the look with Target quality."),
            RateControl::Crf => self.say("Keeps the picture equally good; the file size depends on the scene. Set the look with CRF."),
            RateControl::Cqp => self.say("Keeps the picture equally good, but busy scenes can get very large because there is no upper limit."),
            RateControl::Lossless => self.warn("Lossless clips are enormous, often ten times larger or more, and many players can't show them. Use it only for editing."),
        }
        if d.rate_control != self.cfg.rate_control {
            self.offer(format!("Use {}", d.rate_control.label()), |c| c.rate_control = d.rate_control);
        }
        self.bitrate_fits();
    }

    fn quality(&mut self, defaults: &EncoderSettings) {
        let cqp = self.fields().cqp;
        let (now, good) = if cqp { (self.cfg.cqp, defaults.cqp) } else { (self.cfg.target_quality, defaults.target_quality) };
        self.say("Lower numbers look better and make larger files; six steps are about twice the size.");
        if now + 6 <= good {
            self.say(format!("{now} is hard to tell from {good} while playing it back, but needs far more space."));
        } else if now >= good + 8 {
            self.warn(format!("At {now} fast scenes will look blurry or blocky. {good} is recommended."));
        } else {
            self.say(format!("{now} is a good value; {good} is recommended for this encoder."));
        }
        self.offer(format!("Use {good}"), |c| if cqp { c.cqp = good } else { c.target_quality = good });
    }

    fn preset(&mut self, defaults: &EncoderSettings) {
        let list = self.cfg.video_encoder.presets(); // from least to most work
        let at = |v: &str| list.iter().position(|p| p.0 == v).unwrap_or(0);
        let (now, good) = (at(&self.cfg.preset), at(&defaults.preset));
        let hardware = self.cfg.video_encoder.is_hardware();
        if now > good && hardware {
            self.say("Slower presets look slightly better, but the graphics card has less left for the game. If games or clips stutter, go back.");
        } else if now > good {
            self.warn("Slower presets need much more processor power. If it can't keep up, clips stutter and games lose fps.");
        } else if now < good {
            self.say("Faster presets are easier on your PC, but look a little worse at the same file size.");
        } else {
            return;
        }
        self.offer("Use the recommended preset", |c| c.preset = defaults.preset.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use VideoEncoderKind as Enc;

    fn pc() -> Pc {
        Pc { native: (2560, 1440), ram_mb: 32_768, encoders: Enc::ALL.to_vec(), best_encoder: Enc::NvencH264 }
    }

    const TOPICS: [Topic; 25] = [
        Topic::ReplayLength,
        Topic::Memory,
        Topic::Picture,
        Topic::FrameRate,
        Topic::Hdr,
        Topic::Format,
        Topic::VideoEncoder,
        Topic::RateControl,
        Topic::Bitrate,
        Topic::MaxBitrate,
        Topic::Quality,
        Topic::Keyframes,
        Topic::Preset,
        Topic::Tuning,
        Topic::Multipass,
        Topic::Profile,
        Topic::Lookahead,
        Topic::BFrames,
        Topic::AudioSources,
        Topic::MicTrack,
        Topic::MicLevel,
        Topic::AudioEncoder,
        Topic::AudioBitrate,
        Topic::CpuPriority,
        Topic::GpuPriority,
    ];

    #[test]
    fn the_default_settings_cause_no_warnings() {
        for encoder in [Enc::NvencH264, Enc::NvencHevc, Enc::AmfH264, Enc::QsvH264] {
            let mut cfg = Config::default();
            cfg.set_encoder_settings(EncoderSettings::defaults(encoder));
            for t in TOPICS {
                if let Some(tip) = tip(t, &cfg, &pc()) {
                    assert!(!tip.warning, "{encoder:?} {t:?}: {:?}", tip.text);
                }
            }
        }
    }

    #[test]
    fn every_suggestion_is_a_valid_change() {
        for encoder in Enc::ALL {
            for &rate_control in encoder.rate_controls() {
                for (replay_seconds, auto_memory, fps) in [(60, true, 60), (300, false, 120), (300, true, 30)] {
                    let mut cfg = Config { replay_seconds, auto_memory, fps, max_memory_mb: 512, ..Config::default() };
                    cfg.set_encoder_settings(EncoderSettings { rate_control, ..EncoderSettings::defaults(encoder) });
                    for t in TOPICS {
                        for fix in tip(t, &cfg, &pc()).into_iter().flat_map(|t| t.fixes) {
                            assert_ne!(fix.cfg, cfg);
                            let mut clean = fix.cfg.clone();
                            clean.sanitize();
                            assert_eq!(clean, fix.cfg, "{encoder:?} {t:?}: {}", fix.label);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_replay_with_a_small_limit_can_be_fixed_with_one_click() {
        let cfg = Config { replay_seconds: 300, auto_memory: false, max_memory_mb: 512, ..Config::default() };
        let t = tip(Topic::ReplayLength, &cfg, &pc()).unwrap();
        assert!(t.warning);
        let fixed = &t.fixes[0].cfg;
        assert!(fixed.auto_memory);
        assert!(!tip(Topic::ReplayLength, fixed, &pc()).unwrap().warning);
    }

    #[test]
    fn a_small_pc_is_offered_a_shorter_replay_that_fits() {
        let small = Pc { ram_mb: 4096, ..pc() };
        let cfg = Config { replay_seconds: 300, ..Config::default() };
        let t = tip(Topic::ReplayLength, &cfg, &small).unwrap();
        assert!(t.warning && t.fixes[0].cfg.replay_seconds < 300);
        assert!(!tip(Topic::ReplayLength, &t.fixes[0].cfg, &small).unwrap().warning);
    }

    #[test]
    fn the_changed_setting_is_recognised() {
        let old = Config::default();
        assert_eq!(changed(&old, &old), None);
        assert_eq!(changed(&old, &Config { fps: 30, ..old.clone() }), Some(Topic::FrameRate));
        // a new encoder brings other presets along, but the tip is about the encoder
        let mut new = old.clone();
        new.set_encoder_settings(EncoderSettings::defaults(Enc::X264));
        assert_eq!(changed(&old, &new), Some(Topic::VideoEncoder));
        let t = tip(Topic::VideoEncoder, &new, &pc()).unwrap();
        assert!(t.warning && t.fixes[0].cfg.video_encoder == Enc::NvencH264);
    }

    #[test]
    fn the_mic_track_tip_matches_what_is_recorded() {
        let mixed = Config { capture_mic: true, ..Config::default() };
        let t = tip(Topic::MicTrack, &mixed, &pc()).unwrap();
        let separate = t.fixes[0].cfg.clone();
        assert!(separate.mic_on_own_track());
        assert_eq!(changed(&mixed, &separate), Some(Topic::MicTrack));
        assert_eq!(tip(Topic::MicTrack, &separate, &pc()).unwrap().fixes[0].cfg, mixed);
        // FLV can't do it: say so, and don't offer it
        let flv = Config { record_format: RecordFormat::Flv, ..separate };
        assert!(tip(Topic::Format, &flv, &pc()).unwrap().warning);
        assert!(tip(Topic::MicTrack, &flv, &pc()).unwrap().fixes.is_empty());
        assert!(tip(Topic::MicTrack, &Config::default(), &pc()).is_none());
    }

    #[test]
    fn a_bitrate_that_is_too_low_for_the_picture_is_noticed() {
        let cfg = Config { rate_control: RateControl::Cbr, bitrate_kbps: 5000, ..Config::default() };
        let t = tip(Topic::Picture, &cfg, &pc()).unwrap();
        assert!(t.warning);
        assert!(!tip(Topic::Bitrate, &t.fixes[0].cfg, &pc()).unwrap().warning);
    }
}
