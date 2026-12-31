//! The search for the best settings: what to try next, and when to stop. Pure logic: the measuring itself is
//! behind `Bench`, so the tests can run the whole search against made-up PCs.
//!
//! It works like somebody who knows the settings (knowledge.rs), not by trying everything:
//!
//!   1. The game without recording: what everything else is compared with.
//!   2. The bare recorder: the smallest possible recording. Capturing the screen costs a little whatever the settings, and no
//!      setting can win that back, so it must not count against the better ones.
//!   3. The recommended settings (LuxReplay's defaults), with the one encoder that suits the user's answer about sharing. Then the user's own, for
//!      the comparison at the end.
//!   4. A bad grade? Then what went wrong says which settings to suspect. The first suspect is changed and the game recorded
//!      again. If that helps, it was the culprit; if not, it is put back and the next one is tried, until the grade is good.
//!      Only if nothing helps does the frame rate go down.
//!   5. The lab, while the game rests: how the picture and the encoder's work change with each quality level from 16 to 24
//!      and with each option.
//!   6. A good grade? Then the finest settings that promise to work are recorded. If the game takes them, it takes
//!      everything below too, and nothing in between has to be tried. If not, the suspects are taken away one by one, which
//!      shows where the limit is and what causes it.
//!   7. The best choice in a demanding game, where the graphics card has nothing to spare. If it fails there: step 4 again.
//!   8. The result once more, for longer, with a clip that is really saved.
//!
//! The game alone is measured again before every recording, or every few while it runs evenly. A graphics card that warms up slows down by
//! more than two settings differ, and would make whatever comes later look worse.

use super::findings::{self, Story};
use super::knowledge::{mode_with_ceiling, suspects, Knob};
use super::looks::Look;
use super::plan::*;
use super::study::{at_least, effort_name, efforts, levels, rank, rate_name, recommended, same_effort, Candidate, Lab};
use crate::config::{Config, Resolution};
use crate::encopts::*;
use crate::grade::{self, Grades, Impact};
use crate::system::{vendor_family, EncoderCaps};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Picture {
    pub resolution: Resolution,
    pub fps: u32,
    pub size: (u32, u32),
}

impl Picture {
    pub fn name(&self) -> String {
        format!("{}x{} at {} fps", self.size.0, self.size.1, self.fps)
    }
}

/// One recording and what became of it.
#[derive(Clone)]
pub struct Tried {
    pub picture: usize,
    pub s: EncoderSettings,
    /// In the game that leaves the graphics card nothing to spare.
    pub demanding: bool,
    pub measured: Measured,
    pub judged: Judgement,
    /// Percent of the game's fps, compared with the game alone right before.
    pub cost: f64,
    /// Its grade, by the game alone right before; see `grade::performance`.
    pub performance: f64,
    /// The same without what may be chance.
    lenient: f64,
}

impl Tried {
    /// Did it get a good grade?
    pub fn ok(&self) -> bool {
        self.judged.ok()
    }
}

/// Something was taken away from settings that were too much, to see whether that was the reason.
pub struct Change {
    pub knobs: Vec<Knob>,
    /// Why they were suspected.
    pub why: &'static str,
    pub from: Tried,
    pub to: Tried,
}

impl Change {
    pub fn cured(&self) -> bool {
        self.to.ok()
    }

    /// Not enough by itself, but clearly better.
    pub fn helped(&self) -> bool {
        let (from, to) = (&self.from, &self.to);
        // (Three points are about 1% of the game's fps.)
        let better = to.judged.strain < from.judged.strain * 0.9 || (to.judged.strain < from.judged.strain && to.lenient > from.lenient + 3.0);
        to.measured.failed.is_none() && (from.measured.failed.is_some() || better)
    }
}

/// What the finest settings cost the game more than those the test began with.
struct Price {
    /// Points of the grade.
    drop: f64,
    /// Percent of the encoder and kbps: (at the start, at the finest).
    busy: (f64, f64),
    kbps: (f64, f64),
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
    /// Share of the size limit to aim for; less than 1 when a saved clip came out too large.
    trim: f64,
    steps: Vec<Step>,
    reasons: Vec<String>,
    findings: Vec<Finding>,
    tried: Vec<Tried>,
    changes: Vec<Change>,
    /// Options that made the difference between a bad and a good grade. They stay off.
    guilty: Vec<Knob>,
    trials: Vec<Trial>,
    /// The settings of each of them, its frame rate, and the shares of its frames that were lost and repeated because of them.
    sources: Vec<(EncoderSettings, u32, f64, f64)>,
    /// How much the cost of the bare recorder differed from one time to the next, in percent of the game's fps.
    wander: f64,
    /// What it costs at all, in percent of the game's fps.
    bare: f64,
    /// The user's settings: their place in `trials`, what they do to the game (see `grade::performance`), and the percent of its
    /// fps that they cost.
    before: Option<(usize, f64, f64)>,
    /// What the lab found out, and for which picture.
    lab: Option<(usize, Lab)>,
    /// Exact measurements of whole candidates.
    known: Vec<(EncoderSettings, Look)>,
    looks_left: u32,
    /// How the encoder's load next to the game compares with what the lab predicts.
    ratio: f64,
    price: Option<Price>,
    demanding: bool,
    /// Share of the clip's frames that Windows doesn't hand over in the demanding game, whatever the settings.
    withheld: f64,
    /// The game alone at its normal speed, while the demanding one runs.
    calm: Option<Yardstick>,
    /// Not even the lightest settings did well in the demanding game: why.
    strained: Option<String>,
}

/// Recordings between two measurements of the game alone: PCs get slower as they warm up.
const BASE_EVERY: u32 = 1;
/// Whole candidates that are measured in the lab at most, each takes about a second.
const MOST_LOOKS: u32 = 12;
/// Changes to try at most until the grade is good, each takes about 15 seconds.
const MOST_FIXES: u32 = 6;
/// Points that each change of a recommended setting has to bring, or it stays as it is.
const MARGIN: f64 = 1.0;
/// A failure up to this many times over the limit is a narrow one, and gets a second chance: near a limit, the same
/// settings pass in one recording and fail in the next. (Not above 60 fps, which has to be clearly within reach.)
const NARROW: f64 = 1.5;
/// Bitrate of the smallest recording, in kbps.
const SMALLEST: u32 = 2000;
/// Share of repeated frames that is worth mentioning.
const NOTICEABLE: f64 = 0.05;
/// The test scene is faster than most games. Whether more than 60 fps are worth it also depends on those that
/// only just reach the clip's frame rate, so they are tried in one that runs this much faster than the clip.
/// (On some PCs Windows hands over only every second frame of a game: 110 per second of one at 220 fps, but
/// 62 of one at 122 fps, whatever the settings and however busy the graphics card.)
const ORDINARY_GAME: f64 = 1.1;
/// There, twice the frame rate has to bring this many times the new frames: at least half of what it promises.
const WORTH_TWICE: f64 = 1.5;
/// The speed of the demanding game, whatever the frame rate of the clip.
const DEMANDING: f64 = 100.0;
/// Share of the time at the maximum bitrate from which on it counts as holding the encoder back.
const PINNED: f64 = 0.10;

pub fn search(bench: &mut dyn Bench, pc: &Machine, start: &Config, answers: &Answers) -> Result<Outcome, Stop> {
    bench.stage(false, 14);
    let base = bench.baseline()?;
    let mut s = Search {
        bench,
        pc,
        start,
        answers,
        yard: Yardstick::new(answers.priority, base),
        pictures: Vec::new(),
        since_base: 0,
        trim: 1.0,
        steps: Vec::new(),
        reasons: Vec::new(),
        findings: Vec::new(),
        tried: Vec::new(),
        changes: Vec::new(),
        guilty: Vec::new(),
        trials: Vec::new(),
        sources: Vec::new(),
        wander: 0.0,
        bare: 0.0,
        before: None,
        lab: None,
        known: Vec::new(),
        looks_left: MOST_LOOKS,
        ratio: 1.0,
        price: None,
        demanding: false,
        withheld: 0.0,
        calm: None,
        strained: None,
    };
    s.baseline()?; // the second one shows how much the figures vary by themselves
    s.run()
}

impl Search<'_> {
    fn run(mut self) -> Result<Outcome, Stop> {
        let mut encoders = self.encoders();
        self.floor(&mut encoders)?;
        self.pictures = self.ladder(encoders[0].codec());
        let (begin, first_good) = self.begin(&mut encoders)?;
        let picture = begin.picture;
        // More effort looks a little better, but not if the clip gets less smooth for it.
        self.yard.repeats = if begin.ok() { (begin.measured.repeated + 0.03).clamp(0.03, 0.10) } else { 0.10 };
        self.study(picture, begin.s.encoder);
        let mut queue = vec![begin.s.clone()];
        let mut top = None;
        if begin.ok() {
            let mut chosen = begin.s.clone();
            (chosen, top) = self.climb(&begin, chosen, first_good)?;
            chosen = self.demand(picture, chosen)?;
            // What wasn't good enough in some game is no second choice.
            let failed = |s: &EncoderSettings| self.tried.iter().any(|t| t.picture == picture && t.s == *s && !t.ok());
            queue.retain(|s| *s != chosen && !failed(s));
            queue.insert(0, chosen);
        }
        let (chosen, last) = self.confirm(picture, queue)?;
        self.finish(chosen, last, top)
    }

    fn caps(&self, encoder: VideoEncoderKind) -> EncoderCaps {
        self.pc.encoders.iter().find(|c| c.kind == encoder).cloned().unwrap_or_else(|| EncoderCaps::full(encoder))
    }

    /// The size of the clips, which is the user's choice.
    fn size(&self) -> (u32, u32) {
        self.start.output_size(self.pc.native.0, self.pc.native.1)
    }

    /// Graphics cards can't record H.264 this large.
    fn oversized(&self) -> bool {
        let (w, h) = self.size();
        w.max(h) > 4096
    }

    /// Does it have to be H.264? Not where that would mean another resolution, or the processor instead of the graphics card.
    fn everywhere(&self) -> bool {
        let newer = |c: &EncoderCaps| c.kind.is_hardware() && c.kind.codec() != VideoCodec::H264 && self.start.record_format.supports_video(c.kind.codec());
        self.answers.plays_everywhere && !(self.oversized() && self.pc.encoders.iter().any(newer))
    }

    /// The encoder to test comes first. The others only take its place if it doesn't work here. "Must play everywhere" means
    /// H.264, and otherwise it is the newest format that the graphics card and the file format can do, preferably on the card the
    /// monitor hangs on (frames never leave it).
    fn encoders(&mut self) -> Vec<VideoEncoderKind> {
        let own = vendor_family(self.pc.gpu_vendor);
        let (everywhere, oversized) = (self.everywhere(), self.oversized());
        let suits = |k: &VideoEncoderKind| if everywhere { k.codec() == VideoCodec::H264 } else { !oversized || k.codec() != VideoCodec::H264 };
        let mut list: Vec<_> = self.pc.encoders.iter().map(|c| c.kind).filter(|k| k.is_hardware() && suits(k) && self.start.record_format.supports_video(k.codec())).collect();
        if oversized {
            list.retain(|k| k.codec() != VideoCodec::H264);
            let (w, h) = self.size();
            let instead = if list.is_empty() { "so the processor does the work (x264)" } else { "so a newer format is used, which some programs and websites can't play" };
            self.reasons.push(format!("Graphics cards can't record H.264 larger than 4096 pixels, and your clips are {w}x{h}, {instead}. A lower resolution on the Recording page avoids that."));
        }
        list.sort_by_key(|k| (Some(k.family()) != own, match k.codec() { VideoCodec::Av1 => 0, VideoCodec::Hevc => 1, VideoCodec::H264 => 2 }));
        if list.is_empty() {
            if !oversized {
                self.reasons.push(if everywhere { "The graphics card has no encoder for H.264, which plays everywhere, so the processor does the work (x264)." } else { "No graphics card encoder can be used here, so the processor does the work (x264)." }.into());
            }
            list.push(VideoEncoderKind::X264);
        }
        list
    }

    /// The frame rates worth trying, highest first, all with the user's resolution.
    fn ladder(&mut self, codec: VideoCodec) -> Vec<Picture> {
        let (resolution, size) = (self.start.resolution, self.size());
        let top_fps = self.answers.max_fps.min(if self.pc.refresh_hz + 1 >= 120 { 120 } else { 60 });
        let mut rates: Vec<u32> = [120, 60, 30].into_iter().filter(|&f| f <= top_fps).collect();
        // More frames per second than the game has can't be recorded.
        let game = self.yard.base.game_fps;
        if rates.len() > 1 && rates[0] as f64 > game * 1.05 && game > 0.0 {
            self.reasons.push(format!("Even the lightest test scene only reaches {game:.0} fps on this PC, so {} fps were not tried.", rates[0]));
            rates.retain(|&f| f as f64 <= game * 1.05 || f == 30);
        }
        let mut all: Vec<Picture> = rates.into_iter().map(|fps| Picture { resolution, fps, size }).collect();
        if let Some(limit) = self.answers.size_limit {
            // Above 60 fps, frames that have to make do with so little aren't worth it. But 30 fps would be worse than
            // some blocks in fast scenes.
            let looks_good = |p: &Picture| self.ceiling(p) as f64 >= good_kbps(codec, p.size.0, p.size.1, p.fps) * 0.4;
            let top = all[0];
            let keep: Vec<_> = all.iter().copied().filter(|p| p.fps <= 60 || looks_good(p)).collect();
            if !keep.is_empty() {
                all = keep;
            }
            let blocky = !looks_good(&all[0]);
            if all[0] != top {
                self.reasons.push(format!("{} MB for {} s are too little for {}: it would look blocky.", limit.mb, limit.seconds, top.name()));
            }
            if blocky {
                self.reasons.push(format!("{} MB for {} s are little for {}, so fast scenes may look blocky. A larger limit or a lower resolution helps.", limit.mb, limit.seconds, all[0].name()));
            }
        }
        all
    }

    /// The highest bitrate the file size and the memory allow, in kbps.
    fn ceiling(&self, p: &Picture) -> u32 {
        let s = self.start;
        let audio = s.audio_bps() / 1000;
        let keyframes = s.encoder_settings().gop_frames(p.fps).div_ceil(p.fps) as u64;
        // The replay must fit into memory, or clips would be shorter than the user wants.
        let limit_mb = match s.auto_memory {
            true if self.pc.ram_mb == 0 => 4096,
            true => self.pc.ram_mb / 4,
            false => s.max_memory_mb,
        };
        let memory_kbit = limit_mb as u64 * 8389 * 9 / 10;
        let mut most = (memory_kbit / (s.replay_seconds as u64 + keyframes + 2)).saturating_sub(audio);
        if let Some(l) = self.answers.size_limit {
            // Clips start on a keyframe and can be that much longer; 3 % for the file itself.
            let all = l.mb as u64 * 8000 * 97 / 100 / (l.seconds as u64 + keyframes).max(1);
            most = most.min((all.saturating_sub(audio) as f64 * self.trim) as u64);
        }
        (most.min(MAX_BITRATE as u64) as u32 / 100 * 100).max(MIN_BITRATE)
    }

    /// The settings to begin with: the recommended defaults, with bitrates that suit this picture.
    fn usual(&self, encoder: VideoEncoderKind, p: &Picture) -> EncoderSettings {
        let caps = self.caps(encoder);
        let most = self.ceiling(p);
        let mut s = recommended(&caps, &self.start.encoder_settings());
        s.bitrate_kbps = suggested_bitrate_kbps(encoder.codec(), p.size.0, p.size.1, p.fps).min(most * 4 / 5).max(MIN_BITRATE);
        s.max_bitrate_kbps = suggested_max_bitrate_kbps(encoder.codec(), p.size.0, p.size.1, p.fps).min(most);
        // Without a ceiling of its own, only a bitrate keeps a clip within what file size and memory allow.
        let busy = s.busy_bps(p.size.0, p.size.1, p.fps) / 1000;
        if !fields(encoder, s.rate_control).max_bitrate && (self.answers.size_limit.is_some() || busy > most as u64) {
            self.limit(&mut s, p);
        }
        // With a target quality, the ceiling is only there for the worst scenes.
        if s.rate_control != RateControl::Vbr {
            s.max_bitrate_kbps = (s.max_bitrate_kbps * 2).min(most).min(MAX_BITRATE);
        }
        s
    }

    /// Switches to a rate control that has a maximum bitrate.
    fn limit(&self, s: &mut EncoderSettings, p: &Picture) {
        if let Some(rc) = mode_with_ceiling(&self.caps(s.encoder)) {
            s.rate_control = rc;
            s.max_bitrate_kbps = s.max_bitrate_kbps.min(self.ceiling(p));
        }
    }

    /// The same with the options that ask least of the encoder.
    fn lightest(&self, encoder: VideoEncoderKind, p: &Picture) -> EncoderSettings {
        let mut s = self.usual(encoder, p);
        for knob in Knob::ALL {
            // (A bitrate is what the picture needs, not a load.)
            while let Some(less) = knob.relax(&s).filter(|_| knob != Knob::Bits || !s.rate_control.has_target_bitrate()) {
                s = less;
            }
        }
        s
    }

    /// The user's settings with this filled in.
    fn config(&self, picture: usize, s: &EncoderSettings) -> Config {
        self.config_for(&self.pictures[picture], s)
    }

    fn config_for(&self, p: &Picture, s: &EncoderSettings) -> Config {
        let mut s = s.clone();
        self.caps(s.encoder).fit(&mut s);
        let mut cfg = Config { resolution: p.resolution, fps: p.fps, ..self.start.clone() };
        cfg.set_encoder_settings(s);
        cfg.sanitize();
        cfg
    }

    // ---- grading ----------------------------------------------------------------

    /// How little the game notices of this, beyond what the bare recorder costs and `chance`, in percent of its fps.
    fn performance(&self, m: &Measured, j: &Judgement, chance: f64) -> f64 {
        let base = &self.yard.base;
        let usual = base.stutters as f64 * if base.seconds > 0.0 && m.seconds > 0.0 { m.seconds / base.seconds } else { 1.0 };
        let floor = (self.yard.floor.0 + chance, self.yard.floor.1 + chance);
        grade::performance(&Impact::beyond(floor, self.yard.losses(m), usual, m, j.waiting || j.late))
    }

    /// Percent by which two recordings with the same settings may differ.
    fn chance(&self) -> f64 {
        self.yard.noise.0.max(1.0).max(self.wander)
    }

    /// Within the limits, and with a good grade? (In the demanding game only the limits count: there everything costs more.)
    fn judge(&self, m: &Measured, cfg: &Config) -> Judgement {
        let mut j = self.yard.judge(m, cfg);
        let (grade, passing) = (self.performance(m, &j, self.chance()), self.answers.priority.passing());
        if !self.demanding && j.ok() && grade < passing {
            let ((fps, low), floor) = (self.yard.losses(m), self.yard.floor);
            j.symptom = if low - floor.1 > fps - floor.0 + 3.0 { Symptom::Stutter } else { Symptom::GameSlower };
            j.strain = 1.0 + (passing - grade) / 50.0;
            j.why = format!("{}, which is only graded {} for performance", j.why, grade::text(grade));
        }
        j
    }

    /// Lost and repeated frames, without those that Windows doesn't hand over whatever the settings.
    fn flaws(&self, m: &Measured) -> (f64, f64) {
        (m.lost, (m.repeated - self.yard.withheld).max(0.0))
    }

    fn overall(&self, quality: f64, performance: f64, kbps: f64, p: &Picture) -> f64 {
        grade::overall(self.answers.priority, quality, performance, grade::even_mbps(kbps / 1000.0, p.size, p.fps))
    }

    fn grades(&self, look: Option<&Look>, performance: f64, (lost, repeated): (f64, f64), mbps: f64, fps: u32) -> Grades {
        let quality = look.filter(|l| l.ms > 0.0).map(|l| grade::quality(&PictureScore { ssim: l.ssim, worst: l.worst }, lost, repeated));
        let p = Picture { resolution: self.start.resolution, fps, size: self.size() };
        Grades { quality, performance, overall: quality.map(|q| self.overall(q, performance, mbps * 1000.0, &p).clamp(0.0, 100.0)) }
    }

    // ---- measuring ------------------------------------------------------------------------------

    fn baseline(&mut self) -> Result<(), Stop> {
        let new = self.bench.baseline()?;
        // Only the first two follow each other directly; later ones also differ by how warm the PC is.
        if self.steps.is_empty() {
            self.yard.learn_noise(&new);
            let result = format!("{:.0} fps, slowest moments {:.0} fps (measured again all the time)", new.game_fps, new.game_low);
            self.steps.push(Step { what: "The game without recording".into(), result, ok: true });
        }
        self.yard.base = new;
        self.since_base = 0;
        Ok(())
    }

    fn measure(&mut self, cfg: &Config, what: &str, long: bool) -> Result<(Measured, Judgement), Stop> {
        // With the game alone it was compared with.
        let mut first: Option<(Measured, Judgement, (f64, f64))> = None;
        loop {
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
            let j = self.judge(&m, cfg);
            // Other programs make a game stutter too. Only what happens twice is the recording's fault. And what they
            // disturbed is worth nothing, even if it looks good.
            match first {
                None if (m.disturbed || (!j.ok() && !j.waiting && (j.stutters || (j.strain < NARROW && cfg.fps <= 60)))) && m.failed.is_none() => first = Some((m, j, (self.yard.base.game_fps, self.yard.base.game_low))),
                Some((old, o, base)) if (old.disturbed, o.strain) < (m.disturbed, j.strain) || m.failed.is_some() => {
                    // The game alone has been measured again since.
                    let (fps, low) = (self.yard.base.game_fps / base.0.max(0.1), self.yard.base.game_low / base.1.max(0.1));
                    return Ok((Measured { game_fps: old.game_fps * fps, game_low: old.game_low * low, ..old }, o));
                }
                _ => return Ok((m, j)),
            }
        }
    }

    /// The smallest recording, which the limits of all others go by. So nothing about it can be too much, only disturbed.
    fn reference(&mut self, cfg: &Config, what: &str) -> Result<Measured, Stop> {
        for last in [false, true] {
            if self.since_base >= BASE_EVERY {
                self.baseline()?;
            }
            self.since_base += 1;
            let m = self.bench.record(cfg, what, false, &|_| false)?;
            if last || !m.disturbed {
                return Ok(m);
            }
        }
        unreachable!()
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
                parts.extend(m.capped.filter(|c| *c >= PINNED).map(|c| format!("{:.0}% of the time at the maximum bitrate", c * 100.0)));
                parts.join(", ")
            }
        };
        if !j.ok() && m.failed.is_none() {
            result = format!("Too much: {}. ({result})", j.why);
        }
        self.steps.push(Step { what, result, ok: j.ok() });
    }

    fn found(&self, picture: usize, s: &EncoderSettings) -> Option<&Tried> {
        self.tried.iter().rev().find(|t| t.picture == picture && t.demanding == self.demanding && t.s == *s)
    }

    /// Records the game with these settings, unless that is known already.
    fn try_out(&mut self, picture: usize, s: &EncoderSettings) -> Result<Tried, Stop> {
        if let Some(t) = self.found(picture, s) {
            return Ok(t.clone());
        }
        let cfg = self.config(picture, s);
        self.try_config(picture, s, &cfg, false)
    }

    fn try_config(&mut self, picture: usize, s: &EncoderSettings, cfg: &Config, long: bool) -> Result<Tried, Stop> {
        let p = self.pictures[picture].name();
        let game = if self.demanding { "Demanding game: " } else if long { "Check: " } else { "" };
        let what = format!("{game}{p}, {}, {}, {}", s.encoder.label(), rate_name(s), effort_name(s));
        let shown = if long { "Checking the result".to_string() } else { what.clone() };
        let (measured, mut judged) = self.measure(cfg, &shown, long)?;
        if long && judged.strain <= 1.15 {
            judged.strain = judged.strain.min(1.0); // it passed once already, so only a clear failure counts
        }
        self.note(what, &measured, &judged);
        self.record_trial(p, cfg.fps, s, &measured, &judged);
        let cost = self.yard.losses(&measured).0;
        let performance = self.performance(&measured, &judged, 0.0);
        let lenient = self.performance(&measured, &judged, self.chance());
        let t = Tried { performance, lenient, picture, s: s.clone(), demanding: self.demanding, measured, judged, cost };
        self.tried.push(t.clone());
        self.learn_ratio();
        Ok(t)
    }

    /// For the table of all recordings.
    fn record_trial(&mut self, picture: String, fps: u32, s: &EncoderSettings, measured: &Measured, judged: &Judgement) {
        let (cost, cost_low) = self.yard.losses(measured);
        let (lost, repeated) = self.flaws(measured);
        self.sources.push((s.clone(), fps, lost, repeated));
        // (The quality follows at the end, when the lab has seen everything.)
        let grades = measured.failed.is_none().then(|| Grades { performance: self.performance(measured, judged, 0.0), ..Grades::default() });
        self.trials.push(Trial {
            grades,
            encoder: s.encoder.label().into(),
            picture,
            rate_control: rate_name(s),
            effort: effort_name(s),
            demanding: self.demanding,
            cost,
            cost_low,
            error: measured.fps_error,
            stutters: measured.stutters,
            encoder_busy: measured.encoder,
            mbps: measured.mbps,
            lost: measured.lost * 100.0,
            repeated: measured.repeated * 100.0,
            ok: judged.ok(),
            why: (!judged.ok()).then(|| judged.why.clone()),
        });
    }

    // ---- the picture ----------------------------------------------------------------------------

    /// The bare recorder: what does it cost to have one running at all? With the lowest settings there are, even a small
    /// picture, because nothing of it is ever recommended. Also throws out encoders that don't start.
    fn floor(&mut self, encoders: &mut Vec<VideoEncoderKind>) -> Result<(), Stop> {
        loop {
            // At the frame rate most clips have: Windows copies the picture as often as the clip needs it, so at 30 fps
            // capturing is cheaper, and compared with that any 60 fps would look expensive.
            let fps = if self.pc.refresh_hz >= 50 && self.answers.max_fps >= 60 { 60 } else { 30 };
            let cfg = self.smallest(encoders[0], fps);
            let what = "The smallest possible recording";
            let m = self.reference(&cfg, what)?;
            if let Some(e) = &m.failed {
                self.steps.push(Step { what: format!("{what}, {}", encoders[0].label()), result: format!("Did not work: {e}"), ok: false });
                let out = encoders.remove(0);
                if out == VideoEncoderKind::X264 && encoders.is_empty() {
                    return Err(Stop::Failed(format!("Recording doesn't work on this PC: {e}")));
                }
                let suits = encoders.first().is_some_and(|e| !self.everywhere() || e.codec() == VideoCodec::H264);
                if !suits && out != VideoEncoderKind::X264 {
                    encoders.insert(0, VideoEncoderKind::X264);
                }
                continue;
            }
            // Everything is graded by this, and the same recording can cost 5% once and 7% the next time. So it is measured
            // twice, and what the bare recorder may cost isn't held against any settings.
            let first = self.yard.losses(&m);
            let again = self.reference(&cfg, "The smallest possible recording, once more")?;
            let second = if again.failed.is_none() { self.yard.losses(&again) } else { first };
            let floor = self.yard.set_floor((first.0.max(second.0), first.1.max(second.1)));
            self.wander = (first.0 - second.0).abs().min(3.0);
            let result = format!("game {:.0} fps ({:.1}% less, and {:.1}% the second time): what it costs to have a recorder running at all", m.game_fps, first.0, second.0);
            self.steps.push(Step { what: what.into(), result, ok: true });
            self.bare = floor.0;
            return Ok(());
        }
    }

    fn smallest(&self, encoder: VideoEncoderKind, fps: u32) -> Config {
        let size = Config { resolution: Resolution::P480, ..self.start.clone() }.output_size(self.pc.native.0, self.pc.native.1);
        let (_, h) = self.size();
        let p = if size.1 < h { Picture { resolution: Resolution::P480, fps, size } } else { Picture { resolution: self.start.resolution, fps, size: self.size() } };
        let s = self.lightest(encoder, &p);
        let constant = self.caps(encoder).rate_controls.contains(&RateControl::Cbr);
        let s = EncoderSettings {
            rate_control: if constant { RateControl::Cbr } else { s.rate_control },
            bitrate_kbps: SMALLEST,
            max_bitrate_kbps: SMALLEST,
            b_frames: 0,
            ..s
        };
        self.config_for(&p, &s)
    }

    /// What the user has now, to compare with. `begin`: what was just recorded, which is often the same.
    fn current(&mut self, begin: &Tried) -> Result<(), Stop> {
        let cfg = self.start.clone();
        let mine = cfg.encoder_settings();
        let used = |s: &EncoderSettings| (s.options(cfg.fps).ok(), s.encoder);
        if self.pictures[begin.picture].fps == cfg.fps && used(&begin.s) == used(&mine) {
            if begin.measured.failed.is_none() {
                self.before = Some((self.trials.len() - 1, begin.performance, begin.cost));
            }
            return Ok(());
        }
        let (m, j) = self.measure(&cfg, "Your current settings", false)?;
        self.note("Your current settings".into(), &m, &j);
        // The same as the recommended ones, only at a lower frame rate? Then that needs no recording of its own any more.
        let size = cfg.output_size(self.pc.native.0, self.pc.native.1);
        let same = (0..self.pictures.len()).find(|&i| {
            let q = self.pictures[i];
            q.fps == cfg.fps && q.size == size && mine.encoder == begin.s.encoder && used(&self.usual(mine.encoder, &q)) == used(&mine)
        });
        if let Some(picture) = same {
            let (performance, lenient) = (self.performance(&m, &j, 0.0), self.performance(&m, &j, self.chance()));
            let s = self.usual(mine.encoder, &self.pictures[picture]);
            self.tried.push(Tried { performance, lenient, picture, s, demanding: false, cost: self.yard.losses(&m).0, measured: m.clone(), judged: j.clone() });
        }
        let (w, h) = cfg.output_size(self.pc.native.0, self.pc.native.1);
        self.record_trial(format!("{w}x{h} at {} fps", cfg.fps), cfg.fps, &mine, &m, &j);
        if m.failed.is_none() {
            self.before = Some((self.trials.len() - 1, self.performance(&m, &j, 0.0), self.yard.losses(&m).0));
        }
        if !j.ok() {
            let suspect = suspects(j.symptom, &mine).first().copied();
            self.findings.push(Finding {
                title: "Your current settings are too much for this PC.".into(),
                data: format!("{}, {}: {}.", rate_name(&mine), effort_name(&mine), j.why),
                meaning: suspect.map_or("No single setting stands out as the reason.".into(), |(k, why)| format!("Most likely to blame: {}, because {why}. {}", k.name().to_lowercase(), k.about(&mine, cfg.fps))),
            });
        }
        Ok(())
    }

    // ---- the start ------------------------------------------------------------------------------

    /// The recommended settings, at the highest frame rate at which they or lighter ones get a good grade. Also says whether
    /// they did without any change. If nothing does, what came closest.
    fn begin(&mut self, encoders: &mut Vec<VideoEncoderKind>) -> Result<(Tried, bool), Stop> {
        let mut first = true;
        loop {
            let encoder = encoders[0];
            self.guilty.clear();
            for picture in 0..self.pictures.len() {
                let p = self.pictures[picture];
                let last = picture + 1 == self.pictures.len();
                let t = self.try_out(picture, &self.usual(encoder, &p))?;
                if std::mem::take(&mut first) {
                    self.current(&t)?;
                }
                let direct = t.ok();
                let found = if direct {
                    Some(t)
                } else if !last && self.beyond_repair(&t, &p) {
                    None
                } else {
                    self.study(picture, encoder);
                    self.mend(&t, None, if p.fps > 60 { MOST_FIXES / 2 } else { MOST_FIXES })?
                };
                let Some(found) = found else {
                    let light = self.found(picture, &self.lightest(encoder, &p)).filter(|t| p.fps > 60 && t.measured.repeated > self.yard.repeats);
                    if let Some(t) = light {
                        self.reasons.push(format!(
                            "Not {} fps: even with the lightest settings, only about {:.0} of {} frames per second were new ones, although the test scene ran at {:.0} fps. Windows doesn't hand over every frame of the game.",
                            p.fps, p.fps as f64 * (1.0 - t.measured.repeated), p.fps, t.measured.game_fps
                        ));
                    }
                    continue;
                };
                if self.worth_its_fps(picture, encoder)? {
                    self.explain_picture(picture);
                    return Ok((found, direct));
                }
            }
            // It doesn't work at all next to a game? Then another one has to.
            if encoders.len() > 1 && self.tried.iter().filter(|t| t.s.encoder == encoder).all(|t| t.measured.failed.is_some()) {
                encoders.remove(0);
                continue;
            }
            let closest = self.gentlest();
            self.reasons.push(format!("{}: nothing that was tried got a good grade, and this came closest.", self.pictures[closest.picture].name()));
            return Ok((closest, false));
        }
    }

    /// So far over the limit that fewer frames per second are the only way.
    fn beyond_repair(&self, t: &Tried, p: &Picture) -> bool {
        // The lightest effort takes a little more than half the work of the normal one. And frames that Windows doesn't hand over
        // don't come back with other settings.
        t.measured.failed.is_none() && (t.judged.load > 2.5 || (p.fps > 60 && t.judged.symptom == Symptom::Gaps && !Knob::LookAhead.is_on(&t.s) && t.measured.lost < 0.005))
    }

    /// More than 60 fps cost bits and work. Does an ordinary game get more new frames for it, or just more
    /// repeats? Both frame rates are tried in one, with the lightest options, so that nothing else counts.
    fn worth_its_fps(&mut self, picture: usize, encoder: VideoEncoderKind) -> Result<bool, Stop> {
        let p = self.pictures[picture];
        let fps = p.fps;
        let wish = fps as f64 * ORDINARY_GAME;
        // The test scene itself is hardly faster than that? Then it has shown it already.
        if fps <= 60 || self.yard.base.game_fps < wish * 1.2 {
            return Ok(true);
        }
        let fast = self.config(picture, &self.lightest(encoder, &p));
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
        let p = self.pictures[picture];
        let (name, fps) = (p.name(), p.fps);
        let repeated = self.tried.iter().rev().find(|t| t.picture == picture && t.ok()).map_or(0.0, |t| t.measured.repeated);
        if picture == 0 {
            self.reasons.push(if repeated < NOTICEABLE {
                format!("{name}: your PC has room for the highest frame rate that was allowed.")
            } else {
                format!("{name}: the highest frame rate that was allowed, and it stays within the limits.")
            });
        }
        if repeated >= NOTICEABLE {
            let new = fps as f64 * (1.0 - repeated);
            self.reasons.push(format!("Not every frame is a new one: about {new:.0} of {fps} per second are, because Windows doesn't hand over every frame of the game."));
        }
        if picture == 0 {
            return;
        }
        let why = self.tried.iter().rev().find(|t| t.picture < picture && t.measured.failed.is_none() && !t.ok()).map(|t| (self.pictures[t.picture].name(), t.judged.why.clone()));
        self.reasons.push(match why {
            Some((more, why)) => format!("{name}: with {more}, {why}."),
            None => format!("{name}: your PC has room for it."),
        });
    }

    /// The one that came closest, when nothing fits.
    fn gentlest(&self) -> Tried {
        let working = self.tried.iter().filter(|t| t.measured.failed.is_none());
        let best = working.min_by(|a, b| a.judged.strain.total_cmp(&b.judged.strain)).cloned();
        best.unwrap_or_else(|| {
            let picture = self.pictures.len() - 1;
            let s = self.lightest(VideoEncoderKind::X264, &self.pictures[picture]);
            Tried { picture, s, demanding: false, measured: Measured::default(), judged: Judgement::default(), cost: 0.0, performance: 0.0, lenient: 0.0 }
        })
    }

    // ---- finding the culprit --------------------------------------------------------------------

    /// Takes away from settings with a bad grade what most likely caused it, one thing at a time, until the grade is good. What
    /// doesn't help is put back: it wasn't that. None if nothing helps. `good`: settings that work, if there are any. Then only
    /// what differs from them can be to blame.
    fn mend(&mut self, first: &Tried, good: Option<&EncoderSettings>, most: u32) -> Result<Option<Tried>, Stop> {
        let picture = first.picture;
        let mut now = first.clone();
        let mut innocent: Vec<Knob> = good.map_or(Vec::new(), |g| { let differ = Knob::between(&first.s, g); Knob::ALL.into_iter().filter(|k| !differ.contains(k)).collect() });
        for left in (0..most).rev() {
            let next = if left == 0 && good.is_none() { None } else { self.next_fix(&now, &innocent) };
            // At the end of the list there is only everything at once.
            let (knobs, why, s) = match next {
                Some(n) => n,
                None if good.is_some() => return Ok(None),
                None => {
                    let s = self.lightest(now.s.encoder, &self.pictures[picture]);
                    if self.found(picture, &s).is_some() {
                        return Ok(None);
                    }
                    (Knob::between(&now.s, &s), "together they are all that can be taken away", s)
                }
            };
            let t = self.try_out(picture, &s)?;
            let change = Change { knobs, why, from: now.clone(), to: t.clone() };
            let (cured, helped) = (change.cured(), change.helped());
            if let ([knob], false) = (&change.knobs[..], helped) {
                innocent.push(*knob);
            } else if let ([knob], true) = (&change.knobs[..], cured) {
                self.guilty.extend(Some(*knob).filter(|k| k.is_on(&now.s)));
            }
            self.changes.push(change);
            if cured {
                return Ok(Some(t));
            }
            if helped {
                now = t;
            }
        }
        Ok(None)
    }

    /// What to change next, and why.
    fn next_fix(&self, now: &Tried, innocent: &[Knob]) -> Option<(Vec<Knob>, &'static str, EncoderSettings)> {
        let p = self.pictures[now.picture];
        let list: Vec<_> = suspects(now.judged.symptom, &now.s).into_iter().filter(|s| !innocent.contains(&s.0)).collect();
        // How much work something is, the lab knows. So this goes straight to the best that fits, instead of step by step.
        if matches!(now.judged.symptom, Symptom::EncoderFull | Symptom::ProcessorFull) && self.lab_of(now.picture).is_some() {
            let size = self.look_of(&now.s).map_or(f64::MAX, |l| l.kbps * 1.05);
            let lighter = |c: &Candidate| c.s != now.s && c.s.rate_control == now.s.rate_control && at_least(&now.s, &c.s) && c.look.kbps <= size;
            let all = self.candidates().into_iter().filter(|c| lighter(c) && self.fits_limits(c, &p) && !self.ruled_out(c, &p));
            let best = all.max_by(|a, b| self.value(a, &p).total_cmp(&self.value(b, &p)))?;
            let knobs = Knob::between(&now.s, &best.s);
            let why = list.iter().find(|s| knobs.contains(&s.0)).map_or("the lab shows that it takes work off the encoder", |s| s.1);
            return Some((knobs, why, best.s));
        }
        let failed = |s: &EncoderSettings| self.found(now.picture, s).is_some_and(|t| !t.ok());
        list.into_iter().find_map(|(knob, why)| Some((vec![knob], why, knob.relax(&now.s).filter(|s| !failed(s))?)))
    }

    // ---- the lab --------------------------------------------------------------------------------

    /// How the picture and the encoder's work change with each quality level and each option.
    fn study(&mut self, picture: usize, encoder: VideoEncoderKind) {
        if self.lab.as_ref().is_some_and(|l| l.0 == picture && l.1.start.0.encoder == encoder) {
            return;
        }
        let p = self.pictures[picture];
        let (caps, start) = (self.caps(encoder), self.usual(encoder, &p));
        (self.lab, self.looks_left) = (None, MOST_LOOKS);
        self.known.clear();
        let (efforts, levels) = (efforts(&caps, &start), levels(&caps, &start, self.ceiling(&p)));
        let count = efforts.len() + levels.len() - 1;
        self.bench.stage(true, count as u32 + 4);
        let bench = &mut *self.bench;
        let lab = Lab::explore(efforts, levels, &mut |list| bench.looks(list, p.size, p.fps));
        self.steps.push(match &lab {
            Some(l) => Step {
                what: format!("Picture quality of {}", encoder.label()),
                result: format!("{} settings compared with the original: each option by itself, and quality levels from 16 to 24", l.levels.len() + l.efforts.len()),
                ok: true,
            },
            None => Step { what: "Picture quality".into(), result: "It can't be compared with the original on this PC, so the default quality is kept".into(), ok: false },
        });
        self.lab = lab.map(|l| (picture, l));
        self.learn_ratio();
        self.bench.stage(false, 8);
    }

    fn lab_of(&self, picture: usize) -> Option<&Lab> {
        self.lab.as_ref().filter(|l| l.0 == picture).map(|l| &l.1)
    }

    /// The lab says how long a frame takes, the game how much of that shows as load.
    fn learn_ratio(&mut self) {
        let Some((picture, _)) = self.lab else { return };
        let ms = 10.0 / self.pictures[picture].fps as f64;
        let load = |t: &Tried| if t.s.encoder.is_hardware() { t.measured.encoder } else { t.measured.cpu };
        let mut all: Vec<f64> = self.tried.iter().filter(|t| t.picture == picture).filter_map(|t| Some(load(t).filter(|l| (1.0..99.0).contains(l))? * ms / self.look_of(&t.s)?.ms)).collect();
        all.sort_by(f64::total_cmp);
        if let Some(r) = all.get(all.len() / 2) {
            self.ratio = r.clamp(0.1, 10.0);
        }
    }

    /// How busy the video encoder gets, or the processor if that does the work, in percent.
    fn busy(&self, l: &Look, p: &Picture) -> f64 {
        l.ms * p.fps as f64 / 10.0 * self.ratio
    }

    /// Everything that can be put together, with exact figures where there are some.
    fn candidates(&self) -> Vec<Candidate> {
        let mut all: Vec<Candidate> = self.lab.iter().flat_map(|l| l.1.candidates()).collect();
        for (s, look) in &self.known {
            match all.iter_mut().find(|c| c.s == *s) {
                Some(c) => (c.look, c.exact) = (*look, true),
                None => all.push(Candidate { s: s.clone(), look: *look, exact: true }),
            }
        }
        all
    }

    fn look_of(&self, s: &EncoderSettings) -> Option<Look> {
        self.candidates().into_iter().find(|c| c.s == *s).map(|c| c.look)
    }

    /// Does it keep to the file size and the memory?
    fn fits_limits(&self, c: &Candidate, p: &Picture) -> bool {
        let f = fields(c.s.encoder, c.s.rate_control);
        let most = self.ceiling(p);
        if f.max_bitrate || f.bitrate {
            return if f.max_bitrate { c.s.max_bitrate_kbps <= most } else { c.s.bitrate_kbps <= most };
        }
        // Nothing limits it, so busier scenes than the test's need some room.
        self.answers.size_limit.is_none() && c.look.kbps * 1.25 <= most as f64
    }

    /// Would it only repeat a failure, or fail for a reason that is known already?
    fn ruled_out(&self, c: &Candidate, p: &Picture) -> bool {
        let budget = if c.s.encoder.is_hardware() { self.yard.budget.encoder } else { self.yard.budget.cpu };
        if self.busy(&c.look, p) > budget || c.look.ms > 700.0 / p.fps as f64 || self.guilty.iter().any(|k| k.is_on(&c.s)) {
            return true;
        }
        let same = |t: &&Tried| t.s.encoder == c.s.encoder && self.pictures[t.picture] == *p;
        // What was too much stays too much with more of everything.
        self.tried.iter().filter(same).filter(|t| !t.ok()).any(|t| {
            let more = || at_least(&c.s, &t.s) && c.look.kbps >= t.measured.mbps * 900.0 && self.look_of(&t.s).is_none_or(|l| c.look.ms >= l.ms * 0.95);
            t.s == c.s || if t.measured.failed.is_some() { same_effort(&t.s, &c.s) && t.s.rate_control == c.s.rate_control } else { more() }
        })
    }

    /// Did the game take at least as much already?
    fn implied(&self, c: &Candidate, picture: usize) -> bool {
        self.tried.iter().filter(|t| t.ok() && !t.demanding && t.picture == picture && t.s.encoder == c.s.encoder).any(|t| {
            at_least(&t.s, &c.s) && c.look.kbps <= t.measured.mbps * 1050.0 && self.look_of(&t.s).is_some_and(|l| c.look.ms <= l.ms * 1.05)
        })
    }

    /// The overall grade to be expected.
    fn value(&self, c: &Candidate, p: &Picture) -> f64 {
        let busy = self.busy(&c.look, p);
        let mut performance = grade::performance(&Impact { encoder: Some(busy), ..Impact::default() });
        if let Some(x) = &self.price {
            // How far it is on the way from the start to the finest settings, by work or by size.
            let way = |now: f64, (from, to): (f64, f64)| if to > from * 1.05 { (now - from) / (to - from) } else { 0.0 };
            performance -= x.drop * way(busy, x.busy).max(way(c.look.kbps, x.kbps)).clamp(0.0, 1.0);
        }
        self.overall(picture_grade(&c.look), performance, c.look.kbps, p)
    }

    /// The best of all candidates that `wanted` lets through. Measured as a whole before it is trusted: a sum of parts
    /// can be wrong, and the most promising ones are those where it is wrong in their favour.
    fn best(&mut self, picture: usize, wanted: &dyn Fn(&Self, &Candidate) -> bool, value: &dyn Fn(&Self, &Candidate) -> f64) -> Option<Candidate> {
        let p = self.pictures[picture];
        loop {
            let all = self.candidates().into_iter().filter(|c| (c.exact || self.looks_left > 0) && wanted(self, c));
            let best = all.map(|c| (value(self, &c), c)).max_by(|a, b| a.0.total_cmp(&b.0))?.1;
            if best.exact {
                return Some(best);
            }
            self.looks_left -= 1;
            // (What can't be measured doesn't work here.)
            let look = self.bench.look(&best.s, p.size, p.fps).unwrap_or(Look { ms: f64::MAX, ..best.look });
            self.known.push((best.s, look));
        }
    }

    // ---- better than the start ------------------------------------------------------------------

    /// Is there room for a better picture, and how much of it is worth using? Returns the choice, and the recording of the
    /// finest settings.
    fn climb(&mut self, start: &Tried, chosen: EncoderSettings, first_good: bool) -> Result<(EncoderSettings, Option<Tried>), Stop> {
        let (picture, p) = (start.picture, self.pictures[start.picture]);
        let Some(own) = self.look_of(&start.s).map(|look| Candidate { s: start.s.clone(), look, exact: true }) else { return Ok((chosen, None)) };
        let fits = self.fits_limits(&own, &p);
        // It took changes to get here, so there is no room for more.
        if !first_good && fits {
            return Ok((chosen, None));
        }
        // A target quality that is always at its ceiling is only a bitrate with another name.
        let pinned = own.look.capped.max(PINNED);
        let open = |me: &Self, c: &Candidate| c.s != start.s && c.look.capped <= pinned && me.fits_limits(c, &p) && !me.ruled_out(c, &p);
        let mine = picture_grade(&own.look);
        let finest = self.best(picture, &|me, c| open(me, c) && picture_grade(&c.look) > mine + 0.5, &|_, c| picture_grade(&c.look) - c.look.kbps * 1e-7);
        // While the game rests anyway: the one that is needed next, if all goes well.
        // Nothing is changed without a reason.
        let gain = |me: &Self, c: &Candidate| me.value(c, &p) - MARGIN * Knob::between(&start.s, &c.s).len() as f64;
        self.best(picture, &open, &gain);
        let mut top = None;
        if let Some(finest) = finest.filter(|_| first_good) {
            let t = self.try_out(picture, &finest.s)?;
            if t.ok() {
                let (a, b) = (self.busy(&own.look, &p), self.busy(&finest.look, &p));
                let expected = |busy| grade::performance(&Impact { encoder: Some(busy), ..Impact::default() });
                let drop = (start.lenient - t.lenient - (expected(a) - expected(b))).max(0.0);
                self.price = Some(Price { drop, busy: (a, b), kbps: (own.look.kbps, finest.look.kbps) });
            } else {
                self.mend(&t, Some(&start.s), 4)?;
            }
            top = Some(t);
        }
        for _ in 0..3 {
            let least = if fits { self.value(&own, &p) } else { f64::MIN };
            let Some(c) = self.best(picture, &|me, c| open(me, c) && gain(me, c) > least, &gain) else { break };
            if self.implied(&c, picture) || self.try_out(picture, &c.s)?.ok() {
                return Ok((c.s, top));
            }
        }
        Ok((chosen, top))
    }

    // ---- the demanding game ---------------------------------------------------------------------

    /// Makes the game demanding, and learns again what the game alone and the smallest recording look like there.
    fn enter_demanding(&mut self, encoder: VideoEncoderKind, fps: u32) -> Result<bool, Stop> {
        // The test scene itself is hardly faster than that? Then it has shown it already.
        if self.demanding || self.yard.base.game_fps < DEMANDING * 1.2 {
            return Ok(self.demanding);
        }
        self.bench.slow_down(DEMANDING)?;
        self.demanding = true;
        let first = self.bench.baseline()?;
        let calm = std::mem::replace(&mut self.yard, Yardstick::new(self.answers.priority, first));
        self.yard.noise = calm.noise;
        self.yard.stall = STALL_DEMANDING;
        self.calm = Some(calm);
        self.since_base = 0;
        // This one only shows what is normal there, so nothing about it can be too much.
        let cfg = self.smallest(encoder, fps);
        let m = self.reference(&cfg, "The smallest recording of a demanding game")?;
        if m.failed.is_none() {
            let (fps, _) = self.yard.set_floor(self.yard.losses(&m));
            // Windows doesn't hand over every frame of a slow game, whatever the settings.
            self.yard.repeats = (m.repeated + 0.03).clamp(0.05, 0.60);
            self.yard.withheld = m.repeated.min(self.yard.repeats - 0.03);
            self.withheld = self.yard.withheld;
            let result = format!("game {:.0} fps ({fps:.1}% less), {:.0}% of the frames repeated: what it costs to have a recorder running at all", m.game_fps, m.repeated * 100.0);
            self.steps.push(Step { what: "Demanding game: the smallest possible recording".into(), result, ok: true });
        }
        Ok(true)
    }

    fn leave_demanding(&mut self) -> Result<(), Stop> {
        if let Some(calm) = self.calm.take() {
            self.bench.speed_up()?;
            self.demanding = false;
            self.yard = calm;
            self.since_base = BASE_EVERY;
        }
        Ok(())
    }

    /// Does it hold in a game that leaves the graphics card nothing to spare? If not, what does?
    fn demand(&mut self, picture: usize, s: EncoderSettings) -> Result<EncoderSettings, Stop> {
        if !self.enter_demanding(s.encoder, self.pictures[picture].fps)? {
            return Ok(s);
        }
        let t = self.try_out(picture, &s)?;
        let result = if t.ok() {
            s
        } else if let Some(t) = self.mend(&t, None, MOST_FIXES)? {
            t.s
        } else {
            let all = self.tried.iter().filter(|t| t.demanding && t.picture == picture && t.measured.failed.is_none());
            let closest = all.min_by(|a, b| a.judged.strain.total_cmp(&b.judged.strain)).cloned().unwrap_or(t);
            self.strained = Some(closest.judged.why);
            closest.s
        };
        self.leave_demanding()?;
        Ok(result)
    }

    // ---- the last check -------------------------------------------------------------------------

    /// The result for longer, with a clip that is really saved. If it doesn't hold, the next best one.
    fn confirm(&mut self, mut picture: usize, good: Vec<EncoderSettings>) -> Result<(EncoderSettings, Tried), Stop> {
        self.leave_demanding()?;
        self.since_base = BASE_EVERY; // the final figures deserve a fresh comparison
        let mut queue: std::collections::VecDeque<EncoderSettings> = good.into();
        let mut best: Option<Tried> = None;
        let mut repeated = false;
        for _ in 0..6 {
            let Some(s) = queue.front().cloned() else { break };
            let cfg = self.config(picture, &s);
            let t = self.try_config(picture, &s, &cfg, true)?;
            // Nothing is near its limit, and yet it failed? Then something else may have got in the way.
            let odd = !t.ok() && t.measured.failed.is_none() && t.judged.load <= 1.0;
            let holds = t.ok();
            if best.as_ref().is_none_or(|b| holds || t.judged.strain < b.judged.strain) {
                best = Some(t);
            }
            if let Some(factor) = self.too_large(&best) {
                self.trim *= factor;
                self.steps.push(Step { what: "Size of the saved clip".into(), result: "Larger than your limit, so the bitrate goes down".into(), ok: false });
                best = None;
                let most = self.ceiling(&self.pictures[picture]);
                for s in &mut queue {
                    s.bitrate_kbps = s.bitrate_kbps.min(most * 4 / 5).max(MIN_BITRATE);
                    s.max_bitrate_kbps = s.max_bitrate_kbps.min(most);
                }
                continue;
            }
            if holds {
                break;
            }
            if odd && !repeated {
                repeated = true;
                continue;
            }
            queue.pop_front();
            if queue.is_empty() {
                let light = self.lightest(s.encoder, &self.pictures[picture]);
                if same_effort(&light, &s) {
                    if picture + 1 == self.pictures.len() {
                        break;
                    }
                    picture += 1;
                }
                queue.push_back(self.lightest(s.encoder, &self.pictures[picture]));
            }
        }
        let Some(best) = best else {
            return Err(Stop::Failed("Clips stay larger than your size limit, whatever the bitrate. Allow a larger size.".into()));
        };
        Ok((best.s.clone(), best))
    }

    /// The factor that brings the saved clip below the user's limit, if it is above it.
    fn too_large(&self, t: &Option<Tried>) -> Option<f64> {
        let (limit, clip) = (self.answers.size_limit?, t.as_ref()?.measured.clip.as_ref()?);
        let ratio = clip.mb_for(limit.seconds) / limit.mb as f64;
        (clip.problem.is_none() && ratio > 1.0).then(|| (0.95 / ratio).max(0.3))
    }

    // ---- the result -----------------------------------------------------------------------------

    fn finish(mut self, s: EncoderSettings, last: Tried, top: Option<Tried>) -> Result<Outcome, Stop> {
        if let Some(e) = &last.measured.failed {
            return Err(Stop::Failed(format!("Recording didn't work reliably: {e}")));
        }
        let picture = last.picture;
        let p = self.pictures[picture];
        let config = self.config(picture, &s);
        let look = self.lab_of(picture).and(self.look_of(&s));
        self.explain_choice(&s, &last, look, &p);
        self.explain_demanding(&s, picture);
        let cost_after = last.cost;
        let mut caution = if !last.ok() {
            Some(format!("Recording is hard work for this PC: even with these settings, {}. They are the ones that came closest. A lower resolution on the Recording page takes less work.", last.judged.why))
        } else {
            // Within the limits only because no setting can do better.
            (cost_after > 10.0).then(|| format!("Recording costs games on this PC about {cost_after:.0}% of their fps, and lighter settings hardly change that. Pause recording when you need every frame."))
        };
        if let Some(why) = &self.strained {
            caution = Some([caution.unwrap_or_default(), format!("In very demanding games, even these settings may be too much: {why}. A lower resolution on the Recording page takes less work.")].join(" ").trim().to_string());
        }
        let f = fields(config.video_encoder, config.rate_control);
        let clip_seconds = self.answers.size_limit.map_or(config.replay_seconds, |l| l.seconds);
        let kbps = f.max_bitrate.then_some(config.max_bitrate_kbps).or(f.bitrate.then_some(config.bitrate_kbps));
        let clip_mb = kbps.map(|k| ((k as u64 + config.audio_bps() / 1000) * clip_seconds as u64).div_ceil(8000) as u32);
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
        let (grades, grades_before) = self.grade_all(&last, look.as_ref());
        let options = self.alternatives(&s, picture, look, clip_seconds);
        let looks = |s: &EncoderSettings| self.look_of(s);
        let begin = self.tried.iter().find(|t| t.picture == picture && t.s.encoder == s.encoder);
        let story = Story { lab: self.lab_of(picture), changes: &self.changes, begin, top: top.as_ref(), looks: &looks, fps: p.fps, encoder: s.encoder };
        let mut all = findings::all(&story);
        all.extend(self.findings);
        Ok(Outcome {
            caution,
            reasons: self.reasons,
            clip_mb,
            clip_seconds,
            busy_clip_mb,
            game_fps: self.yard.base.game_fps,
            cost_before: self.before.map(|b| b.2),
            cost_after,
            after: last.measured,
            steps: self.steps,
            findings: all,
            options,
            trials: self.trials,
            picture: look.map(|l| PictureScore { ssim: l.ssim, worst: l.worst }),
            grades: Some(grades),
            grades_before,
            bare: self.bare,
            config,
        })
    }

    /// Grades for every recording, now that all pictures are known. Returns those of the result and of the settings before.
    fn grade_all(&mut self, last: &Tried, look: Option<&Look>) -> (Grades, Option<Grades>) {
        let fps = self.pictures[last.picture].fps;
        let mut known: Vec<(EncoderSettings, Look)> = match self.lab_of(last.picture) {
            Some(_) => self.candidates().into_iter().filter(|c| c.exact).map(|c| (c.s, c.look)).collect(),
            None => Vec::new(),
        };
        // What was recorded with settings the lab hasn't seen exactly like that yet is compared now, all at once.
        let mut missing: Vec<EncoderSettings> = Vec::new();
        for (trial, (s, at, ..)) in self.trials.iter().zip(&self.sources) {
            if *at == fps && trial.grades.is_some() && !missing.contains(s) && !known.iter().any(|c| c.0 == *s) {
                missing.push(s.clone());
            }
        }
        if !missing.is_empty() {
            let looks = self.bench.looks(&missing, self.size(), fps);
            known.extend(missing.into_iter().zip(looks).filter_map(|(s, look)| Some((s, look?))));
        }
        for i in 0..self.trials.len() {
            let (s, at, lost, repeated) = &self.sources[i];
            // (At another frame rate the same settings make another picture. It is only worth comparing for the user's own.)
            let mine = self.before.is_some_and(|b| b.0 == i);
            let mut look = known.iter().find(|c| *at == fps && c.0 == *s).map(|c| c.1);
            if look.is_none() && mine {
                look = self.bench.look(s, self.start.output_size(self.pc.native.0, self.pc.native.1), *at);
            }
            let Some(g) = self.trials[i].grades else { continue };
            self.trials[i].grades = Some(self.grades(look.as_ref(), g.performance, (*lost, *repeated), self.trials[i].mbps, *at));
        }
        let before = self.before.and_then(|b| self.trials[b.0].grades);
        let m = &last.measured;
        (self.grades(look, last.performance, self.flaws(m), m.mbps, fps), before)
    }

    /// Why these and not others, with the figures that decided it.
    fn explain_choice(&mut self, s: &EncoderSettings, last: &Tried, look: Option<Look>, p: &Picture) {
        self.reasons.push(format!("{}, {}: {}.", s.encoder.label(), rate_name(s), effort_name(s)));
        self.reasons.push(match (self.answers.plays_everywhere, s.encoder.codec()) {
            (true, VideoCodec::H264) => "H.264, because your clips must play everywhere. Other encoders were not tested.".into(),
            (true, _) => "A newer format than H.264, because that isn't possible here.".to_string(),
            (false, VideoCodec::H264) => "H.264, because this PC or the file format has nothing newer.".into(),
            (false, _) => "The newest format this PC and the file format can do, because that is fine for you. Other encoders were not tested.".into(),
        });
        let begin = self.usual(s.encoder, p);
        self.reasons.push(if *s == begin {
            "These are also LuxReplay's recommended default settings. The test found nothing that is worth changing.".into()
        } else {
            let knobs: Vec<String> = Knob::between(&begin, s).iter().map(|k| k.name().to_lowercase()).collect();
            format!("The test began with LuxReplay's recommended default settings ({}, {}) and changed {} from there.", rate_name(&begin), effort_name(&begin), knobs.join(", "))
        });
        if let Some(l) = look {
            let busy = last.measured.encoder.map_or(String::new(), |b| format!(", video encoder {b:.0}% busy"));
            self.reasons.push(format!(
                "Quality {}, performance {}. It is {:.1}% like the original ({:.1}% in the worst moments), {:.0} Mbps in fast action{busy}.",
                grade::text(grade::quality(&PictureScore { ssim: l.ssim, worst: l.worst }, last.measured.lost, last.measured.repeated)),
                grade::text(last.performance),
                l.ssim * 100.0, l.worst * 100.0, l.kbps / 1000.0
            ));
            if self.answers.priority.invisible(&l) {
                self.reasons.push("More data would only make files larger: at this quality hardly anybody sees a difference in a moving picture any more.".into());
            }
            if l.capped >= PINNED && fields(s.encoder, s.rate_control).max_bitrate {
                let limit = if self.answers.size_limit.is_some() { "your size limit" } else { "the maximum bitrate" };
                self.reasons.push(format!("In fast action {limit} holds the picture back {:.0}% of the time. A higher one would look better there.", l.capped * 100.0));
            }
        }
        // What the user had switched on and shouldn't need.
        let mine = self.start.encoder_settings();
        if mine.encoder == s.encoder {
            let off = [
                (Knob::LookAhead, mine.lookahead && !s.lookahead),
                (Knob::Adaptive, mine.adaptive_quantization && !s.adaptive_quantization),
                (Knob::Tuning, mine.tuning == "uhq" && s.tuning != "uhq"),
                (Knob::Passes, rank(MULTIPASS, &mine.multipass) > rank(MULTIPASS, &s.multipass)),
            ];
            for (knob, _) in off.into_iter().filter(|(k, off)| *off && k.relax(&mine).is_some()) {
                let how = if knob.is_on(&mine) { "off, unlike in your settings now" } else { "less than you have now" };
                self.reasons.push(format!("{}: {how}. {}", knob.name(), knob.about(&mine, p.fps)));
            }
        }
    }

    fn explain_demanding(&mut self, s: &EncoderSettings, picture: usize) {
        let Some(t) = self.tried.iter().rev().find(|t| t.demanding && t.s == *s && t.picture == picture) else { return };
        let (m, fps) = (&t.measured, self.pictures[picture].fps);
        let bad = m.lost + m.repeated;
        self.reasons.push(if self.withheld >= NOTICEABLE && bad < self.withheld + 0.03 {
            format!(
                "In a demanding game at {:.0} fps, about {:.0} of the clip's {fps} frames per second were repeats. The smallest recording had as many, so it isn't these settings: Windows doesn't always hand over every frame of a game.",
                m.game_fps,
                (bad * fps as f64).max(1.0)
            )
        } else if bad < 0.01 {
            format!("It holds in a demanding game too: at {:.0} fps, less than 1% of the clip's frames were lost or repeated.", m.game_fps)
        } else {
            let slight = if bad < NOTICEABLE { "hardly noticeable" } else { "which may show as slight stutter" };
            format!("In a demanding game at {:.0} fps, about {:.0} of the clip's {fps} frames per second were lost or repeated, {slight}.", m.game_fps, (bad * fps as f64).max(1.0))
        });
    }

    /// Finer and smaller ones that were recorded on the way and did well.
    fn alternatives(&self, chosen: &EncoderSettings, picture: usize, look: Option<Look>, seconds: u32) -> Vec<Alternative> {
        let (Some(own), true) = (look, self.lab_of(picture).is_some()) else { return Vec::new() };
        let p = self.pictures[picture];
        let of = |t: &&Tried| t.picture == picture && t.s != *chosen;
        let failed = |s: &EncoderSettings| self.tried.iter().filter(of).any(|t| t.s == *s && !t.ok());
        let good: Vec<(&Tried, Look)> = self.tried.iter().filter(of).filter(|t| t.ok() && !t.demanding && !failed(&t.s)).filter_map(|t| Some((t, self.look_of(&t.s)?))).collect();
        let good: Vec<_> = good.into_iter().filter(|(t, l)| self.fits_limits(&Candidate { s: t.s.clone(), look: *l, exact: true }, &p)).collect();
        let finer = good.iter().filter(|(_, l)| picture_grade(l) > picture_grade(&own) + 1.0).max_by(|a, b| a.1.db.total_cmp(&b.1.db));
        let smaller = good.iter().filter(|(_, l)| l.kbps < own.kbps * 0.8).min_by(|a, b| a.1.kbps.total_cmp(&b.1.kbps));
        let offers = [
            ("Finer picture", "Closer to the original, for those who look at still pictures or edit their clips.", finer),
            ("Smaller files", "Takes less space, with a little less detail in fast action.", smaller),
        ];
        let option = |(title, why, found): (&str, &str, Option<&(&Tried, Look)>)| {
            let (t, look) = found?;
            let mbps = t.measured.mbps.max(0.1);
            let mut but: Vec<String> = Vec::new();
            if look.kbps > own.kbps * 1.2 {
                but.push(format!("Files are {:.1} times as large.", look.kbps / own.kbps));
            }
            if !self.tried.iter().any(|x| x.demanding && x.picture == picture && x.s == t.s) && self.tried.iter().any(|x| x.demanding) {
                but.push("It wasn't tried in a demanding game.".into());
            }
            Some(Alternative {
                title: title.into(),
                why: why.into(),
                but: (!but.is_empty()).then(|| but.join(" ")),
                cost: t.cost,
                encoder: t.measured.encoder,
                mbps,
                clip_mb: (mbps * seconds as f64 / 8.0).ceil() as u32,
                picture: Some(PictureScore { ssim: look.ssim, worst: look.worst }),
                grades: Some(self.grades(Some(look), t.performance, (t.measured.lost, t.measured.repeated), mbps, p.fps)),
                config: self.config(picture, &t.s),
            })
        };
        offers.into_iter().filter_map(option).collect()
    }
}

fn picture_grade(l: &Look) -> f64 {
    grade::picture(&PictureScore { ssim: l.ssim, worst: l.worst })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optimize::knowledge::quality_range;
    use std::cell::Cell;
    use VideoEncoderKind as Enc;

    /// A made-up PC. What its lab says and what happens next to the game follow from the same figures.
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
        looked: Vec<EncoderSettings>,
        /// So many of the last checks show many repeated frames for no reason.
        blips: Cell<u32>,
        /// Look-ahead makes the game stutter.
        ahead_stutters: bool,
        /// Share of repeated frames with look-ahead.
        repeats: f64,
        /// How much larger than the ceiling clips really come out.
        overshoot: f64,
        /// Percent the game gets slower with every measurement, as the PC warms up.
        drift: f64,
        /// Share of the game's frames that Windows hands over.
        delivers: f64,
        /// The game's speed after `slow_down`.
        slowed: Option<f64>,
        cancel_after: u32,
        /// Percent of bitrate saved, and times the work, of the encoder's options.
        eyes: fn(&EncoderSettings) -> (f64, f64),
        /// Milliseconds each frame waits with HEVC's adaptive quantization in a demanding game.
        stall: f64,
        /// Milliseconds a lossless frame of 1080p takes, by encoder.
        lossless: fn(Enc) -> f64,
        /// Percent of the game's fps that 100 Mbps cost.
        bits_drag: f64,
        /// Every so many recordings, the game stutters because of something else.
        hiccups: u32,
        blind: bool,
    }

    /// Better presets look better and take longer; nothing surprising.
    fn plain(s: &EncoderSettings) -> (f64, f64) {
        let preset = rank(s.encoder.presets(), &s.preset) as f64;
        let on = |yes: bool, points: f64| if yes { points } else { 0.0 };
        let gain = preset * 2.0 + rank(MULTIPASS, &s.multipass) as f64 + on(s.lookahead, 3.0) + on(s.adaptive_quantization, 2.0) + on(s.tuning == "uhq", 4.0);
        let normal = rank(s.encoder.presets(), &EncoderSettings::defaults(s.encoder).preset) as f64;
        (gain, 1.25f64.powf(preset - normal) * if s.lookahead { 1.15 } else { 1.0 } * if s.tuning == "uhq" { 1.5 } else { 1.0 })
    }

    impl Default for Fake {
        fn default() -> Self {
            Fake {
                game_fps: 160.0, capture: 1.0, encoder: 1500.0, drag: 4.0, broken: None, mbps: 25.0, jitter: 0.0, runs: Cell::new(0), recorded: Vec::new(), looked: Vec::new(), cancel_after: 10_000,
                overshoot: 1.0, ahead_stutters: false, repeats: 0.0, blips: Cell::new(0), drift: 0.0, delivers: 1.0, slowed: None, eyes: plain, stall: 0.0, lossless: |_| 3.0, bits_drag: 0.0, hiccups: 0, blind: false,
            }
        }
    }

    const NATIVE: (u32, u32) = (2560, 1440);

    impl Fake {
        fn wobble(&self) -> f64 {
            self.runs.set(self.runs.get() + 1);
            1.0 + if self.runs.get() % 2 == 0 { self.jitter } else { -self.jitter } / 200.0
        }

        fn game(&self, loss: f64) -> Measured {
            let fps = self.slowed.unwrap_or(self.game_fps) * (1.0 - loss / 100.0) * self.wobble() * (1.0 - self.drift / 100.0).powi(self.runs.get() as i32);
            Measured { game_fps: fps, game_low: fps * 0.7, seconds: 6.0, ..Measured::default() }
        }

        /// What the encoder makes of it.
        fn truth(&self, s: &EncoderSettings, (w, h): (u32, u32), fps: u32) -> Look {
            let pixels = w as f64 * h as f64;
            if s.rate_control == RateControl::Lossless {
                return Look { kbps: 650_000.0 * pixels * fps as f64 / 124.4e6, db: 132.0, ms: (self.lossless)(s.encoder) * pixels / 2.0736e6, ssim: 1.0, worst: 1.0, capped: 0.0 };
            }
            let codec = match s.encoder.codec() { VideoCodec::H264 => 0.0, VideoCodec::Hevc => 15.0, VideoCodec::Av1 => 25.0 };
            let (gain, work) = (self.eyes)(s);
            let normal = self.mbps * 1000.0 * pixels * fps as f64 / 124.4e6;
            let asked = |q: u32| normal * ((20.0 - q as f64 * 51.0 / s.encoder.max_qp() as f64) / 6.0).exp2();
            let f = fields(s.encoder, s.rate_control);
            let wish = if f.bitrate { s.bitrate_kbps as f64 } else if f.cqp { asked(s.cqp) } else { asked(s.target_quality) };
            let kbps = if f.max_bitrate { wish.min(s.max_bitrate_kbps as f64) } else { wish };
            let db = 40.0 + (kbps / normal).log2() * 1.5 - (1.0 - (gain + codec) / 100.0).log2() * 1.5;
            let ssim = 1.0 - 10f64.powf(-(db - 28.5) / 10.0);
            let capped = if f.max_bitrate && !f.bitrate && wish > kbps { 0.8 } else { 0.0 };
            Look { kbps, db, ms: pixels / self.encoder / 1000.0 * work, ssim, worst: 1.0 - (1.0 - ssim) * 1.5, capped }
        }
    }

    impl Bench for Fake {
        fn look(&mut self, s: &EncoderSettings, size: (u32, u32), fps: u32) -> Option<Look> {
            self.looked.push(s.clone());
            (!self.blind).then(|| self.truth(s, size, fps))
        }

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
            let s = cfg.encoder_settings();
            let look = self.truth(&s, cfg.output_size(NATIVE.0, NATIVE.1), cfg.fps);
            let busy = look.ms * cfg.fps as f64 / 10.0;
            let mut m = self.game(self.capture + self.drag * busy.min(150.0) / 100.0 + self.bits_drag * look.kbps / 1e5);
            m.encoder = s.encoder.is_hardware().then_some(busy.min(100.0));
            m.cpu = Some(if s.encoder.is_hardware() { 1.0 } else { busy.min(100.0) });
            m.lost = (1.0 - 100.0 / busy.max(100.0)).max(0.0);
            let waits = s.adaptive_quantization && s.encoder == Enc::NvencHevc && self.slowed.is_some() && fields(s.encoder, s.rate_control).adaptive_quantization;
            m.encode_ms = Some(if waits { 1.0 + self.stall } else { 1.0 });
            m.mbps = look.kbps / 1000.0;
            m.capped = fields(s.encoder, s.rate_control).max_bitrate.then_some(look.capped);
            if s.lookahead {
                m.repeated = self.repeats;
                m.stutters = if self.ahead_stutters { 12 } else { 0 };
            }
            if self.hiccups > 0 && self.recorded.len() as u32 % self.hiccups == 0 {
                m.stutters = 9;
            }
            m.repeated += (1.0 - m.game_fps * self.delivers / cfg.fps as f64).max(0.0);
            if long && self.blips.get() > 0 {
                self.blips.set(self.blips.get() - 1);
                m.repeated = 0.3;
            }
            if long {
                let bytes = (look.kbps * self.overshoot * 1000.0 + cfg.audio_bps() as f64) * 10.0 / 8.0;
                m.clip = Some(Clip { seconds: 10.0, bytes: bytes as u64, ..Clip::default() });
            }
            Ok(m)
        }
    }

    fn pc(encoders: &[Enc]) -> Machine {
        Machine { native: NATIVE, refresh_hz: 144, gpu_vendor: 0x10DE, ram_mb: 32_768, encoders: encoders.iter().map(|&k| EncoderCaps::full(k)).collect() }
    }

    fn nvidia() -> Machine {
        pc(&[Enc::NvencH264, Enc::NvencHevc, Enc::X264])
    }

    fn sixty() -> Answers {
        Answers { max_fps: 60, ..Answers::default() }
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
        eprintln!("--\n{text}{:#?} {:?}\n{:#?}", o.reasons, o.caution, o.findings);
        assert!(fake.recorded.len() <= 32 && fake.looked.len() < 120, "that takes too long: {}", fake.recorded.len());
        assert!(fake.slowed.is_none(), "the game is as fast as before");
        let looks = o.findings.iter().map(|f| format!("{} {} {}", f.title, f.data, f.meaning)).collect::<String>();
        assert!(!looks.contains("NaN") && !looks.contains("inf"), "{looks}");
        o
    }

    fn titles(o: &Outcome) -> String {
        o.findings.iter().map(|f| format!("{} {} {}\n", f.title, f.data, f.meaning)).collect()
    }

    /// The recordings of something that could be recommended, without the bare recorder.
    fn real(fake: &Fake) -> Vec<&Config> {
        fake.recorded.iter().filter(|c| c.bitrate_kbps != SMALLEST).collect()
    }

    #[test]
    fn a_good_pc_is_done_after_a_few_recordings() {
        let mut fake = Fake::default();
        let o = run(&mut fake, &nvidia(), &sixty());
        assert!(fake.recorded.len() <= 9, "{}", fake.recorded.len());
        let begin = real(&fake)[0];
        assert_eq!((begin.rate_control, begin.cqp, begin.preset.as_str(), begin.multipass.as_str(), begin.lookahead), (RateControl::Cqp, 20, "p5", "qres", false), "the recommended settings come first");
        assert!(titles(&o).contains("Even the finest settings"), "{}", titles(&o));
        assert!(o.trials.iter().filter(|t| t.ok).all(|t| t.grades.is_some_and(|g| g.quality.is_some())), "{:?}", o.trials);
        let (g, before) = (o.grades.unwrap(), o.grades_before.unwrap());
        assert!(g.overall.unwrap() >= before.overall.unwrap() - 1.0 && o.bare > 0.5 && o.cost_before.is_some(), "{g:?} {before:?}");
    }

    /// What happened on a real PC: a scene so busy that a target quality ran into its ceiling all the time.
    #[test]
    fn a_target_quality_that_is_always_at_its_ceiling_is_no_improvement() {
        let mut fake = Fake { game_fps: 213.0, mbps: 55.0, delivers: 0.5, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &Answers::default());
        assert_eq!(o.config.fps, 60, "at 120 every other frame would be missing");
        let pinned = fake.truth(&o.config.encoder_settings(), NATIVE, 60).capped;
        assert!(pinned <= PINNED, "{:?}", o.config);
        assert!(!titles(&o).contains("OBS") && !o.reasons.concat().contains("OBS"), "LuxReplay speaks for itself");
        // The user's settings are the recommended ones at 60 fps, so once is enough.
        let same = fake.recorded.iter().filter(|c| c.encoder_settings() == Config::default().encoder_settings() && c.fps == 60).count();
        assert!(same <= 3, "once, in the demanding game and as the last check: {same}");
        assert!(o.cost_before.is_some());
    }

    #[test]
    fn only_quality_from_16_to_24_and_one_encoder_are_tested() {
        let machine = pc(&[Enc::NvencH264, Enc::NvencHevc, Enc::NvencAv1, Enc::X264]);
        // What the user has now is recorded as it is, even if it is extreme.
        let mut mine = Config { cqp: 5, video_encoder: Enc::X264, ..Config::default() };
        mine.sanitize();
        for (plays_everywhere, encoder) in [(true, Enc::NvencH264), (false, Enc::NvencAv1)] {
            for speed in [30.0, 200.0, 1500.0] {
                let mut fake = Fake { encoder: speed, ..Fake::default() };
                run_from(&mut fake, &machine, &Answers { plays_everywhere, ..Answers::default() }, &mine);
                let (fine, coarse) = quality_range(encoder);
                let others = fake.recorded.iter().map(|c| c.encoder_settings()).chain(fake.looked.iter().cloned()).filter(|s| *s != mine.encoder_settings());
                for s in others {
                    assert_eq!(s.encoder, encoder);
                    let f = fields(s.encoder, s.rate_control);
                    assert!((!f.cqp || (fine..=coarse).contains(&s.cqp)) && (!f.target_quality || (fine..=coarse).contains(&s.target_quality)), "{s:?}");
                }
            }
        }
    }

    #[test]
    fn newer_codecs_only_when_they_are_welcome_and_fit_the_format() {
        let modern = Answers { plays_everywhere: false, ..sixty() };
        let machine = pc(&[Enc::NvencH264, Enc::NvencHevc, Enc::NvencAv1, Enc::X264]);
        let go = |a: &Answers, format, broken| {
            let start = Config { record_format: format, ..Config::default() };
            run_from(&mut Fake { broken, ..Fake::default() }, &machine, a, &start).config.video_encoder
        };
        assert_eq!(go(&sixty(), RecordFormat::HybridMp4, None), Enc::NvencH264);
        assert_eq!(go(&modern, RecordFormat::HybridMp4, None), Enc::NvencAv1);
        assert_eq!(go(&modern, RecordFormat::HybridMov, None), Enc::NvencHevc);
        // Only one that doesn't work is replaced.
        assert_eq!(go(&modern, RecordFormat::HybridMp4, Some(Enc::NvencAv1)), Enc::NvencHevc);
        assert_eq!(go(&sixty(), RecordFormat::HybridMp4, Some(Enc::NvencH264)), Enc::X264);
    }

    #[test]
    fn stutter_is_traced_to_look_ahead() {
        // It improves the picture a lot, so the finest settings have it.
        fn good(s: &EncoderSettings) -> (f64, f64) {
            (plain(s).0 + if s.lookahead { 20.0 } else { 0.0 }, plain(s).1)
        }
        let mut fake = Fake { eyes: good, ahead_stutters: true, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &sixty());
        assert!(!o.config.lookahead && real(&fake).iter().any(|c| c.lookahead), "{:?}", o.config);
        let text = titles(&o);
        assert!(text.contains("Look-ahead was to blame. Without it, it runs well.") && text.contains("holds 8 frames back (133 ms at 60 fps)"), "{text}");
        assert!(!text.contains("not to blame"), "it is the first suspect: {text}");
        // The user's own settings get the same diagnosis.
        let mine = Config { lookahead: true, ..Config::default() };
        let o = run_from(&mut Fake { ahead_stutters: true, ..Fake::default() }, &nvidia(), &sixty(), &mine);
        assert!(titles(&o).contains("Most likely to blame: look-ahead"), "{}", titles(&o));
        assert!(o.reasons.iter().any(|r| r.starts_with("Look-ahead: off, unlike in your settings now")), "{:#?}", o.reasons);
    }

    #[test]
    fn what_is_not_to_blame_is_put_back() {
        // Large files are what hurts, which is the least likely reason.
        let mut fake = Fake { bits_drag: 11.0, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &sixty());
        let text = titles(&o);
        assert!(text.contains("LuxReplay's recommended default settings are too much") && text.contains("The second pass was not to blame") && text.contains("The quality level"), "{text}");
        assert!(o.config.cqp > 20 && o.config.multipass == "qres", "{:?}", o.config);
        assert!(o.caution.is_none() && letter_of(&o) != "F");
    }

    fn letter_of(o: &Outcome) -> &'static str {
        grade::letter(o.grades.unwrap().performance)
    }

    #[test]
    fn a_full_encoder_goes_straight_to_what_fits() {
        // The recommended settings take 110% of it.
        let mut fake = Fake { encoder: 200.0, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &sixty());
        assert!(o.after.encoder.unwrap() <= 76.0 && o.config.fps == 60, "{:?}", o.config);
        assert!(titles(&o).contains("The preset was to blame"), "{}", titles(&o));
        let presets: Vec<_> = real(&fake).iter().map(|c| c.preset.clone()).collect();
        assert!(presets.iter().filter(|p| *p != "p5").all(|p| *p == o.config.preset), "no steps in between: {presets:?}");
    }

    #[test]
    fn what_only_stalls_in_a_demanding_game_is_found_there() {
        fn adaptive(s: &EncoderSettings) -> (f64, f64) {
            (plain(s).0 + if s.adaptive_quantization { 30.0 } else { 0.0 }, 1.0)
        }
        let get = |stall| run(&mut Fake { eyes: adaptive, stall, ..Fake::default() }, &pc(&[Enc::NvencHevc]), &Answers { plays_everywhere: false, ..sixty() });
        assert!(get(0.0).config.adaptive_quantization);
        let o = get(12.0);
        assert!(!o.config.adaptive_quantization && o.caution.is_none(), "{:?}", o.config);
        assert!(titles(&o).contains("Adaptive quantization was to blame") && titles(&o).contains("in a demanding game"), "{}", titles(&o));
    }

    #[test]
    fn nothing_changes_for_a_difference_that_nobody_sees() {
        fn flat(s: &EncoderSettings) -> (f64, f64) {
            (0.0, plain(s).1)
        }
        let o = run(&mut Fake { eyes: flat, ..Fake::default() }, &nvidia(), &Answers { priority: Priority::Games, ..sixty() });
        assert_eq!((o.config.preset.as_str(), o.config.lookahead, o.config.multipass.as_str()), ("p5", false, "qres"));
    }

    #[test]
    fn a_sum_of_parts_is_checked_before_it_is_trusted() {
        // Look-ahead is good up to P6, but with P7 the picture gets worse.
        fn odd(s: &EncoderSettings) -> (f64, f64) {
            let (gain, work) = plain(s);
            (if s.lookahead && s.preset == "p7" { gain - 40.0 } else { gain }, work)
        }
        let mut fake = Fake { eyes: odd, ..Fake::default() };
        let o = run(&mut fake, &nvidia(), &Answers { priority: Priority::Clips, ..sixty() });
        assert!(!(o.config.lookahead && o.config.preset == "p7"), "{:?}", o.config);
        assert!(real(&fake).iter().all(|c| !(c.lookahead && c.preset == "p7")), "not worth a recording");
    }

    #[test]
    fn it_works_without_a_lab_and_on_every_kind_of_card() {
        for (vendor, encoders) in [(0x10DE, vec![Enc::NvencH264, Enc::NvencHevc]), (0x1002, vec![Enc::AmfH264, Enc::AmfHevc, Enc::AmfAv1]), (0x8086, vec![Enc::QsvH264, Enc::QsvHevc]), (0, vec![Enc::X264])] {
            for blind in [false, true] {
                for plays_everywhere in [false, true] {
                    // (Next to a game x264 only does so much.)
                    let speed = if vendor == 0 { 6000.0 } else { 1500.0 };
                    let o = run(&mut Fake { blind, encoder: speed, ..Fake::default() }, &Machine { gpu_vendor: vendor, ..pc(&encoders) }, &Answers { plays_everywhere, ..sixty() });
                    assert_eq!(o.config.video_encoder.codec() == VideoCodec::H264, plays_everywhere || vendor == 0);
                    assert!(o.caution.is_none(), "{:?}", o.caution);
                }
            }
        }
    }

    #[test]
    fn the_lab_only_uses_what_the_graphics_card_has() {
        for k in Enc::ALL {
            let full = EncoderCaps::full(k);
            let old = EncoderCaps { max_b_frames: 0, lookahead: false, ultra_high_quality: false, adaptive_quantization: false, ..full.clone() };
            for caps in [full, old] {
                let start = recommended(&caps, &EncoderSettings::defaults(k));
                for list in [efforts(&caps, &start), levels(&caps, &start, 100_000)] {
                    assert_eq!(list[0], start);
                    for (i, s) in list.iter().enumerate() {
                        let mut clean = s.clone();
                        clean.sanitize();
                        caps.fit(&mut clean);
                        assert_eq!(&clean, s);
                        assert!(!list[..i].contains(s));
                    }
                }
            }
        }
    }

    #[test]
    fn frames_that_windows_keeps_are_not_blamed_on_the_settings() {
        // It hands over 45 of the 60 frames per second there are in the demanding game.
        let o = run(&mut Fake { delivers: 0.46, game_fps: 230.0, ..Fake::default() }, &nvidia(), &sixty());
        assert!(o.trials.iter().filter(|t| t.demanding).all(|t| t.ok && t.repeated > 20.0), "{:#?}", o.trials);
        assert!(o.reasons.iter().any(|r| r.contains("it isn't these settings")), "{:#?}", o.reasons);
        // What a recording repeats on top of that still counts.
        let yard = Yardstick { repeats: 0.25, withheld: 0.22, ..Yardstick::new(Priority::Balanced, Measured { game_fps: 100.0, game_low: 80.0, ..Measured::default() }) };
        let strain = |repeated| yard.judge(&Measured { game_fps: 100.0, game_low: 80.0, repeated, ..Measured::default() }, &Config::default()).strain;
        assert!(strain(0.225) < 0.5 && strain(0.26) > 1.0);
    }

    #[test]
    fn a_stutter_counts_only_when_it_comes_back() {
        let calm = run(&mut Fake::default(), &nvidia(), &sixty());
        let other = run(&mut Fake { hiccups: 7, ..Fake::default() }, &nvidia(), &sixty());
        assert_eq!(calm.config, other.config);
        assert!(other.trials.iter().all(|t| t.why.as_ref().is_none_or(|w| !w.contains("stutters"))));
    }

    #[test]
    fn who_wants_the_best_clips_gets_more_bits() {
        fn clean(s: &EncoderSettings) -> (f64, f64) {
            (plain(s).0 + 40.0, plain(s).1)
        }
        let mbps = |priority| run(&mut Fake { eyes: clean, ..Fake::default() }, &nvidia(), &Answers { priority, ..sixty() }).after.mbps;
        assert!(mbps(Priority::Clips) > mbps(Priority::Games), "{} {}", mbps(Priority::Clips), mbps(Priority::Games));
    }

    #[test]
    fn a_pc_that_cannot_do_120_gets_fewer_frames_but_never_another_resolution() {
        for resolution in [Resolution::Native, Resolution::P1080, Resolution::P720] {
            let start = Config { resolution, ..Config::default() };
            let size = start.output_size(NATIVE.0, NATIVE.1);
            // Enough for 60 fps at that size, not for 120
            let mut fake = Fake { encoder: size.0 as f64 * size.1 as f64 * 60.0 / 1e6 * 0.9, ..Fake::default() };
            let o = run_from(&mut fake, &nvidia(), &Answers::default(), &start);
            assert_eq!((o.config.fps, o.config.resolution), (60, resolution), "{:?}", o.reasons);
            let bare = |c: &&Config| c.bitrate_kbps == SMALLEST;
            assert!(fake.recorded.iter().filter(|c| !bare(c)).chain(o.options.iter().map(|a| &a.config)).all(|c| c.resolution == resolution), "nothing else is ever tried");
            // The bare recorder does as little as possible, and is no recommendation.
            assert!(fake.recorded.iter().filter(bare).count() >= 2);
            assert!(fake.recorded.iter().filter(bare).all(|c| (c.resolution, c.rate_control, c.preset.as_str()) == (Resolution::P480, RateControl::Cbr, "p1") && !c.lookahead && !c.adaptive_quantization));
        }
    }

    #[test]
    fn the_encoder_keeps_the_headroom_that_was_asked_for() {
        for priority in [Priority::Games, Priority::Balanced, Priority::Clips] {
            let o = run(&mut Fake { encoder: 500.0, ..Fake::default() }, &nvidia(), &Answers { priority, ..sixty() });
            assert!(o.after.encoder.unwrap() <= priority.budget().encoder * 1.01, "{priority:?} {:?}", o.after);
        }
    }

    #[test]
    fn a_very_weak_pc_gets_the_lightest_and_an_honest_answer() {
        let o = run(&mut Fake { encoder: 12.0, drag: 40.0, ..Fake::default() }, &nvidia(), &Answers::default());
        assert_eq!((o.config.fps, o.config.resolution), (30, Resolution::Native));
        assert!(o.caution.unwrap().contains("lower resolution"));
    }

    #[test]
    fn the_price_of_capturing_does_not_ruin_the_quality() {
        // 9 % are gone whatever the settings: more than the budget, but nothing can be done about it
        let o = run(&mut Fake { capture: 9.0, encoder: 3000.0, drag: 2.0, ..Fake::default() }, &nvidia(), &Answers::default());
        assert_eq!((o.config.fps, o.config.resolution), (120, Resolution::Native));
        assert!(o.caution.is_none() && o.cost_after > 8.0);
    }

    #[test]
    fn varying_figures_and_a_warm_pc_do_not_lead_astray() {
        let config = |jitter, drift| run(&mut Fake { jitter, drift, encoder: 3000.0, ..Fake::default() }, &nvidia(), &sixty()).config;
        let calm = config(0.0, 0.0);
        assert_eq!(config(3.0, 0.0).resolution, calm.resolution);
        assert_eq!(config(0.0, 0.05), calm);
    }

    #[test]
    fn a_size_limit_is_kept() {
        for (mb, seconds) in [(10, 60), (50, 60), (100, 30), (500, 60)] {
            for encoders in [vec![Enc::NvencH264], vec![Enc::AmfH264], vec![Enc::QsvH264], vec![Enc::X264]] {
                let answers = Answers { size_limit: Some(SizeLimit { mb, seconds }), ..Answers::default() };
                let o = run(&mut Fake::default(), &pc(&encoders), &answers);
                for c in std::iter::once(&o.config).chain(o.options.iter().map(|a| &a.config)) {
                    let s = c.encoder_settings();
                    let f = fields(s.encoder, s.rate_control);
                    let kbps = if f.max_bitrate { s.max_bitrate_kbps } else { s.bitrate_kbps } as u64;
                    assert!(f.max_bitrate || f.bitrate, "{encoders:?}: {:?} has no limit", s.rate_control);
                    let size = (kbps * 1000 + c.audio_bps()) * seconds as u64 / 8_000_000;
                    assert!(size <= mb as u64, "{encoders:?}: {size} MB instead of {mb}");
                }
                assert!(o.clip_mb.unwrap() <= mb);
            }
        }
    }

    #[test]
    fn a_small_size_limit_costs_neither_resolution_nor_60_fps() {
        let answers = Answers { size_limit: Some(SizeLimit { mb: 30, seconds: 60 }), ..Answers::default() };
        let o = run(&mut Fake::default(), &nvidia(), &answers);
        assert_eq!((o.config.fps, o.config.resolution), (60, Resolution::Native));
        assert!(o.reasons.iter().any(|r| r.contains("may look blocky")), "{:?}", o.reasons);
    }

    #[test]
    fn a_saved_clip_that_is_too_large_lowers_the_bitrate() {
        let answers = Answers { size_limit: Some(SizeLimit { mb: 100, seconds: 60 }), ..Answers::default() };
        let o = run(&mut Fake { overshoot: 1.3, mbps: 200.0, ..Fake::default() }, &nvidia(), &answers);
        assert!(o.busy_clip_mb.unwrap() <= 100, "{:?}", o.busy_clip_mb);
    }

    #[test]
    fn one_disturbance_in_the_last_check_changes_nothing() {
        let last = |blips| run(&mut Fake { blips: Cell::new(blips), ..Fake::default() }, &nvidia(), &sixty());
        assert_eq!(last(0).config, last(1).config);
    }

    #[test]
    fn a_smooth_clip_matters_more_than_effort() {
        fn good(s: &EncoderSettings) -> (f64, f64) {
            (plain(s).0 + if s.lookahead { 20.0 } else { 0.0 }, 1.0)
        }
        let look_ahead = |repeats| run(&mut Fake { eyes: good, repeats, ..Fake::default() }, &nvidia(), &sixty()).config.lookahead;
        assert!(look_ahead(0.0));
        assert!(!look_ahead(0.08));
    }

    #[test]
    fn more_than_60_fps_have_to_bring_new_frames() {
        let go = |delivers, priority| run(&mut Fake { encoder: 1e5, game_fps: 230.0, delivers, ..Fake::default() }, &nvidia(), &Answers { priority, ..Answers::default() });
        for priority in [Priority::Games, Priority::Balanced] {
            assert_eq!(go(1.0, priority).config.fps, 120);
            let o = go(0.5, priority);
            assert_eq!((o.config.fps, o.config.resolution), (60, Resolution::Native));
        }
        assert_eq!(go(0.5, Priority::Clips).config.fps, 120);
        assert_eq!(go(0.4, Priority::Clips).config.fps, 60);
    }

    #[test]
    fn the_replay_fits_into_memory() {
        for (auto_memory, max_memory_mb, ram_mb, replay_seconds) in [(true, 2048, 8192, 300), (false, 512, 32_768, 60), (true, 2048, 32_768, 60)] {
            let start = Config { auto_memory, max_memory_mb, replay_seconds, ..Config::default() };
            let o = run_from(&mut Fake::default(), &Machine { ram_mb, ..nvidia() }, &sixty(), &start);
            let holds = ((if auto_memory { ram_mb / 4 } else { max_memory_mb }) as f64 * 8389.0) / (o.after.mbps * 1000.0);
            assert!(holds >= replay_seconds as f64, "{holds} s of {replay_seconds}, {:?}", o.config);
        }
    }

    #[test]
    fn slow_monitors_games_and_wishes_limit_the_frame_rate() {
        let fps = |fake: &mut Fake, hz, max_fps| run(fake, &Machine { refresh_hz: hz, ..nvidia() }, &Answers { max_fps, ..Answers::default() }).config.fps;
        assert_eq!(fps(&mut Fake::default(), 60, 120), 60);
        assert_eq!(fps(&mut Fake::default(), 144, 60), 60);
        assert_eq!(fps(&mut Fake { game_fps: 70.0, ..Fake::default() }, 144, 120), 60);
        assert_eq!(fps(&mut Fake { game_fps: 24.0, ..Fake::default() }, 144, 120), 30);
    }

    #[test]
    fn very_wide_monitors() {
        let go = |encoders: &[Enc], resolution| {
            let start = Config { resolution, ..Config::default() };
            run_from(&mut Fake { encoder: 9000.0, ..Fake::default() }, &Machine { native: (5120, 1440), ..pc(encoders) }, &Answers { ..Answers::default() }, &start)
        };
        let both = [Enc::NvencH264, Enc::NvencHevc, Enc::X264];
        let o = go(&both, Resolution::Native);
        assert_eq!((o.config.video_encoder, o.config.resolution), (Enc::NvencHevc, Resolution::Native), "H.264 can't be wider than 4096");
        assert!(o.reasons.iter().any(|r| r.contains("5120x1440")), "{:?}", o.reasons);
        assert_eq!(go(&both, Resolution::P1080).config.video_encoder, Enc::NvencH264);
        assert_eq!(go(&[Enc::NvencH264, Enc::X264], Resolution::Native).config.video_encoder, Enc::X264);
    }

    #[test]
    fn nothing_personal_is_ever_changed() {
        let mine = Config {
            hotkey: "Alt+F9".into(),
            save_dir: "X:\\clips".into(),
            file_prefix: "mine".into(),
            replay_seconds: 95,
            capture_mic: true,
            audio_bitrate_kbps: 320,
            auto_memory: false,
            max_memory_mb: 3000,
            keyint_sec: 3,
            b_frames: 1,
            custom_encoder_options: "aq-strength=12".into(),
            monitor: 1,
            notify_sound: false,
            ..Config::default()
        };
        let o = run_from(&mut Fake::default(), &nvidia(), &Answers::default(), &mine);
        let allowed = ["fps", "video_encoder", "rate_control", "bitrate_kbps", "max_bitrate_kbps", "cqp", "target_quality", "preset", "tuning", "multipass", "profile", "lookahead", "adaptive_quantization", "b_frames"];
        for config in std::iter::once(&o.config).chain(o.options.iter().map(|a| &a.config)) {
            let mut merged = mine.clone();
            merge(&mut merged, config);
            assert_eq!(merged, *config, "the search itself changed something else too");
            for key in crate::debug::checks::changed_keys(&mine, &merged) {
                // (Options for one encoder mean nothing to another.)
                let other = key == "custom_encoder_options" && config.video_encoder != mine.video_encoder;
                assert!(other || allowed.contains(&key.as_str()), "{key} was changed");
            }
        }
        assert_eq!(o.config.b_frames, 1, "not tested, so not changed");
    }

    #[test]
    fn a_result_that_does_not_hold_for_long_is_corrected() {
        /// Slower once it has run for a while.
        struct Tiring(Fake);
        impl Bench for Tiring {
            fn look(&mut self, s: &EncoderSettings, size: (u32, u32), fps: u32) -> Option<Look> {
                self.0.look(s, size, fps)
            }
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
                if long && self.0.encoder > 300.0 {
                    self.0.encoder /= 3.0;
                }
                self.0.record(cfg, what, long, unclear)
            }
        }
        // Little space, so that more effort is worth it.
        let answers = Answers { priority: Priority::Clips, size_limit: Some(SizeLimit { mb: 60, seconds: 30 }), ..sixty() };
        let Ok(o) = search(&mut Tiring(Fake { encoder: 620.0, ..Fake::default() }), &nvidia(), &Config::default(), &answers) else { panic!() };
        assert!(o.after.encoder.unwrap() <= 85.0 * 1.15, "{:?}", o.after);
        assert!(o.steps.iter().filter(|s| s.what.starts_with("Check")).count() > 1, "{:#?} {:?}", o.steps, o.after);
    }

    #[test]
    fn cancelling_ends_the_search() {
        for cancel_after in [5, 15] {
            let mut fake = Fake { cancel_after, ..Fake::default() };
            assert!(matches!(search(&mut fake, &nvidia(), &Config::default(), &Answers::default()), Err(Stop::Cancelled)));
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
