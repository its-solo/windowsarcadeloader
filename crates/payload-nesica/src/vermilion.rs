//! Lord of Vermilion III (Square Enix / Taito, NESiCAxLive, Type X3, 2013-2015:
//! `Binaries\TypeX\HellGame.exe`, 32-bit, Unreal Engine 3, Direct3D 9),
//! `WAL_NESICA_GAME=vermilion`. One player: a touch screen, eight buttons (four, on both sides)
//! and a flat reader, the table under the screen that reads the cards laid on it.
//!
//! * FastIO 0x4120: 0x04 service, 0x40 test, 0x100 the card dispenser ready, 0x200 its error,
//!   0x400 empty, 0x800 its outlet sensor (reversed: set, no card), bits 16-23 the buttons, left
//!   and right: red, blue, green, yellow. Coins: 0x4140 as a counter.
//! * The touch screen: `TouchPanel.dll`'s functions (the driver of a 3M panel, which posts
//!   `WM_APP` with `WM_TOUCH`'s parameters) answered here, the touches posted by
//!   `wm_touch_screen.rs`.
//! * The flat reader: `ZcodeReader.dll`, loaded by name (`GetProcAddress`), its functions
//!   answered here: a card is its code (20000 + the card's number, 0 the player's own card), its
//!   place and its angle (`vermilion_cards.rs`).

use std::ffi::{CStr, c_char, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::{iat, input, input_filter, log};
use wal_protocol::button;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, FillRect, GetDC, GetStockObject, ReleaseDC};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetClientRect, GetWindowThreadProcessId, IsWindowVisible, WM_APP};

use crate::vermilion_binder;
use crate::vermilion_cards::{self, Card};
use crate::wmtouch;

pub(crate) fn detected() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WAL_NESICA_GAME").is_ok_and(|v| v.trim().eq_ignore_ascii_case("vermilion")))
}

pub(crate) fn init() {
    free_play();
    let exe = iat::game_module();
    let panel: [(&str, usize); 9] = [
        ("TouchPanelInit", panel_init as *const () as usize),
        ("TouchPanelConnect", panel_connect as *const () as usize),
        ("TouchPanelFinish", panel_nothing as *const () as usize),
        ("TouchPanelProc", panel_nothing as *const () as usize),
        ("GetTouchPanelInputInfo", panel_input as *const () as usize),
        ("CloseTouchPanelInputHandle", panel_nothing as *const () as usize),
        ("TouchPanelCalibrateStart", panel_ok as *const () as usize),
        ("TouchPanelCalibrateResponse", panel_calibrated as *const () as usize),
        ("TouchPanelCalibrateEnd", panel_ok as *const () as usize),
    ];
    for (name, ours) in panel {
        if unsafe { iat::hook_module(exe, "TouchPanel.dll", name, ours) }.is_none() {
            log!("vermilion: {name} not hooked");
        }
    }
    match unsafe { iat::hook_module(exe, "kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize) } {
        Some(real) => REAL_GET_PROC.store(real, Ordering::Relaxed),
        None => log!("vermilion: GetProcAddress not hooked"),
    }
    std::thread::spawn(black_window);
    input_filter::init(exe, |_| false);
    input_filter::own_mouse(exe);
    vermilion_cards::init();
    wmtouch::set_touch_message(WM_APP);
    wmtouch::set_intercept_at(vermilion_binder::touch);
    wmtouch::start("vermilion", "WAL_TOUCH_SURFACE");
    log!("vermilion: touch screen and flat reader emulated");
}

// ── the switches ─────────────────────────────────────────────────────────────────────────

/// When the dispenser gave its last card, and how long the card stays at its outlet.
static DISPENSED: Mutex<Option<Instant>> = Mutex::new(None);
const OUTLET: Duration = Duration::from_millis(1500);

/// The FastIO outputs 0x4100: 0x10 (for 0.1 s) gives a card.
pub(crate) fn outputs(value: u32) {
    static LAST: AtomicBool = AtomicBool::new(false);
    let on = value & 0x10 != 0;
    if LAST.swap(on, Ordering::Relaxed) != on && on {
        *DISPENSED.lock().unwrap() = Some(Instant::now());
        log!("vermilion: the dispenser gives a card");
    }
}

/// FastIO 0x4120.
pub(crate) fn switches() -> u32 {
    let buttons = vermilion_binder::game_buttons();
    // the dispenser ready; its outlet sensor sees the card given at the end of a credit
    let mut v = 0x100;
    if DISPENSED.lock().unwrap().is_none_or(|t| t.elapsed() >= OUTLET) {
        v |= 0x800;
    }
    for (b, bit) in [(button::B2, 16), (button::B3, 18), (button::B4, 20), (button::START, 22)] {
        if buttons & b != 0 {
            v |= 1 << bit;
        }
    }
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

// ── the touch panel (cdecl functions) ────────────────────────────────────────────────────

static PANEL: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn panel_init(hwnd: HWND, width: i32, height: i32) {
    log!("vermilion: touch panel of window {hwnd:?}, {width}x{height}");
    unsafe { wmtouch::register_touch_window(hwnd, 0) };
    PANEL.store(true, Ordering::Relaxed);
}

/// Connected once the game gave its window (it calls `TouchPanelInit` while it is not).
/// The size of the loading picture (`HellGame/Splash/PC/Splash.bmp`), at the splash's corner.
const SPLASH: (i32, i32) = (650, 375);

/// The game's windows painted black until the first frame: white for the half minute the engine
/// loads, the splash too around its picture (sized to the screen like every window of the game).
fn black_window() {
    while !vermilion_cards::drawn() {
        unsafe { EnumWindows(Some(paint_black), 0) };
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Paints a window of the game black, the splash (`SplashScreenClass`) around its picture only.
unsafe extern "system" fn paint_black(window: HWND, _: isize) -> i32 {
    unsafe {
        let mut owner = 0;
        GetWindowThreadProcessId(window, &mut owner);
        if owner != GetCurrentProcessId() || IsWindowVisible(window) == 0 {
            return 1;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        let splash = String::from_utf16_lossy(&class[..n]).starts_with("SplashScreen");
        let dc = GetDC(window);
        if !dc.is_null() {
            let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetClientRect(window, &mut client);
            let black = GetStockObject(BLACK_BRUSH) as _;
            if splash {
                FillRect(dc, &RECT { left: SPLASH.0, ..client }, black);
                FillRect(dc, &RECT { top: SPLASH.1, ..client }, black);
            } else {
                FillRect(dc, &client, black);
            }
            ReleaseDC(window, dc);
        }
    }
    1
}

unsafe extern "C" fn panel_connect() -> i32 {
    PANEL.load(Ordering::Relaxed) as i32
}

unsafe extern "C" fn panel_nothing() {}

unsafe extern "C" fn panel_ok() -> i32 {
    1
}

/// `TP_CAL_RES_TRUE`.
unsafe extern "C" fn panel_calibrated() -> i32 {
    3
}

unsafe extern "C" fn panel_input(handle: *mut c_void, count: u32, out: *mut u8, size: i32) -> i32 {
    unsafe { wmtouch::get_touch_input_info(handle, count, out, size) }
}

// ── the flat reader (cdecl functions) ────────────────────────────────────────────────────

static REAL_GET_PROC: AtomicUsize = AtomicUsize::new(0);
/// The reader's handle.
const READER: usize = 0x5A43;
/// `API_GetStatus`: no error (0xF0000001 and up are errors).
const STATUS_OK: u32 = 0x0010_0000;

unsafe extern "system" fn get_proc_address(module: *mut c_void, name: *const c_char) -> usize {
    if name as usize > 0xffff {
        let text = unsafe { CStr::from_ptr(name) }.to_bytes();
        let ours = match text {
            b"API_DLLVersion" => reader_dll_version as *const () as usize,
            b"API_GetFirmVersion" | b"API_ClearError" => reader_float as *const () as usize,
            b"API_GetLastError" | b"API_Start" | b"API_Stop" | b"API_Close" | b"API_SetDevice" | b"API_FirmwareUpdate" | b"API_Reset"
            | b"API_Calibration" | b"API_GetCalibrationResult" | b"API_SetCommand" => reader_ok as *const () as usize,
            b"API_GetErrorMessage" => reader_message as *const () as usize,
            b"API_Connect" => reader_connect as *const () as usize,
            b"API_GetStatus" => reader_status as *const () as usize,
            b"API_GetCardInfo" => reader_cards as *const () as usize,
            _ => 0,
        };
        if ours != 0 {
            return ours;
        }
    }
    let real: unsafe extern "system" fn(*mut c_void, *const c_char) -> usize = unsafe { std::mem::transmute(REAL_GET_PROC.load(Ordering::Relaxed)) };
    unsafe { real(module, name) }
}

unsafe extern "C" fn reader_dll_version() -> f32 {
    1.0
}

unsafe extern "C" fn reader_float(_reader: usize) -> f32 {
    1.0
}

unsafe extern "C" fn reader_ok() -> u32 {
    0
}

unsafe extern "C" fn reader_message() -> *const c_char {
    c"".as_ptr()
}

unsafe extern "C" fn reader_connect(port: *const c_char) -> usize {
    log!("vermilion: flat reader connected on {}", unsafe { CStr::from_ptr(port) }.to_string_lossy());
    READER
}

unsafe extern "C" fn reader_status(_reader: usize) -> u32 {
    STATUS_OK
}

unsafe extern "C" fn reader_cards(_reader: usize, max: i32, out: *mut Card) -> i32 {
    let mut n = 0;
    for card in vermilion_cards::read().into_iter().take(max.max(0) as usize) {
        unsafe { out.add(n).write_unaligned(card) };
        n += 1;
    }
    n as i32
}

// ── free play ────────────────────────────────────────────────────────────────────────────

/// The coins of the test menu's play settings, in the game's own ini.
const PLAY_SETTING: &str = "PlaySetting=(";

/// A `PlaySetting` line with its four coin counts (first play and continue, online and offline)
/// at 0: free play.
fn without_coins(line: &str) -> String {
    let mut out = String::new();
    for (i, part) in line.split(',').enumerate() {
        if i > 0 {
            out.push(',');
        }
        match part.rsplit_once("=") {
            Some((key, _)) if part.contains("lineCoin[") => {
                out.push_str(key);
                out.push_str("=0");
            }
            _ => out.push_str(part),
        }
    }
    out
}

/// The ini's text with free play on or off, and the line of coins to keep. Its first play settings
/// are the factory's, the test menu's own ones follow once the game has saved them: the last ones
/// count. Off: `kept` in place of those at 0 (the factory's too, when they were the only ones).
fn with_free_play(text: &str, on: bool, kept: Option<&str>) -> Option<(String, Option<String>)> {
    let last = text.rfind(PLAY_SETTING)?;
    if on {
        let end = text[last..].find(['\r', '\n']).map_or(text.len(), |e| last + e);
        let (line, new) = (&text[last..end], without_coins(&text[last..end]));
        let kept = (new != line).then(|| line.to_string());
        return Some(([&text[..last], &new, &text[end..]].concat(), kept));
    }
    let Some(kept) = kept else { return Some((text.to_string(), None)) };
    let lines = text.split_inclusive('\n').map(|l| {
        let line = l.trim_end();
        if line.starts_with(PLAY_SETTING) && without_coins(line) == line { l.replace(line, kept) } else { l.to_string() }
    });
    Some((lines.collect(), None))
}

/// The time of the default file an ini was made from.
const INI_VERSION: &str = "[IniVersion]\r\n0=";

/// The ini's text with the default file's time: the engine writes an ini of another time again
/// from the default one (a dump copied or remade), the test menu's settings and free play lost.
fn with_ini_version(text: &str, time: u64) -> String {
    let Some(at) = text.find(INI_VERSION).map(|at| at + INI_VERSION.len()) else { return text.to_string() };
    let end = text[at..].find('\r').map_or(text.len(), |e| at + e);
    if text[at..end].split('.').next().is_some_and(|t| t.parse() == Ok(time)) {
        return text.to_string();
    }
    format!("{}{time}.000000{}", &text[..at], &text[end..])
}

/// The common free play option: the test menu's play settings at 0 coins in `HellTestMode.ini`
/// before the game reads it, the operator's own coins kept in `coins.txt` and put back with the
/// option off. The first start has no such file yet: written as the engine does, the default's
/// text with its time (`[IniVersion]`, else the engine writes it again).
fn free_play() {
    let on = match wal_payload_common::free_play("WAL_NESICA_FREEPLAY") {
        Some(on) => on,
        None => return,
    };
    let Some(exe) = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())) else { return };
    let data = std::path::PathBuf::from(crate::drive::data_dir());
    let (dir, coins) = (data.join("HellGame").join("Config"), data.join("coins.txt"));
    let ini = dir.join("HellTestMode.ini");
    let default = exe.join("..").join("..").join("HellGame").join("Config").join("DefaultTestMode.ini");
    let time = std::fs::metadata(&default).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    let Some(time) = time.map(|t| t.as_secs()) else {
        log!("vermilion: no {}: free play not set", default.display());
        return;
    };
    let text = match std::fs::read(&ini) {
        Ok(t) => t,
        Err(_) if on => {
            let Ok(mut text) = std::fs::read(&default) else {
                log!("vermilion: {} not read: free play not set", default.display());
                return;
            };
            text.extend_from_slice(format!("\r\n\r\n{INI_VERSION}{time}.000000\r\n").as_bytes());
            let _ = std::fs::create_dir_all(&dir);
            text
        }
        Err(_) => return,
    };
    // Shift-JIS comments: bytes as characters, written back the same
    let text: String = text.iter().map(|&b| b as char).collect();
    let kept = std::fs::read_to_string(&coins).ok();
    let Some((new, kept)) = with_free_play(&text, on, kept.as_deref()) else {
        log!("vermilion: no play settings in {}: free play not set", ini.display());
        return;
    };
    let new = with_ini_version(&new, time);
    if new != text {
        let bytes: Vec<u8> = new.chars().map(|c| c as u8).collect();
        let kept = kept.map_or(Ok(()), |k| std::fs::write(&coins, k));
        if let Err(e) = kept.and_then(|_| std::fs::write(&ini, bytes)) {
            log!("vermilion: {}: {e}", ini.display());
            return;
        }
        log!("vermilion: free play {}", if on { "on" } else { "off: the test menu's coins put back" });
    }
    if !on {
        let _ = std::fs::remove_file(&coins);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn free_play_takes_no_coins() {
        let line = "PlaySetting=(OnlineCoin[0]=3,OnlineCoin[1]=2,OfflineCoin[0]=3,OfflineCoin[1]=2,DischargeCard[0]=1,DischargeCard[1]=1)";
        let free = "PlaySetting=(OnlineCoin[0]=0,OnlineCoin[1]=0,OfflineCoin[0]=0,OfflineCoin[1]=0,DischargeCard[0]=1,DischargeCard[1]=1)";
        assert_eq!(super::without_coins(line), free);
        assert_eq!(super::without_coins(free), free);
        // the first start: the factory's settings alone
        let first = format!("[A]\r\n{line}\r\nB=1\r\n");
        let (set, kept) = super::with_free_play(&first, true, None).unwrap();
        assert_eq!((set.as_str(), kept.as_deref()), (format!("[A]\r\n{free}\r\nB=1\r\n").as_str(), Some(line)));
        assert_eq!(super::with_free_play(&set, true, Some(line)), Some((set.clone(), None)));
        // then the game's saved ones: both put back
        let saved = format!("{set}[Local]\r\n{free}\r\n");
        let back = format!("{first}[Local]\r\n{line}\r\n");
        assert_eq!(super::with_free_play(&saved, false, Some(line)), Some((back.clone(), None)));
        // the operator's own coins, the factory's left alone
        let own = back.replace(&format!("[Local]\r\n{line}"), &format!("[Local]\r\n{}", line.replace("=3", "=1")));
        let (set, kept) = super::with_free_play(&own, true, None).unwrap();
        assert!(set.starts_with(&first) && set.ends_with(&format!("{free}\r\n")));
        assert_eq!(super::with_free_play(&set, false, kept.as_deref()), Some((own, None)));
        assert_eq!(super::with_free_play("", true, None), None);
        let ini = "A=1\r\n[IniVersion]\r\n0=12.000000\r\n[B]\r\n";
        assert_eq!(super::with_ini_version(ini, 12), ini);
        assert_eq!(super::with_ini_version(ini, 345), ini.replace("12.", "345."));
    }
}
