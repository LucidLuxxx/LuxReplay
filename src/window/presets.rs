//! The page Presets, with Ask AI, and the guide to Test My Game.

use super::*;
use crate::hardware::{self, Parts};
use crate::overlay::{Report, Status};
use crate::preset::{self, Preset};
use crate::{ask, shell};
use std::path::PathBuf;

/// Files may change without this window.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

#[derive(Clone, PartialEq)]
enum Guide {
    Start,
    /// The measuring tools are on their way.
    Download,
    Test(Status),
    /// The result was seen: an AI could make something of it.
    AskAi,
}

#[derive(Default)]
pub struct State {
    pub(super) list: Vec<(PathBuf, Preset)>,
    pub(super) looked: Option<Instant>,
    /// Name of a new one.
    name: String,
    /// Chosen, but libobs has to say first what its encoder takes.
    pub(super) applying: Option<Preset>,
    pub(super) message: Option<Result<String, String>>,
    choosing_ai: bool,
    /// Which one is to be opened, once the file is complete.
    asking: Option<usize>,
    /// What to do with the AI, step by step.
    pub(super) helper: Option<super::helper::Helper>,
    pc: Option<Parts>,
    scanning: Option<Receiver<Parts>>,
    /// The guide to Test My Game.
    guide: Option<Guide>,
    report: Option<Report>,
}

/// As far as libobs has said what the encoders take, without what they don't.
pub(super) fn usable(p: &Preset, forms: &HashMap<String, Form>) -> Preset {
    let mut p = p.clone();
    for (e, given) in &mut p.encoder_settings {
        if let Some(f) = forms.get(e) {
            *given = preset::check(&f.properties, given).0;
        }
    }
    p
}

impl State {
    pub fn new() -> State {
        // (The window may have been closed during the test.)
        State { guide: Status::unseen().then_some(Guide::Test(Status::Done)), ..Default::default() }
    }

    /// Something else is in front of the pages.
    pub fn busy(&self) -> bool {
        self.choosing_ai || self.guide.is_some() || self.helper.is_some()
    }
}

impl Window {
    /// Before each drawing, whatever page is shown.
    pub fn presets_go_on(&mut self, ctx: &egui::Context) {
        if self.presets.looked.is_none_or(|l| l.elapsed() > LOOK_AGAIN) {
            self.presets.looked = Some(Instant::now());
            self.presets.list = preset::all();
            self.presets.report = Report::load();
            if let Some(said) = preset::opened() {
                self.page = Page::Presets;
                self.presets.message = Some(said);
            }
        }
        if let Some(pc) = self.presets.scanning.as_ref().and_then(|r| r.try_recv().ok()) {
            self.presets.scanning = None;
            self.presets.pc = Some(pc);
        }
        if let Some(p) = self.presets.applying.take() {
            match self.apply_preset(&p) {
                Some(done) => self.presets.message = Some(done),
                None => self.presets.applying = Some(p),
            }
        }
        if let Some(site) = self.presets.asking {
            if let Some(done) = self.ask_ai(site) {
                self.presets.asking = None;
                self.presets.choosing_ai = false;
                self.presets.message = done.err().map(Err);
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn scan(&mut self, ctx: &egui::Context) {
        if self.presets.pc.is_none() && self.presets.scanning.is_none() {
            let (tx, rx) = channel();
            self.presets.scanning = Some(rx);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(hardware::scan());
                ctx.request_repaint();
            });
        }
    }

    /// Whether libobs has said what an encoder takes, or that it can't. It is asked if necessary.
    fn form_known(&mut self, encoder: &str) -> bool {
        if self.forms.contains_key(encoder) || self.no_forms.contains(encoder) {
            return true;
        }
        if let (None, Some(o)) = (self.asked.get(encoder), &self.options) {
            let values = crate::config::for_recording(encoder);
            o.ask(encoder, &values);
            self.asked.insert(encoder.into(), values);
        }
        false
    }

    /// None as long as something is missing.
    fn apply_preset(&mut self, p: &Preset) -> Option<Result<String, String>> {
        let refuse = |why: &str| Some(Err(format!("The preset \"{}\" can't be used: {why}", p.name)));
        let target = p.onto(&self.cfg).0;
        let found = self.found.as_ref()?;
        for (e, list) in [(&target.video_encoder, &found.video), (&target.audio_encoder, &found.audio)] {
            if !list.iter().any(|l| l.0 == *e) {
                return refuse(&format!("this PC has no encoder {e}."));
            }
        }
        let mut checked = p.clone();
        let mut left_out = Vec::new();
        for e in [&target.video_encoder, &target.audio_encoder] {
            let Some(given) = checked.encoder_settings.get_mut(e) else { continue };
            if !self.form_known(e) {
                return None;
            }
            let Some(f) = self.forms.get(e) else { return refuse(&format!("OBS says nothing about the encoder {e}.")) };
            let own = crate::config::for_recording(e);
            let (good, wrong) = preset::check(&f.properties, given);
            // (What LuxReplay sets by itself isn't the preset's fault.)
            left_out.extend(wrong.into_iter().filter(|w| !own.iter().any(|(k, v)| *w == format!("{k} = {v}"))));
            *given = good;
        }
        let (new, wrong) = checked.onto(&self.cfg);
        left_out.extend(wrong);
        if let Some(why) = self.clash_of(&new) {
            return refuse(&why);
        }
        self.cfg = new;
        Some(Ok(format!("Using the preset \"{}\".{}", p.name, preset::omitted(&left_out))))
    }

    /// Writes the file, opens the AI, and shows what to do. None as long as something is missing.
    fn ask_ai(&mut self, site: usize) -> Option<Result<(), String>> {
        let found = self.found.as_ref()?;
        let encoders: Vec<String> = found.video.iter().chain(&found.audio).map(|e| e.0.clone()).collect();
        // (All of them, so that they are asked for at once.)
        let missing = encoders.iter().filter(|e| !self.form_known(e)).count();
        let pc = self.presets.pc.as_ref().filter(|_| missing == 0)?;
        let text = ask::text(pc, &self.cfg, self.found.as_ref()?, &self.forms, Report::load().as_ref());
        Some(ask::save(&text).and_then(|file| {
            shell::browse(ask::SITES[site].1)?;
            self.presets.helper = Some(super::helper::Helper::new(ask::SITES[site].0, file));
            Ok(())
        }))
    }

    pub fn presets(&mut self, ui: &mut egui::Ui) {
        self.scan(&ui.ctx().clone());
        ui.label("A preset keeps the recording settings: encoder, quality, resolution, frame rate, format and replay length. Your hotkeys, folders, devices and the overlay stay as they are.");
        ui.add_space(6.0);
        if self.presets.applying.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak("Checking the preset...");
            });
        }
        match &self.presets.message {
            Some(Ok(m)) => drop(ui.label(RichText::new(m).strong())),
            Some(Err(m)) => drop(ui.colored_label(red(ui), m)),
            None => {}
        }
        let cfg = self.cfg.clone();
        let s = &mut self.presets;
        let name = s.name.trim().to_string();
        let exists = !name.is_empty() && preset::path_of(&name).exists();
        row(ui, "Save current settings as", "", |ui| {
            ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(200.0).char_limit(60).hint_text("Name"));
            if ui.add_enabled(!name.is_empty() && !cfg.video_encoder.is_empty(), egui::Button::new(if exists { "Replace" } else { "Save" })).clicked() {
                let description = s.list.iter().find(|p| exists && p.0 == preset::path_of(&name)).map_or(String::new(), |p| p.1.description.clone());
                s.message = Some(preset::save(&Preset::of(&cfg, &name, &description)).map(|_| format!("Saved the preset \"{name}\".")));
                s.name.clear();
                s.looked = None;
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Import...").on_hover_text("A preset that you have downloaded").clicked() {
                if let Some(f) = shell::pick_file("LuxReplay presets", "*.lrp;*.json;*.txt;*.zip") {
                    s.message = Some(preset::import_file(&f, None).map(|i| i.1));
                    s.looked = None;
                }
            }
            if ui.button("Add copied preset").on_hover_text("If the AI shows a preset as text instead of a file: copy it there, then click here").clicked() {
                s.message = Some(preset::import(&shell::copied().unwrap_or_default(), None).map(|i| i.1));
                s.looked = None;
            }
            if ui.button("Open folder").clicked() {
                let _ = std::fs::create_dir_all(preset::folder());
                let _ = std::process::Command::new("explorer.exe").arg(preset::folder()).spawn();
            }
        });
        ui.separator();
        if s.list.is_empty() {
            ui.weak("No presets yet.");
        }
        for (file, p) in s.list.clone() {
            ui.push_id(&file, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Delete").on_hover_text("Into the recycle bin").clicked() {
                            s.message = shell::recycle(&file).err().map(Err);
                            s.looked = None;
                        }
                        if ui.button("Export...").on_hover_text("Save it as a file to share with others").clicked() {
                            if let Some(to) = shell::pick_new_file(&preset::file_name(&p.name), "LuxReplay presets", preset::ENDING) {
                                s.message = Some(preset::export(&p, &to).and_then(|_| shell::reveal(&to)).map(|_| {
                                    format!("Exported \"{}\". Send this file to others. They add it in LuxReplay under Presets > Import.", p.name)
                                }));
                            }
                        }
                        let active = usable(&p, &self.forms).active(&cfg);
                        if ui.add_enabled(!active, egui::Button::new(if active { "In use" } else { "Use" })).clicked() {
                            s.applying = Some(p.clone());
                            s.message = None;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(RichText::new(&p.name).strong()).truncate()));
                    });
                });
                ui.weak(p.summary());
                if !p.description.is_empty() {
                    ui.weak(&p.description);
                }
                ui.add_space(4.0);
            });
        }
        ui.separator();
        ui.label(RichText::new("Ask AI").strong());
        ui.label("Get presets made for your PC by an AI such as ChatGPT or Claude. LuxReplay writes a file with your hardware, your recording settings, your last game test and the question, and you upload it.");
        let ask = ui.button(tour::ASK);
        tour::mark(ui, tour::ASK, ask.rect);
        if ask.clicked() {
            s.choosing_ai = true;
        }
        ui.separator();
        ui.label(RichText::new("Your PC").strong());
        match &s.pc {
            None => drop(ui.spinner()),
            Some(pc) => {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.spacing_mut().interact_size.y = 18.0;
                for (what, all) in pc {
                    for (i, one) in all.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(egui::vec2(120.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_min_width(120.0);
                                ui.weak(if i == 0 { *what } else { "" });
                            });
                            ui.add(egui::Label::new(one).wrap());
                        });
                    }
                }
            }
        }
    }

    /// Windows in front of the page.
    pub fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(g) = self.presets.guide.clone() {
            self.test_guide(ctx, g);
        }
        if self.presets.choosing_ai {
            let s = &mut self.presets;
            let r = egui::Modal::new(egui::Id::unique("ask")).show(ctx, |ui| {
                ui.set_width(430.0);
                ui.heading("Ask AI");
                ui.label(RichText::new("Which AI do you want to ask? It opens in your browser, and LuxReplay shows you what to do step by step.").size(15.0));
                ui.add_space(4.0);
                ui.label("Every AI gives different presets, and none of them is the one right answer. You can ask several and compare their presets with Test My Game.");
                ui.add_space(4.0);
                ui.weak("The file is plain text and holds no names, folders or hotkeys. If you have tested a game, its file name is in it. LuxReplay uploads nothing itself.");
                ui.add_space(8.0);
                if s.asking.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak("Collecting what your encoders can do...");
                    });
                } else {
                    egui::Grid::new("sites").show(ui, |ui| {
                        for (i, (name, _)) in ask::SITES.iter().enumerate() {
                            if ui.add_sized([132.0, 32.0], egui::Button::new(*name)).clicked() {
                                s.asking = Some(i);
                            }
                            if i % 3 == 2 {
                                ui.end_row();
                            }
                        }
                    });
                }
                ui.add_space(8.0);
                ui.button("Cancel").clicked()
            });
            if r.inner || r.should_close() {
                (s.choosing_ai, s.asking) = (false, None);
            }
        }
        self.help_with_ai(ctx);
    }

    /// On the page Overlay.
    pub fn test_button(&mut self, ui: &mut egui::Ui) {
        let why_not = tray::running().is_none().then_some("LuxReplay isn't running.");
        ui.horizontal(|ui| {
            let test = ui.add_enabled(why_not.is_none(), egui::Button::new(RichText::new(tour::TEST).strong()));
            tour::mark(ui, tour::TEST, test.rect);
            if test.clicked() {
                self.presets.guide = Some(Guide::Start);
            }
            ui.weak(why_not.unwrap_or("Compares how your game runs without and with recording."));
        });
        if let Some(r) = &self.presets.report {
            ui.weak(format!("Last test: {}, {}. {}", r.game, r.when, r.verdict()));
        }
    }

    fn start_test(&mut self) {
        self.presets.guide = Some(if tools::ready() {
            Status::Waiting.save();
            if let Some(t) = tray::running() {
                tray::let_forward(t); // or Windows' question would only blink in the taskbar
                tray::order(t, tray::TEST);
            }
            Guide::Test(Status::Waiting)
        } else {
            self.fetch_tools();
            Guide::Download
        });
    }

    fn test_guide(&mut self, ctx: &egui::Context, mut guide: Guide) {
        if guide == Guide::Download && tools::ready() && self.fetching.is_none() {
            return self.start_test();
        }
        if let Guide::Test(s) = &mut guide {
            *s = Status::load().unwrap_or(Status::Waiting);
        }
        let seconds = self.cfg.test_seconds;
        let problem = self.tools_problem.clone().filter(|_| self.fetching.is_none());
        let report = Report::load().filter(|_| guide == Guide::Test(Status::Done));
        let (good, bad) = (Color32::from_rgb(80, 190, 110), red_of(ctx));
        let big = |t: String| RichText::new(t).size(17.0).strong();
        let (mut start, mut close, mut cancel, mut ask) = (false, false, false, false);
        egui::Modal::new(egui::Id::unique("test")).show(ctx, |ui| {
            ui.set_width(470.0);
            ui.heading(if guide == Guide::AskAi { "What's next?" } else { "Test My Game" });
            ui.add_space(6.0);
            let waiting = |ui: &mut egui::Ui, text: &str| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(big(text.into()));
                });
            };
            let (mut go, mut leave) = (None, "Cancel");
            match &guide {
                Guide::Start => {
                    ui.label(format!("Find out what recording costs in your game. It takes about {} seconds.", 2 * seconds + 15));
                    ui.add_space(6.0);
                    for (n, step) in [
                        "Click Start. If Windows asks for permission, choose Yes.",
                        "Open your game and go where you can move around, not a menu or lobby.",
                        "When you are ready, press the key that the message at the top of your game shows.",
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.horizontal(|ui| {
                            ui.label(big(format!("{}.", n + 1)));
                            ui.add(egui::Label::new(RichText::new(*step).size(15.0)).wrap());
                        });
                    }
                    ui.add_space(6.0);
                    ui.weak("You don't need to open the overlay. The test empties your current replay, so save it first if you want to keep it.");
                    go = Some("Start");
                }
                Guide::Download => match &problem {
                    Some(p) => {
                        ui.colored_label(bad, p);
                        go = Some("Try again");
                    }
                    None => waiting(ui, "Downloading the measuring tools (8 MB)..."),
                },
                Guide::Test(Status::Waiting) => {
                    waiting(ui, "Getting ready...");
                    ui.label("If Windows asks for permission, choose Yes.");
                }
                Guide::Test(Status::Ready(key)) => {
                    ui.label(big("Ready. Now go to your game.".into()).color(good));
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("Go where you can move around, not a menu or lobby. Press {key} when you are ready.")).size(15.0));
                    ui.weak("No message in your game? Set the game to borderless or windowed fullscreen in its video settings.");
                }
                Guide::Test(Status::Running) => {
                    waiting(ui, "The test is running in your game.");
                    ui.label("When it is done, close your game and come back here. Your result will be waiting.");
                }
                Guide::Test(Status::Done) => {
                    if let Some(r) = &report {
                        ui.label(RichText::new(r.verdict()).size(15.0).strong());
                        ui.add_space(6.0);
                        egui::Grid::new("result").striped(true).spacing([28.0, 5.0]).show(ui, |ui| {
                            for line in r.table() {
                                line.iter().for_each(|cell| drop(ui.label(cell)));
                                ui.end_row();
                            }
                        });
                    }
                    (go, leave) = (Some("Test again"), "Continue");
                }
                Guide::AskAi => {
                    ui.label(big("Get settings made for your PC".into()));
                    ui.add_space(4.0);
                    ui.label(RichText::new("An AI such as ChatGPT or Claude can look at your test result and your hardware, and suggest recording settings that fit your PC. LuxReplay shows you what to do, one step at a time.").size(15.0));
                    ui.add_space(4.0);
                    ui.weak("You can also do this later, on the Presets page.");
                    leave = "Not now";
                }
                Guide::Test(Status::Failed(why)) => {
                    ui.label(RichText::new(why).size(15.0).color(bad));
                    (go, leave) = (Some("Try again"), "Close");
                }
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                // The way on comes first.
                let done = guide == Guide::Test(Status::Done);
                let mut left = done && ui.add_sized([120.0, 34.0], egui::Button::new(big(leave.into()))).clicked();
                if let Some(text) = go {
                    let text = if done { text.into() } else { big(text.into()) };
                    start = ui.add_sized([120.0, 34.0], egui::Button::new(text)).clicked();
                }
                if guide == Guide::AskAi {
                    ask = ui.add_sized([120.0, 34.0], egui::Button::new(big("Ask AI".into()))).clicked();
                }
                left |= !done && ui.add_sized([90.0, 34.0], egui::Button::new(leave)).clicked();
                (close, cancel) = (left, left && matches!(guide, Guide::Test(Status::Waiting | Status::Ready(_) | Status::Running)));
            });
        });
        ctx.request_repaint_after(Duration::from_millis(300));
        if cancel {
            if let Some(t) = tray::running() {
                tray::order(t, tray::CANCEL_TEST);
            }
        }
        if start {
            self.start_test();
        } else if ask {
            (self.presets.guide, self.presets.choosing_ai, self.page) = (None, true, Page::Presets);
        } else if close && guide == Guide::Test(Status::Done) {
            Status::forget();
            self.presets.guide = Some(Guide::AskAi);
        } else {
            self.presets.guide = (!close).then_some(guide);
        }
    }
}
