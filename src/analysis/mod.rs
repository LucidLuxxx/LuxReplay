//! Explains a report: how did it go, what do the figures mean, why, and what could be better?
//!
//! Reads the reports of all three tests (Optimize, Test My Game, debug terminal), also those of older versions,
//! and nothing else: whatever it says can be checked in the file. Every statement comes with its figures, and
//! when they don't allow one, it says that instead. The rules rest on what was measured while LuxReplay was
//! developed; the comments say what.

pub mod page;

use crate::config::Config;
use crate::encopts::{Family, RateControl, VideoEncoderKind};
use crate::grade::{self, Grades};
use crate::optimize::plan;
use crate::optimize::study::{effort_name, rate_name};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Optimize,
    Game,
    Debug,
}

/// Best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Good,
    Info,
    Warn,
    Bad,
}

pub struct Finding {
    pub level: Level,
    pub title: String,
    /// The figures it rests on.
    pub data: String,
    pub reason: String,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Confidence {
    High,
    Medium,
    Try,
}

pub type Change = Rc<dyn Fn(&mut Config)>;

pub struct Suggestion {
    pub title: String,
    pub why: String,
    pub confidence: Confidence,
    /// What it means for the settings. None = something to do in the game or in Windows.
    pub change: Option<Change>,
}

/// One of the grades, 0 to 100.
#[derive(Clone, Debug, PartialEq)]
pub struct Grade {
    pub name: &'static str,
    /// None = it can't be given, for the reason in `words`.
    pub score: Option<f64>,
    pub words: String,
    /// The same with other settings, to compare with; see `Analysis::compared`.
    pub before: Option<f64>,
}

const QUALITY: &str = "Quality";
const PERFORMANCE: &str = "Performance";
const OVERALL: &str = "Overall";

#[derive(Default)]
pub struct Table {

    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

pub struct Analysis {
    pub kind: Kind,
    pub level: Level,
    /// The answer in one sentence, and what it rests on.
    pub verdict: String,
    pub summary: String,
    pub grades: Vec<Grade>,
    /// What `Grade::before` belongs to, and what has been changed since.
    pub compared: String,
    /// The game that was tested, and the settings it was tested with.
    pub game: Option<(String, Config)>,
    pub table: Table,
    /// The game's fps second by second.
    pub chart: Vec<(String, Vec<f64>)>,
    pub findings: Vec<Finding>,
    pub suggestions: Vec<Suggestion>,
}

impl Analysis {
    fn new(kind: Kind) -> Analysis {
        Analysis { kind, level: Level::Good, verdict: String::new(), summary: String::new(), grades: Vec::new(), compared: String::new(), game: None, table: Table::default(), chart: Vec::new(), findings: Vec::new(), suggestions: Vec::new() }
    }

    fn find(&mut self, level: Level, title: impl Into<String>, data: impl Into<String>, reason: impl Into<String>) {
        self.findings.push(Finding { level, title: title.into(), data: data.into(), reason: reason.into() });
    }

    /// The same advice can follow from several findings; the first one counts.
    fn suggest(&mut self, confidence: Confidence, title: impl Into<String>, why: impl Into<String>, change: Option<Change>) {
        let title = title.into();
        if !self.suggestions.iter().any(|s| s.title == title) {
            self.suggestions.push(Suggestion { title, why: why.into(), confidence, change });
        }
    }

    fn worst(&self) -> Level {
        self.findings.iter().map(|f| f.level).max().unwrap_or(Level::Good)
    }

    fn done(mut self) -> Analysis {
        self.findings.sort_by_key(|f| std::cmp::Reverse(f.level));
        self.suggestions.sort_by_key(|s| s.confidence);
        self
    }
}

impl Analysis {
    /// Next to the grades, those of an earlier test of the same game. False if it was of something else.
    pub fn compare(&mut self, earlier: &Analysis, when: &str) -> bool {
        let (Some((name, now)), Some((old_name, old))) = (&self.game, &earlier.game) else { return false };
        if name != old_name || earlier.grades.iter().all(|g| g.score.is_none()) {
            return false;
        }
        for g in &mut self.grades {
            g.before = earlier.grades.iter().find(|e| e.name == g.name).and_then(|e| e.score);
        }
        let keys = crate::debug::checks::changed_keys(old, now);
        let changes: Vec<String> = crate::debug::checks::describe(&keys, old, now).iter().map(|c| format!("{}: {} › {}", c.setting, c.from, c.to)).collect();
        let changes = if changes.is_empty() { "The settings are the same, so a difference shows how much the game itself varies.".into() } else { format!("Changed since then: {}.", changes.join(", ")) };
        self.compared = format!("Before: your last test of {name} ({when}). {changes}");
        true
    }
}

/// The grades as lines of text, for whoever reads the report itself.
pub fn grade_lines(a: &Analysis) -> String {
    a.grades.iter().map(|g| format!("{}: {}\n", g.name, g.score.map_or_else(|| format!("not graded, {}", g.words), |s| format!("{} of 100, {}", grade::text(s), g.words)))).collect()
}

fn change(f: impl Fn(&mut Config) + 'static) -> Option<Change> {
    Some(Rc::new(f))
}

// ---- reading a report -----------------------------------------------------------------------------

struct Report {
    sections: Vec<(String, String)>,
}

/// One stretch of measurements.
#[derive(Default, Clone, Debug)]
struct Block {
    title: String,
    seconds: u32,
    game: Option<Game>,
    /// The game's fps, second by second.
    each: Vec<f64>,
    /// Average, lowest, highest.
    values: HashMap<String, [f64; 3]>,
}

#[derive(Default, Clone, Copy, Debug)]
struct Game {
    fps: f64,
    low: f64,
    stutters: f64,
}

/// All numbers in a text, wherever they are.
fn numbers(text: &str) -> Vec<f64> {
    text.split(|c: char| !c.is_ascii_digit() && c != '.').filter_map(|t| t.trim_matches('.').parse().ok()).collect()
}

impl Block {
    fn parse(title: &str, body: &str) -> Option<Block> {
        let title = title.strip_prefix("Measurements ")?.split_once(": ")?.1;
        let (name, seconds) = title.rsplit_once(", ")?;
        let mut b = Block { title: name.into(), seconds: *numbers(seconds).first()? as u32, ..Block::default() };
        for line in body.lines() {
            if let Some(game) = line.strip_prefix("Game: ") {
                let part = |marker: &str| game.split(", ").find(|p| p.contains(marker)).map(numbers).unwrap_or_default();
                let fps = numbers(game).first().copied()?;
                b.game = Some(Game { fps, low: part("slowest").get(1).copied().unwrap_or(0.0), stutters: part("stutters").first().copied().unwrap_or(0.0) });
            } else if let Some(each) = line.strip_prefix("Each second: ") {
                b.each = numbers(each);
            } else if let Some((name, rest)) = line.split_at_checked(32) {
                if let [average, lowest, highest] = numbers(rest)[..] {
                    b.values.insert(name.trim().into(), [average, lowest, highest]);
                }
            }
        }
        Some(b)
    }

    fn get(&self, name: &str) -> Option<f64> {
        self.values.get(name).map(|v| v[0])
    }

    fn records(&self) -> bool {
        self.values.contains_key("Frames encoded")
    }

    /// Percent of the clip's frames that were lost, and repeated.
    fn bad_frames(&self, fps: u32) -> (f64, f64) {
        let share = |name| (self.get(name).unwrap_or(0.0) / fps.max(1) as f64 * 100.0).min(100.0);
        (share("Frames lost"), share("Frames repeated"))
    }
}

impl Report {
    fn parse(text: &str) -> Report {
        let mut sections: Vec<(String, String)> = Vec::new();
        for line in text.trim_start_matches('\u{feff}').lines() {
            if let Some(title) = line.strip_prefix("== ").and_then(|l| l.trim_end().strip_suffix(" ==")) {
                sections.push((title.into(), String::new()));
            } else if let Some((_, body)) = sections.last_mut() {
                body.push_str(line);
                body.push('\n');
            }
        }
        Report { sections }
    }

    fn get(&self, title: &str) -> Option<&str> {
        self.sections.iter().find(|s| s.0 == title).map(|s| s.1.trim())
    }

    fn blocks(&self) -> Vec<Block> {
        self.sections.iter().filter_map(|(t, b)| Block::parse(t, b)).filter(|b| b.seconds > 0).collect()
    }

    fn config(&self, title: &str) -> Option<Config> {
        self.get(title).filter(|t| t.contains('=')).map(|t| Config::parse_lenient(t).0)
    }

    /// A "Name: value" line of a section.
    fn fact(&self, section: &str, name: &str) -> Option<&str> {
        self.get(section)?.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
    }

    /// Megabytes of the biggest graphics card.
    fn vram_mb(&self) -> Option<f64> {
        let cards = self.get("PC")?.lines().filter(|l| l.starts_with("Graphics card: "));
        cards.filter_map(|l| numbers(l.split(" MB").next()?.rsplit(' ').next()?).first().copied()).reduce(f64::max)
    }
}

// ---- sections written by the optimizer ------------------------------------------------------------

// What the optimizer writes into its report and what is read here belong together, so both are here. Each
// `read_` skips what it doesn't understand: a newer version may write more than this one knows.

pub const FINDINGS: &str = "Findings";
pub const GRADES: &str = "Grades";
pub const CHOICES: &str = "Other good choices";
pub const RECORDINGS: &str = "Every recording";

/// What `optimize::plan::merge` copies. The rest of the settings is personal and has no place in these lists.
const DECIDED: [&str; 17] = [
    "resolution", "fps", "video_encoder", "rate_control", "bitrate_kbps", "max_bitrate_kbps", "cqp", "target_quality", "keyint_sec", "preset", "tuning", "multipass", "profile", "lookahead",
    "adaptive_quantization", "b_frames", "custom_encoder_options",
];

/// Line breaks would end an entry early.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The entries of a list: what follows "- ", and the indented lines below it.
fn entries(body: &str) -> Vec<(&str, Vec<&str>)> {
    let mut all: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in body.lines() {
        if let Some(title) = line.strip_prefix("- ") {
            all.push((title.trim(), Vec::new()));
        } else if let Some((_, lines)) = all.last_mut() {
            lines.push(line);
        }
    }
    all
}

/// "  Name: value" below an entry.
fn detail(lines: &[&str], name: &str) -> Option<String> {
    lines.iter().find_map(|l| l.strip_prefix("  ")?.strip_prefix(name)?.strip_prefix(": ")).map(|v| v.trim().to_string())
}

/// The body of "== Findings ==".
///
/// ```text
/// - One plain sentence.
///   Measured: the figures
///   Meaning: what follows from them
/// ```
pub fn write_findings(findings: &[plan::Finding]) -> String {
    findings.iter().map(|f| format!("- {}\n  Measured: {}\n  Meaning: {}\n", one_line(&f.title), one_line(&f.data), one_line(&f.meaning))).collect()
}

pub fn read_findings(body: &str) -> Vec<plan::Finding> {
    let read = |(title, lines): (&str, Vec<&str>)| plan::Finding { title: title.into(), data: detail(&lines, "Measured").unwrap_or_default(), meaning: detail(&lines, "Meaning").unwrap_or_default() };
    entries(body).into_iter().map(read).collect()
}

fn grade_figures(g: &Grades) -> String {
    let part = |name: &str, v: Option<f64>| v.map_or(String::new(), |v| format!("; {name} {v:.1}"));
    format!("performance {:.1}{}{}", g.performance, part("quality", g.quality), part("overall", g.overall))
}

fn read_grade_figures(text: &str) -> Option<Grades> {
    let figure = |name: &str| text.split("; ").find_map(|f| f.strip_prefix(name)?.split_whitespace().next()?.parse::<f64>().ok());
    Some(Grades { performance: figure("performance ")?, quality: figure("quality "), overall: figure("overall ") })
}

/// The body of "== Grades ==".
pub fn write_grades(o: &plan::Outcome) -> String {
    let line = |name: &str, g: &Option<Grades>| g.as_ref().map_or(String::new(), |g| format!("{name}: {}\n", grade_figures(g)));
    format!(
        "0 to 100, more is better. Performance is graded by what the settings cost beyond the bare recorder, quality by how close the clip is to the original. Overall weighs both by what the user finds most important, less something for large files.\n{}{}Bare recorder: {:.1} % of the game's fps\n",
        line("Recommended", &o.grades),
        line("Settings before", &o.grades_before),
        o.bare
    )
}

/// The body of "== Other good choices ==". `clip_seconds` is `Outcome::clip_seconds`.
///
/// ```text
/// - Perfect picture
///   Why: the reason
///   But: what speaks against it (only if something does)
///   Figures: game cost 9.9 %; encoder 28.0 %; bitrate 650.0 Mbps; clip 4875 MB for 60 s; picture 1.00000; worst moments 0.99900
///   Settings:
///     fps = 60
/// ```
pub fn write_choices(choices: &[plan::Alternative], clip_seconds: u32) -> String {
    let mut text = String::new();
    for c in choices {
        text += &format!("- {}\n  Why: {}\n", one_line(&c.title), one_line(&c.why));
        text += &c.but.as_ref().map_or(String::new(), |b| format!("  But: {}\n", one_line(b)));
        text += &format!("  Figures: game cost {:.1} %; ", c.cost);
        text += &c.encoder.map_or(String::new(), |e| format!("encoder {e:.1} %; "));
        text += &format!("bitrate {:.1} Mbps; clip {} MB for {clip_seconds} s", c.mbps, c.clip_mb);
        text += &c.picture.as_ref().map_or(String::new(), |p| format!("; picture {:.5}; worst moments {:.5}", p.ssim, p.worst));
        text += &c.grades.as_ref().map_or(String::new(), |g| format!("; {}", grade_figures(g)));
        text += "\n  Settings:\n";
        let all = toml::Table::try_from(&c.config).unwrap_or_default();
        let decided: toml::Table = all.into_iter().filter(|(k, _)| DECIDED.contains(&k.as_str())).collect();
        text += &toml::to_string(&decided).unwrap_or_default().lines().map(|l| format!("    {l}\n")).collect::<String>();
    }
    text
}

/// `config` has defaults for everything the optimizer doesn't decide, so it is only good for `merge`. A choice without
/// settings is left out: it could not be used.
pub fn read_choices(body: &str) -> Vec<plan::Alternative> {
    let read = |(title, lines): (&str, Vec<&str>)| {
        let settings: String = lines.iter().filter_map(|l| l.strip_prefix("    ")).map(|l| format!("{l}\n")).collect();
        let figures = detail(&lines, "Figures").unwrap_or_default();
        let figure = |name: &str| figures.split("; ").find_map(|f| f.strip_prefix(name)?.split_whitespace().next()?.parse::<f64>().ok());
        settings.contains("video_encoder").then(|| plan::Alternative {
            title: title.into(),
            why: detail(&lines, "Why").unwrap_or_default(),
            but: detail(&lines, "But"),
            cost: figure("game cost ").unwrap_or(0.0),
            encoder: figure("encoder "),
            mbps: figure("bitrate ").unwrap_or(0.0),
            clip_mb: figure("clip ").unwrap_or(0.0) as u32,
            picture: figure("picture ").zip(figure("worst moments ")).map(|(ssim, worst)| plan::PictureScore { ssim, worst }),
            grades: read_grade_figures(&figures),
            config: Config::parse_lenient(&settings).0,
        })
    };
    entries(body).into_iter().filter_map(read).collect()
}

const RECORDING_HEAD: &str = "Result | Game | Encoder | Picture | Rate control | Effort | Game cost % | give or take % | Slowest moments cost % | Stutters | Encoder busy % | Mbps | Frames lost % | Frames repeated % | Why not | Quality | Performance | Overall";

/// The body of "== Every recording ==": a line with the names of the columns, then one per recording. "-" = not known.
///
/// ```text
/// ok | normal | NVIDIA NVENC HEVC | 1920x1080 at 60 fps | Constant QP | P5, two passes | 9.9 | 0.6 | 12.0 | 0 | 28.0 | 45.0 | 0.00 | 0.40 | - | 91.0 | 98.0 | 87.5
/// ```
pub fn write_recordings(trials: &[plan::Trial]) -> String {
    let word = |t: &str| one_line(&t.replace('|', "/"));
    let score = |v: Option<f64>| v.map_or("-".into(), |v| format!("{v:.1}"));
    let line = |t: &plan::Trial| {
        let cells = [
            if t.ok { "ok" } else { "NO" }.to_string(),
            if t.demanding { "demanding" } else { "normal" }.to_string(),
            word(&t.encoder),
            word(&t.picture),
            word(&t.rate_control),
            word(&t.effort),
            format!("{:.1}", t.cost),
            format!("{:.1}", t.error),
            format!("{:.1}", t.cost_low),
            t.stutters.to_string(),
            t.encoder_busy.map_or("-".into(), |e| format!("{e:.1}")),
            format!("{:.1}", t.mbps),
            format!("{:.2}", t.lost),
            format!("{:.2}", t.repeated),
            t.why.as_deref().map_or("-".into(), word),
            score(t.grades.and_then(|g| g.quality)),
            score(t.grades.map(|g| g.performance)),
            score(t.grades.and_then(|g| g.overall)),
        ];
        cells.join(" | ") + "\n"
    };
    if trials.is_empty() {
        return String::new();
    }
    format!("{RECORDING_HEAD}\n{}", trials.iter().map(line).collect::<String>())
}

pub fn read_recordings(body: &str) -> Vec<plan::Trial> {
    let read = |line: &str| {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let [result @ ("ok" | "NO"), game, encoder, picture, rate_control, effort, cost, error, cost_low, stutters, busy, mbps, lost, repeated, why, ref grades @ ..] = cells[..] else { return None };
        let number = |t: &str| t.parse::<f64>().ok();
        Some(plan::Trial {
            encoder: encoder.into(),
            picture: picture.into(),
            rate_control: rate_control.into(),
            effort: effort.into(),
            demanding: game == "demanding",
            cost: number(cost)?,
            cost_low: number(cost_low)?,
            error: number(error)?,
            stutters: stutters.parse().ok()?,
            encoder_busy: number(busy),
            mbps: number(mbps)?,
            lost: number(lost)?,
            repeated: number(repeated)?,
            ok: result == "ok",
            // (Reports of older versions have none.)
            grades: grades.get(1).and_then(|p| number(p)).map(|performance| Grades { quality: number(grades[0]), performance, overall: grades.get(2).and_then(|o| number(o)) }),
            why: Some(why).filter(|w| !matches!(*w, "" | "-")).map(String::from),
        })
    };
    body.lines().filter_map(read).collect()
}

/// How close to the original a picture is, in words. Where the lines are drawn is a rule of thumb: SSIM says how
/// alike two pictures are, not what somebody sees while things move.
pub fn picture_words(p: &plan::PictureScore) -> &'static str {
    match p.ssim {
        s if s >= 0.99999 && p.worst >= 0.99999 => "identical to the original",
        // (By eye, with stills of the test scene; see `Priority::invisible`.)
        s if s >= 0.965 => "hard to tell from the original even in still pictures",
        s if s >= 0.94 => "close to the original; a little of the finest grain is missing",
        s if s >= 0.92 => "good; some fine texture is lost while a lot moves",
        s if s >= 0.90 => "softer than the original: fine texture is mostly gone while a lot moves",
        _ => "clearly worse than the original",
    }
}

/// Rounded down, so that only the original itself is a 1.
pub fn ssim_text(v: f64) -> String {
    if v >= 0.99999 { "1".into() } else { format!("{:.3}", (v * 1000.0 + 1e-6).floor() / 1000.0) }
}

/// "the picture scores 0.985 of 1 (0.961 in the worst moments): hard to tell from the original even in still pictures"
pub fn picture_line(p: &plan::PictureScore) -> String {
    format!("the picture scores {} of 1 ({} in the worst moments): {}", ssim_text(p.ssim), ssim_text(p.worst), picture_words(p))
}

/// The analysis of a report, or why there is none.
pub fn analyze(text: &str) -> Result<Analysis, String> {
    let r = Report::parse(text);
    if r.get("Settings recommended").is_some() || r.get("What the user wants").is_some() {
        Ok(optimize(&r).done())
    } else if r.get("Game").is_some() {
        game(&r).map(Analysis::done)
    } else if r.get("Settings at the start").is_some() {
        debug(&r).map(Analysis::done)
    } else if r.get("Log").is_some() {
        Err("This test broke off before it had any results, so there is only its log.".into())
    } else {
        Err("This file is not a report from LuxReplay. Its reports are in Documents\\LuxReplay-Reports, and their names begin with \"LuxReplay optimize report\", \"LuxReplay game test\" or \"LuxReplay debug report\".".into())
    }
}

// ---- the recording itself -------------------------------------------------------------------------

/// Same picture, less work for the encoder: the next thing to give up, least visible first.
fn lighter(c: &Config) -> Option<(&'static str, Change)> {
    let s = c.encoder_settings();
    if s.encoder.family() != Family::Nvenc {
        // The presets are sorted from fast to slow.
        let i = s.encoder.presets().iter().position(|p| p.0 == s.preset).filter(|&i| i > 0)?;
        let faster = s.encoder.presets()[i - 1].0;
        return Some(("Use the next faster encoder preset", Rc::new(move |c| c.preset = faster.into())));
    }
    Some(if s.tuning == "uhq" {
        ("Use the High Quality tuning instead of Ultra High Quality", Rc::new(|c| c.tuning = "hq".into()))
    } else if s.multipass == "fullres" {
        ("Use two passes at quarter resolution instead of two full ones", Rc::new(|c| c.multipass = "qres".into()))
    } else if matches!(s.preset.as_str(), "p6" | "p7") {
        ("Use preset P5", Rc::new(|c| c.preset = "p5".into()))
    } else if s.lookahead {
        ("Switch look-ahead off", Rc::new(|c| c.lookahead = false))
    } else if s.preset == "p5" {
        ("Use preset P4", Rc::new(|c| c.preset = "p4".into()))
    } else if s.multipass != "disabled" {
        ("Encode in a single pass", Rc::new(|c| c.multipass = "disabled".into()))
    } else {
        return None;
    })
}

const NO_AQ: &str = "Switch adaptive quantization off";

/// Milliseconds a frame may spend in NVIDIA's encoder; normally it is a fraction of one.
const STALL: f64 = 2.0;

/// What a stretch of recording says about the clip and the PC.
fn recording(a: &mut Analysis, b: &Block, c: &Config, r: &Report) {
    let fps = c.fps;
    let frame_ms = 1000.0 / fps.max(1) as f64;
    let (lost, repeated) = b.bad_frames(fps);
    let ms = b.get("Time per frame").unwrap_or(0.0);
    let encoder = b.get("LuxReplay GPU encoder").filter(|_| c.video_encoder.is_hardware());
    let gpu = b.get("PC GPU 3D").unwrap_or(0.0);
    let game_fps = b.game.map(|g| g.fps).filter(|&f| f > 0.0);
    let nvidia = c.video_encoder.family() == Family::Nvenc;
    let stalls = nvidia && ms > STALL;
    let full = encoder.is_some_and(|e| e >= 90.0) || (!stalls && ms > frame_ms * 0.6);
    let gpu_full = gpu >= 95.0;

    if lost >= 1.0 {
        let data = format!("{lost:.1}% of the clip's {fps} frames per second were lost; each frame took {ms:.1} of the {frame_ms:.1} ms there are; graphics card {gpu:.0}% busy");
        let reason = if stalls && c.adaptive_quantization {
            "The driver calculates adaptive quantization on the part of the graphics card that also draws the game. When the game needs all of it, every frame of the clip waits for its turn, and most come too late."
        } else if full {
            "The video encoder can't finish the frames as fast as they come."
        } else if stalls {
            "Frames wait a long time for the graphics card, which the game keeps busy."
        } else {
            "The encoder itself had room, so it was the PC that was too busy at times to hand over the frames."
        };
        a.find(if lost >= 5.0 { Level::Bad } else { Level::Warn }, "The clip loses frames", data, reason);
    } else if b.records() {
        a.find(Level::Good, "No frames are lost", format!("{:.1} of {fps} frames per second reached the clip, {ms:.2} ms each", b.get("Frames encoded").unwrap_or(0.0)), "Clips come out complete.");
    }
    if stalls && c.adaptive_quantization {
        if lost < 1.0 {
            a.find(Level::Warn, "Each frame waits for the graphics card", format!("{ms:.1} ms per frame, normally it is less than 0.5"), "No frame is lost yet, but in a more demanding game the wait gets many times longer.");
        }
        a.suggest(Confidence::High, NO_AQ, "It is what the frames are waiting for. The picture hardly changes: measured on fast action it made no visible difference.", change(|c| c.adaptive_quantization = false));
    } else if c.video_encoder == VideoEncoderKind::NvencHevc && c.adaptive_quantization {
        a.find(
            Level::Warn,
            "HEVC with adaptive quantization is a risk",
            format!("{ms:.2} ms per frame here, which is fine"),
            "It is fine as long as the game leaves the graphics card some room. When LuxReplay was developed, the same settings next to a game that used all of it took 46 ms per frame, and only 18 of 60 frames per second reached the clip.",
        );
        a.suggest(Confidence::High, NO_AQ, "Then HEVC works next to demanding games too, and the difference in the picture can't be seen.", change(|c| c.adaptive_quantization = false));
    } else if (full && lost >= 1.0) || encoder.is_some_and(|e| e >= 70.0) {
        if lost < 1.0 {
            a.find(Level::Warn, "The video encoder has little room left", format!("{:.0}% busy", encoder.unwrap_or(0.0)), "It is a separate part of the graphics card, so the game doesn't feel it, but a livestream or a second recording next to it would not fit.");
        }
        if let Some((title, change)) = lighter(c) {
            a.suggest(Confidence::High, title, "It takes work off the encoder and is hardly visible at these bitrates.", Some(change));
        }
        if fps > 60 {
            a.suggest(Confidence::Medium, "Record at 60 fps", "It halves the work of the encoder.", change(|c| c.fps = 60));
        }
    } else if let Some(e) = encoder.filter(|_| b.records()) {
        a.find(Level::Good, "The video encoder has room", format!("{e:.0}% busy, {:.1} Mbps", b.get("Video bitrate").unwrap_or(0.0)), if a.kind == Kind::Optimize { "It is a separate part of the graphics card." } else { "It is a separate part of the graphics card, so its work doesn't slow the game down." });
        let careful = nvidia && (c.multipass == "fullres" || matches!(c.preset.as_str(), "p6" | "p7"));
        if careful && e >= 30.0 && a.kind != Kind::Optimize {
            if let Some((title, change)) = lighter(c) {
                a.suggest(Confidence::Medium, title, format!("The encoder is {e:.0}% busy with details that are hard to see in moving pictures at this bitrate. Less heat and more reserve for the same clip."), Some(change));
            }
        }
    }

    if repeated >= 3.0 {
        let data = format!("{repeated:.0}% of the clip's frames show the same picture as the one before");
        if game_fps.is_some_and(|g| g < fps as f64 * 1.05) {
            let g = game_fps.unwrap_or(0.0);
            a.find(Level::Info, "The game is slower than the clip", format!("{data}; game {g:.0} fps, clip {fps} fps"), "A clip can't show more pictures than the game makes. This is as smooth as it gets.");
        } else if let Some(g) = game_fps.filter(|_| gpu_full) {
            a.find(
                if repeated >= 8.0 { Level::Warn } else { Level::Info },
                "Windows hands over too few pictures",
                format!("{data}; game {g:.0} fps, graphics card {gpu:.0}% busy"),
                "Windows copies the picture for the recorder with the same part of the graphics card the game uses. When the game takes all of it, some copies come too late. A little room on the graphics card helps, settings of LuxReplay don't.",
            );
            cap(a, g);
        } else {
            let normal = game_fps.is_none();
            a.find(Level::Info, "Some frames are repeated", data, if normal { "Normal when the game or desktop shows fewer new pictures than the clip has frames." } else { "Hardly noticeable, as long as it doesn't get much more." });
        }
        if fps > 60 && repeated >= 25.0 {
            a.suggest(Confidence::High, "Record at 60 fps", format!("{repeated:.0}% of the frames of your {fps} fps clips are copies. At 60 fps they look the same and are smaller."), change(|c| c.fps = 60));
        }
    }

    if !c.video_encoder.is_hardware() {
        a.find(Level::Warn, "The processor does the encoding", format!("LuxReplay uses {:.1}% of the processor", b.get("LuxReplay CPU").unwrap_or(0.0)), "That is work the game's own threads have to share the processor with.");
        a.suggest(Confidence::High, "Use the graphics card's encoder", "It has a part made for this, which games don't use. Choose NVENC, AMF or Quick Sync under Settings > Recording, or let Optimize find the best one.", None);
    } else if let Some(cpu) = b.get("LuxReplay CPU").filter(|&v| v >= 3.0) {
        a.find(Level::Warn, "LuxReplay uses more of the processor than usual", format!("{cpu:.1}%, usually it is below 1%"), "Games that depend on the processor may feel it.");
    }
    let others = b.get("PC GPU encoder").unwrap_or(0.0) - b.get("LuxReplay GPU encoder").unwrap_or(0.0);
    if others >= 5.0 {
        a.find(Level::Warn, "Another program is recording or streaming too", format!("it uses {others:.0}% of the video encoder"), "Two recorders cost the game twice.");
        a.suggest(Confidence::High, "Close other recorders", "Typical ones are NVIDIA's Instant Replay, AMD ReLive, Xbox Game Bar's background recording, OBS, and a Discord stream.", None);
    }
    if let (Some(used), Some(total)) = (b.get("PC video memory"), r.vram_mb().filter(|&t| t > 0.0)) {
        if used / total >= 0.93 {
            a.find(Level::Warn, "The graphics card's memory is full", format!("{used:.0} of {total:.0} MB; {:.0} MB of it are LuxReplay's", b.get("LuxReplay video memory").unwrap_or(0.0)), "What doesn't fit is moved to the slower main memory, which makes games stutter.");
            a.suggest(Confidence::High, "Lower the texture quality in the game by one step", "Textures take most of the graphics card's memory.", None);
        }
    }
    if let Some(ram) = b.get("PC RAM").filter(|&v| v >= 90.0) {
        a.find(Level::Warn, "The PC's memory is nearly full", format!("{ram:.0}% used, the replay buffer takes {:.0} MB", b.get("Replay buffer").unwrap_or(0.0)), "When it runs out, Windows moves memory to the disk and everything stutters.");
        a.suggest(Confidence::Medium, "Close programs you don't need while playing", "Browsers usually free the most. A shorter replay helps too.", None);
    }
}

fn cap(a: &mut Analysis, fps: f64) {
    let limit = (fps * 0.93 / 5.0).floor().max(6.0) * 5.0;
    a.suggest(
        Confidence::Medium,
        "Limit the game's frame rate a little below what it reaches",
        format!("For example to {limit:.0} fps, in the game or in the graphics card's control panel. Then the graphics card has a moment left for each frame of the clip. In LuxReplay's own test scene that made recording free: 93 fps with and without it, and every frame of the clip a new picture, instead of 3% less and a fifth of them repeated."),
        None,
    );
}

// ---- Test My Game ---------------------------------------------------------------------------------

/// Percent lost from one series to the other, and how far off that may be by chance.
fn loss(off: &[f64], on: &[f64]) -> Option<(f64, f64)> {
    // Seconds next to each other are alike, so averages of 5 s are what counts as one measurement.
    let blocks = |v: &[f64]| v.chunks_exact(5).map(|c| c.iter().sum::<f64>() / 5.0).collect::<Vec<_>>();
    let stats = |v: &[f64]| {
        let n = v.len() as f64;
        let mean = v.iter().sum::<f64>() / n;
        (mean, v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0) / n)
    };
    let (off, on) = (blocks(off), blocks(on));
    if off.len() < 3 || on.len() < 3 {
        return None;
    }
    let ((a, va), (b, vb)) = (stats(&off), stats(&on));
    (a > 0.0).then(|| ((1.0 - b / a) * 100.0, ((va + vb).sqrt() * 2.2 / a * 100.0).max(0.5)))
}

fn game(r: &Report) -> Result<Analysis, String> {
    let blocks = r.blocks();
    let off = blocks.iter().find(|b| !b.records());
    let on = blocks.iter().find(|b| b.records());
    let (Some(off), Some(on)) = (off, on) else {
        return Err("This test ended before both halves were measured, so there is nothing to compare.".into());
    };
    let c = r.config("Settings").unwrap_or_default();
    let mut a = Analysis::new(Kind::Game);
    let name = r.fact("Game", "Program").unwrap_or("The game").to_string();
    let v = |b: &Block, name: &str| b.get(name).unwrap_or(0.0);

    a.table.head = ["", "Without recording", "With recording", "Difference"].map(String::from).into();
    let mut line = |name: &str, x: Option<f64>, y: Option<f64>, unit: &str, relative: bool| {
        if let (Some(x), Some(y)) = (x, y) {
            let digits = if relative || x.max(y) >= 100.0 { 0 } else { 1 };
            let difference = match relative {
                true if x > 0.0 => format!("{:+.1}%", (y / x - 1.0) * 100.0),
                _ => format!("{:+.digits$}{unit}", y - x),
            };
            a.table.rows.push(vec![name.into(), format!("{x:.digits$}{unit}"), format!("{y:.digits$}{unit}"), difference]);
        }
    };
    line("Average", off.game.map(|g| g.fps), on.game.map(|g| g.fps), " fps", true);
    line("Slowest 1%", off.game.map(|g| g.low), on.game.map(|g| g.low), " fps", true);
    line("Stutters", off.game.map(|g| g.stutters), on.game.map(|g| g.stutters), "", false);
    line("Graphics card (3D)", off.get("PC GPU 3D"), on.get("PC GPU 3D"), "%", false);
    line("Processor", off.get("PC CPU"), on.get("PC CPU"), "%", false);
    line("Video memory", off.get("PC video memory"), on.get("PC video memory"), " MB", false);
    if !off.each.is_empty() {
        a.chart = vec![("Without recording".into(), off.each.clone()), ("With recording".into(), on.each.clone())];
    }
    if let Some(note) = r.fact("Game", "Note") {
        a.find(Level::Info, "About this test", note, "");
    }

    let (gpu, gpu_on) = (v(off, "PC GPU 3D"), v(on, "PC GPU 3D"));
    let games = off.game.zip(on.game).filter(|(x, y)| x.fps > 0.0 && y.fps > 0.0);
    let measured = loss(&off.each, &on.each).filter(|_| games.is_some());
    let mut costly = false;
    let mut headline = match (games, measured) {
        (Some((x, y)), Some((lost, margin))) => {
            let steady = off.each.iter().chain(&on.each).filter(|f| (*f / x.fps - 1.0).abs() < 0.02).count() * 10 >= (off.each.len() + on.each.len()) * 9;
            let capped = steady && lost.abs() < 1.0 && gpu < 95.0;
            let clear = lost.abs() > margin;
            let range = format!("{:.1}% less, give or take {margin:.1}", lost.max(0.0));
            let data = format!("{:.0} fps without recording, {:.0} with it over {} s each: {:+.1}%, give or take {margin:.1} by chance", x.fps, y.fps, on.seconds, -lost);
            let headline = if clear && lost < 0.0 || !clear && margin <= 4.0 {
                a.find(Level::Good, "Recording costs no measurable frame rate", data, if lost < 0.0 { "The part with recording even ran a little faster, which only means that the scene differed more than the recording cost." } else { "The difference is within what the game varies by itself." });
                (Level::Good, format!("You won't notice the recording in {name}"), format!("The frame rate is the same with and without it, as exactly as this test can tell ({margin:.1}%)."))
            } else if !clear {
                a.find(Level::Info, "The game varied too much for a clear answer", data, "What happened on the screen changed the frame rate more than the recording did.");
                a.suggest(Confidence::High, "Test again in one place", "Stand still or run the same small circle in both halves, away from other players, or choose a longer test.", None);
                (Level::Info, format!("No clear answer for {name}"), format!("Recording costs somewhere between nothing and {:.0}% of the frame rate; the scene changed too much to say more.", (lost + margin).max(1.0)))
            } else {
                costly = lost >= 3.0;
                let level = if lost < 3.0 { Level::Good } else if lost < 7.0 { Level::Info } else { Level::Warn };
                let bound = if gpu >= 95.0 { "The game uses the whole graphics card, so whatever Windows needs to copy the picture for the recorder is missing in the game." } else { "The graphics card had room, so it is the processor, or the copying of the picture by Windows, that takes the time." };
                a.find(level, format!("Recording costs {lost:.1}% of the frame rate"), data, bound);
                let feel = if lost < 3.0 { "too little to feel" } else if lost < 7.0 { "most people won't feel it" } else { "you may feel it" };
                (level, format!("Recording costs {name} about {lost:.0}% of its frame rate, {feel}"), format!("{:.0} instead of {:.0} fps ({range}).", y.fps, x.fps))
            };
            if capped {
                a.find(Level::Info, "Something limits the game's frame rate", format!("a steady {:.0} fps, graphics card {gpu:.0}% busy without and {gpu_on:.0}% with recording", x.fps), "V-Sync or a limiter, probably. That hides what recording costs, but it also is what makes it free: the work fits into the time the graphics card has left.");
            } else if gpu >= 95.0 {
                a.find(Level::Info, "The graphics card is the limit in this game", format!("{gpu:.0}% busy"), "The picture could be calculated faster only by a faster card or with lower graphics settings.");
            } else if gpu > 0.0 {
                a.find(Level::Info, "The processor or the game itself is the limit", format!("graphics card only {gpu:.0}% busy, processor {:.0}%", v(off, "PC CPU")), "Most games use only a few of the processor's cores, so it can be the limit without looking busy. Recording needs hardly any processor time.");
            }
            if x.low > 0.0 && y.low > 0.0 {
                let low = (1.0 - y.low / x.low) * 100.0;
                let more = y.stutters > x.stutters * 1.5 + 3.0;
                let data = format!("slowest 1%: {:.0} fps without, {:.0} with recording; stutters: {:.0} and {:.0}", x.low, y.low, x.stutters, y.stutters);
                if low > 12.0 + margin && more {
                    a.find(Level::Warn, "Recording makes the game less even", data, "Single slow frames are felt more than a lower average.");
                    costly = true;
                } else if low > 12.0 + margin || more {
                    a.find(Level::Info, "The slowest moments differ", data, "Loading, explosions or other players can cause that just as well. If it is the same in a second test, it is the recording.");
                } else {
                    a.find(Level::Good, "The game runs just as evenly", data, "Recording adds no stutter.");
                }
            }
            if costly {
                if gpu >= 95.0 {
                    cap(&mut a, x.fps);
                }
                if c.fps > 60 {
                    a.suggest(Confidence::Medium, "Record at 60 fps", "Windows then has to copy only half as many pictures, which is most of what recording costs.", change(|c| c.fps = 60));
                }
                a.suggest(Confidence::Try, "Run Optimize", "It measures many combinations of settings on this PC and finds the best quality that costs the game little.", None);
            }
            headline
        }
        (Some((x, y)), None) => {
            a.find(Level::Info, "The test was too short to compare", format!("{:.0} fps without recording, {:.0} with it, over {} s each", x.fps, y.fps, on.seconds), "A game's frame rate goes up and down by itself. With so few seconds nobody can tell that from what recording costs.");
            a.suggest(Confidence::High, "Test again for longer", "30 seconds for each half are enough for a clear answer in most games.", None);
            (Level::Info, format!("The test of {name} was too short for a clear answer"), format!("{:.0} instead of {:.0} fps with recording, but that can be chance.", y.fps, x.fps))
        }
        _ => {
            a.find(Level::Info, "The game's frame rate could not be read", format!("graphics card {gpu:.0}% busy without and {gpu_on:.0}% with recording"), "Some games, or their protection against cheating, don't let other programs look. LuxReplay leaves it at that and never touches a game.");
            (Level::Info, format!("{name} can't be compared by its frame rate"), "What recording itself did, and what it took from the PC, was measured.".to_string())
        }
    };
    recording(&mut a, on, &c, r);
    grade_game(&mut a, r, &c, off, on, measured);
    a.game = Some((name, c.clone()));
    if a.worst() == Level::Bad {
        headline.0 = Level::Bad;
        headline.2 += " But the clip isn't smooth; see below.";
    } else if on.bad_frames(c.fps).1 >= 8.0 && a.findings.iter().any(|f| f.level == Level::Warn && f.title.starts_with("Windows hands")) {
        headline.2 += " The clip could be smoother, though; see below.";
    }
    (a.level, a.verdict, a.summary) = headline;
    if a.suggestions.is_empty() {
        a.suggest(Confidence::High, "Keep your settings", "Nothing in these figures asks for a change.", None);
    }
    Ok(a)
}

/// How good is the clip, and how little did the game notice?
fn grade_game(a: &mut Analysis, r: &Report, c: &Config, off: &Block, on: &Block, measured: Option<(f64, f64)>) {
    let fact = |name: &str| r.fact("Picture", name).and_then(|v| numbers(v).first().copied());
    let picture = fact("Score").zip(fact("Worst moments")).map(|(ssim, worst)| plan::PictureScore { ssim, worst });
    let (lost, repeated) = on.bad_frames(c.fps);
    // A clip can't show more pictures than the game makes.
    let missing = on.game.map_or(0.0, |g| (1.0 - g.fps / c.fps.max(1) as f64).max(0.0) * 100.0);
    let repeated = (repeated - missing).max(0.0);
    let quality = picture.as_ref().map(|p| grade::quality(p, lost / 100.0, repeated / 100.0));
    let words = match (quality, &picture) {
        (Some(q), Some(p)) => {
            let look = grade::picture(p);
            if look - q >= 3.0 {
                format!("the picture alone would get {}, but {:.0}% of the clip's frames are missing or repeated", grade::text(look), lost + repeated)
            } else {
                grade::quality_words(q).into()
            }
        }
        _ => "the picture could not be compared with the original".into(),
    };
    a.grades.push(Grade { name: QUALITY, score: quality, words, before: None });
    if let Some(p) = &picture {
        a.find(Level::Info, format!("Quality: {}", quality.map_or("-".into(), grade::text)), format!("{}; {lost:.1}% of the frames lost, {repeated:.1}% repeated", picture_line(p)), "The picture is measured with the scene of LuxReplay's own test and your settings, because nobody has the original of what your game showed. Lost and repeated frames are those of your game.");
        // How to do better, unless the encoder or the game are at their limits already.
        if grade::picture(p) < 80.0 {
            let better = change(|c| match c.rate_control {
                RateControl::Cqp => c.cqp = c.cqp.saturating_sub(3).max(1),
                RateControl::Cqvbr | RateControl::Crf => {
                    c.target_quality = c.target_quality.saturating_sub(3).max(1);
                    c.max_bitrate_kbps = c.max_bitrate_kbps.saturating_mul(3) / 2;
                }
                _ => {
                    c.bitrate_kbps = c.bitrate_kbps.saturating_mul(3) / 2;
                    c.max_bitrate_kbps = c.max_bitrate_kbps.max(c.bitrate_kbps.saturating_mul(3) / 2);
                }
            });
            a.suggest(Confidence::Medium, "Raise the quality one step", "That improves the quality grade. The game hardly notices more bitrate, but clips get larger. Test again to see both.", better);
        }
    }

    // A grade that is mostly chance is worse than none.
    let (score, words) = match measured {
        Some((cost, margin)) if cost.abs() > margin || margin <= 4.0 => {
            let (mut low, mut stutters) = (0.0, 0.0);
            if let (Some(x), Some(y)) = (off.game, on.game) {
                // Single slow moments happen anyway; only both signs together are the recording's.
                if x.low > 0.0 && y.stutters > x.stutters * 1.5 + 3.0 && (1.0 - y.low / x.low) * 100.0 > 12.0 + margin {
                    low = (1.0 - y.low / x.low) * 100.0 - margin;
                    stutters = (y.stutters - x.stutters) * 6.0 / on.seconds.max(6) as f64;
                }
            }
            let waiting = c.video_encoder.family() == Family::Nvenc && c.adaptive_quantization && on.get("Time per frame").unwrap_or(0.0) > STALL;
            let encoder = on.get("LuxReplay GPU encoder").filter(|_| c.video_encoder.is_hardware());
            let score = grade::performance(&grade::Impact { fps: cost, low, stutters, encoder, waiting });
            let words = if waiting { "the clip's frames have to wait for the game, which gets worse in demanding scenes".into() } else { grade::performance_words(score).to_string() };
            a.find(Level::Info, format!("Performance: {}", grade::text(score)), format!("{:.1}% of the frame rate, give or take {margin:.1}", cost.max(0.0)), "This is everything that recording costs, compared with the game alone. A part of it is Windows copying the picture, which no setting changes.");
            (Some(score), words)
        }
        Some(_) => (None, "the game varied too much. Test again in one place".to_string()),
        None if off.game.is_some() => (None, "the test was too short".to_string()),
        None => (None, "the game's frame rate could not be read".to_string()),
    };
    a.grades.push(Grade { name: PERFORMANCE, score, words, before: None });
}

// ---- Optimize ----
// ---- Optimize -------------------------------------------------------------------------------------

/// "P5 with two passes, adaptive quantization, B-frames" as settings. Only for NVIDIA, whose names say it all.
fn effort(title: &str) -> Option<impl Fn(&mut Config) + Clone + 'static> {
    let name = title.rsplit(", P").next()?;
    let preset = format!("p{}", name.chars().next().filter(|c| ('1'..='7').contains(c))?);
    let has = |what: &str| name.contains(what);
    let multipass = if has("two full passes") { "fullres" } else if has("two passes") { "qres" } else { "disabled" };
    let (aq, b_frames, lookahead) = (has("adaptive"), has("B-frames"), has("look-ahead"));
    let tuning = if has("Ultra High") { "uhq" } else { "hq" };
    Some(move |c: &mut Config| {
        (c.preset, c.multipass, c.tuning) = (preset.clone(), multipass.into(), tuning.into());
        (c.adaptive_quantization, c.lookahead) = (aq, lookahead);
        c.b_frames = if !b_frames { 0 } else { c.b_frames.max(2) };
    })
}

/// The grades of an optimizer's recommendation, next to those of the settings before.
pub fn grades(g: &Grades, before: Option<&Grades>) -> Vec<Grade> {
    let mut all = vec![
        Grade { name: QUALITY, score: g.quality, words: g.quality.map_or("the picture could not be compared with the original", grade::quality_words).into(), before: before.and_then(|b| b.quality) },
        Grade { name: PERFORMANCE, score: Some(g.performance), words: format!("compared with a recorder at its lowest settings, {}", grade::performance_words(g.performance)), before: before.map(|b| b.performance) },
    ];
    if let Some(o) = g.overall {
        all.push(Grade { name: OVERALL, score: Some(o), words: "both, weighted by what matters most to you, less something for large files".into(), before: before.and_then(|b| b.overall) });
    }
    all
}

fn optimize(r: &Report) -> Analysis {
    let mut a = Analysis::new(Kind::Optimize);
    let result = r.get("Result").unwrap_or_default();
    let Some(best) = r.config("Settings recommended") else {
        (a.level, a.verdict, a.summary) = (Level::Bad, "The test has no result".into(), result.into());
        a.suggest(Confidence::High, "Close other programs and test again", "Your settings were not changed.", None);
        return a;
    };
    let blocks = r.blocks();
    let slower = |b: &Block| b.title.contains("slower game") || b.title.contains("emanding game");
    // The game alone changes a little as the PC warms up, so each recording is compared with the measurements around it.
    let base = |i: usize| {
        let alone = |b: &&Block| !b.records() && b.game.is_some();
        let around = [blocks[..i].iter().rev().find(alone), blocks[i..].iter().find(alone)];
        let fps: Vec<f64> = around.iter().flatten().filter_map(|b| b.game.map(|g| g.fps)).collect();
        (!fps.is_empty()).then(|| fps.iter().sum::<f64>() / fps.len() as f64)
    };
    let (choices, trials) = (read_choices(r.get(CHOICES).unwrap_or_default()), read_recordings(r.get(RECORDINGS).unwrap_or_default()));
    let measured = read_findings(r.get(FINDINGS).unwrap_or_default());
    let cost = |i: usize| Some((1.0 - blocks[i].game?.fps / base(i)?) * 100.0).filter(|_| !slower(&blocks[i]));
    let recorded: Vec<usize> = (0..blocks.len()).filter(|&i| blocks[i].records()).collect();
    // The frame rate of the clip isn't written next to the figures, but the encoder made about that many.
    let fps_of = |b: &Block| [30u32, 60, 120].into_iter().min_by_key(|f| (*f as f64 - b.get("Frames encoded").unwrap_or(60.0) - b.get("Frames lost").unwrap_or(0.0)).abs() as u32).unwrap_or(60);

    if trials.is_empty() {
        a.table.head = ["What was recorded", "Game", "Frames lost", "Repeated", "Encoder", "Mbps"].map(String::from).into();
        for &i in &recorded {
            let (b, (lost, repeated)) = (&blocks[i], blocks[i].bad_frames(fps_of(&blocks[i])));
            let game = cost(i).map_or_else(|| b.game.map_or("-".into(), |g| format!("{:.0} fps", g.fps)), |c| format!("{:.1}% slower", c.max(0.0)));
            let encoder = b.get("LuxReplay GPU encoder").map_or("-".into(), |v| format!("{v:.0}%"));
            a.table.rows.push(vec![b.title.clone(), game, format!("{lost:.1}%"), format!("{repeated:.1}%"), encoder, format!("{:.0}", b.get("Video bitrate").unwrap_or(0.0))]);
        }


    } else {
        a.table.head = ["What was recorded", "Game", "Slower by", "Frames lost", "Repeated", "Encoder", "Mbps", "Quality", "Performance", "Overall", "Result"].map(String::from).into();
        for t in &trials {
            // What never started has no figures; a row of zeros would look like a perfect result.
            let known = t.ok || t.mbps > 0.0;
            let score = |v: Option<f64>| v.map_or("-".into(), grade::text);
            let v = |text: String| if known { text } else { "-".into() };
            a.table.rows.push(vec![
                [&t.encoder, &t.picture, &t.rate_control, &t.effort].map(String::as_str).into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "),
                if t.demanding { "demanding" } else { "normal" }.into(),
                v(format!("{:.1}% ± {:.1}", t.cost.max(0.0), t.error)),
                v(format!("{:.1}%", t.lost)),
                v(format!("{:.1}%", t.repeated)),
                t.encoder_busy.map_or("-".into(), |e| format!("{e:.0}%")),
                v(format!("{:.0}", t.mbps)),
                score(t.grades.and_then(|g| g.quality)),
                score(t.grades.map(|g| g.performance)),
                score(t.grades.and_then(|g| g.overall)),
                if t.ok { "√ fine".into() } else { format!("× {}", t.why.as_deref().unwrap_or("too much")) },
            ]);
        }
    }

    // The last look at the winner, if there is one: other good choices may have been recorded after it.
    let normal = || recorded.iter().rev().copied().filter(|&i| !slower(&blocks[i]));
    let checks: Vec<usize> = recorded.iter().copied().filter(|&i| blocks[i].title.contains("Checking the result")).collect();
    // If none of several checks passed, the one that came closest won, which needn't be the last.
    let named: Vec<&str> = r.get("Steps").unwrap_or_default().lines().filter_map(|l| Some(l.split_once("] Check: ")?.1)).collect();
    let s = best.encoder_settings();
    let title = format!("{}, {}, {}: ", s.encoder.label(), rate_name(&s), effort_name(&s));
    let won = named.iter().rposition(|n| n.contains(&title));
    let check = won.filter(|_| named.len() == checks.len()).map(|n| checks[n]).or(checks.last().copied());
    let last = check.or_else(|| normal().next());

    let of = |name: &str| r.fact(GRADES, name).and_then(read_grade_figures);
    if let Some(g) = of("Recommended") {
        a.grades = grades(&g, of("Settings before").as_ref());
        if a.grades.iter().any(|g| g.before.is_some()) {
            a.compared = "Before: the settings you had when the test began.".into();
        }
    }

    let least = recorded.iter().copied().find(|&i| blocks[i].title.contains("smallest possible"));
    let price = last.and_then(cost).map(|c| c.max(0.0));
    let floor = r.fact(GRADES, "Bare recorder").and_then(|v| numbers(v).first().copied()).or_else(|| least.and_then(cost).map(|c| c.max(0.0)));
    let picture = won.or(named.len().checked_sub(1)).and_then(|n| named[n].split(", ").next()).unwrap_or(best.resolution.label()).to_string();
    a.verdict = format!("{picture} with {} is what the test found best for your PC", best.video_encoder.label());
    a.summary = match (price, floor) {
        (Some(p), Some(f)) if f > 0.5 => format!("It costs the test game {p:.1}% of its frame rate. {f:.1}% is what a recorder with the lowest settings costs, because Windows has to copy the picture; these settings add {:.1}%.", (p - f).max(0.0)),
        (Some(p), _) => format!("It costs the test game {p:.1}% of its frame rate."),
        _ => String::new(),
    };
    let caution: String = result.lines().take_while(|l| !l.starts_with("- ")).collect::<Vec<_>>().join(" ").trim().into();
    if !caution.is_empty() {
        a.find(Level::Warn, "To keep in mind", "", caution);
    }
    // Why, in the words of the test itself.
    for reason in result.lines().filter_map(|l| l.strip_prefix("- ")) {
        match reason.split_once(": ").filter(|(t, _)| t.len() < 110) {
            Some((title, why)) => a.find(Level::Info, title, "", why),
            None => a.find(Level::Info, "Measured", "", reason),
        }
    }
    for f in &measured {
        a.find(Level::Info, &f.title, &f.data, &f.meaning);
    }
    a.suggest(
        Confidence::High,
        "Use LuxReplay's recommended optimized settings",
        "They won the test. Only frame rate and video encoder settings change.",
        { let best = best.clone(); change(move |c| plan::merge(c, &best)) },
    );

    for c in &choices {
        let encoder = c.encoder.map_or(String::new(), |e| format!(", keeps the video encoder {e:.0}% busy"));
        let picture = c.picture.as_ref().map_or(String::new(), |p| format!(", and {}", picture_line(p)));
        let but = c.but.as_ref().map_or(String::new(), |b| format!(" But: {b}"));
        let why = format!("{}{but} It costs the test game {:.1}% of its frame rate{encoder}, makes {:.0} Mbps{picture}.", c.why, c.cost.max(0.0), c.mbps);
        let config = c.config.clone();
        a.suggest(Confidence::Try, format!("Another good choice: {}", c.title), why, change(move |c| plan::merge(c, &config)));
    }
    if let Some(i) = last {
        recording(&mut a, &blocks[i], &best, r);
    }
    // Newer reports have many recordings of a demanding game; the one with the settings that won counts.
    let won = r.get("Steps").and_then(|s| s.lines().rev().find_map(|l| l.strip_prefix("- [ok] Check: ")));
    let result_there = |b: &&Block| b.title.contains("The result in a slower game") || b.title.strip_prefix("Demanding game: ").is_some_and(|t| won.is_some_and(|w| w.strip_prefix(t).is_some_and(|rest| rest.starts_with(": "))));
    if let Some(b) = blocks.iter().rev().filter(|b| b.records()).find(result_there) {
        let (lost, repeated) = b.bad_frames(best.fps);
        let data = format!("game {:.0} fps, {lost:.1}% of the clip's frames lost, {repeated:.1}% repeated, {:.1} ms per frame in the encoder", b.game.map_or(0.0, |g| g.fps), b.get("Time per frame").unwrap_or(0.0));
        if lost >= 1.0 {
            a.find(Level::Bad, "The settings are too much next to a demanding game", data, "The test game normally runs fast. When it was made as heavy as a modern game, frames went missing.");
            if best.adaptive_quantization && best.video_encoder.family() == Family::Nvenc {
                a.suggest(Confidence::High, NO_AQ, "It shares the graphics card with the game and is the usual reason for this.", change(|c| c.adaptive_quantization = false));
            }
        } else if lost + repeated >= 3.0 {
            a.find(Level::Info, "In demanding games a few frames are repeated", data, "Windows then hands over fewer pictures. That is slight, and no setting changes it.");
        } else {
            a.find(Level::Good, "Clips stay smooth in demanding games", data, "");
        }
    }

    // Older versions took the most careful encoding that worked, without asking what it brings.
    let weighed = !trials.is_empty() || !measured.is_empty() || r.get("Steps").is_some_and(|s| s.contains("Picture quality of"));
    if let Some(i) = last.filter(|_| !weighed && best.video_encoder.family() == Family::Nvenc) {
        let (busy, price) = (blocks[i].get("LuxReplay GPU encoder").unwrap_or(0.0), cost(i).unwrap_or(0.0));
        let bad = |b: &Block| { let (l, r) = b.bad_frames(best.fps); l + r };
        let alternatives = recorded.iter().copied().filter(|&j| {
            let b = &blocks[j];
            let e = b.get("LuxReplay GPU encoder").unwrap_or(100.0);
            b.title.contains(&picture) && b.title.contains(best.video_encoder.label()) && !b.title.contains("P1") && e < busy * 0.7 && cost(j).is_some_and(|c| c <= price + 1.0) && bad(b) <= bad(&blocks[i]) + 1.0
        });
        let lightest = alternatives.min_by(|&x, &y| blocks[x].get("LuxReplay GPU encoder").unwrap_or(0.0).total_cmp(&blocks[y].get("LuxReplay GPU encoder").unwrap_or(0.0)));
        if let Some((b, set)) = lightest.and_then(|j| Some((&blocks[j], effort(&blocks[j].title)?))) {
            let light = b.get("LuxReplay GPU encoder").unwrap_or(0.0);
            let name = b.title.split(", ").skip(2).collect::<Vec<_>>().join(", ");
            a.find(
                Level::Info,
                "A lighter encoding does the same",
                format!("{name}: encoder {light:.0}% busy instead of {busy:.0}%, {:.0} Mbps, same cost for the game", b.get("Video bitrate").unwrap_or(0.0)),
                "This report is of a version that took the most careful encoding that worked. What that adds can hardly be seen in moving pictures, but it keeps the encoder much busier.",
            );
            a.suggest(Confidence::Medium, format!("Take the recommended settings, but {name}"), format!("The encoder would be {light:.0}% busy instead of {busy:.0}%, for a picture you can hardly tell apart. A new test measures the difference."), change(move |c| {
                plan::merge(c, &best);
                set(c);
            }));
        }
    }
    a.level = match a.worst() {
        Level::Bad => Level::Warn,
        Level::Warn => Level::Info,
        _ => Level::Good,
    };
    a
}

// ---- debug terminal -------------------------------------------------------------------------------

fn debug(r: &Report) -> Result<Analysis, String> {
    let start = r.config("Settings at the start").unwrap_or_default();
    let end = r.config("Settings at the end").unwrap_or_else(|| start.clone());
    let blocks: Vec<Block> = r.blocks().into_iter().filter(|b| b.records()).collect();
    let Some(last) = blocks.iter().rev().find(|b| b.seconds >= 5).or(blocks.last()) else {
        return Err("Nothing was recorded while this log was running (paused, or too short), so there is nothing to analyze.".into());
    };
    let mut a = Analysis::new(Kind::Debug);
    a.table.head = ["Settings", "Seconds", "Frames lost", "Repeated", "ms per frame", "Encoder", "GPU 3D"].map(String::from).into();
    for b in &blocks {
        let v = |name: &str, digits: usize| b.get(name).map_or("-".into(), |v| format!("{v:.digits$}"));
        a.table.rows.push(vec![b.title.clone(), b.seconds.to_string(), v("Frames lost", 1), v("Frames repeated", 1), v("Time per frame", 2), v("LuxReplay GPU encoder", 0), v("PC GPU 3D", 0)]);
    }
    recording(&mut a, last, &end, r);
    let problems = r.get("Problems LuxReplay noticed").filter(|p| !p.starts_with("none"));
    for p in problems.unwrap_or_default().lines().take(8) {
        a.find(Level::Warn, "Noticed while logging", p, "");
    }
    if last.seconds < 15 {
        a.find(Level::Info, "A short log", format!("{} s", last.seconds), "A minute or more in a busy scene says more.");
    }
    a.level = a.worst().max(Level::Good);
    let fps = end.fps;
    (a.verdict, a.summary) = match a.level {
        Level::Bad => ("The recording has a problem".into(), "Clips made with these settings, in a game like this, are not smooth.".to_string()),
        Level::Warn => ("Recording works, with something to improve".into(), format!("LuxReplay recorded at {fps} fps. What could be better is below.")),
        _ => ("Recording runs well".into(), format!("LuxReplay recorded at {fps} fps without trouble, using {:.1}% of the processor and {:.1}% of the graphics card's 3D part.", last.get("LuxReplay CPU").unwrap_or(0.0), last.get("LuxReplay GPU 3D").unwrap_or(0.0))),
    };
    a.level = if a.level == Level::Info { Level::Good } else { a.level };
    a.suggest(Confidence::Try, "Use Test My Game to see what it costs", "A debug log only shows the time while recording, so it can't tell how much faster the game would be without it.", None);
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, v: f64) -> String {
        format!("{name:<32}{:>14}{:>14}{:>14}\n", format!("{v:.2} %"), format!("{:.2}/s", v * 0.9), format!("{:.2} ms", v * 1.1))
    }

    fn block(n: u32, title: &str, game: Option<(f64, &[f64])>, rows: &[(&str, f64)]) -> String {
        let mut s = format!("== Measurements {n}: {title}, 30 seconds ==\n\n");
        if let Some((fps, each)) = game {
            s += &format!("Game: {fps:.1} fps, slowest 1 % {:.1} fps, 2 stutters, {fps:.1} fps shown on the monitor\n", fps * 0.8);
            s += &format!("Each second: {}\n", each.iter().map(|e| format!("{e:.1}")).collect::<Vec<_>>().join(" "));
        }
        s + &rows.iter().map(|r| row(r.0, r.1)).collect::<String>() + "\n"
    }

    const RECORDS: [(&str, f64); 5] = [("Frames encoded", 60.0), ("Frames lost", 0.0), ("Time per frame", 0.3), ("LuxReplay GPU encoder", 25.0), ("PC GPU 3D", 99.0)];

    fn game_report(off: f64, on: f64, noise: f64, rows: &[(&str, f64)], cfg: &Config) -> String {
        let series = |fps: f64| (0..30).map(|i| fps * (1.0 + noise * ((i / 5 * 7 % 5) as f64 - 2.0))).collect::<Vec<_>>();
        let (x, y) = (series(off), series(on));
        format!("\u{feff}== Session ==\n\nx\n\n== PC ==\n\nGraphics card: Card 9000, 8000 MB, driver 1\n\n== Game ==\n\nProgram: game.exe\n\n{}{}== Settings ==\n\n{}\n", block(1, "the game without recording", Some((off, &x)), &[("PC GPU 3D", 99.0)]), block(2, "the game with recording", Some((on, &y)), rows), toml::to_string(cfg).unwrap()).replace('\n', "\r\n")
    }

    fn titles(a: &Analysis) -> String {
        a.suggestions.iter().map(|s| s.title.clone() + "|").collect()
    }

    #[test]
    fn a_game_test_says_what_it_can_and_no_more() {
        let c = Config::default();
        let get = |on, noise| analyze(&game_report(100.0, on, noise, &RECORDS, &c)).unwrap();
        let same = get(99.8, 0.002);
        assert_eq!(same.level, Level::Good);
        assert!(same.verdict.contains("won't notice") && same.verdict.contains("game.exe"), "{}", same.verdict);
        assert!(titles(&same).contains("Keep your settings"));
        let costly = get(90.0, 0.002);
        assert_eq!(costly.level, Level::Warn);
        assert!(costly.verdict.contains("10%"), "{}", costly.verdict);
        assert!(titles(&costly).contains("Limit the game's frame rate"), "{}", titles(&costly));
        let wild = get(97.0, 0.06);
        assert!(wild.verdict.contains("No clear answer"), "{}", wild.verdict);
        assert_eq!(wild.chart[1].1.len(), 30);
        assert_eq!(wild.table.rows[0][3], "-3.0%");
    }

    #[test]
    fn a_game_test_is_graded_and_compared_with_the_last_one() {
        let picture = |s: f64, w: f64| format!("== Picture ==\n\nScore: {s}\nWorst moments: {w}\n\n");
        let get = |on: f64, noise: f64, p: String, c: &Config| analyze(&(p + &game_report(100.0, on, noise, &RECORDS, c).replace('\u{feff}', ""))).unwrap();
        let scores = |a: &Analysis| a.grades.iter().map(|g| g.score.map(grade::letter)).collect::<Vec<_>>();
        let c = Config { cqp: 26, ..Config::default() };
        let old = get(94.0, 0.002, picture(0.905, 0.89), &c);
        assert_eq!(scores(&old), [Some("D"), Some("C")]);
        assert!(titles(&old).contains("Raise the quality"), "{}", titles(&old));
        let mut new = get(99.0, 0.002, picture(0.951, 0.9235), &Config { cqp: 17, ..c.clone() });
        assert_eq!(scores(&new), [Some("A"), Some("A")], "{:?}", new.grades);
        assert!(new.compare(&old, "yesterday"));
        assert!(new.grades.iter().all(|g| g.before < g.score) && new.compared.contains("26 › 17"), "{}", new.compared);
        assert!(grade_lines(&new).starts_with("Quality: A ("));
        // no guesses
        assert_eq!(scores(&get(97.0, 0.06, String::new(), &c)), [None, None]);
        let mut other = get(99.0, 0.002, String::new(), &c);
        other.game = Some(("other.exe".into(), c));
        assert!(!new.compare(&other, "x"));
    }

    #[test]
    fn a_short_test_is_called_short() {
        let text = game_report(100.0, 96.0, 0.002, &RECORDS, &Config::default());
        let short: String = text.lines().map(|l| if l.starts_with("Each second") { l.split(' ').take(10).collect::<Vec<_>>().join(" ") } else { l.to_string() } + "\n").collect();
        assert_ne!(short, text);
        let a = analyze(&short).unwrap();
        assert!(a.verdict.contains("too short"), "{}", a.verdict);
        assert!(!a.findings.iter().any(|f| f.title.contains("could not be read")));
    }

    #[test]
    fn waiting_frames_are_traced_back_to_adaptive_quantization() {
        let mut c = Config { video_encoder: VideoEncoderKind::NvencHevc, adaptive_quantization: true, ..Config::default() };
        let rows = [("Frames encoded", 18.0), ("Frames lost", 42.0), ("Time per frame", 46.0), ("LuxReplay GPU encoder", 12.0), ("PC GPU 3D", 99.0)];
        let a = analyze(&game_report(100.0, 99.9, 0.002, &rows, &c)).unwrap();
        assert_eq!((a.level, a.findings[0].level), (Level::Bad, Level::Bad));
        assert_eq!((a.suggestions[0].title.as_str(), a.suggestions[0].confidence), (NO_AQ, Confidence::High));
        a.suggestions[0].change.as_ref().unwrap()(&mut c);
        assert!(!c.adaptive_quantization);
    }

    #[test]
    fn other_programs_and_full_memory_are_noticed() {
        let rows = [&RECORDS[..], &[("PC GPU encoder", 45.0), ("PC video memory", 7900.0), ("PC RAM", 95.0)]].concat();
        let a = analyze(&game_report(100.0, 99.9, 0.002, &rows, &Config::default())).unwrap();
        let t = titles(&a);
        assert!(t.contains("other recorders") && t.contains("texture") && t.contains("Close programs"), "{t}");
    }

    #[test]
    fn an_old_optimizer_report_is_questioned() {
        let best = Config { preset: "p7".into(), multipass: "fullres".into(), lookahead: true, video_encoder: VideoEncoderKind::NvencH264, adaptive_quantization: true, ..Config::default() };
        let rows = |encoder| [("Frames encoded", 60.0), ("Frames lost", 0.0), ("Time per frame", 0.3), ("LuxReplay GPU encoder", encoder), ("Video bitrate", 40.0)];
        let label = best.video_encoder.label();
        let text = format!(
            "== What the user wants ==\n\nx\n\n== Result ==\n\n\n- GPU priority stays at Normal: no gain.\n\n== Steps ==\n\n- [ok] Check: 1920x1080 at 60 fps, {label}, P7 with two full passes, look-ahead: fine\n\n{}{}{}{}{}== Settings recommended ==\n\n{}",
            block(1, "the game without recording", Some((200.0, &[])), &[]),
            block(2, "The smallest possible recording", Some((190.0, &[])), &rows(5.0)),
            block(3, &format!("1920x1080 at 60 fps, {label}, P5 with two passes, adaptive quantization, B-frames"), Some((188.0, &[])), &rows(28.0)),
            block(4, "the game without recording", Some((200.0, &[])), &[]),
            block(5, "Checking the result", Some((188.0, &[])), &rows(49.0)),
            toml::to_string(&best).unwrap()
        );
        let a = analyze(&text).unwrap();
        assert!(a.verdict.starts_with("1920x1080 at 60 fps with") && a.summary.contains("6.0%") && a.summary.contains("5.0%"), "{} {}", a.verdict, a.summary);
        let s = a.suggestions.iter().find(|s| s.title.contains("but P5 with two passes")).expect("the lighter one");
        let mut c = Config::default();
        s.change.as_ref().unwrap()(&mut c);
        assert_eq!((c.preset.as_str(), c.multipass.as_str(), c.lookahead, c.adaptive_quantization), ("p5", "qres", false, true));
    }

    fn some_choices() -> Vec<plan::Alternative> {
        let perfect = Config {
            resolution: crate::config::Resolution::P720,
            fps: 120,
            video_encoder: VideoEncoderKind::NvencHevc,
            rate_control: crate::encopts::RateControl::Lossless,
            bitrate_kbps: 1234,
            max_bitrate_kbps: 5678,
            cqp: 11,
            target_quality: 12,
            keyint_sec: 3,
            preset: "p2".into(),
            tuning: "lossless".into(),
            multipass: "fullres".into(),
            profile: "main".into(),
            lookahead: true,
            adaptive_quantization: false,
            b_frames: 1,
            custom_encoder_options: "a=\"b\" c=d; - e".into(),
            ..Config::default()
        };
        let score = plan::PictureScore { ssim: 0.98765, worst: 0.9 };
        vec![
            plan::Alternative { title: "Perfect picture".into(), why: "Nothing is lost.".into(), but: Some("Clips are huge: ten times as large.".into()), cost: 9.9, encoder: Some(33.0), mbps: 650.0, clip_mb: 4875, picture: Some(score), grades: Some(Grades { quality: Some(100.0), performance: 72.5, overall: Some(55.0) }), config: perfect },
            plan::Alternative { title: "Small clips".into(), why: "w".into(), but: None, cost: -0.4, encoder: None, mbps: 8.5, clip_mb: 60, picture: None, grades: None, config: Config::default() },
        ]
    }

    fn some_findings() -> Vec<plan::Finding> {
        vec![
            plan::Finding { title: "The encoder's work costs the game nothing.".into(), data: "28 % and 74 % busy: both 10.0 % slower".into(), meaning: "Quality is free: take it.".into() },
            plan::Finding { title: "t".into(), data: String::new(), meaning: String::new() },
        ]
    }

    fn some_trials() -> Vec<plan::Trial> {
        let good = plan::Trial {
            encoder: "NVIDIA NVENC HEVC".into(),
            picture: "1920x1080 at 60 fps".into(),
            rate_control: "Constant QP".into(),
            effort: "P5, two passes, look-ahead".into(),
            demanding: false,
            cost: 9.9,
            cost_low: 12.1,
            error: 0.6,
            stutters: 2,
            encoder_busy: Some(28.0),
            mbps: 45.0,
            lost: 0.25,
            repeated: 1.5,
            ok: true,
            grades: Some(Grades { quality: Some(91.0), performance: 98.5, overall: None }),
            why: None,
        };
        let never_started = plan::Trial { ok: false, why: Some("did not work: no such encoder".into()), mbps: 0.0, cost: 0.0, encoder_busy: None, grades: None, ..good.clone() };
        vec![plan::Trial { demanding: true, cost: -0.3, ..good.clone() }, never_started, good]
    }

    #[test]
    fn findings_and_recordings_are_read_as_they_were_written() {
        // Windows line ends too: somebody may have opened the file in an editor.
        for ends in ["\n", "\r\n"] {
            assert_eq!(read_findings(&write_findings(&some_findings()).replace('\n', ends)), some_findings());
            assert_eq!(read_recordings(&write_recordings(&some_trials()).replace('\n', ends)), some_trials());
        }
        assert!(write_findings(&[]).is_empty() && write_choices(&[], 60).is_empty() && write_recordings(&[]).is_empty());
        assert!(read_findings("").is_empty() && read_choices("").is_empty() && read_recordings("").is_empty());
    }

    #[test]
    fn choices_are_read_as_they_were_written_but_hold_nothing_personal() {
        let mut choices = some_choices();
        choices[0].config.save_dir = "C:\\Users\\Me".into();
        let text = write_choices(&choices, 60);
        assert!(!text.contains("Me") && !text.contains("hotkey"), "{text}");
        for ends in ["\n", "\r\n"] {
            let read = read_choices(&text.replace('\n', ends));
            assert_eq!(read.len(), 2);
            for (read, written) in read.iter().zip(&choices) {
                assert_eq!(plan::Alternative { config: written.config.clone(), ..read.clone() }, *written);
                // Whatever `merge` copies has to be in the file.
                let (mut a, mut b) = (Config::default(), Config::default());
                plan::merge(&mut a, &read.config);
                plan::merge(&mut b, &written.config);
                assert_eq!(a, b);
            }
        }
    }

    #[test]
    fn unusual_text_does_not_break_the_lists() {
        let f = plan::Finding { title: "a\n- b".into(), data: "== c ==\n\n== d ==".into(), meaning: "e\r\nf".into() };
        let report = Report::parse(&format!("== {FINDINGS} ==\n\n{}\n== Next ==\n\nx", write_findings(&[f])));
        let read = read_findings(report.get(FINDINGS).unwrap());
        assert_eq!((read.len(), read[0].title.as_str(), read[0].meaning.as_str()), (1, "a - b", "e f"));
        let mut t = some_trials().remove(1);
        t.why = Some("a | b\nc".into());
        assert_eq!(read_recordings(&write_recordings(&[t]))[0].why.as_deref(), Some("a / b c"));
        assert_eq!(read_recordings("ok | normal | too short\nhello\n\nok|normal|e|p|r|f|x|1|1|1|1|1|1|1|-").len(), 0);
        assert!(read_choices("- A\n  Why: b\n").is_empty(), "nothing that could be used");
    }

    #[test]
    fn a_new_optimizer_report_is_explained_with_all_its_sections() {
        let best = Config { video_encoder: VideoEncoderKind::NvencH264, preset: "p5".into(), ..Config::default() };
        let rows = |encoder| [("Frames encoded", 60.0), ("Frames lost", 0.0), ("Time per frame", 0.3), ("LuxReplay GPU encoder", encoder), ("Video bitrate", 40.0)];
        let label = best.video_encoder.label();
        let text = format!(
            "== Result ==\n\n- r: s\n\n== Steps ==\n\n- [ok] a: b\n\n== {FINDINGS} ==\n\n{}\n== {CHOICES} ==\n\n{}\n== {RECORDINGS} ==\n\n{}\n{}{}{}{}== Settings recommended ==\n\n{}",
            write_findings(&some_findings()),
            write_choices(&some_choices(), 60),
            write_recordings(&some_trials()),
            block(1, "the game without recording", Some((200.0, &[])), &[]),
            block(2, "Checking the result", Some((190.0, &[])), &rows(49.0)),
            block(3, "the game without recording", Some((200.0, &[])), &[]),
            block(4, &format!("1920x1080 at 60 fps, {label}, P4 in one pass"), Some((180.0, &[])), &rows(20.0)),
            toml::to_string(&best).unwrap()
        );
        let a = analyze(&text).unwrap();
        assert!(a.summary.contains("5.0%"), "of the winner, not of what was recorded last: {}", a.summary);
        let f = a.findings.iter().find(|f| f.title == some_findings()[0].title).expect("the finding");
        assert!(f.data.contains("74 %") && f.reason.contains("take it"));
        assert!(!titles(&a).contains("Take the recommended settings, but"), "that is for reports of older versions: {}", titles(&a));
        let s = a.suggestions.iter().find(|s| s.title.contains("Perfect picture")).expect("the choice");
        assert!(s.why.contains("huge") && s.why.contains("0.987 of 1"), "{}", s.why);
        let mut c = Config { save_dir: "mine".into(), ..Config::default() };
        s.change.as_ref().unwrap()(&mut c);
        assert_eq!((c.fps, c.rate_control, c.save_dir.as_str()), (120, crate::encopts::RateControl::Lossless, "mine"));
        assert_eq!(a.table.rows.len(), 3);
        assert!(a.table.rows.iter().all(|r| r.len() == a.table.head.len()));
        assert_eq!((a.table.rows[0][1].as_str(), a.table.rows[1][2].as_str()), ("demanding", "-"));
        assert!(a.table.rows[1][10].contains("no such encoder"));
    }

    #[test]
    fn only_the_original_scores_one() {
        let words = |ssim, worst| picture_words(&plan::PictureScore { ssim, worst });
        assert_eq!((ssim_text(1.0), ssim_text(0.9998), ssim_text(0.985)), ("1".into(), "0.999".into(), "0.985".into()));
        assert!(words(1.0, 1.0).contains("identical") && !words(1.0, 0.99).contains("identical"));
        assert!(words(0.99, 0.95) != words(0.96, 0.9) && words(0.92, 0.9) != words(0.5, 0.4));
    }

    #[test]
    fn other_files_are_refused_in_plain_words() {
        for text in ["", "hello", "== Log ==\n\nx", "== Game ==\n\nProgram: x\n", "== Settings at the start ==\n\nfps = 60\n"] {
            assert!(analyze(text).is_err_and(|e| e.len() > 30), "{text}");
        }
    }

    /// `cargo test real_reports -- --nocapture` shows what is said about the reports on this PC.
    #[test]
    fn real_reports_can_be_read() {
        for f in page::recent() {
            let a = std::fs::read_to_string(&f).map(|t| analyze(&t)).unwrap();
            eprintln!("\n######## {}", f.display());
            match a {
                Err(e) => eprintln!("{e}"),
                Ok(mut a) => {
                    page::compare(&mut a, &f);
                    eprintln!("{} {:?}", a.compared, a.grades.iter().map(|g| (g.before, g.score)).collect::<Vec<_>>());
                    eprintln!("[{:?}] {}\n{}\n{}", a.level, a.verdict, a.summary, grade_lines(&a));
                    a.table.rows.iter().for_each(|r| eprintln!("   {}", r.join(" | ")));
                    a.findings.iter().for_each(|f| eprintln!("- {:?} {} [{}] {}", f.level, f.title, f.data, f.reason));
                    a.suggestions.iter().for_each(|s| eprintln!("=> {:?} {} : {} ({})", s.confidence, s.title, s.why, s.change.is_some()));
                }
            }
        }
    }
}
