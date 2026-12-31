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
//!   5. The encoder's options (preset, multipass, adaptive quantization, look-ahead, B-frames, tuning) with
//!      the picture fixed, in all combinations. A failure also rules out everything that asks for at
//!      least as much of every option, and a success everything that looks worse, so a handful of tries
//!      is enough. It matters to try them apart: a single option can be what a PC can't do.
//!   6. The other GPU priority, which stays only if it clearly helps.
//!   7. The quality level. It decides the file size and costs the PC next to nothing, so it is worked
//!      out from the bitrates measured on the way, and from the size limit and memory.
//!   8. The result once more, for longer. If it doesn't hold, one step down and again.
//!   9. The result in a slower game. This only goes into the report: what gets lost there is mostly up to
//!      Windows, but the user should know.
//!
//! The game alone is measured again before every recording. A graphics card that warms up slows down by
//! more than two settings differ, and would make whatever comes later look worse.

use crate::config::{Config, GpuPriority, Resolution};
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
    /// Makes the game run at about so many fps, like a more demanding one, until `speed_up`.
    fn slow_down(&mut self, fps: f64) -> Result<(), Stop>;
    fn speed_up(&mut self) -> Result<(), Stop>;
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
            // Also when no frame is late yet: HEVC with adaptive quantization at 7.6 of 8.3 ms was fine in a game
            // at 220 fps, and lost a third of the frames in a heavier one at 120.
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
/// (hotkeys, folders, sound, monitor, replay length, memory, CPU priority, ...) stays as it is in `into`.
pub fn merge(into: &mut Config, from: &Config) {
    into.resolution = from.resolution;
    into.fps = from.fps;
    into.gpu_priority = from.gpu_priority;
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

/// Position in one of the lists of choices, which all go from the lightest to the heaviest.
fn rank(list: &[crate::encopts::Choice], value: &str) -> usize {
    list.iter().position(|c| c.0 == value).unwrap_or(0)
}

/// How good the picture gets at the same file size, roughly in percent of bitrate saved. These are rules
/// of thumb, not measurements: they only decide which of two combinations that both work is preferred.
fn looks(s: &EncoderSettings) -> f64 {
    let preset = rank(s.encoder.presets(), &s.preset);
    if s.encoder.family() != Family::Nvenc {
        return preset as f64 * 2.0 + if s.b_frames > 0 { 3.0 } else { 0.0 };
    }
    let on = |yes: bool, points: f64| if yes { points } else { 0.0 };
    [0.0, 3.0, 5.0, 8.0, 10.0, 11.5, 12.5][preset.min(6)]
        + [0.0, 1.5, 2.5][rank(MULTIPASS, &s.multipass).min(2)]
        + on(s.adaptive_quantization, 4.0)
        + on(s.b_frames > 0, 4.0)
        + on(s.lookahead, 2.0)
        + on(s.tuning == "uhq", 5.0)
}

/// `b` failed, `strain` times over the limit. Can `a` be left out? A second pass and look-ahead sometimes make
/// the encoder's work more even (P7 repeated 26 % of the frames with one pass and 17 % with two full ones), so
/// after a narrow failure only the same with more of the other options is hopeless too.
fn hopeless(a: &EncoderSettings, b: &EncoderSettings, strain: f64) -> bool {
    at_least(a, b) && (strain > NARROW || (a.multipass == b.multipass && a.lookahead == b.lookahead))
}

/// Does `a` ask for at least as much as `b` in every option?
fn at_least(a: &EncoderSettings, b: &EncoderSettings) -> bool {
    rank(a.encoder.presets(), &a.preset) >= rank(b.encoder.presets(), &b.preset)
        && rank(MULTIPASS, &a.multipass) >= rank(MULTIPASS, &b.multipass)
        && a.adaptive_quantization >= b.adaptive_quantization
        && a.lookahead >= b.lookahead
        && a.b_frames >= b.b_frames
        && (a.tuning == "uhq") >= (b.tuning == "uhq")
}

/// All combinations worth trying, from the lightest to the best looking, and which of them is the normal
/// one. Settings the graphics card doesn't have are left out.
fn efforts(caps: &EncoderCaps) -> (Vec<EncoderSettings>, usize) {
    let normal = EncoderSettings::defaults(caps.kind);
    let with = |preset: &str| EncoderSettings { preset: preset.into(), ..normal.clone() };
    let presets = caps.kind.presets();
    let mut all = vec![normal.clone()];
    match caps.kind.family() {
        Family::Nvenc => {
            for (preset, _) in presets {
                for (multipass, _) in MULTIPASS {
                    for options in 0..8 {
                        let on = |bit: u32| options >> bit & 1 == 1;
                        all.push(EncoderSettings {
                            multipass: (*multipass).into(),
                            adaptive_quantization: on(0),
                            b_frames: if on(1) { 2 } else { 0 },
                            lookahead: on(2),
                            ..with(preset)
                        });
                    }
                }
            }
            if caps.ultra_high_quality && caps.kind.tunings().iter().any(|t| t.0 == "uhq") {
                for preset in ["p5", "p6", "p7"] {
                    for multipass in ["qres", "fullres"] {
                        all.push(EncoderSettings { tuning: "uhq".into(), b_frames: 4, multipass: multipass.into(), lookahead: true, ..with(preset) });
                    }
                }
            }
        }
        Family::Amf => {
            for (preset, _) in presets {
                all.extend([0, 2].map(|b_frames| EncoderSettings { b_frames, ..with(preset) }));
            }
        }
        // The slower ones take far too much of the processor next to a game.
        Family::X264 => all.extend(presets[..6].iter().map(|p| with(p.0))),
        _ => all.extend(presets.iter().map(|p| with(p.0))),
    }
    let fit = |mut s: EncoderSettings| {
        caps.fit(&mut s);
        s
    };
    let mut list: Vec<EncoderSettings> = Vec::new();
    for s in all.into_iter().map(fit) {
        if !list.contains(&s) {
            list.push(s);
        }
    }
    list.sort_by(|a, b| looks(a).total_cmp(&looks(b)));
    let normal = fit(normal);
    let at = list.iter().position(|s| *s == normal).unwrap_or(0);
    (list, at)
}

fn effort_name(s: &EncoderSettings) -> String {
    let preset = s.encoder.presets().iter().find(|p| p.0 == s.preset).map_or(s.preset.as_str(), |p| p.1);
    let mut name = preset.split(':').next().unwrap_or(preset).to_string();
    if s.encoder.family() == Family::Nvenc {
        let passes = match s.multipass.as_str() { "qres" => "two passes", "fullres" => "two full passes", _ => "" };
        let extras = [
            (s.tuning == "uhq", "Ultra High Quality"),
            (!passes.is_empty(), passes),
            (s.adaptive_quantization, "adaptive quantization"),
            (s.b_frames > 0, "B-frames"),
            (s.lookahead, "look-ahead"),
        ];
        let extras: Vec<_> = extras.iter().filter(|x| x.0).map(|x| x.1).collect();
        name += &if extras.is_empty() { " without extras".to_string() } else { format!(" with {}", extras.join(", ")) };
    } else if s.encoder.family() == Family::Amf && s.b_frames > 0 {
        name += " with B-frames";
    }
    name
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
    /// Percent of the game's fps, compared with the game alone right before.
    cost: f64,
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
    gpu_priority: GpuPriority,
    steps: Vec<Step>,
    reasons: Vec<String>,
    tried: Vec<Tried>,
}

/// Recordings between two measurements of the game alone: PCs get slower as they warm up.
const BASE_EVERY: u32 = 1;
/// Combinations of encoder options to try at most, each takes about 15 seconds.
const MOST_TRIES: u32 = 8;
/// A combination that looks better by less than this isn't worth trying; see `looks`.
const WORTH_IT: f64 = 1.0;
/// A failure up to this many times over the limit is a narrow one.
const NARROW: f64 = 1.5;
/// Share of repeated frames that is worth mentioning.
const NOTICEABLE: f64 = 0.05;
/// The test scene is faster than most games. Whether more than 60 fps are worth it also depends on those that
/// only just reach the clip's frame rate, so they are tried in one that runs this much faster than the clip.
/// (On some PCs Windows hands over only every second frame of a game: 110 per second of one at 220 fps, but
/// 62 of one at 122 fps, whatever the settings and however busy the graphics card.)
const ORDINARY_GAME: f64 = 1.1;
/// There, twice the frame rate has to bring this many times the new frames: at least half of what it promises.
const WORTH_TWICE: f64 = 1.5;
/// The speed of the slower game the result is tried in, whatever the frame rate of the clip.
const SLOWER_GAME: f64 = 120.0 * ORDINARY_GAME;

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
        gpu_priority: start.gpu_priority,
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
            self.try_priority(choice)?;
        }
        self.choose_quality(choice);
        let (choice, last) = self.confirm(choice)?;
        self.try_slower_game(choice)?;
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
        let mut cfg = Config { resolution: p.resolution, fps: p.fps, gpu_priority: self.gpu_priority, ..self.start.clone() };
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
        // Only the first two follow each other directly; later ones also differ by how warm the PC is.
        if self.steps.is_empty() {
            self.yard.noise = (fps.min(3.0), low.min(8.0));
            let result = format!("{:.0} fps, slowest moments {:.0} fps (measured again before every recording)", new.game_fps, new.game_low);
            self.steps.push(Step { what: "The game without recording".into(), result, ok: true });
        }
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
            (0.85..if j.jumpy { 3.0 } else { 1.2 }).contains(&j.strain)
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
                let share = |v: f64, what: &str| (v >= 0.005).then(|| format!("{:.0}% of the clip's frames {what}", v * 100.0));
                parts.extend(share(m.lost, "lost"));
                parts.extend(share(m.repeated, "repeated"));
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
        let cost = self.yard.losses(&measured).0;
        self.tried.push(Tried { choice: c, measured, judged: judged.clone(), cost });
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
        // More than 60 fps bring too few new frames, which no smaller picture changes.
        let mut too_fast = false;
        for picture in 0..self.pictures.len() {
            if too_fast && self.pictures[picture].fps > 60 {
                continue;
            }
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
                    if !self.worth_its_fps(picture, encoder)? {
                        too_fast = true;
                        break;
                    }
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
            if too_fast {
                continue;
            }
            let Some((c, j)) = best else { continue };
            if j.load < 2.5 {
                let light = Choice { effort: 0, ..c };
                if self.try_out(light)?.ok() {
                    if !self.worth_its_fps(picture, c.encoder)? {
                        too_fast = true;
                        continue;
                    }
                    self.explain_picture(picture);
                    return Ok(Some(light));
                }
                let fps = self.pictures[picture].fps;
                let light = self.tried.last().filter(|t| t.choice == light && t.measured.failed.is_none());
                if let Some(t) = light.filter(|t| fps > 60 && t.measured.repeated > self.yard.repeats) {
                    too_fast = true;
                    let new = fps as f64 * (1.0 - t.measured.repeated);
                    self.reasons.push(format!(
                        "Not {fps} fps: even with the lightest settings, only about {new:.0} of {fps} frames per second were new ones, although the test scene ran at {:.0} fps. Windows doesn't hand over every frame of the game.",
                        t.measured.game_fps
                    ));
                }
            }
            failed = Some((j.load, pixels));
        }
        Ok(None)
    }

    /// More than 60 fps cost bits and work. Does an ordinary game get more new frames for it, or just more
    /// repeats? Both frame rates are tried in one, with the lightest options, so that nothing else counts.
    fn worth_its_fps(&mut self, picture: usize, encoder: VideoEncoderKind) -> Result<bool, Stop> {
        let fps = self.pictures[picture].fps;
        let wish = fps as f64 * ORDINARY_GAME;
        // The test scene itself is hardly faster than that? Then it has shown it already.
        if fps <= 60 || self.yard.base.game_fps < wish * 1.2 {
            return Ok(true);
        }
        let fast = self.config(Choice { encoder, picture, effort: 0 });
        let slow = Config { fps: 60, ..fast.clone() };
        self.bench.slow_down(wish)?;
        let mut new = [0.0; 2];
        let mut game = 0.0;
        let mut failed = false;
        for (new, cfg) in new.iter_mut().zip([&fast, &slow]) {
            let what = format!("A slower game, recorded at {} fps", cfg.fps);
            let m = self.bench.record(cfg, &what, false, &|_| false)?;
            *new = cfg.fps as f64 * (1.0 - m.repeated - m.lost).max(0.0);
            game = m.game_fps;
            failed |= m.failed.is_some();
            let result = m.failed.clone().unwrap_or_else(|| format!("game {:.0} fps, {new:.0} new frames per second in the clip", m.game_fps));
            self.steps.push(Step { what, result, ok: m.failed.is_none() });
        }
        self.bench.speed_up()?;
        self.since_base = BASE_EVERY;
        if failed {
            return Ok(true); // nothing learned
        }
        let [many, few] = new;
        let worth = many >= few * WORTH_TWICE;
        let found = format!("in a game at {game:.0} fps, a {fps} fps clip got {many:.0} new frames per second and a 60 fps clip {few:.0}");
        let clips = self.answers.priority == Priority::Clips;
        self.reasons.push(match (worth, clips) {
            (true, _) => format!("{fps} fps are worth it: {found}."),
            (false, true) => format!("{fps} fps because you want the best clips, but only very fast games gain from it: {found}."),
            (false, false) => format!("Not {fps} fps: {found}. The rest would be repeats, which make a clip larger but not smoother. Only very fast games gain from {fps} fps; if you play those, choose \u{201c}Best clips\u{201d}."),
        });
        Ok(worth || clips)
    }

    fn explain_picture(&mut self, picture: usize) {
        let name = self.pictures[picture].name();
        let fps = self.pictures[picture].fps;
        let found = self.tried.iter().rev().find(|t| t.choice.picture == picture && t.judged.ok());
        let repeated = found.map_or(0.0, |t| t.measured.repeated);
        if picture == 0 {
            self.reasons.push(if repeated < NOTICEABLE {
                format!("{name}: your PC has room for the best picture that was allowed.")
            } else {
                format!("{name}: the best picture that was allowed, and it stays within the limits.")
            });
        }
        if repeated >= NOTICEABLE {
            let new = fps as f64 * (1.0 - repeated);
            self.reasons.push(format!("Not every frame is a new one: about {new:.0} of {fps} per second are, because Windows doesn't hand over every frame of the game."));
        }
        if picture == 0 {
            return;
        }
        let why = self.tried.iter().rev().find(|t| t.choice.picture < picture && t.measured.failed.is_none() && !t.judged.ok()).map(|t| (self.pictures[t.choice.picture].name(), t.judged.why.clone()));
        self.reasons.push(match why {
            Some((more, why)) => format!("{name}: with {more}, {why}."),
            None => format!("{name}: the best picture with that frame rate, and your PC has room for it."),
        });
    }

    /// The one that came closest, when nothing fits.
    fn gentlest(&self) -> Choice {
        let working = self.tried.iter().filter(|t| t.measured.failed.is_none());
        let best = working.min_by(|a, b| a.judged.strain.total_cmp(&b.judged.strain));
        best.map_or(Choice { encoder: VideoEncoderKind::X264, picture: self.pictures.len() - 1, effort: 0 }, |t| t.choice)
    }

    /// The best looking combination of encoder options that fits.
    fn raise_effort(&mut self, found: Choice) -> Result<Choice, Stop> {
        let (list, _) = efforts(&self.caps(found.encoder));
        // More effort looks a little better, but not if the clip gets less smooth for it.
        let now = self.tried.iter().find(|t| t.choice == found).map_or(0.0, |t| t.measured.repeated);
        self.yard.repeats = (now + 0.03).clamp(0.03, 0.10);
        let mut fits = found.effort;
        let mut failed: Vec<(usize, f64)> = self.tried.iter().filter(|t| Choice { effort: found.effort, ..t.choice } == found && !t.judged.ok()).map(|t| (t.choice.effort, t.judged.strain)).collect();
        let mut complete = false;
        for tries in 0..MOST_TRIES {
            let left: Vec<usize> = (fits + 1..list.len())
                .filter(|&i| looks(&list[i]) >= looks(&list[fits]) + WORTH_IT && !failed.iter().any(|&(f, strain)| hopeless(&list[i], &list[f], strain)))
                .collect();
            // The best of all first: a strong PC is done at once. Then halve what is left.
            let Some(&next) = (if tries == 0 { left.last() } else { left.get(left.len() / 2) }) else {
                complete = true;
                break;
            };
            let j = self.try_out(Choice { effort: next, ..found })?;
            if j.ok() {
                fits = next;
            } else {
                failed.push((next, j.strain));
            }
        }
        let name = effort_name(&list[fits]);
        // The least that was too much says best where the limit is.
        let limit = failed.iter().map(|(f, _)| f).filter(|&&f| looks(&list[f]) > looks(&list[fits])).min();
        let why = limit.and_then(|&f| self.tried.iter().find(|t| t.choice == Choice { effort: f, ..found }).map(|t| (f, t.judged.why.clone())));
        self.reasons.push(match why {
            None if complete => format!("{name}: the most careful encoding there is, and your PC still has room."),
            None => format!("{name}: the best combination of encoder options that worked."),
            Some((f, why)) => format!("{name}: the best combination of encoder options that worked. With {}, {why}.", effort_name(&list[f])),
        });
        Ok(Choice { effort: fits, ..found })
    }

    /// Does the graphics card do better when the recorder's work has another priority? On most PCs it makes
    /// no difference, so it only changes for a clear gain. (The processor's isn't tried: LuxReplay needs
    /// less than 1 % of it with a graphics card encoder, and its threads go first anyway.)
    fn try_priority(&mut self, c: Choice) -> Result<(), Stop> {
        let Some((before, cost)) = self.tried.iter().find(|t| t.choice == c).map(|t| (t.measured.clone(), t.cost)) else { return Ok(()) };
        let old = self.gpu_priority;
        let new = if old == GpuPriority::High { GpuPriority::Normal } else { GpuPriority::High };
        let name = |p: GpuPriority| p.label().trim_end_matches(" (default)");
        self.gpu_priority = new;
        let cfg = self.config(c);
        let what = format!("The same with GPU priority {}", name(new));
        let (m, j) = self.measure(&cfg, &what, false)?;
        let new_cost = self.yard.losses(&m).0;
        self.note(what, &m, &j);
        let clear = 1.0 + self.yard.noise.0;
        let bad = |m: &Measured| m.lost + m.repeated;
        let smoother = bad(&m) + 0.02 <= bad(&before) && new_cost <= cost + clear;
        let faster = new_cost + clear <= cost && bad(&m) <= bad(&before) + 0.005;
        if j.ok() && (smoother || faster) {
            let gain = if smoother { "clips are smoother with it" } else { "games are faster with it" };
            self.reasons.push(format!("GPU priority {}: {gain} than with {}.", name(new), name(old)));
        } else {
            self.gpu_priority = old;
            self.reasons.push(format!(
                "GPU priority stays at {}: {} was no clear gain (the game lost {new_cost:.1}% instead of {cost:.1}%, and {:.1}% instead of {:.1}% of the clip's frames were lost or repeated).",
                name(old), name(new), bad(&m) * 100.0, bad(&before) * 100.0
            ));
        }
        Ok(())
    }

    /// People expect better settings to cost more fps. Mostly they don't, and that needs saying.
    fn explain_cost(&mut self) {
        let worked = || self.tried.iter().filter(|t| t.measured.failed.is_none());
        let least = worked().map(|t| t.cost).fold(f64::MAX, f64::min);
        let most = worked().map(|t| t.cost).fold(0.0, f64::max);
        if worked().count() < 3 || most - least > 3.0 {
            return;
        }
        let mut text = format!(
            "All settings cost the game about the same, {least:.1} to {most:.1}% of its fps, because {:.1}% is the price of capturing the screen and the video encoder is a separate part of the graphics card.",
            self.yard.floor.0
        );
        let worst = worked().map(|t| t.measured.lost + t.measured.repeated).fold(0.0, f64::max);
        if worst >= 0.03 {
            text += &format!(" Settings that are too high show in the clip instead: up to {:.0}% of its frames were lost or repeated.", worst * 100.0);
        }
        self.reasons.push(text);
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
        // At the ceiling the encoder gives each frame what is left, whatever quality it is asked for.
        if f.max_bitrate && measured >= most * 0.95 {
            self.reasons.push(format!(
                "The maximum bitrate of {:.0} Mbps decides the quality in action as fast as in the test, which used all of it. A better quality level would only show in calmer scenes.",
                most / 1000.0
            ));
            return;
        }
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
            let cost = self.yard.losses(&measured).0;
            let t = Tried { choice: c, measured, judged, cost };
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
            let next = match c.effort {
                0 if c.picture + 1 < self.pictures.len() => Choice { picture: c.picture + 1, ..c },
                0 => break,
                // The next best one that worked, or the lightest.
                e => {
                    let lower = self.tried.iter().filter(|t| t.judged.ok() && t.choice.effort < e && Choice { effort: e, ..t.choice } == c);
                    Choice { effort: lower.map(|t| t.choice.effort).max().unwrap_or(0), ..c }
                }
            };
            c = next;
        }
        let Some(best) = best else {
            return Err(Stop::Failed("Clips stay larger than your size limit, whatever the bitrate. Allow a larger size.".into()));
        };
        Ok((best.choice, best))
    }

    /// How smooth are clips of a slower game with the final settings? Windows hands over fewer of its frames.
    fn try_slower_game(&mut self, c: Choice) -> Result<(), Stop> {
        // The test scene itself is hardly faster than that? Then it has shown it already.
        if self.yard.base.game_fps < SLOWER_GAME * 1.2 {
            return Ok(());
        }
        let cfg = self.config(c);
        self.bench.slow_down(SLOWER_GAME)?;
        let m = self.bench.record(&cfg, "The result in a slower game", false, &|_| false)?;
        self.bench.speed_up()?;
        self.since_base = BASE_EVERY;
        let what = format!("The result in a slower game: {}, {}, {}", self.pictures[c.picture].name(), c.encoder.label(), effort_name(&cfg.encoder_settings()));
        if let Some(e) = &m.failed {
            self.reasons.push(format!("In a slower game the final settings did not work: {e}"));
            self.steps.push(Step { what, result: format!("Did not work: {e}"), ok: false });
            return Ok(());
        }
        let (game, fps) = (m.game_fps, cfg.fps);
        let bad = m.lost + m.repeated;
        self.steps.push(Step {
            what,
            result: format!("game {game:.0} fps, {:.1}% of the clip's frames lost, {:.1}% repeated", m.lost * 100.0, m.repeated * 100.0),
            ok: true,
        });
        self.reasons.push(if bad < 0.01 {
            format!("Clips stay smooth in a slower game too: at {game:.0} fps, less than 1% of the clip's frames were lost or repeated.")
        } else {
            let slight = if bad < NOTICEABLE { "hardly noticeable" } else { "which may show as slight stutter" };
            format!("In a slower game at {game:.0} fps, about {:.0} of the clip's {fps} frames per second were lost or repeated, {slight}.", (bad * fps as f64).max(1.0))
        });
        Ok(())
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
        self.explain_cost();
        let config = self.config(c);
        let cost_after = last.cost;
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
        /// Percent the game gets slower with every measurement, as the PC warms up.
        drift: f64,
        /// Share of repeated frames with adaptive quantization, unless the GPU priority is High.
        aq_repeats: f64,
        /// Share of the game's frames that Windows hands over.
        delivers: f64,
        /// The game's speed after `slow_down`.
        slowed: Option<f64>,
        high_helps: bool,
        cancel_after: u32,
    }

    impl Default for Fake {
        fn default() -> Self {
            Fake { game_fps: 160.0, capture: 1.0, encoder: 1500.0, drag: 4.0, broken: None, mbps: 25.0, jitter: 0.0, runs: Cell::new(0), recorded: Vec::new(), cancel_after: 1000, overshoot: 1.0, repeats: 0.0, blips: Cell::new(0), drift: 0.0, aq_repeats: 0.0, delivers: 1.0, slowed: None, high_helps: false }
        }
    }

    impl Fake {
        fn wobble(&self) -> f64 {
            self.runs.set(self.runs.get() + 1);
            1.0 + if self.runs.get() % 2 == 0 { self.jitter } else { -self.jitter } / 200.0
        }

        fn game(&self, loss: f64) -> Measured {
            let fps = self.game_fps * (1.0 - loss / 100.0) * self.wobble() * (1.0 - self.drift / 100.0).powi(self.runs.get() as i32);
            Measured { game_fps: fps, game_low: fps * 0.7, ..Measured::default() }
        }
    }

    const NATIVE: (u32, u32) = (2560, 1440);

    impl Bench for Fake {
        fn slow_down(&mut self, fps: f64) -> Result<(), Stop> {
            self.slowed = Some(fps);
            Ok(())
        }

        fn speed_up(&mut self) -> Result<(), Stop> {
            self.slowed = None;
            Ok(())
        }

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
            if s.adaptive_quantization && !(self.high_helps && cfg.gpu_priority == GpuPriority::High) {
                m.repeated += self.aq_repeats;
            }
            if let Some(fps) = self.slowed {
                m.game_fps = fps;
            }
            m.repeated += (1.0 - m.game_fps * self.delivers / cfg.fps as f64).max(0.0);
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
        assert!(fake.recorded.len() <= 19, "that takes too long: {}", fake.recorded.len());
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
        assert!(fake.recorded.len() <= 10, "{}", fake.recorded.len());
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
    fn one_option_the_pc_cannot_do_does_not_cost_the_others() {
        let c = run(&mut Fake { encoder: 1e6, aq_repeats: 0.17, ..Fake::default() }, &nvidia(), &Answers::default()).config;
        assert_eq!((c.preset.as_str(), c.b_frames, c.lookahead, c.adaptive_quantization), ("p7", 2, true, false));
    }

    #[test]
    fn a_narrow_failure_rules_out_less_than_a_clear_one() {
        let list = efforts(&EncoderCaps::full(Enc::NvencH264)).0;
        let find = |preset: &str, multipass: &str, lookahead| list.iter().find(|s| s.preset == preset && s.multipass == multipass && s.lookahead == lookahead && s.adaptive_quantization && s.b_frames > 0).unwrap();
        let failed = find("p5", "qres", false);
        for (heavier, narrow) in [(find("p6", "qres", false), true), (find("p5", "fullres", false), false), (find("p5", "qres", true), false)] {
            assert!(hopeless(heavier, failed, 3.0));
            assert_eq!(hopeless(heavier, failed, 1.2), narrow);
        }
        assert!(!hopeless(find("p4", "fullres", true), failed, 3.0), "a lighter preset may still work");
    }

    #[test]
    fn the_reasons_are_honest_about_repeated_frames_and_the_ceiling() {
        let says = |fake: &mut Fake, text: &str| run(fake, &nvidia(), &Answers::default()).reasons.iter().any(|r| r.contains(text));
        let strong = || Fake { encoder: 1e6, ..Fake::default() };
        assert!(says(&mut strong(), "has room for the best picture") && !says(&mut strong(), "Not every frame"));
        let mut repeating = Fake { aq_repeats: 0.08, ..strong() };
        assert!(says(&mut repeating, "about 110 of 120"));
        assert!(!says(&mut repeating, "has room for the best picture"));
        assert!(says(&mut Fake { mbps: 200.0, ..strong() }, "decides the quality") && !says(&mut strong(), "decides the quality"));
    }

    #[test]
    fn more_than_60_fps_have_to_bring_new_frames() {
        let go = |delivers, priority| run(&mut Fake { encoder: 1e6, game_fps: 230.0, delivers, ..Fake::default() }, &nvidia(), &Answers { priority, ..Answers::default() });
        for priority in [Priority::Games, Priority::Balanced] {
            let o = go(1.0, priority);
            assert!(o.config.fps == 120 && o.reasons.iter().any(|r| r.contains("120 fps are worth it")), "{:?}", o.reasons);
            let o = go(0.5, priority);
            assert_eq!((o.config.fps, o.config.resolution, o.config.preset.as_str()), (60, Resolution::Native, "p7"));
            assert!(o.reasons.iter().any(|r| r.contains("a 120 fps clip got 66 new frames per second and a 60 fps clip 60")), "{:?}", o.reasons);
            assert!(!o.steps.iter().any(|s| s.what.contains("1080p") && s.what.contains("120")), "a smaller picture doesn't help");
        }
        assert_eq!(go(0.5, Priority::Clips).config.fps, 120);
        assert_eq!(go(0.4, Priority::Clips).config.fps, 60);
    }

    #[test]
    fn the_result_is_always_tried_in_a_slower_game() {
        let go = |fake: &mut Fake, max_fps| run(fake, &nvidia(), &Answers { max_fps, ..Answers::default() });
        let slower = |o: &Outcome| o.steps.iter().filter(|s| s.what.starts_with("The result in a slower game")).count();
        // also when 120 fps were never an option
        for max_fps in [60, 120] {
            let mut fake = Fake { encoder: 1e6, game_fps: 230.0, ..Fake::default() };
            let o = go(&mut fake, max_fps);
            assert_eq!((slower(&o), fake.recorded.last()), (1, Some(&o.config)));
            assert!(fake.slowed.is_none(), "the game is as fast as before");
            assert!(o.reasons.iter().any(|r| r.contains("stay smooth in a slower game")), "{:?}", o.reasons);
        }
        // 132 fps * 0.42 = 55 new frames; the result stays the same
        let o = go(&mut Fake { encoder: 1e6, game_fps: 230.0, delivers: 0.42, ..Fake::default() }, 60);
        assert!(o.reasons.iter().any(|r| r.contains("about 5 of the clip's 60 frames per second")), "{:?}", o.reasons);
        assert_eq!((o.config.fps, o.config.preset.as_str()), (60, "p7"));
        // a scene that is that slow itself has shown it already
        assert_eq!(slower(&go(&mut Fake { game_fps: 130.0, ..Fake::default() }, 60)), 0);
    }

    #[test]
    fn a_pc_that_slows_down_gets_the_same_result() {
        let config = |drift| run(&mut Fake { drift, encoder: 1e6, ..Fake::default() }, &nvidia(), &Answers { priority: Priority::Games, ..Answers::default() }).config;
        assert_eq!(config(0.0), config(0.8));
    }

    #[test]
    fn the_gpu_priority_only_changes_when_that_helps() {
        let fake = |high_helps| Fake { encoder: 1e6, aq_repeats: 0.06, high_helps, ..Fake::default() };
        // (what is repeated with the normal options is taken as given, so they are kept)
        let start = Config::default();
        assert_eq!(run_from(&mut fake(true), &nvidia(), &Answers::default(), &start).config.gpu_priority, GpuPriority::High);
        let o = run_from(&mut fake(false), &nvidia(), &Answers::default(), &start);
        assert_eq!(o.config.gpu_priority, GpuPriority::Normal);
        assert!(o.reasons.iter().any(|r| r.contains("no clear gain")), "{:?}", o.reasons);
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
        let allowed = ["resolution", "fps", "video_encoder", "rate_control", "bitrate_kbps", "max_bitrate_kbps", "cqp", "target_quality", "preset", "tuning", "multipass", "profile", "lookahead", "adaptive_quantization", "b_frames", "gpu_priority"];
        for key in crate::debug::checks::changed_keys(&mine, &merged) {
            assert!(allowed.contains(&key.as_str()), "{key} was changed");
        }
    }

    #[test]
    fn the_result_is_checked_and_corrected() {
        /// Slower once it has run for a while.
        struct Tiring(Fake);
        impl Bench for Tiring {
            fn slow_down(&mut self, fps: f64) -> Result<(), Stop> {
                self.0.slow_down(fps)
            }
            fn speed_up(&mut self) -> Result<(), Stop> {
                self.0.speed_up()
            }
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
