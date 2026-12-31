//! The questions, the measurements and the answer of "Optimize for this PC", and how a measurement is judged.
//! The search itself is in search.rs, what the lab finds out in study.rs, and what is known about each setting in knowledge.rs.

use crate::config::Config;
use crate::encopts::*;
use crate::grade::Grades;
use super::looks::Look;
use crate::system::EncoderCaps;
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
    /// H.264, which every program and website plays, is tested. Otherwise the newest format there is.
    pub plays_everywhere: bool,
    pub size_limit: Option<SizeLimit>,
}

impl Default for Answers {
    fn default() -> Self {
        Answers { priority: Priority::Balanced, max_fps: 120, plays_everywhere: true, size_limit: None }
    }
}

/// How much recording may cost.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    /// Percent of the game's average fps.
    pub fps: f64,
    /// Percent of its 1% low, which is what stutter feels like.
    pub low: f64,
    /// Percent of the graphics card's video encoder. The rest is for heavier scenes and other programs.
    pub encoder: f64,
    /// Percent of the whole processor.
    pub cpu: f64,
}

impl Priority {
    pub fn budget(self) -> Budget {
        match self {
            Priority::Games => Budget { fps: 3.0, low: 8.0, encoder: 60.0, cpu: 8.0 },
            Priority::Balanced => Budget { fps: 5.0, low: 12.0, encoder: 75.0, cpu: 15.0 },
            Priority::Clips => Budget { fps: 8.0, low: 18.0, encoder: 85.0, cpu: 25.0 },
        }
    }

    /// The lowest grade for performance that isn't a bad one.
    pub fn passing(self) -> f64 {
        match self {
            Priority::Games => 85.0,
            Priority::Balanced => 80.0,
            Priority::Clips => 70.0,
        }
    }
}

// ---- measuring ----------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Measured {
    pub game_fps: f64,
    /// Average of the slowest 1 % of the frames, as fps.
    pub game_low: f64,
    /// Average of the slowest 0.1 %, as fps; None when there were too few frames to tell.
    pub game_low01: Option<f64>,
    pub stutters: u32,
    /// Standard errors of `game_fps` and `game_low`, in percent of them: how far chance alone may move them.
    pub fps_error: f64,
    pub low_error: f64,
    /// Seconds measured.
    pub seconds: f64,
    /// Another program got in the way, even when it was measured again.
    pub disturbed: bool,
    /// Share of the time the encoder was held back by its maximum bitrate, 0 to 1. None = it has none.
    pub capped: Option<f64>,
    pub card: Option<Card>,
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

/// The graphics card meanwhile, as its driver reports it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Card {
    pub clock_mhz: Option<f64>,
    pub temperature: Option<f64>,
    /// Percent of what it may draw.
    pub power: Option<f64>,
    /// Percent of the time its memory was read or written.
    pub memory_busy: Option<f64>,
    /// The part that draws the game, all programs together, in percent.
    pub busy_3d: Option<f64>,
    /// It ran slower than it could because of heat or a fault. (Its ordinary power limit isn't one.)
    pub throttled: Option<String>,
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
    pub fn mb_for(&self, seconds: u32) -> f64 {
        self.bytes as f64 / self.seconds.max(0.1) * seconds as f64 / 1e6
    }
}

pub enum Stop {
    Cancelled,
    Failed(String),
}

pub trait Bench {
    /// What comes now, for the progress: comparing pictures or recording the game, and in about how many steps.
    fn stage(&mut self, _lab: bool, _steps: u32) {}
    /// The game alone.
    fn baseline(&mut self) -> Result<Measured, Stop>;
    /// The game while recording with `cfg`. `unclear` says that a result is too close to call; then
    /// it is worth measuring for longer. The `long` one, at the end, also saves a clip.
    fn record(&mut self, cfg: &Config, what: &str, long: bool, unclear: &dyn Fn(&Measured) -> bool) -> Result<Measured, Stop>;
    /// Makes the game run at about so many fps, like a more demanding one, until `speed_up`.
    fn slow_down(&mut self, fps: f64) -> Result<(), Stop>;
    fn speed_up(&mut self) -> Result<(), Stop>;
    /// How good a picture of this size and frame rate looks with these settings, and how much work it is. None if
    /// that can't be found out.
    fn look(&mut self, _s: &EncoderSettings, _size: (u32, u32), _fps: u32) -> Option<Look> {
        None
    }
    /// The same for many at once, which is faster.
    fn looks(&mut self, list: &[EncoderSettings], size: (u32, u32), fps: u32) -> Vec<Option<Look>> {
        list.iter().map(|s| self.look(s, size, fps)).collect()
    }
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
pub fn loss(base: f64, now: f64) -> f64 {
    if base <= 0.0 { 0.0 } else { ((1.0 - now / base) * 100.0).max(0.0) }
}

/// Percent that a measurement of the same thing may differ at most and still be called chance.
const MOST_NOISE: (f64, f64) = (3.0, 8.0);

pub struct Yardstick {
    pub budget: Budget,
    pub base: Measured,
    /// How much two measurements of the same thing differ, in percent: (average, 1% low).
    pub noise: (f64, f64),
    /// What the smallest recording costs already, in percent: (average, 1% low).
    pub floor: (f64, f64),
    /// Largest share of repeated frames. The rest still has to be worth its frame rate.
    pub repeats: f64,
    /// The part of it that no setting can change, because Windows doesn't hand over every frame of the game.
    pub withheld: f64,
    /// Milliseconds a frame may wait in NVIDIA's encoder; see `judge`.
    pub stall: f64,
}

/// What kind of trouble it is. Decides which settings to suspect; see knowledge.rs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Symptom {
    #[default]
    None,
    /// It didn't even run.
    Failed,
    /// Frames wait until the game makes room on the graphics card.
    Waiting,
    EncoderFull,
    ProcessorFull,
    GameSlower,
    Stutter,
    /// Frames are missing or repeated although the encoder has room.
    Gaps,
}

#[derive(Clone, Debug, Default)]
pub struct Judgement {
    /// The worst figure compared with its limit: up to 1 is fine.
    pub strain: f64,
    /// The same for the figures that grow evenly with the number of pixels. For predictions.
    pub load: f64,
    /// The worst figure hangs on few frames, so it takes longer to be sure of it.
    pub jumpy: bool,
    /// The game stutters too often, which other programs can cause too.
    pub stutters: bool,
    /// Frames have to wait until the game makes room for them, because of adaptive quantization.
    pub waiting: bool,
    /// Its frames take nearly all the time there is, for whatever reason.
    pub late: bool,
    pub symptom: Symptom,
    /// What the worst figure is about.
    pub why: String,
}

/// In a game that leaves the graphics card some room, waiting this many milliseconds is a warning.
const STALL: f64 = 2.0;
/// In a demanding one nothing worse is to be expected, so there it only has to be in time.
pub const STALL_DEMANDING: f64 = 8.0;

impl Judgement {
    pub fn ok(&self) -> bool {
        self.strain <= 1.0
    }
}

impl Yardstick {
    pub fn new(priority: Priority, base: Measured) -> Yardstick {
        Yardstick { budget: priority.budget(), base, noise: (0.0, 0.0), floor: (0.0, 0.0), repeats: 0.10, withheld: 0.0, stall: STALL }
    }

    /// From a second measurement of the game alone.
    pub fn learn_noise(&mut self, again: &Measured) {
        let differ = |a: f64, b: f64| if a.max(b) > 0.0 { (a - b).abs() / a.max(b) * 100.0 } else { 0.0 };
        self.noise = (differ(self.base.game_fps, again.game_fps).min(MOST_NOISE.0), differ(self.base.game_low, again.game_low).min(MOST_NOISE.1));
    }

    /// From the bare recorder: the smallest recording there is. Returns what it costs.
    pub fn set_floor(&mut self, (fps, low): (f64, f64)) -> (f64, f64) {
        // One bad measurement must not turn into a blank cheque.
        self.floor = (fps.min(15.0), low.min(25.0));
        self.floor
    }

    /// What may be lost, given how far chance alone may have moved this measurement.
    fn limits(&self, m: &Measured) -> (f64, f64) {
        // (A recording's errors already include those of the game alone around it.)
        let chance = |error: f64, noise: f64, most: f64| (2.0 * error).max(noise).min(most);
        let limit = |budget: f64, floor: f64, chance: f64| budget.max(floor + budget / 2.0) + chance;
        (limit(self.budget.fps, self.floor.0, chance(m.fps_error, self.noise.0, MOST_NOISE.0)), limit(self.budget.low, self.floor.1, chance(m.low_error, self.noise.1, MOST_NOISE.1)))
    }

    pub fn losses(&self, m: &Measured) -> (f64, f64) {
        (loss(self.base.game_fps, m.game_fps), loss(self.base.game_low, m.game_low))
    }

    pub fn judge(&self, m: &Measured, cfg: &Config) -> Judgement {
        if let Some(e) = &m.failed {
            return Judgement { strain: 100.0, load: 1.0, symptom: Symptom::Failed, why: format!("did not work: {e}"), ..Judgement::default() };
        }
        let (fps, low) = self.losses(m);
        let (max_fps, max_low) = self.limits(m);
        let budget = &self.budget;
        // Those that the game has anyway, for the time measured, don't count.
        let usual = self.base.stutters as f64 * if self.base.seconds > 0.0 && m.seconds > 0.0 { m.seconds / self.base.seconds } else { 1.0 };
        let stutters = (m.stutters as f64 - usual).max(0.0) / (4.0 * (m.seconds / 6.0).max(1.0));
        let (mut waiting, mut late) = (false, false);
        let frame_ms = 1000.0 / cfg.fps.max(1) as f64;
        let full = if cfg.video_encoder.is_hardware() { Symptom::EncoderFull } else { Symptom::ProcessorFull };
        // Frames that go missing while the encoder has room aren't too much work: something holds them up.
        let room = m.encoder.is_some_and(|v| v < budget.encoder * 0.7) && m.encode_ms.is_none_or(|v| v < frame_ms * 0.5);
        let missing = if room { Symptom::Gaps } else { full };
        // (value / limit, grows with the pixels, about the encoder, kind, text)
        let mut all = vec![
            (fps / max_fps, true, false, Symptom::GameSlower, format!("the game loses {fps:.0}% of its fps")),
            (low / max_low, false, false, Symptom::Stutter, format!("the game's slowest moments get {low:.0}% slower")),
            (stutters, false, false, Symptom::Stutter, format!("the game stutters ({} times)", m.stutters)),
            (m.lost / 0.005, false, true, missing, format!("{:.1}% of the clip's frames are lost", m.lost * 100.0)),
            ((m.repeated - self.withheld).max(0.0) / (self.repeats - self.withheld).max(0.01), false, false, Symptom::Gaps, format!("{:.0}% of the clip's frames are repeats", m.repeated * 100.0)),
        ];
        if m.lost > 0.005 {
            // Losses explode once something is full; how much too much it was grows evenly.
            all.push((1.2 / (1.0 - m.lost.min(0.8)), true, true, missing, format!("{:.1}% of the clip's frames are lost", m.lost * 100.0)));
        }
        if let Some(v) = m.encoder {
            all.push((v / budget.encoder, true, true, Symptom::EncoderFull, format!("the video encoder is {v:.0}% busy")));
        }
        if let Some(v) = m.cpu {
            all.push((v / budget.cpu, true, true, Symptom::ProcessorFull, format!("LuxReplay takes {v:.0}% of the processor")));
        }
        if let Some(v) = m.encode_ms {
            // Also when no frame is late yet: HEVC with adaptive quantization at 7.6 of 8.3 ms was fine in a game
            // at 220 fps, and lost a third of the frames in a heavier one at 120.
            late = v > frame_ms * 0.7;
            all.push((v / (frame_ms * 0.7), true, true, full, format!("each frame takes {v:.1} of the {frame_ms:.1} ms there are")));
            // NVIDIA's encoder takes a frame in a fraction of a millisecond. If it doesn't, the driver does a part of the
            // work, like adaptive quantization for HEVC, on the game's side of the graphics card, and each frame
            // has to wait for its turn: 3 ms next to a game at 300 fps, but 46 at 100, where the clip was left with
            // 18 of 60 frames per second.
            if cfg.video_encoder.family() == Family::Nvenc && cfg.adaptive_quantization {
                waiting = v > self.stall;
                let sign = if self.stall > STALL { "" } else { ", which can get much worse in demanding games" };
                all.push((v / self.stall, false, true, Symptom::Waiting, format!("each frame waits {v:.1} ms for the game to make room on the graphics card{sign}")));
            }
        }
        let load = all.iter().filter(|x| x.1).map(|x| x.0).fold(0.0, f64::max);
        let worst = all.into_iter().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        // Waiting shows in many ways, such as lost frames, but it is always the cause.
        let symptom = if worst.0 <= 1.0 { Symptom::None } else if waiting { Symptom::Waiting } else { worst.3 };
        Judgement { strain: worst.0, load, symptom, jumpy: !worst.1 && !worst.2, stutters: stutters > 1.0, waiting, late, why: worst.4 }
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
    /// What each setting does on this PC, most important first.
    #[serde(default)]
    pub findings: Vec<Finding>,
    /// Other good choices, each tried in the game.
    #[serde(default)]
    pub options: Vec<Alternative>,
    /// Every recording, for the table.
    #[serde(default)]
    pub trials: Vec<Trial>,
    /// How the picture of the recommendation compares with the original.
    #[serde(default)]
    pub picture: Option<PictureScore>,
    /// Of the recommendation, and of the settings before. Performance is what the settings add to `bare`.
    #[serde(default)]
    pub grades: Option<Grades>,
    #[serde(default)]
    pub grades_before: Option<Grades>,
    /// Percent of the game's fps that a recorder with the lowest settings costs.
    #[serde(default)]
    pub bare: f64,
    /// The user's settings with the recommendation filled in; see `merge`.
    pub config: Config,
}

/// Something the measurements say about a setting.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Finding {
    /// One plain sentence.
    pub title: String,
    /// The figures it rests on.
    pub data: String,
    /// What follows from it.
    pub meaning: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PictureScore {
    /// SSIM, average and in the worst moments. 1 = the original.
    pub ssim: f64,
    pub worst: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Alternative {
    /// Such as "Perfect picture".
    pub title: String,
    pub why: String,
    /// What speaks against it, if anything.
    pub but: Option<String>,
    /// Percent of the game's fps.
    pub cost: f64,
    pub encoder: Option<f64>,
    pub mbps: f64,
    /// Size of a clip of `Outcome::clip_seconds` as busy as the test.
    pub clip_mb: u32,
    pub picture: Option<PictureScore>,
    #[serde(default)]
    pub grades: Option<Grades>,
    pub config: Config,
}

/// One recording in the game.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Trial {
    pub encoder: String,
    pub picture: String,
    pub rate_control: String,
    /// "P5, two passes, look-ahead"
    pub effort: String,
    /// The game was slowed down, like a demanding one.
    pub demanding: bool,
    /// Percent of the game's average fps and of its slowest moments, and how far chance may move the first.
    pub cost: f64,
    pub cost_low: f64,
    pub error: f64,
    pub stutters: u32,
    pub encoder_busy: Option<f64>,
    pub mbps: f64,
    /// Percent of the clip's frames.
    pub lost: f64,
    pub repeated: f64,
    pub ok: bool,
    #[serde(default)]
    pub grades: Option<Grades>,
    /// Why not.
    pub why: Option<String>,
}

/// Copy what the optimizer decides, and nothing else, from one config to another. Everything personal
/// (resolution, hotkeys, folders, sound, monitor, replay length, memory, ...) stays as it is in `into`.
pub fn merge(into: &mut Config, from: &Config) {
    into.fps = from.fps;
    into.set_encoder_settings(from.encoder_settings());
}

