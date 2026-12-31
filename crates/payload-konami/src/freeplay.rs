//! The common free play option (`WAL_KONAMI_FREEPLAY`, else `WAL_FREEPLAY`; unset: the game's own
//! test menu setting) of the games whose coin settings only their test menu changes.
//!
//! Each game's live free play value (the one its coin code reads, loaded from its settings) is
//! held at the option's value by a small thread, from the game's start: whatever loads the
//! settings later, the option wins. The saved settings are the game's own. The code around the
//! value is checked first: another version of a game is left alone.
//!
//! Nobiteke's setting becomes `/dev/nvram/coin.xml`, read by eamuse.dll: gs-system's
//! `COIN::make_coin_xml` takes the option's value. The BM-System games' (`bms.rs`) also goes
//! through their coin options.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::Duration;

use wal_payload_common::log;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

/// The option.
pub fn wanted() -> Option<bool> {
    static WANTED: OnceLock<Option<bool>> = OnceLock::new();
    *WANTED.get_or_init(|| wal_payload_common::free_play("WAL_KONAMI_FREEPLAY"))
}

/// Where a game keeps its free play value (its low byte is written).
#[derive(Clone, Copy)]
enum At {
    /// At this address.
    Fixed(usize),
    /// In an object: the address of its pointer (null until created), the offset in it.
    Object(usize, usize),
    /// In a DLL the game loads later: its name, the offset in it.
    Dll(&'static std::ffi::CStr, usize),
}

struct Game {
    name: &'static str,
    /// Code using the value: its address (offset in the DLL for [`At::Dll`]) and bytes.
    code: (usize, &'static [u8]),
    at: At,
    values: fn(u8, bool) -> u8,
}

/// The value 0 or 1.
const FLAG: fn(u8, bool) -> u8 = |now, on| if now <= 1 { u8::from(on) } else { now };
/// Duel Terminal's play fee: 5 (free, a card paid out) or 6 (free without) with free play on, the
/// game's price (the first one when it was free) with it off.
const PLAY_FEE: fn(u8, bool) -> u8 = |now, on| match (now, on) {
    (0..=4, true) => 5,
    (5 | 6, false) => 0,
    _ => now,
};

pub const ACTION_DEKA: &str = "Action Deka";
pub const BISHI_BASHI: &str = "The Bishi Bashi";
pub const CASTLEVANIA: &str = "Castlevania";
pub const CONTRA: &str = "Contra: Evolution";
pub const CHAMP_ONLINE: &str = "Bishi Bashi Champ Online";
pub const DDR_P3IO: &str = "Dance Dance Revolution";
pub const DDR_P4IO: &str = "Dance Dance Revolution (P4IO)";
pub const GASHAAAAN: &str = "Gashaaaan";
pub const GTI_CLUB: &str = "GTI Club";
pub const HYPER_SPORTS: &str = "Hyper Sports 2011";
pub const OTOMEDIUS: &str = "Otomedius";
pub const THRILL_DRIVE: &str = "Thrill Drive 4";
pub const DUEL_TERMINAL: &str = "Duel Terminal 6";
pub const GASHAAAAN_REFILL: &str = "Gashaaaan Refill";
pub const HELLO_POPN: &str = "Hello! Pop'n Music";
pub const LETHAL_ENFORCERS: &str = "Lethal Enforcers 3";
pub const SILENT_HILL: &str = "Silent Hill: The Arcade";
pub const WARTRAN: &str = "Wartran Troopers";
pub const WINNING_ELEVEN_2008: &str = "Winning Eleven 2008";
pub const WINNING_ELEVEN_2012: &str = "Winning Eleven 2012";

const GAMES: &[Game] = &[
    // the coin object (0x640c78) + 0x44: mov ecx, 0x640c78
    Game { name: ACTION_DEKA, code: (0x48fbf3, &[0xb9, 0x78, 0x0c, 0x64, 0]), at: At::Fixed(0x640cbc), values: FLAG },
    // the coin object (0x4e0670) + 0x44: mov ecx, 0x4e0670
    Game { name: BISHI_BASHI, code: (0x4269f3, &[0xb9, 0x70, 0x06, 0x4e, 0]), at: At::Fixed(0x4e06b4), values: FLAG },
    // cmp byte [0x7032cc], 0: the credit check
    Game { name: CASTLEVANIA, code: (0x482000, &[0x80, 0x3d, 0xcc, 0x32, 0x70, 0]), at: At::Fixed(0x7032cc), values: FLAG },
    // the coin object (0x5e2048) + 0x44: mov ecx, 0x5e2048
    Game { name: CONTRA, code: (0x4ba1a3, &[0xb9, 0x48, 0x20, 0x5e, 0]), at: At::Fixed(0x5e208c), values: FLAG },
    // mov eax, [0x1394674]: the free play getter
    Game { name: CHAMP_ONLINE, code: (0x4d75b0, &[0x55, 0x8b, 0xec, 0xa1, 0x74, 0x46, 0x39, 0x01, 0x5d, 0xc3]), at: At::Fixed(0x1394674), values: FLAG },
    // the coin settings (config.dat's, also coin.xml's); the P3IO and P4IO builds: mov eax, 0x500c,
    // the coin.xml writer
    Game { name: DDR_P3IO, code: (0x136be0, &[0xb8, 0x0c, 0x50, 0, 0]), at: At::Dll(c"mdxja_945.dll", 0x42057b8), values: FLAG },
    Game { name: DDR_P4IO, code: (0x1361d0, &[0xb8, 0x0c, 0x50, 0, 0]), at: At::Dll(c"mdxja_hm65.dll", 0x4204208), values: FLAG },
    // gco_get_free_play: mov eax, [gcoin.dll + 0xde0c] (relocated: only its opcode checked)
    Game { name: GASHAAAAN, code: (0x1b40, &[0x55, 0x8b, 0xec, 0xa1, 0x0c]), at: At::Dll(c"gcoin.dll", 0xde0c), values: FLAG },
    // mov eax, [0xa8050c]: the free play getter, the e-Amusement object + 0x914ed
    Game { name: GTI_CLUB, code: (0x43e200, &[0xa1, 0x0c, 0x05, 0xa8, 0, 0x85, 0xc0]), at: At::Object(0xa8050c, 0x914ed), values: FLAG },
    // the coin object (0xad1d80) + 0x50: mov ecx, 0xad1d80
    Game { name: HYPER_SPORTS, code: (0x473a02, &[0xb9, 0x80, 0x1d, 0xad, 0]), at: At::Fixed(0xad1dd0), values: FLAG },
    // movzx edx, byte [0x5db728]: the coin options built for BM-System
    Game { name: OTOMEDIUS, code: (0x40d249, &[0x0f, 0xb6, 0x15, 0x28, 0xb7, 0x5d, 0]), at: At::Fixed(0x5db728), values: FLAG },
    // mov eax, 0x98f450: the coin settings getter
    Game { name: THRILL_DRIVE, code: (0x507b60, &[0xb8, 0x50, 0xf4, 0x98, 0, 0xc3]), at: At::Fixed(0x98f450), values: FLAG },
    // mov eax, [0xe77a90]; cmp eax, 5: the free play getter. The play fee: 0-4 its price, 5 free
    // with a card paid out, 6 without
    Game {
        name: DUEL_TERMINAL,
        code: (0x413ac0, &[0xa1, 0x90, 0x7a, 0xe7, 0, 0x83, 0xf8, 0x05]),
        at: At::Fixed(0xe77a90),
        values: PLAY_FEE,
    },
    // mov eax, [0x6bb0d8]; cmp dword [eax + 0x18], 0: the settings object
    Game { name: GASHAAAAN_REFILL, code: (0x42956a, &[0xa1, 0xd8, 0xb0, 0x6b, 0, 0x83, 0x78, 0x18, 0]), at: At::Object(0x6bb0d8, 0x18), values: FLAG },
    // mov dl, [popn.dll + 0x1977ec]: the coin settings, config.dat + 8 (relocated: the address's
    // low half checked)
    Game { name: HELLO_POPN, code: (0x9e544, &[0x8a, 0x15, 0xec, 0x77]), at: At::Dll(c"popn.dll", 0x1977ec), values: FLAG },
    // cmp dword [0x686190], 0: coin_options.sav's first value
    Game { name: LETHAL_ENFORCERS, code: (0x51feb9, &[0x83, 0x3d, 0x90, 0x61, 0x68, 0, 0]), at: At::Fixed(0x686190), values: FLAG },
    // mov eax, 0x6fb6c0: the settings (setting.1 after its name) getter, free play at + 8
    Game { name: SILENT_HILL, code: (0x4d8660, &[0xb8, 0xc0, 0xb6, 0x6f, 0, 0xc3]), at: At::Fixed(0x6fb6c8), values: FLAG },
    // mov eax, [0x5ac560]: the coin settings getter (GxD000.CFG + 0xffc)
    Game { name: WARTRAN, code: (0x405f00, &[0xa1, 0x60, 0xc5, 0x5a, 0, 0xc3]), at: At::Object(0x5ac560, 0), values: FLAG },
    // mov eax, 0xc83074: the coin settings getter
    Game { name: WINNING_ELEVEN_2008, code: (0x413070, &[0xb8, 0x74, 0x30, 0xc8, 0, 0xc3]), at: At::Fixed(0xc83074), values: FLAG },
    // the coin settings getter: they are loaded from coin.xml (`/coin/free`) at its first call
    // (wal-avs-boot sets the file too, which the e-Amusement library reads)
    Game {
        name: WINNING_ELEVEN_2012,
        code: (0xf049e0, &[0x55, 0x8b, 0xec, 0x83, 0xe4, 0xf8, 0x83, 0xec, 0x14, 0x33, 0xc0, 0x56]),
        at: At::Dll(c"weac12_bootstrap_release.dll", 0x173861c),
        values: FLAG,
    },
];

unsafe fn code_is(at: usize, expected: &[u8]) -> bool {
    unsafe { std::slice::from_raw_parts(at as *const u8, expected.len()) == expected }
}

/// Holds `game`'s free play at the option's value (nothing without the option).
pub fn hold(game: &'static str) {
    let Some(on) = wanted() else { return };
    let Some(game) = GAMES.iter().find(|g| g.name == game) else { return };
    let (code, bytes) = game.code;
    if !matches!(game.at, At::Dll(..)) && !unsafe { code_is(code, bytes) } {
        log!("free play: unexpected code at {code:#x}, {} keeps its own setting", game.name);
        return;
    }
    std::thread::spawn(move || {
        let mut told = false;
        loop {
            let value = match game.at {
                At::Fixed(at) => at,
                At::Object(pointer, offset) => match unsafe { (pointer as *const usize).read_volatile() } {
                    0 => 0,
                    object => object + offset,
                },
                At::Dll(name, offset) => match unsafe { GetModuleHandleA(name.as_ptr().cast()) } as usize {
                    0 => 0,
                    base if unsafe { code_is(base + code, bytes) } => base + offset,
                    _ => {
                        log!("free play: unexpected code in {}, {} keeps its own setting", name.to_string_lossy(), game.name);
                        return;
                    }
                },
            } as *mut u8;
            if !value.is_null() {
                let now = unsafe { value.read_volatile() };
                // (a value the game does not use: not set up yet, left)
                let held = (game.values)(now, on);
                if now != held {
                    unsafe { value.write_volatile(held) };
                }
                if !told {
                    told = true;
                    log!("free play {} ({})", if on { "on" } else { "off" }, game.name);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

/// Nobiteke (module docs): gs-system's `COIN::make_coin_xml(this)`, `this`'s first dword the free
/// play setting.
pub fn nobiteke() {
    const MAKE_COIN_XML: usize = 0x1530;
    // mov eax, 0x4000 (its stack)
    const START: [u8; 5] = [0xb8, 0, 0x40, 0, 0];
    let Some(on) = wanted() else { return };
    let base = unsafe { GetModuleHandleA(c"gs-system.dll".as_ptr().cast()) } as usize;
    if base == 0 || !unsafe { code_is(base + MAKE_COIN_XML, &START) } {
        log!("free play: unexpected gs-system.dll, the game keeps its own setting");
        return;
    }
    let at = base + MAKE_COIN_XML;
    let thunk = unsafe { VirtualAlloc(std::ptr::null(), 32, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
    if thunk == 0 {
        return;
    }
    // mov dword [ecx], on; mov eax, 0x4000; jmp back
    let mut code = vec![0xc7, 0x01, u8::from(on), 0, 0, 0];
    code.extend_from_slice(&START);
    code.push(0xe9);
    let next = thunk + code.len() + 4;
    code.extend_from_slice(&((at + START.len()).wrapping_sub(next) as u32).to_le_bytes());
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), thunk as *mut c_void as *mut u8, code.len());
        crate::f24::jump(at, thunk);
    }
    log!("free play {} (Nobiteke)", if on { "on" } else { "off" });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_follow_the_option() {
        assert_eq!([FLAG(0, true), FLAG(1, false), FLAG(1, true), FLAG(0xcd, true)], [1, 0, 1, 0xcd]);
        assert_eq!([PLAY_FEE(0, true), PLAY_FEE(4, true), PLAY_FEE(6, true), PLAY_FEE(9, true)], [5, 5, 6, 9]);
        assert_eq!([PLAY_FEE(5, false), PLAY_FEE(6, false), PLAY_FEE(3, false)], [0, 0, 3]);
    }
}
