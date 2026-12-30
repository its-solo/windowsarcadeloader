//! Figureheads Ace's API server: the answers and the players' saves
//! (`<D: data>\figureheads\<card id>.json`, one JSON document in the shapes the game reads).
//!
//! A card never seen is registered with the name of the launcher's card
//! (`WAL_NESICA_PLAYER_NAME`, default PLAYER) and the game's own starter garage (its blueprint
//! presets ASSAULT_0/1 and SUPPORT_0/1). The original server's shop, prices and prizes were
//! never in the game's data; here:
//!
//! * each game played gives production materials and sometimes a weapon or an armor, and
//!   experience to the squad's figureheads (a skill point a level);
//! * the shop sells every weapon, armor and figurehead of the game's master data for the
//!   materials of their kind, more for the rarer ones; what is sold back gives some of them;
//! * a play bonus once a day; no class-up mission, no event.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use wal_payload_common::json::Json;
use wal_payload_common::log;

use crate::figureheads_tables::{ARMORS, FIGUREHEADS, MELEES, SPECIALS, WEAPONS};

type Form<'a> = &'a [(String, String)];

const RES_OK: i64 = 0;
const RES_ERROR: i64 = -1;

/// One request at a time (the players' files).
static LOCK: Mutex<()> = Mutex::new(());

/// The first figureheads offered: ハインラインＣ, メーヴＣ (the game's FirstPresentFHs).
const FIRST_FIGUREHEADS: [u16; 2] = [51, 50];
/// Experience of a level, of a game played; the last level.
const LEVEL_EXP: i64 = 1000;
const GAME_EXP: i64 = 400;
const MAX_LEVEL: i64 = 50;
/// The game opens five boxes at most.
const BOXES: usize = 5;

// production materials (AR_PRODUCTION_MATERIAL)
const ARMOR_CORES: [u16; 3] = [2, 1, 0]; // light, middle, heavy
const MELEE_CORE: u16 = 13;
const SPECIAL_CORE: u16 = 14;
const FIGUREHEAD_CORE: u16 = 15;
/// Carbon, steel, titanium: for bronze, silver, gold.
const METALS: [u16; 3] = [28, 31, 34];

/// The core of a weapon type.
fn weapon_core(kind: u8) -> u16 {
    match kind {
        1..=8 => kind as u16 + 2,
        10 => 11,
        _ => 12,
    }
}

// ── items ────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Weapon(u8, u16),
    Melee(u16),
    Special(u8, u16),
    Armor { weight: u8, part: u8, no: u16 },
    Figurehead(u16),
    Material(u16, i64),
}

impl Item {
    /// The equipment sold, its shop id 1, 2...
    fn all() -> impl Iterator<Item = (Item, u8, &'static str)> {
        let weapons = WEAPONS.iter().map(|&(t, n, r, name)| (Item::Weapon(t, n), r, name));
        let melees = MELEES.iter().map(|&(n, r, name)| (Item::Melee(n), r, name));
        let specials = SPECIALS.iter().map(|&(t, n, r, name)| (Item::Special(t, n), r, name));
        let armors = ARMORS.iter().map(|&(weight, part, no, r, name)| (Item::Armor { weight, part, no }, r, name));
        let figureheads = FIGUREHEADS.iter().map(|&(n, _, name)| (Item::Figurehead(n), 2, name));
        weapons.chain(melees).chain(specials).chain(armors).chain(figureheads)
    }

    /// Its rarity and name.
    fn info(self) -> (u8, &'static str) {
        match self {
            Item::Material(no, _) => (0, material_name(no)),
            _ => Item::all().find(|(i, ..)| *i == self).map_or((0, ""), |(_, r, name)| (r, name)),
        }
    }

    fn core(self) -> u16 {
        match self {
            Item::Weapon(kind, _) => weapon_core(kind),
            Item::Melee(_) => MELEE_CORE,
            Item::Special(..) => SPECIAL_CORE,
            Item::Armor { weight, .. } => ARMOR_CORES[weight.min(2) as usize],
            Item::Figurehead(_) => FIGUREHEAD_CORE,
            Item::Material(no, _) => no,
        }
    }

    /// Its price in materials.
    fn price(self) -> [(u16, i64); 2] {
        let rarity = self.info().0.min(2) as usize;
        [(self.core(), [2, 4, 8][rarity]), (METALS[rarity], [5, 8, 12][rarity])]
    }

    /// What it gives when sold back.
    fn exchange(self) -> [(u16, i64); 2] {
        self.price().map(|(m, n)| (m, (n / 3).max(1)))
    }

    /// Its type and numbers in the shop, the prizes and the results.
    fn describe(self) -> Json {
        let j = Json::obj().with("name", self.info().1);
        match self {
            Item::Weapon(t, n) => j.with("type", "WEAPON").with("weapon_type", t as i64).with("weapon_no", n as i64),
            Item::Melee(n) => j.with("type", "WEAPON_CLOSE_COMBAT").with("close_combat_weapon_no", n as i64),
            Item::Special(t, n) => j.with("type", "WEAPON_SPECIAL").with("item_type", t as i64).with("special_weapon_no", n as i64),
            Item::Armor { weight, part, no } => {
                j.with("type", "ARMOR").with("armor_type", part as i64).with("weight_type", weight as i64).with("armor_no", no as i64)
            }
            Item::Figurehead(n) => j
                .with("type", "FH_BUNDLE")
                .with("bundle_id", n as i64)
                .with("thumbnail_no", 0)
                .with("description", "")
                .with("character_no", n as i64)
                .with("costumes", Vec::<Json>::new()),
            Item::Material(no, n) => j.with("type", "MATERIAL").with("material_no", no as i64).with("quantity", n),
        }
    }

    /// An equipment as the player's record holds it.
    fn from_equipment(e: &Json) -> Option<Item> {
        let n = |key: &str| e.i(key);
        Some(match e.s("type") {
            "WEAPON" => Item::Weapon(n("weapon_type") as u8, n("weapon_no") as u16),
            "WEAPON_CLOSE_COMBAT" => Item::Melee(n("close_combat_weapon_no") as u16),
            "WEAPON_SPECIAL" => Item::Special(n("item_type") as u8, n("special_weapon_no") as u16),
            "FH" => Item::Figurehead(n("character_no") as u16),
            t if t.starts_with("ARMOR") => {
                Item::Armor { weight: n("weight_type") as u8, part: n("armor_type") as u8, no: n("armor_no") as u16 }
            }
            _ => return None,
        })
    }
}

fn material_name(no: u16) -> &'static str {
    const CORES: [&str; 16] = [
        "重量級コア", "中量級コア", "軽量級コア", "アサルトコア", "ショットガンコア", "ランチャーコア", "ガトリングコア", "スナイパーコア",
        "キャノンコア", "ホーミングコア", "ハンドガンコア", "マシンガンコア", "レールガンコア", "近接武器コア", "特殊装備コア", "ＦＨコア",
    ];
    match no {
        28 => "カーボン",
        31 => "スチール",
        34 => "チタン",
        _ => CORES.get(no as usize).copied().unwrap_or(""),
    }
}

fn materials(list: [(u16, i64); 2]) -> Vec<Json> {
    list.map(|(no, n)| Json::obj().with("material_no", no as i64).with("quantity", n)).into()
}

// ── a player's record ────────────────────────────────────────────────────────────────────

const LISTS: [&str; 7] = [
    "user_squads",
    "user_mechs",
    "user_equipments",
    "user_figureheads_skills",
    "user_figureheads_costumes",
    "user_materials",
    "user_bonuses",
];

struct Player {
    card: String,
    state: Json,
}

/// What a request adds to the player, for its answer: the game merges it by id.
#[derive(Default)]
struct Added {
    equipments: Vec<i64>,
    skills: Vec<i64>,
    costumes: Vec<i64>,
    materials: Vec<i64>,
}

impl Player {
    fn list(&self, key: &str) -> &[Json] {
        self.state.a(key)
    }

    fn list_mut(&mut self, key: &str) -> &mut Vec<Json> {
        if !matches!(self.state.get(key), Some(Json::Arr(_))) {
            self.state.set(key, Vec::<Json>::new());
        }
        match self.state.get_mut(key) {
            Some(Json::Arr(l)) => l,
            _ => unreachable!(),
        }
    }

    fn find_mut(&mut self, key: &str, id: i64) -> Option<&mut Json> {
        self.list_mut(key).iter_mut().find(|e| e.i("id") == id)
    }

    /// The next id of any of the player's things (never used twice).
    fn new_id(&mut self) -> i64 {
        let id = self.state.i("next_id").max(1);
        self.state.set("next_id", id + 1);
        id
    }

    fn add(&mut self, item: Item, added: &mut Added) -> i64 {
        if let Item::Material(no, n) = item {
            let id = self.add_material(no, n);
            if !added.materials.contains(&id) {
                added.materials.push(id);
            }
            return id;
        }
        let id = self.new_id();
        let e = Json::obj().with("id", id).with("user_mech_id", 0);
        let e = match item {
            Item::Weapon(t, n) => {
                e.with("type", "WEAPON").with("weapon_type", t as i64).with("weapon_no", n as i64).with("grade", 0)
            }
            Item::Melee(n) => e.with("type", "WEAPON_CLOSE_COMBAT").with("close_combat_weapon_no", n as i64),
            Item::Special(t, n) => e.with("type", "WEAPON_SPECIAL").with("item_type", t as i64).with("special_weapon_no", n as i64),
            Item::Armor { weight, part, no } => e
                .with("type", ["ARMOR_HEAD", "ARMOR_BODY", "ARMOR_ARMS", "ARMOR_LEGS"][part.min(3) as usize])
                .with("armor_type", part as i64)
                .with("weight_type", weight as i64)
                .with("armor_no", no as i64)
                .with("grade", 0),
            Item::Figurehead(n) => {
                let unique = FIGUREHEADS.iter().find(|f| f.0 == n).map_or(0, |f| f.1);
                let skill = self.new_id();
                self.list_mut("user_figureheads_skills").push(
                    Json::obj()
                        .with("id", skill)
                        .with("user_equipment_id", id)
                        .with("in_use", 1)
                        .with("skill_no", unique as i64)
                        .with("skill_category", 1) // the figurehead's own
                        .with("skill_level", 1),
                );
                added.skills.push(skill);
                let mut e = e
                    .with("type", "FH")
                    .with("character_no", n as i64)
                    .with("name", item.info().1)
                    .with("skill_point", 1)
                    .with("current_exp", 0)
                    .with("current_exp_max", LEVEL_EXP)
                    .with("level", 1)
                    .with("is_max_level", 0)
                    .with("frame_type", 0);
                for key in FIGUREHEAD_SLOTS {
                    e.set(key, 0);
                }
                // its first costume: without one, its portrait in a battle has no hair
                for (part, key) in (0i64..).zip(["costume_hair", "costume_tops", "costume_bottoms"]) {
                    let costume = self.new_id();
                    self.list_mut("user_figureheads_costumes").push(
                        Json::obj()
                            .with("id", costume)
                            .with("user_equipment_id", id)
                            .with("costume_no", 0)
                            .with("character_no", n as i64)
                            .with("costume_part_no", part),
                    );
                    added.costumes.push(costume);
                    e.set(key, costume);
                }
                e
            }
            Item::Material(..) => unreachable!(),
        };
        self.list_mut("user_equipments").push(e);
        added.equipments.push(id);
        id
    }

    fn material(&self, no: u16) -> i64 {
        self.list("user_materials").iter().find(|m| m.i("material_no") == no as i64).map_or(0, |m| m.i("quantity"))
    }

    /// `n` more (or less) of a material; its id.
    fn add_material(&mut self, no: u16, n: i64) -> i64 {
        if let Some(m) = self.list_mut("user_materials").iter_mut().find(|m| m.i("material_no") == no as i64) {
            let total = (m.i("quantity") + n).max(0);
            m.set("quantity", total);
            return m.i("id");
        }
        let id = self.new_id();
        self.list_mut("user_materials").push(Json::obj().with("id", id).with("material_no", no as i64).with("quantity", n.max(0)));
        id
    }

    /// The added things' lists in `answer`.
    fn answer_added(&self, mut answer: Json, added: &Added) -> Json {
        for (key, ids) in [
            ("user_equipments", &added.equipments),
            ("user_figureheads_skills", &added.skills),
            ("user_figureheads_costumes", &added.costumes),
            ("user_materials", &added.materials),
        ] {
            if !ids.is_empty() {
                let items: Vec<Json> = self.list(key).iter().filter(|e| ids.contains(&e.i("id"))).cloned().collect();
                answer.set(key, items);
            }
        }
        answer
    }

    /// The starter garage: the game's blueprint presets.
    fn new(card: &str) -> Player {
        let mut p = Player { card: card.to_string(), state: Json::obj() };
        for key in LISTS {
            p.state.set(key, Vec::<Json>::new());
        }
        p.state.set("name", player_name());
        p.state.set("is_new", 1);
        p.state.set("next_id", 1);
        p.state.set("class", "C");
        p.state.set("ranks_point", 0);
        p.state.set("title_no", 0);
        let mut unused = Added::default();
        // frame type (1 assault, 2 support), special weapon, armor number (middle)
        let presets = [
            ("ASSAULT 1", 1, Item::Special(1, 0), 8),
            ("ASSAULT 2", 1, Item::Special(1, 0), 13),
            ("SUPPORT 1", 2, Item::Special(4, 0), 11),
            ("SUPPORT 2", 2, Item::Special(5, 0), 10),
        ];
        let mut mechs = Vec::new();
        for (name, frame, special, armor) in presets {
            let id = p.new_id();
            let mut m = Json::obj().with("id", id).with("name", name).with("frame_type", frame);
            let mut parts = vec![
                ("weapon_main", Item::Weapon(1, 9)),
                ("weapon_sub", Item::Weapon(8, 9)),
                ("weapon_special", special),
                ("weapon_close_combat", Item::Melee(0)),
            ];
            for (part, key) in (0..).zip(["armor_head", "armor_body", "armor_arms", "armor_legs"]) {
                parts.push((key, Item::Armor { weight: 1, part, no: armor }));
            }
            for (key, item) in parts {
                let equipment = p.add(item, &mut unused);
                m.set(key, equipment);
            }
            for key in &MECH_SLOTS[8..] {
                m.set(key, 0);
            }
            p.list_mut("user_mechs").push(m);
            mechs.push(id);
        }
        let squad = p.new_id();
        let roles: Vec<Json> =
            ROLES.iter().zip(&mechs).map(|(role, &id)| Json::obj().with("role", *role).with("user_mech_id", id)).collect();
        // order_num: the squad's place in the list, from 0 (else the game finds no main squad)
        p.list_mut("user_squads").push(
            Json::obj().with("id", squad).with("order_num", 0).with("name", "SQUAD 1").with("user_squad_mechs", roles),
        );
        p.state.set("main_squad_id", squad);
        for no in (0..16).chain(METALS) {
            p.add_material(no, 10);
        }
        p.equip();
        p
    }

    /// Each equipment's `user_mech_id`, from the mechs' slots.
    fn equip(&mut self) {
        let used: Vec<(i64, i64)> = self
            .list("user_mechs")
            .iter()
            .flat_map(|m| MECH_SLOTS.iter().map(|key| (m.i(key), m.i("id"))))
            .filter(|(e, _)| *e != 0)
            .collect();
        for e in self.list_mut("user_equipments") {
            let mech = used.iter().find(|(id, _)| *id == e.i("id")).map_or(0, |(_, mech)| *mech);
            e.set("user_mech_id", mech);
        }
    }

    /// The mechs of the main squad, its leader first.
    fn main_mechs(&self) -> Vec<&Json> {
        let main = self.state.i("main_squad_id");
        let Some(squad) = self.list("user_squads").iter().find(|s| s.i("id") == main) else { return Vec::new() };
        squad.a("user_squad_mechs").iter().filter_map(|m| self.list("user_mechs").iter().find(|x| x.i("id") == m.i("user_mech_id"))).collect()
    }

    /// A game's experience for the main squad's figureheads; the changed ones.
    fn train(&mut self, added: &mut Added) {
        let ids: Vec<i64> = self.main_mechs().iter().map(|m| m.i("figureheads")).filter(|&id| id != 0).collect();
        for id in ids {
            let Some(e) = self.find_mut("user_equipments", id) else { continue };
            let (mut level, mut exp, mut points) = (e.i("level"), e.i("current_exp") + GAME_EXP, e.i("skill_point"));
            while level < MAX_LEVEL && exp >= LEVEL_EXP {
                (level, exp, points) = (level + 1, exp - LEVEL_EXP, points + 1);
            }
            e.set("level", level);
            e.set("current_exp", exp.min(LEVEL_EXP));
            e.set("skill_point", points);
            e.set("is_max_level", (level >= MAX_LEVEL) as i64);
            added.equipments.push(id);
            // the game drops the skills of a figurehead it gets back: all of them again, its costumes too
            let of = |key: &str| self.list(key).iter().filter(|s| s.i("user_equipment_id") == id).map(|s| s.i("id")).collect::<Vec<_>>();
            added.skills.extend(of("user_figureheads_skills"));
            added.costumes.extend(of("user_figureheads_costumes"));
        }
    }

    fn save(&self) {
        let _ = std::fs::create_dir_all(dir());
        // a whole file or none
        let (path, tmp) = (path(&self.card), format!("{}.tmp", path(&self.card)));
        if let Err(e) = std::fs::write(&tmp, self.state.to_string()).and_then(|_| std::fs::rename(&tmp, &path)) {
            log!("figureheads: {path}: {e}");
        }
    }

    fn load(card: &str) -> Option<Player> {
        let text = std::fs::read_to_string(path(card)).ok()?;
        let state = Json::parse(&text).filter(|j| matches!(j, Json::Obj(_)));
        if state.is_none() {
            log!("figureheads: {}: not readable", path(card));
        }
        Some(Player { card: card.to_string(), state: state? })
    }
}

const ROLES: [&str; 4] = ["LEADER", "1ST", "2ND", "RESERVE"];
const MECH_SLOTS: [&str; 17] = [
    "weapon_main",
    "weapon_sub",
    "weapon_special",
    "weapon_close_combat",
    "armor_head",
    "armor_body",
    "armor_arms",
    "armor_legs",
    "color_head",
    "color_body",
    "color_arms",
    "color_legs",
    "pattern_head",
    "pattern_body",
    "pattern_arms",
    "pattern_legs",
    "figureheads",
];
const FIGUREHEAD_SLOTS: [&str; 10] = [
    "skill_slot_01",
    "skill_slot_02",
    "skill_slot_03",
    "skill_slot_04",
    "costume_hair",
    "costume_tops",
    "costume_bottoms",
    "accessory_a",
    "accessory_b",
    "accessory_c",
];

/// The options menu's defaults (the game's `AR_OPTION`), each action on its own key.
fn default_settings() -> Json {
    let mut settings = Json::obj()
        .with("tps_cam_sensitivity", 55)
        .with("aim_cam_sensitivity", 25)
        .with("mouse_cursor_sensitivity", 100)
        .with("cam_vertical_type", "NORMAL")
        .with("cam_horizontal_type", "NORMAL");
    // 1 left button, 2 right button, 3 / 4 side buttons, 5 the stick pushed, 6 F4, 7 F5, 8 F1,
    // 9 F3, 10 F2, 11 wheel button
    for (key, action) in (1i64..).zip([
        "shot", "aim", "special_weapon", "close_combat", "reload", "chat", "map", "action", "order_1", "order_2", "camera",
    ]) {
        settings.set(&format!("key_{action}"), key);
    }
    settings
}

fn player_name() -> String {
    std::env::var("WAL_NESICA_PLAYER_NAME").ok().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "PLAYER".into())
}

fn dir() -> String {
    format!("{}\\figureheads", crate::drive::data_dir())
}

fn path(card: &str) -> String {
    let name: String = card.chars().filter(char::is_ascii_alphanumeric).collect();
    format!("{}\\{name}.json", dir())
}

/// The matching server's login of a card: its player's name, a token for the API.
pub(crate) fn login(card: &str) -> Option<(String, String)> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let name = Player::load(card)?.state.s("name").to_string();
    Some((name, format!("{:016x}", random())))
}

/// xorshift64, seeded by the clock.
pub(crate) fn random() -> u64 {
    static STATE: AtomicU64 = AtomicU64::new(0);
    let mut x = STATE.load(Ordering::Relaxed);
    if x == 0 {
        x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)
            ^ 0x9E37_79B9_7F4A_7C15
            | 1;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    STATE.store(x, Ordering::Relaxed);
    x
}

fn below(n: usize) -> usize {
    (random() >> 16) as usize % n.max(1)
}

/// The local date (yyyymmdd).
fn today() -> i64 {
    let t = unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    t.wYear as i64 * 10000 + t.wMonth as i64 * 100 + t.wDay as i64
}

// ── the requests ─────────────────────────────────────────────────────────────────────────

fn ok() -> Json {
    Json::obj().with("res", RES_OK)
}

fn error() -> Json {
    Json::obj().with("res", RES_ERROR)
}

fn value<'a>(form: Form<'a>, key: &str) -> &'a str {
    form.iter().find(|(k, _)| k == key).map_or("", |(_, v)| v.as_str())
}

fn list(form: Form, key: &str) -> Vec<Json> {
    Json::parse(value(form, key)).map(|j| j.items().to_vec()).unwrap_or_default()
}

/// The answer to a request.
pub(crate) fn handle(uri: &str, form: Form) -> Json {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    match uri {
        "v1/server_status" => return ok().with("status", "RUNNING"),
        "v1/demo_sequence" => {
            let step = |kind: &str, val: &str| Json::obj().with("type", kind).with("val", val);
            return ok().with(
                "demo_sequence",
                vec![step("TITLE", ""), step("DEMO_MOVIE", "24,190"), step("TITLE", ""), step("RANKING", "monthly_all")],
            );
        }
        "v1/rankings/monthly" => {
            return ok().with("target_month", today() / 100 % 100).with("rankings", Vec::<Json>::new());
        }
        "v1/nesica/regist" | "v1/nesica/reissue" => {
            let card = value(form, "nesica_id");
            if card.is_empty() {
                return error();
            }
            let known = Player::load(card).is_some();
            if !known {
                Player::new(card).save();
            }
            return ok().with("status", if known { "enable" } else { "new" });
        }
        "v1/user/status/nesica" => return status(value(form, "nesica_id")),
        _ => {}
    }
    let card = value(form, "user_id");
    let Some(mut player) = Player::load(card) else {
        log!("figureheads: {uri}: unknown player {card:?}");
        return error();
    };
    let before = player.state.to_string();
    let Some(answer) = player.request(uri, form) else {
        log!("figureheads: {uri}: not known");
        return error();
    };
    if player.state.to_string() != before {
        player.save();
    }
    answer
}

/// The card's player, for the login menu.
fn status(card: &str) -> Json {
    if card.is_empty() {
        return error();
    }
    let Some(p) = Player::load(card) else { return ok().with("status", "new") };
    let squad: Vec<Json> = p
        .main_mechs()
        .iter()
        .zip(ROLES)
        .map(|(m, role)| {
            let id = m.i("figureheads");
            let name = p.list("user_equipments").iter().find(|e| e.i("id") == id).map_or("", |e| e.s("name"));
            Json::obj().with("role", role).with("frame_type", m.i("frame_type")).with("figureheads_name", name)
        })
        .collect();
    let user = Json::obj()
        .with("is_new", p.state.i("is_new"))
        .with("username", p.state.s("name"))
        .with("class_name", p.state.s("class"))
        .with("has_classup_mission", 0)
        .with("main_squad", squad);
    ok().with("status", "enable").with("user", user)
}

/// A game's prizes: materials, and one time in two a weapon or an armor.
fn prizes(count: usize) -> Vec<Item> {
    let mut out: Vec<Item> = (0..count)
        .map(|i| {
            if i % 2 == 0 {
                Item::Material(below(16) as u16, 1 + below(3) as i64)
            } else {
                Item::Material(METALS[[0, 0, 0, 1, 1, 2][below(6)]], 2 + below(4) as i64)
            }
        })
        .collect();
    if count > 0 && below(2) == 0 {
        let all: Vec<Item> =
            Item::all().filter(|(i, r, _)| *r < 2 && matches!(i, Item::Weapon(..) | Item::Armor { .. })).map(|(i, ..)| i).collect();
        out[0] = all[below(all.len())];
    }
    out
}

fn obtained(items: &[Item]) -> Vec<Json> {
    items
        .iter()
        .map(|i| Json::obj().with("title", "").with("is_tmp", false).with("type", "GAME_REWARD").with("reward", i.describe()))
        .collect()
}

/// `src`'s values of `keys` that are there, set in `dst`.
fn update(dst: &mut Json, src: &Json, keys: &[&str]) {
    for key in keys {
        if let Some(v) = src.get(key).and_then(Json::as_i64) {
            dst.set(key, v);
        }
    }
}

impl Player {
    fn request(&mut self, uri: &str, form: Form) -> Option<Json> {
        Some(match uri {
            "v1/user/data" => self.data(),
            "v1/user/settings" => {
                let mut settings = Json::obj();
                for (k, v) in form.iter().filter(|(k, _)| !["user_id", "ip_address", "unique_token"].contains(&k.as_str())) {
                    match v.parse::<i64>() {
                        Ok(n) => settings.set(k, n),
                        Err(_) => settings.set(k, v.as_str()),
                    }
                }
                self.state.set("user_settings", settings);
                ok()
            }
            "v1/user/customize_ext" | "v1/user/continue" | "v1/user/game/entry" => ok().with("special_bonus_token", ""),
            "v1/user/first/figureheads" => self.first_figurehead(value(form, "chosen_figureheads_no")),
            "v1/user/play_bonuses" => self.play_bonuses(),
            "v1/first_pve/finish" | "v1/game/finish/single" => self.finish(),
            "v1/user/game/data" => ok(),
            "v1/user/game/result" => {
                let class = Json::obj().with("class", self.state.s("class")).with("ranks_point", self.state.i("ranks_point"));
                self.finish()
                    .with("game_id", format!("{}", self.state.i("games")))
                    .with("user_game_results", Json::obj().with("rp_and_classes", vec![class]).with("user_classup_status", ""))
            }
            "v1/user/game/reward/extra" | "v1/first_pve/reward/extra" | "v1/game/single/reward/extra" => self.boxes(false),
            "v1/garage_lot" | "v1/garage_lot/extra" => self.boxes(true),
            "v1/customize/squads" => self.squads(form),
            "v1/customize/mechs" => {
                for change in list(form, "user_mechs") {
                    if let Some(m) = self.find_mut("user_mechs", change.i("id")) {
                        update(m, &change, &MECH_SLOTS);
                    }
                }
                self.equip();
                ok()
            }
            "v1/customize/figureheads" => {
                for change in list(form, "user_figureheads") {
                    if let Some(e) = self.find_mut("user_equipments", change.i("user_equipment_id")) {
                        update(e, &change, &FIGUREHEAD_SLOTS);
                    }
                }
                ok()
            }
            "v1/customize/figureheads/skill" => self.learn(form),
            "v1/shop/tabs" => {
                let tab = |id: i64, name: &str| Json::obj().with("id", id).with("name", name).with("order", id);
                ok().with("shop_tabs", vec![tab(1, "装備"), tab(4, "ＦＨ")])
            }
            "v1/shop/items" => shop_items(value(form, "shop_tab_id")),
            "v1/shop/buy" => self.buy(&list(form, "shop_items")),
            "v1/shop/exchange/rates" => self.exchange_rates(value(form, "source_type")),
            "v1/shop/sell" => self.sell(&list(form, "user_equipments")),
            _ => return None,
        })
    }

    fn data(&self) -> Json {
        let user = Json::obj()
            .with("ranks_point", self.state.i("ranks_point"))
            .with("class", self.state.s("class"))
            .with("is_new", self.state.i("is_new"))
            .with("title_no", self.state.i("title_no"))
            .with("special_bonus_token", "");
        let mut limits = Json::obj();
        for key in ["mechs", "weapons", "close_combat_weapons", "special_weapons", "armors", "figureheads", "costumes", "materials"] {
            limits.set(&format!("limit_{key}"), 999);
        }
        let mut answer =
            ok().with("user", user).with("main_squad_id", self.state.i("main_squad_id")).with("user_limits", limits);
        for key in LISTS {
            answer.set(key, self.list(key).to_vec());
        }
        answer.set("news", Vec::<Json>::new());
        answer.set("special_bonus_actions", Vec::<Json>::new());
        // the game crashes without them
        answer.set("user_settings", self.state.get("user_settings").cloned().unwrap_or_else(default_settings));
        answer
    }

    /// The figurehead chosen after the tutorial (the other mechs get the starter ones), given
    /// once.
    fn first_figurehead(&mut self, choice: &str) -> Json {
        let first = FIRST_FIGUREHEADS[(choice == "1") as usize];
        let mut added = Added::default();
        let id = match self.list("user_equipments").iter().find(|e| e.s("type") == "FH") {
            Some(e) => {
                added.equipments.push(e.i("id"));
                e.i("id")
            }
            None => self.add(Item::Figurehead(first), &mut added),
        };
        let leader = self.main_mechs().first().map_or(0, |m| m.i("id"));
        if let Some(m) = self.find_mut("user_mechs", leader) {
            m.set("figureheads", id);
        }
        self.equip();
        self.state.set("is_new", 0);
        self.answer_added(ok(), &added)
    }

    fn play_bonuses(&mut self) -> Json {
        let mut added = Added::default();
        let mut fixed = Json::obj().with("type", "").with("name", "");
        if self.state.i("bonus_day") != today() {
            self.state.set("bonus_day", today());
            let item = Item::Material(METALS[0], 10);
            self.add(item, &mut added);
            fixed = item.describe().with("is_tmp", false);
        }
        let answer = ok()
            .with("play_bonuses_fixed", fixed)
            .with("play_bonuses_random", Json::obj().with("type", "").with("name", ""))
            .with("play_bonuses_event_begin_at", "")
            .with("play_bonuses_event_expire_at", "")
            .with("play_bonuses_event", Vec::<Json>::new());
        self.answer_added(answer, &added)
    }

    /// The end of a game: its prizes and experience.
    fn finish(&mut self) -> Json {
        self.state.set("games", self.state.i("games") + 1);
        let mut added = Added::default();
        self.train(&mut added);
        let items = prizes(3);
        for &item in &items {
            self.add(item, &mut added);
        }
        let boxes: Vec<Json> = prizes(BOXES).iter().map(|i| i.describe()).collect();
        self.answer_added(ok().with("items_obtained", obtained(&items)).with("rewards", boxes), &added)
    }

    /// The boxes opened for more credits, or the garage's.
    fn boxes(&mut self, garage: bool) -> Json {
        let mut added = Added::default();
        let items = prizes(BOXES);
        for &item in &items {
            self.add(item, &mut added);
        }
        let mut answer = ok().with("special_bonus_token", "").with("items_obtained", obtained(&items));
        if garage {
            answer.set("lot_results", items.iter().map(|i| i.describe()).collect::<Vec<_>>());
        }
        self.answer_added(answer, &added)
    }

    fn squads(&mut self, form: Form) -> Json {
        if let Ok(main) = value(form, "main_squad_id").parse::<i64>()
            && self.list("user_squads").iter().any(|s| s.i("id") == main)
        {
            self.state.set("main_squad_id", main);
        }
        for change in list(form, "user_squads") {
            let Some(squad) = self.find_mut("user_squads", change.i("id")) else { continue };
            let mut mechs = squad.a("user_squad_mechs").to_vec();
            for m in change.a("user_squad_mechs") {
                match mechs.iter_mut().find(|x| x.s("role") == m.s("role")) {
                    Some(x) => x.set("user_mech_id", m.i("user_mech_id")),
                    None => mechs.push(m.clone()),
                }
            }
            squad.set("user_squad_mechs", mechs);
        }
        ok()
    }

    /// A skill learnt (or a level more) for a skill point.
    fn learn(&mut self, form: Form) -> Json {
        let number = |key: &str| value(form, key).parse::<i64>().unwrap_or(-1);
        let (figurehead, no) = (number("user_equipment_id"), number("skill_no"));
        match self.find_mut("user_equipments", figurehead) {
            Some(e) if e.i("skill_point") > 0 => e.set("skill_point", e.i("skill_point") - 1),
            _ => return error(),
        }
        let known = |s: &Json| s.i("user_equipment_id") == figurehead && s.i("skill_no") == no && s.i("skill_category") == 0;
        let skill = if let Some(s) = self.list_mut("user_figureheads_skills").iter_mut().find(|s| known(s)) {
            s.set("skill_level", s.i("skill_level") + 1);
            s.clone()
        } else {
            let s = Json::obj()
                .with("id", self.new_id())
                .with("user_equipment_id", figurehead)
                .with("in_use", 0)
                .with("skill_no", no)
                .with("skill_category", 0)
                .with("skill_level", 1);
            self.list_mut("user_figureheads_skills").push(s.clone());
            s
        };
        ok().with("user_figureheads_skills", skill)
    }

    fn buy(&mut self, wanted: &[Json]) -> Json {
        let mut items = Vec::new();
        for w in wanted {
            let Some((item, ..)) = usize::try_from(w.i("id") - 1).ok().and_then(|i| Item::all().nth(i)) else { return error() };
            items.extend(std::iter::repeat_n(item, w.i("quantity").clamp(0, 99) as usize));
        }
        let mut cost: Vec<(u16, i64)> = Vec::new();
        for (no, n) in items.iter().flat_map(|i| i.price()) {
            match cost.iter_mut().find(|c| c.0 == no) {
                Some(c) => c.1 += n,
                None => cost.push((no, n)),
            }
        }
        if cost.iter().any(|&(no, n)| self.material(no) < n) {
            return error();
        }
        let mut added = Added::default();
        for (no, n) in cost {
            added.materials.push(self.add_material(no, -n));
        }
        for item in items {
            self.add(item, &mut added);
        }
        self.answer_added(ok(), &added)
    }

    /// What the player's equipment of one kind gives when sold.
    fn exchange_rates(&self, source: &str) -> Json {
        let rates: Vec<Json> = self
            .list("user_equipments")
            .iter()
            .filter(|e| e.s("type") == source || source == "ARMOR" && e.s("type").starts_with("ARMOR"))
            .filter_map(|e| Some(Json::obj().with("id", e.i("id")).with("exchange_items", materials(Item::from_equipment(e)?.exchange()))))
            .collect();
        ok()
            .with("source_type", source)
            .with("user_mechs", Vec::<Json>::new())
            .with("user_equipments", rates)
            .with("user_figureheads_costumes", Vec::<Json>::new())
    }

    /// Equipment sold: never one a mech uses.
    fn sell(&mut self, sold: &[Json]) -> Json {
        let mut added = Added::default();
        for id in sold.iter().map(|s| s.i("id")) {
            let equipments = self.list_mut("user_equipments");
            let Some(at) = equipments.iter().position(|e| e.i("id") == id && e.i("user_mech_id") == 0) else { continue };
            let e = equipments.remove(at);
            self.list_mut("user_figureheads_skills").retain(|s| s.i("user_equipment_id") != id);
            self.list_mut("user_figureheads_costumes").retain(|s| s.i("user_equipment_id") != id);
            for (no, n) in Item::from_equipment(&e).map_or([(0, 0); 2], Item::exchange) {
                self.add(Item::Material(no, n), &mut added);
            }
        }
        self.answer_added(ok(), &added)
    }
}

/// Tab 1: the mechs' equipment, tab 4: the figureheads.
fn shop_items(tab: &str) -> Json {
    let items: Vec<Json> = (1i64..)
        .zip(Item::all())
        .filter(|(_, (item, ..))| matches!(item, Item::Figurehead(_)) == (tab == "4"))
        .map(|(id, (item, ..))| item.describe().with("id", id).with("materials", materials(item.price())))
        .collect();
    ok().with("shop_tab_id", tab.parse::<i64>().unwrap_or(0)).with("shop_items", items)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn starter_garage() {
        let p = Player::new("TEST");
        assert_eq!(p.main_mechs().len(), 4);
        assert_eq!(p.list("user_equipments").len(), 32);
        assert!(p.list("user_equipments").iter().all(|e| e.i("user_mech_id") != 0));
        // each part is one of the game's finished ones, the squad the first of the list
        let known = |e: &Json| Item::from_equipment(e).is_some_and(|i| !i.info().1.is_empty());
        assert!(p.list("user_equipments").iter().all(known));
        assert_eq!(p.list("user_squads")[0].i("order_num"), 0);
    }

    #[test]
    fn shop_buys_and_sells() {
        let mut p = Player::new("TEST");
        let id = Item::all().position(|(i, ..)| i == Item::Weapon(1, 9)).unwrap() as i64 + 1;
        let wanted = [Json::obj().with("id", id).with("quantity", 1)];
        assert_eq!(p.buy(&wanted).i("res"), 0);
        assert_eq!((p.material(3), p.material(28)), (8, 5));
        assert_eq!(p.buy(&wanted).i("res"), 0);
        assert_eq!(p.buy(&wanted).i("res"), RES_ERROR); // no carbon left
        let bought = p.list("user_equipments").last().unwrap().clone();
        p.sell(&[bought]);
        assert_eq!((p.material(3), p.material(28)), (7, 1));
        // a mech's own weapon stays
        let used = p.list("user_equipments")[0].clone();
        p.sell(&[used]);
        assert_eq!(p.list("user_equipments").len(), 33);
    }

    #[test]
    fn first_figurehead_once() {
        let mut p = Player::new("TEST");
        assert_eq!(p.first_figurehead("1").a("user_equipments")[0].i("character_no"), 50);
        // its hair, top and bottom, each in its slot
        let fh = p.list("user_equipments").iter().find(|e| e.s("type") == "FH").unwrap();
        for (part, key) in (0..).zip(["costume_hair", "costume_tops", "costume_bottoms"]) {
            let costume = p.list("user_figureheads_costumes").iter().find(|c| c.i("id") == fh.i(key)).unwrap();
            assert_eq!((costume.i("costume_part_no"), costume.i("character_no")), (part, 50));
        }
        p.first_figurehead("0");
        assert_eq!(p.list("user_equipments").iter().filter(|e| e.s("type") == "FH").count(), 1);
        assert_eq!(p.main_mechs()[0].i("figureheads"), p.list("user_equipments").last().unwrap().i("id"));
        p.finish();
        p.finish();
        p.finish();
        let fh = p.list("user_equipments").iter().find(|e| e.s("type") == "FH").unwrap();
        assert_eq!((fh.i("level"), fh.i("current_exp"), fh.i("skill_point")), (2, 200, 2));
    }

    #[test]
    fn customize_changes_the_record() {
        let mut p = Player::new("TEST");
        let mech = p.list("user_mechs")[0].i("id");
        let change = format!("[{{\"id\":{mech},\"weapon_sub\":0}}]");
        p.request("v1/customize/mechs", &form(&[("user_mechs", &change)])).unwrap();
        assert_eq!(p.list("user_mechs")[0].i("weapon_sub"), 0);
        assert!(p.request("v1/unknown", &[]).is_none());
    }
}
