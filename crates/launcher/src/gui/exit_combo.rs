//! The "Exit shortcut" window: the gamepad buttons held together to quit a game (`exit_combo.rs`).

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui;

use super::bindings::{self, Device};
use super::capture::InputEvent;
use super::{App, CAPTURE_TIMEOUT};
use crate::config::Profile;
use crate::exit_combo;

/// A trigger is a button of the combo past this value, as in the game (`mapping::PRESSED`).
const PRESSED: i32 = crate::mapping::PRESSED;

#[derive(Default)]
pub(super) struct ExitCombo {
    pub open: bool,
    /// The combo in use, and whether it was set here.
    combo: Vec<String>,
    own: bool,
    capture: Option<ComboCapture>,
}

/// The buttons pressed on one gamepad since the first one, until all are released.
struct ComboCapture {
    started: Instant,
    pad: Option<u32>,
    buttons: Vec<&'static str>,
    held: Vec<&'static str>,
}

impl ComboCapture {
    fn new() -> ComboCapture {
        ComboCapture { started: Instant::now(), pad: None, buttons: Vec::new(), held: Vec::new() }
    }

    /// The combo, once its last button is released.
    fn input(&mut self, ev: &InputEvent) -> Option<Vec<String>> {
        let (id, name, down) = match *ev {
            // an H shifter's gear stays in: no button
            InputEvent::PadButton { name, .. } if name.starts_with("gear") => return None,
            InputEvent::PadButton { id, name, down } => (id, name, down),
            InputEvent::PadAxis { id, name: name @ ("l2" | "r2"), value } => (id, name, value > PRESSED),
            _ => return None,
        };
        if self.pad.is_some_and(|p| p != id) {
            return None;
        }
        if down {
            self.pad = Some(id);
            if !self.held.contains(&name) {
                self.held.push(name);
            }
            if !self.buttons.contains(&name) {
                self.buttons.push(name);
            }
            return None;
        }
        self.held.retain(|h| *h != name);
        (self.held.is_empty() && !self.buttons.is_empty()).then(|| self.buttons.iter().map(|b| b.to_string()).collect())
    }
}

fn shown(combo: &[impl AsRef<str>]) -> String {
    if combo.is_empty() {
        return "none".into();
    }
    combo.iter().map(|b| bindings::source_label(Device::Gamepad, b.as_ref())).collect::<Vec<_>>().join("  +  ")
}

impl ExitCombo {
    pub fn waiting(&self) -> bool {
        self.capture.is_some()
    }

    pub fn cancel(&mut self) {
        self.capture = None;
    }

    /// Reads the combo in use.
    fn load(&mut self, root: &Path) -> anyhow::Result<()> {
        self.own = exit_combo::load(root)?.is_some();
        self.combo = Profile::without_game(root)?.input.exit_combo;
        Ok(())
    }
}

impl App {
    pub(super) fn exit_combo_toggle(&mut self, ui: &mut egui::Ui) {
        let r = ui
            .toggle_value(&mut self.exit_combo.open, "🚪 Exit shortcut")
            .on_hover_text("the gamepad buttons held together to quit a game");
        if r.changed() && self.exit_combo.open {
            if let Err(e) = self.exit_combo.load(&self.root) {
                self.status = format!("{e:#}");
            }
        }
    }

    /// A gamepad input while the window waits for the combo.
    pub(super) fn exit_combo_input(&mut self, ev: &InputEvent) {
        if let Some(combo) = self.exit_combo.capture.as_mut().and_then(|c| c.input(ev)) {
            self.exit_combo.capture = None;
            self.save_exit_combo(Some(combo));
        }
    }

    /// No button pressed in time, or the gamepad unplugged with one held: the wait ends.
    pub(super) fn exit_combo_poll(&mut self) {
        let over = |c: &ComboCapture| match c.pad {
            None => c.started.elapsed() > CAPTURE_TIMEOUT,
            Some(id) => !self.devices.contains_key(&id),
        };
        if self.exit_combo.capture.as_ref().is_some_and(over) {
            self.exit_combo.capture = None;
            self.status = "no button pressed: cancelled".into();
        }
    }

    fn save_exit_combo(&mut self, combo: Option<Vec<String>>) {
        let saved = exit_combo::save(&self.root, combo.as_deref()).and_then(|()| self.exit_combo.load(&self.root));
        self.status = match saved {
            Ok(()) => format!("saved: {} quits a game", shown(&self.exit_combo.combo)),
            Err(e) => format!("{e:#}"),
        };
    }

    pub(super) fn exit_combo_window(&mut self, ctx: &egui::Context) {
        if !self.exit_combo.open {
            self.exit_combo.capture = None;
            return;
        }
        let mut open = true;
        egui::Window::new("🚪 Exit shortcut").open(&mut open).default_width(460.0).show(ctx, |ui| self.exit_combo_ui(ui));
        if !open {
            self.exit_combo.open = false;
            self.exit_combo.capture = None;
        }
    }

    fn exit_combo_ui(&mut self, ui: &mut egui::Ui) {
        ui.label("The gamepad buttons held together to quit a game, on any player's gamepad, wheel or virtual gamepad.");
        ui.add_space(8.0);
        if let Some(c) = &self.exit_combo.capture {
            let text = if c.buttons.is_empty() { "Hold the buttons together, then release them…".into() } else { shown(&c.buttons) };
            ui.label(egui::RichText::new(text).size(20.0).strong());
            ui.add_space(8.0);
            if ui.button("Cancel (Esc)").clicked() {
                self.exit_combo.capture = None;
            }
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            return;
        }
        ui.label(egui::RichText::new(shown(&self.exit_combo.combo)).size(20.0).strong());
        if self.exit_combo.combo.len() == 1 {
            ui.colored_label(ui.visuals().warn_fg_color, "One button: pressing it during a game quits at once.");
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Change…").clicked() {
                self.exit_combo.capture = Some(ComboCapture::new());
            }
            if ui.add_enabled(self.exit_combo.own, egui::Button::new("Reset")).on_hover_text("back to the default buttons").clicked() {
                self.save_exit_combo(None);
            }
        });
        ui.add_space(4.0);
        ui.weak("Used from the next game launch. A few games need these buttons and have no quit combo: Esc on the keyboard.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combo_is_every_button_until_the_last_release() {
        let button = |id, name, down| InputEvent::PadButton { id, name, down };
        let mut c = ComboCapture::new();
        assert_eq!(c.input(&button(1, "l3", false)), None); // held before the wait
        assert_eq!(c.input(&button(1, "l3", true)), None);
        assert_eq!(c.input(&button(2, "a", true)), None); // another gamepad
        assert_eq!(c.input(&InputEvent::PadAxis { id: 1, name: "r2", value: 30000 }), None);
        assert_eq!(c.input(&button(1, "l3", false)), None);
        assert_eq!(c.input(&InputEvent::PadAxis { id: 1, name: "r2", value: 0 }), Some(vec!["l3".into(), "r2".into()]));
    }
}
