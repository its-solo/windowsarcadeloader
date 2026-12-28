//! Monster Eye 5D: the stage select's picture (`monstereye_hud.rs`), after the cabinet's: the
//! stages' photos lie tilted on a dark table beside the travellers' tickets. The card under a gun
//! grows, glows and shows its stage's three photos in turn (1.5 s each) while the others darken; a
//! cleared stage has its boss's red stamp; the card shot fills the picture.
//!
//! The photos are the game folder's `select/` (its own are in the lost files): `table.jpg`
//! (1920x1080, with the title and the tickets), `letter.jpg`, `<card>1..3.jpg` and
//! `stamp-<card>.png` (the whole card's size). A missing one is drawn plain.

use super::*;
use wal_payload_common::card_ui::{Picture, load_jpeg, load_png};
use wal_payload_common::d3d9_quads::quad_corners;

/// A stage's card (1920x1080 design, centred on the picture).
pub(super) struct Card {
    pub stage: i32,
    name: &'static str,
    /// The stage's boss, on its stamp once cleared.
    boss: &'static str,
    /// Its pictures' name in `select/`.
    file: &'static str,
    /// Its centre and its tilt (degrees, clockwise).
    at: [f32; 3],
    /// When it slides in (seconds).
    enters: f32,
    /// Its colours (top, bottom) without its photos.
    tint: (u32, u32),
}

pub(super) const CARDS: [Card; 5] = [
    Card { stage: 2, name: "OCEAN PARK", boss: "MYCTOPHIDAE", file: "ocean", at: [397.0, 411.0, -3.3], enters: 0.0, tint: (0xFF3AA8D8, 0xFF0B2E52) },
    Card { stage: 4, name: "FOREST TRAIN", boss: "LUCANIDAE", file: "forest", at: [961.0, 397.0, 0.0], enters: 0.3, tint: (0xFF7FA860, 0xFF1F2E16) },
    // the last stage: a sealed letter until the four others are cleared, then its card
    Card { stage: 6, name: "ADAM CITY", boss: "", file: "adam", at: [1528.0, 404.0, 5.5], enters: 0.5, tint: (0xFF9AA4B0, 0xFF3A3228) },
    Card { stage: 1, name: "CHINATOWN", boss: "SCORPION", file: "china", at: [654.0, 756.0, 2.8], enters: 0.15, tint: (0xFFD0584A, 0xFF3E120E) },
    Card { stage: 5, name: "CENTRAL STATION", boss: "RAFFLESIA", file: "station", at: [1240.0, 776.0, -3.1], enters: 0.4, tint: (0xFFC8BCA8, 0xFF3A342C) },
];

/// A card's size, the letter's, and the margin round both in their textures (the glow).
const CARD: (f32, f32) = (533.0, 345.0);
const LETTER: (f32, f32) = (556.0, 356.0);
const MARGIN: f32 = 46.0;
/// The photo in its card (left, top, right, bottom).
const PHOTO: [f32; 4] = [6.0, 8.5, 523.5, 296.5];
/// The aimed card's size, each photo's time on it, a card's way in, the shot card's growth.
const AIMED: f32 = 1.12;
const PHOTO_TIME: f32 = 1.5;
const ENTER_TIME: f32 = 0.25;
pub(super) const CHOSEN_TIME: f32 = 0.6;

/// The card at a place of the picture (fractions from its top left).
pub(super) fn card_at((fx, fy): (f32, f32)) -> Option<usize> {
    // the layout is the same at any size: a 16:9 picture's 1920x1080 at scale 1
    let (w, h) = screenshot_size();
    let (s, ox, oy) = select_layout(w, h);
    let (x, y) = ((fx * w - ox) / s, (fy * h - oy) / s);
    CARDS.iter().rposition(|c| {
        let (sin, cos) = c.at[2].to_radians().sin_cos();
        let (dx, dy) = (x - c.at[0], y - c.at[1]);
        (dx * cos + dy * sin).abs() <= CARD.0 / 2.0 && (dy * cos - dx * sin).abs() <= CARD.1 / 2.0
    })
}

/// What a card's texture shows.
#[derive(Clone, PartialEq)]
struct Face {
    /// 0 the sealed letter, else the photo's number.
    photo: u8,
    played: bool,
    glow: bool,
    /// Its brightness, in %.
    light: u8,
    /// Pixels per 1000 design units.
    scale: u32,
}

#[derive(Default)]
pub(super) struct Res {
    table: Part<(u32, u32)>,
    cards: [Part<Face>; 5],
    recommended: Part<u32>,
    shoot: Part<u32>,
    time: Part<(i32, u32)>,
}

impl Res {
    pub(super) unsafe fn release(&mut self) {
        unsafe {
            release_part(&mut self.table);
            for part in &mut self.cards {
                release_part(part);
            }
            release_part(&mut self.recommended);
            release_part(&mut self.shoot);
            release_part(&mut self.time);
        }
    }
}

/// The screen's movements: when it appeared and was drawn last, each card's size, the card under
/// a gun and since when.
struct Moves {
    since: Instant,
    last: Instant,
    size: [f32; 5],
    aimed: [Option<Instant>; 5],
}

static MOVES: Mutex<Option<Moves>> = Mutex::new(None);
/// The card shot and when.
static CHOSEN: Mutex<Option<(usize, Instant)>> = Mutex::new(None);

pub(super) fn chosen(card: usize) {
    *CHOSEN.lock().unwrap() = Some((card, Instant::now()));
}

/// The card shot, while it grows (its share of the way).
pub(super) fn growing() -> Option<(usize, f32)> {
    let (card, at) = (*CHOSEN.lock().unwrap())?;
    let t = at.elapsed().as_secs_f32() / CHOSEN_TIME;
    (t < 1.0).then_some((card, t))
}

struct Pictures {
    table: Option<Picture>,
    letter: Option<Picture>,
    photos: Vec<[Option<Picture>; 3]>,
    stamps: Vec<Option<Picture>>,
}

fn pictures() -> &'static Pictures {
    static PICTURES: OnceLock<Pictures> = OnceLock::new();
    PICTURES.get_or_init(|| {
        let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("select"))).unwrap_or_default();
        let read = |name: String| std::fs::read(dir.join(name)).ok();
        let p = Pictures {
            table: read("table.jpg".into()).and_then(|b| load_jpeg(&b, 1920, 1080)),
            letter: read("letter.jpg".into()).and_then(|b| load_jpeg(&b, 640, 409)),
            photos: CARDS.iter().map(|c| [1, 2, 3].map(|n| read(format!("{}{n}.jpg", c.file)).and_then(|b| load_jpeg(&b, 640, 356)))).collect(),
            stamps: CARDS.iter().map(|c| read(format!("stamp-{}.png", c.file)).and_then(|b| load_png(&b, 804, 519))).collect(),
        };
        let photos = p.photos.iter().flatten().filter(|p| p.is_some()).count();
        log!("monstereye: stage select: {photos} of 15 photos, {} of 4 stamps in {}", p.stamps.iter().flatten().count(), dir.display());
        p
    })
}

/// `c` darkened to `light`.
fn darker(c: u32, light: f32) -> u32 {
    let ch = |s: u32| ((((c >> s) & 0xFF) as f32 * light).round().clamp(0.0, 255.0) as u32) << s;
    (c & 0xFF00_0000) | ch(16) | ch(8) | ch(0)
}

/// `p` over `x0, y0, x1, y1`, each pixel the mean of four places in it (linear), darkened to
/// `light`.
fn stretch(c: &mut Canvas, p: &Picture, [x0, y0, x1, y1]: [f32; 4], light: f32) {
    let at = |x: i32, y: i32, ch: usize| {
        let (x, y) = (x.clamp(0, p.w as i32 - 1) as usize, y.clamp(0, p.h as i32 - 1) as usize);
        p.bgra[(y * p.w as usize + x) * 4 + ch] as f32
    };
    let (sx, sy) = (p.w as f32 / (x1 - x0), p.h as f32 / (y1 - y0));
    c.rect(x0, y0, x1, y1, |px, py| {
        // colours weighted by their alpha
        let mut sum = [0.0f32; 4];
        for (dx, dy) in [(-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)] {
            let (u, v) = ((px + dx - x0) * sx - 0.5, (py + dy - y0) * sy - 0.5);
            let (fu, fv) = (u - u.floor(), v - v.floor());
            let (iu, iv) = (u.floor() as i32, v.floor() as i32);
            for (ox, oy, weight) in [(0, 0, (1.0 - fu) * (1.0 - fv)), (1, 0, fu * (1.0 - fv)), (0, 1, (1.0 - fu) * fv), (1, 1, fu * fv)] {
                let a = at(iu + ox, iv + oy, 3) * weight;
                for (ch, s) in sum.iter_mut().take(3).enumerate() {
                    *s += at(iu + ox, iv + oy, ch) * a;
                }
                sum[3] += a;
            }
        }
        if sum[3] <= 0.0 {
            return 0;
        }
        let ch = |i: usize| (sum[i] / sum[3] * light).round().clamp(0.0, 255.0) as u32;
        ((sum[3] / 4.0).round().min(255.0) as u32) << 24 | ch(2) << 16 | ch(1) << 8 | ch(0)
    });
}

/// A card's texture: its shadow or glow, the white print, the photo, the name, the stamp.
fn draw_card(k: usize, face: &Face) -> Canvas {
    let card = &CARDS[k];
    let s = face.scale as f32 / 1000.0;
    let (cw, ch) = if face.photo == 0 { LETTER } else { CARD };
    let mut c = Canvas::new(((cw + 2.0 * MARGIN) * s).ceil() as i32, ((ch + 2.0 * MARGIN) * s).ceil() as i32);
    let (x0, y0, x1, y1) = (MARGIN * s, MARGIN * s, (MARGIN + cw) * s, (MARGIN + ch) * s);
    // round the card: the aimed one's blue glow, else its shadow on the table
    let (w, h) = (c.w as f32, c.h as f32);
    let (colour, reach, shift) = if face.glow { (0xFF38A8FF, MARGIN, 0.0) } else { (0xB0000000, 14.0, 5.0) };
    c.rect(0.0, 0.0, w, h, |px, py| {
        let (px, py) = (px - shift * s, py - shift * s);
        let (dx, dy) = ((x0 - px).max(px - x1).max(0.0), (y0 - py).max(py - y1).max(0.0));
        let d = (dx * dx + dy * dy).sqrt() / (reach * s);
        fade(colour, (1.0 - d).clamp(0.0, 1.0).powf(1.6))
    });
    let light = face.light as f32 / 100.0;
    let f = fonts();
    if face.photo == 0 {
        match &pictures().letter {
            Some(p) => stretch(&mut c, p, [x0, y0, x1, y1], light),
            None => {
                c.rect(x0, y0, x1, y1, |_, _| darker(0xFFE0E2E0, light));
                let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                c.line((x0, y0), (cx, cy), 2.0 * s, 0x60807870);
                c.line((x1, y0), (cx, cy), 2.0 * s, 0x60807870);
                c.disc(cx, cy, 62.0 * s, |_, _| darker(0xFFC02020, light));
                let size = 60.0 * s;
                let hw = Canvas::measure(&f.serif, "H", size);
                c.text(&f.serif, cx - hw / 2.0, cy + 20.0 * s, size, "H", |_, _| darker(0xFFE05050, light), None);
            }
        }
        return c;
    }
    c.rect(x0, y0, x1, y1, |_, py| darker(mix(0xFFF4F6FA, 0xFFE2E6EE, (py - y0) / (y1 - y0)), light));
    let [l, t, r, b] = PHOTO.map(|v| (MARGIN + v) * s);
    // a cleared stage's photo is darker than its print
    let photo_light = if face.played { light.powf(1.8) } else { light };
    let photos = &pictures().photos[k];
    match photos[face.photo as usize - 1].as_ref().or(photos[0].as_ref()) {
        Some(p) => stretch(&mut c, p, [l, t, r, b], photo_light),
        None => c.rect(l, t, r, b, |_, py| darker(mix(card.tint.0, card.tint.1, (py - t) / (b - t)), photo_light)),
    }
    let size = 40.0 * s;
    let nw = Canvas::measure(&f.serif, card.name, size);
    c.text(&f.serif, x1 - nw - 14.0 * s, y1 - 11.0 * s, size, card.name, |_, _| 0xFF181C28, Some((0x90181C28, 0.6 * s)));
    if face.played && !card.boss.is_empty() {
        let light = (light * 1.5).min(1.0);
        match &pictures().stamps[k] {
            Some(p) => stretch(&mut c, p, [x0, y0, x1, y1], light),
            None => {
                let (cx, cy, r) = ((x0 + x1) / 2.0, (t + b) / 2.0, 118.0 * s);
                let red = darker(0xFFB41818, light);
                c.ring(cx, cy, r, 8.0 * s, red);
                c.ring(cx, cy, r - 14.0 * s, 4.0 * s, red);
                let size = 40.0 * s;
                let bw = Canvas::measure(&f.serif, card.boss, size) + 30.0 * s;
                c.rect(cx - bw / 2.0, cy + 34.0 * s, cx + bw / 2.0, cy + 82.0 * s, |_, _| red);
                c.text(&f.serif, cx - bw / 2.0 + 15.0 * s, cy + 71.0 * s, size, card.boss, |_, _| darker(0xFFF0E6DC, light), None);
            }
        }
    }
    c
}

/// The table under the cards, to the picture's edges.
fn draw_table(w: f32, h: f32) -> Canvas {
    let mut c = Canvas::new(w as i32, h as i32);
    let (s, ox, oy) = select_layout(w, h);
    c.rect(0.0, 0.0, w, h, |_, _| 0xFF14100F);
    if let Some(p) = &pictures().table {
        stretch(&mut c, p, [ox, oy, ox + 1920.0 * s, oy + 1080.0 * s], 1.0);
        return c;
    }
    let f = fonts();
    let (title, size) = ("SELECT STAGE", 96.0 * s);
    let tw = Canvas::measure(&f.serif, title, size);
    c.text(&f.serif, ox + 955.0 * s - tw / 2.0, oy + 102.0 * s, size, title, |_, py| {
        let t = (py - oy - 32.0 * s) / (70.0 * s);
        if t < 0.5 { mix(0xFFFFF2D0, 0xFFD8A860, t * 2.0) } else { mix(0xFFD8A860, 0xFF8A5A28, (t - 0.5) * 2.0) }
    }, Some((0xFF2A1408, 3.0 * s)));
    c
}

/// A line of text on its own (`size` px high, the gradient `top` to `bottom`): stretched to the
/// cabinet's wide letters when drawn.
fn draw_line(text: &str, size: f32, (top, bottom): (u32, u32), outline: (u32, f32)) -> Canvas {
    let f = fonts();
    let (pad, base) = (outline.1.ceil() + 1.0, size * 0.74);
    let mut c = Canvas::new((Canvas::measure(&f.bold, text, size) + 2.0 * pad).ceil() as i32, (size * 0.78 + 2.0 * pad).ceil() as i32);
    c.text(&f.bold, pad, pad + base, size, text, |_, py| mix(top, bottom, (py - pad) / base), Some(outline));
    c
}

/// A `size` texture centred on `at`, tilted (degrees).
unsafe fn tilted(dev: P, tex: P, at: (f32, f32), size: (f32, f32), degrees: f32) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let corner = |x: f32, y: f32| {
        let (x, y) = (x * size.0 / 2.0, y * size.1 / 2.0);
        (at.0 + x * cos - y * sin, at.1 + x * sin + y * cos)
    };
    if !tex.is_null() {
        unsafe { quad_corners(dev, tex, [corner(-1.0, -1.0), corner(1.0, -1.0), corner(-1.0, 1.0), corner(1.0, 1.0)]) };
    }
}

/// The stage select over the whole picture; without `select`, the shot card still growing.
pub(super) unsafe fn paint(dev: P, res: &mut Res, select: Option<&Select>, w: f32, h: f32) {
    let (s, ox, oy) = select_layout(w, h);
    let place = |x: f32, y: f32| (ox + x * s, oy + y * s);
    let px = (s * 1000.0) as u32;
    let growing = growing();
    let Some(select) = select else {
        *MOVES.lock().unwrap() = None;
        let Some((k, t)) = growing else { return };
        let face = Face { photo: 1, played: false, glow: false, light: 100, scale: (px as f32 * 2.0) as u32 };
        unsafe {
            quad(dev, refresh(dev, &mut res.table, &(w as u32, h as u32), || draw_table(w, h)), (0.0, 0.0, w, h));
            let tex = refresh(dev, &mut res.cards[k], &face, || draw_card(k, &face));
            let [x, y, tilt] = CARDS[k].at;
            let (t, size) = (t * t, AIMED + t * t * 3.0);
            tilted(dev, tex, place(x + (960.0 - x) * t, y + (600.0 - y) * t), ((CARD.0 + 2.0 * MARGIN) * s * size, (CARD.1 + 2.0 * MARGIN) * s * size), tilt * (1.0 - t));
        }
        return;
    };
    let mut guard = MOVES.lock().unwrap();
    let moves = guard.get_or_insert_with(|| Moves { since: Instant::now(), last: Instant::now(), size: [1.0; 5], aimed: [None; 5] });
    let step = moves.last.elapsed().as_secs_f32();
    moves.last = Instant::now();
    let shown = moves.since.elapsed().as_secs_f32();
    let open = |k: usize| select.open.contains(&CARDS[k].stage);
    let aimed = |k: usize| open(k) && select.hover.contains(&Some(k));
    let any = (0..CARDS.len()).any(aimed);
    unsafe {
        let table = refresh(dev, &mut res.table, &(w as u32, h as u32), || draw_table(w, h));
        if !table.is_null() {
            quad(dev, table, (0.0, 0.0, w, h));
        }
        // the aimed cards over the others
        let mut order: Vec<usize> = (0..CARDS.len()).collect();
        order.sort_by_key(|&k| aimed(k));
        for k in order {
            let card = &CARDS[k];
            let on = aimed(k);
            let since = if on { *moves.aimed[k].get_or_insert_with(Instant::now) } else { Instant::now() };
            if !on {
                moves.aimed[k] = None;
            }
            let goal = if on { AIMED } else { 1.0 };
            moves.size[k] += (goal - moves.size[k]) * (step * 14.0).min(1.0);
            let played = select.played.contains(&card.stage);
            let photo = if card.stage == 6 && !open(k) && !played { 0 } else { 1 + (since.elapsed().as_secs_f32() / PHOTO_TIME) as u8 % 3 };
            let light = match (on, open(k) || photo == 0, any) {
                (true, ..) => 100,
                (_, true, false) => 94,
                (_, true, true) => 66,
                (_, false, false) => 66,
                (_, false, true) => 38,
            };
            let face = Face { photo, played: played && !on, glow: on, light, scale: (px as f32 * AIMED) as u32 };
            let tex = refresh(dev, &mut res.cards[k], &face, || draw_card(k, &face));
            // it slides in from below
            let t = ((shown - card.enters) / ENTER_TIME).clamp(0.0, 1.0);
            let below = (1.0 - t) * (1.0 - t) * 1000.0;
            let (cw, ch) = if photo == 0 { LETTER } else { CARD };
            let size = s * moves.size[k];
            if t > 0.0 {
                tilted(dev, tex, place(card.at[0], card.at[1] + below), ((cw + 2.0 * MARGIN) * size, (ch + 2.0 * MARGIN) * size), card.at[2]);
            }
            if card.stage == 2 && open(k) && !played && t >= 1.0 {
                let tex = refresh(dev, &mut res.recommended, &px, || draw_line("RECOMMENDED", 62.0 * s, (0xFFFFF27A, 0xFFF0A020), (0xFF3A1A04, 3.0 * s)));
                tilted(dev, tex, place(262.0, 250.0), (400.0 * s, 56.0 * s), -11.5);
            }
        }
        let tex = refresh(dev, &mut res.shoot, &px, || draw_line("Shoot to select", 56.0 * s, (0xFFFFFFFF, 0xFFD8DCEC), (0xFF101018, 3.0 * s)));
        tilted(dev, tex, place(956.0, 165.0), (482.0 * s, 52.0 * s), 0.0);
        if select.time >= 0 && shown > 1.0 {
            let tex = refresh(dev, &mut res.time, &(select.time, px), || draw_line(&format!("{:02}", select.time), 205.0 * s, (0xFFFFDC50, 0xFFE88A18), (0xFF6A3A08, 3.0 * s)));
            tilted(dev, tex, place(1548.0, 104.0), (330.0 * s, 166.0 * s), 0.0);
        }
    }
}
