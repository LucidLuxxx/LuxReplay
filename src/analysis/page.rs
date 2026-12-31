//! The Analysis page of the Settings window.

use super::{analyze, Analysis, Change, Confidence, Grade, Kind, Level};
use crate::grade;
use crate::config::{config_dir, known_folder, Config};
use crate::debug::checks::{changed_keys, describe};
use crate::debug::terminal::show_file;
use crate::settings::{card, hint, warn_color};
use eframe::egui::{self, Color32, RichText, Stroke};
use std::path::{Path, PathBuf};
use windows::Win32::UI::Shell::FOLDERID_Documents;

#[derive(Default)]
pub struct AnalysisPage {
    file: Option<PathBuf>,
    result: Option<Result<Analysis, String>>,
    /// The newest reports. None = look again.
    files: Option<Vec<PathBuf>>,
}

/// The newest reports, newest first.
pub fn recent() -> Vec<PathBuf> {
    all_reports().into_iter().map(|f| f.1).take(10).collect()
}

/// With the time they were written.
fn all_reports() -> Vec<(Option<std::time::SystemTime>, PathBuf)> {
    let documents = known_folder(&FOLDERID_Documents).map(|d| PathBuf::from(d).join("LuxReplay-Reports"));
    let dirs = documents.into_iter().chain([config_dir().join("reports")]);
    let files = dirs.filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path());
    let mut files: Vec<_> = files
        .filter(|p| p.extension().is_some_and(|e| e == "txt") && name(p).starts_with("LuxReplay "))
        .map(|p| (std::fs::metadata(&p).and_then(|m| m.modified()).ok(), p))
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    files
}

/// The last test of the same game before this one, to compare the grades with.
pub(super) fn compare(a: &mut Analysis, path: &Path) {
    if a.kind != Kind::Game {
        return;
    }
    let written = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let earlier = all_reports().into_iter().filter(|f| f.0 < written && f.1 != path && name(&f.1).starts_with("LuxReplay game test"));
    for (_, f) in earlier.take(20) {
        let when = name(&f).trim_start_matches("LuxReplay game test").trim().to_string();
        if read(&f).and_then(|t| analyze(&t)).is_ok_and(|old| a.compare(&old, &when)) {
            return;
        }
    }
}

/// Large letters, what they stand for, and what they were before.
pub fn grades(ui: &mut egui::Ui, all: &[Grade], compared: &str) {
    for g in all {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(46.0, 40.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(46.0);
                let (letter, c) = g.score.map_or(("–", ui.visuals().weak_text_color()), |s| {
                    let level = match grade::letter(s) {
                        "A+" | "A" => Level::Good,
                        "B" => Level::Info,
                        "C" => Level::Warn,
                        _ => Level::Bad,
                    };
                    (grade::letter(s), color(ui, level))
                });
                ui.label(RichText::new(letter).size(26.0).strong().color(c));
            });
            ui.vertical(|ui| {
                let mut title = g.name.to_string();
                if let Some(s) = g.score {
                    title += &format!(": {s:.0} of 100");
                }
                if let (Some(s), Some(b)) = (g.score, g.before) {
                    title += &format!("  (before: {}, {:+.0})", grade::text(b), s.round() - b.round());
                }
                ui.add(egui::Label::new(RichText::new(title).strong()).wrap());
                hint(ui, &g.words);
            });
        });
        ui.add_space(2.0);
    }
    if !compared.is_empty() {
        hint(ui, compared);
    }
}

fn name(p: &Path) -> String {
    p.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// Reads a report. Larger than any of ours = something else.
fn read(path: &Path) -> Result<String, String> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 20_000_000) {
        return Err("This file is too large to be a report from LuxReplay.".into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("The file could not be opened: {e}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn color(ui: &egui::Ui, l: Level) -> Color32 {
    let dark = ui.visuals().dark_mode;
    match l {
        Level::Good => if dark { Color32::from_rgb(90, 200, 140) } else { Color32::from_rgb(20, 125, 70) },
        Level::Info => if dark { Color32::from_rgb(130, 165, 245) } else { Color32::from_rgb(45, 85, 185) },
        Level::Warn => warn_color(ui),
        Level::Bad => if dark { Color32::from_rgb(245, 110, 110) } else { Color32::from_rgb(180, 30, 40) },
    }
}

impl AnalysisPage {
    pub fn open(&mut self, path: PathBuf) {
        self.result = Some(read(&path).and_then(|t| analyze(&t)).map(|mut a| {
            compare(&mut a, &path);
            a
        }));
        self.file = Some(path);
        self.files = None;
    }

    /// Look for new reports the next time the page is drawn.
    pub fn refresh(&mut self) {
        self.files = None;
    }

    /// `cfg` is what is saved now. Returns what the user wants to change.
    pub fn show(&mut self, ui: &mut egui::Ui, cfg: &Config) -> Option<Change> {
        let mut open = None;
        let mut wanted = None;
        if self.result.is_none() {
            card(ui, "What this does", |ui| {
                ui.add(egui::Label::new("Explains a report in plain words: what the figures mean, what was best and why, and what you could change. \"Test My Game\" brings you here by itself when it is done, and the last test of \"Optimize\" is opened here too. Reports of the debug terminal and older ones can be opened here.").wrap());
                ui.add_space(4.0);
                hint(ui, "Everything happens on this PC. Nothing is uploaded.");
            });
        }
        if let (Some(result), Some(file)) = (&self.result, &self.file) {
            match result {
                Err(e) => card(ui, "No analysis", |ui| {
                    ui.add(egui::Label::new(RichText::new(e).color(warn_color(ui))).wrap());
                    hint(ui, &name(file));
                }),
                Ok(a) => wanted = analysis(ui, a, file, cfg),
            }
        }
        let files = self.files.get_or_insert_with(recent);
        card(ui, "Reports", |ui| {
            for f in files.iter() {
                if ui.selectable_label(self.file.as_ref() == Some(f), name(f)).clicked() {
                    open = Some(f.clone());
                }
            }
            if files.is_empty() {
                hint(ui, "There are none yet. Run \"Optimize\" or \"Test My Game\", or log with the debug terminal.");
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open another file...").clicked() {
                    open = crate::folderpick::pick_report(files.first().and_then(|f| f.parent()));
                    ui.ctx().request_repaint();
                }
                if let Some(f) = &self.file {
                    if ui.button("Show the file").on_hover_text("It holds all figures, and begins with instructions for an AI such as ChatGPT or Claude, in case you want a second opinion.").clicked() {
                        show_file(f);
                    }
                }
            });
        });
        if let Some(f) = open {
            self.open(f);
        }
        wanted
    }
}

fn analysis(ui: &mut egui::Ui, a: &Analysis, file: &Path, cfg: &Config) -> Option<Change> {
    let mut wanted = None;
    let title = match a.kind {
        Kind::Optimize => "Optimize",
        Kind::Game => "Test My Game",
        Kind::Debug => "Debug log",
    };
    card(ui, title, |ui| {
        ui.add(egui::Label::new(RichText::new(&a.verdict).size(17.0).strong().color(color(ui, a.level))).wrap());
        ui.add(egui::Label::new(&a.summary).wrap());
        hint(ui, &name(file));
        if !a.grades.is_empty() {
            ui.add_space(8.0);
            grades(ui, &a.grades, &a.compared);
        }
        if !a.chart.is_empty() {
            ui.add_space(8.0);
            chart(ui, &a.chart);
        }
    });
    if !a.suggestions.is_empty() {
        card(ui, "What to do", |ui| {
            for (i, s) in a.suggestions.iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                ui.add(egui::Label::new(RichText::new(&s.title).strong()).wrap());
                ui.add(egui::Label::new(&s.why).wrap());
                let sure = match s.confidence {
                    Confidence::High => "The figures speak clearly for it.",
                    Confidence::Medium => "Likely to help.",
                    Confidence::Try => "Worth a try.",
                };
                let Some(change) = &s.change else {
                    hint(ui, sure);
                    continue;
                };
                let mut new = cfg.clone();
                change(&mut new);
                let changes = describe(&changed_keys(cfg, &new), cfg, &new);
                if changes.is_empty() {
                    hint(ui, "Your settings are like that already.");
                    continue;
                }
                let list: Vec<_> = changes.iter().map(|c| format!("{}: {} › {}", c.setting, c.from, c.to)).collect();
                hint(ui, &format!("{sure} {}", list.join(", ")));
                if ui.button("Use this").clicked() {
                    wanted = Some(change.clone());
                }
            }
        });
    }
    card(ui, "What was found, and why", |ui| {
        for f in &a.findings {
            let mark = match f.level {
                Level::Good => "√",
                Level::Info => "•",
                Level::Warn => "!",
                Level::Bad => "×",
            };
            ui.add(egui::Label::new(RichText::new(format!("{mark}  {}", f.title)).strong().color(color(ui, f.level))).wrap());
            if !f.reason.is_empty() {
                ui.add(egui::Label::new(&f.reason).wrap());
            }
            if !f.data.is_empty() {
                hint(ui, &format!("Measured: {}", f.data));
            }
            ui.add_space(6.0);
        }
    });
    if !a.table.rows.is_empty() {
        card(ui, "The figures", |ui| {
            egui::ScrollArea::both().max_height(420.0).show(ui, |ui| {
                egui::Grid::new("figures").striped(true).spacing([18.0, 4.0]).show(ui, |ui| {
                    for h in &a.table.head {
                        ui.weak(h);
                    }
                    ui.end_row();
                    for r in &a.table.rows {
                        for (i, cell) in r.iter().enumerate() {
                            if i == 0 {
                                ui.add_sized([240.0, 18.0], egui::Label::new(cell).truncate()).on_hover_text(cell);
                            } else {
                                ui.label(cell);
                            }
                        }
                        ui.end_row();
                    }
                });
            });
        });
    }
    wanted
}

/// The frame rate over time, one line per half of the test.
fn chart(ui: &mut egui::Ui, series: &[(String, Vec<f64>)]) {
    let colors = [color(ui, Level::Info), color(ui, Level::Warn)];
    let all = || series.iter().flat_map(|s| s.1.iter().copied());
    let top = all().fold(1.0, f64::max) * 1.1;
    ui.horizontal_wrapped(|ui| {
        for ((name, _), c) in series.iter().zip(colors) {
            ui.label(RichText::new(format!("— {name}")).small().color(c));
        }
        ui.label(RichText::new(format!("fps in each second, 0 to {top:.0}")).small().weak());
    });
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 110.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
    let longest = series.iter().map(|s| s.1.len()).max().unwrap_or(0).max(2);
    for ((_, values), c) in series.iter().zip(colors) {
        let at = |(i, v): (usize, &f64)| egui::pos2(rect.left() + rect.width() * i as f32 / (longest - 1) as f32, rect.bottom() - rect.height() * (v / top) as f32);
        p.add(egui::Shape::line(values.iter().enumerate().map(at).collect(), Stroke::new(1.8, c)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{Finding, Suggestion, Table};

    #[test]
    fn every_state_of_the_page_can_be_drawn() {
        let ctx = egui::Context::default();
        let result = Analysis {
            kind: Kind::Game,
            level: Level::Warn,
            verdict: "v".into(),
            summary: "s".into(),
            grades: vec![Grade { name: "Quality", score: Some(91.0), words: "w".into(), before: Some(80.0) }, Grade { name: "Performance", score: None, words: "w".into(), before: None }],
            compared: "c".into(),
            game: None,
            table: Table { head: vec!["a".into(), "b".into()], rows: vec![vec!["c".into(), "d".into()]] },
            chart: vec![("x".into(), vec![1.0, 2.0]), ("y".into(), vec![])],
            findings: [Level::Good, Level::Info, Level::Warn, Level::Bad].map(|level| Finding { level, title: "t".into(), data: "d".into(), reason: "r".into() }).into(),
            suggestions: vec![
                Suggestion { title: "a".into(), why: "w".into(), confidence: Confidence::High, change: Some(std::rc::Rc::new(|c| c.fps = 120)) },
                Suggestion { title: "b".into(), why: "w".into(), confidence: Confidence::Try, change: None },
            ],
        };
        for r in [None, Some(Err("e".to_string())), Some(Ok(result))] {
            let mut page = AnalysisPage { file: Some("x.txt".into()), result: r, files: Some(vec!["x.txt".into()]) };
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| assert!(page.show(ui, &Config::default()).is_none()));
            out.textures_delta.clear();
        }
    }
}
