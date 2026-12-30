//! Lord of Vermilion III's card binder, drawn over the game (`vermilion_cards.rs` owns the
//! overlay) in the look of the other games' binders (`card_ui`): the familiars' 630 cards and the
//! deck laid on the flat reader.
//!
//! B7 opens and closes it (B3 closes it too), at any time. The pointer or the d-pad frames a card, a
//! touch, B1, B2 or start takes it into the deck, or takes it off; a touch on the deck's row
//! takes that card off. B5 / B6: the next / previous tab (the tribes), B4 empties the deck. The
//! game accepts one card of each familiar: another card of one in the deck takes its place.
//! While it is open the game gets neither touches nor buttons.
//!
//! Everything comes from the game's own files, read when the binder is first opened:
//! * the cards' familiars from `Archetypes\CreatureParamArchetypes.upk` (Unreal Engine 3, not
//!   compressed): the `HellCreatureParam` objects' tagged properties;
//! * a card's picture from `Card\<tribe>\cr<familiar>_<place>.upk`, `place` the card's one in the
//!   familiar's `RefCardParams`: a 512x1024 DXT5 texture, the whole picture at 66, 590.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wal_payload_common::card_ui::pictures::{self, Art};
use wal_payload_common::card_ui::{Canvas, Picture, look, scaled};
use wal_payload_common::d3d9_quads::{Image, draw_over, lost, quad, release, state_block, texture};
use wal_payload_common::{input, log};
use wal_protocol::{Axis, button};
use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush,
    GetTextExtentPoint32W, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};

use crate::vermilion_cards::{self as cards, Job, LAST, PLACES};

type P = *mut c_void;

/// The whole picture in a card's texture.
const TEXTURE: (usize, usize) = (512, 1024);
const ART: [usize; 4] = [66, 590, 380, 434];
const CARD_ASPECT: f32 = ART[3] as f32 / ART[2] as f32;
const REPEAT_DELAY: Duration = Duration::from_millis(350);
const REPEAT: Duration = Duration::from_millis(80);

/// The tribes (`ERace`): name, the pictures' folder, colour.
const TRIBES: [(&str, &str, u32); 5] = [
    ("Beast", "1000_Beast", 0xFFD08A40),
    ("Holy", "2000_Holy", 0xFFE0D070),
    ("Devil", "3000_Devil", 0xFFC8503C),
    ("Sea", "4000_Sea", 0xFF4FA0D0),
    ("Undead", "5000_Undead", 0xFFA070D0),
];

/// A familiar's card.
#[derive(Clone, Debug, Default, PartialEq)]
struct Card {
    /// The familiar's number: its tribe in thousands.
    unit: u32,
    /// The familiar it is a version of (itself): one of each in a deck.
    original: u32,
    /// The card's place among the familiar's.
    place: usize,
    name: String,
    cost: u32,
    hp: u32,
    attack: i32,
    defence: i32,
    rarity: &'static str,
}

impl Card {
    fn tribe(&self) -> usize {
        ((self.unit / 1000).max(1) as usize - 1).min(TRIBES.len() - 1)
    }
}

// ── the game's files ─────────────────────────────────────────────────────────────────────

/// An Unreal Engine 3 package's reader: every read checked.
struct Package<'a> {
    data: &'a [u8],
    names: Vec<String>,
}

#[derive(Debug, PartialEq)]
enum Value {
    Int(i32),
    Float(f32),
    Text(String),
    /// The count of an array's items, where they are.
    Array(usize, usize),
    Other,
}

impl Package<'_> {
    fn i32(&self, at: usize) -> Option<i32> {
        Some(i32::from_le_bytes(self.data.get(at..at.checked_add(4)?)?.try_into().ok()?))
    }

    fn count(&self, at: usize) -> Option<usize> {
        usize::try_from(self.i32(at)?).ok()
    }

    /// A string and the end of it.
    fn text(&self, at: usize) -> Option<(String, usize)> {
        let n = self.i32(at)? as i64;
        let at = at + 4;
        if n >= 0 {
            let bytes = self.data.get(at..at.checked_add(n as usize)?)?;
            Some((bytes.iter().take_while(|b| **b != 0).map(|&b| b as char).collect(), at + n as usize))
        } else {
            let end = at.checked_add(usize::try_from(-n * 2).ok()?)?;
            let units: Vec<u16> = self.data.get(at..end)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
            Some((String::from_utf16_lossy(&units), end))
        }
    }

    fn name(&self, at: usize) -> Option<&str> {
        self.names.get(self.count(at)?).map(String::as_str)
    }

    /// A name with its number (`SummonCostLevel_35`: the name `SummonCostLevel` and 36).
    fn numbered(&self, at: usize) -> Option<String> {
        let name = self.name(at)?;
        Some(match self.i32(at + 4)? {
            n if n > 0 => format!("{name}_{}", n - 1),
            _ => name.to_string(),
        })
    }

    /// The tagged properties at `at`, and the end of them.
    fn properties(&self, mut at: usize) -> Option<(HashMap<String, Value>, usize)> {
        let mut out = HashMap::new();
        loop {
            let name = self.name(at)?.to_string();
            at += 8;
            if name == "None" {
                return Some((out, at));
            }
            let kind = self.name(at)?;
            let size = self.count(at + 8)?;
            at += 16;
            let value = match kind {
                "IntProperty" => Value::Int(self.i32(at)?),
                "FloatProperty" => Value::Float(f32::from_bits(self.i32(at)? as u32)),
                "StrProperty" => Value::Text(self.text(at)?.0),
                "ArrayProperty" => Value::Array(self.count(at)?, at + 4),
                "ByteProperty" => {
                    // the enum's name first
                    at += 8;
                    if size == 8 { Value::Text(self.numbered(at)?) } else { Value::Other }
                }
                "StructProperty" => {
                    at += 8;
                    Value::Other
                }
                "BoolProperty" => {
                    at += 1;
                    Value::Other
                }
                _ => Value::Other,
            };
            out.insert(name, value);
            at = at.checked_add(size)?;
        }
    }
}

/// The familiars' cards of `CreatureParamArchetypes.upk`, card 1 first.
fn read_cards(data: &[u8]) -> Option<Vec<Option<Card>>> {
    let mut p = Package { data, names: Vec::new() };
    if p.i32(0)? as u32 != 0x9E2A_83C1 {
        return None;
    }
    // the header: the folder's name, flags, then the tables' counts and places
    let (_, at) = p.text(12)?;
    let [names, names_at, exports, exports_at, imports, imports_at] = {
        let mut v = [0; 6];
        for (i, v) in v.iter_mut().enumerate() {
            *v = p.count(at + 4 + 4 * i)?;
        }
        v
    };
    let mut at = names_at;
    for _ in 0..names {
        let (name, end) = p.text(at)?;
        p.names.push(name);
        at = end + 8;
    }
    let class = (0..imports).find(|i| p.name(imports_at + 28 * i + 20) == Some("HellCreatureParam"))?;
    let mut out = vec![None; LAST as usize];
    let mut at = exports_at;
    for _ in 0..exports {
        let (kind, place) = (p.i32(at)?, p.count(at + 36)?);
        at += 68 + 4 * p.count(at + 44)?;
        if kind != -(class as i32) - 1 {
            continue;
        }
        let (v, _) = p.properties(place + 4)?;
        let int = |k: &str, default: i32| match v.get(k) {
            Some(Value::Int(n)) => *n,
            Some(Value::Float(f)) => *f as i32,
            _ => default,
        };
        let text = |k: &str| match v.get(k) {
            Some(Value::Text(t)) => t.as_str(),
            _ => "",
        };
        let unit = int("Id", 0) as u32;
        // (absent: the class's defaults)
        let card = Card {
            unit,
            original: Some(int("OriginalID", 0) as u32).filter(|n| *n > 0).unwrap_or(unit),
            place: 0,
            name: text("UnitName").to_string(),
            cost: text("SummonCostLevel").rsplit('_').next().and_then(|n| n.parse().ok()).unwrap_or(10),
            hp: int("HP", 500) as u32,
            attack: int("Attack", 50),
            defence: int("Defence", 50),
            rarity: match text("Rarity") {
                "Rarity_UnCommon" => "Uncommon",
                "Rarity_Rare" => "Rare",
                "Rarity_SuperRare" => "Super rare",
                "Rarity_UltimateRare" => "Ultimate rare",
                "Rarity_Guest" => "Guest",
                _ => "Common",
            },
        };
        let Some(&Value::Array(count, mut item)) = v.get("RefCardParams") else { continue };
        for place in 0..count {
            let (v, end) = p.properties(item)?;
            item = end;
            if let Some(&Value::Int(n)) = v.get("CardID")
                && (1..=LAST as i32).contains(&n)
            {
                out[n as usize - 1] = Some(Card { place, ..card.clone() });
            }
        }
    }
    Some(out)
}

fn content() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("..").join("..").join("HellGame").join("Content"))
}

/// A card's picture: the texture's part of it, at `w` x `h`.
fn picture(file: &[u8], w: u32, h: u32) -> Option<Picture> {
    let size = TEXTURE.0 * TEXTURE.1;
    // the mip's bulk data: no flags, its size twice, where it is (just after)
    let mut head = [0u8; 12];
    head[4..8].copy_from_slice(&(size as u32).to_le_bytes());
    head[8..].copy_from_slice(&(size as u32).to_le_bytes());
    let at = (0..file.len().saturating_sub(16 + size)).find(|&i| file[i + 4] == 0 && file[i..i + 12] == head && file[i + 12..i + 16] == (i as u32 + 16).to_le_bytes())? + 16;
    Some(scaled(&dxt5_part(&file[at..at + size], TEXTURE.0, ART), w, h))
}

/// The part `x, y, w, h` of a DXT5 texture `width` wide, opaque.
fn dxt5_part(data: &[u8], width: usize, [x0, y0, w, h]: [usize; 4]) -> Picture {
    let mut bgra = vec![0xFFu8; w * h * 4];
    for by in y0 / 4..(y0 + h).div_ceil(4) {
        for bx in x0 / 4..(x0 + w).div_ceil(4) {
            let block = &data[(by * width / 4 + bx) * 16..][8..16];
            let ends = [u16::from_le_bytes([block[0], block[1]]), u16::from_le_bytes([block[2], block[3]])];
            let bits = u32::from_le_bytes(block[4..8].try_into().unwrap());
            let rgb = ends.map(|c| {
                let (r, g, b) = ((c >> 11) as u32, (c >> 5 & 63) as u32, (c & 31) as u32);
                [(b << 3 | b >> 2), (g << 2 | g >> 4), (r << 3 | r >> 2)]
            });
            let mix = |a: u32, b: u32| std::array::from_fn(|i| (rgb[0][i] * a + rgb[1][i] * b) / 3);
            let colors: [[u32; 3]; 4] = [rgb[0], rgb[1], mix(2, 1), mix(1, 2)];
            for k in 0..16 {
                let (x, y) = (bx * 4 + k % 4, by * 4 + k / 4);
                if (x0..x0 + w).contains(&x) && (y0..y0 + h).contains(&y) {
                    let c = colors[(bits >> (2 * k) & 3) as usize];
                    let out = &mut bgra[((y - y0) * w + x - x0) * 4..][..3];
                    out.copy_from_slice(&c.map(|v| v as u8));
                }
            }
        }
    }
    Picture { w: w as u32, h: h as u32, bgra }
}

/// `text` in white, its transparency the glyphs' (the binder's font has no Japanese).
fn text_picture(text: &str, height: i32) -> Option<Picture> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        // (4: antialiased, 128: SHIFTJIS_CHARSET)
        let font = CreateFontW(height, 0, 0, 0, 400, 0, 0, 0, 128, 0, 0, 4, 0, windows_sys::w!("MS PGothic"));
        let old_font = SelectObject(dc, font);
        let mut size = SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(dc, wide.as_ptr(), wide.len() as i32, &mut size);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader =
            BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size.cx, biHeight: -size.cy, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
        let mut bits: P = std::ptr::null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        let mut out = None;
        if !bitmap.is_null() && !bits.is_null() && size.cx > 0 && size.cy > 0 {
            let old = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0xFF_FFFF);
            TextOutW(dc, 0, 0, wide.as_ptr(), wide.len() as i32);
            GdiFlush();
            let mut bgra = std::slice::from_raw_parts(bits as *const u8, (size.cx * size.cy * 4) as usize).to_vec();
            for px in bgra.chunks_exact_mut(4) {
                let a = px[1];
                px.copy_from_slice(&[0xFF, 0xFF, 0xFF, a]);
            }
            SelectObject(dc, old);
            out = Some(Picture { w: size.cx as u32, h: size.cy as u32, bgra });
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        SelectObject(dc, old_font);
        DeleteObject(font);
        DeleteDC(dc);
        out
    }
}

// ── the state ────────────────────────────────────────────────────────────────────────────

struct Tab {
    name: &'static str,
    /// The cards' numbers.
    cards: Vec<u32>,
}

/// What a touch hits.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    /// A card's place in the tab.
    Tile(usize),
    /// A place of the deck.
    Deck(usize),
    Tab(usize),
}

struct State {
    /// Card 1 first; empty: not read yet.
    cards: Vec<Option<Card>>,
    tabs: Vec<Tab>,
    tab: usize,
    focus: Vec<usize>,
    scroll: Vec<usize>,
    cols: usize,
    held: u32,
    moved: Instant,
    /// The pointer as last seen (fractions of the picture).
    pointer: (f32, f32),
    /// The last drawing's boxes (fractions of the picture).
    boxes: Vec<(Hit, [f32; 4])>,
    /// The deck as last drawn.
    deck: [u32; PLACES],
    in_play: bool,
    /// The names' pictures by card and height.
    names: HashMap<(u32, i32), Option<Arc<Picture>>>,
    size: (u32, u32),
    res: Option<Res>,
}

struct Res {
    device: usize,
    overlay: P,
    states: P,
}

unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static OPEN: AtomicBool = AtomicBool::new(false);
static DIRTY: AtomicBool = AtomicBool::new(true);
/// The buttons held when the binder closed: not the game's until released.
static KEPT: AtomicU32 = AtomicU32::new(0);
/// The touches on the binder (fractions of the picture), for the next frame.
static TOUCHES: Mutex<Vec<(f32, f32)>> = Mutex::new(Vec::new());

fn dirty() {
    DIRTY.store(true, Ordering::Relaxed);
}

pub(crate) fn open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Player 1's buttons for the game: none while the binder is open, nor those that closed it
/// until they are released; B7 is the binder's.
pub(crate) fn game_buttons() -> u32 {
    let buttons = input(0).buttons;
    if open() {
        return 0;
    }
    let kept = KEPT.fetch_and(buttons, Ordering::Relaxed);
    buttons & !kept & !button::B7
}

/// A new finger (the pointer's B1 too): the binder's while it is open.
pub(crate) fn touch(_id: u32, at: (f32, f32)) -> bool {
    if open() {
        TOUCHES.lock().unwrap().push(at);
    }
    open()
}

pub(crate) fn init() {
    pictures::on_ready(dirty);
    let now = Instant::now();
    *STATE.lock().unwrap() = Some(State {
        cards: Vec::new(),
        tabs: Vec::new(),
        tab: 0,
        focus: Vec::new(),
        scroll: Vec::new(),
        cols: 6,
        held: 0,
        moved: now,
        pointer: (-1.0, -1.0),
        boxes: Vec::new(),
        deck: [0; PLACES],
        in_play: false,
        names: HashMap::new(),
        size: (1920, 1080),
        res: None,
    });
}

fn load(state: &mut State) {
    let file = content().map(|c| c.join("Archetypes").join("CreatureParamArchetypes.upk"));
    let read = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|d| read_cards(&d));
    match &read {
        Some(c) => log!("vermilion: binder: {} cards", c.iter().flatten().count()),
        None => log!("vermilion: binder: the familiars not read from {file:?}: numbers only"),
    }
    set_cards(state, read.unwrap_or_else(|| vec![None; LAST as usize]));
}

fn set_cards(state: &mut State, cards: Vec<Option<Card>>) {
    state.tabs = vec![Tab { name: "All", cards: (1..=LAST).collect() }];
    for (t, (name, ..)) in TRIBES.iter().enumerate() {
        let of = |n: &u32| cards[*n as usize - 1].as_ref().is_some_and(|c| c.tribe() == t);
        state.tabs.push(Tab { name, cards: (1..=LAST).filter(of).collect() });
    }
    state.focus = vec![0; state.tabs.len()];
    state.scroll = vec![0; state.tabs.len()];
    state.cards = cards;
}

/// The deck with card `number` taken in, or off when it is there; none: no place left. Another
/// card of the same familiar gives it its place.
fn taken(deck: &[u32; PLACES], number: u32, same: impl Fn(u32, u32) -> bool) -> Option<[u32; PLACES]> {
    let mut deck = *deck;
    if let Some(i) = (1..PLACES).find(|&i| deck[i] == number) {
        deck[i] = 0;
        return Some(deck);
    }
    let i = (1..PLACES).find(|&i| deck[i] > 0 && same(deck[i], number)).or_else(|| (1..PLACES).find(|&i| deck[i] == 0))?;
    deck[i] = number;
    Some(deck)
}

fn take(state: &State, number: u32) {
    let same = |a: u32, b: u32| match (&state.cards[a as usize - 1], &state.cards[b as usize - 1]) {
        (Some(a), Some(b)) => a.original == b.original,
        _ => false,
    };
    if let Some(deck) = taken(&cards::deck().0, number, same) {
        cards::set_deck(deck);
        dirty();
    }
}

// ── input ────────────────────────────────────────────────────────────────────────────────

fn inside(r: &[f32; 4], (x, y): (f32, f32)) -> bool {
    x >= r[0] && x < r[2] && y >= r[1] && y < r[3]
}

fn update(state: &mut State) {
    let now = Instant::now();
    let stick = input(0);
    let pressed = stick.buttons & !state.held;
    state.held = stick.buttons;
    let was = open();
    if pressed & button::B7 != 0 || (was && pressed & button::B3 != 0) {
        if !was && state.cards.is_empty() {
            load(state);
        }
        TOUCHES.lock().unwrap().clear();
        KEPT.store(stick.buttons, Ordering::Relaxed);
        OPEN.store(!was, Ordering::Relaxed);
        dirty();
        return;
    }
    let at = [Axis::LeftX, Axis::LeftY].map(|a| stick.axis_u16(a) as f32 / 65535.0);
    let at = (at[0], at[1]);
    let moved = (at.0 - state.pointer.0).abs() + (at.1 - state.pointer.1).abs() >= 0.002;
    if !was {
        // (a pointer resting on a card frames it only once moved)
        state.pointer = at;
        return;
    }
    let hit = |state: &State, at| state.boxes.iter().find(|(_, r)| inside(r, at)).map(|(h, _)| *h);
    if moved {
        state.pointer = at;
        if let Some(Hit::Tile(k)) = hit(state, at)
            && state.focus[state.tab] != k
        {
            state.focus[state.tab] = k;
            dirty();
        }
    }
    const DIRECTIONS: [(u32, isize, isize); 4] = [(button::UP, 0, -1), (button::DOWN, 0, 1), (button::LEFT, -1, 0), (button::RIGHT, 1, 0)];
    for (b, dx, dy) in DIRECTIONS {
        let repeat = stick.pressed(b) && now.duration_since(state.moved) >= REPEAT_DELAY;
        if pressed & b != 0 || repeat {
            move_focus(state, dx, dy);
            state.moved = if pressed & b != 0 { now } else { now - REPEAT_DELAY + REPEAT };
            dirty();
        }
    }
    let tabs = state.tabs.len();
    if pressed & (button::B5 | button::B6) != 0 {
        state.tab = (state.tab + if pressed & button::B5 != 0 { 1 } else { tabs - 1 }) % tabs;
        dirty();
    }
    if pressed & button::B4 != 0 {
        cards::set_deck([0; PLACES]);
        dirty();
    }
    let touches = std::mem::take(&mut *TOUCHES.lock().unwrap());
    let mut choose = pressed & (button::B2 | button::START) != 0;
    for at in touches {
        match hit(state, at) {
            // the d-pad moved the frame off the card under the pointer: B1 takes the framed one
            Some(Hit::Tile(k)) if at_rest(at, state.pointer) && state.focus[state.tab] != k => choose = true,
            Some(Hit::Tile(k)) => {
                state.focus[state.tab] = k;
                choose = true;
            }
            Some(Hit::Deck(i)) => {
                let mut deck = cards::deck().0;
                deck[i] = 0;
                cards::set_deck(deck);
                dirty();
            }
            Some(Hit::Tab(t)) => {
                state.tab = t;
                dirty();
            }
            None => {}
        }
    }
    if choose && let Some(&n) = state.tabs[state.tab].cards.get(state.focus[state.tab]) {
        take(state, n);
        dirty();
    }
    let (deck, in_play) = cards::deck();
    if (deck, in_play) != (state.deck, state.in_play) {
        dirty();
    }
}

/// Whether a touch is the pointer's own, not a finger's elsewhere.
fn at_rest(at: (f32, f32), pointer: (f32, f32)) -> bool {
    (at.0 - pointer.0).abs() + (at.1 - pointer.1).abs() < 0.004
}

fn move_focus(state: &mut State, dx: isize, dy: isize) {
    let n = state.tabs[state.tab].cards.len() as isize;
    let cols = state.cols.max(1) as isize;
    let f = state.focus[state.tab] as isize;
    let mut to = f + dx + dy * cols;
    if dy > 0 && to >= n && f / cols < (n - 1) / cols {
        to = n - 1;
    }
    if (0..n).contains(&to) {
        state.focus[state.tab] = to as usize;
    }
}

// ── drawing ──────────────────────────────────────────────────────────────────────────────

pub(crate) unsafe fn reset() {
    if let Some(res) = STATE.lock().unwrap().as_mut().and_then(|s| s.res.take()) {
        unsafe {
            release(res.overlay);
            release(res.states);
        }
    }
    dirty();
}

pub(crate) unsafe fn draw(dev: P) {
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    update(state);
    if !open() {
        return;
    }
    unsafe {
        if lost(dev) || state.res.as_ref().is_some_and(|r| r.device != dev as usize) {
            drop(guard);
            reset();
            return;
        }
        if state.res.is_none() {
            let states = state_block(dev);
            if states.is_null() {
                return;
            }
            state.res = Some(Res { device: dev as usize, overlay: std::ptr::null_mut(), states });
            dirty();
        }
        let (w, h) = state.size;
        if DIRTY.swap(false, Ordering::Relaxed) {
            let image = Image { w, h, bgra: canvas(state, w as i32, h as i32).bgra() };
            let res = state.res.as_mut().unwrap();
            release(res.overlay);
            res.overlay = texture(dev, &image);
        }
        let res = state.res.as_ref().unwrap();
        let (overlay, mut seen) = (res.overlay, (w, h));
        draw_over(dev, res.states, |w, h| {
            seen = (w, h);
            if !overlay.is_null() {
                quad(dev, overlay, (0.0, 0.0, w as f32, h as f32));
            }
        });
        // another size: made again at the next frame
        if seen != (w, h) && seen.0 > 0 && seen.1 > 0 {
            state.size = seen;
            dirty();
        }
    }
}

fn px(scale: f32, points: f32) -> f32 {
    (points * scale).round()
}

fn canvas(state: &mut State, w: i32, h: i32) -> Canvas {
    let s = (h as f32 / 512.0).max(1.0);
    let mut c = Canvas::new(w, h, s);
    (state.deck, state.in_play) = cards::deck();
    state.boxes.clear();
    c.fill_rect(0.0, 0.0, w as f32, h as f32, look::SHADE);
    binder(&mut c, state, (w as f32, h as f32), s);
    for (_, r) in &mut state.boxes {
        *r = [r[0] / w as f32, r[1] / h as f32, r[2] / w as f32, r[3] / h as f32];
    }
    c
}

/// A card: its picture, else its number in its tribe's colour.
fn card_face(c: &mut Canvas, state: &State, number: u32, a: (f32, f32), w: f32, s: f32) {
    let h = (w * CARD_ASPECT).floor();
    let card = state.cards[number as usize - 1].as_ref();
    let art = card.zip(content()).map(|(card, content)| {
        let file = content.join("Card").join(TRIBES[card.tribe()].1).join(format!("cr{}_{:02}.upk", card.unit, card.place));
        pictures::get_with(Path::new(&file), w as u32, h as u32, picture)
    });
    if let Some(Art::Ready(p)) = art {
        c.picture(&p, a.0, a.1, w, h, 1.0);
        return;
    }
    c.frame(a, (a.0 + w, a.1 + h), px(s, 4.0), look::TILE, card.map_or(look::OUTLINE, |c| TRIBES[c.tribe()].2), s);
    let text = number.to_string();
    let tw = c.measure(&text);
    c.write(a.0 + (w - tw) / 2.0, a.1 + (h - c.font) / 2.0, look::DIM, &text);
}

/// A card's Japanese name in the box, centred or not.
fn card_name(c: &mut Canvas, state: &mut State, number: u32, (x, y): (f32, f32), w: f32, height: f32, opacity: f32, centred: bool) {
    let Some(card) = state.cards[number as usize - 1].as_ref() else { return };
    let made = state.names.entry((number, height as i32)).or_insert_with(|| {
        let p = text_picture(&card.name, height as i32)?;
        // a long name squeezed
        Some(Arc::new(if p.w as f32 > w { scaled(&p, w as u32, p.h) } else { p }))
    });
    if let Some(p) = made {
        let x = if centred { x + ((w - p.w as f32) / 2.0).floor() } else { x };
        c.picture(p, x, y, p.w as f32, p.h as f32, opacity);
    }
}

/// A key cap and what it does; the width taken.
fn key_hint(c: &mut Canvas, x: f32, y: f32, key: &str, what: &str, s: f32) -> f32 {
    let (kw, pad) = (c.measure(key), px(s, 4.0));
    let h = c.font + px(s, 4.0);
    c.frame((x, y), (x + kw + 2.0 * pad, y + h), px(s, 2.0), 0, look::OUTLINE, 1.0);
    c.write(x + pad, y + px(s, 2.0), look::DIM, key);
    let tx = x + kw + 2.0 * pad + px(s, 5.0);
    c.write(tx, y + px(s, 2.0), look::FAINT, what);
    tx + c.measure(what) + px(s, 10.0) - x
}

fn binder(c: &mut Canvas, state: &mut State, (w, h): (f32, f32), s: f32) {
    let font = c.font;
    let m = px(s, 8.0);
    c.frame((m, m), (w - m, h - m), px(s, 6.0), look::FRAME, look::OUTLINE, 1.0);
    let pad = px(s, 10.0);
    let (x0, x1) = (m + pad, w - m - pad);
    let mut y = m + pad;

    // the head
    let tw = c.spaced(x0, y, look::TITLE, "CARD BINDER", px(s, 1.5));
    let note = if state.in_play { "Cards in play: this deck is for the next Card Entry" } else { "The deck on the flat reader" };
    c.write(x0 + tw + px(s, 10.0), y, if state.in_play { look::ACCENT } else { look::FAINT }, note);
    let count = state.deck[1..].iter().filter(|n| **n > 0).count();
    let cost: u32 = state.deck[1..].iter().filter(|n| **n > 0).filter_map(|n| state.cards[*n as usize - 1].as_ref()).map(|c| c.cost).sum();
    let total = format!("{count} / {}   cost {cost}", PLACES - 1);
    let tw = c.measure(&total);
    c.write(x1 - tw, y, if count == PLACES - 1 { look::ACTION } else { look::DIM }, &total);
    y += font + px(s, 6.0);

    // the deck
    let gap = px(s, 6.0);
    let dw = px(s, 43.0);
    let dh = (dw * CARD_ASPECT).floor();
    for i in 1..PLACES {
        let a = (x0 + (i - 1) as f32 * (dw + gap), y);
        match state.deck[i] {
            0 => c.frame(a, (a.0 + dw, a.1 + dh), px(s, 4.0), look::TILE, look::LINE, 1.0),
            n => {
                card_face(c, state, n, a, dw, s);
                state.boxes.push((Hit::Deck(i), [a.0, a.1, a.0 + dw, a.1 + dh]));
            }
        }
    }
    y += dh + px(s, 8.0);

    // the tabs
    let tab_h = font + px(s, 8.0);
    let mut tx = x0;
    for k in 0..state.tabs.len() {
        let (name, count) = (state.tabs[k].name, state.tabs[k].cards.len().to_string());
        let (nw, cw) = (c.measure(name), c.measure(&count));
        let tw = nw + cw + px(s, 20.0);
        let on = k == state.tab;
        let color = if k == 0 { look::ACTION } else { TRIBES[k - 1].2 };
        c.frame((tx, y), (tx + tw, y + tab_h), px(s, 4.0), if on { look::alpha(color, 0.2) } else { 0 }, if on { color } else { look::LINE }, 1.0);
        c.write(tx + px(s, 7.0), y + px(s, 4.0), if on { look::INK } else { look::DIM }, name);
        c.write(tx + tw - px(s, 7.0) - cw, y + px(s, 4.0), if on { color } else { look::FAINT }, &count);
        state.boxes.push((Hit::Tab(k), [tx, y, tx + tw, y + tab_h]));
        tx += tw + px(s, 3.0);
    }
    y += tab_h + px(s, 8.0);

    // the foot: the keys
    let foot_y = h - m - pad - font - px(s, 4.0);
    c.fill_rect(m + 1.0, foot_y - px(s, 6.0), w - m - 1.0, foot_y - px(s, 5.0), look::LINE);
    let mut kx = x0;
    for (key, what) in [("Touch / A / X", "take in / off"), ("D-pad", "move"), ("L1 / R1", "tribe"), ("Y", "empty the deck"), ("B / L2", "close")] {
        if kx + c.measure(key) + c.measure(what) + px(s, 24.0) > x1 {
            break;
        }
        kx += key_hint(c, kx, foot_y, key, what, s);
    }

    // the body: the cards, at the side the one framed
    let bottom = foot_y - px(s, 12.0);
    let side = ((x1 - x0) * 0.27).floor();
    grid(c, state, (x0 + px(s, 4.0), y + px(s, 4.0)), (x1 - side - px(s, 12.0), bottom), s);
    c.fill_rect(x1 - side - px(s, 6.0), y, x1 - side - px(s, 5.0), bottom, look::LINE);
    side_panel(c, state, (x1 - side, y + px(s, 4.0)), (x1, bottom), s);
}

fn grid(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let tab = state.tab;
    let n = state.tabs[tab].cards.len();
    if n == 0 {
        return;
    }
    let gap = px(s, 6.0);
    let label = px(s, 11.0);
    let w = b.0 - a.0 - px(s, 8.0);
    let cols = (((w + gap) / (px(s, 54.0) + gap)) as usize).max(2);
    let tw = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    let th = (tw * CARD_ASPECT).floor();
    let row_h = th + label + px(s, 3.0) + gap;
    let rows = (((b.1 - a.1 + gap) / row_h) as usize).max(1);
    state.cols = cols;
    let f = state.focus[tab].min(n - 1);
    state.focus[tab] = f;
    state.scroll[tab] = state.scroll[tab].clamp((f / cols + 1).saturating_sub(rows), f / cols);
    let first = state.scroll[tab];
    for k in first * cols..((first + rows) * cols).min(n) {
        let number = state.tabs[tab].cards[k];
        let ta = (a.0 + (k % cols) as f32 * (tw + gap), a.1 + (k / cols - first) as f32 * row_h);
        let tb = (ta.0 + tw, ta.1 + th);
        card_face(c, state, number, ta, tw, s);
        state.boxes.push((Hit::Tile(k), [ta.0, ta.1, tb.0, tb.1]));
        if state.deck.contains(&number) {
            c.frame(ta, tb, px(s, 4.0), 0, look::ACTION, 2.0 * s);
            let mark = "IN DECK";
            let mw = c.measure(mark) + px(s, 4.0);
            c.fill_rect(ta.0, tb.1 - c.font - px(s, 2.0), ta.0 + mw, tb.1, look::ACTION);
            c.write(ta.0 + px(s, 2.0), tb.1 - c.font - px(s, 1.0), look::ON_ACTION, mark);
        }
        if k == f {
            let o = px(s, 3.0);
            c.frame((ta.0 - o, ta.1 - o), (tb.0 + o, tb.1 + o), px(s, 5.0), 0, look::ACCENT, 2.0 * s);
        }
        card_name(c, state, number, (ta.0, tb.1 + px(s, 3.0)), tw, label, if k == f { 1.0 } else { 0.7 }, true);
    }
    let total = n.div_ceil(cols);
    if total > rows {
        let x = b.0 - px(s, 2.0);
        c.fill_rect(x - px(s, 1.0), a.1, x + px(s, 1.0), b.1, look::LINE);
        let thumb = ((b.1 - a.1) * rows as f32 / total as f32).max(px(s, 20.0));
        let ty = a.1 + (b.1 - a.1 - thumb) * (first as f32 / (total - rows) as f32);
        c.frame((x - px(s, 3.0), ty), (x + px(s, 3.0), ty + thumb), px(s, 2.0), look::FAINT, 0, 1.0);
    }
}

fn side_panel(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let w = b.0 - a.0;
    let Some(&number) = state.tabs[state.tab].cards.get(state.focus[state.tab]) else { return };
    let pw = (((b.1 - a.1) * 0.6 / CARD_ASPECT).min(w)).floor();
    card_face(c, state, number, (a.0 + ((w - pw) / 2.0).floor(), a.1), pw, s);
    let mut y = a.1 + (pw * CARD_ASPECT).floor() + px(s, 6.0);
    card_name(c, state, number, (a.0, y), w, px(s, 15.0), 1.0, false);
    y += px(s, 19.0);
    let mut lines = vec![(format!("Card {number}"), look::DIM)];
    if let Some(card) = &state.cards[number as usize - 1] {
        let job = match cards::job(number) {
            Job::Defender => "Defender",
            Job::Magician => "Magician",
            _ => "Attacker",
        };
        let tribe = &TRIBES[card.tribe()];
        lines[0].0 = format!("Card {number}  {}", card.rarity);
        lines.push((format!("{}  {job}", tribe.0), tribe.2));
        lines.push((format!("Cost {}  HP {}", card.cost, card.hp), look::INK));
        lines.push((format!("Attack {}  Defence {}", card.attack, card.defence), look::INK));
    }
    if !state.deck.contains(&number) && state.deck[1..].iter().all(|n| *n > 0) {
        lines.push(("Deck full: take a card off".into(), look::ACCENT));
    }
    for (line, color) in lines {
        if y + font > b.1 {
            break;
        }
        let line = c.fitted(&line, w);
        c.write(a.0, y, color, &line);
        y += font + px(s, 3.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deck() {
        let same = |a: u32, b: u32| a % 100 == b % 100;
        let deck = [0, 5, 0, 9, 1, 2, 3, 4];
        assert_eq!(taken(&deck, 9, same), Some([0, 5, 0, 0, 1, 2, 3, 4]));
        assert_eq!(taken(&deck, 7, same), Some([0, 5, 7, 9, 1, 2, 3, 4]));
        // another card of a familiar in the deck
        assert_eq!(taken(&deck, 109, same), Some([0, 5, 0, 109, 1, 2, 3, 4]));
        assert_eq!(taken(&[0, 5, 6, 9, 1, 2, 3, 4], 7, same), None);
    }

    /// A package of one familiar with two cards.
    #[test]
    fn familiars() {
        let names = ["None", "HellCreatureParam", "Id", "IntProperty", "UnitName", "StrProperty", "SummonCostLevel", "ByteProperty", "ESummonCostLevel", "RefCardParams", "ArrayProperty", "CardID"];
        let int = |v: i32| v.to_le_bytes().to_vec();
        let name = |n: &str| [int(names.iter().position(|x| *x == n).unwrap() as i32), int(0)].concat();
        let tag = |n: &str, kind: &str, size: usize| [name(n), name(kind), int(size as i32), int(0)].concat();
        let card = |n: i32| [tag("CardID", "IntProperty", 4), int(n), name("None")].concat();
        let title: Vec<u8> = [int(-3), "ロロ\0".encode_utf16().flat_map(|c| c.to_le_bytes()).collect()].concat();
        let list = [int(2), card(4001), card(7)].concat();
        let object = [
            int(0),
            tag("Id", "IntProperty", 4),
            int(3001),
            tag("UnitName", "StrProperty", title.len()),
            title,
            tag("SummonCostLevel", "ByteProperty", 8),
            name("ESummonCostLevel"),
            [&name("SummonCostLevel")[..4], &int(36)].concat(),
            tag("RefCardParams", "ArrayProperty", list.len()),
            list,
            name("None"),
        ]
        .concat();
        let table: Vec<u8> = names.iter().flat_map(|n| [int(n.len() as i32 + 1), n.as_bytes().to_vec(), vec![0; 9]].concat()).collect();
        let head = 12 + 5 + 4 + 24;
        let (imports, exports) = (head + table.len(), head + table.len() + 28);
        let place = exports + 68;
        let mut data = [0x9E2A_83C1u32.to_le_bytes().to_vec(), int(0), int(0), int(1), vec![0], int(0)].concat();
        for v in [names.len(), head, 1, exports, 1, imports] {
            data.extend(int(v as i32));
        }
        data.extend(table);
        data.extend([vec![0; 20], name("HellCreatureParam")].concat());
        data.extend([int(-1), vec![0; 28], int(object.len() as i32), int(place as i32), int(0), int(0), vec![0; 20]].concat());
        data.extend(object);
        let cards = read_cards(&data).unwrap();
        assert_eq!(cards.iter().flatten().count(), 1);
        let card = cards[6].as_ref().unwrap();
        assert_eq!((card.unit, card.original, card.place, card.name.as_str(), card.cost, card.hp, card.tribe()), (3001, 3001, 1, "ロロ", 35, 500, 2));
        // cut anywhere: no panic
        for end in 0..data.len() {
            let _ = read_cards(&data[..end]);
        }
    }

    #[test]
    fn textures() {
        // 8x4: a red block, a block of blue and its mixes
        let mut data = vec![0u8; 32];
        data[8..10].copy_from_slice(&0xF800u16.to_le_bytes());
        data[24..28].copy_from_slice(&[0x1F, 0, 0, 0]);
        data[28..32].copy_from_slice(&0xE4E4_E4E4u32.to_le_bytes());
        let p = dxt5_part(&data, 8, [3, 1, 5, 2]);
        assert_eq!((p.w, p.h), (5, 2));
        let row: Vec<[u8; 4]> = p.bgra[..20].chunks(4).map(|c| c.try_into().unwrap()).collect();
        assert_eq!(row, [[0, 0, 255, 255], [255, 0, 0, 255], [0, 0, 0, 255], [170, 0, 0, 255], [85, 0, 0, 255]]);
    }
}
