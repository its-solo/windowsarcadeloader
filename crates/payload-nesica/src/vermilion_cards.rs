//! Lord of Vermilion III's cards on its flat reader (`vermilion.rs`): the deck, moved by the
//! panel's controls.
//!
//! * The deck: the player's own card and up to seven familiars (`WAL_VERMILION_CARDS`: their
//!   numbers, 1 to 630), left to right. On the game's Card Entry screen left / right choose a
//!   place and up / down its card (held: faster; 0: no card), kept in `cards.txt`.
//! * In a battle left / right choose a card, up / down lay it in the attack or the defence zone
//!   (the reader's upper and lower parts, `ZoneBorder` 395), B6 all the cards. B5 is the smash:
//!   the gesture the unit's job asks for (`HellJob_*.uc`): an attacker's card, at rest for
//!   0.75 s, is pushed 40 and brought back; a defender's, at rest for 0.5 s, is turned by 15
//!   degrees within the next 1.5 s; a magician's is kept moving for 1.25 s. The smash is ready for
//!   3 s, 1.5 s, and while it moves.
//! * The Card Entry screen turns the reader's infrared lights on (they stay on until the next
//!   title): its object (`HellGFxOutSide_CardEntry`) is found among the engine's then, its
//!   `CardEntryState` says while the cards are taken.
//! * A mark shows the chosen card: under its picture on the Card Entry screen, under its icon in
//!   a battle after a press.
//! * The card binder (`vermilion_binder.rs`, B7) chooses the deck among the cards' pictures.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::d3d9_quads::{Image, draw_over, lost, quad, release, state_block, texture};
use wal_payload_common::{crosshair, iat, log, screenshot};
use wal_protocol::button;

use crate::vermilion_binder;

type P = *mut c_void;

/// `CARDINFO`: a card on the reader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Card {
    pub code: u32,
    pub x: f32,
    pub y: f32,
    pub angle: f32,
}

/// A card's code is its number and this.
const CODE: u32 = 20000;
/// The familiars' cards: 1 to this.
pub(crate) const LAST: u32 = 630;
/// The player's own card and the seven familiars.
pub(crate) const PLACES: usize = 8;
/// The cards' places on the reader (it reads about 896 x 490).
const FIRST_X: f32 = 60.0;
const STEP_X: f32 = 80.0;
const ATTACK_Y: f32 = 250.0;
const DEFENCE_Y: f32 = 450.0;

/// The familiars' jobs, card 1 first: attacker, defender, magician.
const JOBS: &str = "\
    ADAMDDADAADAAADDDDDADAAADADMAADDDDDADADDDADDADMADADADDADDDDAAMMMMAAAAAAAMMMDDAAAMAAAMAAAAM\
    MMMMAMAAMADMMDMAMMMAMMMAMAMMMAMMDMDDDDMADMDMDMDMMMDDMDDMDMMDDDAAAADADADDAADADADDAADADDDDAA\
    MAMAAAMAAMMAMMAAAMMAMMMMAMMMAADDMDDDDDMMDMDMMDMDAADDDDADAAADDDDDADDADDADDDAAMAAAMAAMAMAAAM\
    MMMAMADDAMAMMMMMMDDDADMDMDMDMDMAAADAADMMDAADAADAAMAADDAAADADDAADDAAADAAAAAAAMAAMMMAAAMMAMA\
    AAMAAMAMMMADMDMDDDDMAMMMMDAADAADDAAADDDDDDDADADADDAADAAAAAAMAAAMAMAMMAMMAAAMAMAMMAMMAMMDDM\
    DDMDDDMMDMDAADAMAAMMDDDAAAAAADDAADDAAADAMDAADADDDAAMAAAMAMDAAMAMMAAMAMAMAAAMMMAMMDMMDDDMMM\
    MDMDDDAAADADAADAADDADDDADDDDAADDADAAAAAMMAAAMAAMMAMAMAMMAAMMAAAMAMDDDMDDMADDDDAMDAADMAMAMD";

const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(80);
/// A direction held this long steps by 10.
const FAST: Duration = Duration::from_millis(2000);
/// The mark in a battle, after a press.
const SHOWN: Duration = Duration::from_millis(3000);

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Job {
    Attacker,
    Defender,
    Magician,
    /// The player's own unit: the job of the arms chosen on the way to the battle.
    Any,
}

pub(crate) fn job(number: u32) -> Job {
    match number.checked_sub(1).and_then(|n| JOBS.as_bytes().get(n as usize)) {
        Some(b'D') => Job::Defender,
        Some(b'M') => Job::Magician,
        Some(_) => Job::Attacker,
        None => Job::Any,
    }
}

/// The smash gesture `t` seconds after its press: the card's move up, and whether it is turned.
/// `Any`: the attacker's and the defender's first, then the magician's.
fn gesture(job: Job, t: f32) -> (f32, bool) {
    let shake = |t: f32| if (t / 0.12) as u32 % 2 == 0 { 60.0 } else { 0.0 };
    let push = if t < 0.15 { 60.0 } else { 0.0 };
    match job {
        // pushed again each second held: at rest for 0.75 s in between
        Job::Attacker => (if t % 1.05 < 0.15 { 60.0 } else { 0.0 }, false),
        // turned each 0.7 s: the turn that comes too early starts the 0.5 s at rest
        Job::Defender => (0.0, (t / 0.7) as u32 % 2 == 0),
        Job::Magician => (shake(t), false),
        Job::Any if t < 0.9 => (push, t < 0.8),
        Job::Any => (shake(t - 0.9), false),
    }
}

struct State {
    /// The cards' numbers, 0 at the first place (the player's), else none.
    deck: [u32; PLACES],
    /// The cards on the reader: the deck's, but those of the battle once it took them (the
    /// binder's deck is then for the next one).
    table: [u32; PLACES],
    defence: [bool; PLACES],
    turned: [bool; PLACES],
    chosen: usize,
    held: u32,
    /// The direction held: since when, its next step.
    since: Instant,
    next: Instant,
    /// The smash gesture: its card and its start.
    smash: Option<(usize, Instant)>,
    lights: bool,
    /// The Card Entry screen, and whether it takes the cards now.
    screen: Option<EntryScreen>,
    entry: bool,
    shown_until: Option<Instant>,
    res: Option<Res>,
    crosshair: bool,
}

struct Res {
    device: usize,
    mark: P,
    states: P,
}

unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DRAWN: AtomicBool = AtomicBool::new(false);

/// The cards of a list of numbers, left to right.
fn parse(list: &str) -> [u32; PLACES] {
    let mut deck = [0; PLACES];
    let mut place = 1;
    for n in list.split([',', ' ']).filter_map(|v| v.trim().parse::<u32>().ok()) {
        if (1..=LAST).contains(&n) && place < PLACES && !deck.contains(&n) {
            deck[place] = n;
            place += 1;
        }
    }
    deck
}

fn list(deck: &[u32; PLACES]) -> String {
    deck[1..].iter().filter(|n| **n > 0).map(|n| n.to_string()).collect::<Vec<_>>().join(",")
}

fn file() -> std::path::PathBuf {
    std::path::PathBuf::from(crate::drive::data_dir()).join("cards.txt")
}

/// `cards.txt`: the option's deck when it was written, the deck chosen since. Another deck in
/// the option starts again from it.
fn saved(option: &str, text: &str) -> Option<[u32; PLACES]> {
    let mut lines = text.lines();
    (lines.next()? == option).then(|| parse(lines.next().unwrap_or_default()))
}

fn save(deck: &[u32; PLACES]) {
    let option = list(&parse(&std::env::var("WAL_VERMILION_CARDS").unwrap_or_default()));
    if let Err(e) = std::fs::write(file(), format!("{option}\n{}\n", list(deck))) {
        log!("vermilion: cards.txt: {e}");
    }
}

pub(crate) fn init() {
    let option = parse(&std::env::var("WAL_VERMILION_CARDS").unwrap_or_default());
    let deck = std::fs::read_to_string(file()).ok().and_then(|t| saved(&list(&option), &t)).unwrap_or(option);
    log!("vermilion: familiars on the flat reader: {}", list(&deck));
    let now = Instant::now();
    let crosshair = crosshair::init_chained();
    *STATE.lock().unwrap() = Some(State {
        deck,
        table: deck,
        defence: [false; PLACES],
        turned: [false; PLACES],
        chosen: 0,
        held: 0,
        since: now,
        next: now,
        smash: None,
        lights: false,
        screen: None,
        entry: false,
        shown_until: None,
        res: None,
        crosshair,
    });
    vermilion_binder::init();
    screenshot::set_overlay(draw, reset);
}

/// The deck, and whether the game has taken its cards (a battle: the next deck).
pub(crate) fn deck() -> ([u32; PLACES], bool) {
    STATE.lock().unwrap().as_ref().map_or(([0; PLACES], false), |s| (s.deck, s.in_play()))
}

/// The binder's deck.
pub(crate) fn set_deck(deck: [u32; PLACES]) {
    if let Some(s) = STATE.lock().unwrap().as_mut() {
        s.deck = deck;
        save(&s.deck);
    }
}

impl State {
    fn in_play(&self) -> bool {
        self.lights && !self.entry
    }
}

/// The cards on the reader now (the game reads them each frame).
pub(crate) fn read() -> Vec<Card> {
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return Vec::new() };
    let lights = unsafe { lights() };
    if lights != state.lights {
        state.lights = lights;
        state.screen = if lights { unsafe { entry_screen() } } else { None };
        state.defence = [false; PLACES];
        state.smash = None;
        log!("vermilion: flat reader {}", if state.screen.is_some() { "on, card entry" } else if lights { "on" } else { "off" });
    }
    state.entry = match state.screen.as_ref().map(|s| unsafe { s.taking_cards() }) {
        Some(Some(entry)) => entry,
        Some(None) => {
            state.screen = None;
            false
        }
        None => false,
    };
    update(state, vermilion_binder::game_buttons(), Instant::now());
    cards(state, Instant::now())
}

fn cards(state: &State, now: Instant) -> Vec<Card> {
    let mut out = Vec::new();
    for (i, &number) in state.table.iter().enumerate() {
        if i > 0 && number == 0 {
            continue;
        }
        let mut card = Card {
            code: CODE + number,
            x: FIRST_X + STEP_X * i as f32,
            y: if state.defence[i] { DEFENCE_Y } else { ATTACK_Y },
            angle: 0.0,
        };
        let mut turned = state.turned[i];
        if let Some((_, start)) = state.smash.filter(|s| s.0 == i) {
            let (up, turn) = gesture(job(number), now.duration_since(start).as_secs_f32());
            card.y -= up;
            turned ^= turn;
        }
        card.angle = if turned { 30.0 } else { 0.0 };
        out.push(card);
    }
    out
}

fn update(state: &mut State, buttons: u32, now: Instant) {
    controls(state, buttons, now);
    if !state.in_play() {
        state.table = state.deck;
    }
}

fn controls(state: &mut State, buttons: u32, now: Instant) {
    let held = buttons & (button::UP | button::DOWN | button::LEFT | button::RIGHT | button::B5 | button::B6);
    let pressed = held & !state.held;
    state.held = held;
    if !state.lights {
        return;
    }
    if pressed != 0 {
        state.shown_until = Some(now + SHOWN);
        state.since = now;
        state.next = now + REPEAT_DELAY;
    }
    // the places with a card; on the Card Entry screen the empty ones too
    let there = |state: &State, i: usize| i == 0 || state.entry || state.table[i] > 0;
    let turn = if pressed & button::LEFT != 0 { PLACES - 1 } else if pressed & button::RIGHT != 0 { 1 } else { 0 };
    if turn != 0 {
        state.chosen = (state.chosen + turn) % PLACES;
        while !there(state, state.chosen) {
            state.chosen = (state.chosen + turn) % PLACES;
        }
    }
    let chosen = state.chosen;
    if state.entry {
        let up = held & button::UP != 0;
        if chosen > 0 && held & (button::UP | button::DOWN) != 0 && (pressed & (button::UP | button::DOWN) != 0 || now >= state.next) {
            if pressed == 0 {
                state.next = now + REPEAT;
            }
            let step = if now.duration_since(state.since) >= FAST { 10 } else { 1 };
            state.deck[chosen] = next_card(&state.deck, chosen, up, step);
            save(&state.deck);
        }
        return;
    }
    if !there(state, chosen) {
        state.chosen = 0;
        return;
    }
    if pressed & button::UP != 0 {
        state.defence[chosen] = false;
    } else if pressed & button::DOWN != 0 {
        state.defence[chosen] = true;
    }
    if pressed & button::B6 != 0 {
        state.defence = [!state.defence[chosen]; PLACES];
    }
    if pressed & button::B5 != 0 {
        // only the attack zone has smashes
        state.defence[chosen] = false;
        state.smash = Some((chosen, now));
    } else if let Some((i, start)) = state.smash {
        // a short press does the whole first gesture
        let t = now.duration_since(start).as_secs_f32();
        let whole = match job(state.table[i]) {
            Job::Attacker => 0.2,
            Job::Defender => 0.8,
            Job::Magician => 1.6,
            Job::Any => 2.4,
        };
        if held & button::B5 == 0 && t >= whole {
            // the card stays as it was turned
            state.turned[i] ^= gesture(job(state.table[i]), t).1;
            state.smash = None;
        }
    }
}

/// The card after `deck[place]` (before it: `up` false), those of the other places skipped; 0:
/// no card.
fn next_card(deck: &[u32; PLACES], place: usize, up: bool, step: u32) -> u32 {
    let count = LAST + 1;
    let step = if up { step } else { count - step };
    let mut n = (deck[place] + step) % count;
    while n > 0 && deck.iter().enumerate().any(|(i, d)| i != place && *d == n) {
        n = (n + if up { 1 } else { count - 1 }) % count;
    }
    n
}

// ── the engine ───────────────────────────────────────────────────────────────────────────

/// The game's address `va` (its preferred base 0x400000), when it is the known build.
fn at(va: usize) -> Option<usize> {
    static BASE: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    BASE.get_or_init(|| {
        let base = iat::game_module() as usize;
        // GetCardInfo's `cmp eax, 20000`
        let known = unsafe { exe_size(base) } > 0x1a0_0000 && unsafe { std::ptr::read_unaligned((base + 0xE8_A7C4) as *const [u8; 5]) } == [0x3D, 0x20, 0x4E, 0, 0];
        if !known {
            log!("vermilion: another build of the game: no cards chosen on its Card Entry screen");
        }
        known.then_some(base)
    })
    .map(|base| base + va - 0x40_0000)
}

unsafe fn exe_size(base: usize) -> usize {
    unsafe {
        let pe = base + *((base + 0x3C) as *const u32) as usize;
        *((pe + 0x50) as *const u32) as usize
    }
}

/// The reader's infrared lights are on: eight of the FastIO's PWM outputs (the others are the
/// field's lights, always lit). Unknown build: always.
unsafe fn lights() -> bool {
    at(0x1E0_3094).is_none_or(|p| {
        let outputs = unsafe { std::ptr::read_volatile(p as *const [u8; 12]) };
        [0, 1, 2, 3, 5, 7, 9, 11].iter().any(|&i| outputs[i] != 0)
    })
}

/// The engine's array at `va` (`TArray` of addresses).
unsafe fn array(va: usize) -> &'static [usize] {
    match at(va) {
        Some(p) => unsafe { std::slice::from_raw_parts(*(p as *const *const usize), *((p + 4) as *const u32) as usize) },
        None => &[],
    }
}

/// `UObject::GObjObjects`, `FName::Names`.
const OBJECTS: usize = 0x1DC_08A8;
const NAMES: usize = 0x1D7_CB90;
/// An object's place in `GObjObjects`, name, class; a property's place in its objects.
const INDEX: usize = 0x20;
const NAME: usize = 0x2C;
const CLASS: usize = 0x34;
const OFFSET: usize = 0x60;

unsafe fn field(object: usize, at: usize) -> usize {
    unsafe { *((object + at) as *const usize) }
}

/// Whether `object`'s name starts with `name` (its text at 0x10 of its entry of the names; the
/// end of the text in `name`: that name only).
unsafe fn named(object: usize, name: &[u8]) -> bool {
    let entry = unsafe { array(NAMES) }.get(unsafe { field(object, NAME) }).copied().unwrap_or(0);
    entry != 0 && name.iter().enumerate().all(|(i, c)| unsafe { *((entry + 0x10 + i) as *const u8) } == *c)
}

/// The game's Card Entry screen (`HellGFxOutSide_CardEntry`): the object, its class, its
/// `CardEntryState`'s place.
struct EntryScreen {
    object: usize,
    index: usize,
    class: usize,
    state: usize,
}

/// `CardEntryState_Entry`: the cards are taken from the reader.
const STATE_ENTRY: u8 = 2;

unsafe fn entry_screen() -> Option<EntryScreen> {
    unsafe {
        let objects = array(OBJECTS);
        let live = || objects.iter().copied().filter(|o| *o != 0);
        let class = live().find(|&o| named(o, b"HellGFxOutSide_CardEntry\0") && named(field(o, CLASS), b"Class\0"))?;
        let state = live().find(|&o| named(o, b"CardEntryState\0") && named(field(o, CLASS), b"ByteProperty\0"))?;
        // (the class's default object: Default__...)
        let object = live().find(|&o| field(o, CLASS) == class && !named(o, b"Default__"))?;
        Some(EntryScreen { object, index: field(object, INDEX), class, state: field(state, OFFSET) })
    }
}

impl EntryScreen {
    /// Whether it takes the cards now; none: the engine freed it.
    unsafe fn taking_cards(&self) -> Option<bool> {
        unsafe {
            let alive = array(OBJECTS).get(self.index) == Some(&self.object) && field(self.object, CLASS) == self.class;
            alive.then(|| *((self.object + self.state) as *const u8) == STATE_ENTRY)
        }
    }
}

// ── the mark ─────────────────────────────────────────────────────────────────────────────

/// An arrow head pointing up, white with a dark edge.
fn mark() -> Image {
    const W: i32 = 64;
    let mut bgra = vec![0u8; (W * W * 4) as usize];
    for y in 0..W {
        for x in 0..W {
            // the distance to the triangle's slopes and base
            let side = (y as f32 - 4.0) * 0.45 - ((x as f32 - 31.5).abs() * 0.9);
            let d = side.min(56.0 - y as f32);
            let (v, a) = if d > 4.0 { (0xFF, 0xFF) } else if d > 0.0 { (0x18, 0xFF) } else { (0, 0) };
            let i = ((y * W + x) * 4) as usize;
            bgra[i..i + 4].copy_from_slice(&[v, v, v, a]);
        }
    }
    Image { w: W as u32, h: W as u32, bgra }
}

/// The mark's place on the 1920x1080 picture (its top, centre): under the card's picture on the
/// Card Entry screen, under its icon in a battle.
fn mark_place(state: &State) -> (f32, f32) {
    if state.entry {
        return (165.0 + 0.94 * STEP_X * state.chosen as f32, 411.0 + 0.94 * (ATTACK_Y - 100.0) + 56.0);
    }
    let icon = (1..=state.chosen).filter(|&i| state.table[i] > 0).count();
    (534.0 + 104.0 * icon as f32, 988.0)
}

unsafe fn reset(dev: P) {
    unsafe { vermilion_binder::reset() };
    if STATE.lock().unwrap().as_ref().is_some_and(|s| s.crosshair) {
        unsafe { crosshair::reset_d3d9(dev) };
    }
    if let Some(res) = STATE.lock().unwrap().as_mut().and_then(|s| s.res.take()) {
        unsafe {
            release(res.mark);
            release(res.states);
        }
    }
}

/// Whether the game has drawn its first frame.
pub(crate) fn drawn() -> bool {
    DRAWN.load(Ordering::Relaxed)
}

unsafe fn draw(dev: P, window: P) -> Option<P> {
    DRAWN.store(true, Ordering::Relaxed);
    // (the pointer over it)
    unsafe { vermilion_binder::draw(dev) };
    if STATE.lock().unwrap().as_ref().is_some_and(|s| s.crosshair) {
        unsafe { crosshair::draw_d3d9(dev, window) };
    }
    let mut guard = STATE.lock().unwrap();
    let state = guard.as_mut()?;
    if vermilion_binder::open() || !state.lights || !(state.entry || state.shown_until.is_some_and(|t| Instant::now() < t)) {
        return None;
    }
    unsafe {
        if lost(dev) || state.res.as_ref().is_some_and(|r| r.device != dev as usize) {
            drop(guard);
            reset(dev);
            return None;
        }
        if state.res.is_none() {
            let states = state_block(dev);
            if states.is_null() {
                return None;
            }
            state.res = Some(Res { device: dev as usize, mark: texture(dev, &mark()), states });
        }
        let (x, y) = mark_place(state);
        let res = state.res.as_ref().unwrap();
        if !res.mark.is_null() {
            draw_over(dev, res.states, |w, h| {
                let (sx, sy) = (w as f32 / 1920.0, h as f32 / 1080.0);
                quad(dev, res.mark, ((x - 20.0) * sx, y * sy, 40.0 * sx, 40.0 * sy));
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(deck: &str, entry: bool) -> State {
        let now = Instant::now();
        State {
            deck: parse(deck),
            table: parse(deck),
            defence: [false; PLACES],
            turned: [false; PLACES],
            chosen: 0,
            held: 0,
            since: now,
            next: now,
            smash: None,
            lights: true,
            screen: None,
            entry,
            shown_until: None,
            res: None,
            crosshair: false,
        }
    }

    #[test]
    fn decks() {
        assert_eq!(JOBS.len(), LAST as usize);
        assert_eq!(parse("5, 9 5,0,700,630"), [0, 5, 9, 630, 0, 0, 0, 0]);
        assert_eq!(parse("1,2,3,4,5,6,7,8"), [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(saved("1,2", "1,2\n7,8\n"), Some(parse("7,8")));
        assert_eq!(saved("1,3", "1,2\n7,8\n"), None);
        let deck = parse("1,2,630");
        assert_eq!(next_card(&deck, 1, true, 1), 3);
        assert_eq!(next_card(&deck, 1, false, 1), 0);
        // from no card down: the last, 630 on the reader already
        assert_eq!(next_card(&deck, 4, false, 1), 629);
    }

    #[test]
    fn card_entry() {
        let mut s = state("5", true);
        let t = Instant::now();
        update(&mut s, button::RIGHT, t);
        update(&mut s, button::UP, t);
        assert_eq!(s.chosen, 1);
        assert_eq!(s.deck[1], 6);
        // held: no step before the delay
        update(&mut s, button::UP, t + REPEAT_DELAY / 2);
        assert_eq!(s.deck[1], 6);
        update(&mut s, button::UP, t + REPEAT_DELAY);
        assert_eq!(s.deck[1], 7);
    }

    #[test]
    fn zones() {
        let mut s = state("5,9", false);
        let t = Instant::now();
        update(&mut s, button::LEFT, t);
        assert_eq!(s.chosen, 2);
        update(&mut s, button::DOWN, t);
        assert_eq!(cards(&s, t).iter().map(|c| c.y).collect::<Vec<_>>(), [ATTACK_Y, ATTACK_Y, DEFENCE_Y]);
        update(&mut s, button::B6, t);
        assert!(cards(&s, t).iter().all(|c| c.y == ATTACK_Y));
    }

    /// The jobs' checks of the game's scripts, 60 frames a second, the card at rest before.
    fn smashes(job: Job, played: Job, rest: f32) -> bool {
        // still, waiting, moved away, ready
        let (mut step, mut time, mut wait) = (0, 0.0f32, 0.0f32);
        let (mut at, mut frame) = ((0.0f32, false), 0);
        loop {
            let t = frame as f32 / 60.0 - rest;
            let now = if t < 0.0 { (0.0, false) } else { gesture(played, t) };
            let (moved, turned) = ((now.0 - at.0).abs(), now.1 != at.1);
            time += 1.0 / 60.0;
            wait += 1.0 / 60.0;
            // the script's ResetAction
            macro_rules! reset {
                ($s:expr) => {{
                    (step, time, wait, at) = ($s, 0.0, 0.0, now);
                }};
            }
            match (job, step) {
                (Job::Attacker, 0) if moved > 0.0 => reset!(0),
                (Job::Attacker, 0) if time >= 0.75 => (step, time) = (1, 0.0),
                (Job::Attacker, 1) if moved > 40.0 => (step, time) = (2, 0.0),
                (Job::Attacker, 2) if moved < 30.0 => return true,
                (Job::Defender, 0) if moved > 10.0 || turned => reset!(0),
                (Job::Defender, 0) if time >= 0.5 => reset!(1),
                (Job::Defender, 1) if turned => return true,
                (Job::Defender, 1) if time >= 1.5 => reset!(0),
                (Job::Magician, 0) if wait >= 0.5 => reset!(0),
                (Job::Magician, 0) => {
                    if moved > 20.0 {
                        (at, wait) = (now, 0.0);
                    }
                    if time >= 1.25 {
                        return true;
                    }
                }
                _ => {}
            }
            frame += 1;
            if t > 2.4 {
                return false;
            }
        }
    }

    #[test]
    fn gestures() {
        for rest in [0.8, 0.9, 1.3, 2.0, 2.1, 2.4, 5.0] {
            for job in [Job::Attacker, Job::Defender, Job::Magician] {
                assert!(smashes(job, job, rest), "{} after {rest} s", job as u32);
                assert!(smashes(job, Job::Any, rest), "the player as {} after {rest} s", job as u32);
            }
        }
    }
}
