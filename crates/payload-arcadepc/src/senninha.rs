//! Senninha GP (`interface.exe` the menus, `bin\<track>\seninha.exe` the races, 3D GameStudio
//! engine `acknex.dll`, Direct3D 9, 32-bit): `WAL_ARCADEPC_BOARD=senninha`, x86 build.
//!
//! - **Board.** Every program of the game (menus, races, podium, operator settings) is an engine
//!   whose scripts call the cabinet's input library (`bin\s_input.dll`, an engine plugin: cdecl
//!   functions by name, values in the engine's 22.10 fixed point): the payload is that library
//!   (`payload_install`, the dump's community replacement put aside), loaded by each of them.
//!   `WheelValue` the wheel (-1..1, left positive), `AccelValue` / `BrakeValue` the pedals
//!   (0..1), `ButtonDown` the switches (bit 0 service: a credit, 1 test, 2 camera, 4 item,
//!   5 boost, 6 start, 7 coin: the operator menu's input test). `inputGetCredit` the coin counter:
//!   the coins waiting (0), then taken (their count). The lamps, tickets, shaker and force feedback functions do nothing.
//! - **Programs.** Each program starts the next one (the engine's `exec`, `CreateProcessA`) and
//!   ends: the payload asks the launcher to start it instead (a relaunch, `exe=` from the game's
//!   root, the folder above `bin\s_input.dll`), so the launcher follows the game from program
//!   to program (the cabinet's `bin\winexec\WinExec.exe`, which only starts the menus again, and
//!   the record holder's webcam photo `bin\recordes\recordcam.exe`, which then starts them: the
//!   menus).
//! - **Free play.** The common `WAL_FREEPLAY` sets the game's own (its operator menu's FREE PLAY:
//!   `bin\config_senninha.ini` `[Coin]` `value=0` credits for `part=1` play; off: back to 1 for 0,
//!   the menu's coin settings, only when it is free) at start; the engine has read them before it
//!   loads the library: when they change, the menus are started again.
//! - **Plugins' relocations.** `DLLrank.dll`, `DLLconfiguracao.dll` and `DLLStatis.dll` (an old
//!   MinGW) list each of their relocations twice: loaded elsewhere than at their preferred base
//!   (Windows: another DLL there) their addresses move twice and they crash (the menus stay on
//!   "carregando!"). The engine's `LoadLibraryA` loads a corrected copy (`bin\wal\`).
//!
//! Natives: `start coin service test camera item boost accel brake left right`; the left stick
//! steers, the pedals throttle and brake.

use std::ffi::{CStr, c_char, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{iat, input, log};
use wal_protocol::Axis;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Start,
    Coin,
    Service,
    Test,
    Camera,
    Item,
    Boost,
    Accel,
    Brake,
    Left,
    Right,
}

const NATIVES: &[(&str, Native)] = &[
    ("start", Native::Start),
    ("coin", Native::Coin),
    ("service", Native::Service),
    ("test", Native::Test),
    ("camera", Native::Camera),
    ("item", Native::Item),
    ("boost", Native::Boost),
    ("accel", Native::Accel),
    ("brake", Native::Brake),
    ("left", Native::Left),
    ("right", Native::Right),
];

const DEFAULTS: &[(&str, &str)] = &[
    ("start", "start"),
    ("coin", "coin"),
    ("service", "service"),
    ("test", "test"),
    ("b1", "boost"),
    ("b2", "item"),
    ("b3", "camera"),
    ("left", "left"),
    ("right", "right"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

/// The natives held by player 1.
fn held() -> [bool; NATIVES.len()] {
    let mut held = [false; NATIVES.len()];
    map().for_each_pressed(&input(0), |n| held[n as usize] = true);
    held
}

/// The engine's fixed point (22.10) of `value / 32767`.
fn fixed(value: i32) -> i32 {
    value * 1024 / 32767
}

/// The wheel: -1..1, left positive.
#[unsafe(no_mangle)]
pub extern "C" fn WheelValue() -> i32 {
    let on = held();
    let lx = if on[Native::Left as usize] {
        -32767
    } else if on[Native::Right as usize] {
        32767
    } else {
        input(0).axis(Axis::LeftX) as i32
    };
    -fixed(lx)
}

/// The pedal of `native` (held: full) or `axis`: 0..1.
fn pedal(native: Native, axis: Axis) -> i32 {
    if held()[native as usize] { 1024 } else { fixed(input(0).axis(axis).max(0) as i32) }
}

#[unsafe(no_mangle)]
pub extern "C" fn AccelValue() -> i32 {
    pedal(Native::Accel, Axis::Accel)
}

#[unsafe(no_mangle)]
pub extern "C" fn BrakeValue() -> i32 {
    pedal(Native::Brake, Axis::Brake)
}

#[unsafe(no_mangle)]
pub extern "C" fn GetRealWheel() -> i32 {
    WheelValue() * 100
}

#[unsafe(no_mangle)]
pub extern "C" fn GetRealAccel() -> i32 {
    AccelValue() * 100
}

#[unsafe(no_mangle)]
pub extern "C" fn GetRealBrake() -> i32 {
    BrakeValue() * 100
}

/// The switches (an integer): bit 0 service, 1 test, 2 camera, 4 item, 5 boost, 6 start, 7 coin.
#[unsafe(no_mangle)]
pub extern "C" fn ButtonDown() -> i32 {
    let on = held();
    let bits = [
        (Native::Service, 0),
        (Native::Test, 1),
        (Native::Camera, 2),
        (Native::Item, 4),
        (Native::Boost, 5),
        (Native::Start, 6),
        (Native::Coin, 7),
    ]
    .iter()
    .filter(|(n, _)| on[*n as usize])
    .fold(0, |bits, (_, bit)| bits | 1 << bit);
    bits << 10
}

/// The board is on (the start lamp bit, as the community library).
#[unsafe(no_mangle)]
pub extern "C" fn inputIsOn() -> i32 {
    (1 << 6) << 10
}

#[unsafe(no_mangle)]
pub extern "C" fn inputInit(_a: i32, _b: i32) -> i32 {
    log!("senninha: inputInit");
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn inputCenter() -> i32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn inputClose(_a: i32) -> i32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn inputForce(_a: i32) -> i32 {
    1
}

/// The board's coin counter: the coins waiting (`count` 0, asked at each frame), then, when there
/// are some, `count` of them taken into the credits (the coins taken). The coin bit of
/// `ButtonDown` is only the operator menu's input test.
#[unsafe(no_mangle)]
pub extern "C" fn inputGetCredit(count: i32) -> i32 {
    // held when the program starts: a coin of the program before
    static HELD: AtomicBool = AtomicBool::new(true);
    static WAITING: AtomicI32 = AtomicI32::new(0);
    let coin = held()[Native::Coin as usize];
    if !HELD.swap(coin, Ordering::Relaxed) && coin {
        WAITING.fetch_add(1, Ordering::Relaxed);
    }
    coins(&WAITING, count >> 10) << 10
}

/// `inputGetCredit` on the coins `waiting`.
fn coins(waiting: &AtomicI32, count: i32) -> i32 {
    let now = waiting.load(Ordering::Relaxed);
    if count <= 0 {
        return now;
    }
    let taken = count.min(now);
    waiting.fetch_sub(taken, Ordering::Relaxed);
    taken
}

#[unsafe(no_mangle)]
pub extern "C" fn TicketError() -> i32 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn inputBreak() {}

macro_rules! ignored {
    ($($name:ident;)*) => {
        $(
            #[unsafe(no_mangle)]
            pub extern "C" fn $name(value: i32) -> i32 {
                value >> 10
            }
        )*
    };
}

ignored! {
    inputLampadas;
    inputShake;
    inputSlamL;
    inputSlamR;
    inputTickets;
    inputVelocimetro;
}

/// The game's root: the folder above this library's (`bin\s_input.dll`).
fn root() -> Option<String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    let mut buf = [0u16; 512];
    let n = unsafe {
        GetModuleHandleExW(flags, root as *const () as *const u16, &mut module);
        GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32)
    } as usize;
    let path = String::from_utf16_lossy(&buf[..n]);
    Some(path.rsplitn(3, '\\').nth(2)?.to_string())
}

/// `path` (a Windows path, `\` or `/`) from `dir` when relative, its `.` and `..` resolved.
fn resolve(dir: &str, path: &str) -> String {
    let path = path.replace('/', "\\");
    let absolute = path.starts_with('\\') || path.get(1..2) == Some(":");
    let full = if absolute { path } else { format!("{dir}\\{path}") };
    let mut parts: Vec<&str> = Vec::new();
    for part in full.split('\\') {
        match part {
            "" | "." if !parts.is_empty() => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("\\")
}

/// The relaunch arguments of the program `file` started from `dir` with `args`: `exe=<file from
/// root> [cwd=<its folder>] <args>` (`/` paths); `None` outside the root.
fn relaunch_args(root: &str, dir: &str, file: &str, args: &str) -> Option<String> {
    let file = resolve(dir, file);
    let root = resolve("", root);
    // compared without case (Windows paths)
    let rel = file.get(root.len()..).filter(|_| file.get(..root.len()).is_some_and(|r| r.eq_ignore_ascii_case(&root)))?.strip_prefix('\\')?;
    // the launcher's paths (from its run directory)
    let rel = rel.replace('\\', "/");
    // the cabinet's helper back to the menus (it only starts `..\..\interface.exe`), and the
    // record holder's webcam photo (`fotos\j<n>_p<n>_m<n>.bmp`, then the menus; no webcam here:
    // the rankings keep their default picture): the menus
    if rel.eq_ignore_ascii_case("bin/winexec/winexec.exe") || rel.eq_ignore_ascii_case("bin/recordes/recordcam.exe") {
        return Some("exe=interface.exe".to_string());
    }
    let cwd = rel.rsplit_once('/').map(|(d, _)| format!(" cwd={d}")).unwrap_or_default();
    Some(format!("exe={rel}{cwd} {}", args.trim()).trim_end().to_string())
}

/// A command line's program and arguments (the first word, quoted or not).
fn split_command(cmdline: &str) -> (&str, &str) {
    let line = cmdline.trim();
    match line.strip_prefix('"') {
        Some(q) => q.split_once('"').unwrap_or((q, "")),
        None => line.split_once(' ').unwrap_or((line, "")),
    }
}

type CreateProcessA = unsafe extern "system" fn(*const c_char, *mut c_char, *const c_void, *const c_void, i32, u32, *const c_void, *const c_char, *const c_void, *mut c_void) -> i32;

static REAL_CREATE_PROCESS: OnceLock<CreateProcessA> = OnceLock::new();

/// The engine's `exec`: the next program, started by the launcher once this one ends.
unsafe extern "system" fn create_process_a(app: *const c_char, cmdline: *mut c_char, pa: *const c_void, ta: *const c_void, inherit: i32, flags: u32, env: *const c_void, cwd: *const c_char, si: *const c_void, pi: *mut c_void) -> i32 {
    let text = |p: *const c_char| (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned());
    let (app_s, cmd_s, cwd_s) = (text(app), text(cmdline), text(cwd));
    log!("senninha: CreateProcessA({app_s:?}, {cmd_s:?}, cwd {cwd_s:?})");
    let dir = cwd_s.or_else(|| std::env::current_dir().ok().map(|d| d.to_string_lossy().into_owned())).unwrap_or_default();
    let (file, args) = match (&app_s, &cmd_s) {
        (Some(a), Some(c)) => (a.as_str(), split_command(c).1),
        (Some(a), None) => (a.as_str(), ""),
        (None, Some(c)) => split_command(c),
        (None, None) => ("", ""),
    };
    if let Some(args) = root().and_then(|root| relaunch_args(&root, &dir, file, args)) {
        log!("senninha: next program by the launcher: {args}");
        wal_payload_common::request_relaunch(&args);
        // a process never signaled, for the engine's handles
        if !pi.is_null() {
            let event = || unsafe { windows_sys::Win32::System::Threading::CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) } as usize;
            let pi = pi.cast::<usize>();
            unsafe {
                *pi = event();
                *pi.add(1) = event();
                *pi.add(2) = 0x5341;
                *pi.add(3) = 0x5342;
            }
        }
        return 1;
    }
    match REAL_CREATE_PROCESS.get() {
        Some(real) => unsafe { real(app, cmdline, pa, ta, inherit, flags, env, cwd, si, pi) },
        None => 0,
    }
}

/// `config_senninha.ini`'s `[Coin]` set to free play (`value=0`, `part=1`), or out of it (`value=1`,
/// `part=0`, only when `value` is 0); `None` when unchanged.
fn with_free_play(ini: &str, free: bool) -> Option<String> {
    let mut section = false;
    let mut free_now = false;
    let lines: Vec<&str> = ini.split_inclusive('\n').collect();
    for line in &lines {
        let t = line.trim();
        if t.starts_with('[') {
            section = t.eq_ignore_ascii_case("[coin]");
        } else if section && t.replace(' ', "").eq_ignore_ascii_case("value=0") {
            free_now = true;
        }
    }
    if free == free_now {
        return None;
    }
    let (value, part) = if free { ("0", "1") } else { ("1", "0") };
    let mut section = false;
    let out = lines
        .iter()
        .map(|line| {
            let t = line.trim();
            if t.starts_with('[') {
                section = t.eq_ignore_ascii_case("[coin]");
            }
            let key = t.split_once('=').map(|(k, _)| k.trim().to_ascii_lowercase());
            let eol = &line[line.trim_end().len()..];
            match key.as_deref() {
                Some("value") if section => format!("value={value}{eol}"),
                Some("part") if section => format!("part={part}{eol}"),
                _ => line.to_string(),
            }
        })
        .collect();
    Some(out)
}

/// The common free play option in the game's settings; whether it changed them.
fn set_free_play(root: &str) -> bool {
    let Some(free) = wal_payload_common::free_play("WAL_ARCADEPC_FREEPLAY") else { return false };
    let path = format!("{root}\\bin\\config_senninha.ini");
    match std::fs::read_to_string(&path).map(|ini| with_free_play(&ini, free)) {
        Ok(Some(ini)) => match std::fs::write(&path, ini) {
            Ok(()) => {
                log!("senninha: config_senninha.ini free play {free}");
                return true;
            }
            Err(e) => log!("senninha: config_senninha.ini not written: {e}"),
        },
        Ok(None) => {}
        Err(e) => log!("senninha: config_senninha.ini not read: {e}"),
    }
    false
}

/// The menus started again by the launcher, this program ended: the engine reads the settings
/// before it loads its plugins (this library).
fn restart_menus() {
    std::thread::spawn(|| {
        for _ in 0..100 {
            if wal_payload_common::connected() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        log!("senninha: settings changed: the menus started again");
        wal_payload_common::request_relaunch("exe=interface.exe");
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::process::exit(0);
    });
}

/// `dll` (a 32-bit PE file) with each relocation once (the repeated entries made padding); `None`
/// without a repeated one.
fn relocations_once(dll: &[u8]) -> Option<Vec<u8>> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(dll.get(at..at + 2)?.try_into().ok()?) as usize);
    let u32_at = |at: usize| Some(u32::from_le_bytes(dll.get(at..at + 4)?.try_into().ok()?) as usize);
    let pe = u32_at(0x3c)?;
    if dll.get(pe..pe + 4)? != b"PE\0\0" || u16_at(pe + 24)? != 0x10b {
        return None;
    }
    // the base relocation directory, its file offset
    let (rva, size) = (u32_at(pe + 24 + 96 + 40)?, u32_at(pe + 24 + 96 + 44)?);
    let sections = pe + 24 + u16_at(pe + 20)?;
    let start = (0..u16_at(pe + 6)?).find_map(|i| {
        let s = sections + 40 * i;
        let (va, raw_size, raw) = (u32_at(s + 12)?, u32_at(s + 16)?, u32_at(s + 20)?);
        (va..va + raw_size).contains(&rva).then(|| raw + rva - va)
    })?;
    let mut out = dll.to_vec();
    let mut seen = std::collections::HashSet::new();
    let mut repeated = false;
    let mut block = start;
    while block + 8 <= start + size {
        let (page, len) = (u32_at(block)?, u32_at(block + 4)?);
        if len < 8 {
            break;
        }
        for at in (block + 8..block + len).step_by(2) {
            let entry = u16_at(at)?;
            // type 0: padding
            if entry >> 12 != 0 && !seen.insert(page + (entry & 0xfff)) {
                out[at..at + 2].fill(0);
                repeated = true;
            }
        }
        block += len;
    }
    repeated.then_some(out)
}

type LoadLibraryA = unsafe extern "system" fn(*const c_char) -> usize;

static REAL_LOAD_LIBRARY: OnceLock<LoadLibraryA> = OnceLock::new();

/// The corrected copy of the DLL `name` (in `bin\wal\` of the run directory), when it needs one.
fn corrected_copy(name: &str) -> Option<String> {
    let file = name.rsplit(['\\', '/']).next()?;
    let fixed = relocations_once(&std::fs::read(name).ok()?)?;
    let dir = format!("{}\\bin\\wal", root()?);
    let copy = format!("{dir}\\{file}");
    if std::fs::read(&copy).is_ok_and(|now| now == fixed) {
        return Some(copy);
    }
    match std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&copy, fixed)) {
        Ok(()) => Some(copy),
        Err(e) => {
            log!("senninha: {copy} not written: {e}");
            None
        }
    }
}

/// The engine's `LoadLibraryA` (its plugins).
unsafe extern "system" fn load_library_a(name: *const c_char) -> usize {
    let Some(real) = REAL_LOAD_LIBRARY.get() else { return 0 };
    if !name.is_null()
        && let Ok(text) = unsafe { CStr::from_ptr(name) }.to_str()
        && let Some(copy) = corrected_copy(text)
        && let Ok(path) = std::ffi::CString::new(copy)
    {
        let module = unsafe { real(path.as_ptr()) };
        log!("senninha: {text}: its repeated relocations removed, loaded at {module:#x}");
        if module != 0 {
            return module;
        }
    }
    unsafe { real(name) }
}

pub fn init() {
    if root().is_some_and(|root| set_free_play(&root)) {
        restart_menus();
        return;
    }
    let acknex = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(c"acknex.dll".as_ptr().cast()) } as usize;
    match unsafe { iat::hook_module(acknex, "kernel32.dll", "CreateProcessA", create_process_a as *const () as usize) } {
        Some(real) => {
            let _ = REAL_CREATE_PROCESS.set(unsafe { std::mem::transmute::<usize, CreateProcessA>(real) });
        }
        None => log!("senninha: acknex.dll does not import CreateProcessA"),
    }
    match unsafe { iat::hook_module(acknex, "kernel32.dll", "LoadLibraryA", load_library_a as *const () as usize) } {
        Some(real) => {
            let _ = REAL_LOAD_LIBRARY.set(unsafe { std::mem::transmute::<usize, LoadLibraryA>(real) });
        }
        None => log!("senninha: acknex.dll does not import LoadLibraryA"),
    }
    log!("senninha: s_input.dll, root {:?}", root());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relaunch() {
        let root = "C:\\wal\\game";
        assert_eq!(relaunch_args(root, root, "bin\\asia\\seninha.exe", "-cr3").as_deref(), Some("exe=bin/asia/seninha.exe cwd=bin/asia -cr3"));
        assert_eq!(relaunch_args(root, "C:\\WAL\\Game\\bin\\asia", "..\\..\\interface.exe", "").as_deref(), Some("exe=interface.exe"));
        assert_eq!(relaunch_args(root, "C:\\wal\\game\\bin", "C:/wal/game/bin/podium/podium.exe", " a b ").as_deref(), Some("exe=bin/podium/podium.exe cwd=bin/podium a b"));
        assert_eq!(relaunch_args(root, root, "C:\\windows\\notepad.exe", ""), None);
        assert_eq!(relaunch_args(root, "C:\\wal\\game\\bin\\asia", "..\\winexec\\winexec.exe", "").as_deref(), Some("exe=interface.exe"));
        assert_eq!(relaunch_args(root, "C:\\wal\\game\\bin\\asia", "..\\recordes\\recordcam.exe", "3 1").as_deref(), Some("exe=interface.exe"));
        assert_eq!(split_command("\"a b.exe\" -x"), ("a b.exe", " -x"));
    }

    #[test]
    fn coin_counter() {
        let waiting = AtomicI32::new(0);
        assert_eq!(coins(&waiting, 0), 0);
        assert_eq!(coins(&waiting, 1), 0);
        waiting.store(2, Ordering::Relaxed);
        assert_eq!([0, 1, 0, 2, 0].map(|n| coins(&waiting, n)), [2, 1, 1, 1, 0]);
    }

    #[test]
    fn repeated_relocations() {
        // one section (RVA 0x1000, file 0x200) holding the relocations: a block of 3 entries and
        // its padding, then the same block again
        let mut dll = vec![0u8; 0x300];
        let mut put = |at: usize, bytes: &[u8]| dll[at..at + bytes.len()].copy_from_slice(bytes);
        put(0x3c, &0x40u32.to_le_bytes());
        put(0x40, b"PE\0\0");
        put(0x46, &1u16.to_le_bytes());
        put(0x54, &0xe0u16.to_le_bytes());
        put(0x58, &0x10bu16.to_le_bytes());
        put(0x58 + 136, &0x1000u32.to_le_bytes());
        let section = 0x58 + 0xe0;
        put(section + 12, &0x1000u32.to_le_bytes());
        put(section + 16, &0x100u32.to_le_bytes());
        put(section + 20, &0x200u32.to_le_bytes());
        let block: Vec<u8> = [0x2000u32.to_le_bytes(), 16u32.to_le_bytes(), [0x04, 0x30, 0x08, 0x30], [0x0c, 0x30, 0, 0]].concat();
        put(0x200, &block);
        put(0x210, &block);
        put(0x58 + 140, &16u32.to_le_bytes());
        assert_eq!(relocations_once(&dll), None);
        dll[0x58 + 140] = 32;
        let once = relocations_once(&dll).unwrap();
        assert_eq!(once[0x200..0x210], block[..]);
        assert_eq!(once[0x218..0x220], [0u8; 8]);
        assert_eq!(relocations_once(&once), None);
        assert_eq!(relocations_once(b"MZ"), None);
    }

    #[test]
    fn free_play() {
        let ini = "[GameConfig]\r\nvalue=1\r\n\r\n[Coin]\r\nvalue=1\r\npart=0\r\n";
        let free = with_free_play(ini, true).unwrap();
        assert_eq!(free, "[GameConfig]\r\nvalue=1\r\n\r\n[Coin]\r\nvalue=0\r\npart=1\r\n");
        assert_eq!(with_free_play(&free, true), None);
        assert_eq!(with_free_play(&free, false).as_deref(), Some(ini));
        assert_eq!(with_free_play("[Coin]\nvalue=2\npart=1", false), None);
    }
}
