//! Mogutte Hore Hore (Taito, Type X Zero, 2012: `game.exe`, 32-bit, Direct3D 9), a medal game,
//! `WAL_NESICA_GAME=mogutte`. No NESiCA: only its I/O is the FastIO driver's, two boards of three
//! stations each.
//!
//! Registers of a board (0x4120.. the first, 0x41A0.. the second), `FUN_00581c40` reads and
//! writes them all every frame:
//!
//! * +0x00 switches: the operator's ([`TEST`], [`SELECT`], [`ENTER`], first board) and the three
//!   stations' ([`station_switches`]), active high; +0x04 low byte the volume knob (5..250);
//!   +0x08, +0x0C the trackballs, two wrapping bytes each, of stations 1, 2 then 3 ([`turned`]).
//! * +0x20.. medals inserted at each station: a count, the game takes them off by writing `-n`;
//! * +0x30.. the hoppers, not in the stations' order: writing `n` pays n medals, reading gives those left (bits 30, 31:
//!   errors), writing 0 stops;
//! * 0x4000, 0x4004 the boards' errors: none.
//!
//! The boards' battery backed RAM, driver addresses 0x8000-0xFFFF (`iDmacDrvRegisterBufferRead` /
//! `Write`), holds the credits, stocks and bookkeeping (two copies with a checksum):
//! `mogutte-sram.bin` of the game's data folder.
//!
//! A blank one is formatted ([`formatted`]), a missing bookkeeping file written
//! ([`bookkeeping`]): no installer's menu at the first boot. The test menu's date and time sets
//! the computer's clock (`SetLocalTime`): the computer keeps its own.
//!
//! `WAL_MOGUTTE_SEATS=3,2,..`: the station of each player (default 3,2,4,1, the bottom ones
//! first: the loader has four players for the six stations). `WAL_MOGUTTE_BALL_SPEED`: the
//! trackball's counts a second with the stick at full tilt; `WAL_MOGUTTE_MOUSE_GAIN`: counts for
//! 10 of the mouse's.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use wal_payload_common::{drive, iat, input, log};
use wal_protocol::{Axis, MAX_PLAYERS, StickState, button};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

const STATIONS: usize = 6;

/// Operator switches, first board.
const TEST: u32 = 1 << 23;
const SELECT: u32 = 1 << 27;
const ENTER: u32 = 1 << 29;

/// One medal while the coin button stays held.
const MEDAL_REPEAT: Duration = Duration::from_millis(120);
/// A hopper pays one medal in this time.
const HOPPER: Duration = Duration::from_millis(60);

const SRAM_BASE: u32 = 0x8000;
const SRAM_SIZE: usize = 0x8000;

pub(crate) fn detected() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("WAL_NESICA_GAME").is_ok_and(|v| v.trim().eq_ignore_ascii_case("mogutte")))
}

/// Bits of a board's station: action, payout, reset. (Bits 4-15, four a station, are the
/// joysticks of a cabinet without trackballs, the security board's DIP switch 4.)
fn station_switches(station: usize) -> [u32; 3] {
    [16, 20, 24].map(|b| 1 << (b + station))
}

/// The stick's dead zone (of 32767).
const DEAD_ZONE: f64 = 5000.0;

/// -1..1 of an axis past its dead zone, its response curved.
fn tilt(v: i16) -> f64 {
    let v = v as f64;
    if v.abs() < DEAD_ZONE {
        return 0.0;
    }
    let t = ((v.abs() - DEAD_ZONE) / (32767.0 - DEAD_ZONE)).min(1.0);
    t * t * v.signum()
}

/// The motion of a pedal axis carrying the mouse's wrapping counter (0..32767) since `last`.
fn mouse(now: i16, last: &mut Option<i16>) -> f64 {
    let Some(was) = last.replace(now) else { return 0.0 };
    let d = (now as i32 - was as i32).rem_euclid(32768);
    (if d >= 16384 { d - 32768 } else { d }) as f64
}

#[derive(Default)]
struct Ball {
    at: [f64; 2],
    mouse: [Option<i16>; 2],
}

#[derive(Default)]
struct Io {
    /// Station (0-5) of each player.
    seats: Vec<usize>,
    speed: f64,
    gain: f64,
    rolled: Option<Instant>,
    balls: [Ball; MAX_PLAYERS],
    medals: [u32; STATIONS],
    coin: [Option<Instant>; MAX_PLAYERS],
    /// Medals each hopper still has to pay, and since when.
    hoppers: [(u32, Option<Instant>); STATIONS],
}

static IO: Mutex<Option<Io>> = Mutex::new(None);
static SRAM: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static DIRTY: AtomicBool = AtomicBool::new(false);

fn env_f64(name: &str, default: f64) -> f64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// `3,2,..` (stations 1-6) as indexes; the players left out take the first free stations.
fn seats(list: &str) -> Vec<usize> {
    let mut seats: Vec<usize> = Vec::new();
    for s in list.split(',').filter_map(|s| s.trim().parse::<usize>().ok()).filter(|s| (1..=STATIONS).contains(s)) {
        if !seats.contains(&(s - 1)) {
            seats.push(s - 1);
        }
    }
    for s in 0..STATIONS {
        if !seats.contains(&s) {
            seats.push(s);
        }
    }
    seats.truncate(MAX_PLAYERS);
    seats
}

/// A motion on the screen (right, down) on the station's two trackball counters. The screen is a
/// table: station 1 on its right edge, 2 and 3 at the bottom, 4 on the left, 5 and 6 at the top.
fn turned(station: usize, [right, down]: [f64; 2]) -> [f64; 2] {
    match station {
        0 => [down, right],
        1 | 2 => [-right, down],
        3 => [-down, -right],
        _ => [right, -down],
    }
}

fn direction(p: &StickState, axis: usize) -> f64 {
    let (stick, less, more) = if axis == 0 { (Axis::LeftX, button::LEFT, button::RIGHT) } else { (Axis::LeftY, button::UP, button::DOWN) };
    let keys = p.pressed(more) as i32 - p.pressed(less) as i32;
    if keys != 0 { keys as f64 } else { tilt(p.axis(stick)) }
}

impl Io {
    fn player_of(&self, station: usize) -> Option<usize> {
        self.seats.iter().position(|&s| s == station)
    }

    fn switches(&self, board: usize) -> u32 {
        let mut bits = 0;
        for local in 0..3 {
            let Some(player) = self.player_of(board * 3 + local) else { continue };
            let p = input(player);
            let buttons = [button::B1, button::B2, button::B3];
            for (bit, b) in station_switches(local).into_iter().zip(buttons) {
                if p.pressed(b) {
                    bits |= bit;
                }
            }
        }
        if board == 0 {
            for p in (0..MAX_PLAYERS).map(input) {
                for (b, bit) in [(button::TEST, TEST), (button::SERVICE, SELECT), (button::START, ENTER)] {
                    if p.pressed(b) {
                        bits |= bit;
                    }
                }
            }
        }
        bits
    }

    /// Turns the trackballs by the motion since the previous call.
    fn roll(&mut self) {
        let now = Instant::now();
        // a loading screen between two polls: not one big jump
        let dt = self.rolled.replace(now).map_or(0.0, |t| (now - t).as_secs_f64().min(0.1));
        for (player, ball) in self.balls.iter_mut().enumerate() {
            let p = input(player);
            let counters = [p.axis(Axis::Accel), p.axis(Axis::Brake)];
            let motion = [0, 1].map(|i| direction(&p, i) * self.speed * dt + mouse(counters[i], &mut ball.mouse[i]) * self.gain);
            for (at, turn) in ball.at.iter_mut().zip(turned(self.seats[player], motion)) {
                // the game takes a turn of half the counter for the other way
                *at = (*at + turn.clamp(-100.0, 100.0)).rem_euclid(256.0);
            }
        }
    }

    /// Counter bytes of a station's trackball.
    fn ball(&self, station: usize) -> u32 {
        self.player_of(station).map_or(0, |p| self.balls[p].at[0] as u32 | (self.balls[p].at[1] as u32) << 8)
    }

    fn insert_medals(&mut self) {
        let now = Instant::now();
        for player in 0..MAX_PLAYERS {
            if !input(player).pressed(button::COIN) {
                self.coin[player] = None;
            } else if self.coin[player].is_none_or(|t| now - t >= MEDAL_REPEAT) {
                self.coin[player] = Some(now);
                self.medals[self.seats[player]] += 1;
            }
        }
    }

    /// Medals a hopper has left to pay.
    fn hopper(&mut self, hopper: usize) -> u32 {
        let (left, since) = &mut self.hoppers[hopper];
        while *left > 0 && since.is_some_and(|t| t.elapsed() >= HOPPER) {
            *left -= 1;
            *since = since.map(|t| t + HOPPER);
        }
        *left
    }

    fn read(&mut self, board: usize, register: u32) -> Option<u32> {
        let first = board * 3;
        Some(match register {
            0x00 => self.switches(board),
            0x08 => {
                if board == 0 {
                    self.roll();
                }
                self.ball(first) | self.ball(first + 1) << 16
            }
            0x0C => self.ball(first + 2),
            0x20 | 0x24 | 0x28 => {
                self.insert_medals();
                self.medals[first + (register as usize - 0x20) / 4]
            }
            0x30 | 0x34 | 0x38 => self.hopper(first + (register as usize - 0x30) / 4),
            _ => return None,
        })
    }

    fn write(&mut self, board: usize, register: u32, value: i32) -> bool {
        let first = board * 3;
        match register {
            0x20 | 0x24 | 0x28 => {
                let medals = &mut self.medals[first + (register as usize - 0x20) / 4];
                *medals = medals.saturating_add_signed(value);
            }
            0x30 | 0x34 | 0x38 => {
                let hopper = first + (register as usize - 0x30) / 4;
                let count = value as u32 & 0x3FFF_FFFF;
                self.hoppers[hopper] = (count, (count > 0).then(Instant::now));
            }
            _ => return false,
        }
        true
    }
}

/// Board (0, 1) and offset in its registers of a FastIO register.
fn split(command: u32) -> Option<(usize, u32)> {
    match command {
        0x4120..=0x415C => Some((0, command - 0x4120)),
        0x41A0..=0x41DC => Some((1, command - 0x41A0)),
        _ => None,
    }
}

/// The value of a FastIO register, `None`: not one of the game's (the common emulation answers).
pub(crate) fn read(command: u32) -> Option<u32> {
    if matches!(command, 0x4000 | 0x4004) {
        return Some(0);
    }
    let (board, register) = split(command)?;
    IO.lock().unwrap().as_mut()?.read(board, register)
}

/// Whether the write was one of the game's registers.
pub(crate) fn write(command: u32, value: i32) -> bool {
    let Some((board, register)) = split(command) else { return false };
    IO.lock().unwrap().as_mut().is_some_and(|io| io.write(board, register, value))
}

/// The backup RAM's records' checksum (CRC-16, polynomial 0x1021).
fn checksum(data: &[u8]) -> u16 {
    data.iter().fold(0, |crc, &b| (0..8).fold(crc ^ (b as u16) << 8, |c, _| if c & 0x8000 != 0 { c << 1 ^ 0x1021 } else { c << 1 }))
}

/// The backup RAM of a board already installed: the rates (medals and credits, 1 to 1) and empty
/// bookkeeping, each twice, followed by its checksum and a 1. With a blank one the game clears its
/// settings and stops at the date and time menu.
fn formatted() -> Vec<u8> {
    let mut sram = vec![0; SRAM_SIZE];
    let rates = [0u32, 1, 1, 1, 1, 1].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    for (at, mut record) in [(0, rates), (0x800, vec![0; 0x510])] {
        let crc = checksum(&record);
        record.extend(crc.to_le_bytes());
        record.extend([1, 0]);
        // the second copy: 0x200 after the rates, 0x600 after the bookkeeping
        for at in [at, if at == 0 { 0x200 } else { 0xE00 }] {
            sram[at..at + record.len()].copy_from_slice(&record);
        }
    }
    sram
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, &b| (0..8).fold(crc ^ b as u32, |c, _| if c & 1 != 0 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }))
}

/// An empty bookkeeping file (`MGMbk1.dat`, `MGMbk2.dat`): version 1001, the data, its CRC-32. The
/// data starts with "installed" and "clock set", without which the game stops at its date and time
/// menu, and at +8 the day.
fn bookkeeping(year: u16, month: u8, day: u8) -> Vec<u8> {
    let mut data = vec![0u8; 0xBA4];
    data[..2].copy_from_slice(&[1, 1]);
    data[8..10].copy_from_slice(&year.to_le_bytes());
    data[10..12].copy_from_slice(&[month, day]);
    [&1001u32.to_le_bytes()[..], &data, &crc32(&data).to_le_bytes()].concat()
}

/// Range of the backup RAM of a buffer access.
fn sram_range(command: u32, bytes: usize) -> Option<std::ops::Range<usize>> {
    let start = command.checked_sub(SRAM_BASE)? as usize;
    (start.checked_add(bytes)? <= SRAM_SIZE).then_some(start..start + bytes)
}

pub(crate) unsafe fn buffer_read(command: u32, buffer: *mut c_void, bytes: usize) {
    let sram = SRAM.lock().unwrap();
    match sram_range(command, bytes).and_then(|r| sram.get(r)) {
        Some(data) => unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), buffer.cast(), bytes) },
        None => log!("mogutte: read of {bytes} bytes at {command:#x}"),
    }
}

pub(crate) unsafe fn buffer_write(command: u32, buffer: *const c_void, bytes: usize) {
    let mut sram = SRAM.lock().unwrap();
    match sram_range(command, bytes).and_then(|r| sram.get_mut(r)) {
        Some(data) => {
            data.copy_from_slice(unsafe { std::slice::from_raw_parts(buffer.cast(), bytes) });
            DIRTY.store(true, Ordering::Relaxed);
        }
        None => log!("mogutte: write of {bytes} bytes at {command:#x}"),
    }
}

/// The game writes its backup RAM every frame: the file twice a second, when it changed.
fn keep_sram(path: String, mut saved: Vec<u8>) {
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if !DIRTY.swap(false, Ordering::Relaxed) {
            continue;
        }
        let now = SRAM.lock().unwrap().clone();
        if now == saved {
            continue;
        }
        match std::fs::write(&path, &now) {
            Ok(()) => saved = now,
            Err(e) => log!("mogutte: {path}: {e}"),
        }
    }
}

unsafe extern "system" fn set_local_time(_time: *const c_void) -> i32 {
    log!("mogutte: the computer's clock is not set");
    1
}

pub(crate) fn init() {
    if unsafe { iat::hook("kernel32.dll", "SetLocalTime", set_local_time as *const () as usize) }.is_none() {
        log!("mogutte: SetLocalTime not hooked");
    }
    let seats = seats(&std::env::var("WAL_MOGUTTE_SEATS").unwrap_or_else(|_| "3,2,4,1".into()));
    log!("mogutte: players at stations {:?}", seats.iter().map(|s| s + 1).collect::<Vec<_>>());
    *IO.lock().unwrap() = Some(Io { seats, speed: env_f64("WAL_MOGUTTE_BALL_SPEED", 300.0), gain: env_f64("WAL_MOGUTTE_MOUSE_GAIN", 5.0) / 10.0, ..Default::default() });
    let mut now = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut now) };
    let files = ["MGMbk1.dat", "MGMbk2.dat"].map(|f| format!("{}\\{f}", drive::data_dir()));
    if files.iter().all(|f| !std::path::Path::new(f).exists()) {
        for f in files {
            if let Err(e) = std::fs::write(&f, bookkeeping(now.wYear, now.wMonth as u8, now.wDay as u8)) {
                log!("mogutte: {f}: {e}");
            }
        }
    }
    let path = format!("{}\\mogutte-sram.bin", drive::data_dir());
    let data = std::fs::read(&path).ok().filter(|d| d.len() == SRAM_SIZE).unwrap_or_else(formatted);
    *SRAM.lock().unwrap() = data.clone();
    std::thread::spawn(move || keep_sram(path, data));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stations() {
        assert_eq!(seats(""), [0, 1, 2, 3]);
        assert_eq!(seats("3,2,9,3"), [2, 1, 0, 3]);
        let all = (0..3).flat_map(station_switches).fold(TEST | SELECT | ENTER, |a, b| {
            assert_eq!(a & b, 0);
            a | b
        });
        assert_eq!(all.count_ones(), 12);
    }

    #[test]
    fn trackballs() {
        // the game's own tables (0x48EB48, 0x48EBE8): the picture's x and y from the two counters
        let screen = |station, [a, b]: [f64; 2]| match station {
            0 => [b, a],
            1 | 2 => [-a, b],
            3 => [-b, -a],
            _ => [a, -b],
        };
        for station in 0..6 {
            assert_eq!(screen(station, turned(station, [3.0, 5.0])), [3.0, 5.0]);
        }
    }

    #[test]
    fn backup_ram() {
        assert_eq!(checksum(b"123456789"), 0x31C3);
        let sram = formatted();
        // as the game formats it
        assert_eq!(sram[0x18..0x1C], [0x85, 0xAF, 1, 0]);
        assert_eq!(sram[..0x1C], sram[0x200..0x21C]);
        assert_eq!(sram[0xE00 + 0x510..0x1314], [0, 0, 1, 0]);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(bookkeeping(2026, 12, 30).len(), 2988);
    }

    #[test]
    fn registers() {
        assert_eq!(split(0x4128), Some((0, 8)));
        assert_eq!(split(0x41D8), Some((1, 0x38)));
        assert_eq!(split(0x4100), None);
        let mut io = Io { seats: seats(""), ..Default::default() };
        io.medals[4] = 3;
        assert!(io.write(1, 0x24, -2));
        assert_eq!(io.medals[4], 1);
        assert!(io.write(0, 0x30, 5));
        assert_eq!(io.hopper(0), 5);
        assert!(io.write(0, 0x30, 0));
        assert_eq!(io.hopper(0), 0);
        assert_eq!(sram_range(0x8E00, 0x514), Some(0xE00..0x1314));
        assert_eq!(sram_range(0xFFFF, 2), None);
    }
}
