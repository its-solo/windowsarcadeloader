//! Virtua Fighter 5 Final Showdown run alone (`vfes.exe`): the entry menus after START, drawn
//! by the payload.
//!
//! The game core (`vf5fs-pxd-w64-Retail_APM3.dll`) is made to run inside Virtua Fighter eSports'
//! `eve.exe`: it hands its screens to a host callback (the frame context's `+0x1fe10`, its user
//! data `+0x1fe18`) and draws its own ones when there is none, the case of `vfes.exe`. Character
//! select, the fights and the attract mode have their own drawing; the entry task
//! (`TaskApm3Entry`: Aime or guest, matching, arcade or training) has not: a black screen that
//! still answers the buttons.
//!
//! The task's control method (its vtable's slot 2) runs here with a callback of the payload's in
//! the context, for that call only: the task gives it each frame its screen (command `0x31`, a
//! small structure: [`Screen`]), drawn over the picture (`canvas_d3d11`). The rest of the core
//! still sees no host. Nothing is replaced in another build of the core (the slot is compared).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::canvas_d3d11::{self, Frame};
use wal_payload_common::card_ui::{Canvas, look};
use wal_payload_common::{log, patches};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

type P = *mut c_void;

/// The core's `TaskApm3Entry` vtable slot of its control method, the method, and the pointer to
/// the frame's context.
const SLOT: usize = 0x55_13d8;
const CONTROL: usize = 0x21_acc0;
const CONTEXT: usize = 0xc3_b6f0;
/// In the context: the host's callback (its user data, unused here, is right after).
const CALLBACK: usize = 0x1_fe10;

/// The host commands answered: the entry screen of this frame, a text's address.
const ENTRY_SCREEN: u32 = 0x31;
const TEXT: u32 = 0x74;

/// Without a screen from the task for that long, it is over.
const GONE: Duration = Duration::from_millis(250);
/// The task gives no screen while it waits (the card reader, the servers): the last one stays
/// that long before the waiting one.
const WAIT: Duration = Duration::from_millis(400);

static BASE: AtomicUsize = AtomicUsize::new(0);

/// What the entry task shows (the fields of command `0x31`'s structure used here).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Screen {
    /// Odd or even: opening, then open, for most (see [`Menu::of`]); 0 none this frame.
    kind: u8,
    selection: u8,
    /// A yes / no question's: 1, 2 the card's confirmation, 3 the play terms.
    question: u8,
    seconds: u16,
    password: u16,
    /// The choices not available, one bit each.
    greyed: u16,
    matches: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Menu {
    PlayMode,
    CardReading,
    AccessCode,
    Question,
    UserData,
    Matching,
    Password,
    GameMode,
    Wait,
}

impl Menu {
    fn of(kind: u8) -> Option<Menu> {
        Some(match kind {
            1 | 2 => Menu::PlayMode,
            3 | 4 => Menu::CardReading,
            5 | 6 => Menu::AccessCode,
            7 | 8 => Menu::Question,
            9 | 10 => Menu::UserData,
            11 | 12 => Menu::Matching,
            13 | 14 => Menu::Password,
            15 | 16 => Menu::GameMode,
            _ => return None,
        })
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Shown {
    menu: Menu,
    screen: Screen,
    /// The player's name, or the card's access code.
    text: String,
}

struct State {
    shown: Shown,
    /// The task's last call, and its last one with a screen.
    called: Instant,
    given: Instant,
    drawn: Option<Shown>,
    /// The last opening frame.
    opening: Option<Shown>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The game this is for: the core's own loader, not eve.exe (a host with its own menus).
pub(crate) fn wanted() -> bool {
    patches::exe_name().eq_ignore_ascii_case("vfes.exe")
}

/// From the payload's start: the menus' canvas over the picture.
pub(crate) fn init() {
    canvas_d3d11::set(frame);
}

/// The core is loaded at `base`: its entry task's control method taken.
pub(crate) fn core_loaded(base: usize) {
    // SizeOfImage: another module of that name may be smaller
    let size = unsafe {
        let pe = base + *((base + 0x3c) as *const u32) as usize;
        *((pe + 0x50) as *const u32) as usize
    };
    if size < CONTEXT + 8 || unsafe { *((base + SLOT) as *const usize) } != base + CONTROL {
        log!("vf5fs: another build of the core: its entry menus are not drawn");
        return;
    }
    BASE.store(base, Ordering::Relaxed);
    let slot = (base + SLOT) as *mut usize;
    unsafe {
        let mut old = 0;
        if VirtualProtect(slot as P, 8, PAGE_READWRITE, &mut old) == 0 {
            log!("vf5fs: the entry task's vtable cannot be written");
            return;
        }
        *slot = control as *const () as usize;
        VirtualProtect(slot as P, 8, old, &mut old);
    }
    log!("vf5fs: the entry menus drawn by the payload");
}

/// `TaskApm3Entry`'s control method, once per frame: true when the task ends.
extern "system" fn control(task: P) -> u8 {
    let base = BASE.load(Ordering::Relaxed);
    let real: extern "system" fn(P) -> u8 = unsafe { std::mem::transmute(base + CONTROL) };
    let context = unsafe { *((base + CONTEXT) as *const usize) };
    if context == 0 {
        return real(task);
    }
    let callback = (context + CALLBACK) as *mut usize;
    if unsafe { *callback } != 0 {
        return real(task);
    }
    unsafe { *callback = host as *const () as usize };
    let ended = real(task);
    unsafe { *callback = 0 };
    let mut state = STATE.lock().unwrap();
    if ended != 0 {
        *state = None;
    } else if let Some(state) = state.as_mut() {
        state.called = Instant::now();
    }
    ended
}

unsafe fn c_text(address: usize) -> String {
    if address == 0 {
        return String::new();
    }
    let text = unsafe { std::ffi::CStr::from_ptr(address as *const _) };
    readable(text.to_bytes())
}

/// A player's name in the menus' font: the full width letters (UTF-8, or Shift-JIS) as ASCII.
fn readable(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text
            .chars()
            .map(|c| match c {
                '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or('?'),
                '\u{3000}' => ' ',
                c => c,
            })
            .take(40)
            .collect();
    }
    let (mut text, mut i) = (String::new(), 0);
    while i < bytes.len() {
        let pair = (bytes[i], bytes.get(i + 1).copied().unwrap_or(0));
        let (c, used) = match pair {
            (0x20..=0x7e, _) => (bytes[i] as char, 1),
            (0x81, 0x40) => (' ', 2),
            (0x82, low @ 0x4f..=0x58) => ((low - 0x4f + b'0') as char, 2),
            (0x82, low @ 0x60..=0x79) => ((low - 0x60 + b'A') as char, 2),
            (0x82, low @ 0x81..=0x9a) => ((low - 0x81 + b'a') as char, 2),
            (0x81..=0x9f | 0xe0..=0xfc, _) => ('?', 2),
            _ => ('?', 1),
        };
        text.push(c);
        i += used;
    }
    text
}

/// The host's callback: `argument` is the command's structure.
extern "system" fn host(_user: P, command: u32, argument: *mut u8) -> u32 {
    if argument.is_null() {
        return 0;
    }
    match command {
        TEXT => unsafe { (argument.add(8) as *mut usize).write_unaligned(0) },
        ENTRY_SCREEN => {
            let byte = |at: usize| unsafe { *argument.add(at) };
            let word = |at: usize| unsafe { (argument.add(at) as *const u16).read_unaligned() };
            let long = |at: usize| unsafe { (argument.add(at) as *const u32).read_unaligned() };
            let pointer = |at: usize| unsafe { (argument.add(at) as *const usize).read_unaligned() };
            let screen = Screen {
                kind: byte(0),
                selection: byte(1),
                question: byte(2),
                // frames left (0xffff: below zero)
                seconds: if word(0xc) == u16::MAX { 0 } else { word(0xc) / 60 },
                password: word(0xe),
                greyed: word(0x10),
                matches: long(0x18).saturating_add(long(0x1c)),
            };
            let text = match Menu::of(screen.kind) {
                Some(Menu::UserData) => unsafe { c_text(pointer(0x40)) },
                Some(Menu::AccessCode) => unsafe { c_text(pointer(0x48)) },
                _ => String::new(),
            };
            show(screen, text, Instant::now());
        }
        _ => {}
    }
    0
}

/// A frame of the entry task.
fn show(screen: Screen, text: String, now: Instant) {
    let mut guard = STATE.lock().unwrap();
    let menu = Menu::of(screen.kind);
    let Some(state) = guard.as_mut() else {
        let shown = Shown { menu: menu.unwrap_or(Menu::Wait), screen, text };
        *guard = Some(State { opening: Some(shown.clone()), shown, called: now, given: now, drawn: None });
        return;
    };
    state.called = now;
    match menu {
        Some(menu) => {
            state.given = now;
            // the opening frame (odd) has the texts and still the last screen's time and no
            // selection: kept for the next one, which is shown
            let opening = Shown { menu, screen, text };
            if screen.kind % 2 == 1 && menu != Menu::CardReading {
                state.opening = Some(opening);
                return;
            }
            let mut next = opening;
            if let Some(o) = state.opening.as_ref().filter(|o| o.menu == menu) {
                if next.text.is_empty() {
                    next.text = o.text.clone();
                }
                if menu == Menu::UserData {
                    next.screen.matches = o.screen.matches;
                }
                if menu == Menu::Question {
                    next.screen.question = o.screen.question;
                }
            }
            state.shown = next;
        }
        // the card reader's screen stays while the card is awaited
        None if state.shown.menu == Menu::CardReading => state.shown.screen.seconds = screen.seconds,
        None if now.duration_since(state.given) > WAIT => {
            state.shown = Shown { menu: Menu::Wait, screen: Screen::default(), text: String::new() };
        }
        None => {}
    }
}

/// `canvas_d3d11`'s: the menu over a `w` x `h` picture.
fn frame(w: i32, h: i32, fresh: bool) -> Frame {
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return Frame::Hidden };
    if state.called.elapsed() > GONE {
        *guard = None;
        return Frame::Hidden;
    }
    if !fresh && state.drawn.as_ref() == Some(&state.shown) {
        return Frame::Unchanged;
    }
    state.drawn = Some(state.shown.clone());
    let mut canvas = Canvas::new(w, h, (h as f32 / 360.0).round().max(1.0));
    draw(&mut canvas, &state.shown);
    Frame::Pixels(canvas.bgra())
}

/// A choice's box: title, what it is, and its place (fractions of the picture).
type Choice = (&'static str, &'static str, [f32; 4]);

const PLAY_MODES: [Choice; 3] = [
    ("PLAY WITH AIME", "Your records are saved on the card", [0.08, 0.27, 0.49, 0.56]),
    ("PLAY AS A GUEST", "Nothing is saved", [0.51, 0.27, 0.92, 0.56]),
    ("ACCESS CODE", "Shows the card's access code", [0.29, 0.62, 0.71, 0.79]),
];
const MATCHINGS: [Choice; 4] = [
    ("NATIONAL VERSUS", "Players of the whole country", [0.08, 0.27, 0.49, 0.51]),
    ("IN-STORE VERSUS", "Players of the same shop", [0.51, 0.27, 0.92, 0.51]),
    ("PASSWORD VERSUS", "Players with the same password", [0.08, 0.55, 0.49, 0.79]),
    ("PLAY ALONE", "Without matching", [0.51, 0.55, 0.92, 0.79]),
];
const GAME_MODES: [Choice; 2] = [
    ("ARCADE", "Fight the CPU; a defeat is game over", [0.08, 0.33, 0.49, 0.72]),
    ("TRAINING", "Free practice; ends with the time", [0.51, 0.33, 0.92, 0.72]),
];
/// Chosen with up and down: "back", the first, below.
const USER_DATA: [Choice; 2] = [
    ("BACK", "", [0.08, 0.60, 0.52, 0.79]),
    ("PLAY WITH THIS DATA", "", [0.08, 0.27, 0.52, 0.56]),
];
const NO_YES: [Choice; 2] = [("NO", "", [0.20, 0.60, 0.49, 0.76]), ("YES", "", [0.51, 0.60, 0.80, 0.76])];

const BACKGROUND: u32 = 0xFF141416;
const BAND: u32 = 0xFF000000;

fn centred(c: &mut Canvas, x0: f32, x1: f32, y: f32, color: u32, text: &str, size: f32) {
    let width = c.measure_at(text, size);
    c.write_at(((x0 + x1 - width) / 2.0).floor(), y.floor(), color, text, size);
}

fn choices(c: &mut Canvas, list: &[Choice], selection: u8, greyed: u16) {
    let (w, h, font) = (c.w as f32, c.h as f32, c.font);
    for (i, (title, about, [x0, y0, x1, y1])) in list.iter().enumerate() {
        let (a, b) = ((x0 * w, y0 * h), (x1 * w, y1 * h));
        let off = greyed & (1 << i) != 0;
        let on = usize::from(selection) == i && !off;
        let (fill, border, ink) = match (on, off) {
            (true, _) => (look::alpha(look::ACCENT, 0.30), look::ACCENT, look::INK),
            (_, true) => (look::TILE, look::LINE, look::FAINT),
            _ => (look::TILE, look::OUTLINE, look::DIM),
        };
        c.frame(a, b, font, fill, border, if on { font / 6.0 } else { 1.0 });
        let about = if off { "Not available" } else { *about };
        // the title and, under it, what it is
        let mut size = font * 2.0;
        if c.measure_at(title, size) > b.0 - a.0 - font {
            size = font;
        }
        let height = size + if about.is_empty() { 0.0 } else { font * 1.6 };
        let top = (a.1 + b.1 - height) / 2.0;
        centred(c, a.0, b.0, top, ink, title, size);
        if !about.is_empty() {
            centred(c, a.0, b.0, top + size + font * 0.6, if off { look::FAINT } else { look::DIM }, about, font);
        }
    }
}

fn draw(c: &mut Canvas, shown: &Shown) {
    let (w, h, font) = (c.w as f32, c.h as f32, c.font);
    let screen = &shown.screen;
    c.fill_rect(0.0, 0.0, w, h, BACKGROUND);
    c.fill_rect(0.0, 0.0, w, h * 0.16, BAND);
    c.fill_rect(0.0, h * 0.16, w, h * 0.16 + font / 4.0, look::ACCENT);
    c.fill_rect(0.0, h * 0.88, w, h, BAND);
    c.fill_rect(0.0, h * 0.88, w, h * 0.88 + font / 4.0, look::ACTION);
    let (title, about) = match shown.menu {
        Menu::PlayMode => ("PLAY MODE SELECT", "Choose how to play"),
        Menu::CardReading => ("CARD READING", ""),
        Menu::AccessCode => ("ACCESS CODE", ""),
        Menu::Question => ("CONFIRMATION", ""),
        Menu::UserData => ("USER DATA", "The data to play with"),
        Menu::Matching => ("MATCHING SELECT", "Choose who to play with"),
        Menu::Password => ("PASSWORD", "Four digits, the same for each player"),
        Menu::GameMode => ("GAME MODE SELECT", "Choose the game mode"),
        Menu::Wait => ("PLEASE WAIT", ""),
    };
    c.write_at(w * 0.06, h * 0.022, look::INK, title, font * 2.0);
    c.write_at(w * 0.06, h * 0.022 + font * 2.3, look::DIM, about, font);
    if shown.menu != Menu::Wait {
        let time = format!("{}", screen.seconds);
        let width = c.measure_at(&time, font * 3.0);
        c.write_at((w * 0.94 - width).floor(), h * 0.022, look::ACCENT, &time, font * 3.0);
    }
    let middle = h * 0.42;
    let mut hints = "Stick: select    Guard: OK";
    match shown.menu {
        Menu::PlayMode => {
            hints = "Stick: select    Guard: OK    Punch: back";
            choices(c, &PLAY_MODES, screen.selection, screen.greyed);
        }
        Menu::Matching => choices(c, &MATCHINGS, screen.selection, screen.greyed),
        Menu::GameMode => {
            hints = "Stick: select    Guard: OK    Punch: back";
            choices(c, &GAME_MODES, screen.selection, if screen.greyed == 1 { 1 } else { 0 });
            // not a free play, no credit
            if screen.question != 0 {
                centred(c, 0.0, w, h * 0.77, look::ACCENT, "INSERT COIN", font * 2.0);
            }
        }
        Menu::CardReading => {
            hints = "Card button: put the card on the reader    Punch: back";
            centred(c, 0.0, w, middle, look::INK, "TOUCH THE CARD READER WITH YOUR AIME", font * 2.0);
        }
        Menu::AccessCode => {
            hints = "Punch: back";
            centred(c, 0.0, w, middle, look::INK, &shown.text, font * 3.0);
        }
        Menu::Question => {
            let lines: &[&str] = match screen.question {
                3 => &["This card is new: its play data (name, records) will be saved.", "Do you agree with the terms of play?"],
                _ => &["Use this card?"],
            };
            for (i, line) in lines.iter().enumerate() {
                centred(c, 0.0, w, h * 0.34 + i as f32 * font * 2.0, look::INK, line, font);
            }
            choices(c, &NO_YES, screen.selection, 0);
        }
        Menu::UserData => {
            let name = if shown.text.trim().is_empty() { "NO NAME" } else { shown.text.trim() };
            centred(c, w * 0.52, w, h * 0.36, look::INK, name, font * 2.0);
            centred(c, w * 0.52, w, h * 0.36 + font * 3.0, look::DIM, &format!("Matches: {}", screen.matches), font);
            choices(c, &USER_DATA, screen.selection, 0);
        }
        Menu::Password => {
            let digits = format!("{:04}", screen.password.min(9999));
            for (i, digit) in digits.chars().enumerate() {
                let x = w * (0.32 + 0.09 * i as f32);
                let on = usize::from(screen.selection) == i;
                c.frame((x, h * 0.38), (x + w * 0.08, h * 0.60), font / 2.0, look::TILE, if on { look::ACCENT } else { look::OUTLINE }, if on { font / 6.0 } else { 1.0 });
                centred(c, x, x + w * 0.08, h * 0.49 - font * 2.0, look::INK, &digit.to_string(), font * 4.0);
            }
        }
        Menu::Wait => {}
    }
    if shown.menu != Menu::Wait {
        centred(c, 0.0, w, h * 0.92, look::DIM, hints, font);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_width_names() {
        assert_eq!(readable("ＮＯ　ＮＡＭＥ".as_bytes()), "NO NAME");
        assert_eq!(readable(&[0x82, 0x60, 0x82, 0x4f, 0x81, 0x40, 0x82, 0x81]), "A0 a");
    }

    #[test]
    fn screens_kept_while_the_task_waits() {
        let t = Instant::now();
        let screen = |kind| Screen { kind, seconds: 20, ..Screen::default() };
        let menu = || STATE.lock().unwrap().as_ref().map(|s| (s.shown.menu, s.shown.text.clone(), s.shown.screen.matches));
        show(screen(2), String::new(), t);
        assert_eq!(menu().unwrap().0, Menu::PlayMode);
        // one frame without a screen: kept; longer: the waiting one
        show(screen(0), String::new(), t + Duration::from_millis(16));
        assert_eq!(menu().unwrap().0, Menu::PlayMode);
        show(screen(0), String::new(), t + Duration::from_millis(500));
        assert_eq!(menu().unwrap().0, Menu::Wait);
        // the card reader's stays
        show(screen(3), String::new(), t + Duration::from_millis(600));
        show(screen(0), String::new(), t + Duration::from_secs(9));
        assert_eq!(menu().unwrap().0, Menu::CardReading);
        // the name comes with the opening frame only
        show(Screen { matches: 7, ..screen(9) }, "AKIRA".into(), t + Duration::from_secs(10));
        assert_eq!(menu().unwrap().0, Menu::CardReading);
        show(screen(10), String::new(), t + Duration::from_secs(11));
        assert_eq!(menu().unwrap(), (Menu::UserData, "AKIRA".into(), 7));
    }
}
