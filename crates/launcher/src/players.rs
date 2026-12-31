//! Players of the SDL devices (gamepads, wheels): which one is P1, P2...
//!
//! By default the frontend's order: Batocera's generator passes its players' evdev nodes in
//! `WAL_PLAYER_PADS` (`;` separated, P1 first), the devices it does not list follow in SDL's
//! order. A priority list set in the GUI (`userprofiles/players.yaml`, machine-wide, by SDL GUID)
//! goes first: its connected devices take P1, P2... in its order, the others follow. Devices
//! sharing a GUID (two identical pads) take that GUID's entries in the frontend's order.
//!
//! A wheel is always P1 (a second wheel takes the first free player), and the first gamepad
//! joins it there: the wheel's player navigates the menus and presses the cabinet buttons with
//! it. The other devices take the first free player.
//!
//! A game may have its own list (`input.players`, set in its Players tab): it goes before every
//! game's. An entry of a list may be pinned to a player (`player`): its device is always that
//! one, even a wheel, or with P1 absent; the others take the players left. The virtual gamepads (`virtual_pad.rs`) play when they are in one of the lists, once
//! each of their devices is connected and in nothing before them: a device plays once.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use wal_protocol::MAX_PLAYERS;

use crate::config::USER_PROFILES;
use crate::virtual_pad::VirtualPad;

const FILE: &str = "players.yaml";
const POINTERS_FILE: &str = "pointers.yaml";

/// The frontend's player order: evdev device nodes, P1 first.
pub const ORDER_ENV: &str = "WAL_PLAYER_PADS";

/// An entry of the priority list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pad {
    /// SDL GUID (`virtual:<id>`: a virtual gamepad): what the entry matches.
    pub guid: String,
    /// The device's name when added (shown in the GUI).
    pub name: String,
    /// The player its device always is (1: P1), none: the next one in the list's order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<usize>,
}

impl Pad {
    pub fn new(guid: String, name: String) -> Pad {
        Pad { guid, name, player: None }
    }

    /// The pinned player, 0 first.
    pub fn pin(&self) -> Option<usize> {
        self.player.filter(|p| (1..=MAX_PLAYERS).contains(p)).map(|p| p - 1)
    }
}

/// The priority list, P1 first.
pub type Priority = Vec<Pad>;

/// A connected device, for the ordering.
pub struct Device<T> {
    pub key: T,
    pub guid: String,
    /// Its evdev node.
    pub path: Option<String>,
}

fn path(root: &Path, file: &str) -> PathBuf {
    root.join(USER_PROFILES).join(file)
}

/// The gamepads' priority list.
pub fn load(root: &Path) -> Result<Priority> {
    load_file(root, FILE)
}

pub fn save(root: &Path, list: &Priority) -> Result<()> {
    save_file(root, FILE, list, "# Player priority (launcher GUI): P1 first, by SDL GUID")
}

/// The lightguns' and mice's priority list (`guid`: their USB `vendor:product` id).
pub fn load_pointers(root: &Path) -> Result<Priority> {
    load_file(root, POINTERS_FILE)
}

pub fn save_pointers(root: &Path, list: &Priority) -> Result<()> {
    save_file(root, POINTERS_FILE, list, "# Lightgun and mouse priority (launcher GUI): P1 first, by USB vendor:product")
}

fn load_file(root: &Path, file: &str) -> Result<Priority> {
    let path = path(root, file);
    if !path.exists() {
        return Ok(Priority::new());
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let list: Option<Priority> = serde_yaml_ng::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    Ok(list.unwrap_or_default())
}

fn save_file(root: &Path, file: &str, list: &Priority, header: &str) -> Result<()> {
    let path = path(root, file);
    if list.is_empty() {
        if path.exists() {
            std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
        }
        return Ok(());
    }
    std::fs::create_dir_all(root.join(USER_PROFILES))?;
    let text = serde_yaml_ng::to_string(list)?;
    std::fs::write(&path, format!("{header}\n{text}")).with_context(|| format!("writing {}", path.display()))
}

/// The frontend's order (`WAL_PLAYER_PADS`).
pub fn frontend_order() -> Vec<String> {
    std::env::var(ORDER_ENV)
        .map(|v| v.split(';').filter(|p| !p.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// Whether a mouse whose USB device is first a keyboard is a player's pointer: a wireless
/// receiver's (Logitech Unifying: the keyboard and the mouse paired with it are one USB device,
/// the keyboard first), or the only pointer (`alone`). Else a keyboard's macro node (a Razer
/// BlackWidow's), which never moves.
pub fn keyboard_mouse_plays(name: &str, alone: bool) -> bool {
    let name = name.to_ascii_lowercase();
    alone || ["receiver", "dongle", "2.4g"].iter().any(|w| name.contains(w))
}

/// `devices` (in the system's order) and their players (0 first), sorted by player: the pinned
/// ones of the priority list on theirs, the others on the players left, in the list's order. A
/// device beyond the last player is left out.
pub fn assign<T: Copy>(devices: &[Device<T>], priority: &[Pad]) -> Vec<(usize, T)> {
    let ordered = order(devices, priority, &[]);
    let mut out: Vec<(usize, T)> = ordered.iter().filter_map(|&(k, pin)| Some((pin?, k))).collect();
    for (key, _) in ordered.iter().filter(|(_, pin)| pin.is_none()) {
        let Some(player) = (0..MAX_PLAYERS).find(|p| !out.iter().any(|(t, _)| t == p)) else { break };
        out.push((player, *key));
    }
    // stable: two devices pinned to one player stay in the list's order
    out.sort_by_key(|(p, _)| *p);
    out
}

/// `devices` (in SDL's order) in player order, with their pinned player: the priority list's,
/// then the frontend's.
fn order<T: Copy>(devices: &[Device<T>], priority: &[Pad], frontend: &[String]) -> Vec<(T, Option<usize>)> {
    let rank = |d: &Device<T>| d.path.as_ref().and_then(|p| frontend.iter().position(|f| f == p)).unwrap_or(usize::MAX);
    let mut base: Vec<&Device<T>> = devices.iter().collect();
    // stable: unlisted devices keep SDL's order
    base.sort_by_key(|d| rank(d));
    let mut out = Vec::with_capacity(base.len());
    for pad in priority {
        if let Some(i) = base.iter().position(|d| d.guid.eq_ignore_ascii_case(&pad.guid)) {
            out.push((base.remove(i).key, pad.pin()));
        }
    }
    out.extend(base.iter().map(|d| (d.key, None)));
    out
}

/// The player of a device added after `taken` (the players of the devices there, and whether
/// each is a wheel): P1 for a wheel, or a gamepad, while P1 has none of its kind and the other
/// kind is there or not, else the first free one.
pub fn next_player(wheel: bool, taken: &[(usize, bool)]) -> usize {
    let on_p1 = |kind: bool| taken.iter().any(|&(p, w)| p == 0 && w == kind);
    if !on_p1(wheel) && (wheel || on_p1(true)) {
        return 0;
    }
    (0..MAX_PLAYERS).find(|p| !taken.iter().any(|(t, _)| t == p)).unwrap_or(MAX_PLAYERS)
}

/// A connected device, for `plan`.
pub struct Present<T> {
    pub device: Device<T>,
    /// Its name in the virtual gamepads (`virtual_pad::device_key`).
    pub name: String,
    /// It may be a virtual gamepad's (not a calibrated wheel, nor mapped by the game itself).
    pub joins: bool,
}

/// What plays as one controller.
#[derive(Clone, Debug, PartialEq)]
pub enum Unit<T> {
    Device(T),
    /// A virtual gamepad (its index) and its devices.
    Virtual(usize, Vec<T>),
}

/// The pinned player of a device plugged during the game: its id's first entry not taken by an
/// identical device there (`there`: the ids and players of the devices playing).
pub fn pin_left(guid: &str, lists: [&[Pad]; 2], there: &[(String, usize)]) -> Option<usize> {
    let mut entries: Vec<&Pad> = lists.into_iter().flatten().filter(|p| p.guid.eq_ignore_ascii_case(guid)).collect();
    for (_, player) in there.iter().filter(|(g, _)| g.eq_ignore_ascii_case(guid)) {
        let own = entries.iter().position(|e| e.pin() == Some(*player));
        if let Some(i) = own.or_else(|| entries.iter().position(|e| e.pin().is_none())) {
            entries.remove(i);
        }
    }
    entries.first().and_then(|e| e.pin())
}

/// The controllers and their pinned player: the pinned ones first (the others then take the
/// players left), then in player order: the lists' (the game's own first, then every game's),
/// then the other devices in the frontend's order. Each device is in one of them.
pub fn plan<T: Copy + PartialEq>(devices: &[Present<T>], pads: &[VirtualPad], lists: [&[Pad]; 2], frontend: &[String]) -> Vec<(Unit<T>, Option<usize>)> {
    let rank = |d: &Present<T>| d.device.path.as_ref().and_then(|p| frontend.iter().position(|f| f == p)).unwrap_or(usize::MAX);
    let mut free: Vec<&Present<T>> = devices.iter().collect();
    // stable: unlisted devices keep SDL's order
    free.sort_by_key(|d| rank(d));
    let mut out = Vec::new();
    for entry in lists.into_iter().flatten() {
        if let Some(i) = pads.iter().position(|p| p.entry() == entry.guid) {
            let names = pads[i].devices();
            let members: Vec<T> = free.iter().filter(|d| d.joins && names.contains(d.name.as_str())).map(|d| d.device.key).collect();
            if !names.is_empty() && members.len() == names.len() {
                free.retain(|d| !members.contains(&d.device.key));
                out.push((Unit::Virtual(i, members), entry.pin()));
            }
        } else if let Some(i) = free.iter().position(|d| d.device.guid.eq_ignore_ascii_case(&entry.guid)) {
            out.push((Unit::Device(free.remove(i).device.key), entry.pin()));
        }
    }
    out.extend(free.iter().map(|d| (Unit::Device(d.device.key), None)));
    // stable
    out.sort_by_key(|(_, pin)| pin.is_none());
    out
}

/// A device's SDL joystick name (SDL initialized).
pub fn sdl_name(id: u32) -> String {
    let n = unsafe { sdl3::sys::joystick::SDL_GetJoystickNameForID(sdl3::sys::joystick::SDL_JoystickID(id)) };
    if n.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy().into_owned() }
}

/// The community's gamepad mappings (github.com/mdqinc/SDL_GameControllerDB, zlib license):
/// many more controllers than SDL's own list.
const GAMEPAD_DB: &str = include_str!("../gamecontrollerdb/gamecontrollerdb.txt");

/// Gives SDL the community's mappings, before the devices are opened. They replace SDL's own;
/// `SDL_GAMECONTROLLERCONFIG` (the user's, Batocera's) still wins over them. The mappings added.
pub fn load_gamepad_db(gamepads: &sdl3::GamepadSubsystem) -> i32 {
    gamepads.load_mappings_from_read(&mut GAMEPAD_DB.as_bytes()).unwrap_or_else(|e| {
        eprintln!("input: gamecontrollerdb: {e}");
        0
    })
}

/// Whether SDL knows a device as a wheel (SDL initialized).
pub fn sdl_is_wheel(id: u32) -> bool {
    let t = unsafe { sdl3::sys::joystick::SDL_GetJoystickTypeForID(sdl3::sys::joystick::SDL_JoystickID(id)) };
    t == sdl3::sys::joystick::SDL_JOYSTICK_TYPE_WHEEL
}

/// The SDL GUID of a device (SDL initialized).
pub fn sdl_guid(id: u32) -> String {
    let guid = unsafe { sdl3::sys::joystick::SDL_GetJoystickGUIDForID(sdl3::sys::joystick::SDL_JoystickID(id)) };
    let mut buf = [0 as std::ffi::c_char; 33];
    unsafe {
        sdl3::sys::guid::SDL_GUIDToString(guid, buf.as_mut_ptr(), buf.len() as i32);
        std::ffi::CStr::from_ptr(buf.as_ptr())
    }
    .to_string_lossy()
    .into_owned()
}

/// The device node of a device (`/dev/input/eventN` on Linux).
pub fn sdl_path(id: u32) -> Option<String> {
    let p = unsafe { sdl3::sys::joystick::SDL_GetJoystickPathForID(sdl3::sys::joystick::SDL_JoystickID(id)) };
    (!p.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receivers_mouse_plays_a_keyboards_macro_node_does_not() {
        assert!(keyboard_mouse_plays("USB Receiver", false));
        assert!(keyboard_mouse_plays("Logitech USB Receiver Mouse", false));
        assert!(!keyboard_mouse_plays("Razer BlackWidow Lite", false));
        assert!(keyboard_mouse_plays("mouse", true));
    }

    fn dev(key: u32, guid: &str, path: &str) -> Device<u32> {
        Device { key, guid: guid.into(), path: Some(path.into()) }
    }

    fn pad(guid: &str) -> Pad {
        Pad::new(guid.into(), String::new())
    }

    fn pinned(guid: &str, player: usize) -> Pad {
        Pad { player: Some(player), ..pad(guid) }
    }

    /// Without the pinned players.
    fn order(devices: &[Device<u32>], priority: &[Pad], frontend: &[String]) -> Vec<u32> {
        super::order(devices, priority, frontend).into_iter().map(|(k, _)| k).collect()
    }

    fn plan(devices: &[Present<u32>], pads: &[VirtualPad], lists: [&[Pad]; 2], frontend: &[String]) -> Vec<Unit<u32>> {
        super::plan(devices, pads, lists, frontend).into_iter().map(|(u, _)| u).collect()
    }

    #[test]
    fn pinned_pointers() {
        let (a, b, c) = (dev(1, "aa", "/e1"), dev(2, "bb", "/e2"), dev(3, "cc", "/e3"));
        let list = [pinned("aa", 1), pinned("bb", 2)];
        // issue #160: gun 1 unplugged, gun 2 stays P2
        assert_eq!(assign(&[b], &list), [(1, 2)]);
        // an unlisted device takes the player left
        let b = dev(2, "bb", "/e2");
        assert_eq!(assign(&[b, c], &list), [(0, 3), (1, 2)]);
        // pins first, whatever the list's order; the same player for two devices
        let all = || [dev(1, "aa", "/e1"), dev(2, "bb", "/e2"), dev(3, "cc", "/e3")];
        assert_eq!(assign(&all(), &[pad("cc"), pinned("aa", 1)]), [(0, 1), (1, 3), (2, 2)]);
        assert_eq!(assign(&all(), &[pinned("cc", 2), pinned("aa", 2)]), [(0, 2), (1, 3), (1, 1)]);
        // the game's own list (first) over every game's; not a player: not pinned
        assert_eq!(assign(&[a], &[pad("aa"), pinned("aa", 2)]), [(0, 1)]);
        assert_eq!(assign(&all()[..1], &[pinned("aa", 9)]), [(0, 1)]);
        let many: Vec<_> = (0..6).map(|i| dev(i, "dd", "/e")).collect();
        assert_eq!(assign(&many, &[]).len(), MAX_PLAYERS);
    }

    #[test]
    fn pinned_gamepads() {
        let present = |key, guid: &str| Present { device: dev(key, guid, "/e"), name: String::new(), joins: true };
        let devices = [present(1, "aa"), present(2, "bb")];
        // the pinned ones first, added before the others take a player
        let units = super::plan(&devices, &[], [&[], &[pad("aa"), pinned("bb", 1)]], &[]);
        assert_eq!(units, [(Unit::Device(2), Some(0)), (Unit::Device(1), None)]);
        // a game's own entry over every game's
        let units = super::plan(&devices[1..], &[], [&[pinned("bb", 3)], &[pinned("bb", 1)]], &[]);
        assert_eq!(units, [(Unit::Device(2), Some(2))]);
    }

    #[test]
    fn replugged_identical_gamepads() {
        let list = [pinned("aa", 1), pinned("aa", 2)];
        let there = |p: &[usize]| p.iter().map(|p| ("AA".to_string(), *p)).collect::<Vec<_>>();
        assert_eq!(pin_left("aa", [&[], &list], &there(&[])), Some(0));
        assert_eq!(pin_left("aa", [&[], &list], &there(&[0])), Some(1));
        assert_eq!(pin_left("aa", [&[], &list], &there(&[1])), Some(0));
        assert_eq!(pin_left("aa", [&[], &list], &there(&[0, 1])), None);
        assert_eq!(pin_left("bb", [&[], &list], &there(&[])), None);
    }

    #[test]
    fn pins_in_the_file() {
        let old: Priority = serde_yaml_ng::from_str("- {guid: aa, name: A}").unwrap();
        assert_eq!(old, [Pad::new("aa".into(), "A".into())]);
        assert!(!serde_yaml_ng::to_string(&old).unwrap().contains("player"));
        let list = vec![pinned("aa", 2)];
        assert_eq!(serde_yaml_ng::from_str::<Priority>(&serde_yaml_ng::to_string(&list).unwrap()).unwrap(), list);
    }

    #[test]
    fn frontend_then_priority() {
        let devices = [dev(1, "aa", "/e1"), dev(2, "bb", "/e2"), dev(3, "cc", "/e3")];
        let frontend = ["/e3".to_string(), "/e1".to_string()];
        // no list: the frontend's order, unlisted devices last
        assert_eq!(order(&devices, &[], &frontend), [3, 1, 2]);
        assert_eq!(order(&devices, &[], &[]), [1, 2, 3]);
        // the list first, then the frontend's order; entries not connected skipped
        assert_eq!(order(&devices, &[pad("bb"), pad("zz")], &frontend), [2, 3, 1]);
        assert_eq!(order(&devices, &[pad("BB"), pad("aa")], &frontend), [2, 1, 3]);
    }

    #[test]
    fn virtual_gamepads_of_the_lists() {
        use crate::virtual_pad::Control;
        let vpad = |id: u64, devices: &[&str]| VirtualPad {
            id,
            name: String::new(),
            inputs: devices.iter().enumerate().map(|(i, d)| (format!("{i}"), Control::Button { device: d.to_string(), button: "button0".into() })).collect(),
        };
        // the same joysticks in two of them
        let pads = [vpad(1, &["Stick", "Panel"]), vpad(2, &["Panel"])];
        let device = |key, name: &str| Present { device: dev(key, name, &format!("/e{key}")), name: name.into(), joins: true };
        let all = || vec![device(1, "Pad"), device(2, "Stick"), device(3, "Panel")];
        let (flight, arcade) = (pad("virtual:1"), pad("virtual:2"));
        let both = [flight.clone(), arcade.clone()];
        use Unit::*;
        // in no list: the devices themselves
        assert_eq!(plan(&all(), &pads, [&[], &[]], &[]), [Device(1), Device(2), Device(3)]);
        // the first of the list has the panel, the second one does not play
        assert_eq!(plan(&all(), &pads, [&[], &both], &[]), [Virtual(0, vec![2, 3]), Device(1)]);
        // the game's own list first: the other one, the stick left alone
        assert_eq!(plan(&all(), &pads, [&[arcade.clone()], &both], &[]), [Virtual(1, vec![3]), Device(1), Device(2)]);
        // the stick unplugged: the next one of the list plays
        assert_eq!(plan(&all()[..0], &pads, [&[], &both], &[]), []);
        let mut no_stick = all();
        no_stick.remove(1);
        assert_eq!(plan(&no_stick, &pads, [&[], &both], &[]), [Virtual(1, vec![3]), Device(1)]);
        // a device listed before it, or the game's own mapping of it
        assert_eq!(plan(&all(), &pads, [&[pad("panel")], &[flight.clone()]], &[]), [Device(3), Device(1), Device(2)]);
        let mut own = all();
        own[1].joins = false;
        assert_eq!(plan(&own, &pads, [&[], &[flight]], &[]), [Device(1), Device(2), Device(3)]);
    }

    #[test]
    fn gamepad_joins_wheel_on_p1() {
        // wheel P1, then a pad joins it, the next pad P2
        assert_eq!(next_player(true, &[]), 0);
        assert_eq!(next_player(false, &[(0, true)]), 0);
        assert_eq!(next_player(false, &[(0, true), (0, false)]), 1);
        // pads first: the wheel joins P1 all the same, the next pad P3
        assert_eq!(next_player(false, &[]), 0);
        assert_eq!(next_player(false, &[(0, false)]), 1);
        assert_eq!(next_player(true, &[(0, false), (1, false)]), 0);
        assert_eq!(next_player(false, &[(0, false), (1, false), (0, true)]), 2);
        // a second wheel does not share P1
        assert_eq!(next_player(true, &[(0, true)]), 1);
    }

    #[test]
    fn same_guid_by_frontend_order() {
        let devices = [dev(1, "aa", "/e1"), dev(2, "bb", "/e2"), dev(3, "aa", "/e3")];
        let frontend = ["/e3".to_string(), "/e2".to_string(), "/e1".to_string()];
        assert_eq!(order(&devices, &[pad("aa")], &frontend), [3, 2, 1]);
        assert_eq!(order(&devices, &[pad("aa"), pad("aa")], &frontend), [3, 1, 2]);
        assert_eq!(order(&devices, &[pad("aa"), pad("aa")], &[]), [1, 3, 2]);
    }
}
