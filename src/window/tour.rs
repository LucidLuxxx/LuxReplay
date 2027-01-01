//! The tour for new users. It goes through the real pages, points at one thing after the other, and darkens the rest.

use super::*;

struct Step {
    page: Page,
    /// What it points at: a row by its label, or something else that is given to `mark`.
    at: &'static str,
    title: &'static str,
    text: String,
}

fn steps(cfg: &Config) -> Vec<Step> {
    let keys = |k: &Hotkey, or: &str| if k.key == 0 { or.to_string() } else { format!("press {}", k.label()) };
    let step = |page, at, title, text: String| Step { page, at, title, text };
    vec![
        step(Page::Replay, "", "Welcome to LuxReplay", "LuxReplay keeps the last moments of your game in memory. When something great happens, you press a key and it is saved as a video.\n\nThis short tour shows you what else it can do. It takes about a minute.".into()),
        step(Page::Replay, "Save replay", "Save what just happened", format!("In your game, {}. This saves the last {} as a video.\n\nTo watch it, right-click the LuxReplay icon next to the clock and choose \"Open replay folder\".", keys(&cfg.hotkey, "use the keys you choose on this page"), length(cfg.replay_seconds))),
        step(Page::Replay, "Replay length", "How much is kept", "Drag this to keep more or less of your game. One or two minutes are enough for most people.".into()),
        step(Page::Video, "Video encoder", "The picture", "LuxReplay has already chosen good settings for your PC. You don't have to change anything here.".into()),
        step(Page::Audio, "Microphone", "Your voice", "Your game's sound is recorded already. Tick this if you want your voice in your replays as well.".into()),
        step(Page::Overlay, "Show or hide", "See how your game runs", format!("The overlay shows your FPS and more on top of your game. To show or hide it, {}.\n\nIt isn't in your replays.", keys(&cfg.overlay_hotkey, "choose keys for it here"))),
        step(Page::Overlay, TEST, "What does recording cost?", "Test My Game measures your game without and with recording and shows you the difference. It leads you through it step by step.".into()),
        step(Page::Presets, ASK, "Get settings made for your PC", "An AI such as ChatGPT or Claude can choose settings for your hardware. If you have used Test My Game before, it gets that result, too.\n\nLuxReplay shows you what to do, one step at a time.".into()),
        step(Page::Presets, "Save current settings as", "Keep your settings", "Save them as a preset, for example one for each game. Then you can switch with one click.".into()),
        step(Page::General, "Start", "Never miss a moment", "Tick \"Start with Windows\" and LuxReplay is always ready. You can close this window: LuxReplay keeps running as an icon next to the clock.\n\nThat's all! You can see this tour again on this page.".into()),
    ]
}

pub const TEST: &str = "Test My Game";
pub const ASK: &str = "Ask AI...";

/// What the tour points at right now.
#[derive(Clone, Default)]
struct Target {
    name: &'static str,
    rect: Option<egui::Rect>,
}

fn target() -> egui::Id {
    egui::Id::unique("tour target")
}

/// Says where something is that the tour may point at.
pub fn mark(ui: &egui::Ui, name: &str, rect: egui::Rect) {
    let Some(mut t) = ui.data(|d| d.get_temp::<Target>(target())) else { return };
    if !name.is_empty() && t.name == name {
        if t.rect.is_none() {
            ui.scroll_to_rect(rect, None);
            ui.ctx().request_repaint();
        }
        t.rect = Some(rect.intersect(ui.clip_rect()));
        ui.data_mut(|d| d.insert_temp(target(), t));
    }
}

impl Window {
    /// On the first start, and when it is asked for.
    pub fn tour(&mut self, ctx: &egui::Context) {
        if self.cfg.tour_seen || self.presets.busy() {
            return ctx.data_mut(|d| d.remove::<Target>(target()));
        }
        let mut steps = steps(&self.cfg);
        let count = steps.len();
        let now = steps.swap_remove(self.tour_step.min(count - 1));
        let known = ctx.data(|d| d.get_temp::<Target>(target())).filter(|t| t.name == now.at);
        if known.is_none() {
            self.page = now.page;
            ctx.data_mut(|d| d.insert_temp(target(), Target { name: now.at, rect: None }));
            ctx.request_repaint();
        }
        let all = ctx.content_rect();
        let hole = known.and_then(|t| t.rect).filter(|r| r.is_positive()).map(|r| r.expand(6.0).intersect(all));
        let h = hole.unwrap_or(egui::Rect::from_min_size(all.center(), egui::Vec2::ZERO));
        // Around it, so that it can still be used.
        let around = [
            egui::Rect::from_min_max(all.min, egui::pos2(all.max.x, h.min.y)),
            egui::Rect::from_min_max(egui::pos2(all.min.x, h.max.y), all.max),
            egui::Rect::from_min_max(egui::pos2(all.min.x, h.min.y), egui::pos2(h.min.x, h.max.y)),
            egui::Rect::from_min_max(egui::pos2(h.max.x, h.min.y), egui::pos2(all.max.x, h.max.y)),
        ];
        for (i, r) in around.into_iter().enumerate().filter(|(_, r)| r.is_positive()) {
            egui::Area::new(egui::Id::unique(("tour", i))).order(egui::Order::Foreground).fixed_pos(r.min).constrain(false).show(ctx, |ui| {
                ui.allocate_rect(r, egui::Sense::click_and_drag());
                ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(170));
            });
        }
        if let Some(r) = hole {
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("tour frame")));
            p.rect_stroke(r, 6.0, egui::Stroke::new(2.0, Color32::from_rgb(70, 190, 240)), egui::StrokeKind::Outside);
        }
        // Below it if there is space.
        const SIZE: egui::Vec2 = egui::vec2(430.0, 250.0);
        let (pivot, at) = match hole {
            None => (egui::Align2::CENTER_CENTER, all.center()),
            Some(r) => {
                let x = r.center().x.clamp(all.min.x + SIZE.x / 2.0 + 20.0, (all.max.x - SIZE.x / 2.0 - 20.0).max(all.min.x + SIZE.x / 2.0 + 20.0));
                if r.max.y + SIZE.y < all.max.y { (egui::Align2::CENTER_TOP, egui::pos2(x, r.max.y + 14.0)) } else { (egui::Align2::CENTER_BOTTOM, egui::pos2(x, r.min.y - 14.0)) }
            }
        };
        let (first, last) = (self.tour_step == 0, self.tour_step + 1 >= count);
        let (mut go, mut back, mut end) = (false, false, false);
        // (A new one for each step, as its size differs.)
        egui::Area::new(egui::Id::unique(("tour card", self.tour_step))).order(egui::Order::Tooltip).pivot(pivot).fixed_pos(at).show(ctx, |ui| {
            egui::Frame::window(ui.style()).inner_margin(Margin::same(16)).show(ui, |ui| {
                ui.set_width(SIZE.x - 32.0);
                if !first {
                    ui.weak(format!("{} of {}", self.tour_step, count - 1));
                }
                ui.label(RichText::new(now.title).size(20.0).strong());
                ui.add_space(4.0);
                ui.label(RichText::new(&now.text).size(15.0));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let next = if first { "Show me around" } else if last { "Finish" } else { "Next" };
                    go = ui.add_sized([140.0, 34.0], egui::Button::new(RichText::new(next).size(15.0).strong())).clicked();
                    back = !first && ui.add_sized([80.0, 34.0], egui::Button::new("Back")).clicked();
                    end = !last && ui.add_sized([110.0, 34.0], egui::Button::new("Skip the tour").frame(false)).clicked();
                });
            });
        });
        end |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if end || (go && last) {
            (self.cfg.tour_seen, self.tour_step, self.page) = (true, 0, Page::Replay);
        } else if go {
            self.tour_step += 1;
        } else if back {
            self.tour_step -= 1;
        }
    }
}
