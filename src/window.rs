//! The window: the state of the recorder and all settings. A process of its own; see tray.rs.

use crate::config::{Color, Config, Corner, Hotkey, CONTAINERS};
use crate::options::{entry, Form, Found, Named, Options, Tell};
use crate::{autostart, monitors, runtime, shell, tools, tray};
use eframe::egui::{self, Color32, Margin, RichText};
use libobs_wrapper::capabilities::{ListType, NumberControl, PropertyKind, PropertyMetadata, TextInfoType, TextType};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

mod helper;
mod presets;
mod tour;

/// Internal argument.
pub const ARG: &str = "--window";

const ICON: &[u8] = include_bytes!("../assets/icon64.rgba");
const LABEL: f32 = 190.0;
const FIELD: f32 = 330.0;
/// A setting applies when it hasn't changed for so long.
const SETTLED: Duration = Duration::from_millis(600);

pub fn find() -> Option<HWND> {
    unsafe { FindWindowW(PCWSTR::null(), w!("LuxReplay")) }.ok().filter(|h| !h.is_invalid())
}

pub fn run() {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("LuxReplay")
            .with_inner_size([660.0, 720.0])
            .with_min_inner_size([620.0, 420.0])
            .with_icon(egui::IconData { rgba: ICON.to_vec(), width: 64, height: 64 }),
        ..Default::default()
    };
    let _ = eframe::run_native("LuxReplay", options, Box::new(|cc| {
        cc.egui_ctx.add_plugin(Outside);
        Ok(Box::new(Window::new(&cc.egui_ctx)))
    }));
}

/// Copying, pasting and links, in all windows. egui would need many more packages for them; without those it only copies for
/// itself, and links do nothing.
struct Outside;

impl egui::Plugin for Outside {
    fn debug_name(&self) -> &'static str {
        "outside"
    }

    fn input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        input.events.retain_mut(|e| {
            let egui::Event::Paste(text) = e else { return true };
            *text = shell::copied().unwrap_or_default().replace("\r\n", "\n");
            !text.is_empty()
        });
    }

    fn output_hook(&mut self, _: &egui::Context, output: &mut egui::FullOutput) {
        let commands = &mut output.platform_output.commands;
        commands.retain(|c| {
            let _ = match c {
                egui::OutputCommand::CopyText(text) => shell::copy(text),
                egui::OutputCommand::OpenUrl(to) => shell::browse(&to.url),
                _ => return true,
            };
            false
        });
        // Only with something in egui's own clipboard is there an event to paste.
        commands.push(egui::OutputCommand::CopyText("-".into()));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Replay,
    Video,
    Audio,
    Overlay,
    Presets,
    General,
}

struct Window {
    page: Page,
    cfg: Config,
    saved: Config,
    /// The settings a moment ago, and when they became so.
    latest: (Config, bool, Instant),
    /// Saving these failed.
    failed: Option<(Config, bool)>,
    autostart: bool,
    autostart_saved: bool,
    /// None until OBS is there.
    options: Option<Options>,
    found: Option<Found>,
    forms: HashMap<String, Form>,
    /// What was asked last for an encoder and hasn't been answered.
    asked: HashMap<String, crate::config::Values>,
    /// Encoders that libobs says nothing about.
    no_forms: HashSet<String>,
    presets: presets::State,
    problem: Option<String>,
    installing: Option<Receiver<Result<(), String>>>,
    /// The overlay's tools.
    fetching: Option<Receiver<Result<(), String>>>,
    tools_problem: Option<String>,
    /// Which one: 1 for saving, 2 for the overlay, 3 for pausing.
    choosing_hotkey: Option<u8>,
    tour_step: usize,
}

impl Window {
    fn new(ctx: &egui::Context) -> Window {
        ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = egui::vec2(8.0, 7.0);
            s.spacing.button_padding = egui::vec2(10.0, 5.0);
            s.spacing.interact_size.y = 26.0;
            s.spacing.slider_width = 200.0;
            for (style, size) in [(egui::TextStyle::Body, 14.0), (egui::TextStyle::Button, 14.0), (egui::TextStyle::Small, 12.0), (egui::TextStyle::Heading, 20.0)] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
        });
        let (cfg, autostart) = (Config::load(), autostart::enabled());
        #[allow(unused_mut)]
        let mut page = Page::Replay;
        #[cfg(debug_assertions)] // development aid: the page to open
        if let Ok(p) = std::env::var("LUXREPLAY_PAGE") {
            page = [Page::Replay, Page::Video, Page::Audio, Page::Overlay, Page::Presets, Page::General][p.parse::<usize>().unwrap_or(0) % 6];
        }
        let mut w = Window {
            page,
            saved: cfg.clone(),
            latest: (cfg.clone(), autostart, Instant::now()),
            failed: None,
            cfg,
            autostart,
            autostart_saved: autostart,
            options: None,
            found: None,
            forms: HashMap::new(),
            asked: HashMap::new(),
            no_forms: HashSet::new(),
            presets: Default::default(),
            problem: None,
            installing: None,
            fetching: None,
            tools_problem: None,
            choosing_hotkey: None,
            tour_step: 0,
        };
        #[cfg(debug_assertions)] // and the step of the tour
        if let Ok(n) = std::env::var("LUXREPLAY_TOUR") {
            w.tour_step = n.parse().unwrap_or(0);
        }
        if runtime::ready() {
            w.connect(ctx);
        }
        w
    }

    fn connect(&mut self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.options = Some(Options::new(move || ctx.request_repaint()));
    }

    fn hear(&mut self) {
        let Some(o) = &self.options else { return };
        while let Ok(t) = o.tells.try_recv() {
            match t {
                Tell::Found(f) => {
                    // Until the first choice it is the one that the recorder takes as well.
                    for c in [&mut self.cfg, &mut self.saved] {
                        if c.video_encoder.is_empty() {
                            c.video_encoder = f.best.clone();
                        }
                        for e in [c.video_encoder.clone(), c.audio_encoder.clone()] {
                            c.settings_of(&e);
                        }
                    }
                    self.found = Some(f);
                }
                Tell::Form(encoder, f) => {
                    if self.asked.get(&encoder) == Some(&f.asked) {
                        self.asked.remove(&encoder);
                    }
                    self.forms.insert(encoder, f);
                }
                Tell::NoForm(encoder, e) => {
                    if encoder == self.cfg.video_encoder || encoder == self.cfg.audio_encoder {
                        self.problem = Some(e);
                    }
                    self.no_forms.insert(encoder);
                }
                Tell::Failed(e) => self.problem = Some(e),
            }
        }
    }

    /// Settings apply by themselves, once the user is done with one: not with every step of a slider or every letter,
    /// because recording starts anew for most of them.
    fn apply_changes(&mut self, ctx: &egui::Context) {
        if (&self.latest.0, self.latest.1) != (&self.cfg, self.autostart) {
            self.latest = (self.cfg.clone(), self.autostart, Instant::now());
        }
        let closing = ctx.input(|i| i.viewport().close_requested());
        let busy = ctx.egui_is_using_pointer() || ctx.egui_wants_keyboard_input() || self.latest.2.elapsed() < SETTLED;
        let changed = self.cfg != self.saved || self.autostart != self.autostart_saved;
        let tried = self.failed.as_ref().is_some_and(|f| f.0 == self.cfg && f.1 == self.autostart);
        if changed && !tried && self.clash().is_none() {
            if closing || !busy {
                self.apply();
            } else {
                ctx.request_repaint_after(SETTLED / 4);
            }
        }
    }

    fn apply(&mut self) {
        self.problem = None;
        self.cfg.sanitize();
        let done = self.cfg.save().and_then(|_| if self.autostart != self.autostart_saved { autostart::set(self.autostart) } else { Ok(()) });
        match done {
            Ok(()) => {
                self.failed = None;
                self.saved = self.cfg.clone();
                self.autostart_saved = self.autostart;
                if let Some(t) = tray::running() {
                    tray::order(t, tray::RELOAD);
                }
            }
            Err(e) => {
                self.failed = Some((self.cfg.clone(), self.autostart));
                self.problem = Some(e);
            }
        }
    }

    // ---- pages --------------------------------------------------------------------------------------

    fn replay(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.cfg;
        row(ui, "Replay length", "", |ui| {
            ui.add(egui::Slider::new(&mut c.replay_seconds, 5..=1200).logarithmic(true).custom_formatter(|v, _| length(v as u32)).custom_parser(seconds));
        });
        row(ui, "Most memory to use", "The replay is kept in memory. If it needs more than this, it gets shorter.", |ui| {
            ui.checkbox(&mut c.max_memory_auto, "Automatic");
            if c.max_memory_auto {
                ui.weak(format!("Up to {:.0} GB on this PC", c.memory_mb() as f32 / 1024.0));
            } else {
                ui.add(egui::DragValue::new(&mut c.max_memory_mb).range(64..=65536).speed(16).suffix(" MB"));
            }
        });
        hotkey(ui, "Save hotkey", 1, &mut c.hotkey, &mut self.choosing_hotkey);
        hotkey(ui, "Pause hotkey", 3, &mut c.pause_hotkey, &mut self.choosing_hotkey);
        ui.separator();
        row(ui, "Folder", "", |ui| {
            ui.add(egui::TextEdit::singleline(&mut c.save_dir).desired_width(FIELD - 90.0));
            if ui.button("Browse...").clicked() {
                if let Some(d) = shell::pick_folder(&c.save_dir) {
                    c.save_dir = d;
                }
            }
        });
        row(ui, "File name", "Followed by date and time.", |ui| {
            ui.add(egui::TextEdit::singleline(&mut c.file_prefix).desired_width(160.0));
        });
        row(ui, "Format", "", |ui| {
            for f in CONTAINERS {
                ui.selectable_value(&mut c.container, f.into(), f.to_uppercase());
            }
        });
    }

    fn video(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.cfg;
        let screens = monitors::all();
        let now = monitors::find(&c.monitor);
        row(ui, "Monitor", "", |ui| {
            combo(ui, "monitor", now.as_ref().map_or("None", |m| &m.name), |ui| {
                for m in &screens {
                    if ui.selectable_label(now.as_ref().is_some_and(|n| n.id == m.id), &m.name).clicked() {
                        c.monitor = m.id.clone();
                    }
                }
            });
        });
        row(ui, "Mouse cursor", "", |ui| {
            ui.checkbox(&mut c.cursor, "Record it");
        });
        row(ui, "HDR monitor", "An option of OBS: the monitor is captured as if it were a normal one, instead of converting its HDR picture.", |ui| {
            ui.checkbox(&mut c.force_sdr, "Force SDR");
        });
        row(ui, "Resolution", "", |ui| {
            let full = now.as_ref().map_or(1080, |m| m.size.1);
            let name = |h: u32| if h == 0 { format!("The monitor's ({full}p)") } else { format!("{h}p") };
            combo(ui, "height", &name(c.height), |ui| {
                for h in [0, 2160, 1440, 1080, 900, 720, 540, 480].into_iter().filter(|&h| h < full) {
                    ui.selectable_value(&mut c.height, h, name(h));
                }
            });
        });
        row(ui, "Frame rate", "", |ui| {
            for f in [30, 60, 120] {
                ui.selectable_value(&mut c.fps, f, f.to_string());
            }
            ui.add(egui::DragValue::new(&mut c.fps).range(1..=240).suffix(" fps"));
        });
        row(ui, "Color format", "10-bit needs HEVC or AV1. Without HDR selected, an HDR monitor is converted to normal colors.", |ui| {
            combo(ui, "color", c.color.label(), |ui| {
                for v in Color::ALL {
                    ui.selectable_value(&mut c.color, v, v.label());
                }
            });
        });
        row(ui, "Color range", "", |ui| {
            ui.selectable_value(&mut c.full_range, false, "Limited");
            ui.selectable_value(&mut c.full_range, true, "Full");
        });
        ui.separator();
        self.encoder(ui, true);
    }

    fn audio(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.cfg;
        let none = Vec::new();
        let (speakers, mics) = self.found.as_ref().map_or((&none, &none), |f| (&f.speakers, &f.microphones));
        row(ui, "Desktop sound", "", |ui| {
            ui.checkbox(&mut c.desktop_audio, "Record it");
        });
        if c.desktop_audio {
            device(ui, "speakers", speakers, &mut c.desktop_device);
        }
        row(ui, "Microphone", "", |ui| {
            ui.checkbox(&mut c.mic, "Record it");
        });
        if c.mic {
            device(ui, "microphone", mics, &mut c.mic_device);
            row(ui, "Volume", "In replays only.", |ui| {
                ui.add(egui::Slider::new(&mut c.mic_volume_percent, 0..=400).suffix(" %"));
            });
            if c.desktop_audio {
                row(ui, "Track", "", |ui| {
                    ui.selectable_value(&mut c.mic_own_track, false, "Mixed with desktop sound");
                    ui.selectable_value(&mut c.mic_own_track, true, "Its own");
                });
            }
        }
        ui.separator();
        self.encoder(ui, false);
    }

    fn fetch_tools(&mut self) {
        if self.fetching.is_none() {
            let (tx, rx) = channel();
            self.fetching = Some(rx);
            self.tools_problem = None;
            std::thread::spawn(move || tx.send(tools::install()));
        }
    }

    fn overlay(&mut self, ui: &mut egui::Ui) {
        ui.label("Shows over your game how it runs and what the recording costs. Figures are averages of the last seconds in the game: time in other windows doesn't count, and they start anew when you change the recording settings.");
        ui.add_space(6.0);
        if !tools::ready() {
            ui.label("It measures with PresentMon and LibreHardwareMonitor, two open-source projects. They are downloaded once from their official releases on GitHub (8 MB).");
            ui.horizontal(|ui| {
                if self.fetching.is_some() {
                    ui.spinner();
                    ui.weak("Downloading...");
                    ui.ctx().request_repaint_after(Duration::from_millis(200));
                } else if ui.button("Download").clicked() {
                    self.fetch_tools();
                }
            });
            if let Some(p) = &self.tools_problem {
                ui.colored_label(red(ui), p);
            }
        }
        self.test_button(ui);
        ui.separator();
        let c = &mut self.cfg;
        hotkey(ui, "Show or hide", 2, &mut c.overlay_hotkey, &mut self.choosing_hotkey);
        row(ui, "Average of the last", "For the frame rate and everything else that isn't a low.", |ui| {
            for s in [1, 3, 5, 10] {
                ui.selectable_value(&mut c.overlay_live_seconds, s, format!("{s} s"));
            }
        });
        row(ui, "Lows of the last", "1% and 0.1% lows need many frames. This is also what two settings are compared with.", |ui| {
            for s in [10, 20, 30, 60] {
                ui.selectable_value(&mut c.overlay_seconds, s, format!("{s} s"));
            }
        });
        row(ui, "Corner", "", |ui| {
            for (v, name) in [(Corner::TopLeft, "Top left"), (Corner::TopRight, "Top right"), (Corner::BottomLeft, "Bottom left"), (Corner::BottomRight, "Bottom right")] {
                ui.selectable_value(&mut c.overlay_corner, v, name);
            }
        });
        row(ui, "Besides the frame rate", "", |ui| {
            ui.checkbox(&mut c.overlay_gpu, "Graphics card");
            ui.checkbox(&mut c.overlay_cpu, "Processor, memory");
            ui.checkbox(&mut c.overlay_recording, "Recording");
        });
        row(ui, "Test My Game measures", "Once without and once with recording. Longer is more reliable.", |ui| {
            for s in [15, 30, 60, 120] {
                ui.selectable_value(&mut c.test_seconds, s, format!("{s} s"));
            }
        });
        row(ui, "Micro stutters", "Single frames that take much longer than those before them. The warning appears at the top of the screen and goes away by itself.", |ui| {
            ui.checkbox(&mut c.stutter_warning, "Show a warning");
            ui.add_enabled(c.stutter_warning, egui::Checkbox::new(&mut c.stutter_hidden, "Also while the overlay is hidden"))
                .on_hover_text("From the first time you show the overlay. The measuring goes on until you exit LuxReplay.");
        });
        ui.separator();
        row(ui, "Admin rights", "", |ui| {
            ui.checkbox(&mut c.overlay_admin, "Measure as administrator");
        });
        ui.weak("Windows asks for it when the overlay is first shown. Only the measuring gets these rights, not the recorder. Without them there are no frame rates (unless your account is in the group \"Performance Log Users\") and no CPU temperature.");
        ui.horizontal_wrapped(|ui| {
            ui.weak("CPU temperature and power also need the driver PawnIO:");
            ui.hyperlink("https://pawnio.eu");
        });
        ui.weak("Games in exclusive fullscreen cover the overlay. Use borderless or windowed fullscreen.");
    }

    fn general(&mut self, ui: &mut egui::Ui) {
        row(ui, "Start", "", |ui| {
            ui.checkbox(&mut self.autostart, "Start with Windows");
        });
        row(ui, "", "", |ui| {
            ui.checkbox(&mut self.cfg.start_minimized, "Start minimized, as an icon in the tray");
        });
        row(ui, "Sounds", "", |ui| {
            ui.checkbox(&mut self.cfg.sounds, "Play a sound when a replay was saved");
        });
        row(ui, "Tour", "", |ui| {
            if ui.button("Show the tour again").clicked() {
                self.cfg.tour_seen = false;
            }
        });
        ui.separator();
        ui.weak(format!("LuxReplay {} with OBS {}", env!("CARGO_PKG_VERSION"), runtime::OBS_VERSION));
        ui.weak("Free software under the GNU General Public License, version 3. Recording is done by libobs, the library of OBS Studio. LuxReplay isn't made or endorsed by the OBS project.");
    }

    /// The choice of an encoder, and everything libobs lets one set about it.
    fn encoder(&mut self, ui: &mut egui::Ui, video: bool) {
        let Some(found) = &self.found else {
            if self.problem.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("Asking OBS for the encoders of this PC...");
                });
            }
            return;
        };
        let list = if video { &found.video } else { &found.audio };
        let mut id = if video { self.cfg.video_encoder.clone() } else { self.cfg.audio_encoder.clone() };
        row(ui, if video { "Video encoder" } else { "Audio encoder" }, "", |ui| {
            let name = list.iter().find(|e| e.0 == id).map_or("Not available on this PC", |e| &e.1).to_string();
            combo(ui, "encoder", &name, |ui| {
                for e in list {
                    ui.selectable_value(&mut id, e.0.clone(), &e.1);
                }
            });
        });
        *if video { &mut self.cfg.video_encoder } else { &mut self.cfg.audio_encoder } = id.clone();
        if !list.iter().any(|e| e.0 == id) {
            return;
        }
        let values = self.cfg.settings_of(&id).clone();
        if self.forms.get(&id).is_none_or(|f| f.asked != values) && self.asked.get(&id) != Some(&values) {
            if let Some(o) = &self.options {
                o.ask(&id, &values);
                self.asked.insert(id.clone(), values);
            }
        }
        let Some(form) = self.forms.get(&id) else { return };
        let mut changes = Vec::new();
        ui.push_id(&id, |ui| properties(ui, &form.properties, &form.values, self.cfg.settings_of(&id), &mut changes));
        let now = self.cfg.settings_of(&id);
        for (name, v) in changes {
            now.insert(name, v);
        }
        row(ui, "", "", |ui| {
            if ui.button("Recommended").on_hover_text("The settings LuxReplay starts with: constant quality, good for recordings").clicked() {
                *now = crate::config::for_recording(&id);
            }
        });
    }

    /// Before the first use.
    fn setup(&mut self, ui: &mut egui::Ui) {
        if let Some(done) = self.installing.as_ref().and_then(|r| r.try_recv().ok()) {
            self.installing = None;
            match done {
                Ok(()) => {
                    self.problem = None;
                    self.connect(&ui.ctx().clone());
                    if let Some(t) = tray::running() {
                        tray::order(t, tray::RELOAD);
                    }
                    return;
                }
                Err(e) => self.problem = Some(e),
            }
        }
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.heading("One more thing");
            ui.add_space(8.0);
            ui.label(format!("LuxReplay records with OBS {}. You don't need OBS installed: the parts\nit uses are downloaded once from the official release on GitHub.", runtime::OBS_VERSION));
            ui.add_space(16.0);
            if self.installing.is_some() {
                ui.spinner();
                ui.label(format!("Downloading and unpacking... {} MB", runtime::downloaded() / 1_000_000));
                ui.ctx().request_repaint_after(Duration::from_millis(300));
            } else if ui.add_sized([180.0, 36.0], egui::Button::new("Download")).clicked() {
                let (tx, rx) = channel();
                self.problem = None;
                self.installing = Some(rx);
                std::thread::spawn(move || tx.send(runtime::install()));
            }
            if let Some(p) = &self.problem {
                ui.add_space(12.0);
                ui.colored_label(red(ui), p);
            }
        });
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.hear();
        if self.options.is_none() {
            egui::CentralPanel::default().show(ui, |ui| self.setup(ui));
            return;
        }
        if let Some(done) = self.fetching.as_ref().and_then(|r| r.try_recv().ok()) {
            self.fetching = None;
            self.tools_problem = done.err();
        }
        self.presets_go_on(&ui.ctx().clone());
        let frame = |ui: &egui::Ui| egui::Frame::new().inner_margin(Margin::symmetric(18, 12)).fill(ui.visuals().panel_fill);
        let recorder = tray::running();
        let state = recorder.map_or("LuxReplay isn't running".into(), tray::state);
        let recording = state.starts_with("Recording");

        egui::Panel::top("state").frame(frame(ui)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let color = if recording { Color32::from_rgb(80, 190, 110) } else if state.starts_with("Not") { red(ui) } else { Color32::GRAY };
                let (dot, _) = ui.allocate_exact_size(egui::vec2(12.0, 26.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 5.0, color);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match recorder {
                        Some(r) => {
                            let save = ui.add_enabled(recording, egui::Button::new("Save replay"));
                            tour::mark(ui, "Save replay", save.rect);
                            if save.clicked() {
                                tray::order(r, tray::SAVE);
                            }
                            if ui.button(if state.starts_with("Paused") { "Resume" } else { "Pause" }).clicked() {
                                tray::order(r, tray::PAUSE);
                            }
                        }
                        None => {
                            if ui.button("Start").clicked() {
                                start_recorder();
                            }
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(&state).wrap()));
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (p, name) in [(Page::Replay, "Replay"), (Page::Video, "Video"), (Page::Audio, "Audio"), (Page::Overlay, "Overlay"), (Page::Presets, "Presets"), (Page::General, "General")] {
                    if ui.selectable_value(&mut self.page, p, RichText::new(name).size(15.0)).clicked() {
                        self.choosing_hotkey = None;
                    }
                }
            });
        });

        egui::Panel::bottom("problems").frame(frame(ui)).show(ui, |ui| {
            let clash = self.clash();
            if let Some(p) = self.problem.as_ref().or(clash.as_ref()) {
                ui.colored_label(red(ui), p);
            }
            ui.weak("Changes apply by themselves. Recording starts anew for most of them, with an empty replay.");
        });

        egui::CentralPanel::default().frame(frame(ui)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(self.page as u8).auto_shrink([false, false]).show(ui, |ui| match self.page {
                Page::Replay => self.replay(ui),
                Page::Video => self.video(ui),
                Page::Audio => self.audio(ui),
                Page::Overlay => self.overlay(ui),
                Page::Presets => self.presets(ui),
                Page::General => self.general(ui),
            });
        });
        let ctx = ui.ctx().clone();
        self.dialogs(&ctx);
        self.tour(&ctx);
        self.apply_changes(&ctx);
        // The state comes from another process, which doesn't say when it changes.
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

impl Window {
    /// Settings that can't work together, before they cost a replay.
    fn clash(&self) -> Option<String> {
        self.clash_of(&self.cfg)
    }

    fn clash_of(&self, cfg: &Config) -> Option<String> {
        let f = self.found.as_ref()?;
        let codec = |list: &[(String, String, String)], id: &str| list.iter().find(|e| e.0 == id).map(|e| e.2.clone());
        let (v, a) = (codec(&f.video, &cfg.video_encoder)?, codec(&f.audio, &cfg.audio_encoder)?);
        crate::config::clash(cfg, &v, &a)
    }
}

fn red(ui: &egui::Ui) -> Color32 {
    red_of(ui.ctx())
}

fn red_of(ctx: &egui::Context) -> Color32 {
    if ctx.global_style().visuals.dark_mode { Color32::from_rgb(250, 125, 115) } else { Color32::from_rgb(190, 40, 30) }
}

fn start_recorder() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

fn length(s: u32) -> String {
    if s < 60 { format!("{s} s") } else if s % 60 == 0 { format!("{} min", s / 60) } else { format!("{} min {} s", s / 60, s % 60) }
}

/// "90", "90 s", "2 min", "1 min 30 s" and "1:30".
fn seconds(text: &str) -> Option<f64> {
    if let Some((m, s)) = text.split_once(':') {
        return Some(m.trim().parse::<f64>().ok()? * 60.0 + s.trim().parse::<f64>().ok()?);
    }
    let (minutes, rest) = match text.split_once('m') {
        Some((m, rest)) => (m.trim().parse::<f64>().ok()?, rest.trim_start_matches("in").trim()),
        None => (0.0, text.trim()),
    };
    let rest = rest.trim_end_matches('s').trim();
    Some(minutes * 60.0 + if rest.is_empty() && text.contains('m') { 0.0 } else { rest.parse::<f64>().ok()? })
}

fn row(ui: &mut egui::Ui, label: &str, tip: &str, add: impl FnOnce(&mut egui::Ui)) {
    let r = ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(LABEL, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(LABEL);
            let r = ui.add(egui::Label::new(label).wrap());
            if !tip.is_empty() {
                r.on_hover_text(tip);
                ui.weak("(?)").on_hover_text(tip);
            }
        });
        add(ui);
    });
    tour::mark(ui, label, r.response.rect);
}

fn combo(ui: &mut egui::Ui, id: &str, now: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::ComboBox::from_id_salt(id).selected_text(now).width(FIELD).height(360.0).show_ui(ui, add);
}

fn device(ui: &mut egui::Ui, id: &str, list: &[Named], value: &mut String) {
    row(ui, "Device", "", |ui| {
        let now = list.iter().find(|d| d.0 == *value).map_or(if list.is_empty() { "..." } else { "Not connected" }, |d| &d.1).to_string();
        combo(ui, id, &now, |ui| {
            for d in list {
                ui.selectable_value(value, d.0.clone(), &d.1);
            }
        });
    });
}

/// A button that takes the next combination of keys.
fn hotkey(ui: &mut egui::Ui, label: &str, id: u8, key: &mut Hotkey, choosing: &mut Option<u8>) {
    let this = *choosing == Some(id);
    row(ui, label, "", |ui| {
        let text = if this { "Press the keys... (Esc cancels)".into() } else if key.key == 0 { "None".into() } else { key.label() };
        if ui.add_sized([220.0, 26.0], egui::Button::new(text).selected(this)).clicked() {
            *choosing = if this { None } else { Some(id) };
        }
        if key.key != 0 && ui.button("Clear").clicked() {
            *key = Hotkey::default();
            *choosing = None;
        }
    });
    if this {
        if let Some(k) = Hotkey::pressed() {
            if k.key == 0x1B {
                *choosing = None;
            } else if k.usable() {
                *key = k;
                *choosing = None;
            }
        }
        ui.ctx().request_repaint_after(Duration::from_millis(20));
    }
}

/// One row for each setting, as OBS would show it. `own` is what the user has set, which is ahead of `values` while
/// libobs hasn't answered yet.
fn properties(ui: &mut egui::Ui, list: &[PropertyMetadata], values: &HashMap<String, Value>, own: &crate::config::Values, changes: &mut Vec<(String, Value)>) {
    for p in list.iter().filter(|p| p.visible) {
        let label = p.description.as_deref().unwrap_or(&p.name);
        let tip = p.long_description.as_deref().unwrap_or_default();
        let now = own.get(&p.name).or(values.get(&p.name));
        let mut set = |v: Value| changes.push((p.name.clone(), v));
        if let PropertyKind::Group { properties: inner, .. } = &p.kind {
            ui.add_space(4.0);
            ui.label(RichText::new(label).strong());
            properties(ui, inner, values, own, changes);
            continue;
        }
        if let PropertyKind::Text { text_type: TextType::Info, info_type, .. } = &p.kind {
            let color = if *info_type == TextInfoType::Normal { ui.visuals().weak_text_color() } else { red(ui) };
            ui.colored_label(color, label);
            continue;
        }
        row(ui, label, tip, |ui| {
            ui.add_enabled_ui(p.enabled, |ui| match &p.kind {
                PropertyKind::Bool => {
                    let mut v = now.and_then(Value::as_bool).unwrap_or_default();
                    if ui.checkbox(&mut v, "").changed() {
                        set(v.into());
                    }
                }
                PropertyKind::Integer { min, max, step, suffix, control } => {
                    let mut v = now.and_then(Value::as_i64).unwrap_or_default();
                    let (range, suffix) = (*min as i64..=*max as i64, suffix.as_deref().unwrap_or_default());
                    let r = if *control == NumberControl::Slider {
                        ui.add(egui::Slider::new(&mut v, range).step_by((*step).max(1) as f64).suffix(suffix))
                    } else {
                        ui.add(egui::DragValue::new(&mut v).range(range).speed(((*step).max(1) as f64).max((*max as f64 - *min as f64) / 5000.0).min(50.0)).suffix(suffix))
                    };
                    if r.changed() {
                        set(v.into());
                    }
                }
                PropertyKind::Float { min, max, step, suffix, control } => {
                    let mut v = now.and_then(Value::as_f64).unwrap_or_default();
                    let suffix = suffix.as_deref().unwrap_or_default();
                    let r = if *control == NumberControl::Slider { ui.add(egui::Slider::new(&mut v, *min..=*max).step_by(*step).suffix(suffix)) } else { ui.add(egui::DragValue::new(&mut v).range(*min..=*max).speed(*step).suffix(suffix)) };
                    if r.changed() {
                        set(v.into());
                    }
                }
                PropertyKind::List { list_type, items, .. } => {
                    let entries: Vec<(Value, &str, bool)> = items.iter().filter_map(|i| Some((entry(&i.value)?, i.name.as_str(), i.disabled))).collect();
                    let name = entries.iter().find(|e| Some(&e.0) == now).map(|e| e.1.to_string());
                    let typed = now.and_then(Value::as_str).unwrap_or_default().to_string();
                    let editable = *list_type == ListType::Editable;
                    combo(ui, &p.name, &name.unwrap_or(typed.clone()), |ui| {
                        for (v, name, disabled) in &entries {
                            if ui.add_enabled(!disabled, egui::Button::selectable(Some(v) == now, *name)).clicked() {
                                set(v.clone());
                            }
                        }
                        let mut text = typed;
                        if editable && ui.text_edit_singleline(&mut text).changed() {
                            set(text.into());
                        }
                    });
                }
                PropertyKind::Text { text_type, .. } => {
                    let mut v = now.and_then(Value::as_str).unwrap_or_default().to_string();
                    let field = if *text_type == TextType::Multiline { egui::TextEdit::multiline(&mut v).desired_rows(2) } else { egui::TextEdit::singleline(&mut v) };
                    if ui.add(field.desired_width(FIELD)).changed() {
                        set(v.into());
                    }
                }
                PropertyKind::Path { .. } => {
                    let mut v = now.and_then(Value::as_str).unwrap_or_default().to_string();
                    if ui.add(egui::TextEdit::singleline(&mut v).desired_width(FIELD)).changed() {
                        set(v.into());
                    }
                }
                _ => {
                    ui.weak("Can't be changed here");
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_are_read_as_they_are_written() {
        for s in [5, 59, 60, 90, 120, 1199] {
            assert_eq!(seconds(&length(s)), Some(s as f64), "{}", length(s));
        }
        assert_eq!((seconds("1:30"), seconds("45"), seconds("x")), (Some(90.0), Some(45.0), None));
    }
}
