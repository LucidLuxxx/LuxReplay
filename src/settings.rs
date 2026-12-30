//! The settings window (egui), based on the layout of the rust-template repository. Opened on demand
//! in its own process, closed = fully gone. It follows Windows' light/dark setting and only offers
//! what works on this PC (see system.rs).

use crate::app;
use crate::capture::{monitor_entries, MonitorEntry};
use crate::config::*;
use crate::encopts::*;
use crate::hotkey;
use crate::system::{self, EncoderCaps};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use std::sync::mpsc::{channel, Receiver};

const TITLE: &str = "LuxReplay - Settings";
const LABEL_W: f32 = 150.0;
const CONTROL_W: f32 = 340.0;
const ICON: &[u8] = include_bytes!("../assets/icon64.rgba");

pub fn run() {
    let development = cfg!(debug_assertions) && std::env::var_os("LUXREPLAY_UI").is_some();
    if !development && focus_existing_window() {
        return;
    }
    close_together_with_the_recorder();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([820.0, 640.0])
            .with_min_inner_size([640.0, 480.0])
            .with_icon(egui::IconData { rgba: ICON.to_vec(), width: 64, height: 64 }),
        ..Default::default()
    };
    let _ = eframe::run_native("LuxReplay", opts, Box::new(|cc| Ok(Box::new(Settings::new(&cc.egui_ctx)))));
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
}

impl Page {
    const ALL: [Page; 5] = [Page::Replay, Page::Recording, Page::Audio, Page::Hotkeys, Page::General];

    fn title(self) -> &'static str {
        match self {
            Page::Replay => "Replay",
            Page::Recording => "Recording",
            Page::Audio => "Audio",
            Page::Hotkeys => "Hotkeys",
            Page::General => "General",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Page::Replay => "How much is kept, and from which screen",
            Page::Recording => "File format, video encoder and quality",
            Page::Audio => "What is heard in your clips",
            Page::Hotkeys => "Work everywhere, also inside games",
            Page::General => "Startup, priority and feedback",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HotkeyTarget {
    Save,
    Pause,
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
    /// Problems found in config.toml when the window opened (bad values, typos), if any.
    config_problems: Vec<String>,
    /// "Start with Windows" lives in Task Scheduler, not in config.toml.
    autostart: bool,
    autostart_saved: bool,
    autostart_stale: bool,
    was_focused: bool,
}

impl Settings {
    fn new(ctx: &egui::Context) -> Self {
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
        let mut page = Page::Replay;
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

    fn defaults(&mut self) {
        // Recording settings only: nobody wants their hotkeys or folder back at square one.
        let old = self.cfg.clone();
        self.cfg = Config {
            hotkey: old.hotkey,
            pause_hotkey: old.pause_hotkey,
            save_dir: old.save_dir,
            file_prefix: old.file_prefix,
            monitor: old.monitor,
            ..Config::default()
        };
        if !self.encoders.is_empty() {
            let vendor = self.monitor().map_or(0, |m| m.gpu_vendor);
            let best = system::best_encoder(vendor, |k| self.encoders.iter().any(|c| c.kind == k));
            self.cfg.set_encoder_settings(EncoderSettings::defaults(best));
        }
        self.refit();
        self.note.clear();
        self.status = "Recommended settings for this PC are filled in; hotkeys, folder and monitor stay. Press Apply to use them.".into();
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
                        let (other, used_for) = match target {
                            HotkeyTarget::Save => (&self.cfg.pause_hotkey, "pausing"),
                            HotkeyTarget::Pause => (&self.cfg.hotkey, "saving"),
                        };
                        if combo.eq_ignore_ascii_case(other) {
                            self.hotkey_msg = format!("{combo} is already used for {used_for}.");
                        } else {
                            match target {
                                HotkeyTarget::Save => self.cfg.hotkey = combo,
                                HotkeyTarget::Pause => self.cfg.pause_hotkey = combo,
                            }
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
            row(ui, "Memory limit", "RAM the buffer may use. When it is full the oldest footage goes first,\nso a clip can be shorter than the replay length.", |ui| {
                ui.add(egui::DragValue::new(&mut self.cfg.max_memory_mb).range(MIN_MEMORY_MB..=MAX_MEMORY_MB).speed(16).suffix(" MB"));
            });
            let (w, h) = self.monitor().map_or((1920, 1080), |m| (m.width, m.height));
            let (w, h) = self.cfg.output_size(w, h);
            let len = crate::util::fmt_mmss(self.cfg.replay_seconds);
            hint(ui, &match self.cfg.est_clip_mb() {
                Some(mb) if mb > self.cfg.max_memory_mb as u64 => {
                    format!("{w}x{h}: a {len} clip needs about {mb} MB, more than the memory limit. Clips will be shorter.")
                }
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
            row(ui, "Encoder", "Only encoders that work on this PC and fit the recording format are listed.\nChanging it fills in the recommended settings for that encoder.", |ui| {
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
                        s.switch_encoder(pick);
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
        if s.encoder != before.encoder {
            self.status = format!("Recommended settings for {} are filled in.", s.encoder.label());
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
                    ui.checkbox(&mut self.cfg.capture_mic, "Mix in my microphone (same track)");
                });
                if self.cfg.capture_mic {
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
                row(ui, "Audio bitrate", "", |ui| {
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
            for (target, label, tip) in [
                (HotkeyTarget::Save, "Save clip", "Writes the replay buffer to a file."),
                (HotkeyTarget::Pause, "Pause / resume", "Optional. You hear a beep (if sounds are on)."),
            ] {
                row(ui, label, tip, |ui| {
                    let current = if target == HotkeyTarget::Save { &self.cfg.hotkey } else { &self.cfg.pause_hotkey };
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
                    if target == HotkeyTarget::Pause && !self.cfg.pause_hotkey.is_empty() && ui.button("Clear").clicked() {
                        self.cfg.pause_hotkey.clear();
                        self.hotkey_msg.clear();
                    }
                });
            }
            if !self.hotkey_msg.is_empty() {
                ui.colored_label(warn_color(ui), &self.hotkey_msg);
            }
        });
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
                ui.checkbox(&mut self.cfg.notify_sound, "Beep when a clip is saved or recording is paused");
            });
            row(ui, "Appearance", "", |ui| {
                ui.weak("Follows the Windows light / dark setting");
            });
        });
        card(ui, "Priority", |ui| {
            row(ui, "CPU priority", "Above Normal and High favor recording under CPU-heavy load.", |ui| {
                combo(ui, "cpu", self.cfg.cpu_priority.label(), |ui| {
                    for p in CpuPriority::ALL {
                        ui.selectable_value(&mut self.cfg.cpu_priority, p, p.label());
                    }
                });
            });
            row(ui, "GPU priority", "High favors recording over a GPU-heavy game; lower levels favor the game.", |ui| {
                combo(ui, "gpu", self.cfg.gpu_priority.label(), |ui| {
                    for p in GpuPriority::ALL {
                        ui.selectable_value(&mut self.cfg.gpu_priority, p, p.label());
                    }
                });
            });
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

fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style()).inner_margin(Margin::same(16)).fill(ui.visuals().faint_bg_color).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new(title).strong().size(15.0));
        ui.add_space(6.0);
        add(ui);
    });
    ui.add_space(12.0);
}

fn row(ui: &mut egui::Ui, label: &str, tip: &str, add: impl FnOnce(&mut egui::Ui)) {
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

fn hint(ui: &mut egui::Ui, text: &str) {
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

fn warn_color(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(240, 160, 90)
    } else {
        Color32::from_rgb(170, 80, 10)
    }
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
                    self.capturing_hotkey = None;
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
                if ui.button("Defaults").clicked() {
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

        egui::CentralPanel::default().frame(frame(20, 18)).show(ui, |ui| {
            ui.heading(self.page.title());
            ui.label(RichText::new(self.page.subtitle()).weak());
            ui.add_space(12.0);
            egui::ScrollArea::vertical().id_salt(self.page.title()).auto_shrink([false, false]).show(ui, |ui| {
                // room for the scroll bar
                egui::Frame::new().inner_margin(Margin { right: 12, ..Margin::ZERO }).show(ui, |ui| match self.page {
                    Page::Replay => self.replay_page(ui),
                    Page::Recording => self.recording_page(ui),
                    Page::Audio => self.audio_page(ui),
                    Page::Hotkeys => self.hotkeys_page(ui),
                    Page::General => self.general_page(ui),
                });
            });
        });
    }
}
