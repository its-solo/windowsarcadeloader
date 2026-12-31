//! Groove Coaster's card server (`WAL_NESICA_GAME=groovecoaster2` / `groovecoasterex` / `groovecoaster474`): the NESYS card requests
//! (card select = read, card update = write, card insert = registration) of the NESiCA card
//! service, each a data type and an XML document `<root><info>...</info><data>...</data></root>`,
//! answered as the Groove Coaster card server does (GC-local-server-rewrite: its types and
//! answers, `/root/<element>` documents).
//!
//! The saves are files of `D:\groovecoaster\<card id>\`: `card.xml` (the player: name, total
//! score, flags), `detail_<pcol1>_<pcol2>_<pcol3>.xml` (a record per song and difficulty: scores,
//! clears, play counts), `bdata.xml` (the player's settings block); each the fields of the game's
//! last write. A card without `card.xml` is unregistered (status 23): the game offers the new
//! player's registration, which creates it. Everything is unlocked: the avatars, items, skins and
//! titles, navigators and sound effects of the game's `data/boot` lists (their counts, the first
//! 16 bits big-endian), the songs of `data/boot/stage_param.dat` and their EXTRA charts.
//!
//! The rankings ([`ranking`], NESYS 0x13) are those of the cabinet's saved cards; `plays.txt` of a
//! card counts its credits of the day ([`play_count`]).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use wal_payload_common::log;

/// Card statuses: done, an unregistered card.
const OK: u32 = 1;
const NOT_REGISTERED: u32 = 23;

const READ_CARD: u32 = 259;
const READ_DETAIL: u32 = 260;
const READ_DETAILS: u32 = 261;
const READ_BDATA: u32 = 264;
const READ_AVATAR: u32 = 418;
const READ_ITEM: u32 = 420;
const READ_SKIN: u32 = 422;
const READ_TITLE: u32 = 424;
const READ_MUSIC: u32 = 428;
const READ_EVENT_REWARD: u32 = 441;
const READ_NAVIGATOR: u32 = 443;
const READ_MUSIC_EXTRA: u32 = 465;
const READ_MUSIC_AOU: u32 = 467;
const READ_COIN: u32 = 468;
const READ_UNLOCK_REWARD: u32 = 507;
const READ_UNLOCK_KEYNUM: u32 = 509;
const READ_SOUND_EFFECT: u32 = 8458;
const READ_GET_MESSAGE: u32 = 8461;
const READ_COND: u32 = 8465;
const READ_TOTAL_TROPHY: u32 = 8468;
const GET_SESSION: u32 = 401;
const START_SESSION: u32 = 402;
const WRITE_CARD: u32 = 771;
const WRITE_DETAIL: u32 = 772;
const WRITE_BDATA: u32 = 776;

/// Ranking requests (`cmd_type`).
const RANK_SHOP: u32 = 4098;
const RANK_GLOBAL: u32 = 4119;
const RANK_PLAY_NUM: u32 = 6657;
const RANK_EVENT: u32 = 6661;
const RANK_W_SCORE: u32 = 6663;
const RANK_W_PLAY_NUM: u32 = 6664;
const RANK_W_SHOP: u32 = 6665;
const RANK_MONTHLY: u32 = 6666;

/// The rows of a score ranking.
const RANK_ROWS: usize = 30;

/// The shop of the NESYS certificate (nesys.rs), every card's.
const TENPO_ID: u32 = 1337;

/// The trophies of every card (the card server's fixed number).
const TROPHIES: u32 = 8;

/// The coins of every card (the card server's default).
const COINS: u32 = 900000;

const DATE: &str = "2013-01-01 08:00:00";

/// The text of the first `<name>` element of `xml` (`<name/>`: empty).
fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(&xml[start..end])
}

/// The inner XML of `<data>` (the game's fields), without its `card_id`.
fn data_fields(xml: &str) -> String {
    let inner = tag(xml, "data").unwrap_or("");
    let mut out = String::new();
    let mut rest = inner;
    // drop <card_id>...</card_id> and <card_id/>
    while let Some(i) = rest.find("<card_id") {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        let skip = if after.starts_with("<card_id/>") {
            "<card_id/>".len()
        } else {
            after.find("</card_id>").map_or(after.len(), |e| e + "</card_id>".len())
        };
        rest = &after[skip..];
    }
    out.push_str(rest);
    out.trim().to_string()
}

fn document(body: &str) -> Vec<u8> {
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<root>{body}</root>\r\n").into_bytes()
}

fn element(name: &str, fields: &str) -> String {
    if fields.is_empty() { format!("<{name} />") } else { format!("<{name}>{fields}</{name}>") }
}

fn records(list: &str, items: impl Iterator<Item = String>) -> String {
    let body: String = items.enumerate().map(|(i, f)| format!("<record id=\"{i}\">{f}</record>")).collect();
    element(list, &body)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn card_dir(card_id: &str) -> PathBuf {
    Path::new(&crate::drive::data_dir()).join("groovecoaster").join(card_id)
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn write(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(path, text) {
        log!("groovecoaster: cannot save {}: {e}", path.display());
    }
}

fn number(xml: &str, name: &str) -> i64 {
    tag(xml, name).and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

fn detail_path(card_id: &str, xml: &str) -> PathBuf {
    let key = ["pcol1", "pcol2", "pcol3"].map(|k| number(xml, k));
    card_dir(card_id).join(format!("detail_{}_{}_{}.xml", key[0], key[1], key[2]))
}

/// A list's length: the first 16 bits (big-endian) of the game's `data/boot/<file>`.
fn count(file: &str) -> usize {
    std::fs::read(format!("data\\boot\\{file}")).ok().filter(|d| d.len() >= 2).map_or(0, |d| u16::from_be_bytes([d[0], d[1]]) as usize)
}

struct Song {
    id: u32,
    title: String,
    artist: String,
    /// The levels of its charts (SIMPLE, NORMAL, HARD, EXTRA), 0 without a chart: all 0 for the
    /// random picks, the tutorials and the removed songs.
    levels: [u8; 4],
}

/// The chart levels of a song record (the bytes after its artist): they follow its length, a
/// string `m:ss`. The strings before the length differ per version.
fn levels(record: &[u8]) -> [u8; 4] {
    record
        .windows(9)
        .find(|w| w[0] == 4 && w[1].is_ascii_digit() && w[2] == b':' && w[3].is_ascii_digit() && w[4].is_ascii_digit())
        .map_or([0; 4], |w| [w[5], w[6], w[7], w[8]])
}

/// The songs of `data/boot/stage_param.dat`. Records are a 32-bit id and
/// length-prefixed strings (title, short ASCII name, artist) followed by other fields: found by
/// that pattern, ids increasing.
fn songs() -> &'static Vec<Song> {
    static SONGS: OnceLock<Vec<Song>> = OnceLock::new();
    SONGS.get_or_init(|| {
        let d = std::fs::read("data\\boot\\stage_param.dat").unwrap_or_default();
        let string = |pos: usize, empty: bool| -> Option<(&[u8], usize)> {
            let len = *d.get(pos)? as usize;
            ((len > 0 || empty) && pos + 1 + len <= d.len()).then(|| (&d[pos + 1..pos + 1 + len], pos + 1 + len))
        };
        let text = |b: &[u8]| std::str::from_utf8(b).ok().filter(|t| t.chars().all(|c| c >= ' ')).map(str::to_string);
        let mut out: Vec<Song> = Vec::new();
        // where the fields after each song's artist start, and where its record does
        let mut places: Vec<(usize, usize)> = Vec::new();
        let (mut i, mut last) = (2usize, 0u32);
        while i + 8 < d.len() {
            let id = u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
            let found = (d[i] == 0 && d[i + 1] == 0 && id > last).then_some(()).and_then(|_| {
                let (title, next) = string(i + 4, false)?;
                let title = text(title)?;
                let (short, next) = string(next, false)?;
                if !short.iter().all(|c| (0x21..0x7f).contains(c)) {
                    return None;
                }
                let (artist, next) = string(next, true)?;
                let artist = if artist.is_empty() { String::new() } else { text(artist)? };
                Some((title, artist, next))
            });
            match found {
                Some((title, artist, next)) => {
                    out.push(Song { id, title, artist, levels: [0; 4] });
                    places.push((next, i));
                    last = id;
                    i = next;
                }
                None => i += 1,
            }
        }
        for (n, song) in out.iter_mut().enumerate() {
            let end = places.get(n + 1).map_or(d.len(), |(_, start)| *start);
            song.levels = levels(&d[places[n].0..end]);
        }
        log!("groovecoaster: {} songs in stage_param.dat, {} with an EXTRA chart", out.len(), out.iter().filter(|s| s.levels[3] != 0).count());
        out
    })
}

/// An unlock list: `count` entries, ids from 1, all usable.
fn unlocks(list: &str, id_name: &str, card_id: &str, count: usize, extra: &str, date: &str) -> Vec<u8> {
    document(&records(
        list,
        (1..=count).map(|id| {
            format!(
                "<card_id>{card_id}</card_id><{id_name}>{id}</{id_name}>{extra}<created>{date}</created><modified>{date}</modified><new_flag>0</new_flag><use_flag>1</use_flag>"
            )
        }),
    ))
}

/// The session of a session read (the card server's fixed session).
fn session(card_id: &str, param: &str) -> Vec<u8> {
    let mac = tag(param, "mac_addr").unwrap_or("000000000000");
    document(&element(
        "session",
        &format!(
            "<card_id>{card_id}</card_id><mac_addr>{mac}</mac_addr><session_id>12345678901234567890123456789012</session_id><expires>9999</expires><player_id>1</player_id>"
        ),
    ))
}

/// A card select (read) of `data_type`: its status and answer, `None` for a type the server
/// does not know (the NESYS service's default answer).
pub(crate) fn select(card_id: &str, data_type: u32, param: &str) -> Option<(u32, Vec<u8>)> {
    let dir = card_dir(card_id);
    let registered = dir.join("card.xml").exists();
    let need_card = |answer: Vec<u8>| if registered { (OK, answer) } else { (NOT_REGISTERED, Vec::new()) };
    log!("groovecoaster: card {card_id} read {data_type}{}", if registered { "" } else { " (unregistered)" });
    let reply = match data_type {
        READ_CARD => {
            let fields = read(&dir.join("card.xml")).unwrap_or_default();
            need_card(document(&element("card", &format!("<card_id>{card_id}</card_id>{fields}"))))
        }
        READ_DETAIL => {
            let fields = read(&detail_path(card_id, param));
            let body = fields.map_or_else(String::new, |f| format!("<card_id>{card_id}</card_id>{f}"));
            need_card(document(&element("card_detail", &body)))
        }
        READ_DETAILS => {
            let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map(|e| e.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("detail_"))).collect())
                .unwrap_or_default();
            files.sort();
            let list = files.iter().filter_map(|p| read(p)).map(|f| format!("<card_id>{card_id}</card_id>{f}"));
            need_card(document(&records("card_detail", list)))
        }
        READ_BDATA => {
            let body = read(&dir.join("bdata.xml")).map_or_else(String::new, |f| format!("<card_id>{card_id}</card_id>{f}"));
            need_card(document(&element("card_bdata", &body)))
        }
        READ_AVATAR => (OK, unlocks("avatar", "avatar_id", card_id, count("player.dat"), "", DATE)),
        READ_ITEM => (OK, unlocks("item", "item_id", card_id, count("item.dat"), "<item_num>90</item_num>", "2013-01-01")),
        READ_SKIN => (OK, unlocks("skin", "skin_id", card_id, count("skin.dat"), "", DATE)),
        READ_TITLE => (OK, unlocks("title", "title_id", card_id, count("title.dat"), "", DATE)),
        READ_NAVIGATOR => (OK, unlocks("navigator", "navigator_id", card_id, count("navigator.dat"), "", DATE)),
        READ_SOUND_EFFECT => (OK, unlocks("sound_effect", "sound_effect_id", card_id, count("se.dat"), "", DATE)),
        // no reward to unlock with keys: everything is unlocked
        READ_UNLOCK_REWARD => (OK, document(&element("unlock_reward", ""))),
        READ_UNLOCK_KEYNUM => (OK, document(&element("unlock_keynum", ""))),
        READ_GET_MESSAGE => (OK, document(&element("get_message", ""))),
        READ_COND => (OK, document(&element("cond", ""))),
        READ_TOTAL_TROPHY => (
            OK,
            document(&element("total_trophy", &format!("<card_id>{card_id}</card_id><total_trophy_num>{TROPHIES}</total_trophy_num>"))),
        ),
        READ_EVENT_REWARD => (OK, document(&element("event_reward", ""))),
        READ_MUSIC => (
            OK,
            document(&records(
                "music",
                songs().iter().map(|Song { id, title, artist, .. }| {
                    format!(
                        "<music_id>{id}</music_id><title>{}</title><artist>{}</artist><release_date>2021-01-01</release_date><end_date>2030-01-01</end_date><new_flag>0</new_flag><use_flag>1</use_flag><calc_flag>0</calc_flag>",
                        escape(title),
                        escape(artist)
                    )
                }),
            )),
        ),
        READ_MUSIC_EXTRA => (
            OK,
            document(&records(
                "music_extra",
                songs().iter().filter(|s| s.levels[3] != 0).map(|s| format!("<music_id>{}</music_id><use_flag>1</use_flag>", s.id)),
            )),
        ),
        READ_MUSIC_AOU => (OK, document(&element("music_aou", ""))),
        READ_COIN => (
            OK,
            document(&element(
                "coin",
                &format!("<card_id>{card_id}</card_id><current>{COINS}</current><total>{COINS}</total><monthly>{COINS}</monthly><created>{DATE}</created><modified>{DATE}</modified>"),
            )),
        ),
        GET_SESSION | START_SESSION => (OK, session(card_id, param)),
        _ => {
            log!("groovecoaster: card read type {data_type} not answered");
            return None;
        }
    };
    Some(reply)
}

/// A card update (write) of `data_type` with the game's document: its status. The card's
/// player and the song records are saved; the other writes (unlocks, settings of the lists) are
/// acknowledged, everything being unlocked.
pub(crate) fn update(card_id: &str, data_type: u32, xml: &str) -> u32 {
    let dir = card_dir(card_id);
    if !dir.join("card.xml").exists() {
        return NOT_REGISTERED;
    }
    log!("groovecoaster: card {card_id} write {data_type}");
    match data_type {
        WRITE_CARD => {
            // the player's name and creation date stay those of the registration
            let saved = read(&dir.join("card.xml")).unwrap_or_default();
            let new = data_fields(xml);
            let keep = |name: &str| tag(&saved, name).map(|v| format!("<{name}>{v}</{name}>"));
            let mut fields = String::new();
            for name in ["player_name", "score_i1", "fcol1", "fcol2", "fcol3", "achieve_status", "created", "modified"] {
                let value = match name {
                    "player_name" | "created" => keep(name),
                    "modified" => Some(format!("<modified>{}</modified>", now())),
                    _ => tag(&new, name).map(|v| format!("<{name}>{v}</{name}>")).or_else(|| keep(name)),
                };
                fields.push_str(&value.unwrap_or_else(|| format!("<{name}></{name}>")));
            }
            write(&dir.join("card.xml"), &fields);
        }
        WRITE_DETAIL => write(&detail_path(card_id, xml), &data_fields(xml)),
        WRITE_BDATA => {
            write(&dir.join("bdata.xml"), &data_fields(xml));
            // written once per credit
            write(&dir.join("plays.txt"), &format!("{} {}", game_day(), play_count(card_id) + 1));
        }
        _ => log!("groovecoaster: card write type {data_type} acknowledged"),
    }
    OK
}

/// A card insert (the new player's registration), the game's document: the player saved, its
/// fields as the game sent them (`fcol3` is the game's version, 20601: a card without it is a
/// RHYTHMVADERS EX one, whose data the game offers to transfer).
pub(crate) fn register(card_id: &str, xml: &str) -> u32 {
    let new = data_fields(xml).replace("<achieve_status/>", "<achieve_status></achieve_status>");
    let time = now();
    write(&card_dir(card_id).join("card.xml"), &format!("{new}<created>{time}</created><modified>{time}</modified>"));
    log!("groovecoaster: card {card_id} registered (player {:?})", tag(&new, "player_name").unwrap_or(""));
    OK
}

/// The game day: days since 1601 of the local time, a day starting at 08:00.
fn game_day() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    const HOUR: u64 = 3600 * 10_000_000;
    let mut t = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let time = local_time();
    unsafe { windows_sys::Win32::System::Time::SystemTimeToFileTime(&time, &mut t) };
    let t = u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    t.saturating_sub(8 * HOUR) / (24 * HOUR)
}

/// The credits a card played in the current game day (the card server's `PlayInfo.php`).
pub(crate) fn play_count(card_id: &str) -> u32 {
    let text = read(&card_dir(card_id).join("plays.txt")).unwrap_or_default();
    let mut words = text.split_whitespace();
    let day = words.next().and_then(|w| w.parse::<u64>().ok());
    let plays = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    if day == Some(game_day()) { plays } else { 0 }
}

/// The song records of a card (`detail_<pcol1>_...`) of one kind, with their files.
fn details(dir: &Path, pcol1: u32) -> Vec<(PathBuf, String)> {
    let prefix = format!("detail_{pcol1}_");
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .filter_map(|e| read(&e.path()).map(|text| (e.path(), text)))
        .collect()
}

/// The folders of the registered cards, with their ids.
fn cards() -> Vec<(String, PathBuf)> {
    std::fs::read_dir(card_dir(""))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("card.xml").exists())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect()
}

/// The score ranking of the cabinet's cards, best first: card id and record. A card's score is the
/// sum of its songs' best scores (records 21, `score_ui1`); of the songs played in the last 30
/// days when `monthly`. Its avatar and title are those of its record 0.
fn score_ranks(monthly: bool) -> Vec<(String, String)> {
    const MONTH: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 3600);
    let recent = |path: &Path| {
        let age = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        age.is_none_or(|age| age <= MONTH)
    };
    let mut ranks: Vec<(i64, String, String)> = cards()
        .into_iter()
        .filter_map(|(id, dir)| {
            let songs: Vec<i64> =
                details(&dir, 21).iter().filter(|(path, _)| !monthly || recent(path)).map(|(_, d)| number(d, "score_ui1")).collect();
            if songs.is_empty() {
                return None;
            }
            let score: i64 = songs.iter().sum();
            let card = read(&dir.join("card.xml"))?;
            let look = read(&dir.join("detail_0_0_0.xml")).unwrap_or_default();
            // the name as the game wrote it: already escaped
            let fields = format!(
                "<score_bi1>{score}</score_bi1><score_i1>{}</score_i1><fcol2>{}</fcol2><fcol1>{}</fcol1><pref_id>{TENPO_ID}</pref_id><pref>nesys</pref><area_id>1</area_id><area>Local</area><last_play_tenpo_id>{TENPO_ID}</last_play_tenpo_id><tenpo_name>LOCAL</tenpo_name><title>Title</title>",
                number(&look, "score_i1"),
                number(&look, "fcol2"),
                number(&look, "fcol1"),
            );
            let name = tag(&card, "player_name").unwrap_or("");
            Some((score, id.clone(), format!("<card_id>{id}</card_id><player_name>{name}</player_name>\0{fields}")))
        })
        .collect();
    ranks.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranks
        .into_iter()
        .enumerate()
        .map(|(i, (_, id, record))| {
            let rank = i + 1;
            (id, record.replace('\0', &format!("<rank>{rank}</rank><rank2>{rank}</rank2>")))
        })
        .collect()
}

/// The most played songs of the cabinet's cards (records 20, `score_ui1`), then the other songs in
/// an order that changes: the game drops the songs it does not offer before it wants 30 of them.
fn play_ranks() -> Vec<String> {
    let mut plays = std::collections::HashMap::<i64, i64>::new();
    for (_, dir) in cards() {
        for (_, d) in details(&dir, 20) {
            *plays.entry(number(&d, "pcol2")).or_default() += number(&d, "score_ui1");
        }
    }
    let seed = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() } | 1;
    let mut order: Vec<(i64, u32, &Song)> = songs()
        .iter()
        .filter(|s| s.levels != [0; 4])
        .map(|s| (plays.get(&i64::from(s.id)).copied().unwrap_or(0), s.id.wrapping_mul(0x9E37_79B1).wrapping_mul(seed).rotate_left(13), s))
        .collect();
    order.sort_by_key(|(count, mix, _)| (std::cmp::Reverse(*count), *mix));
    order
        .into_iter()
        .enumerate()
        .map(|(i, (count, _, s))| {
            format!(
                "<rank>{0}</rank><rank2>{0}</rank2><prev_rank>0</prev_rank><prev_rank2>0</prev_rank2><pcol1>{1}</pcol1><score_bi1>{count}</score_bi1><title>{2}</title><artist>{3}</artist>",
                i + 1,
                s.id,
                escape(&s.title),
                escape(&s.artist)
            )
        })
        .collect()
}

/// A ranking request (NESYS 0x13): its `cmd_type` and parameter, a document whose data may name a
/// card (its own rank only). `None` for a ranking the server does not know.
pub(crate) fn ranking(kind: u32, param: &str) -> Option<Vec<u8>> {
    let card = number(tag(param, "data").unwrap_or(""), "card_id");
    let (list, table) = match kind {
        RANK_GLOBAL => ("score_rank", "GlobalScoreRank"),
        RANK_W_SCORE => ("w_score_rank", "GlobalScoreRank"),
        RANK_SHOP => ("t_score_rank", "CardTenpoScoreRank"),
        RANK_W_SHOP => ("w_t_score_rank", "TenpoScoreRank"),
        RANK_MONTHLY => ("m_score_rank", "MonthlyScoreRank"),
        RANK_PLAY_NUM => ("play_num_rank", "PlayNumRank"),
        RANK_W_PLAY_NUM => ("w_play_num_rank", "PlayNumRank"),
        RANK_EVENT => ("event_rank", "EventRank"),
        _ => {
            log!("groovecoaster: ranking {kind} not answered");
            return None;
        }
    };
    let rows: Vec<String> = match kind {
        RANK_EVENT => Vec::new(),
        RANK_PLAY_NUM => play_ranks(),
        RANK_W_PLAY_NUM => play_ranks().into_iter().take(RANK_ROWS).collect(),
        _ => score_ranks(kind == RANK_MONTHLY)
            .into_iter()
            .filter(|(id, _)| card == 0 || id.parse() == Ok(card))
            .map(|(_, record)| record)
            .take(RANK_ROWS)
            .collect(),
    };
    log!("groovecoaster: ranking {kind} ({list}) card {card}: {} rows", rows.len());
    let status = element(
        "ranking_status",
        &format!(
            "<table_name>{table}</table_name><start_date>{0}</start_date><end_date>{0}</end_date><status>{1}</status><rows>{2}</rows>",
            format!("{} 00:00:00", now()[..10].replace('-', "/")),
            u32::from(kind != RANK_EVENT),
            rows.len()
        ),
    );
    Some(document(&format!("{}{status}", records(list, rows.into_iter()))))
}

fn local_time() -> windows_sys::Win32::Foundation::SYSTEMTIME {
    unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    }
}

/// The local time, `yyyy-mm-dd hh:mm:ss`.
fn now() -> String {
    let t = local_time();
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}
