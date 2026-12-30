//! SEGA Rally 3's test menu, drawn by the payload over the game (`WAL_D3D9_OVERLAY=1`).
//!
//! The game has none: on the cabinet its TEST and SERVICE buttons were the GameShell's
//! (`Rally.exe` only reads the board's wheel, pedals and the buttons of report byte 6, and takes
//! the shell's credits), and this package has no shell. So:
//!
//! * TEST opens / closes the menu: the cabinet's settings (read only: the profile's options) and
//!   the input test, the wheel, the pedals and each board button as the game gets them (the
//!   profile's mapping, so a swapped or missing button shows here). The game sees a board at
//!   rest while the menu is open.
//! * SERVICE adds a credit, in the menu or in the game.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::card_ui::{Canvas, look};
use wal_payload_common::d3d9_quads::{Image, draw_over, lost, quad, release, state_block, texture, update_texture};
use wal_payload_common::{input, log, screenshot};
use wal_protocol::{Axis, button};

type P = *mut c_void;

static OPEN: AtomicBool = AtomicBool::new(false);

/// The menu is showing.
pub(crate) fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// The menu's picture, in canvas pixels (stretched over the screen).
const W: i32 = 960;
const H: i32 = 540;
/// The picture is made again at most this often.
const REFRESH: Duration = Duration::from_millis(50);

struct Res {
    device: usize,
    states: P,
    tex: P,
    made: Option<Instant>,
}

unsafe impl Send for Res {}

static RES: Mutex<Option<Res>> = Mutex::new(None);

pub(crate) fn init() {
    screenshot::set_overlay(draw, reset);
    std::thread::spawn(|| {
        // a button held at start is not a press
        let (mut test, mut service) = (true, true);
        loop {
            let stick = input(0);
            let (t, s) = (stick.pressed(button::TEST), stick.pressed(button::SERVICE));
            if t && !test {
                let open = !OPEN.fetch_xor(true, Ordering::Relaxed);
                log!("rally3 menu: TEST, {}", if open { "open" } else { "closed" });
            }
            if s && !service {
                match crate::add_credit() {
                    Some(n) => log!("rally3 menu: SERVICE, {n} credits"),
                    None => log!("rally3 menu: SERVICE, no credit count (WAL_EUROPAR_CREDITS)"),
                }
            }
            (test, service) = (t, s);
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    log!("rally3 menu: TEST opens the test menu, SERVICE adds a credit");
}

unsafe fn reset(_dev: P) {
    if let Some(res) = RES.lock().unwrap().take() {
        unsafe {
            release(res.tex);
            release(res.states);
        }
    }
}

unsafe fn draw(dev: P, _window: P) -> Option<P> {
    if !is_open() {
        return None;
    }
    unsafe {
        if lost(dev) {
            reset(dev);
            return None;
        }
        let mut guard = RES.lock().unwrap();
        if guard.as_ref().is_some_and(|r| r.device != dev as usize) {
            drop(guard);
            reset(dev);
            guard = RES.lock().unwrap();
        }
        if guard.is_none() {
            let states = state_block(dev);
            if states.is_null() {
                return None;
            }
            *guard = Some(Res { device: dev as usize, states, tex: std::ptr::null_mut(), made: None });
        }
        let res = guard.as_mut().unwrap();
        if res.tex.is_null() || res.made.is_none_or(|t| t.elapsed() >= REFRESH) {
            let image = Image { w: W as u32, h: H as u32, bgra: page().bgra() };
            if res.tex.is_null() {
                res.tex = texture(dev, &image);
            } else if !update_texture(res.tex, &image) {
                release(res.tex);
                res.tex = texture(dev, &image);
            }
            res.made = Some(Instant::now());
        }
        let (states, tex) = (res.states, res.tex);
        if tex.is_null() {
            return None;
        }
        draw_over(dev, states, |w, h| quad(dev, tex, (0.0, 0.0, w as f32, h as f32)));
    }
    None
}

fn setting(var: &str) -> Option<String> {
    std::env::var(var).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// The menu's page now.
fn page() -> Canvas {
    let mut c = Canvas::new(W, H, 2.0);
    c.fill_rect(0.0, 0.0, W as f32, H as f32, 0xE6101012);
    c.fill_rect(24.0, 24.0, W as f32 - 24.0, 26.0, look::ACCENT);
    c.fill_rect(24.0, H as f32 - 28.0, W as f32 - 24.0, H as f32 - 26.0, look::ACCENT);
    c.write(32.0, 36.0, look::TITLE, "SEGA RALLY 3  -  TEST MENU");

    // the cabinet
    let free = wal_payload_common::free_play("WAL_EUROPAR_FREEPLAY");
    let credits = crate::credits().map_or("-".to_string(), |n| n.to_string());
    let lines = [
        ("CREDITS", if free == Some(true) { format!("{credits}  (free play)") } else { credits }),
        ("FREE PLAY", free.map_or("game setting".to_string(), |on| if on { "ON" } else { "OFF" }.to_string())),
        ("RESOLUTION", setting("WAL_EUROPAR_RESOLUTION").unwrap_or_else(|| "game setting".to_string())),
        ("FORCE FEEDBACK", format!("{}%", setting("WAL_EUROPAR_FFB").unwrap_or_else(|| "100".to_string()))),
    ];
    let mut y = 84.0;
    for (name, value) in lines {
        c.write(48.0, y, look::DIM, name);
        c.write(330.0, y, look::INK, &value);
        y += 32.0;
    }

    // the input test
    y += 14.0;
    c.write(32.0, y, look::TITLE, "INPUT TEST");
    y += 38.0;
    let stick = input(0);
    for (name, value) in [("WHEEL", stick.axis_u8(Axis::LeftX)), ("GAS", stick.axis_u8(Axis::Accel)), ("BRAKE", stick.axis_u8(Axis::Brake))] {
        c.write(48.0, y, look::DIM, name);
        let (x0, x1) = (330.0, 750.0);
        c.fill_rect(x0, y + 4.0, x1, y + 22.0, 0xFF2A2A28);
        if name == "WHEEL" {
            // from the middle
            let mid = (x0 + x1) / 2.0;
            let at = x0 + (x1 - x0) * value as f32 / 255.0;
            c.fill_rect(mid.min(at), y + 4.0, mid.max(at), y + 22.0, look::ACTION);
            c.fill_rect(mid - 1.0, y + 2.0, mid + 1.0, y + 24.0, look::INK);
        } else {
            c.fill_rect(x0, y + 4.0, x0 + (x1 - x0) * value as f32 / 255.0, y + 22.0, look::ACTION);
        }
        c.write(780.0, y, look::INK, &format!("{value:3}"));
        y += 32.0;
    }

    // the board's buttons, then the cabinet's
    y += 12.0;
    let mut x = 48.0;
    let cell = |c: &mut Canvas, label: &str, on: bool, x: &mut f32, y: f32| {
        let w = c.measure(label) + 28.0;
        let (fill, ink) = if on { (look::ACTION, look::ON_ACTION) } else { (0xFF2A2A28, look::DIM) };
        c.fill_rect(*x, y, *x + w, y + 34.0, fill);
        c.write(*x + 14.0, y + 4.0, ink, label);
        *x += w + 12.0;
    };
    for (name, on) in crate::happ::rally3_buttons() {
        cell(&mut c, &name.replace('_', " ").to_uppercase(), on, &mut x, y);
    }
    y += 48.0;
    x = 48.0;
    for (label, bit) in [("TEST", button::TEST), ("SERVICE", button::SERVICE), ("COIN", button::COIN)] {
        cell(&mut c, label, stick.pressed(bit), &mut x, y);
    }

    c.write(32.0, H as f32 - 64.0, look::FAINT, "TEST: close      SERVICE: add a credit");
    c
}
