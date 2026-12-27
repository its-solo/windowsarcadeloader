//! Virtual gamepads: gamepads the user makes in the GUI from the controls of one or several
//! joysticks (a flight stick, an arcade panel, a throttle, another gamepad), so every game's
//! gamepad mapping drives them.
//!
//! Machine-wide (`userprofiles/virtual-pads.yaml`): each has a name and, for each gamepad input,
//! a device's control. The same joysticks may be in several of them: the Players lists (every
//! game's, a game's own) say which ones play (`players::plan`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::USER_PROFILES;
use crate::mapping::{self, RawKey};
use crate::wheels::Pedal;

const FILE: &str = "virtual-pads.yaml";

/// An axis bound to a button presses it past this value (of 32767).
const PRESSED: i32 = 16000;

/// The gamepad inputs in the wizard's order: (name, label). A stick is its four directions.
pub const INPUTS: [(&str, &str); 28] = [
    ("dpup", "D-pad up"),
    ("dpdown", "D-pad down"),
    ("dpleft", "D-pad left"),
    ("dpright", "D-pad right"),
    ("+leftx", "Left stick right"),
    ("-leftx", "Left stick left"),
    ("+lefty", "Left stick down"),
    ("-lefty", "Left stick up"),
    ("+rightx", "Right stick right"),
    ("-rightx", "Right stick left"),
    ("+righty", "Right stick down"),
    ("-righty", "Right stick up"),
    ("a", "A"),
    ("b", "B"),
    ("x", "X"),
    ("y", "Y"),
    ("l1", "LB (L1)"),
    ("r1", "RB (R1)"),
    ("l2", "LT (L2)"),
    ("r2", "RT (R2)"),
    ("start", "Start"),
    ("back", "View (Back): coin"),
    ("l3", "L3: service"),
    ("r3", "R3: test"),
    ("paddle1", "Extra button 1 (paddle 1)"),
    ("paddle2", "Extra button 2 (paddle 2)"),
    ("paddle3", "Extra button 3 (paddle 3)"),
    ("paddle4", "Extra button 4 (paddle 4)"),
];

/// The sticks' axes and the triggers: the inputs with a range.
const AXES: [&str; 6] = ["leftx", "lefty", "rightx", "righty", "l2", "r2"];

/// A device's control: one way of an axis, or a button / hat direction (`button3`, `hat0up`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Control {
    Axis { device: String, axis: u8, rest: i32, full: i32 },
    Button { device: String, button: String },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VirtualPad {
    /// Its id in the Players lists (`entry`): kept when it is renamed.
    pub id: u64,
    pub name: String,
    /// Gamepad input (`INPUTS`) -> the control giving it.
    #[serde(default)]
    pub inputs: BTreeMap<String, Control>,
}

/// The virtual gamepads, in the order they were made.
pub type VirtualPads = Vec<VirtualPad>;

/// Raw inputs now, by device (`device_key`).
pub type RawState = HashMap<String, HashMap<RawKey, i32>>;

/// The Players lists' id prefix of a virtual gamepad (an SDL GUID is hexadecimal).
const ENTRY: &str = "virtual:";

/// The name of a device in the virtual gamepads: its joystick name, numbered when `used` (the
/// other devices' keys) has it already (two identical joysticks, in their connection order).
pub fn device_key<'a>(name: &str, used: impl Iterator<Item = &'a str> + Clone) -> String {
    let taken = |k: &str| used.clone().any(|u| u.eq_ignore_ascii_case(k));
    (1..).map(|n| if n == 1 { name.to_string() } else { format!("{name} #{n}") }).find(|k| !taken(k)).expect("a free key")
}

fn path(root: &Path) -> PathBuf {
    root.join(USER_PROFILES).join(FILE)
}

pub fn load(root: &Path) -> Result<VirtualPads> {
    let path = path(root);
    if !path.exists() {
        return Ok(VirtualPads::new());
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let pads: Option<VirtualPads> = serde_yaml_ng::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    Ok(pads.unwrap_or_default())
}

pub fn save(root: &Path, pads: &VirtualPads) -> Result<()> {
    let path = path(root);
    std::fs::create_dir_all(root.join(USER_PROFILES))?;
    let text = serde_yaml_ng::to_string(pads)?;
    std::fs::write(&path, format!("# Virtual gamepads (launcher GUI): gamepads made of the joysticks' controls\n{text}"))
        .with_context(|| format!("writing {}", path.display()))
}

/// A new virtual gamepad's id: never used before (the lists of the games may still name a deleted one).
pub fn new_id(pads: &VirtualPads) -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64);
    pads.iter().map(|p| p.id + 1).fold(now, u64::max)
}

impl Control {
    pub fn device(&self) -> &str {
        match self {
            Control::Axis { device, .. } | Control::Button { device, .. } => device,
        }
    }

    /// 0 (released)..=32767.
    fn value(&self, raw: &RawState) -> i32 {
        let Some(raw) = raw.get(self.device()) else { return 0 };
        match self {
            Control::Axis { axis, rest, full, .. } => {
                raw.get(&RawKey::JoyAxis(*axis)).map_or(0, |v| Pedal { axis: *axis, rest: *rest, full: *full }.value(*v))
            }
            Control::Button { button, .. } => {
                let Some(s) = mapping::parse_joy_source(button) else { return 0 };
                if s.pressed(raw.get(&s.key()).copied().unwrap_or(0)) { 32767 } else { 0 }
            }
        }
    }
}

impl VirtualPad {
    /// Its id in the Players lists.
    pub fn entry(&self) -> String {
        format!("{ENTRY}{}", self.id)
    }

    /// The devices it reads (`device_key`).
    pub fn devices(&self) -> BTreeSet<&str> {
        self.inputs.values().map(Control::device).collect()
    }

    /// A device's axes when it is opened. On Windows an axis reads 0 until its first event: a
    /// lever or trigger resting elsewhere is then released, not half pressed.
    pub fn initial(&self, key: &str, axes: impl Iterator<Item = i32>) -> HashMap<RawKey, i32> {
        axes.enumerate()
            .filter(|&(i, v)| {
                let away = |c: &Control| matches!(c, Control::Axis { device, axis, rest, .. } if device == key && *axis as usize == i && rest.abs() > 8000);
                v != 0 || !self.inputs.values().any(away)
            })
            .map(|(i, v)| (RawKey::JoyAxis(i as u8), v))
            .collect()
    }

    /// Every gamepad input it has, by source name (`a`, `leftx`, `r2`): buttons 0/1, sticks
    /// -32768..=32767, triggers 0..=32767.
    pub fn values(&self, raw: &RawState) -> Vec<(&'static str, i32)> {
        let half = |name: &str| self.inputs.get(name).map(|c| c.value(raw));
        let mut out = Vec::new();
        for axis in AXES {
            if let Some(v) = half(axis) {
                out.push((axis, v));
            }
            let (plus, minus) = (half(&format!("+{axis}")), half(&format!("-{axis}")));
            if plus.is_some() || minus.is_some() {
                let (p, m) = (plus.unwrap_or(0), minus.unwrap_or(0));
                out.push((axis, if m > p { -m - (m == 32767) as i32 } else { p }));
            }
        }
        for (name, _) in INPUTS {
            if name.starts_with(['+', '-']) || AXES.contains(&name) {
                continue;
            }
            if let Some(v) = half(name) {
                out.push((name, (v > PRESSED) as i32));
            }
        }
        out
    }

    /// The same as the gamepad's raw keys (`mapping`).
    pub fn keys(&self, raw: &RawState) -> Vec<(RawKey, i32)> {
        self.values(raw).into_iter().filter_map(|(n, v)| Some((mapping::parse_pad_source(n)?.key(), v))).collect()
    }
}

/// Whether a source name of `VirtualPad::values` is an axis.
pub fn is_axis(name: &str) -> bool {
    AXES.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(inputs: &[(&str, Control)]) -> VirtualPad {
        VirtualPad { id: 1, name: "Test".into(), inputs: inputs.iter().map(|(n, c)| (n.to_string(), c.clone())).collect() }
    }

    fn axis(device: &str, axis: u8, rest: i32, full: i32) -> Control {
        Control::Axis { device: device.into(), axis, rest, full }
    }

    fn button(device: &str, button: &str) -> Control {
        Control::Button { device: device.into(), button: button.into() }
    }

    #[test]
    fn every_input_is_a_gamepad_source() {
        for (name, _) in INPUTS {
            assert!(mapping::parse_pad_source(name).is_some(), "{name}");
        }
    }

    #[test]
    fn controls_of_two_devices() {
        let p = pad(&[
            ("+leftx", axis("Stick", 0, 0, 32767)),
            ("-leftx", axis("Stick", 0, 0, -32768)),
            ("+lefty", button("Stick", "hat0down")),
            ("-lefty", button("Stick", "hat0up")),
            ("r2", axis("Panel", 2, -32768, 32767)),
            ("a", button("Panel", "button3")),
            ("dpup", axis("Panel", 4, 0, -32768)),
        ]);
        assert_eq!(p.devices().into_iter().collect::<Vec<_>>(), ["Panel", "Stick"]);
        let mut raw = RawState::new();
        assert!(p.values(&raw).iter().all(|(_, v)| *v == 0));
        let mut get = |d: &str, key, v, n: &str| {
            raw.entry(d.into()).or_default().insert(key, v);
            p.values(&raw).into_iter().find(|(m, _)| *m == n).unwrap().1
        };
        assert_eq!(get("Stick", RawKey::JoyAxis(0), -32768, "leftx"), -32768);
        assert_eq!(get("Stick", RawKey::JoyAxis(0), 32767, "leftx"), 32767);
        assert_eq!(get("Stick", RawKey::JoyHat(0), 1, "lefty"), -32768);
        assert_eq!(get("Stick", RawKey::JoyHat(0), 4, "lefty"), 32767);
        assert_eq!(get("Panel", RawKey::JoyAxis(2), 32767, "r2"), 32767);
        assert_eq!(get("Stick", RawKey::JoyButton(3), 1, "a"), 0, "the other device's button 3");
        assert_eq!(get("Panel", RawKey::JoyButton(3), 1, "a"), 1);
        assert_eq!(get("Panel", RawKey::JoyAxis(4), -32768, "dpup"), 1);
    }

    #[test]
    fn unread_lever_is_released() {
        let p = pad(&[("r2", axis("D", 1, -32768, 32767)), ("+leftx", axis("D", 0, 0, 32767))]);
        let state = |v: [i32; 2]| RawState::from([("D".to_string(), p.initial("D", v.into_iter()))]);
        assert!(p.values(&state([0, 0])).iter().all(|(_, v)| *v == 0));
        assert!(p.values(&state([0, 32767])).contains(&("r2", 32767)));
    }

    #[test]
    fn identical_devices_are_numbered() {
        assert_eq!(device_key("Pad", ["Other"].into_iter()), "Pad");
        assert_eq!(device_key("Pad", ["Pad"].into_iter()), "Pad #2");
        assert_eq!(device_key("Pad", ["Pad #2"].into_iter()), "Pad");
    }

    #[test]
    fn yaml_round_trip() {
        let pads = vec![pad(&[("+leftx", axis("S", 0, 0, 32767)), ("a", button("P", "button0"))])];
        let text = serde_yaml_ng::to_string(&pads).unwrap();
        assert_eq!(serde_yaml_ng::from_str::<VirtualPads>(&text).unwrap(), pads);
    }
}
