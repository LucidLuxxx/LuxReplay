//! Decides what to try next and what the measurements mean. Pure logic: the measuring itself is behind
//! `Bench`, so the tests can run the whole search against made-up PCs.
//!
//! The order is deliberate. What costs most and is seen most comes first:
//!   1. The game without recording: what everything else is compared with.
//!   2. The smallest possible recording. Capturing the screen costs a little whatever the settings, and no
//!      setting can win that back, so it must not count against the better ones.
//!   3. The user's own settings, for the comparison at the end.
//!   4. Frame rate and resolution, from the best the monitor can show downwards, each with the
//!      encoder's normal effort first and its lightest second. How far a picture missed the limits
//!      tells which of the following ones can't make it either; those are skipped.
//!   5. The encoder's effort (preset, multipass, look-ahead) with the picture fixed: halving the range
//!      finds the highest one that fits in two or three tries.
//!   6. The quality level. It decides the file size and costs the PC next to nothing, so it is worked
//!      out from the bitrates measured on the way, and from the size limit and memory.
//!   7. The result once more, for longer. If it doesn't hold, one step down and again.

use crate::config::{Config, Resolution};
use crate::encopts::*;
use crate::system::{vendor_family, EncoderCaps};
use serde::{Deserialize, Serialize};

// ---- the questions ------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Priority {
    Games,
    Balanced,
    Clips,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct SizeLimit {
    pub mb: u32,
    pub seconds: u32,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Answers {
    pub priority: Priority,
    /// Nothing above this is tried.
    pub max_fps: u32,
    /// When the PC can't do both: a smooth clip with less detail, or a sharp one with fewer frames?
    pub prefer_smooth: bool,
    /// Only H.264, which every program and website plays.
    pub plays_everywhere: bool,
    pub size_limit: Option<SizeLimit>,
}

impl Default for Answers {
    fn default() -> Self {
        Answers { priority: Priority::Balanced, max_fps: 120, prefer_smooth: true, plays_everywhere: true, size_limit: None }
    }
}

/// How much recording may cost.
#[derive(Clone, Copy, Debug)]
struct Budget {
    /// Percent of the game's average fps.
    fps: f64,
    /// Percent of its 1% low, which is what stutter feels like.
    low: f64,
    /// Percent of the graphics card's video encoder. The rest is for heavier scenes and other programs.
    encoder: f64,
    /// Percent of the whole processor.
    cpu: f64,
}

impl Priority {
    fn budget(self) -> Budget {
        match self {
            Priority::Games => Budget { fps: 3.0, low: 8.0, encoder: 60.0, cpu: 8.0 },
            Priority::Balanced => Budget { fps: 5.0, low: 12.0, encoder: 75.0, cpu: 15.0 },
            Priority::Clips => Budget { fps: 8.0, low: 18.0, encoder: 85.0, cpu: 25.0 },
        }
    }
}

// ---- measuring ----------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Measured {
    pub game_fps: f64,
    /// Average of the slowest 1 % of the frames, as fps.
    pub game_low: f64,
    pub stutters: u32,
    /// Share of the clip's frames that are missing because the PC didn't keep up, 0 to 1.
    pub lost: f64,
    /// Share of the clip's frames that show the previous picture again although the game had a new one.
    pub repeated: f64,
    /// Average milliseconds LuxReplay spends per frame.
    pub encode_ms: Option<f64>,
    /// Percent of the graphics card's video encoder.
    pub encoder: Option<f64>,
    /// Percent of the whole processor.
    pub cpu: Option<f64>,
    pub mbps: f64,
    /// Recording didn't start, or broke off.
    pub failed: Option<String>,
    /// Only from the last check: a clip that was really saved (and deleted again).
    pub clip: Option<Clip>,
}

/// A saved test clip.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Clip {
    pub seconds: f64,
    pub bytes: u64,
    pub save_ms: u32,
    /// Sound is switched on, but the clip has none.
    pub silent: bool,
    /// It could not be saved, or isn't what it should be.
    pub problem: Option<String>,
}

impl Clip {
    /// Size of a clip of this length in MB, if everything in it were as busy as the test.
    fn mb_for(&self, seconds: u32) -> f64 {
        self.bytes as f64 / self.seconds.max(0.1) * seconds as f64 / 1e6
    }
}

pub enum Stop {
    Cancelled,
    Failed(String),
}

pub trait Bench {
    /// The game alone.
    fn baseline(&mut self) -> Result<Measured, Stop>;
    /// The game while recording with `cfg`. `unclear` says that a result is too close to call; then
    /// it is worth measuring for longer. The `long` one, at the end, also saves a clip.
    fn record(&mut self, cfg: &Config, what: &str, long: bool, unclear: &dyn Fn(&Measured) -> bool) -> Result<Measured, Stop>;
}

pub struct Machine {
    /// Size of the recorded monitor.
    pub native: (u32, u32),
    pub refresh_hz: u32,
    pub gpu_vendor: u32,
    pub ram_mb: u32,
    pub encoders: Vec<EncoderCaps>,
}

// ---- judging ------------------------------------------------------------------------------------

/// Percent lost compared with `base`; a faster result is noise, not a gain.
fn loss(base: f64, now: f64) -> f64 {
    if base <= 0.0 { 0.0 } else { ((1.0 - now / base) * 100.0).max(0.0) }
}

struct Yardstick {
    budget: Budget,
    base: Measured,
    /// How much two measurements of the same thing differ, in percent: (average, 1% low).
    noise: (f64, f64),
    /// What the smallest recording costs already, in percent: (average, 1% low).
    floor: (f64, f64),
    /// Largest share of repeated frames. The rest still has to be worth its frame rate.
    repeats: f64,
}

#[derive(Clone, Debug)]
struct Judgement {
    /// The worst figure compared with its limit: up to 1 is fine.
    strain: f64,
    /// The same for the figures that grow evenly with the number of pixels. For predictions.
    load: f64,
    /// The encoder or processor is the problem, not the graphics card as a whole.
    encoder_bound: bool,
    /// The worst figure hangs on few frames, so it takes longer to be sure of it.
    jumpy: bool,
    /// What the worst figure is about.
    why: String,
}

impl Judgement {
    fn ok(&self) -> bool {
        self.strain <= 1.0
    }
}

impl Yardstick {
    fn limits(&self) -> (f64, f64) {
        let limit = |budget: f64, floor: f64, noise: f64| budget.max(floor + budget / 2.0) + noise;
        (limit(self.budget.fps, self.floor.0, self.noise.0), limit(self.budget.low, self.floor.1, self.noise.1))
    }

    fn losses(&self, m: &Measured) -> (f64, f64) {
        (loss(self.base.game_fps, m.game_fps), loss(self.base.game_low, m.game_low))
    }

    fn judge(&self, m: &Measured, cfg: &Config) -> Judgement {
        if let Some(e) = &m.failed {
            return Judgement { strain: 100.0, load: 1.0, encoder_bound: true, jumpy: false, why: format!("did not work: {e}") };
        }
        let (fps, low) = self.losses(m);
        let (max_fps, max_low) = self.limits();
        let budget = &self.budget;
        let frame_ms = 1000.0 / cfg.fps.max(1) as f64;
        // (value / limit, grows with the pixels, about the encoder, text)
        let mut all = vec![
            (fps / max_fps, true, false, format!("the game loses {fps:.0}% of its fps")),
            (low / max_low, false, false, format!("the game's slowest moments get {low:.0}% slower")),
            (m.stutters.saturating_sub(self.base.stutters) as f64 / 4.0, false, false, format!("the game stutters ({} times)", m.stutters)),
            (m.lost / 0.005, false, true, format!("{:.1}% of the clip's frames are lost", m.lost * 100.0)),
            (m.repeated / self.repeats, false, false, format!("{:.0}% of the clip's frames are repeats", m.repeated * 100.0)),
        ];
        if m.lost > 0.005 {
            // Losses explode once something is full; how much too much it was grows evenly.
            all.push((1.2 / (1.0 - m.lost.min(0.8)), true, true, format!("{:.1}% of the clip's frames are lost", m.lost * 100.0)));
        }
        if let Some(v) = m.encoder {
            all.push((v / budget.encoder, true, true, format!("the video encoder is {v:.0}% busy")));
        }
        if let Some(v) = m.cpu {
            all.push((v / budget.cpu, true, true, format!("LuxReplay takes {v:.0}% of the processor")));
        }
        if let Some(v) = m.encode_ms {
            all.push((v / (frame_ms * 0.7), true, true, format!("each frame takes {v:.1} of the {frame_ms:.1} ms there are")));
        }
        let load = all.iter().filter(|x| x.1).map(|x| x.0).fold(0.0, f64::max);
        let worst = all.into_iter().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        Judgement { strain: worst.0, load, encoder_bound: worst.2, jumpy: !worst.1 && !worst.2, why: worst.3 }
    }
}

// ---- the result ---------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Step {
    pub what: String,
    pub result: String,
    pub ok: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Outcome {
    /// Even the lightest settings were too much for this PC, or the result is only just within it.
    pub caution: Option<String>,
    /// Why these settings, in the order they were decided.
    pub reasons: Vec<String>,
    /// Largest size of a clip of `clip_seconds`, in MB; None when the picture decides.
    pub clip_mb: Option<u32>,
    pub clip_seconds: u32,
    /// The same for a scene as busy as the test, from a clip that was really saved.
    pub busy_clip_mb: Option<u32>,
    /// The game alone, fps.
    pub game_fps: f64,
    /// Percent of the game's fps that the old and the new settings cost.
    pub cost_before: Option<f64>,
    pub cost_after: f64,
    pub after: Measured,
    pub steps: Vec<Step>,
    /// The user's settings with the recommendation filled in; see `merge`.
    pub config: Config,
}

/// Copy what the optimizer decides, and nothing else, from one config to another. Everything personal
/// (hotkeys, folders, sound, monitor, replay length, memory, priorities, ...) stays as it is in `into`.
pub fn merge(into: &mut Config, from: &Config) {
    into.resolution = from.resolution;
    into.fps = from.fps;
    into.set_encoder_settings(from.encoder_settings());
}

// ---- the search ---------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
struct Picture {
    resolution: Resolution,
    fps: u32,
    size: (u32, u32),
}

impl Picture {
    fn pixels(&self) -> f64 {
        self.size.0 as f64 * self.size.1 as f64 * self.fps as f64
    }

    fn name(&self) -> String {
        format!("{}x{} at {} fps", self.size.0, self.size.1, self.fps)
    }
}

/// Encoder settings from least to most work, and which of them is the normal one. Settings the
/// graphics card doesn't have are left out.
fn efforts(caps: &EncoderCaps) -> (Vec<EncoderSettings>, usize) {
    let normal = EncoderSettings::defaults(caps.kind);
    let with = |preset: &str| EncoderSettings { preset: preset.into(), ..normal.clone() };
    let (list, at) = match caps.kind.family() {
        Family::Nvenc => {
            let nv = |preset: &str, multipass: &str, lookahead| EncoderSettings { multipass: multipass.into(), lookahead, ..with(preset) };
            let mut list = vec![
                EncoderSettings { b_frames: 0, adaptive_quantization: false, ..nv("p1", "disabled", false) },
                nv("p3", "disabled", false),
                nv("p4", "qres", false),
                normal.clone(),
                nv("p6", "qres", false),
                nv("p6", "qres", true),
                nv("p7", "fullres", true),
            ];
            if caps.ultra_high_quality && caps.kind.tunings().iter().any(|t| t.0 == "uhq") {
                list.push(EncoderSettings { tuning: "uhq".into(), b_frames: 4, ..nv("p7", "fullres", true) });
            }
            (list, normal.clone())
        }
        Family::Amf => {
            let mut list = vec![with("speed"), normal.clone(), with("quality")];
            list.push(EncoderSettings { b_frames: 2, ..with("quality") });
            (list, normal.clone())
        }
        Family::X264 => (["ultrafast", "superfast", "veryfast", "faster", "fast", "medium"].map(with).to_vec(), normal.clone()),
        _ => (caps.kind.presets().iter().map(|p| with(p.0)).collect(), normal.clone()),
    };
    let fit = |mut s: EncoderSettings| {
        caps.fit(&mut s);
        s
    };
    let mut list: Vec<_> = list.into_iter().map(fit).collect();
    list.dedup();
    let at = fit(at);
    let normal = list.iter().position(|s| *s == at).unwrap_or(list.len() / 2);
    (list, normal)
}

fn effort_name(s: &EncoderSettings) -> String {
    let preset = s.encoder.presets().iter().find(|p| p.0 == s.preset).map_or(s.preset.as_str(), |p| p.1);
    let preset = preset.split(':').next().unwrap_or(preset);
    let extra = if s.tuning == "uhq" { ", Ultra High Quality" } else if s.lookahead { ", look-ahead" } else { "" };
    format!("{preset}{extra}")
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Choice {
    encoder: VideoEncoderKind,
    picture: usize,
    effort: usize,
}

struct Tried {
    choice: Choice,
    measured: Measured,
    judged: Judgement,
}

struct Search<'a> {
    bench: &'a mut dyn Bench,
    pc: &'a Machine,
    start: &'a Config,
    answers: &'a Answers,
    yard: Yardstick,
    pictures: Vec<Picture>,
    /// Recordings since the game alone was measured last.
    since_base: u32,
    /// Difference from the encoder's normal quality level; negative = better.
    quality: i32,
    /// Share of the size limit to aim for; less than 1 when a saved clip came out too large.
    trim: f64,
    steps: Vec<Step>,
    reasons: Vec<String>,
    tried: Vec<Tried>,
}

/// Recordings between two measurements of the game alone: PCs get slower as they warm up.
const BASE_EVERY: u32 = 4;

pub fn search(bench: &mut dyn Bench, pc: &Machine, start: &Config, answers: &Answers) -> Result<Outcome, Stop> {
    let base = bench.baseline()?;
    let yard = Yardstick { budget: answers.priority.budget(), base, noise: (0.0, 0.0), floor: (0.0, 0.0), repeats: 0.10 };
    let mut s = Search {
        bench,
        pc,
        start,
        answers,
        yard,
        pictures: Vec::new(),
        since_base: 0,
        quality: 0,
        trim: 1.0,
        steps: Vec::new(),
        reasons: Vec::new(),
        tried: Vec::new(),
    };
    s.baseline()?; // the second one shows how much the figures vary by themselves
    s.run()
}

impl Search<'_> {
    fn run(mut self) -> Result<Outcome, Stop> {
        let mut encoders = self.encoders();
        self.floor(&mut encoders)?;
        let before = self.current()?;
        self.pictures = self.ladder(encoders[0].codec());

        let found = self.find_picture(&mut encoders)?;
        let (mut choice, fits) = match found {
            Some(c) => (c, true),
            None => {
                let c = self.gentlest();
                self.reasons.push(format!("{}: nothing that was tried stayed within the limits, and this came closest.", self.pictures[c.picture].name()));
                (c, false)
            }
        };
        if fits {
            choice = self.raise_effort(choice)?;
        }
        self.choose_quality(choice);
        let (choice, last) = self.confirm(choice)?;
        self.finish(choice, last, before)
    }

    fn caps(&self, encoder: VideoEncoderKind) -> EncoderCaps {
        self.pc.encoders.iter().find(|c| c.kind == encoder).cloned().unwrap_or_else(|| EncoderCaps::full(encoder))
    }

    /// The encoders worth trying, best first: on the graphics card the monitor hangs on (frames never
    /// leave it), then by how good the picture is for its size.
    fn encoders(&mut self) -> Vec<VideoEncoderKind> {
        let own = vendor_family(self.pc.gpu_vendor);
        let too_wide = self.pc.native.0.max(self.pc.native.1) > 4096;
        let usable = |k: &VideoEncoderKind| {
            let fits = self.start.record_format.supports_video(k.codec());
            let shared = !self.answers.plays_everywhere || k.codec() == VideoCodec::H264;
            k.is_hardware() && fits && shared
        };
        let mut list: Vec<_> = self.pc.encoders.iter().map(|c| c.kind).filter(usable).collect();
        list.sort_by_key(|k| (Some(k.family()) != own, match k.codec() { VideoCodec::Av1 => 0, VideoCodec::Hevc => 1, VideoCodec::H264 => 2 }));
        if list.is_empty() {
            self.reasons.push("No graphics card encoder can be used here, so the processor does the work (x264).".into());
            list.push(VideoEncoderKind::X264);
        } else if self.answers.plays_everywhere {
            self.reasons.push("H.264 on the graphics card: it plays everywhere and hardly costs the game anything.".into());
            if too_wide {
                self.reasons.push("Graphics cards can't record H.264 wider than 4096 pixels, so the clips are smaller than your monitor.".into());
            }
        }
        list
    }

    /// All pictures worth trying, best first.
    fn ladder(&mut self, codec: VideoCodec) -> Vec<Picture> {
        let native = self.pc.native;
        let top_fps = self.answers.max_fps.min(if self.pc.refresh_hz + 1 >= 120 { 120 } else { 60 });
        let mut rates: Vec<u32> = [120, 60, 30].into_iter().filter(|&f| f <= top_fps).collect();
        // More frames per second than the game has can't be recorded.
        let game = self.yard.base.game_fps;
        if rates.len() > 1 && rates[0] as f64 > game * 1.05 && game > 0.0 {
            self.reasons.push(format!("Even the lightest test scene only reaches {game:.0} fps on this PC, so {} fps were not tried.", rates[0]));
            rates.retain(|&f| f as f64 <= game * 1.05 || f == 30);
        }
        let mut sizes = vec![Resolution::Native];
        sizes.extend(Resolution::ALL.into_iter().filter(|r| r.target_height().is_some_and(|h| h < native.1)));
        let picture = |resolution, fps| {
            let cfg = Config { resolution, ..Config::default() };
            Picture { resolution, fps, size: cfg.output_size(native.0, native.1) }
        };
        let mut all = Vec::new();
        if self.answers.prefer_smooth {
            // 120 fps is worth some detail, but not everything: below 1080 lines 60 fps look better.
            for &fps in &rates {
                let least = match fps { 120 => 1080, 60 => 720, _ => 480 };
                all.extend(sizes.iter().map(|&r| picture(r, fps)).filter(|p| p.size.1 >= least || p.resolution == Resolution::Native));
            }
        } else {
            for &r in &sizes {
                all.extend(rates.iter().filter(|&&f| f <= 60 || r == Resolution::Native).map(|&fps| picture(r, fps)));
            }
        }
        // H.264 on a graphics card ends at 4096 pixels.
        if codec == VideoCodec::H264 {
            all.retain(|p| p.size.0.max(p.size.1) <= 4096);
            if all.is_empty() {
                all.push(picture(Resolution::P480, 30));
            }
        }
        if let Some(limit) = self.answers.size_limit {
            // A picture that would have to make do with so little looks worse than a smaller one.
            let looks_good = |p: &Picture| self.ceiling(codec, p) as f64 >= good_kbps(codec, p.size.0, p.size.1, p.fps) * 0.4;
            let good: Vec<_> = all.iter().copied().filter(looks_good).collect();
            if good.len() < all.len() {
                let least = all.iter().copied().min_by(|a, b| a.pixels().total_cmp(&b.pixels()));
                let top = all[0];
                all = if good.is_empty() { least.into_iter().collect() } else { good };
                if all[0] != top {
                    self.reasons.push(format!(
                        "{} MB for {} s are too little for {}: it would look blocky. {} is the most that looks good at that size.",
                        limit.mb, limit.seconds, top.name(), all[0].name()
                    ));
                }
            }
        }
        all
    }

    /// The highest bitrate the file size and the memory allow, in kbps.
    fn ceiling(&self, codec: VideoCodec, p: &Picture) -> u32 {
        let s = self.start;
        let audio = s.audio_bps() / 1000;
        let keyframes = s.encoder_settings().gop_frames(p.fps).div_ceil(p.fps) as u64;
        let suggested = suggested_max_bitrate_kbps(codec, p.size.0, p.size.1, p.fps) as u64;
        let mut most = if self.answers.priority == Priority::Clips { suggested * 3 / 2 } else { suggested };
        if let Some(l) = self.answers.size_limit {
            // Clips start on a keyframe and can be that much longer; 3 % for the file itself.
            let all = l.mb as u64 * 8000 * 97 / 100 / (l.seconds as u64 + keyframes).max(1);
            most = most.min((all.saturating_sub(audio) as f64 * self.trim) as u64);
        }
        // The replay must fit into memory, or clips would be shorter than the user wants.
        let limit_mb = match s.auto_memory {
            true if self.pc.ram_mb == 0 => 4096,
            true => self.pc.ram_mb / 4,
            false => s.max_memory_mb,
        };
        let memory_kbit = limit_mb as u64 * 8389 * 9 / 10;
        most = most.min((memory_kbit / (s.replay_seconds as u64 + keyframes + 2)).saturating_sub(audio));
        (most as u32 / 100 * 100).clamp(MIN_BITRATE, MAX_BITRATE)
    }

    /// The user's settings with this choice filled in.
    fn config(&self, c: Choice) -> Config {
        self.config_for(c.encoder, &self.pictures[c.picture], c.effort)
    }

    fn config_for(&self, encoder: VideoEncoderKind, p: &Picture, effort: usize) -> Config {
        let caps = self.caps(encoder);
        let (list, _) = efforts(&caps);
        let mut s = list[effort.min(list.len() - 1)].clone();
        s.keyint_sec = self.start.keyint_sec;
        if self.start.video_encoder == encoder {
            s.custom = self.start.custom_encoder_options.clone(); // made for this encoder, so they stay
        }
        let most = self.ceiling(encoder.codec(), p);
        s.bitrate_kbps = suggested_bitrate_kbps(encoder.codec(), p.size.0, p.size.1, p.fps).min(most * 4 / 5).max(MIN_BITRATE);
        s.max_bitrate_kbps = most;
        // Without a ceiling of its own, only a bitrate keeps a clip below the size the user wants.
        if self.answers.size_limit.is_some() && !fields(encoder, s.rate_control).max_bitrate && caps.rate_controls.contains(&RateControl::Vbr) {
            s.rate_control = RateControl::Vbr;
        }
        let quality = |v: u32| (v as i32 + self.quality * encoder.max_qp() as i32 / 51).max(1) as u32;
        s.cqp = quality(s.cqp);
        s.target_quality = quality(s.target_quality);
        caps.fit(&mut s);
        let mut cfg = Config { resolution: p.resolution, fps: p.fps, ..self.start.clone() };
        cfg.set_encoder_settings(s);
        cfg.sanitize();
        cfg
    }

    // ---- measuring ------------------------------------------------------------------------------

    fn baseline(&mut self) -> Result<(), Stop> {
        let new = self.bench.baseline()?;
        let old = &self.yard.base;
        let differ = |a: f64, b: f64| if a.max(b) > 0.0 { (a - b).abs() / a.max(b) * 100.0 } else { 0.0 };
        let (fps, low) = (differ(old.game_fps, new.game_fps), differ(old.game_low, new.game_low));
        self.yard.noise = (self.yard.noise.0.max(fps).min(3.0), self.yard.noise.1.max(low).min(8.0));
        let result = format!("{:.0} fps, slowest moments {:.0} fps", new.game_fps, new.game_low);
        self.steps.push(Step { what: "The game without recording".into(), result, ok: true });
        self.yard.base = new;
        self.since_base = 0;
        Ok(())
    }

    fn measure(&mut self, cfg: &Config, what: &str, long: bool) -> Result<(Measured, Judgement), Stop> {
        if self.since_base >= BASE_EVERY {
            self.baseline()?;
        }
        self.since_base += 1;
        let yard = &self.yard;
        let unclear = |m: &Measured| {
            let j = yard.judge(m, cfg);
            (0.75..if j.jumpy { 3.0 } else { 1.35 }).contains(&j.strain)
        };
        let m = self.bench.record(cfg, what, long, &unclear)?;
        let j = self.yard.judge(&m, cfg);
        Ok((m, j))
    }

    fn note(&mut self, what: String, m: &Measured, j: &Judgement) {
        let mut result = match &m.failed {
            Some(e) => format!("Did not work: {e}"),
            None => {
                let mut parts = vec![format!("game {:.0} fps ({:.1}% less)", m.game_fps, self.yard.losses(m).0)];
                parts.extend(m.encoder.map(|v| format!("encoder {v:.0}% busy")));
                parts.push(format!("{:.0} Mbps", m.mbps));
                parts.join(", ")
            }
        };
        if !j.ok() && m.failed.is_none() {
            result = format!("Too much: {}. ({result})", j.why);
        }
        self.steps.push(Step { what, result, ok: j.ok() });
    }

    fn try_out(&mut self, c: Choice) -> Result<Judgement, Stop> {
        if let Some(t) = self.tried.iter().find(|t| t.choice == c) {
            return Ok(t.judged.clone());
        }
        let cfg = self.config(c);
        let what = format!("{}, {}, {}", self.pictures[c.picture].name(), c.encoder.label(), effort_name(&cfg.encoder_settings()));
        let (measured, judged) = self.measure(&cfg, &what, false)?;
        self.note(what, &measured, &judged);
        self.tried.push(Tried { choice: c, measured, judged: judged.clone() });
        Ok(judged)
    }

    // ---- the steps ------------------------------------------------------------------------------

    /// The smallest recording there is. Also throws out encoders that don't start.
    fn floor(&mut self, encoders: &mut Vec<VideoEncoderKind>) -> Result<(), Stop> {
        loop {
            let resolution = if self.pc.native.1 > 480 { Resolution::P480 } else { Resolution::Native };
            let mut cfg = Config { resolution, fps: 30, ..self.start.clone() };
            cfg.set_encoder_settings(efforts(&self.caps(encoders[0])).0[0].clone());
            let what = "The smallest possible recording";
            let (m, _) = self.measure(&cfg, what, false)?;
            if let Some(e) = &m.failed {
                self.steps.push(Step { what: format!("{what}, {}", encoders[0].label()), result: format!("Did not work: {e}"), ok: false });
                let out = encoders.remove(0);
                if encoders.is_empty() && out == VideoEncoderKind::X264 {
                    return Err(Stop::Failed(format!("Recording doesn't work on this PC: {e}")));
                }
                if encoders.is_empty() {
                    encoders.push(VideoEncoderKind::X264);
                }
                continue;
            }
            let (fps, low) = self.yard.losses(&m);
            // One bad measurement must not turn into a blank cheque.
            self.yard.floor = (fps.min(15.0), low.min(25.0));
            let result = format!("game {:.0} fps ({fps:.1}% less): the part no setting can change", m.game_fps);
            self.steps.push(Step { what: what.into(), result, ok: true });
            return Ok(());
        }
    }

    /// What the user has now costs this much, in percent of the game's fps.
    fn current(&mut self) -> Result<Option<f64>, Stop> {
        let cfg = self.start.clone();
        let (m, j) = self.measure(&cfg, "Your current settings", false)?;
        self.note("Your current settings".into(), &m, &j);
        Ok(m.failed.is_none().then(|| self.yard.losses(&m).0))
    }

    /// The best picture that fits, and the effort it was tried with.
    fn find_picture(&mut self, encoders: &mut Vec<VideoEncoderKind>) -> Result<Option<Choice>, Stop> {
        // How much the last failure was over the limit, and at how many pixels.
        let mut failed: Option<(f64, f64)> = None;
        for picture in 0..self.pictures.len() {
            let pixels = self.pictures[picture].pixels();
            // The lightest effort takes a little more than half the work of the normal one.
            let hopeless = failed.is_some_and(|(load, at)| load * pixels / at > 1.8);
            if hopeless && picture + 1 < self.pictures.len() {
                continue;
            }
            let mut best: Option<(Choice, Judgement)> = None;
            for encoder in encoders.clone() {
                let c = Choice { encoder, picture, effort: efforts(&self.caps(encoder)).1 };
                let j = self.try_out(c)?;
                if j.ok() {
                    self.explain_picture(picture);
                    return Ok(Some(c));
                }
                let broken = self.tried.last().is_some_and(|t| t.choice == c && t.measured.failed.is_some());
                if broken && encoders.len() > 1 {
                    encoders.retain(|e| *e != encoder);
                }
                let encoder_bound = j.encoder_bound;
                if best.as_ref().is_none_or(|b| j.strain < b.1.strain) {
                    best = Some((c, j));
                }
                if !encoder_bound {
                    break; // the game suffers from the capture itself; another encoder won't change that
                }
            }
            let Some((c, j)) = best else { continue };
            if j.load < 2.5 {
                let light = Choice { effort: 0, ..c };
                if self.try_out(light)?.ok() {
                    self.explain_picture(picture);
                    return Ok(Some(light));
                }
            }
            failed = Some((j.load, pixels));
        }
        Ok(None)
    }

    fn explain_picture(&mut self, picture: usize) {
        let name = self.pictures[picture].name();
        if picture == 0 {
            self.reasons.push(format!("{name}: your PC has room for the best picture that was allowed."));
            return;
        }
        let why = self.tried.iter().rev().find(|t| t.choice.picture < picture && t.measured.failed.is_none()).map(|t| (self.pictures[t.choice.picture].name(), t.judged.why.clone()));
        self.reasons.push(match why {
            Some((more, why)) => format!("{name}: with {more}, {why}."),
            None => format!("{name} is the best picture that worked."),
        });
    }

    /// The one that came closest, when nothing fits.
    fn gentlest(&self) -> Choice {
        let working = self.tried.iter().filter(|t| t.measured.failed.is_none());
        let best = working.min_by(|a, b| a.judged.strain.total_cmp(&b.judged.strain));
        best.map_or(Choice { encoder: VideoEncoderKind::X264, picture: self.pictures.len() - 1, effort: 0 }, |t| t.choice)
    }

    fn raise_effort(&mut self, found: Choice) -> Result<Choice, Stop> {
        let (list, normal) = efforts(&self.caps(found.encoder));
        // More effort looks a little better, but not if the clip gets less smooth for it.
        let now = self.tried.iter().find(|t| t.choice == found).map_or(0.0, |t| t.measured.repeated);
        self.yard.repeats = (now + 0.02).clamp(0.03, 0.10);
        // Known to fit, and known (or taken) not to.
        let mut fits = found.effort;
        let mut too_much = if found.effort < normal { normal } else { list.len() };
        while too_much - fits > 1 {
            let middle = (fits + too_much) / 2;
            if self.try_out(Choice { effort: middle, ..found })?.ok() {
                fits = middle;
            } else {
                too_much = middle;
            }
        }
        let name = effort_name(&list[fits]);
        self.reasons.push(if too_much == list.len() {
            format!("{name}: the most careful encoding there is, and your PC still has room.")
        } else {
            let next = Choice { effort: too_much, ..found };
            let why = self.tried.iter().find(|t| t.choice == next).map_or("it is too much".to_string(), |t| t.judged.why.clone());
            format!("{name}: one step more ({}), and {why}.", effort_name(&list[too_much]))
        });
        Ok(Choice { effort: fits, ..found })
    }

    /// Better quality only makes files larger, so it follows from the bitrate that was measured.
    fn choose_quality(&mut self, c: Choice) {
        let cfg = self.config(c);
        let f = fields(cfg.video_encoder, cfg.rate_control);
        let most = self.ceiling(c.encoder.codec(), &self.pictures[c.picture]) as f64;
        if f.bitrate {
            self.reasons.push(format!("Bitrate {} Mbps, so that a clip stays below your size limit.", cfg.bitrate_kbps / 1000));
            return;
        }
        let Some(t) = self.tried.iter().find(|t| t.choice == c).filter(|t| t.measured.mbps > 0.1) else { return };
        let measured = t.measured.mbps * 1000.0;
        // Six steps double the size. (Compared at 51 steps; AV1's own scale is converted later.)
        let room = (6.0 * (most * 0.85 / measured).log2()).floor() as i32;
        let better = if self.answers.priority == Priority::Clips { 4 } else { 2 };
        // At its ceiling the encoder lowers the quality by itself, and only where it has to.
        let worse = if f.max_bitrate { 0 } else { 8 };
        self.quality = (-room).clamp(-better, worse);
        self.reasons.push(match self.quality {
            q if q < 0 => format!("Higher quality than normal: the fast test scene took {:.0} Mbps, which leaves room for it.", t.measured.mbps),
            0 => format!("Normal quality: the fast test scene took {:.0} Mbps, and up to {:.0} fit your limits.", t.measured.mbps, most / 1000.0),
            _ => format!("Slightly lower quality than normal, because the fast test scene took {:.0} Mbps and only {:.0} fit your limits.", t.measured.mbps, most / 1000.0),
        });
    }

    fn confirm(&mut self, mut c: Choice) -> Result<(Choice, Tried), Stop> {
        let mut best: Option<Tried> = None;
        self.since_base = BASE_EVERY; // the final figures deserve a fresh comparison
        let mut repeated = false;
        for _ in 0..4 {
            let cfg = self.config(c);
            let (measured, judged) = self.measure(&cfg, "Checking the result", true)?;
            let what = format!("Check: {}, {}, {}", self.pictures[c.picture].name(), c.encoder.label(), effort_name(&cfg.encoder_settings()));
            self.note(what, &measured, &judged);
            // It passed once already, so only a clear failure counts.
            let holds = judged.strain <= 1.15;
            // Nothing is near its limit, and yet it failed? Then something else may have got in the way.
            let odd = !holds && measured.failed.is_none() && judged.load <= 1.0;
            let t = Tried { choice: c, measured, judged };
            if best.as_ref().is_none_or(|b| holds || t.judged.strain < b.judged.strain) {
                best = Some(t);
            }
            if let Some(factor) = self.too_large(&best) {
                self.trim *= factor;
                self.steps.push(Step { what: "Size of the saved clip".into(), result: "Larger than your limit, so the bitrate goes down".into(), ok: false });
                best = None;
                continue;
            }
            if holds {
                break;
            }
            if odd && !repeated {
                repeated = true;
                continue;
            }
            let normal = efforts(&self.caps(c.encoder)).1;
            let next = match c.effort {
                0 if c.picture + 1 < self.pictures.len() => Choice { picture: c.picture + 1, ..c },
                0 => break,
                e if e > normal => Choice { effort: normal, ..c },
                e => Choice { effort: e / 2, ..c },
            };
            c = next;
        }
        let Some(best) = best else {
            return Err(Stop::Failed("Clips stay larger than your size limit, whatever the bitrate. Allow a larger size.".into()));
        };
        Ok((best.choice, best))
    }

    /// The factor that brings the saved clip below the user's limit, if it is above it.
    fn too_large(&self, t: &Option<Tried>) -> Option<f64> {
        let (limit, clip) = (self.answers.size_limit?, t.as_ref()?.measured.clip.as_ref()?);
        let ratio = clip.mb_for(limit.seconds) / limit.mb as f64;
        (clip.problem.is_none() && ratio > 1.0).then(|| (0.95 / ratio).max(0.3))
    }

    fn finish(mut self, c: Choice, last: Tried, before: Option<f64>) -> Result<Outcome, Stop> {
        if let Some(e) = &last.measured.failed {
            return Err(Stop::Failed(format!("Recording didn't work reliably: {e}")));
        }
        let config = self.config(c);
        let cost_after = loss(self.yard.base.game_fps, last.measured.game_fps);
        let caution = if last.judged.strain > 1.15 {
            Some(format!("Recording is hard work for this PC: even with these settings, {}. They are the ones that came closest.", last.judged.why))
        } else {
            // Within the limits only because no setting can do better.
            (cost_after > 10.0).then(|| format!("Recording costs games on this PC about {cost_after:.0}% of their fps, and lighter settings hardly change that. Pause recording when you need every frame."))
        };
        let f = fields(config.video_encoder, config.rate_control);
        let clip_seconds = self.answers.size_limit.map_or(config.replay_seconds, |l| l.seconds);
        let kbps = f.max_bitrate.then_some(config.max_bitrate_kbps).or(f.bitrate.then_some(config.bitrate_kbps));
        let clip_mb = kbps.map(|k| ((k as u64 + config.audio_bps() / 1000) * clip_seconds as u64).div_ceil(8000) as u32);
        let mut caution = caution;
        let mut busy_clip_mb = None;
        if let Some(clip) = &last.measured.clip {
            if let Some(e) = &clip.problem {
                caution = Some([caution.unwrap_or_default(), format!("The test clip was not right: {e}")].join(" ").trim().to_string());
            } else {
                let mb = clip.mb_for(clip_seconds).ceil() as u32;
                busy_clip_mb = Some(mb);
                self.reasons.push(format!(
                    "A test clip of {:.0} s was saved to your folder in {:.1} s to check it: {:.0} MB, so {clip_seconds} s of such fast action take about {mb} MB. It was deleted again.",
                    clip.seconds, clip.save_ms as f64 / 1000.0, clip.bytes as f64 / 1e6
                ));
            }
            if clip.silent {
                caution = Some([caution.unwrap_or_default(), "The test clip had no sound although sound is switched on. Check your playback device.".into()].join(" ").trim().to_string());
            }
        }
        // The last word on what was decided, if the check changed it.
        if let Some(first) = self.steps.iter().find(|s| s.what.starts_with("Check: ") && !s.ok) {
            let name = format!("{}, {}", self.pictures[c.picture].name(), effort_name(&config.encoder_settings()));
            if !first.what.ends_with(&effort_name(&config.encoder_settings())) || !first.what.contains(&self.pictures[c.picture].name()) {
                self.reasons.push(format!("The longer check at the end was too much for the first choice, so it was lowered to {name}. {}", first.result));
            }
        }
        Ok(Outcome {
            caution,
            reasons: self.reasons,
            clip_mb,
            clip_seconds,
            busy_clip_mb,
            game_fps: self.yard.base.game_fps,
            cost_before: before,
            cost_after,
            after: last.measured,
            steps: self.steps,
            config,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use VideoEncoderKind as Enc;

    /// A made-up PC.
    struct Fake {
        game_fps: f64,
        /// Percent of the game's fps that any capture costs.
        capture: f64,
        /// Megapixels per second the encoder manages with the normal effort.
        encoder: f64,
        /// Percent of the game's fps lost when the encoder is full.
        drag: f64,
        /// An encoder that refuses to start.
        broken: Option<Enc>,
        /// Mbps the scene takes at 1080p60 in normal quality.
        mbps: f64,
        /// The figures jump by this many percent.
        jitter: f64,
        runs: Cell<u32>,
        recorded: Vec<Config>,
        /// So many of the last checks show many repeated frames for no reason.
        blips: Cell<u32>,
        /// Share of repeated frames with look-ahead.
        repeats: f64,
        /// How much larger than the ceiling clips really come out.
        overshoot: f64,
        cancel_after: u32,
    }

    impl Default for Fake {
        fn default() -> Self {
            Fake { game_fps: 160.0, capture: 1.0, encoder: 1500.0, drag: 4.0, broken: None, mbps: 25.0, jitter: 0.0, runs: Cell::new(0), recorded: Vec::new(), cancel_after: 1000, overshoot: 1.0, repeats: 0.0, blips: Cell::new(0) }
        }
    }

    impl Fake {
        fn wobble(&self) -> f64 {
            self.runs.set(self.runs.get() + 1);
            1.0 + if self.runs.get() % 2 == 0 { self.jitter } else { -self.jitter } / 200.0
        }

        fn game(&self, loss: f64) -> Measured {
            let fps = self.game_fps * (1.0 - loss / 100.0) * self.wobble();
            Measured { game_fps: fps, game_low: fps * 0.7, ..Measured::default() }
        }
    }

    const NATIVE: (u32, u32) = (2560, 1440);

    impl Bench for Fake {
        fn baseline(&mut self) -> Result<Measured, Stop> {
            Ok(self.game(0.0))
        }

        fn record(&mut self, cfg: &Config, _: &str, long: bool, _: &dyn Fn(&Measured) -> bool) -> Result<Measured, Stop> {
            if self.runs.get() > self.cancel_after {
                return Err(Stop::Cancelled);
            }
            let mut clean = cfg.clone();
            clean.sanitize();
            assert_eq!(&clean, cfg, "only valid settings are ever tried");
            self.recorded.push(cfg.clone());
            if self.broken == Some(cfg.video_encoder) {
                return Ok(Measured { failed: Some("no".into()), ..Measured::default() });
            }
            let (w, h) = cfg.output_size(NATIVE.0, NATIVE.1);
            let s = cfg.encoder_settings();
            let presets = s.encoder.presets();
            let preset = presets.iter().position(|p| p.0 == s.preset).unwrap() as f64;
            let normal = EncoderSettings::defaults(s.encoder);
            let normal = presets.iter().position(|p| p.0 == normal.preset).unwrap() as f64;
            let effort = 1.25f64.powf(preset - normal) * if s.lookahead { 1.15 } else { 1.0 };
            let pixels = w as f64 * h as f64 * cfg.fps as f64 / 1e6;
            let busy = pixels * effort / self.encoder * 100.0;
            let mut m = self.game(self.capture + self.drag * busy.min(150.0) / 100.0);
            m.encoder = s.encoder.is_hardware().then_some(busy.min(100.0));
            m.cpu = Some(if s.encoder.is_hardware() { 1.0 } else { busy.min(100.0) });
            m.lost = (1.0 - 100.0 / busy.max(100.0)).max(0.0);
            m.encode_ms = Some(1.0);
            m.mbps = self.mbps * pixels / 124.4;
            if fields(s.encoder, s.rate_control).max_bitrate {
                m.mbps = m.mbps.min(s.max_bitrate_kbps as f64 / 1000.0);
            }
            if s.lookahead {
                m.repeated = self.repeats;
            }
            if long && self.blips.get() > 0 {
                self.blips.set(self.blips.get() - 1);
                m.repeated = 0.3;
            }
            if long {
                let kbps = if fields(s.encoder, s.rate_control).bitrate { s.bitrate_kbps as f64 } else { m.mbps * 1000.0 };
                let bytes = (kbps * self.overshoot * 1000.0 + cfg.audio_bps() as f64) * 10.0 / 8.0;
                m.clip = Some(Clip { seconds: 10.0, bytes: bytes as u64, ..Clip::default() });
            }
            Ok(m)
        }
    }

    fn pc(encoders: &[Enc]) -> Machine {
        Machine { native: NATIVE, refresh_hz: 144, gpu_vendor: 0x10DE, ram_mb: 32_768, encoders: encoders.iter().map(|&k| EncoderCaps::full(k)).collect() }
    }

    fn nvidia() -> Machine {
        pc(&[Enc::NvencH264, Enc::NvencHevc, Enc::NvencAv1, Enc::X264])
    }

    fn run(fake: &mut Fake, pc: &Machine, answers: &Answers) -> Outcome {
        run_from(fake, pc, answers, &Config::default())
    }

    fn run_from(fake: &mut Fake, pc: &Machine, answers: &Answers, start: &Config) -> Outcome {
        let o = match search(fake, pc, start, answers) {
            Ok(o) => o,
            Err(Stop::Failed(e)) => panic!("{e}"),
            Err(Stop::Cancelled) => panic!("cancelled"),
        };
        let text = o.steps.iter().map(|s| format!("{} {}: {}\n", s.ok, s.what, s.result)).collect::<String>();
        eprintln!("--\n{text}{:#?} {:?}", o.reasons, o.caution);
        assert!(fake.recorded.len() <= 16, "that takes too long: {}", fake.recorded.len());
        o
    }

    #[test]
    fn a_strong_pc_gets_everything() {
        let mut fake = Fake { encoder: 4000.0, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &Answers { priority: Priority::Clips, ..Answers::default() });
        let c = &o.config;
        assert_eq!((c.fps, c.resolution, c.video_encoder), (120, Resolution::Native, Enc::NvencH264));
        assert_eq!((c.preset.as_str(), c.lookahead), ("p7", true));
        assert!(c.target_quality < 20 && o.caution.is_none());
        assert!(fake.recorded.len() <= 7, "{}", fake.recorded.len());
    }

    #[test]
    fn a_pc_that_cannot_do_120_is_stepped_down_as_the_user_prefers() {
        let weak = || Fake { encoder: 200.0, ..Fake::default() }; // 1440p60 takes 221, 1080p120 249, 1440p120 442
        let smooth = run(&mut weak(), &nvidia(), &Answers::default()).config;
        assert_eq!((smooth.fps, smooth.resolution), (120, Resolution::P1080));
        let sharp = run(&mut weak(), &nvidia(), &Answers { prefer_smooth: false, ..Answers::default() }).config;
        assert_eq!((sharp.fps, sharp.resolution), (60, Resolution::Native));
    }

    #[test]
    fn smooth_games_get_more_headroom_than_best_clips() {
        let load = |priority| {
            let mut fake = Fake { encoder: 900.0, ..Fake::default() };
            run(&mut fake, &nvidia(), &Answers { priority, ..Answers::default() }).after.encoder.unwrap()
        };
        assert!(load(Priority::Games) < load(Priority::Clips));
        assert!(load(Priority::Games) <= 60.0 * 1.15);
    }

    #[test]
    fn a_very_weak_pc_gets_the_lightest_and_an_honest_answer() {
        let mut fake = Fake { encoder: 12.0, drag: 40.0, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &Answers::default());
        assert!(o.caution.is_some());
        assert_eq!((o.config.fps, o.config.resolution), (30, Resolution::P480));
    }

    #[test]
    fn the_price_of_capturing_does_not_ruin_the_quality() {
        // 9 % are gone whatever the settings: more than the budget, but nothing can be done about it
        let mut fake = Fake { capture: 9.0, encoder: 3000.0, drag: 2.0, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &Answers::default());
        assert_eq!((o.config.fps, o.config.resolution), (120, Resolution::Native));
        assert!(o.caution.is_none() && o.cost_after > 8.0);
    }

    #[test]
    fn varying_figures_do_not_lead_astray() {
        let mut fake = Fake { jitter: 3.0, encoder: 3000.0, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &Answers::default());
        assert_eq!((o.config.fps, o.config.resolution), (120, Resolution::Native));
    }

    #[test]
    fn a_size_limit_is_kept() {
        for (mb, seconds) in [(10, 60), (50, 60), (100, 30), (500, 60)] {
            for encoders in [vec![Enc::NvencH264], vec![Enc::AmfH264], vec![Enc::QsvH264], vec![Enc::X264]] {
                let answers = Answers { size_limit: Some(SizeLimit { mb, seconds }), ..Answers::default() };
                let o = run(&mut Fake::default(), &pc(&encoders), &answers);
                let c = &o.config;
                let s = c.encoder_settings();
                let f = fields(s.encoder, s.rate_control);
                let kbps = if f.max_bitrate { s.max_bitrate_kbps } else { s.bitrate_kbps } as u64;
                assert!(f.max_bitrate || f.bitrate, "{encoders:?}: {:?} has no limit", s.rate_control);
                let size = (kbps * 1000 + c.audio_bps()) * seconds as u64 / 8_000_000;
                assert!(size <= mb as u64, "{encoders:?}: {size} MB instead of {mb}");
                assert!(o.clip_mb.unwrap() <= mb);
            }
        }
        // tiny clips are small pictures instead of blocky ones
        let answers = Answers { size_limit: Some(SizeLimit { mb: 25, seconds: 60 }), ..Answers::default() };
        assert!(run(&mut Fake::default(), &nvidia(), &answers).config.output_size(NATIVE.0, NATIVE.1).1 < 1440);
    }

    #[test]
    fn one_disturbance_in_the_last_check_changes_nothing() {
        let last = |blips| run(&mut Fake { blips: Cell::new(blips), ..Fake::default() }, &nvidia(), &Answers::default());
        let (calm, disturbed, bad) = (last(0), last(1), last(3));
        assert_eq!(calm.config, disturbed.config);
        assert_ne!(calm.config, bad.config);
        assert!(bad.reasons.iter().any(|r| r.contains("lowered to")), "{:?}", bad.reasons);
    }

    #[test]
    fn a_smooth_clip_matters_more_than_effort() {
        let look_ahead = |repeats| run(&mut Fake { encoder: 1e6, repeats, ..Fake::default() }, &nvidia(), &Answers::default()).config.lookahead;
        assert!(look_ahead(0.01));
        assert!(!look_ahead(0.08));
    }

    #[test]
    fn a_saved_clip_that_is_too_large_lowers_the_bitrate() {
        let answers = Answers { size_limit: Some(SizeLimit { mb: 100, seconds: 60 }), ..Answers::default() };
        let mut fake = Fake { overshoot: 1.3, mbps: 200.0, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &answers);
        assert!(o.busy_clip_mb.unwrap() <= 100, "{:?}", o.busy_clip_mb);
        assert!(o.steps.iter().any(|s| s.what.contains("saved clip") && !s.ok));
    }

    #[test]
    fn the_replay_fits_into_memory() {
        for (auto_memory, max_memory_mb, ram_mb, replay_seconds) in [(true, 2048, 8192, 300), (false, 512, 32_768, 60), (true, 2048, 32_768, 60)] {
            let start = Config { auto_memory, max_memory_mb, replay_seconds, ..Config::default() };
            let pc = Machine { ram_mb, ..nvidia() };
            let c = run_from(&mut Fake::default(), &pc, &Answers::default(), &start).config;
            let plan = c.memory_plan(c.output_size(NATIVE.0, NATIVE.1), ram_mb);
            assert_eq!(plan.covers_secs, replay_seconds, "{plan:?}");
        }
    }

    #[test]
    fn newer_codecs_only_when_they_are_welcome_and_fit_the_format() {
        let modern = Answers { plays_everywhere: false, ..Answers::default() };
        let encoder = |a: &Answers, format, broken| {
            let start = Config { record_format: format, ..Config::default() };
            run_from(&mut Fake { broken, ..Fake::default() }, &nvidia(), a, &start).config.video_encoder
        };
        assert_eq!(encoder(&Answers::default(), RecordFormat::HybridMp4, None), Enc::NvencH264);
        assert_eq!(encoder(&modern, RecordFormat::HybridMp4, None), Enc::NvencAv1);
        assert_eq!(encoder(&modern, RecordFormat::HybridMov, None), Enc::NvencHevc);
        assert_eq!(encoder(&modern, RecordFormat::HybridMp4, Some(Enc::NvencAv1)), Enc::NvencHevc);
        assert_eq!(encoder(&Answers::default(), RecordFormat::HybridMp4, Some(Enc::NvencH264)), Enc::X264);
    }

    #[test]
    fn slow_monitors_games_and_wishes_limit_the_frame_rate() {
        let fps = |fake: &mut Fake, hz, max_fps| {
            let o = run(fake, &Machine { refresh_hz: hz, ..nvidia() }, &Answers { max_fps, ..Answers::default() });
            // (the user's own settings are measured too)
            assert!(fake.recorded.iter().all(|c| c.fps <= o.config.fps.max(60)));
            o.config.fps
        };
        assert_eq!(fps(&mut Fake::default(), 60, 120), 60);
        assert_eq!(fps(&mut Fake::default(), 144, 60), 60);
        assert_eq!(fps(&mut Fake { game_fps: 70.0, ..Fake::default() }, 144, 120), 60);
        assert_eq!(fps(&mut Fake { game_fps: 24.0, ..Fake::default() }, 144, 120), 30);
    }

    #[test]
    fn very_wide_monitors() {
        let wide = Machine { native: (5120, 1440), ..nvidia() };
        let c = run(&mut Fake { encoder: 9000.0, ..Fake::default() }, &wide, &Answers::default()).config;
        assert!(c.output_size(5120, 1440).0 <= 4096, "H.264 can't be wider");
    }

    #[test]
    fn nothing_personal_is_ever_changed() {
        let mine = Config {
            hotkey: "Alt+F9".into(),
            pause_hotkey: String::new(),
            save_dir: "X:\\clips".into(),
            file_prefix: "mine".into(),
            replay_seconds: 95,
            capture_mic: true,
            separate_mic_track: true,
            mic_boost_percent: 130,
            audio_bitrate_kbps: 320,
            auto_memory: false,
            max_memory_mb: 3000,
            keyint_sec: 3,
            custom_encoder_options: "aq-strength=12".into(),
            cpu_priority: crate::config::CpuPriority::High,
            monitor: 1,
            notify_sound: false,
            ..Config::default()
        };
        let o = run_from(&mut Fake::default(), &nvidia(), &Answers { plays_everywhere: true, ..Answers::default() }, &mine);
        let mut merged = mine.clone();
        merge(&mut merged, &o.config);
        assert_eq!(merged, o.config, "the search itself changed something else too");
        let allowed = ["resolution", "fps", "video_encoder", "rate_control", "bitrate_kbps", "max_bitrate_kbps", "cqp", "target_quality", "preset", "tuning", "multipass", "profile", "lookahead", "adaptive_quantization", "b_frames"];
        for key in crate::debug::checks::changed_keys(&mine, &merged) {
            assert!(allowed.contains(&key.as_str()), "{key} was changed");
        }
    }

    #[test]
    fn the_result_is_checked_and_corrected() {
        /// Slower once it has run for a while.
        struct Tiring(Fake);
        impl Bench for Tiring {
            fn baseline(&mut self) -> Result<Measured, Stop> {
                self.0.baseline()
            }
            fn record(&mut self, cfg: &Config, what: &str, long: bool, unclear: &dyn Fn(&Measured) -> bool) -> Result<Measured, Stop> {
                if long && self.0.encoder > 1000.0 {
                    self.0.encoder /= 2.0;
                }
                self.0.record(cfg, what, long, unclear)
            }
        }
        let Ok(o) = search(&mut Tiring(Fake { encoder: 1200.0, ..Fake::default() }), &nvidia(), &Config::default(), &Answers::default()) else { panic!() };
        assert!(o.after.encoder.unwrap() <= 75.0 * 1.15, "{:?}", o.after);
        assert!(o.steps.iter().filter(|s| s.what.starts_with("Check")).count() > 1);
    }

    #[test]
    fn cancelling_ends_the_search() {
        let mut fake = Fake { cancel_after: 5, ..Fake::default() };
        assert!(matches!(search(&mut fake, &nvidia(), &Config::default(), &Answers::default()), Err(Stop::Cancelled)));
    }

    #[test]
    fn efforts_only_use_what_the_graphics_card_has() {
        for k in Enc::ALL {
            let full = EncoderCaps::full(k);
            let old = EncoderCaps { max_b_frames: 0, lookahead: false, ultra_high_quality: false, adaptive_quantization: false, ..full.clone() };
            for caps in [full, old] {
                let (list, normal) = efforts(&caps);
                assert!(normal < list.len());
                for s in &list {
                    let mut clean = s.clone();
                    clean.sanitize();
                    caps.fit(&mut clean);
                    assert_eq!(&clean, s);
                }
                assert!(list.windows(2).all(|w| w[0] != w[1]));
            }
        }
    }

    #[test]
    fn requests_and_replies_survive_the_trip() {
        let answers = Answers { size_limit: Some(SizeLimit { mb: 50, seconds: 60 }), ..Answers::default() };
        let outcome = run(&mut Fake::default(), &nvidia(), &answers);
        let request = super::super::Request { answers, config: outcome.config.clone() };
        assert_eq!(toml::from_str::<super::super::Request>(&toml::to_string(&request).unwrap()).unwrap(), request);
        for reply in [super::super::Reply { outcome: Some(outcome), report: None, problem: None }, super::super::Reply::default()] {
            assert_eq!(toml::from_str::<super::super::Reply>(&toml::to_string(&reply).unwrap()).unwrap(), reply);
        }
    }
}
