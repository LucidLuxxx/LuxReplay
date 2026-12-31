//! The Optimize page of the Settings window: a few questions, how far the test is, and then the result: what is
//! recommended and why, what it changes, other good choices, and everything that was found and tried.

use super::plan::{merge, Alternative, Answers, Finding, Outcome, PictureScore, Priority, SizeLimit, Step, Trial};
use super::{log_path, Reply, Running};
use crate::analysis::{picture_words, ssim_text};
use crate::config::{Config, MAX_SECONDS, MIN_SECONDS};
use crate::debug::checks::{changed_keys, describe};
use crate::debug::terminal::{open_website, show_file, CHATGPT, CLAUDE, PRIVACY_HINT, UPLOAD_HINT};
use crate::encopts::fields;
use crate::grade;
use crate::settings::{card, hint, row, warn_color};
use crate::util::fmt_mmss;
use eframe::egui::{self, RichText};
use std::cmp::Ordering;
use std::fmt;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long the test takes, to follow "The test takes ". An estimate: about 15 seconds per recording.
const HOW_LONG_IT_TAKES: &str = "about 4 minutes, or up to 10 if it has to find out what is too much for your PC";

/// Lists that can get long scroll inside this height, so the rest of the page stays within reach.
const LIST_HEIGHT: f32 = 300.0;

pub struct OptimizePage {
    answers: Answers,
    limited: bool,
    limit: SizeLimit,
    running: Option<Running>,
    /// How far the running test is. The thread that finds out ends when this is dropped.
    progress: Arc<Mutex<Option<Progress>>>,
    outcome: Option<Outcome>,
    /// Something of the result was saved.
    used: bool,
    message: String,
    /// The file with all measurements of the last test.
    report: Option<PathBuf>,
    sort: Sort,
}

// ---- progress -------------------------------------------------------------------------------------

/// What the test does right now. The conductor writes it to its log as one line, and `latest` finds it there.
#[derive(Clone, PartialEq, Debug)]
pub struct Progress {
    /// Comparing pictures while the game is paused. Otherwise recording the game.
    pub lab: bool,
    /// Counted from 1. After the lab, the recordings go on from where they were before it.
    pub step: u32,
    /// How many there will be in this stage, if that is known.
    pub of: Option<u32>,
    pub what: String,
}

/// "lab step 12 of 140: NVENC HEVC, P5", "game step 3: The result once more"
impl fmt::Display for Progress {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let of = self.of.map_or(String::new(), |n| format!(" of {n}"));
        write!(f, "{} step {}{of}: {}", if self.lab { "lab" } else { "game" }, self.step, self.what.replace(['\r', '\n'], " "))
    }
}

impl Progress {
    /// A line of the log, "[12:34:56] game step 3 of 25: ...". Without a stage it is the game.
    fn parse(line: &str) -> Option<Progress> {
        let line = line.strip_prefix('[')?.split_once("] ")?.1;
        let (count, what) = line.split_once(": ")?;
        let (lab, count) = match count.strip_prefix("lab ") {
            Some(c) => (true, c),
            None => (false, count.strip_prefix("game ").unwrap_or(count)),
        };
        let count = count.strip_prefix("step ")?;
        let (step, of) = match count.split_once(" of ") {
            Some((step, of)) => (step, Some(of.parse().ok()?)),
            None => (count, None),
        };
        Some(Progress { lab, step: step.parse().ok()?, of, what: what.trim().into() })
    }

    /// 0 to 1 within the stage.
    fn share(&self) -> Option<f32> {
        // The current step isn't done yet. An estimate that was too low must not go beyond the end.
        self.of.filter(|&n| n > 0).map(|n| (self.step.saturating_sub(1) as f32 / n as f32).min(1.0))
    }

    fn count(&self) -> String {
        match self.of {
            Some(n) if n >= self.step => format!("Step {} of {n}", self.step),
            _ => format!("Step {}", self.step),
        }
    }
}

/// The last step in the log. Only its end is read: it gets long, and somebody else is measuring.
fn latest(path: &Path) -> Option<Progress> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(64 * 1024))).ok()?;
    let mut end = Vec::new();
    file.read_to_end(&mut end).ok()?;
    String::from_utf8_lossy(&end).lines().rev().find_map(Progress::parse)
}

/// Follows the log until the test is over. The window is only drawn again when a new step begins: drawing uses the
/// graphics card, which is just being measured, and at the start of a step nothing is measured yet.
fn follow(path: PathBuf, ctx: egui::Context) -> Arc<Mutex<Option<Progress>>> {
    let shared = Arc::new(Mutex::new(None));
    let there = Arc::downgrade(&shared);
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        let Some(shared) = there.upgrade() else { return };
        let Some(now) = latest(&path) else { continue };
        let Ok(mut known) = shared.lock() else { return };
        if known.as_ref() != Some(&now) {
            *known = Some(now);
            drop(known);
            ctx.request_repaint();
        }
    });
    shared
}

// ---- the page -------------------------------------------------------------------------------------

impl OptimizePage {
    pub fn new(cfg: &Config) -> OptimizePage {
        OptimizePage {
            answers: Answers::default(),
            limited: false,
            limit: SizeLimit { mb: 200, seconds: cfg.replay_seconds },
            running: None,
            progress: Arc::default(),
            outcome: None,
            used: false,
            message: String::new(),
            report: None,
            sort: Sort::default(),
        }
    }

    /// True once, when a test has just ended.
    pub fn finished(&mut self) -> bool {
        let Some(Reply { problem, report, outcome }) = self.running.as_ref().and_then(|r| r.reply()) else { return false };
        self.stop();
        self.message = match (&problem, &outcome) {
            (Some(p), _) => format!("The test could not be finished, and nothing was changed. {p}"),
            (None, None) => "The test was cancelled. Nothing was changed.".into(),
            _ => String::new(),
        };
        self.outcome = outcome;
        self.report = report;
        self.used = false;
        true
    }

    fn stop(&mut self) {
        self.running = None;
        self.progress = Arc::default();
    }

    /// The report of the last test.
    pub fn report(&self) -> Option<PathBuf> {
        self.report.clone()
    }

    pub fn succeeded(&self) -> bool {
        self.outcome.is_some()
    }

    /// `cfg` is what is saved now. Returns the settings to save when the user accepts the result.
    pub fn show(&mut self, ui: &mut egui::Ui, cfg: &Config) -> Option<Config> {
        if !self.message.is_empty() {
            ui.add(egui::Label::new(RichText::new(&self.message).color(warn_color(ui))).wrap());
            if self.running.is_none() {
                self.report_card(ui);
            }
            ui.add_space(8.0);
        }
        if self.running.is_some() {
            let progress = self.progress.lock().ok().and_then(|p| p.clone());
            if testing(ui, progress.as_ref()) {
                self.stop();
                self.message = "The test was cancelled. Nothing was changed.".into();
            }
            return None;
        }
        if self.outcome.is_some() {
            return self.result(ui, cfg);
        }
        self.questions(ui, cfg);
        None
    }

    /// The report is saved by itself after every test; here is what to do with it.
    fn report_card(&self, ui: &mut egui::Ui) {
        let Some(path) = &self.report else { return };
        card(ui, "Report for an AI", |ui| {
            ui.add(egui::Label::new(UPLOAD_HINT).wrap());
            ui.add_space(4.0);
            hint(ui, &format!("Saved to {}. {PRIVACY_HINT}", path.display()));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Show the file").clicked() {
                    show_file(path);
                }
                for (name, url) in [("Open ChatGPT", CHATGPT), ("Open Claude", CLAUDE)] {
                    if ui.button(name).on_hover_text("Also shows the file, ready to be dragged into the chat.").clicked() {
                        show_file(path);
                        open_website(url);
                    }
                }
            });
        });
    }

    fn questions(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let a = &mut self.answers;
        card(ui, "What do you want?", |ui| {
            row(ui, "Most important", "How much of a game's speed recording may cost at most.", |ui| {
                ui.selectable_value(&mut a.priority, Priority::Games, "Smooth games");
                ui.selectable_value(&mut a.priority, Priority::Balanced, "Balanced");
                ui.selectable_value(&mut a.priority, Priority::Clips, "Best clips");
            });
            row(ui, "Frame rate", "The highest one to try, as far as your monitor and PC can do it. 120 fps are only\nchosen if ordinary games gain from it too, or if you want the best clips.", |ui| {
                ui.selectable_value(&mut a.max_fps, 120, "Up to 120 fps");
                ui.selectable_value(&mut a.max_fps, 60, "60 fps is enough");
            });
            row(ui, "Sharing", "Decides which encoder is tested. H.264 plays everywhere. HEVC and AV1 look better\nat the same size, but some apps, websites and older devices can't play them.", |ui| {
                ui.selectable_value(&mut a.plays_everywhere, true, "Must play everywhere");
                ui.selectable_value(&mut a.plays_everywhere, false, "Newer formats are fine");
            });
            row(ui, "Clip size", "Lower quality if a clip could get larger than this. Without a limit, only your\nPC's memory and good sense set one.", |ui| {
                ui.checkbox(&mut self.limited, "At most");
                ui.add_enabled_ui(self.limited, |ui| {
                    ui.add(egui::DragValue::new(&mut self.limit.mb).range(5..=20_000).speed(5).suffix(" MB"));
                    ui.label("for a clip of");
                    ui.add(egui::DragValue::new(&mut self.limit.seconds).range(MIN_SECONDS..=MAX_SECONDS).suffix(" s"));
                });
            });
        });
        card(ui, "Test", |ui| {
            ui.add(egui::Label::new(format!("A mini game plays by itself in full screen while LuxReplay records it, first with LuxReplay's recommended default settings. If they run well, the test looks for a better picture. If not, it finds out which setting is to blame and lowers it bit by bit. The test takes {HOW_LONG_IT_TAKES}. You don't have to do anything.")).wrap());
            ui.add_space(4.0);
            hint(ui, "Close your games first, and leave the PC alone meanwhile. The picture moves fast and flashes. Recording pauses during the test, and what is in the replay buffer now is lost. Only frame rate and video encoder settings are optimized; everything else, such as hotkeys, folders and sound, stays as it is. You see the result before anything changes.");
            hint(ui, &format!("Tested with your resolution: {}. To test another one, choose it on the Recording page and apply it first.", cfg.resolution.label()));
            ui.add_space(8.0);
            let sel = ui.visuals().selection;
            let start = egui::Button::new(RichText::new("Test my PC").strong().color(sel.stroke.color)).fill(sel.bg_fill).min_size(egui::vec2(140.0, 34.0));
            if ui.add(start).clicked() {
                self.answers.size_limit = self.limited.then_some(self.limit);
                self.report = None; // that of an earlier test
                let ctx = ui.ctx().clone();
                match Running::start(cfg, &self.answers, move || ctx.request_repaint()) {
                    Ok(r) => {
                        self.progress = follow(log_path(), ui.ctx().clone());
                        self.running = Some(r);
                        self.message.clear();
                    }
                    Err(e) => self.message = format!("The test could not be started: {e}"),
                }
            }
        });
    }

    fn result(&mut self, ui: &mut egui::Ui, cfg: &Config) -> Option<Config> {
        let o = self.outcome.as_ref()?;
        let mut sort = self.sort;
        let with = |c: &Config| {
            let mut new = cfg.clone();
            merge(&mut new, c);
            new
        };
        let best = with(&o.config);
        let mut accepted = None;
        let mut again = false;
        card(ui, if self.used && best == *cfg { "These settings are in use" } else { "LuxReplay's recommended optimized settings" }, |ui| {
            if let Some(c) = &o.caution {
                ui.add(egui::Label::new(RichText::new(c).color(warn_color(ui))).wrap());
                ui.add_space(4.0);
            }
            ui.add(egui::Label::new(RichText::new(in_short(&best)).size(16.0).strong()).wrap());
            if let Some(g) = &o.grades {
                let before = o.grades_before.as_ref();
                ui.add_space(6.0);
                let compared = format!("{}Performance is graded against a recorder with the lowest settings there are, which costs the test game {:.1}% of its fps already.", if before.is_some() { "Before: your settings until now. " } else { "" }, o.bare);
                crate::analysis::page::grades(ui, &crate::analysis::grades(g, before), &compared);
            }
            ui.add_space(4.0);
            for l in figures(o) {
                ui.add(egui::Label::new(l).wrap());
            }
            if crate::config::load_paused() {
                ui.add(egui::Label::new("Recording was paused before the test and is paused again now. Resume it with your hotkey or in the tray menu.").wrap());
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if best != *cfg && accent_button(ui, "Use these settings") {
                    accepted = Some(best.clone());
                }
                again = ui.button(if self.used { "Back" } else { "Discard" }).clicked();
            });
            if !o.reasons.is_empty() {
                ui.add_space(8.0);
                ui.strong("Why");
                for r in &o.reasons {
                    ui.add(egui::Label::new(format!("•  {r}")).wrap());
                }
            }
        });
        if best != *cfg || !self.used {
            card(ui, "What changes", |ui| changes(ui, cfg, &best));
        }
        if !o.options.is_empty() {
            card(ui, "Other good choices", |ui| {
                hint(ui, "Each of them was recorded in the game too, and did well. They are applied like the recommendation, and you can come back to it.");
                for a in &o.options {
                    ui.separator();
                    ui.push_id(&a.title, |ui| {
                        let new = with(&a.config);
                        if option(ui, a, o.clip_seconds, cfg, &new) {
                            accepted = Some(new);
                        }
                    });
                }
            });
        }
        if !o.findings.is_empty() {
            card(ui, "What was found out about your PC", |ui| findings(ui, &o.findings));
        }
        if !o.trials.is_empty() || !o.steps.is_empty() {
            card(ui, "Everything that was tried", |ui| {
                if !o.trials.is_empty() {
                    egui::CollapsingHeader::new(format!("Every recording ({})", o.trials.len())).id_salt("trials").show(ui, |ui| recordings(ui, &o.trials, &mut sort));
                }
                if !o.steps.is_empty() {
                    egui::CollapsingHeader::new(format!("Step by step ({})", o.steps.len())).id_salt("steps").show(ui, |ui| steps(ui, &o.steps));
                }
            });
        }
        self.report_card(ui);
        self.sort = sort;
        if again {
            self.outcome = None;
        }
        self.used |= accepted.is_some();
        accepted
    }
}

/// While it runs. True = the user wants to cancel. (No spinner or other animation: drawing it would take part in the test.)
fn testing(ui: &mut egui::Ui, progress: Option<&Progress>) -> bool {
    let mut cancel = false;
    card(ui, "Testing your PC", |ui| {
        ui.add(egui::Label::new("The test is running in full screen. Press Esc there to cancel.").wrap());
        ui.add_space(6.0);
        match progress {
            None => hint(ui, "Getting ready"),
            Some(p) => {
                let (stage, about) = if p.lab {
                    ("Lab", "The game is paused, and a short video is encoded with one combination of settings after the other, to compare picture and work.")
                } else {
                    ("Game", "The game plays while LuxReplay records it, to see what that costs.")
                };
                ui.label(RichText::new(format!("{stage}  \u{b7}  {}", p.count())).strong());
                if let Some(share) = p.share() {
                    ui.add(egui::ProgressBar::new(share).desired_height(8.0));
                }
                ui.add(egui::Label::new(&p.what).wrap());
                hint(ui, about);
            }
        }
        ui.add_space(6.0);
        cancel = ui.button("Cancel").clicked();
    });
    cancel
}

// ---- parts of the result --------------------------------------------------------------------------

fn accent_button(ui: &mut egui::Ui, text: &str) -> bool {
    let sel = ui.visuals().selection;
    ui.add(egui::Button::new(RichText::new(text).strong().color(sel.stroke.color)).fill(sel.bg_fill)).clicked()
}

/// The settings that say most.
fn in_short(c: &Config) -> String {
    format!("{}, {} fps, {}, {}", c.resolution.label(), c.fps, c.video_encoder.label(), c.rate_control.label())
}

fn percent(v: f64) -> String {
    if v < 1.0 { "less than 1%".into() } else { format!("about {v:.0}%") }
}

/// What the recommendation costs and brings, in sentences.
fn figures(o: &Outcome) -> Vec<String> {
    let mut lines = vec![match o.cost_before {
        Some(b) => format!("Games lose {} of their fps in the test ({} with your settings before).", percent(o.cost_after), percent(b)),
        None => format!("Games lose {} of their fps in the test.", percent(o.cost_after)),
    }];
    lines.extend(o.after.encoder.map(|e| format!("The graphics card's video encoder is {e:.0}% busy. Games don't use that part of the card.")));
    let busy = o.busy_clip_mb.map(|b| format!("{b} MB with action like in the test"));
    let length = fmt_mmss(o.clip_seconds);
    lines.extend(match (o.clip_mb, busy) {
        (Some(mb), Some(busy)) => Some(format!("A clip of {length} is at most about {mb} MB, and {busy}, less when little moves.")),
        (Some(mb), None) => Some(format!("A clip of {length} is at most about {mb} MB, less when little moves.")),
        (None, Some(busy)) => Some(format!("A clip of {length} is about {busy}, less when little moves.")),
        (None, None) => None,
    });
    lines.extend(o.picture.as_ref().map(picture));
    lines
}

/// The picture score, explained.
fn picture(p: &PictureScore) -> String {
    format!("The picture is {}. It scores {}, where 1 is the original, and {} in its worst moments.", picture_words(p), ssim_text(p.ssim), ssim_text(p.worst))
}

/// (Not a table: the names of two rate controls next to each other are wider than a small window.)
fn changes(ui: &mut egui::Ui, cfg: &Config, new: &Config) {
    let keys = visible_changes(cfg, new);
    if keys.is_empty() {
        ui.add(egui::Label::new("Your settings are already the best ones for this PC. Nothing needs to change.").wrap());
        return;
    }
    hint(ui, "Now, and LuxReplay's recommended optimized settings:");
    for c in describe(&keys, cfg, new) {
        row(ui, &c.setting, "", |ui| {
            ui.weak(c.from);
            ui.weak("›");
            ui.strong(c.to);
        });
    }
}

/// One other choice. True = the user wants it.
fn option(ui: &mut egui::Ui, a: &Alternative, clip_seconds: u32, cfg: &Config, new: &Config) -> bool {
    ui.add(egui::Label::new(RichText::new(&a.title).strong()).wrap());
    ui.add(egui::Label::new(&a.why).wrap());
    if let Some(g) = &a.grades {
        let quality = g.quality.map_or(String::new(), |q| format!("Quality {}  \u{b7}  ", grade::text(q)));
        let overall = g.overall.map_or(String::new(), |o| format!("  \u{b7}  Overall {}", grade::text(o)));
        ui.add(egui::Label::new(RichText::new(format!("{quality}Performance {}{overall}", grade::text(g.performance))).strong()).wrap());
    }
    if let Some(but) = &a.but {
        ui.add(egui::Label::new(RichText::new(format!("But: {but}")).color(warn_color(ui))).wrap());
    }
    ui.add(egui::Label::new(option_figures(a, clip_seconds)).wrap());
    if let Some(p) = &a.picture {
        ui.add(egui::Label::new(picture(p)).wrap());
    }
    let list: Vec<_> = describe(&visible_changes(cfg, new), cfg, new).iter().map(|c| format!("{}: {} › {}", c.setting, c.from, c.to)).collect();
    hint(ui, &format!("{}{}", in_short(new), if list.is_empty() { String::new() } else { format!(". Changes {}", list.join(", ")) }));
    if new == cfg {
        ui.strong("In use");
        return false;
    }
    ui.button("Use this").clicked()
}

fn option_figures(a: &Alternative, clip_seconds: u32) -> String {
    let encoder = a.encoder.map_or(String::new(), |e| format!("  \u{b7}  video encoder {e:.0}% busy"));
    format!("Games lose {}{encoder}  \u{b7}  {:.0} Mbps  \u{b7}  {} clip about {} MB", percent(a.cost), a.mbps, fmt_mmss(clip_seconds), a.clip_mb)
}

fn findings(ui: &mut egui::Ui, all: &[Finding]) {
    for (i, f) in all.iter().enumerate() {
        if i > 0 {
            ui.add_space(6.0);
        }
        ui.add(egui::Label::new(RichText::new(&f.title).strong()).wrap());
        if !f.meaning.is_empty() {
            ui.add(egui::Label::new(&f.meaning).wrap());
        }
        if !f.data.is_empty() {
            hint(ui, &format!("Measured: {}", f.data));
        }
    }
}

fn steps(ui: &mut egui::Ui, all: &[Step]) {
    egui::ScrollArea::vertical().id_salt("steps").max_height(LIST_HEIGHT).show(ui, |ui| {
        for s in all {
            let what = RichText::new(format!("{}  {}", if s.ok { "√" } else { "×" }, s.what));
            ui.add(egui::Label::new(if s.ok { what } else { what.color(warn_color(ui)) }).wrap());
            hint(ui, &s.result);
        }
    });
}

// ---- the table of all recordings ------------------------------------------------------------------

struct Column {
    name: &'static str,
    width: f32,
    tip: &'static str,
    text: fn(&Trial) -> String,
    order: fn(&Trial, &Trial) -> Ordering,
}

fn score(v: Option<f64>) -> String {
    v.map_or("-".into(), grade::text)
}

fn quality(t: &Trial) -> Option<f64> {
    t.grades?.quality
}

fn overall(t: &Trial) -> Option<f64> {
    t.grades?.overall
}

fn performance(t: &Trial) -> Option<f64> {
    Some(t.grades?.performance)
}

fn by(f: fn(&Trial) -> Option<f64>, a: &Trial, b: &Trial) -> std::cmp::Ordering {
    f(a).unwrap_or(-1.0).total_cmp(&f(b).unwrap_or(-1.0))
}

const COLUMNS: [Column; 14] = [
    Column { name: "Encoder", width: 170.0, tip: "", text: |t| t.encoder.clone(), order: |a, b| a.encoder.cmp(&b.encoder) },
    Column { name: "Picture", width: 150.0, tip: "", text: |t| t.picture.clone(), order: |a, b| a.picture.cmp(&b.picture) },
    Column { name: "Rate control", width: 170.0, tip: "What decides how much data a picture may take.", text: |t| t.rate_control.clone(), order: |a, b| a.rate_control.cmp(&b.rate_control) },
    Column { name: "Effort", width: 220.0, tip: "How hard the encoder tries: preset, passes and options.", text: |t| t.effort.clone(), order: |a, b| a.effort.cmp(&b.effort) },
    Column { name: "Quality", width: 80.0, tip: "How close the clip is to the original, without lost and repeated frames. 0 to 100.", text: |t| score(quality(t)), order: |a, b| by(quality, a, b) },
    Column { name: "Performance", width: 95.0, tip: "How little the game notices, compared with a recorder with the lowest settings. 0 to 100.", text: |t| score(performance(t)), order: |a, b| by(performance, a, b) },
    Column { name: "Overall", width: 80.0, tip: "Both, weighted by what matters most to you, less something for large files.", text: |t| score(overall(t)), order: |a, b| by(overall, a, b) },
    Column { name: "Game loses", width: 105.0, tip: "Percent of the game's average fps, and how far chance alone may move that.", text: |t| known(t, format!("{:.1}% ± {:.1}", t.cost, t.error)), order: |a, b| a.cost.total_cmp(&b.cost) },
    Column { name: "Slowest", width: 80.0, tip: "The same for the game's slowest moments, which are felt as stutter.", text: |t| known(t, format!("{:.1}%", t.cost_low)), order: |a, b| a.cost_low.total_cmp(&b.cost_low) },
    Column { name: "Stutters", width: 80.0, tip: "", text: |t| known(t, t.stutters.to_string()), order: |a, b| a.stutters.cmp(&b.stutters) },
    Column {
        name: "Encoder busy",
        width: 110.0,
        tip: "The part of the graphics card that makes videos. Games don't use it.",
        text: |t| t.encoder_busy.map_or("-".into(), |e| format!("{e:.0}%")),
        order: |a, b| a.encoder_busy.unwrap_or(-1.0).total_cmp(&b.encoder_busy.unwrap_or(-1.0)),
    },
    Column { name: "Mbps", width: 65.0, tip: "Megabits per second of video. 8 of them fill a megabyte.", text: |t| known(t, format!("{:.0}", t.mbps)), order: |a, b| a.mbps.total_cmp(&b.mbps) },
    Column { name: "Lost", width: 65.0, tip: "Frames missing in the clip because the PC didn't keep up.", text: |t| known(t, format!("{:.1}%", t.lost)), order: |a, b| a.lost.total_cmp(&b.lost) },
    Column { name: "Repeated", width: 80.0, tip: "Frames of the clip that show the picture before once more.", text: |t| known(t, format!("{:.1}%", t.repeated)), order: |a, b| a.repeated.total_cmp(&b.repeated) },
];

/// A recording that never started has no figures. Zeros would look like a perfect result.
fn known(t: &Trial, text: String) -> String {
    if t.ok || t.mbps > 0.0 { text } else { "-".into() }
}

/// By which column, and whether the largest comes first. None = as they were recorded.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Sort(Option<(usize, bool)>);

impl Sort {
    /// A click on the head of a column: up, down, and back to how it was.
    fn click(&mut self, column: usize) {
        self.0 = match self.0 {
            Some((c, false)) if c == column => Some((c, true)),
            Some((c, true)) if c == column => None,
            _ => Some((column, false)),
        };
    }

    /// Those that failed are always last once something is sorted: their figures aren't worth comparing.
    fn apply<'a>(self, trials: impl Iterator<Item = &'a Trial>) -> Vec<&'a Trial> {
        let mut list: Vec<_> = trials.collect();
        if let Some((column, down)) = self.0 {
            let order = COLUMNS[column].order;
            list.sort_by(|a, b| b.ok.cmp(&a.ok).then_with(|| if down { order(b, a) } else { order(a, b) }));
        }
        list
    }
}

fn recordings(ui: &mut egui::Ui, trials: &[Trial], sort: &mut Sort) {
    hint(ui, "Click the head of a column to sort. × marks what was too much for this PC or didn't work, with the reason.");
    for (demanding, title) in [(false, "Normal game"), (true, "Demanding game, slowed down on purpose")] {
        let list = sort.apply(trials.iter().filter(|t| t.demanding == demanding));
        if list.is_empty() {
            continue;
        }
        ui.add_space(6.0);
        ui.strong(format!("{title} ({})", list.len()));
        table(ui, title, &list, sort);
    }
}

/// Sideways everything scrolls together, up and down only the rows, so that the head stays.
fn table(ui: &mut egui::Ui, id: &str, list: &[&Trial], sort: &mut Sort) {
    const GAP: f32 = 8.0;
    let seen = ui.available_width();
    egui::ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(GAP, 2.0);
        ui.set_min_width(COLUMNS.iter().map(|c| c.width + GAP).sum());
        ui.horizontal(|ui| {
            for (i, c) in COLUMNS.iter().enumerate() {
                let sorted = sort.0.filter(|s| s.0 == i);
                let name = RichText::new(c.name);
                let head = cell(ui, c.width, egui::Label::new(if sorted.is_some() { name.strong() } else { name.weak() }).sense(egui::Sense::click()));
                if let Some((_, down)) = sorted {
                    arrow(ui, head.rect.right_center() + egui::vec2(8.0, 0.0), down);
                }
                let head = if c.tip.is_empty() { head } else { head.on_hover_text(c.tip) };
                if head.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    sort.click(i);
                }
            }
        });
        egui::ScrollArea::vertical().id_salt((id, "rows")).max_height(LIST_HEIGHT).show(ui, |ui| {
            for t in list {
                ui.horizontal(|ui| {
                    for (i, c) in COLUMNS.iter().enumerate() {
                        let text = (c.text)(t);
                        let text = if i == 0 { format!("{} {text}", if t.ok { "√" } else { "×" }) } else { text };
                        let shown = RichText::new(&text);
                        // (A text that is cut off shows itself in full when pointed at.)
                        cell(ui, c.width, egui::Label::new(if t.ok { shown } else { shown.color(warn_color(ui)) }).truncate());
                    }
                });
                if !t.ok {
                    // Right below and no wider than the window, or it would only be found by scrolling.
                    ui.allocate_ui(egui::vec2(seen, 0.0), |ui| {
                        ui.set_max_width(seen);
                        ui.add(egui::Label::new(RichText::new(t.why.as_deref().unwrap_or("too much for this PC")).small().color(warn_color(ui))).wrap());
                    });
                }
                ui.separator();
            }
        });
    });
}

/// Drawn, because the font has no such character.
fn arrow(ui: &egui::Ui, at: egui::Pos2, down: bool) {
    let y = if down { 3.0 } else { -3.0 };
    let corners = vec![at + egui::vec2(-4.0, -y), at + egui::vec2(4.0, -y), at + egui::vec2(0.0, y)];
    ui.painter().add(egui::Shape::convex_polygon(corners, ui.visuals().strong_text_color(), egui::Stroke::NONE));
}

fn cell(ui: &mut egui::Ui, width: f32, label: egui::Label) -> egui::Response {
    ui.allocate_ui_with_layout(egui::vec2(width, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(width);
        ui.set_max_width(width);
        ui.add(label)
    })
    .inner
}

/// The changed settings that have an effect with the new encoder and rate control.
fn visible_changes(old: &Config, new: &Config) -> Vec<String> {
    let f = fields(new.video_encoder, new.rate_control);
    let matters = |k: &str| match k {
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
    changed_keys(old, new).into_iter().filter(|k| matters(k)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encopts::{EncoderSettings, RateControl, VideoEncoderKind};

    #[test]
    fn only_changes_that_matter_are_listed() {
        let old = Config::default();
        assert!(visible_changes(&old, &old).is_empty());
        let new = Config { cqp: 30, bitrate_kbps: 1000, max_bitrate_kbps: 9000, fps: 120, ..old.clone() };
        assert_eq!(visible_changes(&old, &new).len(), 2, "constant QP and bitrate don't exist with this rate control");
    }

    const GRADES: grade::Grades = grade::Grades { quality: Some(91.0), performance: 98.0, overall: Some(87.5) };

    fn trial(encoder: &str, cost: f64, ok: bool) -> Trial {
        Trial {
            encoder: encoder.into(),
            picture: "1920x1080 at 60 fps".into(),
            rate_control: "Variable Bitrate with Target Quality".into(),
            effort: "P5, two passes, look-ahead, adaptive quantization".into(),
            demanding: false,
            cost,
            cost_low: cost * 1.5,
            error: 0.6,
            stutters: 1,
            encoder_busy: Some(28.0),
            mbps: 45.0,
            lost: 0.0,
            repeated: 0.4,
            ok,
            grades: Some(GRADES),
            why: (!ok).then(|| "each frame waits 4.6 ms for the game to make room on the graphics card, which gets much worse in demanding games".into()),
        }
    }

    /// What an old version, or a run that didn't get far, leaves.
    fn empty() -> Outcome {
        Outcome {
            caution: None,
            reasons: Vec::new(),
            clip_mb: None,
            clip_seconds: 60,
            busy_clip_mb: None,
            game_fps: 0.0,
            cost_before: None,
            cost_after: 0.0,
            after: Default::default(),
            steps: Vec::new(),
            findings: Vec::new(),
            options: Vec::new(),
            trials: Vec::new(),
            picture: None,
            grades: None,
            grades_before: None,
            bare: 0.0,
            config: Config::default(),
        }
    }

    /// `n` of everything, with long texts.
    fn full(n: usize) -> Outcome {
        let long = "The video encoder is a separate part of the graphics card, so more work for it hardly costs the game anything, and the better picture is free.";
        let mut config = Config { fps: 120, rate_control: RateControl::Cqvbr, ..Config::default() };
        config.set_encoder_settings(EncoderSettings::defaults(VideoEncoderKind::NvencHevc));
        let score = Some(PictureScore { ssim: 0.9871, worst: 0.9512 });
        let lossless = Config { rate_control: RateControl::Lossless, custom_encoder_options: "a-very-long-option-name=and-a-long-value-without-any-space-in-it".into(), ..config.clone() };
        let option = |i| Alternative { title: format!("Perfect picture {i}"), why: long.into(), but: (i % 2 == 0).then(|| long.into()), cost: 9.9, encoder: Some(33.0), mbps: 650.0, clip_mb: 4875, picture: score.clone(), grades: Some(GRADES), config: lossless.clone() };
        let trials = (0..n * 4).map(|i| Trial { demanding: i % 3 == 0, ..trial(["NVIDIA NVENC H.264", "Intel QuickSync HEVC"][i % 2], i as f64 / 3.0, i % 5 != 0) });
        Outcome {
            caution: Some(long.into()),
            reasons: vec![long.into(); n],
            clip_mb: Some(500),
            busy_clip_mb: Some(400),
            game_fps: 100.0,
            cost_before: Some(12.0),
            cost_after: 9.7,
            after: super::super::plan::Measured { encoder: Some(28.0), ..Default::default() },
            steps: (0..n * 15).map(|i| Step { what: format!("Picture quality of {i}"), result: long.into(), ok: i % 4 != 0 }).collect(),
            findings: vec![Finding { title: long.into(), data: long.into(), meaning: long.into() }; n],
            options: (0..n.min(6)).map(option).collect(),
            trials: trials.collect(),
            picture: score,
            grades: Some(GRADES),
            grades_before: Some(GRADES),
            bare: 5.5,
            config,
            ..empty()
        }
    }

    /// Room for a page in the smallest window: 640x480 without the list of pages, margins and scroll bar.
    const SMALLEST: egui::Vec2 = egui::vec2(640.0 - 168.0 - 40.0 - 12.0, 480.0);

    /// Draws like the Settings window does. Returns how wide it became.
    fn draw(ctx: &egui::Context, events: Vec<egui::Event>, mut page: impl FnMut(&mut egui::Ui)) -> f32 {
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SMALLEST));
        let mut width = 0.0;
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
            ui.set_max_width(SMALLEST.x);
            width = egui::ScrollArea::vertical().show(ui, |ui| page(ui)).content_size.x;
        });
        out.textures_delta.clear();
        width
    }

    fn style(ctx: &egui::Context, theme: egui::Theme) {
        ctx.set_theme(theme);
        ctx.all_styles_mut(|s| {
            for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
                s.text_styles.get_mut(&style).unwrap().size = 14.0; // as in the window
            }
        });
    }

    #[test]
    fn every_state_of_the_page_fits_into_the_smallest_window() {
        let cfg = Config::default();
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let ctx = egui::Context::default();
            style(&ctx, theme);
            let mut page = OptimizePage::new(&cfg);
            page.report = Some("report.txt".into());
            for message in ["", "The test could not be finished, and nothing was changed. The test scene stopped: something with a long explanation."] {
                page.message = message.into();
                for (name, o) in [("questions", None), ("empty", Some(empty())), ("normal", Some(full(3))), ("full", Some(full(20)))] {
                    page.outcome = o;
                    for used in [false, true] {
                        page.used = used;
                        for _ in 0..2 {
                            let width = draw(&ctx, Vec::new(), |ui| assert!(page.show(ui, &cfg).is_none()));
                            assert!(width <= SMALLEST.x + 0.5, "{name}, {theme:?}: {width}");
                        }
                    }
                }
            }
        }
    }

    /// The lists that are folded away at first.
    #[test]
    fn long_lists_scroll_inside_the_page() {
        let ctx = egui::Context::default();
        style(&ctx, egui::Theme::Dark);
        let o = full(20);
        for sort in [Sort::default(), Sort(Some((4, true)))] {
            let mut height = 0.0;
            for _ in 0..2 {
                let width = draw(&ctx, Vec::new(), |ui| {
                    recordings(ui, &o.trials, &mut { sort });
                    steps(ui, &o.steps);
                    height = ui.min_rect().height();
                });
                assert!(width <= SMALLEST.x + 0.5, "{width}");
            }
            assert!(height < LIST_HEIGHT * 3.0 + 250.0, "80 recordings and 300 steps made it {height} high");
        }
        draw(&ctx, Vec::new(), |ui| recordings(ui, &[], &mut Sort::default()));
    }

    #[test]
    fn the_test_shows_one_step_however_many_there_are() {
        let ctx = egui::Context::default();
        style(&ctx, egui::Theme::Light);
        let what = "1920x1080 at 60 fps, NVIDIA NVENC HEVC, Variable Bitrate with Target Quality, P7 with two full passes, look-ahead".to_string();
        let steps = [None, Some(Progress { lab: true, step: 131, of: Some(140), what: what.clone() }), Some(Progress { lab: false, step: 9, of: None, what })];
        for p in steps {
            let width = draw(&ctx, Vec::new(), |ui| {
                assert!(!testing(ui, p.as_ref()));
                assert!(ui.min_rect().height() < 260.0);
            });
            assert!(width <= SMALLEST.x + 0.5, "{width}");
        }
    }

    #[test]
    fn a_step_is_found_in_the_log_as_it_was_written() {
        for (lab, of, what) in [(true, Some(140), "NVIDIA NVENC HEVC, P5: two passes"), (false, None, "x")] {
            let p = Progress { lab, step: 12, of, what: what.into() };
            assert_eq!(Progress::parse(&format!("[12:34:56] {p}")), Some(p));
        }
        let plain = Progress::parse("[12:34:56] step 3: The smallest possible recording").unwrap();
        assert_eq!((plain.lab, plain.step, plain.of), (false, 3, None));
        for other in ["", "step 3: x", "[12:34:56] step x: y", "[12:34:56] the test scene runs at 200 fps; limit: None", "[12:34:56] game step 3 of y: z"] {
            assert_eq!(Progress::parse(other), None, "{other}");
        }
    }

    #[test]
    fn the_last_step_is_found_at_the_end_of_a_long_log() {
        let path = std::env::temp_dir().join(format!("luxreplay-progress-{}.txt", std::process::id()));
        assert_eq!(latest(&path), None);
        let noise = "[12:00:00] Measured { game_fps: 200.0 } ä\n".repeat(5000);
        std::fs::write(&path, format!("[12:00:00] lab step 1 of 2: a\n{noise}[12:00:01] game step 2 of 30: b\n[12:00:02] Measured\n")).unwrap();
        let found = latest(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(found, Some(Progress { lab: false, step: 2, of: Some(30), what: "b".into() }));
    }

    #[test]
    fn progress_never_promises_more_than_is_known() {
        let p = |step, of| Progress { lab: false, step, of, what: String::new() };
        assert_eq!((p(1, Some(20)).share(), p(11, Some(20)).share(), p(3, None).share()), (Some(0.0), Some(0.5), None));
        assert_eq!((p(25, Some(20)).share(), p(1, Some(0)).share()), (Some(1.0), None));
        assert_eq!((p(3, Some(20)).count(), p(25, Some(20)).count()), ("Step 3 of 20".into(), "Step 25".into()), "more steps than expected");
    }

    #[test]
    fn sorting_goes_up_down_and_back_and_keeps_failures_last() {
        let trials = [trial("b", 5.0, true), trial("c", 0.0, false), trial("a", 9.0, true), trial("d", 1.0, true)];
        let names = |s: Sort| s.apply(trials.iter()).iter().map(|t| t.encoder.clone()).collect::<String>();
        let mut s = Sort::default();
        assert_eq!(names(s), "bcad", "as recorded");
        s.click(7);
        assert_eq!(names(s), "dbac");
        s.click(7);
        assert_eq!(names(s), "abdc");
        s.click(0);
        assert_eq!(names(s), "abdc", "another column starts going up");
        s.click(0);
        s.click(0);
        assert_eq!(s, Sort::default());
        for i in 0..COLUMNS.len() {
            assert_eq!(Sort(Some((i, true))).apply(trials.iter()).len(), 4);
        }
    }

    #[test]
    fn a_recording_that_never_started_shows_no_figures() {
        let failed = Trial { mbps: 0.0, encoder_busy: None, grades: None, ..trial("a", 0.0, false) };
        assert!(COLUMNS[4..].iter().all(|c| (c.text)(&failed) == "-"));
        assert!(COLUMNS[4..].iter().all(|c| (c.text)(&trial("a", 0.0, false)) != "-"), "this one ran, it was only too much");
    }

    #[test]
    fn the_result_is_put_into_words() {
        let text = figures(&full(1)).join("\n");
        assert!(text.contains("lose about 10%") && text.contains("about 12% with your settings before") && text.contains("28% busy") && text.contains("500 MB") && text.contains("0.987") && text.contains("0.951"), "{text}");
        let text = figures(&empty());
        assert_eq!(text, ["Games lose less than 1% of their fps in the test."]);
        let o = full(1);
        let line = option_figures(&o.options[0], 60);
        assert!(line.contains("10%") && line.contains("33% busy") && line.contains("650 Mbps") && line.contains("1:00 clip about 4875 MB"), "{line}");
    }

    /// eframe's fonts have no emoji and no arrows; they would show up as empty boxes.
    #[test]
    fn the_font_has_every_character_on_the_pages() {
        let ctx = egui::Context::default();
        for source in [include_str!("page.rs"), include_str!("../analysis/page.rs"), include_str!("../analysis/mod.rs")] {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let font = egui::TextStyle::Body.resolve(ui.style());
                for c in source.chars().filter(|c| !c.is_ascii()) {
                    assert!(ui.fonts_mut(|f| f.has_glyph(&font, c)), "{c}");
                }
            });
            out.textures_delta.clear();
        }
    }

    /// Clicks on every button of the result, one after the other, and looks what comes back.
    #[test]
    fn other_choices_are_applied_like_the_recommendation() {
        let cfg = Config { save_dir: "mine".into(), ..Config::default() };
        let mut o = full(1);
        o.caution = None;
        o.reasons.clear();
        o.options[0].why = "w".into();
        o.options[0].but = None;
        let (best, other) = (o.config.clone(), o.options[0].config.clone());
        let mut seen = Vec::new();
        let ctx = egui::Context::default();
        style(&ctx, egui::Theme::Dark);
        for y in (0..1500).step_by(12) {
            let mut page = OptimizePage::new(&cfg);
            page.outcome = Some(o.clone());
            let pos = egui::pos2(60.0, y as f32);
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![], vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)]] {
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(SMALLEST.x, 1500.0)));
                let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
                    if let Some(new) = page.show(ui, &cfg) {
                        assert!(page.used && new.save_dir == "mine");
                        if !seen.contains(&new) {
                            seen.push(new);
                        }
                    }
                });
                out.textures_delta.clear();
            }
        }
        let with = |c: &Config| {
            let mut new = cfg.clone();
            merge(&mut new, c);
            new
        };
        assert_eq!(seen, [with(&best), with(&other)]);
    }
}
