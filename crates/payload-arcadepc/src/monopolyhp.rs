//! Monopoly Hot Property (Channel 1 Games, `MonopolyHotProperty.exe`, OpenGL, 32-bit):
//! `WAL_ARCADEPC_BOARD=monopolyhp`, x86 build.
//!
//! The cabinet's shell (Inde) keeps the coins: the game connects to it on `127.0.0.1:7475` and
//! talks in text lines (`SHOW_CURSOR`, `GET_CREDIT`, `GET_BANK`, `USE_CREDIT n`, `ADD_BANK n`,
//! `GAME_OVER`, `GAME_EXIT`); the shell answers `CREDIT n` and `BANK n`. The dump's
//! `inde_sim.exe` answers a fixed 4000 credits: the payload is the shell instead (no background
//! program), its coin and reset buttons the virtual sticks':
//!
//! * `coin`: 50p more (the game asks for the credits itself);
//! * `reset`: the credits back to 0.
//!
//! With free play on (`WAL_ARCADEPC_FREEPLAY`, else `WAL_FREEPLAY`) the game always has £40.
//!
//! The mouse (the touch screen): mapped from the scaled window back to the game's 800x600.
//!
//! Natives: `coin reset`.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{input, log};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, GA_ROOT, GetAncestor, GetClientRect, GetCursorInfo, HCURSOR, IDC_ARROW, LoadCursorW, MSG, ShowCursor,
};

const ADDRESS: &str = "127.0.0.1:7475";
/// The credits are pence (the simulator's 4000 is £40; a play is 50p).
const FREE_PLAY_CREDITS: i32 = 4000;
/// One coin: 50p.
const COIN_VALUE: i32 = 50;
const MAX_CREDITS: i32 = 9950;

const COIN: u32 = 1;
const RESET: u32 = 2;

const NATIVES: &[(&str, u32)] = &[("coin", COIN), ("reset", RESET)];

const DEFAULTS: &[(&str, &str)] = &[("coin", "coin"), ("service", "reset"), ("test", "reset")];

static CREDITS: AtomicI32 = AtomicI32::new(0);
static BANK: AtomicI32 = AtomicI32::new(0);
static FREE: AtomicBool = AtomicBool::new(false);
/// The game's connection, for the credits pushed when a button is pressed.
static CLIENT: Mutex<Option<TcpStream>> = Mutex::new(None);

fn map() -> &'static ButtonMap<u32> {
    static MAP: OnceLock<ButtonMap<u32>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

fn credits() -> i32 {
    if FREE.load(Ordering::Relaxed) {
        FREE_PLAY_CREDITS
    } else {
        CREDITS.load(Ordering::Relaxed)
    }
}

fn held() -> u32 {
    let mut bits = 0;
    map().for_each_pressed(&input(0), |b| bits |= b);
    bits
}

/// A reply (the game asks and waits for each answer: nothing is sent unasked, it would be read
/// as the next answer).
fn send(line: &str) {
    if let Some(s) = CLIENT.lock().unwrap().as_mut() {
        let _ = s.write_all(format!("{line}\r\n").as_bytes());
    }
}

/// The shell's answer to a line of the game, if any.
fn answer(line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    let arg = |w: Option<&str>| w.and_then(|n| n.parse::<i32>().ok()).unwrap_or(0);
    match words.next()? {
        "GET_CREDIT" => Some(format!("CREDIT {}", credits())),
        "GET_BANK" => Some(format!("BANK {}", BANK.load(Ordering::Relaxed))),
        "USE_CREDIT" => {
            let n = arg(words.next());
            // the game starts a play only on the shell's OK (its own reply to a refusal: NO)
            let have = credits();
            if have < n {
                log!("monopolyhp: {n}p asked, {have}p: NO");
                return Some("NO".to_string());
            }
            if !FREE.load(Ordering::Relaxed) {
                CREDITS.store(have - n, Ordering::Relaxed);
            }
            log!("monopolyhp: {n}p used, {} left: OK", credits());
            IN_PLAY.store(true, Ordering::Relaxed);
            Some("OK".to_string())
        }
        "ADD_BANK" => {
            let n = arg(words.next());
            let total = BANK.fetch_add(n, Ordering::Relaxed) + n;
            log!("monopolyhp: bank +{n} = {total}");
            Some("OK".to_string())
        }
        // the game shows the mouse cursor on the shell's YES (0x435301)
        "SHOW_CURSOR" => Some("YES".to_string()),
        // the game waits for any answer to GAME_OVER (a blocking recv at 0x435741); GAME_EXIT ends it
        "GAME_OVER" => {
            log!("monopolyhp: {line}");
            IN_PLAY.store(false, Ordering::Relaxed);
            touch();
            Some("OK".to_string())
        }
        "GAME_EXIT" => {
            log!("monopolyhp: {line}");
            None
        }
        _ => {
            log!("monopolyhp: unknown message {line:?}");
            None
        }
    }
}

fn serve(stream: TcpStream) {
    *CLIENT.lock().unwrap() = stream.try_clone().ok();
    log!("monopolyhp: the game connected");
    let mut reader = BufReader::new(stream);
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match reader.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&raw);
                // a message ends with a line break (or the shell's <end> mark)
                for line in text
                    .split(['\r', '\n'])
                    .map(|l| l.trim().trim_end_matches("<end>").trim())
                    .filter(|l| !l.is_empty())
                {
                    if let Some(a) = answer(line) {
                        send(&a);
                    }
                }
            }
        }
    }
    *CLIENT.lock().unwrap() = None;
    log!("monopolyhp: the game disconnected");
}

fn buttons() {
    let mut was = 0;
    loop {
        std::thread::sleep(Duration::from_millis(20));
        let now = held();
        let pressed = now & !was;
        was = now;
        if pressed & COIN != 0 && !FREE.load(Ordering::Relaxed) {
            let n = (CREDITS.load(Ordering::Relaxed) + COIN_VALUE).min(MAX_CREDITS);
            CREDITS.store(n, Ordering::Relaxed);
            log!("monopolyhp: coin, {n}p");
            touch();
        }
        if pressed & RESET != 0 && !FREE.load(Ordering::Relaxed) {
            CREDITS.store(0, Ordering::Relaxed);
            log!("monopolyhp: credits reset");
        }
    }
}

// The mouse. The game reads it in its own 800x600 screen (`GetCursorPos`, `GetMessagePos`, the
// mouse messages' client points), the picture is scaled (aspect kept) over the larger window by
// the loader: the positions are mapped back.

const GAME_W: f64 = 800.0;
const GAME_H: f64 = 600.0;
static WINDOW: AtomicUsize = AtomicUsize::new(0);
static ORIG_CURSOR_POS: AtomicUsize = AtomicUsize::new(0);
static ORIG_MESSAGE_POS: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_MESSAGE: AtomicUsize = AtomicUsize::new(0);
static ORIG_PEEK_MESSAGE: AtomicUsize = AtomicUsize::new(0);

// The window's size as the game expects it: 800x600 (its mode), not the screen-sized window the
// loader made; the game works out its mouse points against it.
static ORIG_CLIENT_RECT: AtomicUsize = AtomicUsize::new(0);
static ORIG_WINDOW_RECT: AtomicUsize = AtomicUsize::new(0);

fn game_sized(r: *mut RECT) {
    if r.is_null() {
        return;
    }
    let r = unsafe { &mut *r };
    if r.right - r.left > GAME_W as i32 {
        r.right = r.left + GAME_W as i32;
        r.bottom = r.top + GAME_H as i32;
    }
}

unsafe extern "system" fn get_client_rect(hwnd: HWND, r: *mut RECT) -> i32 {
    let orig: unsafe extern "system" fn(HWND, *mut RECT) -> i32 = unsafe { std::mem::transmute(ORIG_CLIENT_RECT.load(Ordering::Relaxed)) };
    let ok = unsafe { orig(hwnd, r) };
    if ok != 0 && hwnd as usize == WINDOW.load(Ordering::Relaxed) {
        game_sized(r);
    }
    ok
}

unsafe extern "system" fn get_window_rect(hwnd: HWND, r: *mut RECT) -> i32 {
    let orig: unsafe extern "system" fn(HWND, *mut RECT) -> i32 = unsafe { std::mem::transmute(ORIG_WINDOW_RECT.load(Ordering::Relaxed)) };
    let ok = unsafe { orig(hwnd, r) };
    if ok != 0 && hwnd as usize == WINDOW.load(Ordering::Relaxed) {
        game_sized(r);
    }
    ok
}

/// The picture in a `w`x`h` window: its offset and its scale on each axis, aspect kept or
/// (`stretch`, the "Stretch 4:3 games" setting) over the whole window, as `glscale.rs` draws it.
fn picture(w: f64, h: f64, stretch: bool) -> (f64, f64, f64, f64) {
    let (sx, sy) = (w / GAME_W, h / GAME_H);
    let (sx, sy) = if stretch { (sx, sy) } else { (sx.min(sy), sx.min(sy)) };
    ((w - GAME_W * sx) / 2.0, (h - GAME_H * sy) / 2.0, sx, sy)
}

fn stretched() -> bool {
    static STRETCH: OnceLock<bool> = OnceLock::new();
    *STRETCH.get_or_init(wal_payload_common::screenshot::stretch_43)
}

static LOGGED: AtomicUsize = AtomicUsize::new(0);

/// A client point of the window to the game's screen.
fn to_game(window: HWND, x: i32, y: i32) -> (i32, i32) {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(window, &mut r) };
    let (w, h) = ((r.right - r.left) as f64, (r.bottom - r.top) as f64);
    if w < 1.0 || h < 1.0 || (w == GAME_W && h == GAME_H) {
        return (x, y);
    }
    let (ox, oy, sx, sy) = picture(w, h, stretched());
    let gx = ((x as f64 - ox) / sx).round().clamp(0.0, GAME_W - 1.0);
    let gy = ((y as f64 - oy) / sy).round().clamp(0.0, GAME_H - 1.0);
    if LOGGED.fetch_add(1, Ordering::Relaxed) % 200 == 0 {
        log!(
            "monopolyhp: mouse ({x}, {y}) in a {w}x{h} window -> ({gx}, {gy}) scale {sx:.3}x{sy:.3} offset ({ox:.0}, {oy:.0})"
        );
    }
    (gx as i32, gy as i32)
}

fn window() -> HWND {
    WINDOW.load(Ordering::Relaxed) as HWND
}

unsafe extern "system" fn get_cursor_pos(p: *mut POINT) -> i32 {
    let orig: unsafe extern "system" fn(*mut POINT) -> i32 =
        unsafe { std::mem::transmute(ORIG_CURSOR_POS.load(Ordering::Relaxed)) };
    let ok = unsafe { orig(p) };
    let w = window();
    if ok != 0 && !w.is_null() && !p.is_null() {
        unsafe {
            ScreenToClient(w, p);
            ((*p).x, (*p).y) = to_game(w, (*p).x, (*p).y);
        }
    }
    ok
}

unsafe extern "system" fn get_message_pos() -> u32 {
    let orig: unsafe extern "system" fn() -> u32 =
        unsafe { std::mem::transmute(ORIG_MESSAGE_POS.load(Ordering::Relaxed)) };
    let packed = unsafe { orig() };
    let w = window();
    if w.is_null() {
        return packed;
    }
    let mut p = POINT {
        x: packed as i16 as i32,
        y: (packed >> 16) as i16 as i32,
    };
    unsafe { ScreenToClient(w, &mut p) };
    let (x, y) = to_game(w, p.x, p.y);
    (x as u16 as u32) | ((y as u16 as u32) << 16)
}

/// A mouse message's client point in the game's screen.
unsafe fn map_message(msg: *mut MSG) {
    let m = unsafe { &mut *msg };
    if m.hwnd.is_null() {
        return;
    }
    let top = unsafe { GetAncestor(m.hwnd, GA_ROOT) };
    WINDOW.store(top as usize, Ordering::Relaxed);
    if m.message == 0x201 {
        touch();
        log!("monopolyhp: click at client ({}, {})", m.lParam as i16, (m.lParam >> 16) as i16);
    }
    // The game's message loop takes the mouse from the message's screen point (`MSG.pt`, 0x42b89e:
    // its buttons and position), not from lParam: the point in the game's screen.
    if (0x200..=0x209).contains(&m.message) {
        let mut p = POINT { x: m.pt.x, y: m.pt.y };
        unsafe { ScreenToClient(top, &mut p) };
        let (x, y) = to_game(top, p.x, p.y);
        m.pt = POINT { x, y };
    }
    if (0x200..=0x209).contains(&m.message) && m.hwnd == top {
        let (x, y) = to_game(top, m.lParam as i16 as i32, (m.lParam >> 16) as i16 as i32);
        m.lParam = ((x as u16 as isize) | ((y as u16 as isize) << 16)) as isize;
    }
}

unsafe extern "system" fn get_message(msg: *mut MSG, hwnd: HWND, min: u32, max: u32) -> i32 {
    let orig: unsafe extern "system" fn(*mut MSG, HWND, u32, u32) -> i32 =
        unsafe { std::mem::transmute(ORIG_GET_MESSAGE.load(Ordering::Relaxed)) };
    let r = unsafe { orig(msg, hwnd, min, max) };
    if r > 0 && !msg.is_null() {
        unsafe { map_message(msg) };
    }
    r
}

unsafe extern "system" fn peek_message(
    msg: *mut MSG,
    hwnd: HWND,
    min: u32,
    max: u32,
    remove: u32,
) -> i32 {
    let orig: unsafe extern "system" fn(*mut MSG, HWND, u32, u32, u32) -> i32 =
        unsafe { std::mem::transmute(ORIG_PEEK_MESSAGE.load(Ordering::Relaxed)) };
    let r = unsafe { orig(msg, hwnd, min, max, remove) };
    // a message left in the queue (PM_NOREMOVE) is mapped when it is removed
    if r != 0 && remove & 1 != 0 && !msg.is_null() {
        unsafe { map_message(msg) };
    }
    r
}

fn hook_mouse() {
    use wal_payload_common::iat;
    let hooks: [(&str, usize, &AtomicUsize); 6] = [
        ("GetClientRect", get_client_rect as *const () as usize, &ORIG_CLIENT_RECT),
        ("GetWindowRect", get_window_rect as *const () as usize, &ORIG_WINDOW_RECT),
        (
            "GetCursorPos",
            get_cursor_pos as *const () as usize,
            &ORIG_CURSOR_POS,
        ),
        (
            "GetMessagePos",
            get_message_pos as *const () as usize,
            &ORIG_MESSAGE_POS,
        ),
        (
            "GetMessageA",
            get_message as *const () as usize,
            &ORIG_GET_MESSAGE,
        ),
        (
            "PeekMessageA",
            peek_message as *const () as usize,
            &ORIG_PEEK_MESSAGE,
        ),
    ];
    for (name, hook, orig) in hooks {
        match unsafe { iat::hook("user32.dll", name, hook) } {
            Some(o) => orig.store(o, Ordering::Relaxed),
            None => log!("monopolyhp: {name} not imported"),
        }
    }
}

// The pointer. The game hides the system cursor (`ShowCursor(FALSE)`, an empty `SetCursor`) as
// its cabinet has no mouse; the touch screen's pointer is wanted: shown whatever the game asks.
static ORIG_SHOW_CURSOR: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_CURSOR: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn show_cursor(show: i32) -> i32 {
    // A hide is answered as done (the game calls it until the count is below 0: a real count
    // kept up would never end the loop), the cursor stays shown.
    if show == 0 {
        return -1;
    }
    let orig: unsafe extern "system" fn(i32) -> i32 = unsafe { std::mem::transmute(ORIG_SHOW_CURSOR.load(Ordering::Relaxed)) };
    unsafe { orig(1) }
}

unsafe extern "system" fn set_cursor(cursor: HCURSOR) -> HCURSOR {
    let orig: unsafe extern "system" fn(HCURSOR) -> HCURSOR = unsafe { std::mem::transmute(ORIG_SET_CURSOR.load(Ordering::Relaxed)) };
    let cursor = if cursor.is_null() { unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) } } else { cursor };
    unsafe { orig(cursor) }
}
fn hook_cursor() {
    use wal_payload_common::iat;
    let hooks: [(&str, usize, &AtomicUsize); 2] = [
        ("ShowCursor", show_cursor as *const () as usize, &ORIG_SHOW_CURSOR),
        ("SetCursor", set_cursor as *const () as usize, &ORIG_SET_CURSOR),
    ];
    for (name, hook, orig) in hooks {
        match unsafe { iat::hook("user32.dll", name, hook) } {
            Some(o) => orig.store(o, Ordering::Relaxed),
            None => log!("monopolyhp: {name} not imported"),
        }
    }
    // kept shown (the game's window class may hold none)
    std::thread::spawn(|| {
        loop {
            unsafe {
                let mut info = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, flags: 0, hCursor: std::ptr::null_mut(), ptScreenPos: POINT { x: 0, y: 0 } };
                if GetCursorInfo(&mut info) != 0 && info.flags & CURSOR_SHOWING == 0 {
                    ShowCursor(1);
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

pub fn init() {
    FREE.store(
        wal_payload_common::free_play("WAL_ARCADEPC_FREEPLAY").unwrap_or(false),
        Ordering::Relaxed,
    );
    let listener = match TcpListener::bind(ADDRESS) {
        Ok(l) => l,
        Err(e) => {
            log!("monopolyhp: {ADDRESS}: {e}");
            return;
        }
    };
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            std::thread::spawn(move || serve(s));
        }
    });
    std::thread::spawn(buttons);
    if std::env::var("WAL_MONOPOLYHP_ATTRACT").map_or(true, |v| v.trim() != "0") {
        std::thread::spawn(attract);
    }
    // The game plays its menu and attract cycle, then ends for the cabinet's shell (which plays
    // the attract movie and starts it again): `call 0x402a90` (the cycle), `call 0x435b40`
    // (its data saved), then `jmp 0x4369c9` (the shutdown). The jump goes back to `0x43691d` (its
    // data read again, then the cycle) instead, after the setup (0x435210 the connection,
    // 0x434d00 OpenGL, DirectDraw and DirectSound): the game frees those in its shutdown only,
    // set up again each cycle leaked 5 threads and 37 MB of addresses a time.
    // WAL_MONOPOLYHP_LOOP=0: the game's own ending.
    if std::env::var("WAL_MONOPOLYHP_LOOP").map_or(true, |v| v.trim() != "0") {
        wal_payload_common::patches::apply_list("0x36932:E9E6FFFFFF");
        log!("monopolyhp: the game's cycle restarts instead of ending");
    }
    // the attract movies' Indeo 5 codec (ir50_32.dll beside the game), installed for the process
    wal_payload_common::vfw::init();
    hook_mouse();
    hook_cursor();
    log!(
        "monopolyhp: shell on {ADDRESS}, free play {}",
        FREE.load(Ordering::Relaxed)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages() {
        CREDITS.store(3, Ordering::Relaxed);
        assert_eq!(answer("GET_CREDIT").as_deref(), Some("CREDIT 3"));
        assert_eq!(answer("USE_CREDIT 1").as_deref(), Some("OK"));
        assert_eq!(answer("USE_CREDIT 50").as_deref(), Some("NO"));
        assert_eq!(answer("GET_BANK").as_deref(), Some("BANK 0"));
        assert_eq!(answer("ADD_BANK 5").as_deref(), Some("OK"));
        assert_eq!(answer("GET_BANK").as_deref(), Some("BANK 5"));
        assert_eq!(answer("GAME_OVER").as_deref(), Some("OK"));
        assert_eq!(answer("GAME_EXIT"), None);
    }

    #[test]
    fn picture_in_the_window() {
        assert_eq!(picture(1920.0, 1200.0, false), (160.0, 0.0, 2.0, 2.0));
        assert_eq!(picture(1920.0, 1200.0, true), (0.0, 0.0, 2.4, 2.0));
    }
}

// The attract movie. The cabinet's shell plays `Attract\MonopolyHotProperty.avi` (Indeo 5) while
// nobody plays; the game itself never opens a movie. Here it plays over the game window after a
// while without input or a round, and any click, key or coin ends it.

#[link(name = "winmm")]
unsafe extern "system" {
    fn mciSendStringW(command: *const u16, ret: *mut u16, len: u32, callback: *mut std::ffi::c_void) -> u32;
}

/// Idle time before the movie starts.
const ATTRACT_IDLE_MS: u64 = 30_000;

static IN_PLAY: AtomicBool = AtomicBool::new(false);
static LAST_ACTIVITY: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Input or a round happened: the idle time starts again.
fn touch() {
    LAST_ACTIVITY.store(now_ms(), Ordering::Relaxed);
}

fn mci(command: &str) -> (u32, String) {
    let wide: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
    let mut buf = [0u16; 128];
    let err = unsafe { mciSendStringW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, std::ptr::null_mut()) };
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    (err, String::from_utf16_lossy(&buf[..len]))
}

fn movie_path() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    ["MonopolyHotProperty.avi", "MonopolyHotProperty_Small.avi"]
        .iter()
        .map(|n| dir.join("Attract").join(n))
        .find(|p| p.is_file())
}

/// Something that ends the movie: a click, a key, or a cabinet button.
fn input_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON, VK_RETURN, VK_SPACE};
    if held() != 0 {
        return true;
    }
    [VK_LBUTTON, VK_RBUTTON, VK_RETURN, VK_SPACE, VK_ESCAPE].iter().any(|&k| unsafe { GetAsyncKeyState(k as i32) } as u16 & 0x8000 != 0)
}

fn play_movie(path: &std::path::Path) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExA, DefWindowProcA, DestroyWindow, DispatchMessageA, GetWindowRect, PM_REMOVE, PeekMessageA, RegisterClassA, TranslateMessage,
        WNDCLASSA, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };
    use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject};
    let game = WINDOW.load(Ordering::Relaxed) as HWND;
    if game.is_null() {
        return;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetWindowRect(game, &mut r) } == 0 || r.right - r.left < 64 {
        return;
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    // a black background (a class of its own: a static control's SS_BLACKRECT is grey on Windows
    // 10 and 11), the movie (800x600) in it where the game draws its picture
    static CLASS: std::sync::Once = std::sync::Once::new();
    CLASS.call_once(|| unsafe {
        let mut class: WNDCLASSA = std::mem::zeroed();
        class.lpfnWndProc = Some(DefWindowProcA);
        class.hbrBackground = GetStockObject(BLACK_BRUSH) as _;
        class.lpszClassName = c"WalMonopolyMovie".as_ptr().cast();
        RegisterClassA(&class);
    });
    let screen = unsafe {
        CreateWindowExA(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, c"WalMonopolyMovie".as_ptr().cast(), c"".as_ptr().cast(), WS_POPUP | WS_VISIBLE, r.left, r.top, w, h, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
    };
    if screen.is_null() {
        return;
    }
    let (x, y, sx, sy) = picture(w as f64, h as f64, stretched());
    let (x, y, vw, vh) = (x as i32, y as i32, (GAME_W * sx) as i32, (GAME_H * sy) as i32);
    let (err, _) = mci(&format!("open \"{}\" type avivideo alias oalatt parent {} style child", path.display(), screen as usize));
    if err != 0 {
        log!("monopolyhp: the attract movie did not open (MCI error {err})");
        unsafe { DestroyWindow(screen) };
        return;
    }
    mci(&format!("put oalatt window at {x} {y} {vw} {vh}"));
    // "window": Windows' player may else go to its own full screen (a window over ours, the movie
    // zoomed by 2 whatever the screen: its top and bottom cut at 1080 lines)
    mci("play oalatt from 0 window");
    log!("monopolyhp: attract movie {} playing", path.display());
    // wait for the buttons to be let go, so the one that just ended the last play does not end this
    let started = now_ms();
    loop {
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        while unsafe { PeekMessageA(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageA(&msg);
            }
        }
        if now_ms() - started > 1000 && input_down() {
            break;
        }
        let (_, mode) = mci("status oalatt mode");
        if mode != "playing" && now_ms() - started > 500 {
            break;
        }
        if IN_PLAY.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    mci("stop oalatt");
    mci("close oalatt");
    unsafe { DestroyWindow(screen) };
    // the button that ended it is let go before the game sees input again
    while input_down() {
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn attract() {
    touch();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if IN_PLAY.load(Ordering::Relaxed) || now_ms().saturating_sub(LAST_ACTIVITY.load(Ordering::Relaxed)) < ATTRACT_IDLE_MS {
            continue;
        }
        if let Some(path) = movie_path() {
            play_movie(&path);
        }
        touch();
    }
}
