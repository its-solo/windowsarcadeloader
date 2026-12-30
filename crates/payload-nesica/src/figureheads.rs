//! Figureheads Ace (Square Enix / Taito, NESiCAxLive, Type X3, 2017:
//! `Binaries\Win64\FusionGameArcade-TypeX.exe`, 64-bit, Unreal Engine 3, Direct3D 9),
//! `WAL_NESICA_GAME=figureheads`. One player: the left hand's controller (an analog stick and
//! seven buttons) and a mouse.
//!
//! * FastIO 0x4120: 0x40 test, 0x04 service, 0x08 SELECT, 0x10 ENTER, bit 22 F1, 20 F2, 18 F3,
//!   16 F4, 11 F5, 5 F6, 13 the stick pushed (F7 is never read). 0x4128: the stick, X in bits
//!   8-15 (0x29 to 0xD3), Y in bits 0-7 (0x2D to 0xCB). Coins: 0x4140 as a counter.
//! * The mouse: Unreal reads its motion and wheel from DirectInput's buffered data (the fake
//!   DirectInput's, `dinput::set_mouse_motion`), its buttons and the keys from the window's
//!   messages, released when `GetKeyState` no longer sees them down. The side buttons are the
//!   keys G and F (bound to the same actions by the game's PCArcadeInput.ini).
//!
//! Player 1's controls: the left stick or the d-pad moves; the right stick or the mouse as a
//! trackball (its wrapping position on the pedal axes, the profile's `mouse_wrap`) aims and moves
//! the menus' cursor; b7 left button (shoot), b8 right button (aim), b3 / b4 the side buttons
//! (special weapon, close combat), b1 the stick pushed (reload), b2 / kp2 the wheel down / up (one
//! notch a press: change weapon), b5 F1 (jump), b6 F2, start ENTER, kp0 SELECT, kp1 the wheel button,
//! kp3-kp6 F3-F6.
//!
//! * Free play: the store settings' `bFreeToPlay`, set each time the game loads or resets them
//!   (`UFusionArcadeGameLocalData`'s LoadStoreSetting and ResetStoreSetting, virtual functions).
//! * The game's servers: `figureheads_server.rs`, `figureheads_player.rs`.
//!
//! `WAL_NESICA_MOUSE_SPEED` (the right stick's full tilt, mouse counts a second, default 1500),
//! `WAL_NESICA_MOUSE_GAIN` (counts sent for one of the mouse, default 1).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::{dinput, gun, iat, input, input_filter, log};
use wal_protocol::{Axis, button};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

pub(crate) fn detected() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WAL_NESICA_GAME").is_ok_and(|v| v.trim().eq_ignore_ascii_case("figureheads")))
}

pub(crate) fn init() {
    // the embedded browser's helper processes (fh.exe) load the same iDmacDrv64.dll
    if wal_payload_common::patches::exe_name().eq_ignore_ascii_case("fh.exe") {
        return;
    }
    crate::figureheads_server::start();
    free_play();
    // the fake DirectInput's system keyboard (never a key) and mouse
    dinput::set_keyboard(|_| {});
    dinput::set_mouse_motion(motion);
    let exe = iat::game_module();
    input_filter::init(exe, key_held);
    input_filter::own_mouse(exe);
    std::thread::spawn(buttons_thread);
    log!("figureheads: controls from the virtual sticks");
}

// ── the left hand's controller ───────────────────────────────────────────────────────────

/// FastIO 0x4120 (player 1's controls; test and service from any player).
pub(crate) fn switches() -> u32 {
    let p = input(0);
    let bits = [
        (button::START, 0x10),
        (button::KP0, 0x08),
        (button::B5, 1 << 22),
        (button::B6, 1 << 20),
        (button::KP0 << 3, 1 << 18),
        (button::KP0 << 4, 1 << 16),
        (button::KP0 << 5, 1 << 11),
        (button::KP0 << 6, 1 << 5),
        (button::B1, 1 << 13),
    ];
    let mut v = bits.iter().filter(|(b, _)| p.pressed(*b)).fold(0, |v, (_, bit)| v | bit);
    for player in 0..wal_protocol::MAX_PLAYERS {
        let s = input(player);
        if s.pressed(button::TEST) {
            v |= 0x40;
        }
        if s.pressed(button::SERVICE) {
            v |= 0x04;
        }
    }
    v
}

/// FastIO 0x4128: the stick, the d-pad at full tilt.
pub(crate) fn analogs() -> u32 {
    let p = input(0);
    let axis = |neg: u32, pos: u32, axis: Axis| match (p.pressed(neg), p.pressed(pos)) {
        (true, false) => -1.0,
        (false, true) => 1.0,
        _ => p.axis(axis) as f32 / 32767.0,
    };
    stick(axis(button::LEFT, button::RIGHT, Axis::LeftX), axis(button::UP, button::DOWN, Axis::LeftY))
}

/// The register of a stick at `x` (right positive), `y` (down positive), -1..1, in the ranges the
/// game scales.
fn stick(x: f32, y: f32) -> u32 {
    let byte = |v: f32, low: f32, high: f32| ((low + high) / 2.0 + v.clamp(-1.0, 1.0) * (high - low) / 2.0).round() as u32;
    byte(x, 41.0, 211.0) << 8 | byte(y, 45.0, 203.0)
}

// ── the mouse ────────────────────────────────────────────────────────────────────────────

/// The stick's dead zone (of 32767).
const DEAD_ZONE: f64 = 4000.0;
/// One notch of the wheel.
const NOTCH: i32 = 120;

fn env_f64(name: &str, default: f64) -> f64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// A stick axis, -1..1 past its dead zone, its response curved (fine aim near the center).
fn tilt(v: i16) -> f64 {
    let v = v as f64;
    if v.abs() < DEAD_ZONE {
        return 0.0;
    }
    let t = ((v.abs() - DEAD_ZONE) / (32767.0 - DEAD_ZONE)).min(1.0);
    t * t * v.signum()
}

/// The motion of a pedal axis carrying a wrapping counter (0..32767) since `last`.
fn trackball(now: i16, last: &mut Option<i16>) -> f64 {
    let Some(was) = last.replace(now) else { return 0.0 };
    let d = (now as i32 - was as i32).rem_euclid(32768);
    (if d >= 16384 { d - 32768 } else { d }) as f64
}

struct Mouse {
    at: Option<Instant>,
    counters: [Option<i16>; 2],
    /// Fractions of a count not sent yet.
    rest: [f64; 2],
    wheel_held: [bool; 2],
    speed: f64,
    gain: f64,
}

static MOUSE: Mutex<Option<Mouse>> = Mutex::new(None);

/// The mouse's motion since the previous call (X, Y, wheel): the game polls it every frame.
fn motion() -> [i32; 3] {
    let mut mouse = MOUSE.lock().unwrap();
    let m = mouse.get_or_insert_with(|| Mouse {
        at: None,
        counters: [None; 2],
        rest: [0.0; 2],
        wheel_held: [false; 2],
        speed: env_f64("WAL_NESICA_MOUSE_SPEED", 1500.0),
        gain: env_f64("WAL_NESICA_MOUSE_GAIN", 1.0),
    });
    let now = Instant::now();
    // a loading screen between two polls: not one big jump
    let dt = m.at.replace(now).map_or(0.0, |t| (now - t).as_secs_f64().min(0.1));
    let p = input(0);
    let mut out = [0; 3];
    for (i, (axis, counter)) in [(Axis::RightX, Axis::Accel), (Axis::RightY, Axis::Brake)].into_iter().enumerate() {
        m.rest[i] += tilt(p.axis(axis)) * m.speed * dt + trackball(p.axis(counter), &mut m.counters[i]) * m.gain;
        let whole = m.rest[i].trunc();
        m.rest[i] -= whole;
        out[i] = whole as i32;
    }
    for (held, (b, notch)) in m.wheel_held.iter_mut().zip([(button::B2, -NOTCH), (button::KP0 << 2, NOTCH)]) {
        let now = p.pressed(b);
        if now && !std::mem::replace(held, now) {
            out[2] += notch;
        }
    }
    out
}

/// The mouse buttons and keys sent as window messages: virtual button, virtual key, messages down
/// and up (0: a key's) and `MK_` flag.
const BUTTONS: [(u32, u16, u32, u32, usize); 5] = [
    (button::B7, 0x01, WM_LBUTTONDOWN, WM_LBUTTONUP, 0x01),
    (button::B8, 0x02, WM_RBUTTONDOWN, WM_RBUTTONUP, 0x02),
    (button::KP0 << 1, 0x04, WM_MBUTTONDOWN, WM_MBUTTONUP, 0x10),
    (button::B3, b'G' as u16, 0, 0, 0),
    (button::B4, b'F' as u16, 0, 0, 0),
];
/// Those down for the game (bit n: `BUTTONS[n]`).
static HELD: AtomicU32 = AtomicU32::new(0);

fn key_held(vk: i32) -> bool {
    let held = HELD.load(Ordering::Relaxed);
    BUTTONS.iter().enumerate().any(|(i, b)| b.1 as i32 == vk && held >> i & 1 != 0)
}

/// Sends the buttons' presses and releases to the game window.
fn buttons_thread() {
    /// The shortest press: the game reads the buttons once a frame.
    const MIN_PRESS: Duration = Duration::from_millis(50);
    let mut since: [Option<Instant>; BUTTONS.len()] = [None; BUTTONS.len()];
    loop {
        std::thread::sleep(Duration::from_millis(4));
        let p = input(0);
        let hwnd = gun::find_window();
        if hwnd.is_null() {
            continue;
        }
        for (i, &(b, vk, down, up, _)) in BUTTONS.iter().enumerate() {
            let press = p.pressed(b);
            let change = match since[i] {
                None => press,
                Some(t) => !press && t.elapsed() >= MIN_PRESS,
            };
            if !change {
                continue;
            }
            since[i] = press.then(Instant::now);
            // held before the message: the game checks the key's state while it handles it
            if press {
                HELD.fetch_or(1 << i, Ordering::Relaxed);
            } else {
                HELD.fetch_and(!(1 << i), Ordering::Relaxed);
            }
            if down == 0 {
                input_filter::post_key(hwnd, vk, press);
                continue;
            }
            let flags = BUTTONS.iter().zip(&since).filter(|(_, s)| s.is_some()).fold(0, |f, (b, _)| f | b.4);
            let (x, y) = gun::client_area(hwnd).map_or((0, 0), |(_, _, w, h)| (w as i32 / 2, h as i32 / 2));
            input_filter::post_mouse(hwnd, if press { down } else { up }, x, y, flags);
        }
    }
}

// ── free play ────────────────────────────────────────────────────────────────────────────

/// `UFusionArcadeGameLocalData`'s virtual function slots: LoadStoreSetting, ResetStoreSetting
/// (RVAs of the slots, of their functions).
const SLOTS: [(usize, usize); 2] = [(0x26B_7F58, 0x182_CA90), (0x26B_7F68, 0x182_D030)];
static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static FREE: AtomicU32 = AtomicU32::new(0);

/// The settings object of the local data, its flags (bit 1: `bFreeToPlay`).
const SETTING: usize = 0x68;
const FLAGS: usize = 0x68;

unsafe fn load_or_reset(slot: usize, this: usize) -> usize {
    unsafe {
        let f: unsafe extern "system" fn(usize) -> usize = std::mem::transmute(ORIGINALS[slot].load(Ordering::Relaxed));
        let r = f(this);
        let setting = *((this + SETTING) as *const usize);
        if setting != 0 {
            let flags = (setting + FLAGS) as *mut u32;
            *flags = *flags & !2 | FREE.load(Ordering::Relaxed) << 1;
        }
        r
    }
}

unsafe extern "system" fn load_setting(this: usize) -> usize {
    unsafe { load_or_reset(0, this) }
}

unsafe extern "system" fn reset_setting(this: usize) -> usize {
    unsafe { load_or_reset(1, this) }
}

fn free_play() {
    // no choice made: the operator's setting
    let Some(free) = wal_payload_common::free_play("WAL_NESICA_FREEPLAY") else { return };
    let base = iat::game_module();
    if SLOTS.iter().any(|&(slot, f)| unsafe { *((base + slot) as *const usize) } != base + f) {
        log!("figureheads: unknown executable: free play left to the test menu");
        return;
    }
    FREE.store(free as u32, Ordering::Relaxed);
    let hooks = [load_setting as *const () as usize, reset_setting as *const () as usize];
    for (i, &(slot, f)) in SLOTS.iter().enumerate() {
        ORIGINALS[i].store(base + f, Ordering::Relaxed);
        let at = (base + slot) as *mut usize;
        unsafe {
            let mut old = 0;
            VirtualProtect(at as _, 8, PAGE_READWRITE, &mut old);
            at.write(hooks[i]);
            VirtualProtect(at as _, 8, old, &mut old);
        }
    }
    log!("figureheads: free play {}", if free { "on" } else { "off" });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_ranges() {
        assert_eq!(stick(0.0, 0.0), 126 << 8 | 124);
        assert_eq!(stick(-1.0, 1.0), 41 << 8 | 203);
        assert_eq!(stick(1.0, -1.0), 211 << 8 | 45);
    }

    #[test]
    fn mouse_counter_wraps() {
        let mut last = None;
        assert_eq!(trackball(32760, &mut last), 0.0);
        assert_eq!(trackball(4, &mut last), 12.0);
        assert_eq!(trackball(32764, &mut last), -8.0);
    }
}
