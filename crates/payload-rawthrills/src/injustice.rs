//! Injustice Arcade (Raw Thrills / NetherRealm, UDK builds 1.74 and 1.84, 2022),
//! `WAL_RAWTHRILLS_GAME=injustice`.
//!
//! A two-player fighter played with four buttons per player (no joystick). The cabinet I/O
//! the game opens itself:
//! * the RIO USB board through `libusb0` (bulk transfers): coins, service, test, volume and
//!   the players' buttons, including the card dispensers' "vend" buttons;
//! * the Sentinel HASP dongle, its API linked into the game;
//! * the NTI smart card reader through WinSCard (absent: free play, handled by the game);
//! * a webcam per player through OpenCV, its frames decoded by ZBar: the character cards are
//!   barcodes shown to the camera.
//!
//! Full screen: the game runs at the screen's resolution in UE3's own full screen mode (its
//! command line gets `ResX=<w> ResY=<h> FULLSCREEN`). In a window it sizes its window to the
//! resolution saved in UDKGame/Config/UDKSystemSettings.ini (1136x640 when generated from the
//! defaults), shrunk to fit the desktop, and draws at that size in the corner of a larger window.

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

use wal_payload_common::{iat, log};

use crate::common::{Site, matches, redirect};

/// RIO switch ids (`URawGameViewportClient::Create`'s button table).
const NATIVES: &[(&str, u8)] = &[
    ("coin1", 0x00),
    ("coin2", 0x01),
    ("bill", 0x02),
    ("test", 0x03),
    ("service", 0x04),
    ("volup", 0x05),
    ("voldown", 0x06),
    ("start1", 0x07),
    ("start2", 0x08),
    ("block2", 0x09),
    ("heavy2", 0x0a),
    ("special2", 0x0b),
    ("normal2", 0x0c),
    ("normal1", 0x0d),
    ("block1", 0x0e),
    ("heavy1", 0x0f),
    ("special1", 0x10),
    ("vend1", 0x11),
    ("vend2", 0x12),
];

const P1_MAP: &[(&str, &str)] = &[
    ("coin", "coin1"),
    ("start", "start1"),
    ("service", "service"),
    ("test", "test"),
    ("b1", "normal1"),
    ("b2", "heavy1"),
    ("b3", "block1"),
    ("b4", "special1"),
    ("b5", "vend1"),
];

const P2_MAP: &[(&str, &str)] = &[
    ("coin", "coin2"),
    ("start", "start2"),
    ("b1", "normal2"),
    ("b2", "heavy2"),
    ("b3", "block2"),
    ("b4", "special2"),
    ("b5", "vend2"),
];

pub fn init(game: &str) -> bool {
    if game != "injustice" {
        return false;
    }
    writable_sections();
    fullscreen_init();
    crate::rio::enable_status_reports();
    crate::rio::init("injustice", NATIVES, P1_MAP, P2_MAP, true, || 0.0);
    hasp_init();
    dispensers_init();
    crate::injustice_cards::init();
    for (name, f) in [
        ("SCardEstablishContext", scard_establish_context as *const () as usize),
        ("SCardListReadersW", scard_list_readers_w as *const () as usize),
    ] {
        unsafe { iat::hook("WinSCard.dll", name, f) };
    }
    stale_imports();
    crc_skip();
    true
}

// ── Image sections ───────────────────────────────────────────────────────────────────────────
//
// The 1.84 dump's `.AKS1` (code and the game's globals) is marked read-only / executable: its
// CRT start-up writes its security cookie there and crashes. Every section of the image is
// made writable.

fn writable_sections() {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    unsafe {
        let base = GetModuleHandleW(std::ptr::null()) as usize;
        if base == 0 || (base as *const u16).read() != 0x5a4d {
            return;
        }
        let pe = base + ((base + 0x3c) as *const u32).read() as usize;
        if (pe as *const u32).read() != 0x4550 {
            return;
        }
        let count = ((pe + 6) as *const u16).read() as usize;
        let optional_size = ((pe + 20) as *const u16).read() as usize;
        let table = pe + 24 + optional_size;
        for i in 0..count {
            let s = table + i * 40;
            let size = ((s + 8) as *const u32).read() as usize;
            let rva = ((s + 12) as *const u32).read() as usize;
            let flags = ((s + 36) as *const u32).read();
            // executable but not writable
            if flags & 0x2000_0000 != 0 && flags & 0x8000_0000 == 0 && size != 0 {
                let mut old = 0;
                VirtualProtect((base + rva) as _, size, PAGE_EXECUTE_READWRITE, &mut old);
                log!("injustice: section at {:#x} ({:#x} bytes) made writable", base + rva, size);
            }
        }
    }
}

/// 1.84: the dump kept the start-up's copy of the imports (the IAT of the process it was
/// taken from: msvcr100's `_fmode`, kernel32's `EncodePointer` ... at 0x250d000-0x250dd74,
/// the dump process's addresses), which the CRT and the game's own code still call through.
/// Its blocks are the rebuilt import table's (`.idata`) thunks in the same order: the loader's
/// resolved addresses are copied into it, after this payload's own import hooks.
fn stale_imports() {
    const TABLE: (usize, usize) = (0x250d000, 0x250dd74);
    unsafe {
        if (TABLE.0 as *const u32).read() < 0x6000_0000 {
            return; // not that dump
        }
        let base = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) as usize;
        let pe = base + ((base + 0x3c) as *const u32).read() as usize;
        let directory = pe + 24 + 96 + 8;
        let mut descriptor = base + (directory as *const u32).read() as usize;
        let mut resolved: Vec<u32> = Vec::new();
        while ((descriptor + 12) as *const u32).read() != 0 {
            // the names' table ends with a zero; the address table (resolved) may run on
            let mut names = base + (descriptor as *const u32).read() as usize;
            let mut thunk = base + ((descriptor + 16) as *const u32).read() as usize;
            while (names as *const u32).read() != 0 {
                resolved.push((thunk as *const u32).read());
                names += 4;
                thunk += 4;
            }
            descriptor += 20;
        }
        let stale: Vec<usize> = (TABLE.0..TABLE.1).step_by(4).filter(|a| (*a as *const u32).read() != 0).collect();
        resolved.pop(); // the last descriptor (nvtt.dll again) has no copy
        if stale.len() != resolved.len() {
            log!("injustice: {} stale imports but {} resolved ones, left alone", stale.len(), resolved.len());
            return;
        }
        for (at, v) in stale.iter().zip(&resolved) {
            crate::common::write(*at, &v.to_le_bytes());
        }
        log!("injustice: {} stale imports replaced by the loader's", stale.len());
    }
}

// ── CRC check ────────────────────────────────────────────────────────────────────────────────
//
// 1.84 checks every file of the game against `injcrc.txt` at the first start (the `CRCCheck`
// state, PREF_DOCRC; 9 GB, minutes) and stops on a mismatch ("REINSTALL SOFTWARE"). Its three
// natives are cut short: OpenCRCFile / CloseCRCFile return, CheckCRCFile answers "finished".
// `WAL_INJUSTICE_CRC=1` keeps the check.

fn crc_skip() {
    const OPEN: Site = (0x183ce10, &[0x56, 0x68, 0xd4, 0xe5, 0xac, 0x02]);
    const CLOSE: Site = (0x183ce40, &[0xa1, 0x20, 0x1d, 0x16, 0x03, 0x50]);
    const CHECK: Site = (0x1848090, &[0x6a, 0xff, 0x68, 0xe8, 0x5b, 0x43]);
    if std::env::var("WAL_INJUSTICE_CRC").is_ok_and(|v| v == "1") || ![OPEN, CLOSE, CHECK].into_iter().all(matches) {
        return;
    }
    crate::common::write(OPEN.0, &[0xc3]);
    crate::common::write(CLOSE.0, &[0xc3]);
    crate::common::write(CHECK.0, &[0xb0, 0x01, 0xc3]); // mov al, 1; ret
    log!("injustice: CRC check skipped");
}

// ── Full screen ──────────────────────────────────────────────────────────────────────────────
//
// UE3 reads its command line with GetCommandLineW (appCmdLine): the screen's resolution and
// full screen mode are added to it.

static COMMAND_LINE: OnceLock<Vec<u16>> = OnceLock::new();

fn fullscreen_init() {
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if w <= 0 || h <= 0 {
        return;
    }
    let hook = unsafe { iat::hook("kernel32.dll", "GetCommandLineW", get_command_line_w as *const () as usize) };
    let Some(original) = hook else {
        log!("injustice: GetCommandLineW not imported, resolution left to the game");
        return;
    };
    let original: unsafe extern "system" fn() -> *const u16 = unsafe { std::mem::transmute(original) };
    let line = unsafe {
        let p = original();
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    };
    let line = format!("{line} ResX={w} ResY={h} FULLSCREEN");
    log!("injustice: command line {line}");
    let _ = COMMAND_LINE.set(line.encode_utf16().chain([0]).collect());
}

unsafe extern "system" fn get_command_line_w() -> *const u16 {
    COMMAND_LINE.get().map_or(std::ptr::null(), |l| l.as_ptr())
}

// ── Card dispensers ──────────────────────────────────────────────────────────────────────────
//
// Each player's card dispenser (a CD-1300 on the RIO) reports ready / empty / low / jam
// sensor lines; without them the dispensers end in an "unknown error" state. The sensor
// reads (UCardDispenser::Is*SignalSet) answer a ready, full dispenser.

/// Per build (1.74, 1.84): ready to vend, empty, low, jam.
const DISPENSER_SIGNALS: [[usize; 4]; 2] = [
    [0x1a30840, 0x1a30880, 0x1a30900, 0x1a308c0],
    [0x1a63d30, 0x1a63d70, 0x1a63df0, 0x1a63db0],
];

fn dispensers_init() {
    const ENTRY: &[u8] = &[0x8b, 0x41, 0x7c, 0x85, 0xc0, 0x74];
    let Some(build) = DISPENSER_SIGNALS.iter().find(|b| b.iter().all(|at| matches((*at, ENTRY)))) else {
        log!("injustice: unexpected card dispenser code, left alone");
        return;
    };
    for (i, at) in build.iter().enumerate() {
        let set = i == 0;
        // mov eax, 1 / xor eax, eax; ret
        crate::common::write(*at, if set { &[0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3] } else { &[0x31, 0xc0, 0xc3] });
    }
}

// ── WinSCard: the NTI reader ─────────────────────────────────────────────────────────────────
//
// The prefix has no smart card service: a context is established and no reader is found,
// which the game handles ("SmartCard init failed", free play). WinSCard is WINAPI (stdcall).

const SCARD_E_NO_READERS_AVAILABLE: i32 = 0x8010002eu32 as i32;

unsafe extern "system" fn scard_establish_context(_scope: u32, _r1: *mut c_void, _r2: *mut c_void, context: *mut u32) -> i32 {
    if !context.is_null() {
        unsafe { context.write(1) };
    }
    0
}

unsafe extern "system" fn scard_list_readers_w(_context: u32, _groups: *mut c_void, _readers: *mut c_void, length: *mut u32) -> i32 {
    if !length.is_null() {
        unsafe { length.write(0) };
    }
    SCARD_E_NO_READERS_AVAILABLE
}

// ── Sentinel HASP ────────────────────────────────────────────────────────────────────────────
//
// The frontend logs in periodically (0x183b930 -> 0x183b530) and, after 6 failed logins, spins
// forever on purpose (`jmp $` at 0x183b990: the window stops responding). Login, logout, read,
// write, encrypt and decrypt (stdcall) answer from a dongle memory kept in
// `WindowsLoader\dongle.bin`; the crypt functions leave the data as is.
//
// The dongle holds the number of cards the operator may still dispense (dword at 0x30, one
// less per card): without any, no game starts ("authorize more cards"). It is refilled at
// each start.

/// login(feature, vendor code, &handle), logout(handle), read/write(handle, file, offset,
/// length, buffer), encrypt/decrypt(handle, buffer, length).
const HASP_CODE: [&[u8]; 6] = [
    &[0x81, 0xec, 0xb4, 0x01, 0x00, 0x00, 0x74],
    &[0x51, 0x56, 0xc7, 0x44, 0x24, 0x04, 0x00],
    &[0x51, 0x57, 0x8b, 0x7c, 0x24, 0x1c, 0x85],
    &[0x51, 0x57, 0x8b, 0x7c, 0x24, 0x1c, 0x85],
    &[0x51, 0x53, 0x8b, 0x5c, 0x24, 0x10, 0x85],
    &[0x51, 0x53, 0x8b, 0x5c, 0x24, 0x10, 0x85],
];
/// Per build (1.74, 1.84), in the order above.
const HASP_AT: [[usize; 6]; 2] = [
    [0x2178e21, 0x216ab73, 0x20a9788, 0x21847b0, 0x213422e, 0x213dc5b],
    [0x21ac801, 0x219e553, 0x20dd168, 0x21b8190, 0x2167c0e, 0x217163b],
];

const DONGLE_SIZE: usize = 4096;
const CARDS_AUTHORIZED: usize = 0x30;
const CARDS_REFILL: u32 = 10_000;
static DONGLE: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn dongle_path() -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.parent().map(|d| d.join("WindowsLoader").join("dongle.bin")).unwrap_or_default()
}

fn hasp_init() {
    let Some(at) = HASP_AT.iter().find(|b| b.iter().zip(HASP_CODE).all(|(a, c)| matches((*a, c)))) else {
        log!("injustice: unexpected dongle API code, left alone");
        return;
    };
    let mut memory = std::fs::read(dongle_path()).unwrap_or_default();
    memory.resize(DONGLE_SIZE, 0);
    let left = u32::from_le_bytes(memory[CARDS_AUTHORIZED..CARDS_AUTHORIZED + 4].try_into().unwrap());
    if left < 100 || left > CARDS_REFILL {
        memory[CARDS_AUTHORIZED..CARDS_AUTHORIZED + 4].copy_from_slice(&CARDS_REFILL.to_le_bytes());
    }
    *DONGLE.lock().unwrap() = memory;
    let fakes = [
        hasp_login as *const () as usize,
        hasp_logout as *const () as usize,
        hasp_read as *const () as usize,
        hasp_write as *const () as usize,
        hasp_crypt as *const () as usize,
        hasp_crypt as *const () as usize,
    ];
    for (at, fake) in at.iter().zip(fakes) {
        redirect(*at, fake);
    }
    log!("injustice: dongle emulated ({})", dongle_path().display());
}

unsafe extern "system" fn hasp_login(_feature: u32, _vendor: usize, handle: *mut u32) -> u32 {
    if !handle.is_null() {
        unsafe { handle.write(1) };
    }
    0
}

unsafe extern "system" fn hasp_logout(_handle: u32) -> u32 {
    0
}

unsafe extern "system" fn hasp_read(_handle: u32, _file: u32, offset: u32, length: u32, buffer: *mut u8) -> u32 {
    let memory = DONGLE.lock().unwrap();
    for i in 0..length as usize {
        let v = memory.get(offset as usize + i).copied().unwrap_or(0);
        unsafe { buffer.add(i).write(v) };
    }
    0
}

unsafe extern "system" fn hasp_write(_handle: u32, _file: u32, offset: u32, length: u32, buffer: *const u8) -> u32 {
    let mut memory = DONGLE.lock().unwrap();
    for i in 0..length as usize {
        if let Some(m) = memory.get_mut(offset as usize + i) {
            *m = unsafe { buffer.add(i).read() };
        }
    }
    let _ = std::fs::write(dongle_path(), &*memory);
    0
}

unsafe extern "system" fn hasp_crypt(_handle: u32, _buffer: *mut u8, _length: u32) -> u32 {
    0
}
