//! The Test My Game page of the Settings window: what to do, step by step.

use super::{News, Running, LENGTHS, SETTLE_OFF, SETTLE_ON};
use crate::config::Config;
use crate::settings::{card, hint, row, warn_color};
use crate::util::fmt_mmss;
use eframe::egui::{self, RichText};
use std::path::PathBuf;

pub struct GamePage {
    seconds: u32,
    running: Option<Running>,
    /// The latest news of the running test.
    news: Option<News>,
    message: String,
}

impl GamePage {
    pub fn new() -> GamePage {
        GamePage { seconds: LENGTHS[0], running: None, news: None, message: String::new() }
    }

    /// The report, once, when a test has just ended well.
    pub fn finished(&mut self) -> Option<PathBuf> {
        let news: Vec<News> = self.running.as_ref()?.news.try_iter().collect();
        for n in news {
            if n.is_last() {
                self.running = None;
                self.news = None;
            }
            match n {
                News::Done(path) => {
                    self.message.clear();
                    return Some(path);
                }
                News::Cancelled => self.message = "The test was cancelled.".into(),
                News::Failed(e) => self.message = format!("The test could not be finished. {e}"),
                other => self.news = Some(other),
            }
        }
        None
    }

    /// `cfg` is what is saved now. True if the user wants to choose a hotkey.
    pub fn show(&mut self, ui: &mut egui::Ui, cfg: &Config) -> bool {
        if !self.message.is_empty() {
            ui.add(egui::Label::new(RichText::new(&self.message).color(warn_color(ui))).wrap());
            ui.add_space(8.0);
        }
        if self.running.is_some() {
            self.guide(ui, cfg);
            return false;
        }
        let mut to_hotkeys = false;
        card(ui, "What does recording cost in your game?", |ui| {
            ui.add(egui::Label::new("You play one of your own games. LuxReplay measures it for a while without recording, then switches recording on and measures it for the same time again. After that you get two grades, one for the quality of your clips and one for how little the game notices, and an analysis with what to change. Change a setting, test again, and see whether the grades get better.").wrap());
            ui.add_space(6.0);
            row(ui, "Each half", "Longer tests are more exact when a lot happens in the game.", |ui| {
                for s in LENGTHS {
                    ui.selectable_value(&mut self.seconds, s, fmt_mmss(s));
                }
                ui.weak(format!("about {} altogether", fmt_mmss(self.total())));
            });
            ui.add_space(8.0);
            let key = &cfg.debug_toggle_hotkey;
            if key.is_empty() {
                ui.colored_label(warn_color(ui), "The test starts with the logging hotkey, and none is set.");
                to_hotkeys = ui.button("Choose a hotkey...").clicked();
                return;
            }
            let sel = ui.visuals().selection;
            let start = egui::Button::new(RichText::new("Test My Game").strong().color(sel.stroke.color)).fill(sel.bg_fill).min_size(egui::vec2(140.0, 34.0));
            if ui.add(start).clicked() {
                let ctx = ui.ctx().clone();
                self.message.clear();
                match Running::start(cfg, self.seconds, move || ctx.request_repaint()) {
                    Ok(r) => self.running = Some(r),
                    Err(e) => self.message = format!("The test could not be started: {e}"),
                }
            }
            hint(ui, "Recording pauses as soon as you press the button, and what is in the replay buffer now is lost. It continues by itself after the test. No clip is saved.");
        });
        card(ui, "Good to know", |ui| {
            hint(ui, "The frame rate comes from a counter in Windows. If a game doesn't let other programs look, the frames are counted at the monitor, so play in full screen or borderless. LuxReplay never touches the game, so protection against cheating has nothing to object to; still, try it offline or in a training mode first if you want to be sure.");
            hint(ui, "The test uses the settings that are saved. Press Apply first if you changed some.");
        });
        to_hotkeys
    }

    fn total(&self) -> u32 {
        2 * self.seconds + SETTLE_OFF + SETTLE_ON
    }

    fn guide(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let measuring = matches!(self.news, Some(News::Measuring(_)));
        card(ui, if measuring { "The test is running" } else { "Ready when you are" }, |ui| {
            match &self.news {
                Some(News::Measuring(t)) => {
                    ui.add(egui::Label::new(RichText::new(t).strong()).wrap());
                    ui.add_space(6.0);
                }
                Some(News::Waiting(why)) if !why.is_empty() => {
                    ui.add(egui::Label::new(RichText::new(why).color(warn_color(ui))).wrap());
                    ui.add_space(6.0);
                }
                _ => {}
            }
            let key = &cfg.debug_toggle_hotkey;
            let half = fmt_mmss(self.seconds);
            let steps = [
                "Recording is paused now.".to_string(),
                "Open your game and go where you normally play. The game has to be in front.".to_string(),
                format!("Press {key} when you're ready. A sound tells you that the test has begun."),
                format!("Play for {half}. Move around the same way all the time: one place, one round, again and again. The more alike both halves are, the more exact the result."),
                format!("At the second sound recording switches on by itself. Keep doing the same for another {half}."),
                "A different, last sound: done. Come back here for the analysis.".to_string(),
            ];
            for (i, s) in steps.iter().enumerate() {
                ui.add(egui::Label::new(format!("{}.  {s}", i + 1)).wrap());
            }
            ui.add_space(4.0);
            hint(ui, &format!("Press {key} again in the game to cancel. Leave this window open; it may be minimized."));
            ui.add_space(6.0);
            if ui.button("Cancel").clicked() {
                self.running = None;
                self.news = None;
                self.message = "The test was cancelled.".into();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_of_the_page_can_be_drawn() {
        let ctx = egui::Context::default();
        let mut page = GamePage::new();
        for key in ["", "F8"] {
            let cfg = Config { debug_toggle_hotkey: key.into(), ..Config::default() };
            for news in [None, Some(News::Waiting("w".into())), Some(News::Measuring("m".into()))] {
                page.message = "m".into();
                page.news = news;
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    assert!(!page.show(ui, &cfg));
                    page.guide(ui, &cfg);
                });
                out.textures_delta.clear();
            }
        }
        assert!(page.finished().is_none());
    }
}
