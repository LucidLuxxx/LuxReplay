//! Copying, pasting and links, in all windows. egui would need many more packages for them; without those it only copies for
//! itself, and links do nothing. The menu of the right mouse button is here, too, as egui has none for text.

use crate::shell;
use eframe::egui::{self, Event, Id, OutputCommand, PointerButton, Pos2, Shape, ViewportId};

/// The right mouse button was clicked in this pass.
struct Click {
    at: Pos2,
    viewport: ViewportId,
    /// The pass is over, and that was the text field under the mouse.
    over: Option<Option<Id>>,
}

#[derive(Default)]
pub struct Outside {
    click: Option<Click>,
    /// Chosen in the menu, for the next pass.
    chosen: Option<(ViewportId, Event)>,
}

impl egui::Plugin for Outside {
    fn debug_name(&self) -> &'static str {
        "outside"
    }

    fn input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        let viewport = input.viewport_id;
        if self.chosen.as_ref().is_some_and(|c| c.0 == viewport) {
            input.events.extend(self.chosen.take().map(|c| c.1));
        }
        // (egui doesn't get to see the right button: it would forget what is selected.)
        let mut click = None;
        input.events.retain(|e| match e {
            Event::PointerButton { pos, button: PointerButton::Secondary, pressed, .. } => {
                if !pressed {
                    click = Some(*pos);
                }
                false
            }
            _ => true,
        });
        if let Some(at) = click {
            self.click = Some(Click { at, viewport, over: None });
            input.events.push(Event::Copy); // tells what is selected
        }
        input.events.retain_mut(|e| {
            let Event::Paste(text) = e else { return true };
            *text = shell::copied().unwrap_or_default().replace("\r\n", "\n");
            !text.is_empty()
        });
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        if let Some(c) = self.click.as_mut().filter(|c| c.viewport == ctx.viewport_id()) {
            let under: Vec<Id> = ctx.viewport(|v| v.this_pass.widgets.layers().flat_map(|l| l.1).filter(|w| w.enabled && w.interact_rect.contains(c.at)).map(|w| w.id).collect());
            c.over = Some(under.into_iter().find(|id| egui::TextEdit::load_state(ctx, *id).is_some()));
        }
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        // (Another window can be drawn within the pass of this one.)
        let click = self.click.take_if(|c| c.over.is_some());
        let mut selected = None;
        let commands = &mut output.platform_output.commands;
        commands.retain(|c| {
            let _ = match c {
                OutputCommand::CopyText(text) if click.is_some() => {
                    selected = Some(text.clone());
                    Ok(())
                }
                OutputCommand::CopyText(text) => shell::copy(text),
                OutputCommand::OpenUrl(to) => shell::browse(&to.url),
                _ => return true,
            };
            false
        });
        // Only with something in egui's own clipboard is there an event to paste.
        commands.push(OutputCommand::CopyText("-".into()));
        if let Some(Click { at, viewport, over }) = click {
            let under = output.shapes.iter().rev().filter(|s| s.clip_rect.contains(at)).find_map(|s| text_at(&s.shape, at));
            self.menu(ctx, viewport, over.flatten(), selected.filter(|t| !t.is_empty()), under);
        }
    }
}

impl Outside {
    fn menu(&mut self, ctx: &egui::Context, viewport: ViewportId, field: Option<Id>, selected: Option<String>, under: Option<String>) {
        const CUT: usize = 1;
        const COPY: usize = 2;
        const COPY_UNDER: usize = 3;
        const PASTE: usize = 4;
        let mut items = Vec::new();
        if let Some(id) = field {
            let here = ctx.memory(|m| m.has_focus(id)) && selected.is_some();
            items.push((CUT, "Cut".to_string(), here));
            items.push(if here { (COPY, "Copy".into(), true) } else { (COPY_UNDER, "Copy".into(), under.is_some()) });
            items.push((PASTE, "Paste".into(), shell::copied().is_some_and(|t| !t.is_empty())));
        } else {
            if selected.is_some() {
                items.push((COPY, "Copy selected text".into(), true));
            }
            if let Some(t) = under.as_ref().filter(|t| selected.as_ref() != Some(t)) {
                items.push((COPY_UNDER, format!("Copy \"{}\"", short(t)), true));
            }
        }
        if items.is_empty() {
            return;
        }
        let event = match shell::menu(&items) {
            COPY => return drop(selected.map(|t| shell::copy(&t))),
            COPY_UNDER => return drop(under.map(|t| shell::copy(&t))),
            CUT => Event::Cut,
            PASTE => Event::Paste(String::new()),
            _ => return,
        };
        if let Some(id) = field {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        self.chosen = Some((viewport, event));
        ctx.request_repaint_of(viewport);
    }
}

/// The text that is drawn there.
fn text_at(shape: &Shape, at: Pos2) -> Option<String> {
    match shape {
        Shape::Vec(all) => all.iter().rev().find_map(|s| text_at(s, at)),
        Shape::Text(t) if t.galley.rect.translate(t.pos.to_vec2()).contains(at) => Some(t.galley.text().to_string()).filter(|t| !t.trim().is_empty()),
        _ => None,
    }
}

/// For a line of the menu.
fn short(text: &str) -> String {
    const MOST: usize = 40;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MOST { line } else { line.chars().take(MOST).collect::<String>().trim_end().to_string() + "..." }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_shows_a_short_text() {
        assert_eq!(short("https://pawnio.eu"), "https://pawnio.eu");
        assert_eq!(short(&format!("a\n b {}", "é".repeat(60))), format!("a b {}...", "é".repeat(36)));
    }
}
