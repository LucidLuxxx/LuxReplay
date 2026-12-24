//! The settings window (egui). Opened on demand in its own process, closed = fully gone.

use crate::config::*;
use crate::hotkey;
use eframe::egui;

const WIN_W: f32 = 460.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HotkeyTarget {
    Save,
    Pause,
}

pub fn run() {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("LuxReplay - Settings")
            .with_inner_size([WIN_W, 630.0])
            .with_resizable(false)
            .with_icon(egui::IconData { rgba: include_bytes!("../assets/icon64.rgba").to_vec(), width: 64, height: 64 }),
        ..Default::default()
    };
    let _ = eframe::run_native("LuxReplay", opts, Box::new(|_cc| Ok(Box::new(Settings::new()))));
}

struct Settings {
    cfg: Config,
    saved: Config,
    capturing_hotkey: Option<HotkeyTarget>,
    hotkey_msg: String,
    /// Monitors connected when the window was opened (numbers + hardware names for the picker).
    monitors: Vec<crate::capture::MonitorEntry>,
    status: String,
    /// Problems found in config.toml when the window opened (bad values, typos), if any.
    config_problems: Vec<String>,
    /// Window height we last asked for; the window is resized to fit its content (see `ui`).
    win_h: f32,
    /// "Start with Windows" lives in Task Scheduler, not in config.toml.
    autostart: bool,
    autostart_saved: bool,
    autostart_stale: bool,
}

impl Settings {
    fn new() -> Self {
        let (cfg, config_problems) = Config::load_with_report();
        let st = crate::startup::status();
        Settings {
            saved: cfg.clone(),
            cfg,
            capturing_hotkey: None,
            hotkey_msg: String::new(),
            monitors: crate::capture::monitor_entries(),
            status: String::new(),
            config_problems,
            win_h: 0.0,
            autostart: st.enabled,
            autostart_saved: st.enabled,
            autostart_stale: st.stale,
        }
    }

    /// Pixel size of the monitor that is (or would be) captured; drives the size estimate below.
    fn native_size(&self) -> (u32, u32) {
        if self.monitors.is_empty() {
            return (1920, 1080);
        }
        let primary = self.monitors.iter().position(|m| m.primary).unwrap_or(0);
        let m = &self.monitors[resolve_monitor(self.cfg.monitor, self.monitors.len(), primary)];
        (m.width, m.height)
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
                if mods.ctrl {
                    parts.push("Ctrl".to_string());
                }
                if mods.alt {
                    parts.push("Alt".to_string());
                }
                if mods.shift {
                    parts.push("Shift".to_string());
                }
                parts.push(name);
                let text = parts.join("+");
                match hotkey::parse(&text) {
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
}

impl eframe::App for Settings {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        let ctx = &ctx;
        if self.capturing_hotkey.is_some() {
            self.capture_hotkey(ctx);
        }
        let content_bottom = egui::CentralPanel::default().show(root, |ui| {
            ui.add_space(4.0);
            ui.heading("Instant replay");
            ui.label("Always buffers the last few minutes. Press the hotkey to keep them.");
            ui.add_space(10.0);

            egui::Grid::new("g").num_columns(2).spacing([14.0, 12.0]).show(ui, |ui| {
                ui.label("Replay length");
                ui.horizontal(|ui| {
                    ui.spacing_mut().slider_width = 220.0;
                    let mut s = self.cfg.replay_seconds as f64;
                    let resp = ui.add(egui::Slider::new(&mut s, MIN_SECONDS as f64..=MAX_SECONDS as f64).show_value(false).step_by(5.0));
                    if resp.changed() {
                        self.cfg.replay_seconds = s as u32;
                    }
                    ui.monospace(crate::util::fmt_mmss(self.cfg.replay_seconds));
                });
                ui.end_row();

                ui.label("Resolution");
                egui::ComboBox::from_id_salt("res").selected_text(self.cfg.resolution.label()).width(250.0).show_ui(ui, |ui| {
                    for r in Resolution::ALL {
                        ui.selectable_value(&mut self.cfg.resolution, r, r.label());
                    }
                });
                ui.end_row();

                ui.label("Quality");
                egui::ComboBox::from_id_salt("q").selected_text(self.cfg.quality.label()).width(250.0).show_ui(ui, |ui| {
                    for q in Quality::ALL {
                        ui.selectable_value(&mut self.cfg.quality, q, q.label());
                    }
                });
                ui.end_row();

                ui.label("Frame rate");
                ui.horizontal(|ui| {
                    for f in FPS_CHOICES {
                        ui.selectable_value(&mut self.cfg.fps, f, format!("{f} fps"));
                    }
                });
                ui.end_row();

                ui.label("Monitor");
                ui.horizontal(|ui| {
                    if self.monitors.is_empty() {
                        ui.label("Primary display");
                    }
                    // 0 (the default) means "primary"; a number that isn't connected any more also falls back to it
                    let selected = match self.monitors.iter().find(|m| m.number == self.cfg.monitor) {
                        Some(m) => m.number,
                        None => self.monitors.iter().find(|m| m.primary).map(|m| m.number).unwrap_or(0),
                    };
                    for m in &self.monitors {
                        let tip = format!("{}\n{} x {}{}", m.name, m.width, m.height, if m.primary { "  (primary)" } else { "" });
                        let r = ui.selectable_label(selected == m.number, m.number.to_string()).on_hover_text(tip);
                        if r.clicked() && selected != m.number {
                            self.cfg.monitor = m.number;
                        }
                    }
                });
                ui.end_row();

                ui.label("Save hotkey");
                ui.horizontal(|ui| {
                    let label = if self.capturing_hotkey == Some(HotkeyTarget::Save) { "Press the keys... (Esc cancels)".to_string() } else { self.cfg.hotkey.clone() };
                    if ui.add_sized([250.0, 24.0], egui::Button::new(label)).clicked() {
                        self.capturing_hotkey = Some(HotkeyTarget::Save);
                        self.hotkey_msg.clear();
                    }
                });
                ui.end_row();

                ui.label("Pause hotkey");
                ui.horizontal(|ui| {
                    let label = if self.capturing_hotkey == Some(HotkeyTarget::Pause) {
                        "Press the keys... (Esc cancels)".to_string()
                    } else if self.cfg.pause_hotkey.is_empty() {
                        "None - click to set".to_string()
                    } else {
                        self.cfg.pause_hotkey.clone()
                    };
                    if ui
                        .add_sized([190.0, 24.0], egui::Button::new(label))
                        .on_hover_text("Pauses and resumes recording from the keyboard, even in a game.\nYou hear a beep (if beeps are on) and the tray icon tooltip changes.")
                        .clicked()
                    {
                        self.capturing_hotkey = Some(HotkeyTarget::Pause);
                        self.hotkey_msg.clear();
                    }
                    if ui.add_enabled(!self.cfg.pause_hotkey.is_empty(), egui::Button::new("Clear")).clicked() {
                        self.cfg.pause_hotkey.clear();
                        self.hotkey_msg.clear();
                    }
                });
                ui.end_row();

                ui.label("Save folder");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.cfg.save_dir).desired_width(180.0));
                    if ui.button("Browse...").clicked() {
                        if let Some(dir) = crate::folderpick::pick_folder(&self.cfg.save_dir) {
                            self.cfg.save_dir = dir;
                        }
                        ctx.request_repaint();
                    }
                });
                ui.end_row();

                ui.label("Audio");
                ui.vertical(|ui| {
                    ui.checkbox(&mut self.cfg.capture_audio, "Record game / desktop sound");
                    ui.add_enabled(
                        self.cfg.capture_audio,
                        egui::Checkbox::new(&mut self.cfg.capture_mic, "Mix in my microphone (same track)"),
                    );
                    ui.add_enabled_ui(self.cfg.capture_audio && self.cfg.capture_mic, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Mic level");
                            ui.add(egui::Slider::new(&mut self.cfg.mic_boost_percent, 0..=MAX_MIC_BOOST).suffix("%").step_by(5.0))
                                .on_hover_text("100% = exactly the level Windows gives LuxReplay.\nOnly your clips change; Discord and Windows keep their own mic volume.");
                        });
                    });
                });
                ui.end_row();

                ui.label("Cursor");
                ui.checkbox(&mut self.cfg.capture_cursor, "Show mouse cursor in clips");
                ui.end_row();

                ui.label("HDR");
                ui.checkbox(&mut self.cfg.hdr_to_sdr, "Convert HDR to SDR (fixes washed-out clips)");
                ui.end_row();

                ui.label("Startup");
                ui.vertical(|ui| {
                    ui.checkbox(&mut self.autostart, "Start LuxReplay when I sign in or unlock my PC");
                    if self.autostart_stale {
                        ui.colored_label(
                            egui::Color32::from_rgb(220, 120, 60),
                            "The startup entry points to a different copy of LuxReplay. Apply to update it.",
                        );
                    }
                });
                ui.end_row();

                ui.label("CPU priority");
                egui::ComboBox::from_id_salt("cpu_prio")
                    .selected_text(self.cfg.cpu_priority.label())
                    .width(250.0)
                    .show_ui(ui, |ui| {
                        for p in CpuPriority::ALL {
                            ui.selectable_value(&mut self.cfg.cpu_priority, p, p.label());
                        }
                    })
                    .response
                    .on_hover_text(
                        "Below normal keeps a CPU-heavy game in front of the recorder.\nChoose Normal if clips drop frames while your CPU is maxed out.",
                    );
                ui.end_row();

                ui.label("GPU priority");
                egui::ComboBox::from_id_salt("gpu_prio")
                    .selected_text(self.cfg.gpu_priority.label())
                    .width(250.0)
                    .show_ui(ui, |ui| {
                        for p in GpuPriority::ALL {
                            ui.selectable_value(&mut self.cfg.gpu_priority, p, p.label());
                        }
                    })
                    .response
                    .on_hover_text(
                        "High keeps clips smooth even when a game maxes out the GPU.\nNormal takes the least performance from the game, but the recorder may repeat frames under a heavy GPU load.",
                    );
                ui.end_row();

                ui.label("Feedback");
                ui.checkbox(&mut self.cfg.notify_sound, "Beep when a clip is saved or recording is paused / resumed");
                ui.end_row();
            });
            if !self.hotkey_msg.is_empty() {
                ui.colored_label(egui::Color32::from_rgb(220, 120, 60), &self.hotkey_msg);
            }
            if !self.config_problems.is_empty() {
                ui.colored_label(
                    egui::Color32::from_rgb(220, 120, 60),
                    format!(
                        "config.toml has problems: {}. Defaults are used for those. Press Apply to rewrite the file.",
                        self.config_problems.join("; ")
                    ),
                );
            }

            ui.add_space(12.0);
            ui.separator();
            let (nw, nh) = self.native_size();
            let (w, h) = self.cfg.output_size(nw, nh);
            let mbps = self.cfg.video_bitrate(w, h) as f64 / 1e6;
            ui.label(format!(
                "About {}x{} at {:.0} Mbps  -  a {} clip is roughly {:.0} MB, buffer uses ~{} MB of RAM",
                w,
                h,
                mbps,
                crate::util::fmt_mmss(self.cfg.replay_seconds),
                mbps * self.cfg.replay_seconds as f64 / 8.0,
                self.cfg.est_ram_mb(w, h)
            ));
            ui.weak(format!("(for your {nw}x{nh} monitor; clips are never upscaled)"));

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let startup_dirty = self.autostart != self.autostart_saved || (self.autostart && self.autostart_stale);
                let dirty = self.cfg != self.saved || startup_dirty || !self.config_problems.is_empty();
                if ui.add_enabled(dirty, egui::Button::new("Apply")).clicked() {
                    let mut c = self.cfg.clone();
                    c.sanitize();
                    match c.save() {
                        Ok(()) => {
                            self.saved = c.clone();
                            self.cfg = c;
                            self.config_problems.clear();
                            self.status = "Saved. The recorder picks it up within a couple of seconds.".into();
                        }
                        Err(e) => self.status = format!("Could not save settings: {e}"),
                    }
                    if startup_dirty {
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
                if ui.button("Defaults").clicked() {
                    self.cfg = Config::default();
                }
                if ui.button("Close").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ui.weak(concat!("   LuxReplay v", env!("CARGO_PKG_VERSION")));
            });
            if !self.status.is_empty() {
                ui.add_space(4.0);
                ui.weak(&self.status);
            }
            // Where the next widget would go = the bottom of the real content. (Not `min_rect`:
            // a CentralPanel stretches that to the whole window, which made the window grow forever.)
            ui.cursor().top()
        });
        // Fit the window to its content, so a new row, a warning line or a status message
        // can never push the Apply button out of view.
        let want = (content_bottom.inner + 8.0).clamp(300.0, 1000.0);
        if (want - self.win_h).abs() > 1.0 {
            self.win_h = want;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(WIN_W, want)));
        }
    }
}
