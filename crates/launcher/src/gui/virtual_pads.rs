//! "Virtual gamepads" window: gamepads made of the controls of one or several joysticks
//! (`virtual_pad.rs`). The editor binds each gamepad input to the control pressed, on any
//! connected device, one input alone or all of them one by one.
//!
//! A button or hat direction is taken when pressed; an axis pushed then released is taken at its
//! release, one that stays where it is put (a throttle lever) with Next.

use std::collections::BTreeMap;

use eframe::egui;

use super::App;
use super::bindings;
use super::calibration::hat_source;
use super::capture::InputEvent;
use crate::mapping::RawKey;
use crate::players;
use crate::virtual_pad::{self, Control, INPUTS, RawState, VirtualPad};

/// Smallest move from rest that counts as an axis pushed.
const MOVED: i32 = 12000;
/// An axis that read 0 and whose first event is at least this far: 0 may not be its position.
const END: i32 = 30000;
/// An axis this near 0 is centered.
const CENTER: i32 = 2000;

#[derive(Clone, Copy, Default)]
struct AxisState {
    now: i32,
    rest: i32,
    /// The furthest position from rest in this step.
    far: i32,
    /// It sent an event: its value is real.
    seen: bool,
    /// Its first event was a jump from 0 to an end: its rest position, or a digital stick.
    jumped: bool,
    /// Taken while away from rest: ignored until it is back.
    held: bool,
}

pub struct PadEditor {
    pub pad: VirtualPad,
    new: bool,
    /// The input waiting for its control (`INPUTS[i]`), and whether the next ones follow.
    step: Option<usize>,
    all: bool,
    note: String,
    /// The axes by device (`virtual_pad::device_key`).
    axes: BTreeMap<String, Vec<AxisState>>,
}

impl PadEditor {
    fn new(pad: VirtualPad, new: bool) -> PadEditor {
        PadEditor { pad, new, step: None, all: false, note: String::new(), axes: BTreeMap::new() }
    }

    fn device(&mut self, key: &str, axes: &[i32]) {
        let states = || axes.iter().map(|&v| AxisState { now: v, rest: v, far: v, ..Default::default() }).collect();
        self.axes.entry(key.to_string()).or_insert_with(states);
    }

    fn instruction(&self) -> Option<String> {
        let (name, label) = INPUTS[self.step?];
        let hint = match name {
            "dpup" => " (a flight stick's hat, or an arcade panel's joystick)",
            "+leftx" => " (the main stick; Skip on an arcade panel)",
            "+rightx" => " (a second stick, a rudder)",
            "+righty" => " (a second stick, a throttle lever)",
            _ => "",
        };
        Some(format!("Press or push the control for: {label}{hint}"))
    }

    /// Waits for the control of an input, alone or with the ones after it not set yet.
    fn start(&mut self, i: usize, all: bool) {
        for a in self.axes.values_mut().flatten() {
            (a.rest, a.far, a.held) = (a.now, a.now, false);
        }
        (self.step, self.all) = (Some(i), all);
        self.note.clear();
        if all {
            self.skip_filled();
        }
    }

    fn stop(&mut self) {
        self.step = None;
        self.note.clear();
    }

    /// The axis pushed in this step, furthest first.
    fn pushed(&self) -> Option<(String, usize)> {
        self.step?;
        self.axes
            .iter()
            .flat_map(|(d, axes)| axes.iter().enumerate().map(move |(i, a)| (d, i, a)))
            .filter(|(_, _, a)| !a.held && (a.far - a.rest).abs() > MOVED)
            .max_by_key(|(_, _, a)| (a.far - a.rest).abs())
            .map(|(d, i, _)| (d.clone(), i))
    }

    fn axis_moved(&mut self, device: &str, index: u8, value: i32) {
        let i = index as usize;
        let Some(axes) = self.axes.get_mut(device) else { return };
        if i >= axes.len() {
            axes.resize(i + 1, AxisState::default());
        }
        let a = &mut axes[i];
        let first = !std::mem::replace(&mut a.seen, true);
        let before = std::mem::replace(&mut a.now, value);
        if first && before == 0 && value.abs() >= END {
            (a.rest, a.far, a.jumped) = (value, value, true);
            return;
        }
        // straight back to the center: it was a digital stick pushed (`far`), not where the axis rests
        if std::mem::replace(&mut a.jumped, false) && value.abs() < CENTER {
            a.rest = 0;
        }
        if self.step.is_none() {
            (a.rest, a.far) = (value, value);
            return;
        }
        if (value - a.rest).abs() > (a.far - a.rest).abs() {
            a.far = value;
        }
        let back = (value - a.rest).abs() < MOVED / 2;
        if back && a.held {
            (a.held, a.far) = (false, value);
        } else if back && self.pushed().is_some_and(|(d, n)| d == device && n == i) {
            self.take_axis(device, i);
        }
    }

    /// A button or hat direction pressed.
    fn pressed(&mut self, device: &str, button: String) {
        // a trigger's own button (at the end of its travel): the axis is the control
        if self.step.is_some() && self.pushed().is_none() {
            self.take(Control::Button { device: device.to_string(), button });
        }
    }

    fn take_axis(&mut self, device: &str, i: usize) {
        let Some(a) = self.axes.get(device).map(|a| a[i]) else { return };
        let taken = self.take(Control::Axis { device: device.to_string(), axis: i as u8, rest: a.rest, full: a.far });
        if let Some(a) = self.axes.get_mut(device).map(|a| &mut a[i]) {
            a.held = (a.now - a.rest).abs() >= MOVED / 2;
            a.far = a.rest;
        }
        // a centered stick pushed one way: the other way is the same axis
        let Some(axis) = taken.and_then(|step| INPUTS[step].0.strip_prefix('+')) else { return };
        let full = (2 * a.rest - a.far).clamp(-32768, 32767);
        let other = Control::Axis { device: device.to_string(), axis: i as u8, rest: a.rest, full };
        let name = format!("-{axis}");
        if (full - a.rest).abs() > MOVED && self.used(&other, &name).is_none() {
            self.pad.inputs.insert(name, other);
        }
        if self.all {
            self.skip_filled();
        }
    }

    /// The input a control already gives, other than `but`.
    fn used(&self, c: &Control, but: &str) -> Option<&'static str> {
        let same = |o: &Control| match (o, c) {
            (Control::Axis { device: d, axis: x, rest: r, full: f }, Control::Axis { device, axis, rest, full }) => {
                d == device && x == axis && (f > r) == (full > rest)
            }
            _ => o == c,
        };
        INPUTS.iter().find(|(n, _)| *n != but && self.pad.inputs.get(*n).is_some_and(same)).map(|(_, l)| *l)
    }

    /// The control bound to the step's input: the step it was.
    fn take(&mut self, c: Control) -> Option<usize> {
        let i = self.step?;
        if let Some(label) = self.used(&c, INPUTS[i].0) {
            self.note = format!("that control is already {label}: another one, or clear it there first");
            return None;
        }
        self.pad.inputs.insert(INPUTS[i].0.to_string(), c);
        self.advance();
        Some(i)
    }

    /// Next: the axis left where it was pushed.
    fn next(&mut self) {
        match self.pushed() {
            Some((d, i)) => self.take_axis(&d, i),
            None => self.note = "nothing moved: press or push the control, or Skip".into(),
        }
    }

    /// The following input, or the end.
    fn advance(&mut self) {
        self.note.clear();
        self.step = self.step.map(|i| i + 1).filter(|i| self.all && *i < INPUTS.len());
        for a in self.axes.values_mut().flatten() {
            // pushed but not taken (skipped): not the next step's control
            a.held |= (a.now - a.rest).abs() >= MOVED / 2;
            a.far = a.rest;
        }
        self.skip_filled();
    }

    fn skip_filled(&mut self) {
        while let Some(i) = self.step.filter(|i| self.pad.inputs.contains_key(INPUTS[*i].0)) {
            self.step = Some(i + 1).filter(|i| *i < INPUTS.len());
        }
    }
}

fn control_label(c: &Control) -> String {
    match c {
        Control::Axis { axis, rest, full, .. } => format!("Axis {axis} {}", if full > rest { "+" } else { "-" }),
        Control::Button { button, .. } => bindings::joy_label(button),
    }
}

impl App {
    /// A virtual gamepad's input as a gamepad's: what changed.
    pub(super) fn virtual_events(&mut self, pad: usize, id: u32, raw: RawKey, value: i32) -> Vec<InputEvent> {
        let pad = &self.virtual_pads[pad];
        let state = self.virtual_raw.entry(pad.id).or_insert_with(|| {
            let axes = |d: &super::Connected| (d.key.clone(), pad.initial(&d.key, d.axes.iter().copied()));
            self.devices.values().map(axes).collect::<RawState>()
        });
        let Some(device) = self.devices.get(&id) else { return Vec::new() };
        let before = pad.values(state);
        state.entry(device.key.clone()).or_default().insert(raw, value);
        let changed = pad.values(state).into_iter().filter(|v| !before.contains(v)).map(|(name, value)| {
            if virtual_pad::is_axis(name) {
                InputEvent::PadAxis { id, name, value }
            } else {
                InputEvent::PadButton { id, name, down: value != 0 }
            }
        });
        changed.collect()
    }

    /// The editor waiting for a control: the devices' inputs go to it (true: taken).
    pub(super) fn pad_editor_input(&mut self, ev: &InputEvent) -> bool {
        let id = match *ev {
            InputEvent::JoyAxis { id, .. } | InputEvent::JoyButton { id, .. } | InputEvent::JoyHat { id, .. } => id,
            InputEvent::PadButton { .. } | InputEvent::PadAxis { .. } => return self.pad_editor.as_ref().is_some_and(|e| e.step.is_some()),
            _ => return false,
        };
        // a calibrated wheel stays a wheel
        if self.pad_editor.is_none() || self.calibration(id).is_some() {
            return false;
        }
        let Some(d) = self.devices.get(&id) else { return false };
        let Some(e) = &mut self.pad_editor else { return false };
        e.device(&d.key, &d.axes);
        match *ev {
            InputEvent::JoyAxis { index, value, .. } => e.axis_moved(&d.key, index, value),
            InputEvent::JoyButton { index, down: true, .. } => e.pressed(&d.key, format!("button{index}")),
            InputEvent::JoyHat { index, bits, .. } if bits != 0 => e.pressed(&d.key, hat_source(index, bits)),
            _ => {}
        }
        e.step.is_some()
    }

    fn edit_virtual_pad(&mut self, pad: VirtualPad, new: bool) {
        self.capture = None;
        self.wizard = None;
        self.pad_editor = Some(PadEditor::new(pad, new));
        self.show_virtual = true;
    }

    fn new_virtual_pad(&mut self) {
        let name = (1..).map(|n| format!("Virtual gamepad {n}")).find(|n| !self.virtual_pads.iter().any(|p| p.name == *n));
        let pad = VirtualPad { id: virtual_pad::new_id(&self.virtual_pads), name: name.unwrap_or_default(), ..Default::default() };
        self.edit_virtual_pad(pad, true);
    }

    /// The connected joysticks the game reads as nothing, with the way to use them.
    pub(super) fn virtual_hint(&mut self, ui: &mut egui::Ui) {
        let units = self.units(true);
        let unused: Vec<&str> = self
            .devices
            .iter()
            .filter(|(id, d)| !d.is_wheel && !units.iter().any(|(_, u)| super::unit_devices(u).contains(id)))
            .filter(|(_, d)| !self.virtual_pads.iter().any(|p| p.devices().contains(d.key.as_str())))
            .map(|(_, d)| d.name.as_str())
            .collect();
        if unused.is_empty() {
            return;
        }
        let text = format!("Not known as a gamepad: {}.", unused.join(", "));
        ui.horizontal_wrapped(|ui| {
            ui.weak(text);
            if ui.button("Virtual gamepads…").on_hover_text("make a gamepad of one or several joysticks").clicked() {
                self.show_virtual = true;
            }
        });
    }

    fn save_virtual_pads(&mut self) {
        self.virtual_raw.clear();
        self.status = match virtual_pad::save(&self.root, &self.virtual_pads) {
            Ok(()) => "saved the virtual gamepads".into(),
            Err(e) => format!("{e:#}"),
        };
    }

    /// Puts a virtual gamepad in every game's Players list (after the other ones, before the
    /// devices), or out of it.
    fn in_every_game(&mut self, pad: &VirtualPad, on: bool) {
        let entry = pad.entry();
        self.priority.retain(|p| p.guid != entry);
        if on {
            let ours = |guid: &str| self.virtual_pads.iter().any(|p| p.entry() == guid);
            let at = self.priority.iter().rposition(|p| ours(&p.guid)).map_or(0, |i| i + 1);
            self.priority.insert(at, players::Pad { guid: entry, name: pad.name.clone() });
        }
        self.save_priority();
    }

    pub(super) fn virtual_window(&mut self, ctx: &egui::Context) {
        if !self.show_virtual {
            return;
        }
        let mut open = true;
        egui::Window::new("🕹 Virtual gamepads").open(&mut open).default_width(660.0).default_height(560.0).show(ctx, |ui| {
            if self.pad_editor.is_some() {
                self.pad_editor_ui(ui);
            } else {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.virtual_list(ui));
            }
        });
        if !open {
            self.show_virtual = false;
            self.pad_editor = None;
        }
    }

    fn virtual_list(&mut self, ui: &mut egui::Ui) {
        ui.label(
            "A gamepad you make from the controls of one or several joysticks: a flight stick with an arcade \
             panel, a throttle with a gamepad... The games read it as one gamepad, and each game's 🎮 Gamepad tab \
             still changes what its buttons do.",
        );
        ui.add_space(4.0);
        ui.label(
            "The same joysticks can be in several virtual gamepads. The first one of the 🎮 Players list whose \
             joysticks are all connected uses them: order them there for every game, or in a game's own Players \
             tab. A joystick a virtual gamepad uses does nothing else.",
        );
        ui.add_space(8.0);
        if ui.button("➕ New virtual gamepad…").clicked() {
            self.new_virtual_pad();
            return;
        }
        ui.add_space(6.0);
        let mut edit = None;
        let mut copy = None;
        let mut delete = None;
        let mut every = None;
        let playing: Vec<usize> = self.units(false).iter().filter_map(|(_, u)| if let players::Unit::Virtual(i, _) = u { Some(*i) } else { None }).collect();
        for (i, pad) in self.virtual_pads.iter().enumerate() {
            let entry = pad.entry();
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.strong(&pad.name);
                    let mut on = self.priority.iter().any(|p| p.guid == entry);
                    if ui
                        .checkbox(&mut on, "in every game")
                        .on_hover_text("in the Players list of every game; else only in the games whose own Players list has it")
                        .changed()
                    {
                        every = Some((i, on));
                    }
                    if ui.button("Edit…").clicked() {
                        edit = Some(i);
                    }
                    if ui.button("Duplicate…").on_hover_text("another one, from this one's controls").clicked() {
                        copy = Some(i);
                    }
                    if ui.button("Delete").clicked() {
                        delete = Some(i);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for (n, device) in pad.devices().into_iter().enumerate() {
                        if n > 0 {
                            ui.label("+");
                        }
                        if self.devices.values().any(|d| d.key == device) {
                            ui.label(device);
                        } else {
                            ui.weak(format!("{device} (not connected)"));
                        }
                    }
                    if playing.contains(&i) {
                        ui.colored_label(egui::Color32::from_rgb(80, 180, 80), "✔ used now");
                    }
                });
            });
        }
        if self.virtual_pads.is_empty() {
            ui.weak("None yet.");
        }
        if let Some((i, on)) = every {
            let pad = self.virtual_pads[i].clone();
            self.in_every_game(&pad, on);
        } else if let Some(i) = edit {
            self.edit_virtual_pad(self.virtual_pads[i].clone(), false);
        } else if let Some(i) = copy {
            let from = &self.virtual_pads[i];
            let pad = VirtualPad { id: virtual_pad::new_id(&self.virtual_pads), name: format!("{} (copy)", from.name), inputs: from.inputs.clone() };
            self.edit_virtual_pad(pad, true);
        } else if let Some(i) = delete {
            let pad = self.virtual_pads.remove(i);
            self.save_virtual_pads();
            self.in_every_game(&pad, false);
        }
    }

    fn pad_editor_ui(&mut self, ui: &mut egui::Ui) {
        let devices: Vec<(String, Vec<i32>, bool)> =
            self.devices.iter().map(|(id, d)| (d.key.clone(), d.axes.clone(), self.calibration(*id).is_some())).collect();
        let Some(e) = &mut self.pad_editor else { return };
        for (key, axes, wheel) in &devices {
            if !wheel {
                e.device(key, axes);
            }
        }
        let mut save = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut e.pad.name).char_limit(60).desired_width(260.0));
            let ready = !e.pad.inputs.is_empty() && !e.pad.name.trim().is_empty();
            save = ui.add_enabled(ready, egui::Button::new(egui::RichText::new("Save").strong())).clicked();
            cancel = ui.button("Cancel").clicked();
        });
        ui.add_space(4.0);
        ui.label(
            "Each gamepad input takes any control of any joystick: press them on one device or on several, \
             they make one gamepad.",
        );
        ui.add_space(4.0);
        if let Some(text) = e.instruction() {
            ui.label(egui::RichText::new(text).size(16.0));
            ui.weak(
                "A stick or trigger: push it fully, then release it. A lever that stays where it is (throttle): \
                 push it fully, then Next.",
            );
            ui.horizontal(|ui| {
                if ui.button("Next").clicked() {
                    e.next();
                }
                if e.all && ui.button("Skip").clicked() {
                    e.advance();
                }
                if ui.button("Stop").clicked() {
                    e.stop();
                }
                if !e.note.is_empty() {
                    ui.colored_label(ui.visuals().warn_fg_color, &e.note);
                }
            });
        } else {
            ui.label("First release every control and put the levers (throttle) at their zero end.");
            ui.horizontal(|ui| {
                let left = INPUTS.iter().any(|(n, _)| !e.pad.inputs.contains_key(*n));
                if ui
                    .add_enabled(left, egui::Button::new("▶ Set them one by one"))
                    .on_hover_text("asks for each input not set yet: Skip the ones you do not need")
                    .clicked()
                {
                    e.start(0, true);
                }
                if ui.add_enabled(!e.pad.inputs.is_empty(), egui::Button::new("Clear all")).clicked() {
                    e.pad.inputs.clear();
                }
            });
        }
        ui.add_space(4.0);
        if devices.is_empty() {
            ui.weak("No joystick connected.");
        }
        for (key, axes, wheel) in &devices {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("🔌 {key}"));
                if *wheel {
                    ui.weak("(calibrated wheel: stays a wheel)");
                    return;
                }
                for v in axes {
                    ui.add(egui::ProgressBar::new((*v as f32 + 32768.0) / 65535.0).desired_width(50.0));
                }
            });
        }
        ui.add_space(6.0);
        let mut set = None;
        let mut clear = None;
        // the list scrolls, the instructions and their buttons stay
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("virtual-inputs").num_columns(3).striped(true).spacing([16.0, 4.0]).show(ui, |ui| {
                for (i, (name, label)) in INPUTS.iter().enumerate() {
                    let waiting = e.step == Some(i);
                    let row = ui.label(if waiting { egui::RichText::new(*label).strong() } else { egui::RichText::new(*label) });
                    // the input asked stays in sight
                    if waiting && e.all {
                        row.scroll_to_me(Some(egui::Align::Center));
                    }
                    match e.pad.inputs.get(*name) {
                        _ if waiting => ui.colored_label(ui.visuals().warn_fg_color, "press or push it…"),
                        Some(c) => ui.label(format!("{}: {}", c.device(), control_label(c))),
                        None => ui.weak("—"),
                    };
                    ui.horizontal(|ui| {
                        if ui.button("Set…").clicked() {
                            set = Some(i);
                        }
                        if e.pad.inputs.contains_key(*name) && ui.button("✖").on_hover_text("clear").clicked() {
                            clear = Some(*name);
                        }
                    });
                    ui.end_row();
                }
            });
        });
        if let Some(i) = set {
            e.start(i, false);
        }
        if let Some(name) = clear {
            e.pad.inputs.remove(name);
        }
        if save {
            let Some(mut e) = self.pad_editor.take() else { return };
            e.pad.name = e.pad.name.trim().to_string();
            for p in &mut self.priority {
                if p.guid == e.pad.entry() {
                    p.name = e.pad.name.clone();
                }
            }
            match self.virtual_pads.iter().position(|p| p.id == e.pad.id) {
                Some(i) => self.virtual_pads[i] = e.pad.clone(),
                None => self.virtual_pads.push(e.pad.clone()),
            }
            if e.new {
                self.in_every_game(&e.pad, true);
            } else {
                self.save_priority();
            }
            self.save_virtual_pads();
        } else if cancel {
            self.pad_editor = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(devices: &[(&str, &[i32])]) -> PadEditor {
        let mut e = PadEditor::new(VirtualPad::default(), true);
        for (d, axes) in devices {
            e.device(d, axes);
        }
        e.start(0, true);
        e
    }

    fn at(e: &mut PadEditor, name: &str) {
        while let Some(i) = e.step {
            if INPUTS[i].0 == name {
                return;
            }
            e.advance();
        }
        panic!("no step {name}");
    }

    fn axis(device: &str, axis: u8, rest: i32, full: i32) -> Option<Control> {
        Some(Control::Axis { device: device.into(), axis, rest, full })
    }

    fn get(e: &PadEditor, name: &str) -> Option<Control> {
        e.pad.inputs.get(name).cloned()
    }

    #[test]
    fn two_devices_one_gamepad() {
        let mut e = editor(&[("Stick", &[100, 0]), ("Panel", &[0, -32768])]);
        e.pressed("Stick", "hat0up".into());
        assert_eq!(e.step, Some(1));
        e.pressed("Stick", "hat0up".into());
        assert_eq!(e.step, Some(1), "already used");
        // the same button of the other device is another control
        e.pressed("Panel", "hat0up".into());
        assert_eq!(e.step, Some(2));
        at(&mut e, "+leftx");
        for v in [9000, 32767, 20000, 300] {
            e.axis_moved("Stick", 0, v);
        }
        // the left side is the same axis: not asked
        assert_eq!(e.step.map(|i| INPUTS[i].0), Some("+lefty"));
        assert_eq!(get(&e, "+leftx"), axis("Stick", 0, 100, 32767));
        assert_eq!(get(&e, "-leftx"), axis("Stick", 0, 100, -32567));
        // a lever that stays: Next, then its way back is not the next control
        at(&mut e, "+righty");
        for v in [-20000, 0, 32767] {
            e.axis_moved("Panel", 1, v);
        }
        e.next();
        assert_eq!(get(&e, "+righty"), axis("Panel", 1, -32768, 32767));
        assert_eq!(get(&e, "-righty"), None);
        at(&mut e, "a");
        for v in [10000, -32768] {
            e.axis_moved("Panel", 1, v);
        }
        assert_eq!(get(&e, "a"), None);
        e.pressed("Panel", "button0".into());
        assert_eq!(get(&e, "a"), Some(Control::Button { device: "Panel".into(), button: "button0".into() }));
        // one input alone, set again on the other device: nothing follows
        e.start(INPUTS.iter().position(|(n, _)| *n == "a").unwrap(), false);
        e.pressed("Stick", "button0".into());
        assert_eq!((e.step, get(&e, "a").unwrap().device()), (None, "Stick"));
    }

    #[test]
    fn digital_stick_first_event() {
        // Windows: the axes read 0 until their first event, here the joystick pushed up
        let mut e = editor(&[("Panel", &[0, 0])]);
        for v in [-32768, 128] {
            e.axis_moved("Panel", 1, v);
        }
        assert_eq!(get(&e, "dpup"), axis("Panel", 1, 0, -32768));
        for v in [32767, 128] {
            e.axis_moved("Panel", 1, v);
        }
        assert_eq!(get(&e, "dpdown"), axis("Panel", 1, 0, 32767));
    }

    #[test]
    fn trigger_first_event_is_its_rest() {
        let mut e = editor(&[("Pad", &[0])]);
        at(&mut e, "r2");
        for v in [-32768, -20000, 0, 32767, 10000, -32000] {
            e.axis_moved("Pad", 0, v);
        }
        assert_eq!(get(&e, "r2"), axis("Pad", 0, -32768, 32767));
    }
}
