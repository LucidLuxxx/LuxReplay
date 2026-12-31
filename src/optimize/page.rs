//! The Optimize page of the Settings window: a few questions, then the result next to what the user
//! has now.

use super::plan::{merge, Answers, Outcome, Priority, SizeLimit};
use super::{Reply, Running};
use crate::config::{Config, MAX_SECONDS, MIN_SECONDS};
use crate::debug::checks::{changed_keys, describe};
use crate::debug::terminal::{open_website, show_file, CHATGPT, CLAUDE, PRIVACY_HINT, UPLOAD_HINT};
use crate::encopts::fields;
use crate::settings::{card, hint, row, warn_color};
use crate::util::fmt_mmss;
use eframe::egui::{self, RichText};
use std::path::PathBuf;

pub struct OptimizePage {
    answers: Answers,
    limited: bool,
    limit: SizeLimit,
    running: Option<Running>,
    outcome: Option<Outcome>,
    /// The recommendation was saved.
    used: bool,
    message: String,
    /// The file with all measurements of the last test.
    report: Option<PathBuf>,
}

impl OptimizePage {
    pub fn new(cfg: &Config) -> OptimizePage {
        OptimizePage {
            answers: Answers::default(),
            limited: false,
            limit: SizeLimit { mb: 200, seconds: cfg.replay_seconds },
            running: None,
            outcome: None,
            used: false,
            message: String::new(),
            report: None,
        }
    }

    /// True once, when a test has just ended.
    pub fn finished(&mut self) -> bool {
        let Some(Reply { problem, report, outcome }) = self.running.as_ref().and_then(|r| r.reply()) else { return false };
        self.running = None;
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

    /// `cfg` is what is saved now. Returns the settings to save when the user accepts the result.
    pub fn show(&mut self, ui: &mut egui::Ui, cfg: &Config) -> Option<Config> {
        if !self.message.is_empty() {
            ui.colored_label(warn_color(ui), &self.message);
            if self.running.is_none() {
                self.report_card(ui);
            }
            ui.add_space(8.0);
        }
        if self.running.is_some() {
            card(ui, "Testing your PC", |ui| {
                // (No spinner: drawing it would take part in the test.)
                ui.label("The test is running in full screen. Press Esc there to cancel.");
                ui.add_space(6.0);
                if ui.button("Cancel").clicked() {
                    self.running = None;
                    self.message = "The test was cancelled. Nothing was changed.".into();
                }
            });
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
            row(ui, "If it's too much", "What to give up first when your PC can't do both.", |ui| {
                ui.selectable_value(&mut a.prefer_smooth, true, "Keep it smooth");
                ui.selectable_value(&mut a.prefer_smooth, false, "Keep it sharp");
            });
            row(ui, "Sharing", "H.264 plays everywhere. HEVC and AV1 look better at the same size, but some\napps, websites and older devices can't play them.", |ui| {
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
            ui.add(egui::Label::new("A mini game plays by itself in full screen for about three to six minutes, while LuxReplay records it with different settings and measures what that costs. You don't have to do anything.").wrap());
            ui.add_space(4.0);
            hint(ui, "Close your games first, and leave the PC alone meanwhile. The picture moves fast and flashes. Recording pauses during the test, and what is in the replay buffer now is lost. Only resolution, frame rate, video encoder settings and GPU priority are optimized; everything else, such as hotkeys, folders and sound, stays as it is. You see the result before anything changes.");
            ui.add_space(8.0);
            let sel = ui.visuals().selection;
            let start = egui::Button::new(RichText::new("Test my PC").strong().color(sel.stroke.color)).fill(sel.bg_fill).min_size(egui::vec2(140.0, 34.0));
            if ui.add(start).clicked() {
                self.answers.size_limit = self.limited.then_some(self.limit);
                let ctx = ui.ctx().clone();
                match Running::start(cfg, &self.answers, move || ctx.request_repaint()) {
                    Ok(r) => {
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
        let mut new = cfg.clone();
        merge(&mut new, &o.config);
        let mut accepted = None;
        let mut again = false;
        card(ui, if self.used { "These settings are in use" } else { "Recommended for this PC" }, |ui| {
            if let Some(c) = &o.caution {
                ui.add(egui::Label::new(RichText::new(c).color(warn_color(ui))).wrap());
                ui.add_space(4.0);
            }
            ui.label(RichText::new(format!("{}, {} fps, {}", new.resolution.label(), new.fps, new.video_encoder.label())).size(16.0).strong());
            ui.add_space(4.0);
            let cost = |v: f64| if v < 1.0 { "less than 1%".to_string() } else { format!("{v:.0}%") };
            let mut lines = vec![match o.cost_before {
                Some(b) => format!("Games lose about {} of their fps in the test ({} with your settings before).", cost(o.cost_after), cost(b)),
                None => format!("Games lose about {} of their fps in the test.", cost(o.cost_after)),
            }];
            lines.extend(o.after.encoder.map(|e| format!("The graphics card's video encoder is {e:.0}% busy.")));
            lines.extend(o.clip_mb.map(|mb| format!("A clip of {} is at most about {mb} MB{}, less when little moves.", fmt_mmss(o.clip_seconds), o.busy_clip_mb.map_or(String::new(), |b| format!(", and {b} MB with action like in the test")))));
            if crate::config::load_paused() {
                lines.push("Recording was paused before the test and is paused again now. Resume it with your hotkey or in the tray menu.".into());
            }
            for l in lines {
                ui.add(egui::Label::new(l).wrap());
            }
            ui.add_space(8.0);
            if !self.used {
                let keys = visible_changes(cfg, &new);
                if keys.is_empty() {
                    ui.label("Your settings are already the best ones for this PC. Nothing needs to change.");
                } else {
                    egui::Grid::new("changes").num_columns(3).spacing([18.0, 4.0]).show(ui, |ui| {
                        for c in ["Setting", "Now", "Recommended"] {
                            ui.weak(c);
                        }
                        ui.end_row();
                        for c in describe(&keys, cfg, &new) {
                            ui.label(c.setting);
                            ui.weak(c.from);
                            ui.label(RichText::new(c.to).strong());
                            ui.end_row();
                        }
                    });
                }
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if !self.used && new != *cfg {
                    let sel = ui.visuals().selection;
                    if ui.add(egui::Button::new(RichText::new("Use these settings").strong().color(sel.stroke.color)).fill(sel.bg_fill)).clicked() {
                        accepted = Some(new.clone());
                    }
                }
                again = ui.button(if self.used { "Back" } else { "Discard" }).clicked();
            });
        });
        card(ui, "Why", |ui| {
            for r in &o.reasons {
                ui.add(egui::Label::new(format!("•  {r}")).wrap());
            }
            ui.add_space(4.0);
            egui::CollapsingHeader::new("What was tried").show(ui, |ui| {
                for s in &o.steps {
                    let what = RichText::new(format!("{}  {}", if s.ok { "✔" } else { "✖" }, s.what));
                    ui.add(egui::Label::new(if s.ok { what } else { what.color(warn_color(ui)) }).wrap());
                    hint(ui, &s.result);
                }
            });
        });
        self.report_card(ui);
        if again {
            self.outcome = None;
        }
        self.used |= accepted.is_some();
        accepted
    }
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
    use crate::encopts::{EncoderSettings, VideoEncoderKind};

    #[test]
    fn only_changes_that_matter_are_listed() {
        let old = Config::default();
        assert!(visible_changes(&old, &old).is_empty());
        let new = Config { cqp: 30, bitrate_kbps: 1000, max_bitrate_kbps: 9000, fps: 120, ..old.clone() };
        assert_eq!(visible_changes(&old, &new).len(), 2, "constant QP and bitrate don't exist with this rate control");
    }

    #[test]
    fn every_state_of_the_page_can_be_drawn() {
        let cfg = Config::default();
        let mut config = Config { fps: 120, ..cfg.clone() };
        config.set_encoder_settings(EncoderSettings::defaults(VideoEncoderKind::NvencHevc));
        let step = super::super::plan::Step { what: "a".into(), result: "b".into(), ok: false };
        let outcome = Outcome {
            caution: Some("c".into()),
            reasons: vec!["r".into()],
            clip_mb: Some(5),
            clip_seconds: 60,
            busy_clip_mb: Some(4),
            game_fps: 100.0,
            cost_before: Some(3.0),
            cost_after: 0.2,
            after: Default::default(),
            steps: vec![step],
            config,
        };
        let ctx = egui::Context::default();
        let mut page = OptimizePage::new(&cfg);
        page.report = Some("report.txt".into());
        page.message = "m".into();
        for o in [None, Some(outcome)] {
            page.outcome = o;
            for used in [false, true] {
                page.used = used;
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| assert!(page.show(ui, &cfg).is_none()));
                out.textures_delta.clear();
            }
        }
    }
}
