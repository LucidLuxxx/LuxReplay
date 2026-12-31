//! The settings window (egui), based on the layout of the rust-template repository. Opened on demand
//! in its own process, closed = fully gone. It follows Windows' light/dark setting and only offers
//! what works on this PC (see system.rs).

use crate::advice::{self, Pc, Topic};
use crate::analysis::{page::AnalysisPage, Change};
use crate::app;
use crate::capture::{monitor_entries, MonitorEntry};
use crate::config::*;
use crate::encopts::*;
use crate::debug::link;
use crate::gametest::page::GamePage;
use crate::hotkey;
use crate::optimize::page::OptimizePage;
use crate::optimize::plan::merge;
use crate::system::{self, EncoderCaps};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use std::sync::mpsc::{channel, Receiver};

const TITLE: &str = "LuxReplay - Settings";

/// Where to begin, as an argument next to --settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Start {
    Optimize,
    GameTest,
    Analysis,
}

impl Start {
    pub const ALL: [Start; 3] = [Start::Optimize, Start::GameTest, Start::Analysis];

    pub fn arg(self) -> &'static str {
        match self {
            Start::Optimize => "optimize",
            Start::GameTest => "test-my-game",
            Start::Analysis => "analysis",
        }
    }

    fn page(self) -> Page {
        match self {
            Start::Optimize => Page::Optimize,
            Start::GameTest => Page::GameTest,
            Start::Analysis => Page::Analysis,
        }
    }

    /// Signalled when an open Settings window should go to this page.
    fn event(self) -> String {
        format!("Local\\LuxReplayPage-{}", self.arg())
    }
}

const LABEL_W: f32 = 150.0;
const CONTROL_W: f32 = 340.0;
const ICON: &[u8] = include_bytes!("../assets/icon64.rgba");

pub fn run(start: Option<Start>) {
    let development = cfg!(debug_assertions) && std::env::var_os("LUXREPLAY_UI").is_some();
    if !development && focus_existing_window() {
        if let Some(s) = start {
            link::signal(&s.event());
        }
        return;
    }
    close_together_with_the_recorder();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([820.0, 740.0])
            .with_min_inner_size([640.0, 480.0])
            .with_icon(egui::IconData { rgba: ICON.to_vec(), width: 64, height: 64 }),
        ..Default::default()
    };
    let _ = eframe::run_native("LuxReplay", opts, Box::new(|cc| Ok(Box::new(Settings::new(&cc.egui_ctx, start)))));
}

/// Settings opened twice: bring the first window to the front instead of showing a second one.
fn focus_existing_window() -> bool {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
    unsafe {
        let Ok(hwnd) = FindWindowW(PCWSTR::null(), &HSTRING::from(TITLE)) else { return false };
        if hwnd.is_invalid() {
            return false;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
        true
    }
}

/// "Exit" in the tray menu ends this process too. Done from a thread because a minimised window
/// doesn't run any UI code; nothing needs saving on the way out.
fn close_together_with_the_recorder() {
    use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
    std::thread::spawn(|| {
        if let Some(ev) = app::quit_event() {
            if unsafe { WaitForSingleObject(ev, INFINITE) }.0 == 0 {
                std::process::exit(0);
            }
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Replay,
    Recording,
    Audio,
    Hotkeys,
    General,
    Optimize,
    GameTest,
    Analysis,
}

impl Page {
    const ALL: [Page; 8] = [Page::Replay, Page::Recording, Page::Audio, Page::Hotkeys, Page::General, Page::Optimize, Page::GameTest, Page::Analysis];

    /// Pages that do something instead of holding settings.
    fn is_tool(self) -> bool {
        matches!(self, Page::Optimize | Page::GameTest | Page::Analysis)
    }

    fn title(self) -> &'static str {
        match self {
            Page::Replay => "Replay",
            Page::Recording => "Recording",
            Page::Audio => "Audio",
            Page::Hotkeys => "Hotkeys",
            Page::General => "General",
            Page::Optimize => "Optimize",
            Page::GameTest => "Test My Game",
            Page::Analysis => "Analysis",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Page::Replay => "How much is kept, and from which screen",
            Page::Recording => "File format, video encoder and quality",
            Page::Audio => "What is heard in your clips",
            Page::Hotkeys => "Work everywhere, also inside games",
            Page::General => "Startup and feedback",
            Page::Optimize => "Finds the best settings for this PC by trying them out",
            Page::GameTest => "Measures your own game without and with recording",
            Page::Analysis => "What the tests found, why, and what to do about it",
        }
    }
}

/// Put the settings shown on one page back to their defaults and leave all others alone.
/// ("Start with Windows" isn't part of the config; see `Settings::defaults`.)
/// `encoder` is what this PC should record with.
fn reset_page(cfg: &mut Config, page: Page, encoder: EncoderSettings) {
    let d = Config::default();
    match page {
        Page::Replay => {
            cfg.replay_seconds = d.replay_seconds;
            cfg.auto_memory = d.auto_memory;
            cfg.max_memory_mb = d.max_memory_mb;
            cfg.monitor = d.monitor;
            cfg.resolution = d.resolution;
            cfg.fps = d.fps;
            cfg.capture_cursor = d.capture_cursor;
            cfg.hdr_to_sdr = d.hdr_to_sdr;
        }
        Page::Recording => {
            cfg.record_format = d.record_format;
            cfg.save_dir = d.save_dir;
            cfg.file_prefix = d.file_prefix;
            cfg.set_encoder_settings(encoder);
        }
        Page::Audio => {
            cfg.capture_audio = d.capture_audio;
            cfg.capture_mic = d.capture_mic;
            cfg.separate_mic_track = d.separate_mic_track;
            cfg.mic_boost_percent = d.mic_boost_percent;
            cfg.audio_encoder = d.audio_encoder;
            cfg.audio_bitrate_kbps = d.audio_bitrate_kbps;
        }
        Page::Hotkeys => {
            cfg.hotkey = d.hotkey;
            cfg.pause_hotkey = d.pause_hotkey;
            cfg.debug_toggle_hotkey = d.debug_toggle_hotkey;
        }
        Page::General => {
            cfg.notify_sound = d.notify_sound;
            cfg.show_tips = d.show_tips;
        }
        Page::Optimize | Page::GameTest | Page::Analysis => {} // have no settings of their own
    }
}

const MIXED_MIC: &str = "Mixed with desktop sound";
const SEPARATE_MIC: &str = "Separate audio track";

#[derive(Clone, Copy, PartialEq, Eq)]
enum HotkeyTarget {
    Save,
    Pause,
    DebugToggle,
}

impl HotkeyTarget {
    const ALL: [HotkeyTarget; 3] = [HotkeyTarget::Save, HotkeyTarget::Pause, HotkeyTarget::DebugToggle];

    fn keys(self, cfg: &mut Config) -> &mut String {
        match self {
            HotkeyTarget::Save => &mut cfg.hotkey,
            HotkeyTarget::Pause => &mut cfg.pause_hotkey,
            HotkeyTarget::DebugToggle => &mut cfg.debug_toggle_hotkey,
        }
    }

    fn label(self) -> &'static str {
        match self {
            HotkeyTarget::Save => "Save clip",
            HotkeyTarget::Pause => "Pause / resume",
            HotkeyTarget::DebugToggle => "Start / stop logging",
        }
    }
}

struct Settings {
    page: Page,
    icon: egui::TextureHandle,
    cfg: Config,
    saved: Config,
    capturing_hotkey: Option<HotkeyTarget>,
    hotkey_msg: String,
    monitors: Vec<MonitorEntry>,
    has_mic: bool,
    /// What works on this PC; empty until the check in the background is done.
    encoders: Vec<EncoderCaps>,
    probe: Option<Receiver<Vec<EncoderCaps>>>,
    /// Something was changed for the user because this PC or the file format required it.
    note: String,
    status: String,
    /// The setting the open tip is about.
    tip: Option<Topic>,
    /// The setting changed last, while the mouse button is still down: its tip opens on release.
    next_tip: Option<Topic>,
    /// Problems found in config.toml when the window opened (bad values, typos), if any.
    config_problems: Vec<String>,
    /// "Start with Windows" lives in Task Scheduler, not in config.toml.
    autostart: bool,
    autostart_saved: bool,
    autostart_stale: bool,
    optimize: OptimizePage,
    game_test: GamePage,
    analysis: AnalysisPage,
    /// Pages the tray menu asks for.
    go_to: Option<Receiver<Page>>,
    was_focused: bool,
}

impl Settings {
    fn new(ctx: &egui::Context, start: Option<Start>) -> Self {
        apply_style(ctx);
        let (mut cfg, config_problems) = Config::load_with_report();
        let saved = cfg.clone();
        let monitors = monitor_entries();
        system::fit_config(&mut cfg, &monitors, &[]);
        let st = crate::startup::status();
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(system::probe_encoders());
            repaint.request_repaint();
        });
        #[allow(unused_mut)]
        let mut page = start.map_or(Page::Replay, Start::page);
        #[cfg(debug_assertions)] // development aid: LUXREPLAY_UI=<page number>[,light|dark]
        if let Ok(v) = std::env::var("LUXREPLAY_UI") {
            page = v.chars().next().and_then(|c| c.to_digit(10)).and_then(|n| Page::ALL.get(n as usize).copied()).unwrap_or(page);
            if v.ends_with("light") {
                ctx.set_theme(egui::Theme::Light);
            } else if v.ends_with("dark") {
                ctx.set_theme(egui::Theme::Dark);
            }
        }
        Settings {
            page,
            optimize: OptimizePage::new(&saved),
            game_test: GamePage::new(),
            analysis: AnalysisPage::default(),
            go_to: Some(watch_page_events(ctx)),
            icon: ctx.load_texture("icon", egui::ColorImage::from_rgba_unmultiplied([64, 64], ICON), egui::TextureOptions::LINEAR),
            saved,
            cfg,
            capturing_hotkey: None,
            hotkey_msg: String::new(),
            monitors,
            has_mic: system::has_microphone(),
            encoders: Vec::new(),
            probe: Some(rx),
            note: String::new(),
            status: String::new(),
            tip: None,
            next_tip: None,
            config_problems,
            autostart: st.enabled,
            autostart_saved: st.enabled,
            autostart_stale: st.stale,
            was_focused: true,
        }
    }

    fn monitor(&self) -> Option<&MonitorEntry> {
        system::chosen_monitor(&self.monitors, &self.cfg)
    }

    /// Make the settings match the hardware again after something changed.
    fn refit(&mut self) {
        if let Some(note) = system::fit_config(&mut self.cfg, &self.monitors, &self.encoders) {
            self.note = note;
        }
    }

    fn startup_dirty(&self) -> bool {
        self.autostart != self.autostart_saved || (self.autostart && self.autostart_stale)
    }

    fn dirty(&self) -> bool {
        self.cfg != self.saved || self.startup_dirty() || !self.config_problems.is_empty()
    }

    fn apply(&mut self) {
        let mut c = self.cfg.clone();
        c.sanitize();
        if let Err(e) = c.encoder_settings().parse_custom() {
            self.status = format!("Not saved: {e}");
            return;
        }
        match c.save() {
            Ok(()) => {
                self.saved = c.clone();
                self.cfg = c;
                self.config_problems.clear();
                self.note.clear();
                self.status = "Saved. The recorder picks it up within a couple of seconds.".into();
            }
            Err(e) => self.status = format!("Could not save settings: {e}"),
        }
        if self.startup_dirty() {
            match crate::startup::set(self.autostart) {
                Ok(msg) => {
                    self.autostart_saved = self.autostart;
                    self.autostart_stale = false;
                    self.status = format!("{} {}", self.status, msg);
                }
                Err(e) => {
                    self.autostart = self.autostart_saved;
                    self.status = format!("{} Couldn't change the startup entry: {e}", self.status);
                }
            }
        }
    }

    /// Save what the optimizer recommends. Other changes on the pages stay as they are, saved or not.
    fn use_optimized(&mut self, mut new: Config) -> bool {
        let wanted = new.video_encoder;
        new.sanitize();
        if new.video_encoder != wanted {
            self.status = format!("Not saved: {} files can't hold video of {}. Choose another file format first, such as MP4 or MKV.", new.record_format.label(), wanted.label());
            return false;
        }
        match new.save() {
            Ok(()) => {
                merge(&mut self.cfg, &new);
                self.saved = new;
                self.config_problems.clear();
                self.note.clear();
                self.status = "Saved. The recorder picks it up within a couple of seconds.".into();
                true
            }
            Err(e) => {
                self.status = format!("Could not save settings: {e}");
                false
            }
        }
    }

    /// Save what the analysis suggests, and nothing else that is changed on the pages.
    fn use_suggestion(&mut self, change: Change) {
        let mut new = self.saved.clone();
        change(&mut new);
        if self.use_optimized(new) {
            change(&mut self.cfg);
        }
    }

    fn defaults(&mut self) {
        let size = system::clip_size(self.monitor(), &self.cfg);
        let best = EncoderSettings::defaults_for(self.best_encoder(), size, self.cfg.fps);
        reset_page(&mut self.cfg, self.page, best);
        if self.page == Page::General {
            self.autostart = false;
        }
        self.capturing_hotkey = None;
        self.hotkey_msg.clear();
        self.tip = None;
        self.next_tip = None;
        self.refit();
        self.note.clear();
        self.status = if self.dirty() {
            format!("The {} page is back to its defaults; the other pages are unchanged. Press Apply to use them.", self.page.title())
        } else {
            format!("The {} page already uses the defaults.", self.page.title())
        };
    }

    /// The encoder recommended for this PC; the current one while that isn't known.
    fn best_encoder(&self) -> VideoEncoderKind {
        if self.encoders.is_empty() {
            return self.cfg.video_encoder;
        }
        let vendor = self.monitor().map_or(0, |m| m.gpu_vendor);
        system::best_encoder(vendor, system::clip_size(self.monitor(), &self.cfg), |k| self.encoders.iter().any(|c| c.kind == k))
    }

    fn native_size(&self) -> (u32, u32) {
        self.monitor().map_or((1920, 1080), |m| (m.width, m.height))
    }

    fn memory_plan(&self) -> MemoryPlan {
        self.cfg.memory_plan(system::clip_size(self.monitor(), &self.cfg), system::ram_mb())
    }

    /// The pop-up that explains the last change. It sits below the page instead of on top of it, so it
    /// never hides the setting being changed.
    fn show_tip(&mut self, ui: &mut egui::Ui) {
        let Some(topic) = self.tip.filter(|_| self.cfg.show_tips) else { return };
        let pc = Pc {
            native: self.native_size(),
            ram_mb: system::ram_mb(),
            encoders: self.encoders.iter().map(|c| c.kind).collect(),
            best_encoder: self.best_encoder(),
        };
        let Some(tip) = advice::tip(topic, &self.cfg, &pc) else { return };
        let mut pick = None;
        let (mut close, mut never) = (false, false);
        let frame = egui::Frame::new().fill(ui.visuals().panel_fill).inner_margin(Margin { left: 20, right: 20, top: 8, bottom: 10 });
        egui::Panel::bottom("tip").resizable(false).show_separator_line(false).frame(frame).show(ui, |ui| {
            let accent = if tip.warning { warn_color(ui) } else { ui.visuals().selection.bg_fill };
            egui::Frame::popup(ui.style()).shadow(egui::Shadow::NONE).inner_margin(Margin::same(12)).stroke(Stroke::new(1.5, accent)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = RichText::new(tip.title).strong();
                ui.label(if tip.warning { title.color(accent) } else { title });
                for t in &tip.text {
                    ui.add(egui::Label::new(t).wrap());
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for fix in tip.fixes {
                        if ui.button(fix.label).clicked() {
                            pick = Some(fix.cfg);
                        }
                    }
                    close = ui.button("Got it").clicked();
                    never = ui.add(egui::Button::new(RichText::new("Don't show tips").weak()).frame(false)).clicked();
                });
            });
        });
        if let Some(cfg) = pick {
            self.cfg = cfg;
            self.refit(); // the tip stays and shows whether everything fits now
        }
        if close || never {
            self.tip = None;
            self.next_tip = None;
        }
        if never {
            self.cfg.show_tips = false;
            self.status = "Tips are off. You can switch them on again on the General page. Press Apply to keep this.".into();
        }
    }

    fn capture_hotkey(&mut self, ctx: &egui::Context) {
        let Some(target) = self.capturing_hotkey else { return };
        let (events, mods) = ctx.input(|i| (i.events.clone(), i.modifiers));
        for ev in events {
            if let egui::Event::Key { key, pressed: true, .. } = ev {
                if key == egui::Key::Escape {
                    self.capturing_hotkey = None;
                    self.hotkey_msg.clear();
                    return;
                }
                let Some(name) = hotkey::canonical_from_egui(&format!("{:?}", key)) else { continue };
                let mut parts = Vec::new();
                for (on, m) in [(mods.ctrl, "Ctrl"), (mods.alt, "Alt"), (mods.shift, "Shift")] {
                    if on {
                        parts.push(m.to_string());
                    }
                }
                parts.push(name);
                match hotkey::parse(&parts.join("+")) {
                    Some(h) if hotkey::is_acceptable(h) => {
                        let combo = hotkey::format(h);
                        let used = HotkeyTarget::ALL.into_iter().find(|&t| t != target && t.keys(&mut self.cfg).eq_ignore_ascii_case(&combo));
                        if let Some(other) = used {
                            self.hotkey_msg = format!("{combo} is already used for \"{}\".", other.label());
                        } else {
                            *target.keys(&mut self.cfg) = combo;
                            self.hotkey_msg.clear();
                        }
                    }
                    _ => self.hotkey_msg = "Add Ctrl, Alt or Shift (or use an F-key).".into(),
                }
                self.capturing_hotkey = None;
                return;
            }
        }
    }

    // ---- pages ----------------------------------------------------------------------------------

    fn replay_page(&mut self, ui: &mut egui::Ui) {
        card(ui, "Replay buffer", |ui| {
            row(ui, "Replay length", "How much gameplay a save keeps.", |ui| {
                fit_slider(ui);
                let mut s = self.cfg.replay_seconds as f64;
                if ui.add(egui::Slider::new(&mut s, MIN_SECONDS as f64..=MAX_SECONDS as f64).show_value(false).step_by(5.0)).changed() {
                    self.cfg.replay_seconds = s as u32;
                }
                ui.monospace(crate::util::fmt_mmss(self.cfg.replay_seconds));
            });
            row(ui, "Memory limit", "The replay is kept in RAM until you save it. This is the most it may use.\nWhen it is full the oldest footage goes first, so a clip can be shorter than the replay length.", |ui| {
                let limit = self.memory_plan().limit_mb;
                if ui.checkbox(&mut self.cfg.auto_memory, "Automatic (recommended)").changed() && !self.cfg.auto_memory {
                    self.cfg.max_memory_mb = limit; // start from a value that works
                }
                if self.cfg.auto_memory {
                    ui.weak(format!("up to {limit} MB"));
                } else {
                    ui.add(egui::DragValue::new(&mut self.cfg.max_memory_mb).range(MIN_MEMORY_MB..=MAX_MEMORY_MB).speed(16).suffix(" MB"));
                }
            });
            let (w, h) = self.native_size();
            let (w, h) = self.cfg.output_size(w, h);
            let len = crate::util::fmt_mmss(self.cfg.replay_seconds);
            let plan = self.memory_plan();
            if plan.covers_secs < self.cfg.replay_seconds {
                let covers = crate::util::fmt_mmss(plan.covers_secs);
                let help = if !self.cfg.auto_memory && plan.needed_mb <= MAX_MEMORY_MB as u64 {
                    format!("Set at least {} MB or choose Automatic.", plan.needed_mb)
                } else {
                    "Choose a shorter length, a lower resolution or a lower quality.".to_string()
                };
                let text = format!("In busy scenes only about {covers} of the {len} fit into {} MB. {help}", plan.limit_mb);
                ui.add(egui::Label::new(RichText::new(text).small().color(warn_color(ui))).wrap());
            }
            hint(ui, &match self.cfg.est_clip_mb() {
                Some(mb) => format!("{w}x{h}: a {len} clip is roughly {mb} MB, in RAM and on disk."),
                None if self.cfg.rate_control == RateControl::Cqvbr && crate::encopts::fields(self.cfg.video_encoder, self.cfg.rate_control).max_bitrate => {
                    let mb = (self.cfg.max_bitrate_kbps as u64 * 1000 + self.cfg.audio_bps()) * self.cfg.replay_seconds as u64 / 8_000_000;
                    format!("{w}x{h}: a {len} clip is at most about {mb} MB, less when little moves.")
                }
                None => format!("{w}x{h}: with {} the size depends on what's on screen.", self.cfg.rate_control.label()),
            });
        });
        card(ui, "Picture", |ui| {
            row(ui, "Monitor", "", |ui| {
                if self.monitors.is_empty() {
                    ui.label("Primary display");
                }
                let selected = self.monitor().map(|m| m.number);
                let mut pick = None;
                for m in &self.monitors {
                    let tip = format!("{}\n{} x {} at {} Hz{}", m.name, m.width, m.height, m.refresh_hz, if m.primary { "  (primary)" } else { "" });
                    if ui.selectable_label(selected == Some(m.number), format!("{}: {}", m.number, m.name)).on_hover_text(tip).clicked() {
                        pick = Some(m.number);
                    }
                }
                if let Some(n) = pick.filter(|n| Some(*n) != selected) {
                    self.cfg.monitor = n;
                    self.refit();
                }
            });
            let choices = system::resolution_choices(self.monitor());
            row(ui, "Resolution", "Clips are never larger than the monitor.", |ui| {
                combo(ui, "res", self.cfg.resolution.label(), |ui| {
                    for r in choices {
                        ui.selectable_value(&mut self.cfg.resolution, r, r.label());
                    }
                });
            });
            let choices = system::fps_choices(self.monitor());
            row(ui, "Frame rate", "Up to what this monitor can show.", |ui| {
                for f in choices {
                    ui.selectable_value(&mut self.cfg.fps, f, format!("{f} fps"));
                }
            });
            row(ui, "Mouse cursor", "", |ui| {
                ui.checkbox(&mut self.cfg.capture_cursor, "Show in clips");
            });
            if self.monitor().is_some_and(|m| m.hdr_capable) {
                row(ui, "HDR", "Only does something while the monitor is in HDR mode.", |ui| {
                    ui.checkbox(&mut self.cfg.hdr_to_sdr, "Convert to SDR (fixes washed-out clips)");
                });
            }
        });
    }

    fn recording_page(&mut self, ui: &mut egui::Ui) {
        card(ui, "File", |ui| {
            row(ui, "Recording format", "Hybrid MP4 survives a crash while saving and still plays everywhere.", |ui| {
                let before = self.cfg.record_format;
                combo(ui, "format", before.label(), |ui| {
                    for f in RecordFormat::ALL {
                        ui.selectable_value(&mut self.cfg.record_format, f, f.label());
                    }
                });
                if self.cfg.record_format != before {
                    let old = (self.cfg.video_encoder, self.cfg.audio_encoder);
                    self.cfg.fit_codecs_to_format();
                    self.refit();
                    let mut changed = Vec::new();
                    if self.cfg.video_encoder != old.0 {
                        changed.push(format!("{} became {}", old.0.label(), self.cfg.video_encoder.label()));
                    }
                    if self.cfg.audio_encoder != old.1 {
                        changed.push(format!("{} became {}", old.1.label(), self.cfg.audio_encoder.label()));
                    }
                    self.note = if changed.is_empty() {
                        String::new()
                    } else {
                        format!("{} can't hold every encoder: {}.", self.cfg.record_format.label(), changed.join(", "))
                    };
                }
            });
            row(ui, "Save folder", "", |ui| {
                let w = (ui.available_width() - 90.0).clamp(120.0, CONTROL_W - 90.0);
                ui.add(egui::TextEdit::singleline(&mut self.cfg.save_dir).desired_width(w));
                if ui.button("Browse...").clicked() {
                    if let Some(dir) = crate::folderpick::pick_folder(&self.cfg.save_dir) {
                        self.cfg.save_dir = dir;
                    }
                    ui.ctx().request_repaint();
                }
            });
            row(ui, "File name prefix", "Followed by the date and time.", |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.cfg.file_prefix).desired_width(180.0));
            });
        });

        let mut s = self.cfg.encoder_settings();
        let before = s.clone();
        let caps = self.encoders.iter().find(|c| c.kind == s.encoder).cloned().unwrap_or_else(|| EncoderCaps::full(s.encoder));
        card(ui, "Video encoder", |ui| {
            let choices = system::encoder_choices(&self.encoders, self.cfg.record_format);
            row(ui, "Encoder", "Only encoders that work on this PC and fit the recording format are listed.\nChanging it fills in LuxReplay's recommended default settings for that encoder.", |ui| {
                if self.probe.is_some() {
                    ui.label(s.encoder.label());
                    ui.spinner();
                    ui.weak("checking this PC...");
                } else {
                    let mut pick = s.encoder;
                    combo(ui, "encoder", pick.label(), |ui| {
                        for e in choices {
                            ui.selectable_value(&mut pick, e, e.label());
                        }
                    });
                    if pick != s.encoder {
                        s = EncoderSettings::defaults_for(pick, system::clip_size(self.monitor(), &self.cfg), self.cfg.fps);
                        if let Some(c) = self.encoders.iter().find(|c| c.kind == pick) {
                            c.fit(&mut s);
                        }
                    }
                }
            });
            if !s.encoder.is_hardware() {
                hint(ui, "Runs on the CPU and takes performance away from games. A graphics card encoder hardly does.");
            }
            row(ui, "Rate control", "Decides how the encoder spends bits, and which of the settings below exist.", |ui| {
                combo(ui, "rc", s.rate_control.label(), |ui| {
                    for &rc in &caps.rate_controls {
                        ui.selectable_value(&mut s.rate_control, rc, rc.label());
                    }
                });
            });
            encoder_rows(ui, &mut s, &caps);
        });
        if ui.button("Find the best settings for this PC...").clicked() {
            self.page = Page::Optimize;
        }
        if s.encoder != before.encoder {
            self.status = format!("LuxReplay's recommended default settings for {} are filled in.", s.encoder.label());
        }
        if s != before {
            self.cfg.set_encoder_settings(s);
        }
    }

    fn audio_page(&mut self, ui: &mut egui::Ui) {
        card(ui, "Sources", |ui| {
            row(ui, "Desktop", "", |ui| {
                ui.checkbox(&mut self.cfg.capture_audio, "Record game / desktop sound");
            });
            if self.has_mic && self.cfg.capture_audio {
                row(ui, "Microphone", "", |ui| {
                    ui.checkbox(&mut self.cfg.capture_mic, "Record my microphone");
                });
                if self.cfg.capture_mic {
                    let possible = self.cfg.record_format.supports_two_audio_tracks();
                    row(ui, "Mic track", "Mixed: one track with everything, heard in every player.\nSeparate: desktop sound is track 1, your microphone track 2.", |ui| {
                        ui.add_enabled_ui(possible, |ui| {
                            let selected = if self.cfg.mic_on_own_track() { SEPARATE_MIC } else { MIXED_MIC };
                            combo(ui, "mictrack", selected, |ui| {
                                ui.selectable_value(&mut self.cfg.separate_mic_track, false, MIXED_MIC);
                                ui.selectable_value(&mut self.cfg.separate_mic_track, true, SEPARATE_MIC);
                            });
                        });
                    });
                    if !possible {
                        hint(ui, &format!("{} can't hold a separate microphone track. Choose another recording format to use one.", self.cfg.record_format.label()));
                    } else if self.cfg.separate_mic_track {
                        hint(ui, "For editing. Most players, websites and chat apps only play the first track, so your voice isn't heard there.");
                    }
                    row(ui, "Mic level", "100% = exactly the level Windows gives LuxReplay.\nOnly your clips change; Discord and Windows keep their own mic volume.", |ui| {
                        fit_slider(ui);
                        ui.add(egui::Slider::new(&mut self.cfg.mic_boost_percent, 0..=MAX_MIC_BOOST).suffix("%").step_by(5.0));
                    });
                }
            }
            if !self.has_mic {
                hint(ui, "No microphone is connected.");
            }
        });
        if !self.cfg.capture_audio {
            return;
        }
        card(ui, "Audio encoder", |ui| {
            let format = self.cfg.record_format;
            row(ui, "Encoder", "Only encoders the recording format can hold are listed.", |ui| {
                combo(ui, "aenc", self.cfg.audio_encoder.label(), |ui| {
                    for a in AudioEncoder::ALL.into_iter().filter(|a| format.supports_audio(*a)) {
                        ui.selectable_value(&mut self.cfg.audio_encoder, a, a.label());
                    }
                });
            });
            if self.cfg.audio_encoder.has_bitrate() {
                let tip = if self.cfg.mic_on_own_track() { "For each of the two audio tracks." } else { "" };
                row(ui, "Audio bitrate", tip, |ui| {
                    combo(ui, "abr", &format!("{} Kbps", self.cfg.audio_bitrate_kbps), |ui| {
                        for b in AUDIO_BITRATES {
                            ui.selectable_value(&mut self.cfg.audio_bitrate_kbps, b, format!("{b} Kbps"));
                        }
                    });
                });
            } else {
                // Keep the row: without it the setting seems to be missing.
                row(ui, "Audio bitrate", "", |ui| {
                    ui.add_enabled_ui(false, |ui| combo(ui, "abr", "Not adjustable (lossless)", |_| {}));
                });
                hint(ui, "This encoder is lossless and always keeps full quality. To choose a bitrate, use AAC or Opus.");
                if ui.button("Switch to AAC").clicked() {
                    self.cfg.audio_encoder = AudioEncoder::Aac;
                }
            }
            if matches!(self.cfg.audio_encoder, AudioEncoder::PcmS16 | AudioEncoder::PcmS24 | AudioEncoder::PcmF32) && format.extension() == "mp4" {
                hint(ui, "PCM in an MP4 plays in VLC and most editors, but some players and websites stay silent. Choose AAC for clips you share directly.");
            }
        });
    }

    fn hotkeys_page(&mut self, ui: &mut egui::Ui) {
        card(ui, "Hotkeys", |ui| {
            self.hotkey_rows(ui, &[
                (HotkeyTarget::Save, "Writes the replay buffer to a file."),
                (HotkeyTarget::Pause, "Optional. You hear a beep (if sounds are on)."),
            ]);
        });
        card(ui, "Debugging", |ui| {
            self.hotkey_rows(ui, &[
                (HotkeyTarget::DebugToggle, "Optional. Opens the debug terminal minimized if it isn't open yet."),
            ]);
            hint(ui, "Press it in your game to start logging to a file, and again to stop. You hear a beep each time (if sounds are on). The terminal stays open in the background: open it after your game to look at the results and save them.");
        });
        if !self.hotkey_msg.is_empty() {
            ui.colored_label(warn_color(ui), &self.hotkey_msg);
        }
    }

    fn hotkey_rows(&mut self, ui: &mut egui::Ui, rows: &[(HotkeyTarget, &str)]) {
        for &(target, tip) in rows {
            row(ui, target.label(), tip, |ui| {
                let current = target.keys(&mut self.cfg);
                let text = if self.capturing_hotkey == Some(target) {
                    "Press the keys... (Esc cancels)".to_string()
                } else if current.is_empty() {
                    "None - click to set".to_string()
                } else {
                    current.clone()
                };
                if ui.add_sized([230.0, 28.0], egui::Button::new(text)).clicked() {
                    self.capturing_hotkey = Some(target);
                    self.hotkey_msg.clear();
                }
                if target != HotkeyTarget::Save && !target.keys(&mut self.cfg).is_empty() && ui.button("Clear").clicked() {
                    target.keys(&mut self.cfg).clear();
                    self.hotkey_msg.clear();
                }
            });
        }
    }

    fn general_page(&mut self, ui: &mut egui::Ui) {
        card(ui, "Windows", |ui| {
            row(ui, "Startup", "", |ui| {
                ui.checkbox(&mut self.autostart, "Start when I sign in or unlock my PC");
            });
            if self.autostart_stale {
                ui.colored_label(warn_color(ui), "The startup entry points to a different copy of LuxReplay. Apply to update it.");
            }
            row(ui, "Feedback", "", |ui| {
                ui.checkbox(&mut self.cfg.notify_sound, "Beep when a clip is saved, or a hotkey pauses recording or starts debug logging");
            });
            row(ui, "Tips", "", |ui| {
                ui.checkbox(&mut self.cfg.show_tips, "Explain settings when I change them");
            });
            row(ui, "Appearance", "", |ui| {
                ui.weak("Follows the Windows light / dark setting");
            });
        });
        card(ui, "Debugging", |ui| {
            row(ui, "Debug terminal", "Live view only. Nothing is written to a file until you start logging.", |ui| {
                if ui.button("Open debug terminal").clicked() {
                    self.status = match app::launch_debug_terminal() {
                        Ok(()) => "The debug terminal is open. Press S in it to log to a file. Change a setting and press Apply to see its effect there.".into(),
                        Err(e) => format!("Could not open the debug terminal: {e}"),
                    };
                }
            });
            hint(ui, "Shows live what LuxReplay does and what it costs your PC, checks every change you apply, and can save a report that an AI such as ChatGPT or Claude can explain.");
        });
        card(ui, "This PC", |ui| {
            if self.probe.is_some() {
                hint(ui, "Checking which encoders work...");
            } else {
                let hw: Vec<_> = self.encoders.iter().filter(|c| c.kind.is_hardware()).map(|c| c.kind.label()).collect();
                hint(ui, &if hw.is_empty() {
                    "No graphics card encoder was found. Updating the graphics driver may help.".to_string()
                } else {
                    format!("Graphics card encoders found: {}", hw.join(", "))
                });
            }
        });
    }
}

/// The settings that exist for the chosen encoder and rate control.
fn encoder_rows(ui: &mut egui::Ui, s: &mut EncoderSettings, caps: &EncoderCaps) {
    let f = fields(s.encoder, s.rate_control);
    let kbps = |v| egui::DragValue::new(v).range(MIN_BITRATE..=MAX_BITRATE).speed(50).suffix(" Kbps");
    if f.bitrate {
        row(ui, "Bitrate", "", |ui| {
            ui.add(kbps(&mut s.bitrate_kbps));
        });
    }
    if f.cqp {
        row(ui, "Constant QP", "Lower = better quality and larger files.", |ui| {
            fit_slider(ui);
            ui.add(egui::Slider::new(&mut s.cqp, 1..=s.encoder.max_qp()));
        });
    }
    if f.target_quality {
        let label = if s.rate_control == RateControl::Crf { "CRF" } else { "Target quality" };
        row(ui, label, "Lower = better quality and larger files.", |ui| {
            fit_slider(ui);
            ui.add(egui::Slider::new(&mut s.target_quality, 1..=s.encoder.max_qp()));
        });
    }
    if f.max_bitrate {
        row(ui, "Maximum bitrate", "", |ui| {
            ui.add(kbps(&mut s.max_bitrate_kbps));
        });
    }
    row(ui, "Keyframe interval", "0 = automatic. A clip can only start at a keyframe, so it may be longer\nthan the replay length by up to this much.", |ui| {
        ui.add(egui::DragValue::new(&mut s.keyint_sec).range(0..=MAX_KEYINT).speed(0.05).suffix(" s"));
        if s.keyint_sec == 0 {
            ui.weak("auto");
        }
    });
    row(ui, "Preset", "", |ui| choice(ui, "preset", s.encoder.presets().iter(), &mut s.preset));
    if f.tuning {
        row(ui, "Tuning", "", |ui| choice(ui, "tuning", s.encoder.tunings().iter().filter(|c| caps.has_tuning(c.0)), &mut s.tuning));
    }
    if f.multipass {
        row(ui, "Multipass mode", "", |ui| choice(ui, "multipass", MULTIPASS.iter(), &mut s.multipass));
    }
    if f.profile {
        row(ui, "Profile", "", |ui| choice(ui, "profile", s.encoder.profiles().iter().filter(|c| caps.has_profile(c.0)), &mut s.profile));
    }
    if f.lookahead && caps.lookahead {
        row(ui, "Look-ahead", "Places B-frames and bits better in changing scenes, for a little more GPU work.", |ui| {
            ui.checkbox(&mut s.lookahead, "Enabled");
        });
    }
    if f.adaptive_quantization && caps.adaptive_quantization {
        row(ui, "Adaptive quantization", "Spends more bits where the eye notices it.", |ui| {
            ui.checkbox(&mut s.adaptive_quantization, "Enabled");
        });
    }
    if f.b_frames && caps.max_b_frames > 0 {
        row(ui, "B-frames", "", |ui| {
            ui.add(egui::DragValue::new(&mut s.b_frames).range(0..=caps.max_b_frames).speed(0.05));
            let used = s.effective_b_frames().min(caps.max_b_frames);
            if used != s.b_frames {
                ui.weak(format!("{used} are used with this tuning / profile"));
            }
        });
    }
    row(ui, "Custom options", "Extra FFmpeg options for this encoder, for example: aq-strength=12", |ui| {
        let w = ui.available_width().min(CONTROL_W);
        ui.add(egui::TextEdit::singleline(&mut s.custom).desired_width(w).hint_text("name=value name=value"));
    });
    if let Err(e) = s.parse_custom() {
        ui.colored_label(warn_color(ui), e);
    }
}

// ---- building blocks ----------------------------------------------------------------------------

pub fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style()).inner_margin(Margin::same(16)).fill(ui.visuals().faint_bg_color).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new(title).strong().size(15.0));
        ui.add_space(6.0);
        add(ui);
    });
    ui.add_space(12.0);
}

pub fn row(ui: &mut egui::Ui, label: &str, tip: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        ui.allocate_ui_with_layout(egui::vec2(LABEL_W, 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(LABEL_W);
            let r = ui.label(label);
            if !tip.is_empty() {
                r.on_hover_text(tip);
            }
        });
        // long rows (many monitors) wrap instead of being cut off
        ui.horizontal_wrapped(add);
    });
}

/// Sliders get narrower in a small window; the number next to them needs the rest of the row.
fn fit_slider(ui: &mut egui::Ui) {
    let w = (ui.available_width() - 90.0).clamp(80.0, 230.0);
    ui.spacing_mut().slider_width = w;
}

pub fn hint(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).weak().small()).wrap());
}

fn combo(ui: &mut egui::Ui, id: &str, selected: &str, add: impl FnOnce(&mut egui::Ui)) {
    let w = ui.available_width().min(CONTROL_W);
    egui::ComboBox::from_id_salt(id).selected_text(selected).width(w).height(320.0).show_ui(ui, add);
}

fn choice<'a>(ui: &mut egui::Ui, id: &str, list: impl Iterator<Item = &'a Choice> + Clone, value: &mut String) {
    let label = list.clone().find(|c| c.0 == value.as_str()).map_or(value.as_str(), |c| c.1).to_string();
    combo(ui, id, &label, |ui| {
        for (v, l) in list {
            ui.selectable_value(value, v.to_string(), *l);
        }
    });
}

pub fn warn_color(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(240, 160, 90)
    } else {
        Color32::from_rgb(170, 80, 10)
    }
}

fn watch_page_events(ctx: &egui::Context) -> Receiver<Page> {
    let (tx, rx) = channel();
    for s in Start::ALL {
        let Some(event) = link::open_event(&s.event()) else { continue };
        let (tx, ctx) = (tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            link::wait_for(event, || {
                let _ = tx.send(s.page());
                ctx.request_repaint();
            })
        });
    }
    rx
}

/// Both themes are set up once; egui then shows the one Windows is set to, also when it changes
/// while the window is open.
fn apply_style(ctx: &egui::Context) {
    ctx.options_mut(|o| o.fallback_theme = egui::Theme::Light);
    ctx.set_theme(egui::ThemePreference::System);
    for (theme, panel, card, line, accent, on_accent) in [
        (egui::Theme::Dark, Color32::from_rgb(27, 28, 32), Color32::from_rgb(36, 38, 43), Color32::from_rgb(58, 61, 69), Color32::from_rgb(72, 104, 190), Color32::WHITE),
        (egui::Theme::Light, Color32::from_rgb(244, 245, 248), Color32::WHITE, Color32::from_rgb(214, 217, 224), Color32::from_rgb(190, 208, 250), Color32::from_rgb(20, 40, 90)),
    ] {
        let mut v = if theme == egui::Theme::Dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.panel_fill = panel;
        v.window_fill = card;
        v.faint_bg_color = card;
        v.extreme_bg_color = panel; // text fields, on top of a card
        v.weak_text_color = Some(if theme == egui::Theme::Dark { Color32::from_gray(140) } else { Color32::from_gray(105) });
        v.widgets.inactive.bg_fill = line; // check boxes and slider rails
        v.selection.bg_fill = accent;
        v.selection.stroke = Stroke::new(1.0, on_accent);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, line);
        let r = CornerRadius::same(6);
        for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = r;
        }
        ctx.set_visuals_of(theme, v);
    }
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.interact_size.y = 26.0;
        for (style, size) in [(egui::TextStyle::Body, 14.0), (egui::TextStyle::Button, 14.0), (egui::TextStyle::Small, 12.0), (egui::TextStyle::Heading, 22.0)] {
            if let Some(f) = s.text_styles.get_mut(&style) {
                f.size = size;
            }
        }
    });
}

impl eframe::App for Settings {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(found) = self.probe.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.probe = None;
            self.encoders = found;
            self.refit();
        }
        if self.optimize.finished() {
            self.page = Page::Optimize; // whatever page is open meanwhile, that is what the user waits for
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            if let Some(report) = self.optimize.report().filter(|_| self.optimize.succeeded()) {
                self.analysis.open(report); // ready for whoever wants more than the result on this page
            }
        }
        if let Some(report) = self.game_test.finished() {
            self.analysis.open(report);
            self.page = Page::Analysis;
            // The user is still in the game: the taskbar may blink, but nothing may take the focus.
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        if let Some(page) = self.go_to.as_ref().and_then(|rx| rx.try_iter().last()) {
            self.page = page;
            self.analysis.refresh();
        }
        // Coming back to the window: monitors or a microphone may have been plugged in meanwhile.
        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused {
            self.monitors = monitor_entries();
            self.has_mic = system::has_microphone();
            self.refit();
        }
        self.was_focused = focused;
        if self.capturing_hotkey.is_some() {
            self.capture_hotkey(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl Settings {
    fn draw(&mut self, ui: &mut egui::Ui) {
        let fill = ui.visuals().panel_fill;
        let frame = |x, y| egui::Frame::new().fill(fill).inner_margin(Margin::symmetric(x, y));

        egui::Panel::left("nav").exact_size(168.0).resizable(false).frame(frame(14, 18)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.image((self.icon.id(), egui::vec2(32.0, 32.0)));
                ui.label(RichText::new("LuxReplay").strong().size(17.0));
            });
            ui.add_space(18.0);
            for p in Page::ALL {
                let text = RichText::new(p.title()).size(15.0);
                let button = egui::Button::selectable(self.page == p, text).min_size(egui::vec2(140.0, 34.0));
                if ui.add(button).clicked() {
                    self.page = p;
                    self.analysis.refresh();
                    self.capturing_hotkey = None;
                    self.tip = None;
                    self.next_tip = None;
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                ui.label(RichText::new(concat!("Version ", env!("CARGO_PKG_VERSION"))).weak().small());
            });
        });

        egui::Panel::bottom("actions").resizable(false).frame(frame(20, 12)).show(ui, |ui| {
            let warn = warn_color(ui);
            if !self.config_problems.is_empty() {
                let text = format!("config.toml has problems: {}. Defaults are used for those. Press Apply to rewrite the file.", self.config_problems.join("; "));
                ui.add(egui::Label::new(RichText::new(text).color(warn)).wrap());
            }
            if !self.note.is_empty() {
                ui.add(egui::Label::new(RichText::new(&self.note).color(warn)).wrap());
            }
            if !self.status.is_empty() {
                ui.add(egui::Label::new(RichText::new(&self.status).weak()).wrap());
            }
            ui.horizontal(|ui| {
                // The recommended encoder is only known once this PC has been checked.
                let ready = self.page != Page::Recording || self.probe.is_none();
                let tip = format!("Resets the settings on the {} page. Nothing is saved until you press Apply.", self.page.title());
                if !self.page.is_tool() && ui.add_enabled(ready, egui::Button::new("Defaults")).on_hover_text(tip).clicked() {
                    self.defaults();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    let sel = ui.visuals().selection;
                    let dirty = self.dirty();
                    let mut apply = egui::Button::new(RichText::new("Apply").strong());
                    if dirty {
                        apply = egui::Button::new(RichText::new("Apply").strong().color(sel.stroke.color)).fill(sel.bg_fill);
                    }
                    if ui.add_enabled(dirty, apply).clicked() {
                        self.apply();
                    }
                });
            });
        });

        self.show_tip(ui);

        let before = self.cfg.clone();
        egui::CentralPanel::default().frame(frame(20, 18)).show(ui, |ui| {
            ui.heading(self.page.title());
            ui.label(RichText::new(self.page.subtitle()).weak());
            ui.add_space(12.0);
            // egui numbers widgets in the order they are added, so the tip above would give everything
            // on the page a new id, and a slider being dragged would be let go. A fixed id prevents that.
            let page_id = egui::Id::unique(("page", self.page.title()));
            ui.scope_builder(egui::UiBuilder::new().scope_id(page_id), |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    // room for the scroll bar
                    egui::Frame::new().inner_margin(Margin { right: 12, ..Margin::ZERO }).show(ui, |ui| match self.page {
                        Page::Replay => self.replay_page(ui),
                        Page::Recording => self.recording_page(ui),
                        Page::Audio => self.audio_page(ui),
                        Page::Hotkeys => self.hotkeys_page(ui),
                        Page::General => self.general_page(ui),
                        Page::Optimize => {
                            if let Some(new) = self.optimize.show(ui, &self.saved) {
                                self.use_optimized(new);
                            }
                        }
                        Page::GameTest => {
                            if self.game_test.show(ui, &self.saved) {
                                self.page = Page::Hotkeys;
                            }
                        }
                        Page::Analysis => {
                            if let Some(change) = self.analysis.show(ui, &self.saved) {
                                self.use_suggestion(change);
                            }
                        }
                    });
                });
            });
        });
        if let Some(topic) = advice::changed(&before, &self.cfg).filter(|_| !self.page.is_tool()) {
            self.next_tip = Some(topic);
        }
        // Nothing pops up while a slider is being dragged.
        if self.next_tip.is_some() && !ui.input(|i| i.pointer.any_down()) {
            self.tip = self.next_tip.take();
            ui.ctx().request_repaint(); // the tip is drawn before the page
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A config in which every setting that has a control differs from its default.
    fn all_changed() -> Config {
        Config {
            resolution: Resolution::P720,
            fps: 30,
            record_format: RecordFormat::Mkv,
            video_encoder: VideoEncoderKind::X264,
            audio_encoder: AudioEncoder::Opus,
            audio_bitrate_kbps: 96,
            rate_control: RateControl::Cbr,
            bitrate_kbps: 9000,
            max_bitrate_kbps: 9000,
            cqp: 40,
            target_quality: 40,
            keyint_sec: 9,
            preset: "slow".into(),
            tuning: "film".into(),
            multipass: "fullres".into(),
            profile: "main".into(),
            lookahead: true,
            adaptive_quantization: false,
            b_frames: 1,
            custom_encoder_options: "a=b".into(),
            auto_memory: false,
            max_memory_mb: 999,
            file_prefix: "x".into(),
            replay_seconds: 10,
            hotkey: "Alt+F9".into(),
            pause_hotkey: "Alt+F8".into(),
            debug_toggle_hotkey: "Alt+F6".into(),
            save_dir: "X:\\clips".into(),
            monitor: 2,
            capture_audio: false,
            capture_mic: true,
            separate_mic_track: true,
            capture_cursor: false,
            notify_sound: false,
            hdr_to_sdr: false,
            mic_boost_percent: 200,
            show_tips: false,
            // config.toml only, not on any page
            hdr_paper_white_nits: 0,
            debug_log: false,
        }
    }

    fn table(c: &Config) -> toml::Table {
        toml::to_string(c).unwrap().parse().unwrap()
    }

    fn settings(ctx: &egui::Context, page: Page) -> Settings {
        apply_style(ctx);
        Settings {
            page,
            optimize: OptimizePage::new(&Config::default()),
            game_test: GamePage::new(),
            analysis: AnalysisPage::default(),
            go_to: None,
            icon: ctx.load_texture("icon", egui::ColorImage::from_rgba_unmultiplied([64, 64], ICON), egui::TextureOptions::LINEAR),
            cfg: Config::default(),
            saved: Config::default(),
            capturing_hotkey: None,
            hotkey_msg: String::new(),
            monitors: Vec::new(),
            has_mic: true,
            encoders: Vec::new(),
            probe: None,
            note: String::new(),
            status: String::new(),
            tip: None,
            next_tip: None,
            config_problems: Vec::new(),
            autostart: false,
            autostart_saved: false,
            autostart_stale: false,
            was_focused: true,
        }
    }

    /// Draw one frame of the window with these mouse events.
    fn frame(ctx: &egui::Context, s: &mut Settings, events: Vec<egui::Event>) {
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(820.0, 740.0)));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| s.draw(ui));
        out.textures_delta.clear(); // nothing is painted
    }

    #[test]
    fn a_tip_never_interrupts_dragging_a_slider() {
        use egui::{pos2, Event, PointerButton};
        let ctx = egui::Context::default();
        let mut s = settings(&ctx, Page::Replay);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        for _ in 0..3 {
            frame(&ctx, &mut s, Vec::new());
        }
        // find the replay length slider: the first place where a click changes the length
        let old = s.cfg.replay_seconds;
        let mut y = 60.0;
        while s.cfg.replay_seconds == old {
            y += 5.0;
            assert!(y < 400.0, "no slider found");
            let pos = pos2(450.0, y);
            frame(&ctx, &mut s, vec![Event::PointerMoved(pos)]);
            frame(&ctx, &mut s, vec![button(pos, true)]);
            if s.cfg.replay_seconds == old {
                frame(&ctx, &mut s, vec![button(pos, false)]);
            }
        }
        // still held down
        let mut last = s.cfg.replay_seconds;
        for x in [470.0, 490.0, 510.0] {
            frame(&ctx, &mut s, vec![Event::PointerMoved(pos2(x, y))]);
            frame(&ctx, &mut s, Vec::new());
            assert!(s.cfg.replay_seconds > last, "the slider follows the mouse");
            assert!(s.tip.is_none(), "no tip while dragging");
            last = s.cfg.replay_seconds;
        }
        // Even a tip that does appear or go away meanwhile doesn't end the drag.
        for (x, tip) in [(530.0, Some(Topic::ReplayLength)), (550.0, None)] {
            s.tip = tip;
            frame(&ctx, &mut s, Vec::new());
            frame(&ctx, &mut s, vec![Event::PointerMoved(pos2(x, y))]);
            assert!(s.cfg.replay_seconds > last, "the tip interrupted the drag");
            last = s.cfg.replay_seconds;
        }
        frame(&ctx, &mut s, vec![button(pos2(550.0, y), false)]);
        assert!(s.tip == Some(Topic::ReplayLength), "the tip opens on release");
    }

    #[test]
    fn defaults_resets_one_page_and_all_pages_together_reset_everything() {
        let start = all_changed();
        let mut touched = Vec::new();
        for page in Page::ALL {
            let mut c = start.clone();
            reset_page(&mut c, page, EncoderSettings::defaults(VideoEncoderKind::NvencH264));
            let (old, new, default) = (table(&start), table(&c), table(&Config::default()));
            for (key, value) in new {
                if value != old[&key] {
                    assert_eq!(value, default[&key], "{key}");
                    touched.push(key);
                }
            }
        }
        touched.sort();
        let all: Vec<String> = table(&start).into_iter().map(|(k, _)| k).filter(|k| k != "hdr_paper_white_nits" && k != "debug_log").collect();
        let mut all = all;
        all.sort();
        assert_eq!(touched, all, "every setting belongs to exactly one page");
    }
}
