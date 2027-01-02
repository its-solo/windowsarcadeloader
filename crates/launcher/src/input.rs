//! Physical input devices: SDL3 gamepads/joysticks/wheels, evdev keyboards, lightguns and
//! mice (`guns.rs`).
//!
//! Every device is a [`DeviceState`] bound to a player; the hub merges them into the
//! virtual arcade sticks. A wheel calibrated in the GUI (`wheels.rs`) is read as a gamepad:
//! its raw axes and buttons become gamepad ones, the game's gamepad mapping drives it. Force feedback outputs of the game go back to the player's devices:
//! wheels through evdev (`ffb.rs`), gamepads as SDL rumble.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use sdl3::event::Event;
use sdl3::gamepad::Gamepad;
use sdl3::joystick::{HatState, Joystick, JoystickId};
use sdl3::{GamepadSubsystem, JoystickSubsystem};
use wal_protocol::{Axis, InputFrame, MAX_PLAYERS, Output, StickState, output};

use crate::config::{DeviceConfig, Profile};
use crate::ffb;
use crate::guns::{self, PointerEvent};
use crate::mapping::{self, DeviceState, Mapping, RawKey, Source, Target};
use crate::pad_layout;
use crate::players;
use crate::virtual_pad::{self, RawState, VirtualPad};
use crate::wheels::{self, Calibration, Wheels};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum DevKey {
    Sdl(u32),
    Keyboard(usize),
    Pointer(usize),
    /// A virtual gamepad (`Hub::virtuals`).
    Virtual(usize),
}

enum Handle {
    Pad(Gamepad),
    Joy(#[allow(dead_code)] Joystick),
    /// A calibrated wheel: its raw events read as a gamepad's.
    Wheel(#[allow(dead_code)] Joystick, Calibration),
    /// A device of a virtual gamepad (its index in `Hub::virtuals`), read raw.
    Member(Joystick, usize),
}

/// A device unplugged during the game: its name and player, for its return.
struct Left {
    guid: String,
    /// Its port (`place`).
    place: String,
    /// Its name in the virtual gamepads.
    key: String,
    /// Its player (none: a virtual gamepad's device), and whether it was read as a wheel.
    player: Option<(usize, bool)>,
}

/// The device unplugged that a plugged one is: the one of its port, else the first one of its id.
fn returning(left: &[Left], guid: &str, place: &str) -> Option<usize> {
    let same = |l: &&Left| l.guid == guid;
    left.iter().position(|l| same(&l) && l.place == place).or_else(|| left.iter().position(|l| same(&l)))
}

/// Where a device is plugged: on Linux its port and serial number (an `eventN` path changes), its
/// path on Windows.
fn place(path: &str) -> String {
    #[cfg(unix)]
    if let Some(node) = path.strip_prefix("/dev/input/") {
        let read = |f: &str| std::fs::read_to_string(format!("/sys/class/input/{node}/device/{f}")).unwrap_or_default();
        return format!("{} {}", read("phys").trim(), read("uniq").trim());
    }
    path.to_string()
}

/// A virtual gamepad playing, and the raw state of its devices.
struct Virtual {
    pad: VirtualPad,
    raw: RawState,
}

/// A gamepad's force feedback state (constant force, vibration), played as rumble.
#[derive(Default, Clone, Copy, PartialEq)]
struct Rumble {
    constant: i32,
    vibration: i32,
}

/// `ffb.pad_fade_ms`: a gamepad's rumble from the changes of the constant force only. What the
/// force held lately (`held`, a low-pass filter) is taken off it: a bump is felt whole, the
/// centering of a turn fades out.
struct Fade {
    force: f32,
    held: f32,
    at: Instant,
    /// The level played last, and when (a pad takes only so many reports a second).
    played: i32,
    played_at: Option<Instant>,
}

impl Fade {
    /// Weaker rests (a centering force's ripple) are not played.
    const FLOOR: f32 = output::FFB_MAX as f32 * 0.25;
    const INTERVAL: Duration = Duration::from_millis(16);

    fn new(now: Instant) -> Fade {
        Fade { force: 0.0, held: 0.0, at: now, played: 0, played_at: None }
    }

    fn advance(&mut self, now: Instant, fade_ms: u32) {
        let ms = now.saturating_duration_since(self.at).as_secs_f32() * 1000.0;
        // three time constants: 95 % gone after fade_ms
        self.held += (self.force - self.held) * (1.0 - (-3.0 * ms / fade_ms.max(1) as f32).exp());
        self.at = now;
    }

    fn set(&mut self, force: i32, now: Instant, fade_ms: u32) {
        self.advance(now, fade_ms);
        self.force = force as f32;
    }

    /// The level to play now, if it is another one.
    fn level(&mut self, now: Instant, fade_ms: u32) -> Option<i32> {
        self.advance(now, fade_ms);
        let rest = (self.force - self.held).abs();
        let level = if rest < Self::FLOOR { 0 } else { (rest as i32).min(output::FFB_MAX) };
        if level == self.played || self.played_at.is_some_and(|t| now.saturating_duration_since(t) < Self::INTERVAL) {
            return None;
        }
        (self.played, self.played_at) = (level, Some(now));
        Some(level)
    }
}

/// Plays a gamepad's rumble. Refreshed by the game every second: it lasts a bit longer.
fn play_rumble(handle: &mut Handle, r: Rumble, gain: i64) {
    let scale = |v: i32| (v.min(output::FFB_MAX) as i64 * 0xFFFF / output::FFB_MAX as i64 * gain / 100) as u16;
    match handle {
        Handle::Pad(pad) => _ = pad.set_rumble(scale(r.vibration), scale(r.constant), 1500),
        Handle::Member(joy, _) => _ = joy.set_rumble(scale(r.vibration), scale(r.constant), 1500),
        _ => {}
    }
}

pub struct Hub<'a> {
    config: &'a Profile,
    gamepad_map: Mapping,
    /// The gamepad table before the button layout, and the machine's layouts (per controller).
    gamepad_table: crate::config::MapTable,
    layouts: pad_layout::Settings,
    /// Calibrated wheels' mapping: `input.wheel` over `input.gamepad`.
    wheel_map: Mapping,
    /// Wheel calibrations (`userprofiles/wheels.yaml`).
    calibrations: Wheels,
    /// The virtual gamepads made in the GUI, the players' lists (this game's, every game's).
    virtual_pads: Vec<VirtualPad>,
    lists: [players::Priority; 2],
    /// The virtual gamepads playing.
    virtuals: Vec<Virtual>,
    /// The connected devices' names in the virtual gamepads, by SDL id.
    keys_of: BTreeMap<u32, String>,
    /// The connected devices' SDL GUID and port, by SDL id, and the devices unplugged.
    places: HashMap<u32, (String, String)>,
    left: Vec<Left>,
    exit_sources: Vec<Source>,
    /// evdev key codes quitting the game.
    exit_keys: Vec<u16>,
    devices: HashMap<DevKey, DeviceState>,
    handles: HashMap<u32, Handle>,
    wheels: HashMap<u32, ffb::Wheel>,
    rumbles: HashMap<u32, Rumble>,
    fades: HashMap<u32, Fade>,
    /// The SDL devices read as wheels (always P1, with the first gamepad).
    wheel_ids: HashSet<u32>,
    _sdl: sdl3::Sdl,
    gamepads: GamepadSubsystem,
    joysticks: JoystickSubsystem,
    pump: sdl3::EventPump,
    keys: Option<Receiver<(u16, i32)>>,
    pointers: Option<Receiver<PointerEvent>>,
    pub exit_requested: bool,
    pub border: Option<(wal_protocol::border::Border, [u32; 2])>,
    border_aim: HashMap<usize, ([i32; 2], bool, Option<Instant>)>,
    /// Keyboards' ramped stick axes per player (`input.keyboard_ramp_ms`), and when they moved.
    ramped: [[i16; Axis::COUNT]; MAX_PLAYERS],
    /// The gamepad pointer (`input.pad_pointer`).
    pointer: Option<PadPointer>,
    /// The pointers that are lightguns (`DevKey::Pointer`), and who aims of a player's mouse and
    /// gamepads.
    lightguns: HashSet<usize>,
    mouse_or_stick: [MouseOrStick; MAX_PLAYERS],
    /// The finger on a gamepad's touchpad: (joystick, place).
    pad_touch: Option<(u32, (u16, u16))>,
    last_frame: Instant,
    /// Print device events (input test mode).
    pub verbose: bool,
}

impl<'a> Hub<'a> {
    /// The game's profile.
    pub fn profile(&self) -> &'a Profile {
        self.config
    }

    pub fn new(config: &'a Profile) -> Result<Self> {
        // the left stick on the d-pad's directions when it drives nothing else
        let mut gamepad = config.input.gamepad.clone();
        gamepad.extend(mapping::stick_dpad(&gamepad, |t| config.uses(t)));
        // and the d-pad on the steering (encoders without a stick)
        gamepad.extend(mapping::dpad_steering(&gamepad, |t| config.uses(t)));
        // the machine's button layout (modern, classic, custom) over the tables' reference one
        let layouts = if config.input.pad_layout {
            pad_layout::load(&config.root).unwrap_or_else(|e| {
                eprintln!("input: {e:#}");
                pad_layout::Settings::default()
            })
        } else {
            // the game's buttons are physical choices: the reference layout, as written
            eprintln!("input: gamepad button layout off for this game (input.pad_layout: false)");
            pad_layout::Settings::reference()
        };
        let gamepad_map = mapping::compile(&layouts.all.apply(&gamepad), mapping::parse_pad_source).context("input.gamepad")?;
        let gamepad_table = gamepad;
        let mut wheel = mapping::wheel_table(&config.input.gamepad, &config.input.wheel);
        wheel.extend(mapping::stick_dpad(&wheel, |t| config.uses(t)));
        let wheel_map = mapping::compile(&wheel, mapping::parse_pad_source).context("input.wheel")?;
        let exit_sources = config
            .input
            .exit_combo
            .iter()
            .map(|n| mapping::parse_pad_source(n).with_context(|| format!("exit_combo: unknown button '{n}'")))
            .collect::<Result<_>>()?;

        let exit_keys = config
            .input
            .exit_keys
            .iter()
            .map(|n| {
                crate::keys::code(&n.to_ascii_uppercase())
                    .ok_or_else(|| anyhow::anyhow!("exit_keys: unknown key '{n}'"))
            })
            .collect::<Result<Vec<_>>>()?;

        let calibrations = wheels::load(&config.root).unwrap_or_else(|e| {
            eprintln!("input: {e:#}");
            Wheels::new()
        });

        let virtual_pads = virtual_pad::load(&config.root).unwrap_or_else(|e| {
            eprintln!("input: {e:#}");
            Vec::new()
        });
        let every_game = players::load(&config.root).unwrap_or_else(|e| {
            eprintln!("input: {e:#}");
            players::Priority::new()
        });

        let mut devices = HashMap::new();
        // keyboards read for their mapping, and for the exit keys
        let keys = if config.input.keyboard_enabled || !exit_keys.is_empty() {
            let tables = if config.input.keyboard_enabled { config.input.keyboard.iter().collect() } else { Vec::new() };
            for (name, table) in tables {
                let player = name
                    .strip_prefix('p')
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|n| (1..=MAX_PLAYERS).contains(n))
                    .with_context(|| format!("input.keyboard.{name}: expected p1..p{MAX_PLAYERS}"))?;
                let m = mapping::compile(table, mapping::parse_key_source)
                    .with_context(|| format!("input.keyboard.{name}"))?;
                devices.insert(DevKey::Keyboard(player - 1), DeviceState::new(player - 1, m));
            }
            Some(start_keyboards().0)
        } else {
            None
        };

        let mut lightguns = HashSet::new();
        let pointers = if config.input.guns_enabled {
            let m = mapping::compile(&config.input.gun, mapping::parse_gun_source).context("input.gun")?;
            let (tx, rx) = channel();
            let every_game = players::load_pointers(&config.root).unwrap_or_else(|e| {
                eprintln!("input: {e:#}");
                players::Priority::new()
            });
            // the game's own list, then every game's
            let priority = [config.input.pointers.clone(), every_game].concat();
            let found = guns::start(
                config.input.guns_mouse,
                config.input.guns_mice,
                config.input.mouse_screen,
                config.input.mouse_wrap,
                config.input.guns_grab,
                config.input.gun_smoothing,
                &priority,
                false,
                tx,
            );
            if found.is_empty() {
                eprintln!("input: no lightgun or mouse found");
            }
            for (i, p) in found.iter().enumerate().filter(|(_, p)| p.player < MAX_PLAYERS) {
                let kind = if p.is_gun { "lightgun" } else { "mouse" };
                eprintln!("input: {kind} '{}' [{}] ({}) -> player {}", p.name, p.id, p.path.display(), p.player + 1);
                devices.insert(DevKey::Pointer(i), DeviceState::new(p.player, m.clone()));
                if p.is_gun {
                    lightguns.insert(i);
                }
            }
            Some(rx)
        } else {
            None
        };

        // gamepads/wheels are read in the background while the game window has the focus
        sdl3::hint::set("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
        // Logitech wheels (G29...) through the kernel's evdev driver, not SDL's own hidraw one:
        // the hidraw one read frozen axes and no buttons beside the kernel driver (hid-logitech,
        // new-lg4ff) and Steam, and force feedback is played through evdev (ffb.rs). The
        // environment variable still wins (a normal priority hint).
        sdl3::hint::set("SDL_JOYSTICK_HIDAPI_LG4FF", "0");
        let sdl = sdl3::init().map_err(|e| anyhow::anyhow!("SDL init: {e}"))?;
        let gamepads = sdl.gamepad().map_err(|e| anyhow::anyhow!("SDL gamepad: {e}"))?;
        players::load_gamepad_db(&gamepads);
        let joysticks = sdl.joystick().map_err(|e| anyhow::anyhow!("SDL joystick: {e}"))?;
        let pump = sdl.event_pump().map_err(|e| anyhow::anyhow!("SDL events: {e}"))?;

        let pointer_axes = match config.input.pad_pointer.as_slice() {
            [] => None,
            [x, y] => {
                let axis = |name: &String| match mapping::parse_target(name) {
                    Some(Target::Axis { axis, invert: false }) => Ok(axis),
                    _ => Err(anyhow::anyhow!("input.pad_pointer: '{name}' is not an axis")),
                };
                Some([axis(x)?, axis(y)?])
            }
            _ => anyhow::bail!("input.pad_pointer: expected two axes ([rx, ry])"),
        };

        let mut hub = Hub {
            config,
            gamepad_map,
            gamepad_table,
            layouts,
            wheel_map,
            calibrations,
            virtual_pads,
            lists: [config.input.players.clone(), every_game],
            virtuals: Vec::new(),
            keys_of: BTreeMap::new(),
            places: HashMap::new(),
            left: Vec::new(),
            exit_sources,
            exit_keys,
            devices,
            handles: HashMap::new(),
            wheels: HashMap::new(),
            rumbles: HashMap::new(),
            fades: HashMap::new(),
            wheel_ids: HashSet::new(),
            _sdl: sdl,
            gamepads,
            joysticks,
            pump,
            keys,
            pointers,
            exit_requested: false,
            border: None,
            border_aim: HashMap::new(),
            ramped: [[0; Axis::COUNT]; MAX_PLAYERS],
            pointer: pointer_axes.map(|axes| PadPointer::new(axes, config.input.pad_pointer_ms)),
            lightguns,
            mouse_or_stick: Default::default(),
            last_frame: Instant::now(),
            pad_touch: None,
            verbose: false,
        };
        hub.add_connected();
        Ok(hub)
    }

    /// The devices connected at start, added in player order (`players.rs`); their
    /// added events then do nothing, a device plugged later gets its player the same way.
    fn add_connected(&mut self) {
        let ids = match self.joysticks.joysticks() {
            Ok(ids) => ids,
            Err(e) => return eprintln!("input: SDL joysticks: {e}"),
        };
        for id in &ids {
            self.name_device(*id);
        }
        let present = self.present(|_| true);
        let units = players::plan(&present, &self.virtual_pads, self.lists.each_ref().map(|l| l.as_slice()), &players::frontend_order());
        for (unit, pin) in units {
            match unit {
                players::Unit::Device(id) => self.add(id, pin),
                players::Unit::Virtual(i, members) => self.add_virtual(i, &members, pin),
            }
        }
    }

    /// Names a device connected; plugged again, it has its name back (two identical joysticks
    /// come back in any order). What it was.
    fn name_device(&mut self, id: JoystickId) -> Option<Left> {
        let (guid, place) = (players::sdl_guid(id.raw()), place(&players::sdl_path(id.raw()).unwrap_or_default()));
        let left = returning(&self.left, &guid, &place).map(|i| self.left.remove(i));
        let free = |k: &&String| !self.keys_of.values().any(|u| u.eq_ignore_ascii_case(k));
        let key = left.as_ref().map(|l| &l.key).filter(free).cloned();
        let key = key.unwrap_or_else(|| virtual_pad::device_key(&players::sdl_name(id.raw()), self.keys_of.values().map(String::as_str)));
        self.keys_of.insert(id.raw(), key);
        self.places.insert(id.raw(), (guid, place));
        left
    }

    /// The connected devices for `players::plan`.
    fn present(&self, which: impl Fn(u32) -> bool) -> Vec<players::Present<JoystickId>> {
        let ids = self.joysticks.joysticks().unwrap_or_default();
        ids.into_iter()
            .filter(|id| which(id.raw()))
            .filter_map(|id| {
                let name = self.keys_of.get(&id.raw())?.clone();
                let sdl_name = players::sdl_name(id.raw());
                let joins = self.device_config(&self.device_name(id)).is_none() && wheels::find(&self.calibrations, &sdl_name).is_none();
                let device = players::Device { key: id, guid: players::sdl_guid(id.raw()), path: players::sdl_path(id.raw()) };
                Some(players::Present { device, name, joins })
            })
            .collect()
    }

    /// The name `input.devices` matches: SDL's gamepad name, else the joystick's.
    fn device_name(&self, id: JoystickId) -> String {
        let pad = self.gamepads.is_gamepad(id).then(|| self.gamepads.name_for_id(id).ok()).flatten();
        pad.unwrap_or_else(|| players::sdl_name(id.raw()))
    }

    /// The game's own entry of a device (`input.devices`).
    fn device_config(&self, name: &str) -> Option<(&'a String, &'a DeviceConfig)> {
        let lower = name.to_ascii_lowercase();
        self.config.input.devices.iter().find(|(m, _)| lower.contains(&m.to_ascii_lowercase()))
    }

    /// A device plugged in during the game: back in its virtual gamepad, the last one a listed
    /// virtual gamepad waited for, else a device of its own (its player again, when no other
    /// device took it).
    fn plugged(&mut self, id: JoystickId) {
        if self.keys_of.contains_key(&id.raw()) {
            return;
        }
        let left = self.name_device(id);
        let present = self.present(|d| !self.handles.contains_key(&d));
        let Some(me) = present.iter().find(|p| p.device.key == id) else { return };
        if me.joins {
            if let Some(v) = self.virtuals.iter().position(|v| v.pad.devices().contains(me.name.as_str())) {
                return self.add_member(id, v);
            }
        }
        let units = players::plan(&present, &self.virtual_pads, self.lists.each_ref().map(|l| l.as_slice()), &[]);
        let unit = units.into_iter().find(|(u, _)| matches!(u, players::Unit::Virtual(_, m) if m.contains(&id)));
        match unit {
            Some((players::Unit::Virtual(i, members), pin)) => self.add_virtual(i, &members, pin),
            _ => {
                let playing = |(k, d): (&DevKey, &DeviceState)| match k {
                    DevKey::Sdl(other) => Some((players::sdl_guid(*other), d.player)),
                    _ => None,
                };
                let there: Vec<_> = self.devices.iter().filter_map(playing).collect();
                let back = left.and_then(|l| l.player).filter(|&(p, wheel)| {
                    !self.devices.iter().any(|(k, d)| match k {
                        DevKey::Sdl(other) => d.player == p && self.wheel_ids.contains(other) == wheel,
                        DevKey::Virtual(_) => d.player == p && !wheel,
                        _ => false,
                    })
                });
                if let Some((player, _)) = back {
                    return self.add(id, Some(player));
                }
                let pin = players::pin_left(&players::sdl_guid(id.raw()), self.lists.each_ref().map(|l| l.as_slice()), &there);
                self.add(id, pin)
            }
        }
    }

    /// A virtual gamepad and its devices: its pinned player, else the next one.
    fn add_virtual(&mut self, index: usize, members: &[JoystickId], pin: Option<usize>) {
        let pad = self.virtual_pads[index].clone();
        let mapping = self.pad_mapping(&pad.name);
        let player = pin.unwrap_or_else(|| self.free_player(false));
        eprintln!("input: virtual gamepad '{}' ({}) -> player {}", pad.name, pad.devices().into_iter().collect::<Vec<_>>().join(" + "), player + 1);
        let v = self.virtuals.len();
        self.virtuals.push(Virtual { pad, raw: RawState::new() });
        self.devices.insert(DevKey::Virtual(v), DeviceState::new(player, mapping));
        for id in members {
            self.add_member(*id, v);
        }
    }

    fn add_member(&mut self, id: JoystickId, v: usize) {
        let raw_id = id.raw();
        let Some(key) = self.keys_of.get(&raw_id).cloned() else { return };
        let joy = match self.joysticks.open(id) {
            Ok(j) => j,
            Err(e) => return eprintln!("input: cannot open joystick {key}: {e}"),
        };
        let path = players::sdl_path(raw_id).unwrap_or_default();
        eprintln!("input: joystick '{key}' ({path}, {}) in virtual gamepad '{}'", players::sdl_guid(raw_id), self.virtuals[v].pad.name);
        let axes = (0..joy.num_axes()).map(|i| joy.axis(i).map_or(0, i32::from));
        let raw = self.virtuals[v].pad.initial(&key, axes);
        self.virtuals[v].raw.insert(key, raw);
        self.open_ffb(raw_id, &path, 1000);
        self.handles.insert(raw_id, Handle::Member(joy, v));
        self.refresh_virtual(v);
    }

    /// A virtual gamepad's inputs from its devices' raw state.
    fn refresh_virtual(&mut self, v: usize) {
        let Virtual { pad, raw } = &self.virtuals[v];
        let keys = pad.keys(raw);
        if let Some(dev) = self.devices.get_mut(&DevKey::Virtual(v)) {
            dev.raw.extend(keys);
            if dev.all_pressed(&self.exit_sources) {
                self.exit_requested = true;
            }
        }
    }

    /// The device's evdev node: a wheel when it supports a constant force.
    fn open_ffb(&mut self, id: u32, path: &str, lock_keep: i64) {
        if !self.config.input.ffb.enabled || path.is_empty() {
            return;
        }
        if let Some(mut wheel) = ffb::Wheel::open(path, &self.config.input.ffb) {
            wheel.set_travel(lock_keep);
            self.wheels.insert(id, wheel);
        }
    }

    /// Processes pending events, waiting at most `timeout`.
    pub fn poll(&mut self, timeout: Duration) {
        if let Some(ev) = self.pump.wait_event_timeout(timeout) {
            self.handle(ev);
            while let Some(ev) = self.pump.poll_event() {
                self.handle(ev);
            }
        }
        self.fade_rumbles();
        if let Some(rx) = &self.keys {
            let pending: Vec<_> = rx.try_iter().collect();
            for (code, value) in pending {
                if value == 1 && self.exit_keys.contains(&code) {
                    if !self.exit_requested {
                        eprintln!("input: exit key pressed");
                    }
                    self.exit_requested = true;
                }
                for (key, dev) in self.devices.iter_mut() {
                    if matches!(key, DevKey::Keyboard(_)) {
                        dev.raw.insert(RawKey::Key(code), value);
                    }
                }
            }
        }
        if let Some(rx) = &self.pointers {
            let pending: Vec<_> = rx.try_iter().collect();
            for (index, key, mut value) in pending {
                if let Some((border,screen)) = self.border {
                    let (position,offscreen,_)=self.border_aim.entry(index).or_insert(([0,0],false,None));
                    match key {
                        RawKey::GunAxis(axis @ 0..=1) => {
                            position[axis as usize]=value;
                            value=border.axis(value,axis as usize,screen);
                        }
                        RawKey::GunOffscreen => *offscreen=value!=0,
                        _ => {}
                    }
                }
                if let Some(dev) = self.devices.get_mut(&DevKey::Pointer(index)) {
                    dev.raw.insert(key, value);
                }
            }
            if let Some((border,screen))=self.border {
                for (index,(position,offscreen,since)) in &mut self.border_aim {
                    if border.contains(*position,screen) { *since=None; }
                    else { since.get_or_insert_with(Instant::now); }
                    // As the gun reader's debounce: one bad Sinden camera sample must not
                    // become an off-screen reload. Three 60 Hz samples outside the picture.
                    let outside=*offscreen || since.is_some_and(|t|t.elapsed()>=Duration::from_millis(50));
                    if let Some(dev)=self.devices.get_mut(&DevKey::Pointer(*index)) {
                        dev.raw.insert(RawKey::GunOffscreen,outside as i32);
                    }
                }
            }
        }
        // the launcher's centering spring (win/ffb.rs) follows the calibrated wheels
        #[cfg(windows)]
        for (id, wheel) in &mut self.wheels {
            let steering = RawKey::PadAxis(sdl3::gamepad::Axis::LeftX as i32);
            if let (Some(Handle::Wheel(..)), Some(dev)) = (self.handles.get(id), self.devices.get(&DevKey::Sdl(*id))) {
                if let Some(pos) = dev.raw.get(&steering) {
                    wheel.steer(*pos);
                }
            }
        }
    }

    /// The finger on a gamepad's touchpad, as touch points (`input.touch`).
    pub fn pad_touches(&self) -> Vec<(u16, u16)> {
        self.pad_touch.iter().map(|t| t.1).collect()
    }

    /// The virtual sticks. Keyboards' axes (sticks, pedals) move to a held key's full
    /// deflection in `input.keyboard_ramp_ms` (0: at once), as an analog stick or pedal pushed
    /// progressively.
    pub fn frame(&mut self) -> InputFrame {
        let deadzone = self.config.input.deadzone;
        let ramp_ms = self.config.input.keyboard_ramp_ms;
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_frame).as_micros() as i64;
        self.last_frame = now;
        // each device's contribution, the keyboards of each player merged then ramped
        let mut sticks = Vec::new();
        let mut keyboards = [None::<StickState>; MAX_PLAYERS];
        // the axes each player's gun or mouse aims with, left out of the gamepads; the ones a
        // gamepad's stick aims with, left out of the mouse
        let mut aimed = [0u32; MAX_PLAYERS];
        let mut stick_aimed = [0u32; MAX_PLAYERS];
        if gun_game(&self.config.input) && self.pointer.is_none() {
            let mut guns = [false; MAX_PLAYERS];
            for (key, dev) in &self.devices {
                if let (DevKey::Pointer(i), Some(axes)) = (key, aimed.get_mut(dev.player)) {
                    *axes |= gun_aim(&dev.mapping);
                    guns[dev.player] |= self.lightguns.contains(i);
                }
            }
            for player in 0..MAX_PLAYERS {
                if aimed[player] == 0 || guns[player] {
                    continue;
                }
                let of = |mouse: bool| {
                    self.devices
                        .iter()
                        .filter(move |(k, d)| d.player == player && if mouse { matches!(k, DevKey::Pointer(_)) } else { matches!(k, DevKey::Sdl(_) | DevKey::Virtual(_)) })
                        .map(|(_, d)| (player, d.contribution(deadzone)))
                };
                let [mouse, stick] = [true, false].map(|m| {
                    let p = mapping::merge_sticks(of(m), deadzone, false).players[player];
                    [p.axis(Axis::LeftX), p.axis(Axis::LeftY)]
                });
                if !self.mouse_or_stick[player].mouse_aims(mouse, stick, deadzone) {
                    stick_aimed[player] = std::mem::take(&mut aimed[player]);
                }
            }
        }
        for (key, dev) in &self.devices {
            let mut c = dev.contribution(deadzone);
            let left_out = match key {
                DevKey::Sdl(_) | DevKey::Virtual(_) => aimed.get(dev.player),
                DevKey::Pointer(_) => stick_aimed.get(dev.player),
                DevKey::Keyboard(_) => None,
            };
            if let Some(axes) = left_out {
                without_axes(&mut c, *axes);
            }
            match (key, keyboards.get_mut(dev.player)) {
                (DevKey::Keyboard(_), Some(slot)) if ramp_ms > 0 => {
                    let k = slot.get_or_insert_with(StickState::default);
                    k.buttons |= c.buttons;
                    for (a, v) in k.axes.iter_mut().zip(c.axes) {
                        if v.unsigned_abs() > a.unsigned_abs() {
                            *a = v;
                        }
                    }
                }
                _ => sticks.push((dev.player, c, matches!(key, DevKey::Pointer(_)))),
            }
        }
        if ramp_ms > 0 {
            let step = (32768 * elapsed / (ramp_ms as i64 * 1000)).clamp(1, 65536) as i32;
            for (player, k) in keyboards.iter_mut().enumerate() {
                let Some(k) = k else { continue };
                for (current, target) in self.ramped[player].iter_mut().zip(k.axes.iter_mut()) {
                    *current = mapping::ramp(*current, *target, step);
                    *target = *current;
                }
                sticks.push((player, *k, false));
            }
        }
        if let Some(pointer) = &mut self.pointer {
            pointer.apply(&mut sticks, elapsed, deadzone);
        }
        mapping::merge_sticks(sticks.into_iter().map(|(p, c, _)| (p, c)), deadzone, self.config.input.stick_as_dpad)
    }


    /// A force feedback output of the game, played on the player's devices: wheels (evdev
    /// effects), else gamepads (rumble: the strong motor as hard as the vibration, the weak one
    /// as the constant force pushes).
    pub fn output(&mut self, o: Output) {
        if !self.config.input.ffb.enabled
            || !matches!(
                o.id,
                output::FFB_CONSTANT
                    | output::FFB_SPRING
                    | output::FFB_VIBRATION
                    | output::FFB_DAMPER
                    | output::FFB_SPRING_CENTER
                    | output::FFB_SPRING_SATURATION
                    | output::FFB_VIBRATION_PERIOD
            )
        {
            return;
        }
        // the player's devices, a virtual gamepad's ones too
        let key = |id: &u32, h: &Handle| if let Handle::Member(_, v) = h { DevKey::Virtual(*v) } else { DevKey::Sdl(*id) };
        let ids: Vec<u32> = self
            .handles
            .iter()
            .filter(|(id, h)| self.devices.get(&key(id, h)).is_some_and(|d| d.player == o.player as usize))
            .map(|(id, _)| *id)
            .collect();
        let ffb = self.config.input.ffb;
        let gain = ffb.gain.min(100) as i64;
        for id in ids {
            if let Some(wheel) = self.wheels.get_mut(&id) {
                wheel.set(o.id, o.value);
                continue;
            }
            let Some(handle @ (Handle::Pad(_) | Handle::Member(..))) = self.handles.get_mut(&id) else { continue };
            let r = self.rumbles.entry(id).or_default();
            let before = *r;
            match o.id {
                output::FFB_CONSTANT if ffb.pad_fade_ms > 0 => {
                    let force = (o.value as i64 * ffb.gain_constant.min(200) as i64 / 100) as i32;
                    let now = Instant::now();
                    // played by `fade_rumbles`
                    self.fades.entry(id).or_insert_with(|| Fade::new(now)).set(force, now, ffb.pad_fade_ms);
                    continue;
                }
                output::FFB_CONSTANT => r.constant = (o.value.abs() as i64 * ffb.gain_constant.min(200) as i64 / 100) as i32,
                output::FFB_VIBRATION => r.vibration = (o.value.max(0) as i64 * ffb.gain_vibration.min(200) as i64 / 100) as i32,
                _ => continue,
            }
            if *r != before || r.constant != 0 || r.vibration != 0 {
                play_rumble(handle, *r, gain);
            }
        }
    }

    /// The gamepads' rumble of a constant force fading out (`ffb.pad_fade_ms`), each poll.
    fn fade_rumbles(&mut self) {
        let (now, ffb) = (Instant::now(), self.config.input.ffb);
        for (id, fade) in &mut self.fades {
            let Some(level) = fade.level(now, ffb.pad_fade_ms) else { continue };
            let Some(handle) = self.handles.get_mut(id) else { continue };
            let r = self.rumbles.entry(*id).or_default();
            r.constant = level;
            play_rumble(handle, *r, ffb.gain.min(100) as i64);
        }
    }

    /// The player of a new SDL device (`players::next_player`).
    fn free_player(&self, wheel: bool) -> usize {
        let taken: Vec<_> = self
            .devices
            .iter()
            .filter_map(|(k, d)| match k {
                DevKey::Sdl(id) => Some((d.player, self.wheel_ids.contains(id))),
                DevKey::Virtual(_) => Some((d.player, false)),
                _ => None,
            })
            .collect();
        // split screen: each device a player of its own (player 2's gamepad plays the second
        // instance, it does not join player 1's wheel)
        if crate::split::mode(self.config).is_some() {
            return (0..MAX_PLAYERS).find(|p| !taken.iter().any(|(t, _)| t == p)).unwrap_or(MAX_PLAYERS);
        }
        players::next_player(wheel, &taken)
    }

    /// The gamepad mapping of a controller, its button layout applied.
    fn pad_mapping(&self, name: &str) -> Mapping {
        let layout = self.layouts.for_device(name);
        if layout.applies(&self.gamepad_table) {
            let slots = layout.slots();
            let whose = self.layouts.device_entry(name).map_or("every controller's".to_string(), |m| format!("'{m}'"));
            eprintln!("input: {name}: {whose} button layout {:?}: top {} / bottom {}", layout.layout, slots[..4].join(" "), slots[4..].join(" "));
            mapping::compile(&layout.apply(&self.gamepad_table), mapping::parse_pad_source).unwrap_or_else(|_| self.gamepad_map.clone())
        } else {
            mapping::compile(&self.gamepad_table, mapping::parse_pad_source).unwrap_or_else(|_| self.gamepad_map.clone())
        }
    }

    /// A device alone; `pin`: its player in the Players lists.
    fn add(&mut self, id: JoystickId, pin: Option<usize>) {
        let raw_id = id.raw();
        if self.handles.contains_key(&raw_id) {
            return;
        }
        let is_pad = self.gamepads.is_gamepad(id);
        let pad_name = if is_pad { self.gamepads.name_for_id(id).ok() } else { None };
        let joy = if is_pad { None } else { self.joysticks.open(id).ok() };
        let name = pad_name.or_else(|| joy.as_ref().map(|j| j.name())).unwrap_or_default();
        let dev_cfg = self.device_config(&name);
        let dev_name = dev_cfg.map(|(m, _)| m.clone()).unwrap_or_default();
        let dev_cfg = dev_cfg.map(|(_, d)| d);
        // raw sources in its map: read raw, even without `raw` (a device SDL may know since)
        let raw_cfg = dev_cfg.is_some_and(|d| d.raw || d.map.keys().any(|s| mapping::parse_joy_source(s).is_some()));
        // a calibrated wheel (by its joystick name: SDL may know it as a gamepad under another),
        // unless the game maps the device itself
        let joy_name = players::sdl_name(raw_id);
        let calibration = dev_cfg.is_none().then(|| wheels::find(&self.calibrations, &joy_name).cloned()).flatten();

        let gun_game_wheel = gun_game(&self.config.input) && dev_cfg.is_none() && (calibration.is_some() || players::sdl_is_wheel(raw_id));
        if gun_game_wheel && self.config.input.wheel.is_empty() {
            let name = if name.is_empty() { joy_name } else { name };
            return eprintln!("input: wheel '{name}' not used in a lightgun game");
        }

        // a calibrated wheel's part of its travel the game's lock keeps (per mille)
        let mut lock_keep = 1000;
        let (handle, mapping) = if let Some(cal) = calibration {
            let joy = match joy.map(Ok).unwrap_or_else(|| self.joysticks.open(id)) {
                Ok(j) => j,
                Err(e) => return eprintln!("input: cannot open wheel {joy_name}: {e}"),
            };
            let lock = self.config.input.wheel_lock;
            let driver = wheels::driver_rotation(&players::sdl_path(raw_id).unwrap_or_default());
            let rotation = driver.or(cal.rotation);
            lock_keep = wheels::lock_keep(lock, rotation);
            match rotation {
                Some(r) => eprintln!(
                    "input: wheel lock {lock} of {r} degrees ({}){}",
                    if driver.is_some() { "its driver's range" } else { "calibration" },
                    if lock_keep < 1000 { "" } else { ": the whole turn" }
                ),
                None => eprintln!("input: wheel rotation unknown (calibrate it again): the whole turn steers"),
            }
            (Handle::Wheel(joy, cal.locked(lock, driver)), self.wheel_map.clone())
        } else if is_pad && !raw_cfg {
            let pad = match self.gamepads.open(id) {
                Ok(p) => p,
                Err(e) => return eprintln!("input: cannot open gamepad {name}: {e}"),
            };
            let mut mapping = if gun_game_wheel { self.wheel_map.clone() } else { self.pad_mapping(&name) };
            if let Some(d) = dev_cfg {
                match mapping::compile(&d.map, mapping::parse_pad_source) {
                    Ok(extra) => mapping.extend(extra),
                    Err(e) => eprintln!("input: device '{dev_name}': {e:#}"),
                }
            }
            (Handle::Pad(pad), mapping)
        } else {
            let Some(d) = dev_cfg else {
                return eprintln!("input: ignoring joystick '{name}' (no input.devices entry matches it)");
            };
            let joy = match joy.map(Ok).unwrap_or_else(|| self.joysticks.open(id)) {
                Ok(j) => j,
                Err(e) => return eprintln!("input: cannot open joystick {name}: {e}"),
            };
            match mapping::compile(&d.map, mapping::parse_joy_source) {
                Ok(m) => (Handle::Joy(joy), m),
                Err(e) => return eprintln!("input: device '{dev_name}': {e:#}"),
            }
        };

        // pinned to a player; else a wheel is P1, the first gamepad (SDL does not know it as a wheel) joins it
        let wheel = !matches!(handle, Handle::Pad(_)) || players::sdl_is_wheel(raw_id);
        let player = pin.or_else(|| dev_cfg.and_then(|d| d.player).map(|p| p.saturating_sub(1))).unwrap_or_else(|| self.free_player(wheel));
        let mut state = DeviceState::new(player, mapping);
        match &handle {
            // pedals rest at a non zero position: read the initial axes
            Handle::Joy(j) => {
                for i in 0..j.num_axes() {
                    if let Ok(v) = j.axis(i) {
                        state.raw.insert(RawKey::JoyAxis(i as u8), v as i32);
                    }
                }
            }
            Handle::Wheel(j, cal) => {
                for i in 0..j.num_axes() {
                    if let Ok(v) = j.axis(i) {
                        state.raw.extend(cal.axis(i as u8, v as i32));
                    }
                }
                // an H shifter already in gear (held buttons send no event until released)
                for i in 0..j.num_buttons().min(256) {
                    if j.button(i).unwrap_or(false) {
                        state.raw.extend(cal.buttons_of(RawKey::JoyButton(i as u8), 1));
                    }
                }
            }
            Handle::Pad(_) | Handle::Member(..) => {}
        }
        let kind = match handle {
            Handle::Pad(_) => "gamepad",
            Handle::Joy(_) => "joystick",
            Handle::Member(..) => "virtual gamepad's joystick",
            Handle::Wheel(..) => "calibrated wheel (as a gamepad)",
        };
        let path = players::sdl_path(raw_id).unwrap_or_default();
        eprintln!("input: {kind} '{name}' ({path}, {}) -> player {}", players::sdl_guid(raw_id), player + 1);
        self.open_ffb(raw_id, &path, lock_keep);
        if wheel {
            self.wheel_ids.insert(raw_id);
        }
        self.devices.insert(DevKey::Sdl(raw_id), state);
        self.handles.insert(raw_id, handle);
    }

    fn remove(&mut self, id: JoystickId) {
        let key = self.keys_of.remove(&id.raw());
        let place = self.places.remove(&id.raw());
        if let Some(handle) = self.handles.remove(&id.raw()) {
            if let (Some((guid, place)), Some(key)) = (place, &key) {
                let player = self.devices.get(&DevKey::Sdl(id.raw())).map(|d| (d.player, self.wheel_ids.contains(&id.raw())));
                self.left.push(Left { guid, place, key: key.clone(), player });
            }
            // its controls released, its virtual gamepad kept for its return
            if let (Handle::Member(_, v), Some(key)) = (&handle, key) {
                self.virtuals[*v].raw.remove(&key);
                self.refresh_virtual(*v);
            }
            self.devices.remove(&DevKey::Sdl(id.raw()));
            self.wheels.remove(&id.raw());
            self.rumbles.remove(&id.raw());
            self.fades.remove(&id.raw());
            self.wheel_ids.remove(&id.raw());
            eprintln!("input: device {} removed", id.raw());
        }
    }

    fn set(&mut self, id: JoystickId, key: RawKey, value: i32, from_pad: bool) {
        if let Some(&Handle::Member(_, v)) = self.handles.get(&id.raw()) {
            let Some(device) = self.keys_of.get(&id.raw()).filter(|_| !from_pad) else { return };
            if self.verbose {
                eprintln!("input: device {} {key:?} = {value}", id.raw());
            }
            if let Some(raw) = self.virtuals[v].raw.get_mut(device) {
                raw.insert(key, value);
            }
            return self.refresh_virtual(v);
        }
        // SDL reports gamepads both as gamepad and joystick events: keep the right one; a
        // calibrated wheel's joystick events become gamepad ones
        let values = match self.handles.get(&id.raw()) {
            Some(Handle::Wheel(_, cal)) if !from_pad => match key {
                RawKey::JoyAxis(i) => cal.axis(i, value),
                _ => cal.buttons_of(key, value),
            },
            Some(Handle::Pad(_)) if from_pad => vec![(key, value)],
            Some(Handle::Joy(_)) if !from_pad => vec![(key, value)],
            _ => return,
        };
        let as_pad = from_pad || matches!(self.handles.get(&id.raw()), Some(Handle::Wheel(..)));
        if let Some(dev) = self.devices.get_mut(&DevKey::Sdl(id.raw())) {
            for (key, value) in values {
                if self.verbose {
                    eprintln!("input: device {} {key:?} = {value}", id.raw());
                }
                dev.raw.insert(key, value);
            }
            if as_pad && dev.all_pressed(&self.exit_sources) {
                self.exit_requested = true;
            }
        }
    }

    fn handle(&mut self, ev: Event) {
        match ev {
            Event::JoyDeviceAdded { which, .. } => self.plugged(which),
            Event::JoyDeviceRemoved { which, .. } => self.remove(which),
            // the first finger on a pad's touchpad (PS4, PS5): the game's touch point
            Event::GamepadTouchpadDown { which, finger: 0, x, y, .. } | Event::GamepadTouchpadMotion { which, finger: 0, x, y, .. } => {
                let at = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
                self.pad_touch = Some((which.raw(), (at(x), at(y))));
            }
            Event::GamepadTouchpadUp { which, finger: 0, .. } => {
                self.pad_touch.take_if(|t| t.0 == which.raw());
            }
            Event::GamepadButtonDown { which, button, .. } => self.set(which, RawKey::PadButton(button as i32), 1, true),
            Event::GamepadButtonUp { which, button, .. } => self.set(which, RawKey::PadButton(button as i32), 0, true),
            Event::GamepadAxisMotion { which, axis, value, .. } => {
                self.set(which, RawKey::PadAxis(axis as i32), value as i32, true)
            }
            Event::JoyButtonDown { which, button_idx, .. } => self.set(which, RawKey::JoyButton(button_idx), 1, false),
            Event::JoyButtonUp { which, button_idx, .. } => self.set(which, RawKey::JoyButton(button_idx), 0, false),
            Event::JoyAxisMotion { which, axis_idx, value, .. } => {
                self.set(which, RawKey::JoyAxis(axis_idx), value as i32, false)
            }
            Event::JoyHatMotion { which, hat_idx, state, .. } => {
                self.set(which, RawKey::JoyHat(hat_idx), hat_bits(state), false)
            }
            _ => {}
        }
    }
}

/// A game aimed with guns or a touch screen (not a trackball's or mouse look's `mouse_wrap`).
/// Steering wheels are not used there, unless its profile has a `wheel` table (After Dark's
/// cabinet has a wheel too).
fn gun_game(input: &crate::config::InputConfig) -> bool {
    input.guns_enabled && !input.mouse_wrap
}

/// The virtual axes (bits) a lightgun or mouse aims with: a lightgun game's are the left
/// stick's (`lx`, `ly`). 0 when its position drives others (a touch screen next to the sticks).
fn gun_aim(mapping: &Mapping) -> u32 {
    let axes = mapping
        .iter()
        .filter_map(|(source, target)| match (source.key(), target) {
            (RawKey::GunAxis(_), Target::Axis { axis, .. }) => Some(1 << *axis as u32),
            _ => None,
        })
        .fold(0, |axes, a: u32| axes | a);
    if axes & (1 << Axis::LeftX as u32 | 1 << Axis::LeftY as u32) != 0 { axes } else { 0 }
}

/// Who aims for a player with a mouse (not a lightgun, which always aims alone) and a gamepad:
/// the last one used. A wireless keyboard's touchpad, never touched, leaves the stick alone
/// (issue #220).
#[derive(Default)]
struct MouseOrStick {
    mouse: bool,
    /// The mouse's place when the stick took the aim.
    from: [i16; 2],
    /// The stick was past the dead zone: it takes the aim when pushed there, not when it rests
    /// off its center.
    pushed: bool,
}

impl MouseOrStick {
    /// The motion giving the aim to the mouse: 2 % of the screen, more than a knock on the desk.
    const MOVED: i32 = 65536 / 50;

    /// The mouse's and the stick's place this frame: the mouse aims, else the stick.
    fn mouse_aims(&mut self, mouse: [i16; 2], stick: [i16; 2], deadzone: i16) -> bool {
        let pushed = stick.iter().any(|v| v.unsigned_abs() > deadzone.unsigned_abs());
        if pushed && !self.pushed {
            (self.mouse, self.from) = (false, mouse);
        } else if mouse.iter().zip(self.from).any(|(m, f)| (*m as i32 - f as i32).abs() > Self::MOVED) {
            self.mouse = true;
        }
        self.pushed = pushed;
        self.mouse
    }
}

/// The axes (bits) a player's gun aims with taken out of a gamepad's contribution: a stick off
/// its center must not win over a gun aiming nearer the center.
fn without_axes(c: &mut StickState, axes: u32) {
    for (i, v) in c.axes.iter_mut().enumerate() {
        if axes & (1 << i) != 0 {
            *v = 0;
        }
    }
}

/// The gamepad pointer (`input.pad_pointer`): two virtual axes kept as a position per player.
struct PadPointer {
    axes: [Axis; 2],
    /// Across the whole axis at full tilt, in milliseconds.
    ms: u32,
    position: [[f32; 2]; MAX_PLAYERS],
    /// The guns' last place on the axes (a gun moved: the pointer goes where it points).
    gun: [Option<[i16; 2]>; MAX_PLAYERS],
}

impl PadPointer {
    fn new(axes: [Axis; 2], ms: u32) -> PadPointer {
        PadPointer { axes, ms, position: [[0.0; 2]; MAX_PLAYERS], gun: [None; MAX_PLAYERS] }
    }

    /// The gamepad pointer (`input.pad_pointer`): on its two axes the sticks' deflection
    /// (gamepads, keyboards) moves each player's position, a gun or mouse that moved puts it
    /// where it points; the position replaces the devices' values. `sticks`: each device's
    /// player, contribution and whether it is a gun or mouse; `elapsed` microseconds.
    fn apply(&mut self, sticks: &mut Vec<(usize, StickState, bool)>, elapsed: i64, deadzone: i16) {
        let axes = self.axes;
        let per_us = 65535.0 / (self.ms.max(1) as f32 * 1000.0);
        let dz = deadzone.max(0) as f32;
        let mut players = [false; MAX_PLAYERS];
        let mut speed = [[0.0f32; 2]; MAX_PLAYERS];
        let mut gun = [None::<[i16; 2]>; MAX_PLAYERS];
        for (player, c, pointer) in sticks.iter_mut() {
            let Some(p) = players.get_mut(*player) else { continue };
            *p = true;
            let values = axes.map(|a| std::mem::take(&mut c.axes[a as usize]));
            if *pointer {
                gun[*player].get_or_insert(values);
                continue;
            }
            for (s, v) in speed[*player].iter_mut().zip(values) {
                // past the deadzone, squared: slow and precise when tilted a little
                let t = ((v.unsigned_abs() as f32 - dz) / (32768.0 - dz)).clamp(0.0, 1.0);
                let t = t * t * (v.signum() as f32);
                if t.abs() > s.abs() {
                    *s = t;
                }
            }
        }
        for player in 0..MAX_PLAYERS {
            if !players[player] {
                continue;
            }
            let position = &mut self.position[player];
            if let Some(g) = gun[player]
                && self.gun[player].replace(g) != Some(g)
            {
                *position = g.map(|v| v as f32);
            }
            for ((p, s), axis) in position.iter_mut().zip(speed[player]).zip(axes) {
                let low = if axis.is_pedal() { 0.0 } else { -32768.0 };
                *p = (*p + s * per_us * elapsed as f32).clamp(low, 32767.0);
            }
            let mut c = StickState::default();
            for (p, axis) in position.iter().zip(axes) {
                c.axes[axis as usize] = *p as i16;
            }
            sticks.push((player, c, false));
        }
    }
}

pub fn hat_bits(state: HatState) -> i32 {
    match state {
        HatState::Centered => 0,
        HatState::Up => 0x01,
        HatState::Right => 0x02,
        HatState::Down => 0x04,
        HatState::Left => 0x08,
        HatState::RightUp => 0x03,
        HatState::RightDown => 0x06,
        HatState::LeftUp => 0x09,
        HatState::LeftDown => 0x0C,
    }
}

#[cfg(windows)]
pub use crate::keyboard::start_keyboards;

/// Reads every keyboard with evdev (no grab: the game window still gets its keys): (key code,
/// value) events, and the number of keyboards.
#[cfg(unix)]
pub fn start_keyboards() -> (Receiver<(u16, i32)>, usize) {
    let (tx, rx) = channel();
    let mut nodes = crate::hotplug::Watch::new();
    let count = evdev::enumerate().filter_map(|(path, dev)| start_keyboard(&path, dev, &tx)).count();
    // the ones plugged during the game
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(crate::hotplug::POLL);
            for (path, dev) in nodes.plugged() {
                start_keyboard(&path, dev, &tx);
            }
        }
    });
    (rx, count)
}

/// Reads a device on a thread of its own if it is a keyboard.
#[cfg(unix)]
fn start_keyboard(path: &std::path::Path, dev: evdev::Device, tx: &Sender<(u16, i32)>) -> Option<()> {
    let is_keyboard = dev
        .supported_keys()
        .is_some_and(|k| k.contains(evdev::KeyCode::KEY_A) && k.contains(evdev::KeyCode::KEY_ENTER));
    // lightguns with a keyboard interface (Sinden: its buttons as KEY_1/KEY_2..., made gun
    // buttons by Batocera, which tags the raw devices not keyboards): not player keys
    let udev = |key| guns::udev_property(path, key);
    let not_keyboard = udev("ID_INPUT_KEYBOARD").as_deref() == Some("0")
        || udev("ID_INPUT_GUN").as_deref() == Some("1")
        || dev.name().is_some_and(|n| n.to_ascii_lowercase().contains("lightgun"));
    if !is_keyboard {
        return None;
    }
    if not_keyboard {
        eprintln!("input: '{}' ({}) is not read as a keyboard (lightgun)", dev.name().unwrap_or("?"), path.display());
        return None;
    }
    eprintln!("input: keyboard '{}' ({})", dev.name().unwrap_or("?"), path.display());
    let tx = tx.clone();
    std::thread::spawn(move || read_keyboard(dev, tx));
    Some(())
}

#[cfg(unix)]
fn read_keyboard(mut dev: evdev::Device, tx: Sender<(u16, i32)>) {
    while let Ok(events) = dev.fetch_events() {
        for ev in events {
            if let evdev::EventSummary::Key(_, code, value) = ev.destructure() {
                // 2 = autorepeat
                if value != 2 && tx.send((code.code(), value)).is_err() {
                    return;
                }
            }
        }
    }
    // unplugged
    for key in crate::hotplug::held(&dev) {
        let _ = tx.send((key.code(), 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugged_again() {
        let left = |place: &str, key: &str| Left { guid: "0300".into(), place: place.into(), key: key.into(), player: None };
        let gone = [left("mi_01", "Stick"), left("mi_02", "Stick #2")];
        // two identical joysticks: by port, whichever comes back first
        assert_eq!(returning(&gone, "0300", "mi_02"), Some(1));
        assert_eq!(returning(&gone, "0300", "mi_01"), Some(0));
        assert_eq!(returning(&gone, "0300", "mi_07"), Some(0));
        assert_eq!(returning(&gone, "0500", "mi_01"), None);
    }

    /// A force from 1 s on, of `hold` ms: the levels played, polled every 4 ms.
    fn faded(force: i32, hold: u64) -> Vec<(u64, i32)> {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut fade = Fade::new(start);
        let mut played = Vec::new();
        for ms in (0..3000).step_by(4) {
            if ms == 1000 {
                fade.set(force, at(ms), 200);
            } else if ms == 1000 + hold {
                fade.set(0, at(ms), 200);
            }
            played.extend(fade.level(at(ms), 200).map(|l| (ms, l)));
        }
        played
    }

    #[test]
    fn pad_fade() {
        // a bump: felt whole, at once, over soon after
        let bump = faded(-9000, 40);
        assert_eq!(bump[0], (1000, 9000));
        assert!(bump.last().unwrap().0 < 1200 && bump.last().unwrap().1 == 0, "{bump:?}");
        // a turn: a pulse fading out while the force is still held
        let turn = faded(7000, 1500);
        assert_eq!(turn[0], (1000, 7000));
        assert!(turn.iter().any(|&(ms, l)| ms < 1200 && l == 0), "{turn:?}");
        assert!(turn.iter().all(|&(ms, l)| l == 0 || !(1200..2500).contains(&ms)), "{turn:?}");
        // the menus' weak force: nothing
        assert!(faded(-600, 1500).is_empty());
    }

    fn stick(x: i16, y: i16) -> StickState {
        let mut s = StickState::default();
        s.axes[Axis::RightX as usize] = x;
        s.axes[Axis::RightY as usize] = y;
        s
    }

    /// One frame of `elapsed` microseconds: player 1's pointer place.
    fn step(p: &mut PadPointer, devices: &[(StickState, bool)], elapsed: i64) -> (i16, i16) {
        let mut sticks: Vec<_> = devices.iter().map(|(s, gun)| (0, *s, *gun)).collect();
        p.apply(&mut sticks, elapsed, 12000);
        let frame = mapping::merge_sticks(sticks.into_iter().map(|(p, c, _)| (p, c)), 12000, false);
        (frame.players[0].axis(Axis::RightX), frame.players[0].axis(Axis::RightY))
    }

    #[test]
    fn gun_aims_alone() {
        use crate::config::MapTable;
        use wal_protocol::button;
        let table = |x: &str, y: &str| [("x", x), ("y", y), ("BTN_LEFT", "b1")].map(|(a, b)| (a.to_string(), b.to_string())).into_iter().collect();
        let aim = |x, y| gun_aim(&mapping::compile(&table(x, y), mapping::parse_gun_source).unwrap());
        // a gamepad's or stick's aim axes left out, its other axes and buttons kept
        let mut c = StickState { buttons: 0x10, ..Default::default() };
        c.axes[Axis::LeftX as usize] = 7000;
        c.axes[Axis::RightX as usize] = 9000;
        without_axes(&mut c, aim("lx", "ly"));
        assert_eq!((c.buttons, c.axis(Axis::LeftX), c.axis(Axis::RightX)), (0x10, 0, 9000));
        // After Dark's wheel: left / right, never the aim
        let to_table = |t: &[(&str, &str)]| t.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<MapTable>();
        let wheel = mapping::wheel_table(
            &to_table(&[("leftx", "lx"), ("lefty", "ly")]),
            &to_table(&[("leftx", "none"), ("-leftx", "left"), ("+leftx", "right")]),
        );
        let mut dev = DeviceState::new(0, mapping::compile(&wheel, mapping::parse_pad_source).unwrap());
        for (x, buttons) in [(-20000, button::LEFT), (5000, 0), (20000, button::RIGHT)] {
            dev.raw.insert(RawKey::PadAxis(sdl3::gamepad::Axis::LeftX as i32), x);
            let c = dev.contribution(12000);
            assert_eq!((c.buttons, c.axis(Axis::LeftX)), (buttons, 0));
        }
        // a touch screen next to the sticks, a gun not aiming
        assert_eq!(aim("rx", "ry"), 0);
        assert_eq!(aim("none", "none"), 0);
    }

    #[test]
    fn mouse_or_stick_last_used_aims() {
        let mut a = MouseOrStick::default();
        // a touchpad never touched: the stick aims, in its dead zone too
        for stick in [[0, 0], [3000, 0], [30000, -20000], [0, 0]] {
            assert!(!a.mouse_aims([0, 0], stick, 12000));
        }
        // a knock on the desk, then the mouse moved (slowly)
        assert!(!a.mouse_aims([500, 0], [0, 0], 12000));
        assert!(!a.mouse_aims([1000, 0], [0, 0], 12000));
        assert!(a.mouse_aims([1500, 0], [0, 0], 12000));
        // back near the center, the stick drifting: still the mouse
        assert!(a.mouse_aims([0, 0], [7000, 0], 12000));
        // the stick pushed, held and released, the mouse left off the center
        assert!(!a.mouse_aims([20000, 0], [-20000, 0], 12000));
        assert!(!a.mouse_aims([20000, 0], [-30000, 0], 12000));
        assert!(!a.mouse_aims([20000, 0], [0, 0], 12000));
        // a stick at rest far off its center does not keep the aim
        let mut a = MouseOrStick::default();
        a.mouse_aims([0, 0], [20000, 0], 12000);
        assert!(a.mouse_aims([5000, 0], [20000, 0], 12000));
        assert!(a.mouse_aims([5000, 0], [20000, 0], 12000));
    }

    #[test]
    fn pad_pointer_moves_and_stays() {
        let mut p = PadPointer::new([Axis::RightX, Axis::RightY], 1000);
        // full tilt right for half the time across: half the axis
        let (x, y) = step(&mut p, &[(stick(32767, 0), false)], 500_000);
        assert!((32000..=32767).contains(&x) && y == 0, "{x} {y}");
        // released: it stays
        assert_eq!(step(&mut p, &[(stick(0, 0), false)], 500_000).0, x);
        // within the deadzone: no motion
        assert_eq!(step(&mut p, &[(stick(-11000, 0), false)], 500_000).0, x);
        // clamped at the edge
        assert_eq!(step(&mut p, &[(stick(32767, 0), false)], 2_000_000).0, 32767);
    }

    #[test]
    fn gun_moved_sets_pad_pointer() {
        let mut p = PadPointer::new([Axis::RightX, Axis::RightY], 1000);
        let gun = stick(-20000, 10000);
        assert_eq!(step(&mut p, &[(gun, true), (stick(0, 0), false)], 10_000), (-20000, 10000));
        // the gun still: the pad moves the pointer from there
        let (x, _) = step(&mut p, &[(gun, true), (stick(32767, 0), false)], 100_000);
        assert!(x > -15000, "{x}");
        // the gun moved: back where it points
        assert_eq!(step(&mut p, &[(stick(5000, -5000), true), (stick(0, 0), false)], 10_000), (5000, -5000));
    }

    /// Two joysticks SDL does not know as gamepads (its virtual devices), set up as player 1's
    /// virtual gamepads: one gamepad for the game, a third device the next player.
    #[test]
    fn virtual_gamepads_combined() {
        use sdl3::sys::joystick as sys;
        let _sdl = sdl3::init().unwrap();
        let _joysticks = _sdl.joystick().unwrap();
        let attach = |name: &std::ffi::CStr| unsafe {
            let desc = sys::SDL_VirtualJoystickDesc {
                version: size_of::<sys::SDL_VirtualJoystickDesc>() as u32,
                r#type: sys::SDL_JOYSTICK_TYPE_FLIGHT_STICK.0 as u16,
                naxes: 2,
                nbuttons: 4,
                nhats: 1,
                name: name.as_ptr(),
                ..std::mem::zeroed()
            };
            let id = sys::SDL_AttachVirtualJoystick(&desc);
            assert!(id.0 != 0);
            // the device's own handle, to move it
            (id, sys::SDL_OpenJoystick(id))
        };
        let (_, _other) = attach(c"Test Other");
        let (_, stick) = attach(c"Test Flight Stick");
        let (panel_id, panel) = attach(c"Test Panel");

        let root = std::env::temp_dir().join(format!("wal-virtual-pads-{}", std::process::id()));
        std::fs::create_dir_all(root.join("userprofiles")).unwrap();
        std::fs::write(
            root.join("userprofiles/virtual-pads.yaml"),
            "- {id: 1, name: Test Flight, inputs: {\n\
               +leftx: {device: Test Flight Stick, axis: 0, rest: 0, full: 32767}, -leftx: {device: Test Flight Stick, axis: 0, rest: 0, full: -32768},\n\
               a: {device: Test Flight Stick, button: button0}, b: {device: Test Panel, button: button0},\n\
               dpup: {device: Test Panel, button: hat0up}, r2: {device: Test Panel, button: button1}}}\n\
             - {id: 2, name: Test Arcade, inputs: {a: {device: Test Panel, button: button0}, r2: {device: Test Panel, button: button1}}}\n",
        )
        .unwrap();
        // both in every game's list; the second one has its own button layout: R2 is its top row 4
        let entry = |id| players::Pad::new(format!("virtual:{id}"), String::new());
        players::save(&root, &vec![entry(1), entry(2)]).unwrap();
        std::fs::write(root.join("userprofiles/pad-layout.yaml"), "all: {layout: modern}\ndevices: {Test Arcade: {layout: classic}}\n").unwrap();
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut config = Profile::load("globalvr/sin", Some(&repo), &[]).unwrap();
        config.root = root.clone();
        let input = &mut config.input;
        (input.keyboard_enabled, input.guns_enabled, input.ffb.enabled, input.stick_as_dpad) = (false, false, false, false);
        input.exit_keys.clear();
        input.devices.clear();
        input.pad_pointer.clear();
        // b is remapped by the game's own gamepad table
        input.gamepad = [("leftx", "lx"), ("a", "b1"), ("b", "b5"), ("dpup", "up"), ("l1", "b4"), ("r2", "b7")].map(|(k, v)| (k.to_string(), v.to_string())).into();
        let set = |j, axis: i16, button: bool, hat: u8| unsafe {
            assert!(sys::SDL_SetJoystickVirtualAxis(j, 0, axis));
            assert!(sys::SDL_SetJoystickVirtualButton(j, 0, button));
            assert!(sys::SDL_SetJoystickVirtualHat(j, 0, hat));
        };
        let r2 = |j, down| assert!(unsafe { sys::SDL_SetJoystickVirtualButton(j, 1, down) });
        let frame = |hub: &mut Hub| {
            for _ in 0..5 {
                hub.poll(Duration::from_millis(5));
            }
            hub.frame().players
        };
        let bit = |n: &str| wal_protocol::button::from_name(n).unwrap();
        {
            // the first one of the list: the two joysticks, one gamepad
            let mut hub = Hub::new(&config).unwrap();
            assert_eq!(hub.virtuals.len(), 1);
            set(stick, -32768, false, 0);
            set(panel, 0, true, 1);
            let p = frame(&mut hub);
            assert_eq!((p[0].axis(Axis::LeftX), p[0].buttons), (-32768, bit("b5") | bit("up")));
            assert!(p[1..].iter().all(|p| p.buttons == 0));
            set(stick, 0, true, 0);
            set(panel, 0, false, 0);
            r2(panel, true);
            let p = frame(&mut hub);
            assert_eq!((p[0].axis(Axis::LeftX), p[0].buttons), (0, bit("b1") | bit("b7")));
            // the panel unplugged with R2 held: released; plugged again: back in it
            assert!(unsafe { sys::SDL_DetachVirtualJoystick(panel_id) });
            assert_eq!(frame(&mut hub)[0].buttons, bit("b1"));
            let (_, panel) = attach(c"Test Panel");
            frame(&mut hub);
            r2(panel, true);
            assert_eq!(frame(&mut hub)[0].buttons, bit("b1") | bit("b7"));
            r2(panel, false);
            set(stick, 0, false, 0);
            frame(&mut hub);
            // the community's mappings: controllers SDL's own list lacks (of this platform)
            let known = if cfg!(windows) {
                ("03000000380800001889000000000000", "AtGames Legends Gamer Pro")
            } else {
                ("03000000c82d00000631000000010000", "8BitDo Adapter 2")
            };
            let line = format!("{},{},", known.0, known.1);
            assert!(hub.gamepads.mappings().unwrap().iter().any(|m| m.starts_with(&line)), "{line}");

            drop(hub);
            // the game's own list: the other one, made of the same panel
            config.input.players = vec![entry(2)];
            let mut hub = Hub::new(&config).unwrap();
            assert_eq!(hub.virtuals[0].pad.name, "Test Arcade");
            set(panel, 0, true, 0);
            r2(panel, true);
            assert_eq!(frame(&mut hub)[0].buttons, bit("b1") | bit("b4"));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
