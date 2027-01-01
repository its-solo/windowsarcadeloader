//! Silent Hill: The Arcade's e-Amusement: the players' cards, kept on this PC.
//!
//! The game reads the cards with the cabinet's library (`shg.rs`: `shaiolib_CARD_*`, a reader per
//! player, and `shaiolib_10Key_status`, the keypad both share) and asks the BM-System
//! (`bms.rs`: `bms_cardmng_*`, `bms_playerdata_*`) about them. Here the BM-System is online
//! (`bms_ea3_get_status` 3) and answers from `Data/TestDat/cards/<card id>/` (beside the game's
//! settings, in its save folder): `pin.txt`, and `GAMEDATA.bin`, the player's data as the game
//! gives it (1720 bytes). Two players with a card
//! each also have their pair's data (`PAIRDATA`, asked as player 5), in `<id>-<id>/`.
//!
//! - The game only asks for cards with e-Amusement on in its test menu (NETWORK OPTIONS, off in
//!   the dump's settings); `WAL_KONAMI_EAMUSE=1` (the profile's option) holds it on.
//! - A card is touched, not inserted: the card control puts the player's card (`icca.rs`:
//!   `WAL_KONAMI_CARD_ID`, `WAL_KONAMI_CARD2_ID`) on its reader for 2 s; a configured one (its
//!   PIN set, `WAL_KONAMI_CARD_AUTO` not `0`) with the player's START too.
//! - The PIN is typed on the numpad; the configured one (`WAL_KONAMI_CARD_PIN`) by itself, and
//!   its card is known beforehand. Another card is registered on the game's screen (a new PIN,
//!   entered twice).
//!
//! An inquiry's result: 0 known (then `[bound, new]`: bound 1 the card has data of this game),
//! 1 already, 2 wrong PIN, 3 a new card (to activate), 4 not usable, 5 expired, 6 other.

use std::ffi::{CStr, c_char};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use wal_payload_common::log;
use wal_protocol::button;

const PLAYERS: usize = 2;
/// The pair's data: `player` of `bms_playerdata_*`.
const PAIR: u32 = 5;
/// A player data block, its first bytes its name (`GAMEDATA`, `PAIRDATA`).
pub const DATA: usize = 0x6b8;

const OK: i32 = 0;
const WRONG_PIN: i32 = 2;
const NEW_CARD: i32 = 3;
const OTHER: i32 = 6;

/// A touch's length on the reader.
const TOUCH: Duration = Duration::from_secs(2);
/// The configured PIN typed from this long after the card's inquiry (the PIN screen is up), again
/// every `PIN_REPEAT` until the login, `PIN_END` at most; a digit down, then up, this long each.
const PIN_DELAY: Duration = Duration::from_millis(1500);
const PIN_REPEAT: u128 = 5000;
const PIN_END: u128 = 20000;
const PIN_KEY: u128 = 150;

#[derive(Default)]
struct Reader {
    /// `shaiolib_CARD_start`: waiting for a card.
    started: bool,
    touched: Option<Instant>,
    keys_held: bool,
    /// A card read, its PIN not given yet (the game asks about the card again as it starts).
    read: bool,
    /// The card the BM-System was last asked about.
    card: Option<String>,
    /// The last request's result.
    result: i32,
    /// When the configured PIN starts being typed.
    pin_from: Option<Instant>,
}

struct State {
    readers: [Reader; PLAYERS],
    /// The keypad's digits down at the last read.
    keys: [bool; 10],
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static ON: AtomicBool = AtomicBool::new(false);
static DIR: OnceLock<PathBuf> = OnceLock::new();

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap();
    f(guard.get_or_insert_with(|| State { readers: Default::default(), keys: [false; 10] }))
}

/// This game's cards are answered here (the other BM-System games stay offline).
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The game's "e-Amusement on" (0x4d86d0): `mov al, [0x6fb6f4]; ret`, made `mov al, 1; ret`. The
/// setting itself is left alone (changed after the boot, the game stops on 5-3501-0000 "An
/// e-AMUSEMENT setting was changed").
const EAMUSE_ON: (usize, [u8; 6], [u8; 6]) = (0x4d86d0, [0xa0, 0xf4, 0xb6, 0x6f, 0, 0xc3], [0xb0, 1, 0xc3, 0xcc, 0xcc, 0xcc]);

pub fn init() {
    // the game changes its directory later
    let _ = DIR.set(std::env::current_dir().unwrap_or_default().join("Data/TestDat/cards"));
    ON.store(true, Ordering::Relaxed);
    if !std::env::var("WAL_KONAMI_EAMUSE").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let (at, expected, new) = EAMUSE_ON;
    if crate::shg::patch(at, &expected, &new) {
        log!("shg: e-Amusement on");
    } else {
        log!("shg: unexpected settings code, e-Amusement as in the test menu");
    }
}

// The readers and the keypad.

fn env_pin(player: usize) -> Option<String> {
    let pin = std::env::var(if player == 0 { "WAL_KONAMI_CARD_PIN" } else { "WAL_KONAMI_CARD2_PIN" }).ok()?;
    let pin = pin.trim().to_string();
    is_pin(&pin).then_some(pin)
}

fn is_pin(pin: &str) -> bool {
    pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit())
}

fn hex(id: [u8; 8]) -> String {
    id.iter().map(|b| format!("{b:02X}")).collect()
}

/// The player's own card (player 2's: none unless configured).
fn own_card(player: usize) -> Option<String> {
    if player == 0 { Some(hex(crate::icca::card_id())) } else { crate::icca::card2_id().map(hex) }
}

/// The configured PIN of this card.
fn configured_pin(id: &str) -> Option<String> {
    (0..PLAYERS).find(|&p| own_card(p).as_deref() == Some(id)).and_then(env_pin)
}

pub extern "C" fn card_start(reader: u32) -> i32 {
    with(|s| {
        if let Some(r) = s.readers.get_mut(reader as usize) {
            r.started = true;
        }
    });
    -1
}

pub extern "C" fn card_stop(reader: u32) -> i32 {
    with(|s| {
        if let Some(r) = s.readers.get_mut(reader as usize) {
            r.started = false;
            r.touched = None;
        }
    });
    -1
}

/// The card controls, read with the switches (each frame: a touch counts a little before the
/// game's reader starts).
pub fn poll(player: usize, stick: &wal_protocol::StickState) {
    if player >= PLAYERS {
        return;
    }
    let auto = env_pin(player).is_some() && !std::env::var("WAL_KONAMI_CARD_AUTO").is_ok_and(|v| v.trim() == "0");
    let down = stick.pressed(button::CARD) || (auto && stick.pressed(button::START));
    with(|s| {
        let r = &mut s.readers[player];
        if down && !r.keys_held {
            r.touched = Some(Instant::now());
        }
        r.keys_held = down;
    });
}

/// A reader's state: 28 bytes, a card there (i32), its id at 12 (text).
pub unsafe extern "C" fn card_status(reader: u32, out: *mut u8) -> i32 {
    if out.is_null() {
        return 0;
    }
    let there = with(|s| {
        let r = s.readers.get_mut(reader as usize)?;
        if !r.started || !r.touched.is_some_and(|t| t.elapsed() < TOUCH) {
            return None;
        }
        let id = own_card(reader as usize)?;
        r.touched = None;
        r.read = true;
        log!("shg: player {}'s card read", reader + 1);
        Some(id)
    });
    unsafe {
        (out as *mut i32).write_unaligned(there.is_some() as i32);
        if let Some(id) = there {
            std::ptr::copy_nonoverlapping(id.as_ptr(), out.add(12), id.len());
            out.add(12 + id.len()).write(0);
        }
    }
    -1
}

/// The configured PIN's digit down at `since` its typing started.
fn typed_digit(pin: &str, since: Duration) -> Option<usize> {
    let since = since.as_millis();
    let slot = ((since % PIN_REPEAT) / PIN_KEY) as usize;
    if since >= PIN_END || slot % 2 != 0 {
        return None;
    }
    pin.as_bytes().get(slot / 2).map(|b| (b - b'0') as usize)
}

/// The keypad: 12 bytes (0-9, then its two other keys), 0x80 held, 0x01 changed since the last
/// read.
pub unsafe extern "C" fn keypad_status(out: *mut [u8; 12]) -> i32 {
    if out.is_null() {
        return 0;
    }
    let sticks: Vec<_> = (0..PLAYERS).map(wal_payload_common::input).collect();
    let status = with(|s| {
        let mut now: [bool; 10] = std::array::from_fn(|d| sticks.iter().any(|k| k.pressed(button::KP0 << d)));
        // one player's PIN at a time
        let typing = s.readers.iter().find_map(|r| {
            let since = r.pin_from?.elapsed().checked_sub(PIN_DELAY)?;
            (since.as_millis() < PIN_END).then(|| Some((configured_pin(r.card.as_ref()?)?, since))).flatten()
        });
        if let Some(d) = typing.and_then(|(pin, since)| typed_digit(&pin, since)) {
            now[d] = true;
        }
        let mut status = [0u8; 12];
        for d in 0..10 {
            status[d] = if now[d] { 0x80 } else { 0 } | (now[d] != s.keys[d]) as u8;
        }
        s.keys = now;
        status
    });
    unsafe { out.write(status) };
    -1
}

// The cards' files.

fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn folder(card: &str) -> Option<PathBuf> {
    Some(DIR.get()?.join(card))
}

/// Written beside, then renamed: never half a file.
fn write(card: &str, name: &str, data: &[u8]) -> bool {
    let Some(dir) = folder(card) else { return false };
    let to = dir.join(name);
    let part = dir.join(format!("{name}.part"));
    let done = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&part, data)).and_then(|()| std::fs::rename(&part, &to));
    if let Err(e) = &done {
        log!("shg: {}: {e}", to.display());
    }
    done.is_ok()
}

fn read(card: &str, name: &str) -> Option<Vec<u8>> {
    std::fs::read(folder(card)?.join(name)).ok()
}

/// The card's PIN: the configured one, else as registered.
fn pin_of(card: &str) -> Option<String> {
    configured_pin(card).or_else(|| {
        let pin = String::from_utf8(read(card, "pin.txt")?).ok()?.trim().to_string();
        is_pin(&pin).then_some(pin)
    })
}

/// The name (`GAMEDATA`) a data block starts with.
fn block_name(block: &[u8]) -> Option<String> {
    let name = &block[..block.iter().take(9).position(|&b| b == 0)?];
    (!name.is_empty() && name.iter().all(u8::is_ascii_alphanumeric)).then(|| String::from_utf8_lossy(name).into_owned())
}

/// Where `player`'s data is: the card's folder, the two cards' for the pair's.
fn owner(s: &State, player: u32) -> Option<String> {
    if player == PAIR {
        let mut ids = [s.readers[0].card.clone()?, s.readers[1].card.clone()?];
        ids.sort();
        return Some(ids.join("-"));
    }
    s.readers.get((player as usize).checked_sub(1)?)?.card.clone()
}

// The BM-System's requests (players 1 and 2): 0 accepted, 1 refused.

fn reader(s: &mut State, player: u32) -> Option<&mut Reader> {
    s.readers.get_mut((player as usize).checked_sub(1)?)
}

fn text(s: *const c_char) -> String {
    if s.is_null() { String::new() } else { unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned() }
}

/// A request about `player`'s card, its result kept for [`result`].
fn request(player: u32, f: impl FnOnce(&mut Reader) -> i32) -> i32 {
    with(|s| match reader(s, player) {
        Some(r) => {
            r.result = f(r);
            0
        }
        None => 1,
    })
}

pub fn inquire(player: u32, id: *const c_char) -> i32 {
    let id = text(id);
    request(player, |r| {
        if !valid(&id) {
            return OTHER;
        }
        let known = pin_of(&id).is_some();
        log!("shg: player {player}'s card: {}", if known { "known" } else { "new" });
        r.pin_from = (known && r.read && configured_pin(&id).is_some()).then(Instant::now);
        r.card = Some(id);
        if known { OK } else { NEW_CARD }
    })
}

/// The inquiry's `[bound, new]`.
pub fn bound(player: u32) -> [u32; 2] {
    let card = with(|s| reader(s, player).and_then(|r| r.card.clone()));
    let bound = card.and_then(|c| read(&c, "GAMEDATA.bin")).is_some_and(|d| d.len() == DATA);
    [bound as u32, !bound as u32]
}

pub fn activate(player: u32, id: *const c_char, pin: *const c_char) -> i32 {
    let (id, pin) = (text(id), text(pin));
    request(player, |r| {
        if !valid(&id) || !is_pin(&pin) || !write(&id, "pin.txt", pin.as_bytes()) {
            return OTHER;
        }
        log!("shg: player {player}'s card registered");
        r.card = Some(id);
        OK
    })
}

pub fn login(player: u32, pin: *const c_char) -> i32 {
    let pin = text(pin);
    request(player, |r| {
        r.pin_from = None;
        let right = r.card.as_deref().and_then(pin_of).is_some_and(|p| p == pin);
        r.read &= !right;
        log!("shg: player {player}'s PIN {}", if right { "right" } else { "wrong" });
        if right { OK } else { WRONG_PIN }
    })
}

/// `bindmodel`, `playerlogout`: nothing to keep.
pub fn accept(player: u32) -> i32 {
    request(player, |_| OK)
}

pub fn result(player: u32, out: *mut i32) -> i32 {
    let Some(result) = with(|s| reader(s, player).map(|r| r.result)) else { return 1 };
    if !out.is_null() {
        unsafe { out.write_unaligned(result) };
    }
    0
}

/// `count` blocks, each named, filled from the card's files (zeroes: none).
///
/// # Safety
/// `data` holds `count` blocks.
pub unsafe fn load(player: u32, data: *mut u8, count: u32) -> i32 {
    let Some(owner) = with(|s| owner(s, player)) else { return 1 };
    if data.is_null() || count > 4 {
        return 1;
    }
    for i in 0..count as usize {
        let block = unsafe { std::slice::from_raw_parts_mut(data.add(i * DATA), DATA) };
        let name = block_name(block);
        let kept = name.as_ref().and_then(|n| read(&owner, &format!("{n}.bin"))).filter(|d| d.len() == DATA);
        log!("shg: player {player}'s {} {}", name.as_deref().unwrap_or("data"), if kept.is_some() { "loaded" } else { "not there yet" });
        match kept {
            Some(kept) => block.copy_from_slice(&kept),
            None => block.fill(0),
        }
    }
    0
}

/// # Safety
/// `data` holds `count` blocks.
pub unsafe fn save(player: u32, data: *const u8, count: u32) -> i32 {
    let Some(owner) = with(|s| owner(s, player)) else { return 1 };
    if data.is_null() || count > 4 {
        return 1;
    }
    for i in 0..count as usize {
        let block = unsafe { std::slice::from_raw_parts(data.add(i * DATA), DATA) };
        let Some(name) = block_name(block) else { return 1 };
        if !write(&owner, &format!("{name}.bin"), block) {
            return 1;
        }
        log!("shg: player {player}'s {name} saved");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_is_typed_digit_by_digit() {
        let at = |ms| typed_digit("4071", Duration::from_millis(ms));
        assert_eq!([at(0), at(160), at(310), at(610), at(910), at(1210)], [Some(4), None, Some(0), Some(7), Some(1), None]);
        // again, then given up
        assert_eq!([at(5000), at(20000)], [Some(4), None]);
    }

    #[test]
    fn blocks_are_named() {
        assert_eq!(block_name(b"GAMEDATA\0\x01\x02").as_deref(), Some("GAMEDATA"));
        assert_eq!(block_name(b"\0AMEDATA\0"), None);
        assert_eq!(block_name(b"../../AB\0"), None);
        assert_eq!(block_name(b"NOTENDED123"), None);
        assert!(valid("E004010027104B1D") && !valid("../x") && !valid(""));
    }

    #[test]
    fn a_card_registers_logs_in_and_keeps_its_data() {
        let _ = DIR.set(std::env::temp_dir().join(format!("wal-shg-card-{}", std::process::id())));
        let id = c"E0040100ABCDEF01".as_ptr();
        let last = || {
            let mut r = -1;
            assert_eq!(result(1, &mut r), 0);
            r
        };
        assert_eq!((inquire(1, id), last()), (0, NEW_CARD));
        assert_eq!((activate(1, id, c"1234".as_ptr()), last()), (0, OK));
        assert_eq!((inquire(1, id), last(), bound(1)), (0, OK, [0, 1]));
        assert_eq!((login(1, c"1111".as_ptr()), last()), (0, WRONG_PIN));
        assert_eq!((login(1, c"1234".as_ptr()), last()), (0, OK));
        let mut data = vec![7u8; DATA];
        data[..9].copy_from_slice(b"GAMEDATA\0");
        assert_eq!(unsafe { save(1, data.as_ptr(), 1) }, 0);
        assert_eq!(bound(1), [1, 0]);
        let mut back = vec![0u8; DATA];
        back[..9].copy_from_slice(b"GAMEDATA\0");
        assert_eq!(unsafe { load(1, back.as_mut_ptr(), 1) }, 0);
        assert!(back == data);
        // no second card: no pair
        assert_eq!(unsafe { load(PAIR, back.as_mut_ptr(), 1) }, 1);
        let _ = std::fs::remove_dir_all(DIR.get().unwrap());
    }
}
