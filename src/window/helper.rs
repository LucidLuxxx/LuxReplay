//! The small window on top of everything else that leads through asking an AI: give it the file, get the presets, use one.

use super::presets::usable;
use super::*;
use crate::config::downloads;
use crate::{ask, preset};
use std::path::PathBuf;
use std::time::SystemTime;

const TITLE: &str = "LuxReplay: Ask AI";

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Drag,
    Download,
    Choose,
}

pub struct Helper {
    ai: &'static str,
    file: PathBuf,
    step: Step,
    /// Explorer, while the file has to be dragged out of it.
    folder: Option<shell::Pinned>,
    opening: Option<Receiver<Option<shell::Pinned>>>,
    since: SystemTime,
    looked: Instant,
    /// Downloads that were looked into, and the size they had.
    seen: HashMap<PathBuf, u64>,
    /// What `shell::copies` was when the clipboard was last looked at.
    copies: u32,
    /// The message for the AI has been copied.
    again: bool,
    /// The names of the presets that have come.
    added: Vec<String>,
    problem: Option<String>,
}

enum Do {
    Folder,
    Go(Step),
    Again,
    Pick,
    Use(String),
    Close,
}

impl Helper {
    pub fn new(ai: &'static str, file: PathBuf) -> Helper {
        let mut h = Helper {
            ai,
            file,
            step: Step::Drag,
            folder: None,
            opening: None,
            since: SystemTime::now(),
            looked: Instant::now(),
            seen: HashMap::new(),
            copies: shell::copies(),
            again: false,
            added: Vec::new(),
            problem: None,
        };
        // Or the browser would open on top of it.
        h.show_folder(Duration::from_secs(2));
        h
    }

    fn show_folder(&mut self, wait: Duration) {
        self.folder = None;
        let (tx, rx) = channel();
        self.opening = Some(rx);
        let file = self.file.clone();
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            let pinned = shell::reveal(&file).ok().and_then(|_| shell::Pinned::new(ask::FOLDER, TITLE));
            let _ = tx.send(pinned); // (If nobody wants it any more, it is let go.)
        });
    }

    fn add(&mut self, done: Result<(Vec<String>, String), String>) {
        match done {
            Ok((names, _)) => {
                self.problem = None;
                for n in names {
                    if !self.added.contains(&n) {
                        self.added.push(n);
                    }
                }
            }
            Err(e) => self.problem = Some(e),
        }
    }

    /// Presets that have been copied since this began. What else is copied is none of our business.
    fn look_for_copies(&mut self) -> bool {
        let (before, now) = (self.added.len(), shell::copies());
        if now != self.copies {
            let Some(text) = shell::copied() else { return false };
            self.copies = now;
            if text.contains(&format!("\"{}\"", preset::FORMAT)) {
                let wrong = format!("{} made a mistake in these presets, so LuxReplay can't read them. Click \"There is no such box\" to ask again.", self.ai);
                self.add(preset::import(&text, Some(self.ai)).map_err(|_| wrong));
            } else if let Ok(done) = preset::import(&text, Some(self.ai)) {
                self.add(Ok(done));
            }
        }
        self.added.len() > before
    }

    /// Presets that the browser has saved since this began.
    fn look_for_downloads(&mut self) -> bool {
        let before = self.added.len();
        for e in std::fs::read_dir(downloads()).into_iter().flatten().flatten() {
            let (path, Ok(m)) = (e.path(), e.metadata()) else { continue };
            let fits = path.extension().is_some_and(|x| ["lrp", "json", "txt", "zip"].iter().any(|k| x.eq_ignore_ascii_case(k)));
            let new = [m.modified(), m.created()].into_iter().flatten().any(|t| t >= self.since);
            // (Again if it has grown: it may not have been complete.)
            if fits && new && self.seen.insert(path.clone(), m.len()) != Some(m.len()) {
                // Other downloads are none of our business.
                if let Ok(done) = preset::import_file(&path, Some(self.ai)) {
                    self.add(Ok(done));
                }
            }
        }
        self.added.len() > before
    }
}

impl Window {
    pub fn help_with_ai(&mut self, ctx: &egui::Context) {
        let Some(h) = &mut self.presets.helper else { return };
        if let Some(pinned) = h.opening.as_ref().and_then(|r| r.try_recv().ok()) {
            h.opening = None;
            h.folder = pinned;
        }
        if h.looked.elapsed() > Duration::from_secs(1) {
            h.looked = Instant::now();
            if h.look_for_copies() | h.look_for_downloads() {
                self.presets.looked = None;
                if h.step == Step::Drag {
                    h.step = Step::Download;
                    h.folder = None;
                }
            }
        }
        let message = self.presets.message.clone();
        let (list, forms, cfg, busy) = (&self.presets.list, &self.forms, &self.cfg, self.presets.applying.is_some());
        let builder = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([470.0, 370.0])
            .with_resizable(false)
            .with_always_on_top()
            .with_icon(egui::IconData { rgba: ICON.to_vec(), width: 64, height: 64 });
        let what = ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("ask"), builder, |ui, _| {
            let mut what = None;
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                what = Some(Do::Close);
            }
            egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin::same(16)).fill(ui.visuals().panel_fill)).show(ui, |ui| {
                let big = |t: String| RichText::new(t).size(17.0);
                let button = |ui: &mut egui::Ui, text: &str| ui.add_sized([150.0, 36.0], egui::Button::new(RichText::new(text).size(16.0).strong())).clicked();
                let (ai, number) = (h.ai, h.step as u8 + 1);
                let title = match h.step {
                    Step::Drag => format!("Give the file to {ai}"),
                    Step::Download => "Get your presets".into(),
                    Step::Choose => "Choose a preset".into(),
                };
                ui.weak(format!("Step {number} of 3"));
                ui.heading(title);
                ui.add_space(8.0);
                match h.step {
                    Step::Drag => {
                        ui.label(big("1. In the folder below, hold the left mouse button down on \"LuxReplay for AI\".".into()));
                        ui.label(big(format!("2. Drag it onto the {ai} page in your browser and let go.")));
                        ui.label(big("3. Type \"Follow this file\" in the chat and press Enter.".into()));
                        ui.add_space(6.0);
                        ui.weak(format!("Does {ai} want you to sign in? Do that first. This window and the folder stay here."));
                        if h.opening.is_some() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.weak("Opening the folder...");
                            });
                        } else if ui.button("I don't see the folder").clicked() {
                            what = Some(Do::Folder);
                        }
                        ui.add_space(10.0);
                        if button(ui, "I have sent it") {
                            what = Some(Do::Go(Step::Download));
                        }
                    }
                    Step::Download => {
                        ui.label(big(format!("Wait until {ai} has answered. Then click Copy on the box with the presets. LuxReplay finds them by itself.")));
                        ui.weak("No Copy button? Select all the text in the box and press Ctrl+C. Files that you download are found, too.");
                        ui.add_space(6.0);
                        if h.added.is_empty() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Waiting for your presets...");
                            });
                        }
                        for n in &h.added {
                            ui.label(big(format!("Found: {n}")).color(Color32::from_rgb(80, 190, 110)));
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button("There is no such box").on_hover_text("Copies a message that asks the AI for it").clicked() {
                                what = Some(Do::Again);
                            }
                            if ui.button("Choose a file...").on_hover_text("If LuxReplay doesn't find what you have downloaded").clicked() {
                                what = Some(Do::Pick);
                            }
                        });
                        if h.again && h.added.is_empty() {
                            ui.label(format!("Now click into the chat with {ai}, press Ctrl+V and then Enter. It gets a message that asks for the box."));
                        }
                        if let Some(p) = &h.problem {
                            ui.colored_label(red(ui), p);
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if h.added.is_empty() {
                                if ui.button("Back").clicked() {
                                    what = Some(Do::Go(Step::Drag));
                                }
                            } else if button(ui, "Next") {
                                what = Some(Do::Go(Step::Choose));
                            }
                        });
                    }
                    Step::Choose => {
                        egui::ScrollArea::vertical().max_height(190.0).show(ui, |ui| {
                            for (_, p) in list.iter().filter(|p| h.added.contains(&p.1.name)) {
                                ui.horizontal(|ui| {
                                    let active = usable(p, forms).active(cfg);
                                    if ui.add_enabled(!active && !busy, egui::Button::new(if active { "In use" } else { "Use" }).min_size(egui::vec2(70.0, 32.0))).clicked() {
                                        what = Some(Do::Use(p.name.clone()));
                                    }
                                    ui.vertical(|ui| {
                                        ui.strong(&p.name);
                                        ui.weak(if p.description.is_empty() { p.summary() } else { p.description.clone() });
                                    });
                                });
                                ui.add_space(4.0);
                            }
                        });
                        if let Some(Err(e)) = &message {
                            ui.colored_label(red(ui), e);
                        }
                        ui.weak("You can change it any time in LuxReplay under Presets. Test My Game shows what a preset costs in your game. Other AIs give other presets.");
                        ui.add_space(8.0);
                        if button(ui, "Done") {
                            what = Some(Do::Close);
                        }
                    }
                }
            });
            what
        });
        ctx.request_repaint_after(Duration::from_millis(300));
        match what {
            None => {}
            Some(Do::Folder) => h.show_folder(Duration::ZERO),
            Some(Do::Go(step)) => {
                h.step = step;
                h.problem = None;
                if step == Step::Drag { h.show_folder(Duration::ZERO) } else { (h.folder, h.opening) = (None, None) }
            }
            Some(Do::Again) => {
                h.problem = shell::copy(ask::AGAIN).err();
                h.again = h.problem.is_none();
            }
            Some(Do::Pick) => {
                if let Some(f) = shell::pick_file("LuxReplay presets", "*.lrp;*.json;*.txt;*.zip") {
                    let done = preset::import_file(&f, Some(h.ai));
                    h.add(done);
                    self.presets.looked = None;
                }
            }
            Some(Do::Use(name)) => {
                self.presets.message = None;
                self.presets.applying = self.presets.list.iter().find(|p| p.1.name == name).map(|p| p.1.clone());
            }
            Some(Do::Close) => self.presets.helper = None,
        }
    }
}
