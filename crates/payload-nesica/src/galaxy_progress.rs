//! Hoshi to Tsubasa no Paradox's game server (`galaxy_server.rs`): the player's ranks, the
//! partners' affinity and the quests' rewards, by the arcade's own tables.
//!
//! * Ranks (`Rank`, the national battle's and the 2 on 2's): a battle gives rank points
//!   (`BattleResultRankPoint`, plus `BattleBonusRankPoint` by the score a minute over the stage's
//!   `AvgMinuteScore`; an intrusion a tenth, `BattleRankPointConf`; a boss `BossRankPoint`; the 2
//!   on 2 `RankPoint2on2`). The rank is the first one whose `RequiredPoint` is above the points,
//!   as the game computes it (`URankPointWork::GetRankByPoint`); a new rank starts at its
//!   `InitialPoint`. The lowest one is G1 (3). A good score in a beginner rank goes to the next
//!   one (`SkipRank`).
//!   The beginner ranks are skipped by the game itself (`battle/skip_rank`, after the result
//!   screen, `SkipRank`), its answer the promotion's rewards. The game's saves carry the rank it
//!   had when it read the profile: never taken from them. (Not given: `BattleAdvantageRankPoint`,
//!   0-300 points for the weaker team: the battle's record has no such field.)
//! * Affinity (`BuddyIntimacy`): `BattleIntimacyConstant` a battle, plus `BattleIntimacyBonus`
//!   for the bonus points (a win, the place in the team, the nice plays) and the high five, times
//!   the home rate (5, the game's own table the same: `home_table`). A level reached gives its
//!   reward (`BuddyIntimacyReward`: titles, partner skills, win poses).
//! * Quests: the game orders them, counts them and marks them cleared (status 400,
//!   `UQuestWork::SetQuestClear`), saved with `game_data/save`; `quest/reward/get` pays
//!   (`QuestReward`: the first clear's reward, then the repeat one) and marks them done (401).

use wal_payload_common::json::Json;
use wal_payload_common::log;

use crate::galaxy_items::{add, expand, find, float, grant, has, list, list_mut, parsed, push, set_item, state, total};
use crate::galaxy_server::{datetime, now, number};
use crate::galaxy_tables::table;

/// The player's rank fields: only a battle or `battle/skip_rank` change them.
pub(crate) const RANK_FIELDS: [&str; 6] = ["rank_id", "rank_point", "max_rank_id", "rank_id_2on2", "rank_point_2on2", "max_rank_id_2on2"];

/// A quest's / mission's status: cleared (its reward to take), done (its reward taken).
pub(crate) const CLEARED: u64 = 400;
pub(crate) const DONE: u64 = 401;
const ORDERED: u64 = 201;

/// Whether a battle's result is a win.
pub(crate) fn won(b: &Json) -> bool {
    matches!(b.s("battle_result").trim().to_ascii_lowercase().as_str(), "win" | "won")
}

/// The training and tutorial modes: no rank, no affinity.
fn training(b: &Json) -> bool {
    matches!(number(b, "mode_id"), 2 | 3 | 4 | 10 | 11 | 12 | 32 | 33)
}

/// The player's own entry of the battle's players.
fn own_entry(b: &Json, duo: bool) -> Json {
    let id = number(b, "player_id");
    let players = parsed(b.get(if duo { "players_2on2" } else { "players" }));
    players.items().iter().find(|p| number(p, "player_id") == id).cloned().unwrap_or(Json::Null)
}

/// Whether the battle counts for the rank and the affinity (not a training one, not left).
pub(crate) fn counts(b: &Json, duo: bool) -> bool {
    !training(b) && number(&own_entry(b, duo), "is_retire") == 0
}

/// The player's place in its team by the score (1 the best; 0 unknown).
fn place(b: &Json, duo: bool) -> u64 {
    let n = number(&own_entry(b, duo), "score_rank");
    if n != 0 {
        return n;
    }
    let detail = parsed(b.get(if duo { "detail_2on2" } else { "detail" }));
    detail.get("etc").map_or(0, |e| number(e, "score_rank"))
}

// ---- ranks ----

fn suffix(duo: bool) -> &'static str {
    if duo { "_2on2" } else { "" }
}

/// The lowest rank (G1): below it are the arcade's first plays.
const FIRST_RANK: u64 = 3;

/// The rank `points` give, from `rank` (`GetRankByPoint`), and the points then.
fn rank_of(rank: u64, points: i64, duo: bool) -> (u64, i64) {
    let t = table("Rank");
    let s = suffix(duo);
    let (initial, required) = (format!("InitialPoint{s}"), format!("RequiredPoint{s}"));
    let id = |row: &[String]| t.num(row, "Id").max(0) as u64;
    let Some(last) = t.rows.last() else { return (rank, points) };
    let row = t.rows.iter().find(|row| id(row) >= FIRST_RANK && t.num(row, &required) > points).unwrap_or(last);
    let new = id(row);
    // a new rank starts at its first point, the lowest one never goes under it
    let points = if new > rank || new == FIRST_RANK && rank <= FIRST_RANK { points.max(t.num(row, &initial)) } else { points };
    (new, points.min(t.num(last, &required)))
}

/// The player's ranks inside the table's range (a new player's: the lowest one).
pub(crate) fn valid_ranks(r: &mut Json) {
    for duo in [false, true] {
        let s = suffix(duo);
        let Some((rank, points)) = r.get("player").map(|p| (number(p, &format!("rank_id{s}")), number(p, &format!("rank_point{s}")) as i64)) else { return };
        if rank < FIRST_RANK {
            let (rank, points) = rank_of(FIRST_RANK, points, duo);
            set_rank(r, duo, rank, points);
        }
    }
}

/// The rank points a battle gives: all of them, and the result's own part.
fn rank_points(b: &Json, duo: bool, boss: bool, rank: u64) -> (i64, i64) {
    let win = won(b);
    if !win && matches!(b.s("battle_result").trim(), "draw" | "tie") {
        return (0, 0);
    }
    if boss {
        let t = table("BossRankPoint");
        let difficulty = match number(b, "boss_difficulty_id") {
            0 => crate::galaxy_match::boss_difficulty() as i64,
            n => n as i64,
        };
        let grade = match number(b, "boss_score_rank_id") {
            0 => boss_grade(b),
            n => n as i64,
        };
        let points = t
            .find("RankId", rank as i64)
            .find(|row| t.num(row, "BossDifficultyId") == difficulty && t.num(row, "BossScoreRankId") == grade)
            .map_or(0, |row| t.num(row, "GainedRankPoint"));
        return (points, 0);
    }
    let place = place(b, duo);
    if duo {
        // the arcade's evaluation (0-11) is not in the battle's record: the winners' places
        // the best ones, then the losers'
        let place = if (1..=4).contains(&place) { place as i64 } else { 3 };
        let evaluation = if win { 12 - place } else { 4 - place };
        let t = table("RankPoint2on2");
        let points = t.find("RankId", rank as i64).find(|row| t.num(row, "EvalPoint") == evaluation).map_or(0, |row| t.num(row, "RankPoint"));
        return (points, 0);
    }
    // a good score in the beginner ranks: straight to the next one
    let t = table("SkipRank");
    let score = total(Some(&parsed(b.get("score"))));
    if let Some(row) = t.find("RankId", rank as i64).find(|row| t.num(row, "GameModeId") == 0 && score >= t.num(row, "SkipTotalScore")) {
        return (t.num(row, "GainedRankPoint"), 0);
    }
    let burst = if number(b, "burst_group_id") > 0 { "True" } else { "False" };
    let result = if win { 1 } else { 2 };
    let t = table("BattleResultRankPoint");
    let place = if (1..=8).contains(&place) { place as i64 } else { 8 };
    let base = t
        .find("BattleResultId", result)
        .find(|row| t.cell(row, "IsBurst") == burst && t.num(row, "OrderId") == place)
        .map_or(0, |row| t.num(row, "BattleResultRankPoint"));
    let mut points = base;
    // the score a minute over the stage's average one at this rank (a stage without one: the
    // first stage's)
    let average = average_score(number(b, "stage_id"), rank);
    if average > 0 {
        let rate = float(parsed(b.get("score")).get("minute")) / average as f64;
        let t = table("BattleBonusRankPoint");
        let step = |row: &[String]| t.cell(row, "ClearRate").trim().parse::<f64>().unwrap_or(f64::MAX);
        // (rows by decreasing rate)
        points += t
            .find("RankId", rank as i64)
            .find(|row| t.num(row, "BattleResultId") == result && t.cell(row, "IsBurst") == burst && rate >= step(row))
            .map_or(0, |row| t.num(row, "BattleBonusRankPoint"));
    }
    // (the best placed winners lose none)
    let t = table("BattleOrderRankPoint");
    let lowest = t
        .find("RankId", rank as i64)
        .find(|row| t.num(row, "BattleResultId") == result && t.num(row, "OrderId") == place)
        .map(|row| t.num(row, "LowestRankPoint"));
    points = points.max(lowest.unwrap_or(i64::MIN));
    if b.s("battle_type") == "intrude" {
        let t = table("BattleRankPointConf");
        let rate = t.rows.first().and_then(|row| t.cell(row, "IntrudeRate").trim().parse::<f64>().ok()).unwrap_or(1.0);
        points = (points as f64 * rate) as i64;
    }
    (points, base)
}

/// A boss battle's grade (10 the best) by its score (`BossScorePoint`).
fn boss_grade(b: &Json) -> i64 {
    let (boss, score) = (number(b, "stage_id") as i64 - 300_001, total(Some(&parsed(b.get("score")))));
    let t = table("BossScorePoint");
    t.find("BossModeIdx", boss).filter(|row| score >= t.num(row, "Score")).map(|row| t.num(row, "ScoreRankId")).min().unwrap_or(0)
}

/// The national stage whose averages serve the ones without (stage 10000).
const AVERAGE_STAGE: i64 = 10100;

/// The arcade's average score a minute on a stage at a rank (0: none).
pub(crate) fn average_score(stage: u64, rank: u64) -> i64 {
    let t = table("AvgMinuteScore");
    let on = |stage: i64| t.find("StageId", stage).find(|row| t.num(row, "RankId") == rank as i64).map(|row| t.num(row, "AvgMinuteScore"));
    on(stage as i64).or_else(|| on(AVERAGE_STAGE)).unwrap_or(0)
}

/// The player's rank in a mode.
pub(crate) fn rank(r: &Json, duo: bool) -> u64 {
    r.get("player").map_or(FIRST_RANK, |p| number(p, &format!("rank_id{}", suffix(duo))).max(FIRST_RANK))
}

fn set_rank(r: &mut Json, duo: bool, rank: u64, points: i64) {
    let s = suffix(duo);
    if let Some(p) = r.get_mut("player") {
        p.set(&format!("rank_id{s}"), Json::num(rank));
        p.set(&format!("rank_point{s}"), Json::num(points));
        let max = format!("max_rank_id{s}");
        let best = number(p, &max).max(rank);
        p.set(&max, Json::num(best));
    }
}

/// The rewards of the ranks reached (`RankReward`) and of the rank points (`RankPointReward`)
/// not given yet, given (none for the lowest rank, everyone's).
fn rank_rewards(r: &mut Json, duo: bool, update: &mut Json) -> (Vec<Json>, Vec<Json>) {
    let mode = i64::from(duo);
    let s = suffix(duo);
    let player = r.get("player").cloned().unwrap_or(Json::Null);
    let mut give = |name: &str, column: &str, reached: i64, key: &str| {
        let t = table(name);
        let mut given = Vec::new();
        for row in t.find("GameModeId", mode).filter(|row| t.num(row, column) <= reached && (column != "RankId" || t.num(row, column) > FIRST_RANK as i64)) {
            let id = t.num(row, "RewardId").max(0) as u64;
            let key = format!("{key}-{mode}-{id}");
            if has(r, "paid", &key) {
                continue;
            }
            push(r, "paid", key.as_str().into());
            for one in expand(id, 0) {
                grant(r, one, update);
            }
            given.push(Json::num(id));
        }
        given
    };
    let ranks = give("RankReward", "RankId", number(&player, &format!("max_rank_id{s}")).max(1) as i64, "rank");
    let points = give("RankPointReward", "RankPoint", number(&player, &format!("rank_point{s}")) as i64, "rank-point");
    (ranks, points)
}

/// What a battle changed, for its answer.
#[derive(Default)]
pub(crate) struct Gains {
    /// The rank points' part of the result itself, and whether the points changed.
    pub(crate) base: i64,
    pub(crate) changed: bool,
    pub(crate) rank_rewards: Vec<Json>,
    pub(crate) point_rewards: Vec<Json>,
    pub(crate) affinity_rewards: Vec<Json>,
}

/// A battle's rank points and affinity (`update` gets the items changed).
pub(crate) fn battle(r: &mut Json, b: &Json, duo: bool, boss: bool, buddy: u64, update: &mut Json) -> Gains {
    let mut gains = Gains::default();
    if !counts(b, duo) {
        return gains;
    }
    valid_ranks(r);
    let before = rank(r, duo);
    let had = r.get("player").map_or(0, |p| number(p, &format!("rank_point{}", suffix(duo)))) as i64;
    let (points, base) = rank_points(b, duo, boss, before);
    let (after, now_points) = rank_of(before, (had + points).max(0), duo);
    set_rank(r, duo, after, now_points);
    gains.base = base;
    gains.changed = now_points != had;
    (gains.rank_rewards, gains.point_rewards) = rank_rewards(r, duo, update);
    log!("galaxy: rank{} {before} -> {after}, points {had} -> {now_points}", suffix(duo));
    gains.affinity_rewards = affinity(r, b, duo, buddy, update);
    gains
}

/// `battle/skip_rank`: the player promoted to `rank_id` (`is_2on2`: the 2 on 2's) with
/// `rank_point` inside that rank's range (`Rank`); never lowered. The promotion's rewards.
pub(crate) fn skip_rank(r: &mut Json, f: &Json) -> Json {
    let duo = matches!(f.s("is_2on2"), "1" | "true");
    let s = suffix(duo);
    let (id, points) = (number(f, "rank_id"), number(f, "rank_point") as i64);
    let t = table("Rank");
    let in_range = t.find("Id", id as i64).next().is_some_and(|row| {
        (t.num(row, &format!("InitialPoint{s}"))..=t.num(row, &format!("RequiredPoint{s}"))).contains(&points)
    });
    let mut update = Json::obj();
    let (mut ranks, mut rewards) = (Vec::new(), Vec::new());
    if in_range {
        if id > rank(r, duo) {
            set_rank(r, duo, id, points);
        }
        (ranks, rewards) = rank_rewards(r, duo, &mut update);
        log!("galaxy: skipped to rank {id}{s} ({points} points)");
    }
    Json::obj()
        .with("result", Json::num(u8::from(in_range)))
        .with("rank_up_reward_ids", ranks)
        .with("rank_point_reward_ids", rewards)
        .with("update_items", update)
}

// ---- the partners' affinity ----

/// A partner as the game first saves it (its default skill and win poses).
fn new_buddy(id: u64) -> Json {
    let skills = table("BuddySkillDataEquip");
    let skill = skills.find("BuddyId", id as i64).find(|row| skills.cell(row, "IsDefault") == "True").map_or(0, |row| skills.num(row, "SkillId"));
    let poses = table("BuddyWinPose");
    let pose = |mode: i64| {
        poses
            .find("BuddyId", id as i64)
            .find(|row| poses.num(row, "GameModeId") == mode && poses.num(row, "HasFlag") == 1)
            .map_or(0, |row| poses.num(row, "WinPoseId"))
    };
    let mut b = Json::obj().with("buddy_id", Json::num(id)).with("intimacy_level_id", Json::num(1)).with("intimacy", Json::num(0));
    for (k, v) in [("skill_id1", skill), ("skill_id2", 0), ("skill_id3", 0), ("win_pose_id", pose(0)), ("win_pose_2on2_id", pose(1))] {
        b.set(k, Json::num(v));
    }
    for k in ["use_count", "login_days", "use_time", "memorial_login_days", "winning_streaks", "winning_streaks_2on2", "high_touch_continue_count"] {
        b.set(k, Json::num(0));
    }
    b.with("status", Json::num(4)).with("is_first", false)
}

/// Home play's affinity rate, every battle of the day alike: also in the table the game downloads
/// (`home_table`), whose own rate falls from the day's fifth battle.
const AFFINITY_RATE: i64 = 5;
/// The high five with the partner after a battle, in affinity points.
const HIGH_FIVE: i64 = 2;

/// The affinity rate now (`BattleIntimacyMag`: the arcade's events).
fn affinity_rate() -> i64 {
    let time = datetime(now());
    let events = table("BattleIntimacyMag");
    let event = events
        .rows
        .iter()
        .filter(|row| events.cell(row, "BeginAt") <= time.as_str() && time.as_str() < events.cell(row, "EndAt"))
        .map(|row| events.num(row, "Mag"))
        .max();
    AFFINITY_RATE * event.unwrap_or(1).max(1)
}

/// A data table as the game downloads it, for home play: the affinity's one rate, the event
/// quests (their `QuestRelease` dates over since 2020) open.
pub(crate) fn home_table(name: &str, text: Vec<u8>) -> Vec<u8> {
    let edit: fn(&mut [&[u8]]) = match name.to_ascii_lowercase().as_str() {
        "battleintimacybattlecountmag.csv" => |cells| {
            if let Some(c) = cells.get_mut(2) {
                *c = b"5";
            }
        },
        // QuestReleaseItemId 11 from, 12 to a time
        "questrelease.csv" => |cells| match cells.get(3) {
            Some(&b"11") if cells.len() > 5 => cells[5] = b"2010-01-01 00:00:00",
            Some(&b"12") if cells.len() > 5 => cells[5] = b"2037-12-31 23:59:59",
            _ => {}
        },
        _ => return text,
    };
    let mut out = Vec::with_capacity(text.len() + 1024);
    for (i, line) in text.split_inclusive(|c| *c == b'\n').enumerate() {
        let body = line.strip_suffix(b"\n").map_or(line, |l| l.strip_suffix(b"\r").unwrap_or(l));
        if i == 0 || body.is_empty() {
            out.extend_from_slice(line);
            continue;
        }
        let mut cells: Vec<&[u8]> = body.split(|c| *c == b',').collect();
        edit(&mut cells);
        out.extend_from_slice(&cells.join(&b','));
        out.extend_from_slice(&line[body.len()..]);
    }
    out
}

/// The high five's result of a battle (`success`, `failed`, `other`).
fn high_five(b: &Json, duo: bool) -> String {
    let detail = parsed(b.get(if duo { "detail_2on2" } else { "detail" }));
    parsed(detail.get("action_count")).s("high_touch_type").to_string()
}

/// The partner's affinity raised by a battle, the rewards of the levels reached given.
fn affinity(r: &mut Json, b: &Json, duo: bool, buddy: u64, update: &mut Json) -> Vec<Json> {
    let levels = table("BuddyIntimacy");
    let rows: Vec<(i64, i64)> = levels.find("BuddyID", buddy as i64).map(|row| (levels.num(row, "InitialIntimacyLevel"), levels.num(row, "InitialIntimacyVal"))).collect();
    let Some(&(_, last)) = rows.last() else { return Vec::new() };
    let win = won(b);
    let first = |t: &str, column: &str| {
        let t = table(t);
        t.rows.first().map_or(0, |row| t.num(row, column))
    };
    let places = table("BattleIntimacyScoreRankBonus");
    let mut bonus = places.find("ScoreRank", place(b, duo) as i64).next().map_or(0, |row| places.num(row, "BonusPoint"));
    if win {
        bonus += first("BattleIntimacyConstant", "WinBonusPoint");
    }
    let nice = parsed(b.get("nice_play_ids")).items().len() as i64;
    let plays = table("BattleIntimacyNicePlayBonus");
    bonus += plays.rows.iter().filter(|row| nice >= plays.num(row, "NicePlayCount")).map(|row| plays.num(row, "BonusPoint")).sum::<i64>();
    let points = table("BattleIntimacyBonus");
    let gained = first("BattleIntimacyConstant", "BaseGainedIntimacy") + points.find("BonusPoint", bonus).next().map_or(0, |row| points.num(row, "GainedIntimacy"));
    let touch = high_five(b, duo);
    let gained = (gained + if touch == "success" { HIGH_FIVE } else { 0 }) * affinity_rate();

    if find(list_mut(r, "buddies"), &[("buddy_id", buddy)]).is_none() {
        list_mut(r, "buddies").push(new_buddy(buddy));
    }
    let Some(e) = find(list_mut(r, "buddies"), &[("buddy_id", buddy)]) else { return Vec::new() };
    let had = number(e, "intimacy") as i64;
    let level = (number(e, "intimacy_level_id") as i64).max(1);
    let value = (had + gained).min(last).max(had);
    let reached = rows.iter().filter(|(_, start)| *start <= value).map(|(l, _)| *l).max().unwrap_or(1).max(level);
    e.set("intimacy", Json::num(value));
    e.set("intimacy_level_id", Json::num(reached));
    let streak = format!("winning_streaks{}", suffix(duo));
    let n = if win { number(e, &streak) + 1 } else { 0 };
    e.set(&streak, Json::num(n));
    match touch.as_str() {
        "success" => e.set("high_touch_continue_count", Json::num(number(e, "high_touch_continue_count") + 1)),
        "failed" => e.set("high_touch_continue_count", Json::num(0)),
        _ => {}
    }
    e.set("is_first", false);
    let row = e.clone();
    set_item(update, "buddies", &["buddy_id"], Some(row));
    log!("galaxy: partner {buddy}: affinity {had} -> {value}, level {level} -> {reached}");

    let rewards = table("BuddyIntimacyReward");
    let ids: Vec<u64> = rewards
        .find("BuddyId", buddy as i64)
        .filter(|row| (level + 1..=reached).contains(&rewards.num(row, "LevelId")))
        .map(|row| rewards.num(row, "RewardId").max(0) as u64)
        .collect();
    for id in &ids {
        for one in expand(*id, 0) {
            grant(r, one, update);
        }
    }
    ids.into_iter().map(Json::num).collect()
}

/// What the game needs of every player besides the registration's items: all the
/// partners, their 2 on 2 poses, the options.
pub(crate) fn starting_partners(r: &mut Json) {
    let t = table("BuddyBasic");
    for row in t.rows.iter().filter(|row| row.last().is_some_and(|c| c.trim() == "True")) {
        let id = t.num(row, "BuddyId").max(0) as u64;
        if find(list_mut(r, "buddies"), &[("buddy_id", id)]).is_none() {
            list_mut(r, "buddies").push(new_buddy(id));
        }
        let poses = table("BuddyWinPose");
        for pose in poses.find("BuddyId", id as i64).filter(|p| poses.cell(p, "IsDefault") == "True" && poses.num(p, "GameModeId") == 1) {
            add(r, "buddy_win_poses", &[("buddy_id", id), ("win_pose_id", poses.num(pose, "WinPoseId") as u64)], &[("status", Json::num(4))]);
        }
    }
    // (the game's own spelling)
    for (key, v) in [
        ("language", 0),
        ("camera_control_parallel", 0),
        ("camera_control_vertical", 1),
        ("pedal_control", 0),
        ("chair_shake", 0),
        ("assist_control", 0),
        ("assist_show", 0),
        ("volume_bgm", 9),
        ("volume_se", 9),
        ("volume_voice", 9),
        ("vibration", 0),
        ("battle_log_show", 0),
        ("sorting_effect_display", 0),
        ("map_displa", 0),
        ("chaild_mode", 0),
    ] {
        if !list(r, "options").items().iter().any(|o| o.s("option_key") == key) {
            list_mut(r, "options").push(Json::obj().with("option_key", key).with("value_num", Json::num(v)));
        }
    }
}

/// The quests as the game is told them: the saved ones, then those the player may order
/// (`QuestRelease`: a quest cleared, an affinity level, a rank; event dates ignored), 200, or
/// see, 100. The game saves the list back: a quest never ordered nor cleared is told anew.
pub(crate) fn shown_quests(r: &Json) -> Json {
    let saved = list(r, "quests");
    let (quests, releases) = (table("QuestData"), table("QuestRelease"));
    let level = |buddy: u64| list(r, "buddies").items().iter().find(|b| number(b, "buddy_id") == buddy).map(|b| number(b, "intimacy_level_id") as i64);
    let cleared = |id: i64| saved.items().iter().any(|q| number(q, "quest_id") as i64 == id && number(q, "clear_count") > 0);
    let rank = rank(r, false) as i64;
    let started = |q: &&Json| number(q, "clear_count") > 0 || !matches!(number(q, "quest_status"), 0 | 100 | 101 | 200);
    let mut out: Vec<Json> = saved.items().iter().filter(started).cloned().collect();
    for row in quests.rows.iter().filter(|row| quests.cell(row, "IsDev") != "True") {
        let id = quests.num(row, "QuestId");
        let Some(level) = level(quests.num(row, "BuddyId").max(0) as u64) else { continue };
        if out.iter().any(|q| number(q, "quest_id") as i64 == id) {
            continue;
        }
        let open = |kind: Option<i64>| {
            releases.find("QuestId", id).filter(|c| kind.is_none_or(|k| releases.num(c, "QuestReleaseId") == k)).all(|c| {
                let value = releases.num(c, "IntValue");
                match releases.num(c, "QuestReleaseItemId") {
                    1 => cleared(value),
                    2 => level >= value,
                    3 => rank >= value,
                    _ => true,
                }
            })
        };
        let status = match (open(None), open(Some(1))) {
            (true, _) => 200u64,
            (_, true) => 100,
            _ => continue,
        };
        let mut q = Json::obj().with("quest_id", Json::num(id));
        for k in ["clear_count", "clear_num1", "clear_num2", "clear_num3"] {
            q.set(k, Json::num(0));
        }
        out.push(q.with("status", Json::num(2)).with("quest_status", Json::num(status)));
    }
    Json::Arr(out)
}

/// The partners' default skills owned (those of the partners the game saved).
pub(crate) fn default_skills(r: &mut Json) {
    let t = table("BuddySkillDataEquip");
    let buddies: Vec<u64> = list(r, "buddies").items().iter().map(|b| number(b, "buddy_id")).collect();
    for row in t.rows.iter().filter(|row| t.cell(row, "IsDefault") == "True") {
        let (buddy, skill) = (t.num(row, "BuddyId").max(0) as u64, t.num(row, "SkillId").max(0) as u64);
        if buddies.contains(&buddy) {
            add(r, "buddy_skills", &[("buddy_id", buddy), ("skill_id", skill)], &[("use_count", Json::num(0)), ("status", Json::num(4))]);
        }
    }
}

/// The selected partner's affinity (the card screen's).
pub(crate) fn selected_affinity(r: &Json) -> u64 {
    let id = r.get("player").map_or(0, |p| number(p, "buddy_id"));
    list(r, "buddies").items().iter().find(|b| number(b, "buddy_id") == id).map_or(0, |b| number(b, "intimacy"))
}

/// Whether a saved entry is older than the server's: a mission done, or a quest cleared before
/// its reward was taken (a quest ordered again comes with its new clear count).
pub(crate) fn stale(name: &str, old: &Json, entry: &Json) -> bool {
    match name {
        "missions" => number(old, "mission_status") == DONE,
        "quests" => {
            number(old, "quest_status") == DONE
                && number(entry, "quest_status") == CLEARED
                && entry.get("clear_count").is_some()
                && number(entry, "clear_count") < number(old, "clear_count")
        }
        _ => false,
    }
}

/// The missions whose reward was taken marked done (records made when they stayed cleared).
pub(crate) fn claimed_missions(r: &mut Json) {
    let claims = state(r).a("claims").to_vec();
    for m in list_mut(r, "missions") {
        let id = number(m, "mission_id").to_string();
        if claims.iter().any(|c| matches!(c, Json::Str(s) if *s == id)) {
            m.set("mission_status", Json::num(DONE));
        }
    }
}

/// A saved entry's fields the server keeps: a partner's affinity (raised only by battles) and a
/// quest's clear count are never lowered by a save made before them.
pub(crate) fn keep_earned(name: &str, old: &Json, entry: &mut Json) {
    let keys: &[&str] = match name {
        "buddies" => &["intimacy", "intimacy_level_id"],
        "quests" => &["clear_count"],
        _ => return,
    };
    for k in keys {
        if entry.get(k).is_some() {
            let v = number(old, k).max(number(entry, k));
            entry.set(k, Json::num(v));
        }
    }
}

// ---- quests ----

/// `quest/reward/get`: a cleared quest's rewards (`quest_id`), the first clear's or the repeat
/// one's; asked again for the same clear (its answer lost): the quest as it is, nothing given.
pub(crate) fn quest_reward(r: &mut Json, f: &Json) -> Json {
    let id = number(f, "quest_id");
    let reply = |result: u8, update: Json, quests: Vec<Json>| {
        Json::obj()
            .with("result", Json::num(result))
            .with("intimacy_reward_ids", Vec::<Json>::new())
            .with("update_items", update)
            .with("update_quests", quests)
    };
    let Some(quest) = find(list_mut(r, "quests"), &[("quest_id", id)]) else {
        log!("galaxy: quest {id} not saved: no reward");
        return reply(0, Json::obj(), Vec::new());
    };
    match number(quest, "quest_status") {
        // (cleared in the quest menu itself: not saved yet)
        CLEARED | ORDERED => {}
        DONE => return reply(1, Json::obj(), vec![quest.clone()]),
        _ => return reply(0, Json::obj(), Vec::new()),
    }
    let clears = number(quest, "clear_count");
    quest.set("clear_count", Json::num(clears + 1));
    quest.set("quest_status", Json::num(DONE));
    quest.set("status", Json::num(4));
    let row = quest.clone();
    let t = table("QuestReward");
    let first = if clears == 0 { "True" } else { "False" };
    let ids: Vec<u64> = t.find("QuestId", id as i64).filter(|row| t.cell(row, "IsFirstTime") == first).map(|row| t.num(row, "RewardId").max(0) as u64).collect();
    let mut update = Json::obj();
    for one in ids.iter().flat_map(|id| expand(*id, 0)) {
        grant(r, one, &mut update);
    }
    log!("galaxy: quest {id} cleared ({} times): rewards {ids:?}", clears + 1);
    reply(1, update, vec![row])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::galaxy_tables::set;

    // (rows of the arcade's tables)
    fn tables() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            for (name, text) in [
                (
                    "Rank",
                    "---,Id,InitialPoint,RequiredPoint,RankTypeId,InitialPoint_2on2,RequiredPoint_2on2,RankTypeId_2on2\n\
                     1,1,0,20000,1,0,10000,1\n2,2,22000,40000,1,13000,20000,1\n3,3,42000,60000,1,23000,30000,1\n\
                     4,4,60000,80000,2,33000,40000,2\n5,5,90000,110000,2,43000,50000,2\n",
                ),
                ("RankReward", "---,RankId,RewardId,GameModeId\n1,2,4020021,0\n2,4,1000100,0\n3,2,1000100,1\n"),
                ("RankPointReward", "---,RankPoint,RewardId,GameModeId\n1,39999,3000044,0\n"),
                ("BattleResultRankPoint", "---,BattleResultId,IsBurst,OrderId,BattleResultRankPoint\n1,1,False,1,800\n2,1,False,8,800\n3,2,False,1,0\n"),
                (
                    "BattleBonusRankPoint",
                    "---,RankId,BattleResultId,IsBurst,ClearRate,BattleBonusRankPoint\n1,4,1,False,1.5,19200\n2,4,1,False,1,6200\n3,4,1,False,0,-800\n4,5,2,False,0,-3000\n",
                ),
                ("BattleRankPointConf", "---,IntrudeRate,CorrTypeId\n1,0.1,1\n"),
                ("AvgMinuteScore", "---,StageId,RankId,AvgMinuteScore\n1,10100,1,0\n2,10100,4,1000\n3,10100,5,1000\n"),
                ("SkipRank", "---,RankId,SkipTotalScore,SkipRankId,GainedRankPoint,GameModeId\n1,3,2000,4,10000,0\n"),
                ("BossRankPoint", "---,BossDifficultyId,RankId,BossScoreRankId,GainedRankPoint\n1,10,2,10,20000\n"),
                ("RankPoint2on2", "---,RankId,EvalPoint,RankPoint\n1,1,11,10000\n2,1,3,5000\n"),
                (
                    "Reward",
                    "---,RewardId,ItemTypeId,ItemId,ItemName,Count\n1,1000100,1,1,CP,100\n2,1000020,1,1,CP,20\n3,3000044,3,44,w,1\n\
                     4,4020021,4,20021,p,1\n5,7000024,7,24,t,1\n6,8001016,8,1016,s,1\n",
                ),
                ("RobotPartDesign", "---,MechaPartDesignId,Name,MechaId,PartId,DesignId\n1,20021,x,2,1,1\n"),
                ("BuddyIntimacy", "---,BuddyID,InitialIntimacyLevel,InitialIntimacyRank,InitialIntimacyVal,RequiredIntimacyVal\n1,1,1,1,0,500\n2,1,2,1,500,1000\n3,1,3,1,1000,999999\n"),
                ("BuddyIntimacyReward", "---,BuddyId,LevelId,RewardId\n1,1,2,7000024\n2,1,3,8001016\n"),
                ("BuddySkillDataEquip", "---,Id,SkillId,BuddyId,IsDefault,SkillLearning\n0,1000,0,1,False,\n1,1003,3,1,True,\n2,1016,16,1,False,\n"),
                ("BuddyWinPose", "---,BuddyId,WinPoseId,HasFlag,GameModeId\n1,1,1,1,0\n2,1,101,1,1\n"),
                ("BattleIntimacyConstant", "---,BaseGainedIntimacy,WinBonusPoint\n1,20,1\n"),
                ("BattleIntimacyBonus", "---,BonusPoint,GainedIntimacy\n1,1,2\n2,2,4\n3,3,6\n"),
                ("BattleIntimacyScoreRankBonus", "---,ScoreRank,BonusPoint\n1,1,1\n2,2,1\n"),
                ("BattleIntimacyNicePlayBonus", "---,NicePlayCount,BonusPoint\n1,30,1\n"),
                ("BattleIntimacyMag", "---,BeginAt,EndAt,Mag\n1,2018-11-21 08:00:00,2037-12-31 06:00:00,1\n2,2019-05-15 08:00:00,2019-05-29 06:00:00,2\n"),
                ("BattleIntimacyBattleCountMag", "---,BattleCount,Mag\n1,1,1\n2,2,0.5\n"),
                ("QuestData", "---,QuestId,BuddyId,IsDev\n1,1001,1,False\n2,1058,1,False\n3,1059,1,False\n4,2001,2,False\n"),
                (
                    "QuestRelease",
                    "---,QuestId,QuestReleaseId,QuestReleaseItemId,IntValue,TimeValue\n1,1001,1,3,5,\n2,1059,1,11,0,2019-08-07 06:00:00\n3,1059,2,1,1058,\n",
                ),
                ("QuestReward", "---,QuestId,IsFirstTime,RewardId\n1,1001,True,1000100\n2,1001,False,1000020\n"),
            ] {
                set(name, text);
            }
        });
    }

    fn player(rank: u64, points: u64) -> Json {
        let p = Json::obj().with("player_id", Json::num(7)).with("buddy_id", Json::num(1)).with("rank_id", Json::num(rank)).with("rank_point", Json::num(points));
        Json::obj().with("player", p.with("max_rank_id", Json::num(rank)))
    }

    fn fight(result: &str, minute: u64) -> Json {
        Json::obj()
            .with("player_id", "7")
            .with("match_id", "5")
            .with("mode_id", "1")
            .with("stage_id", "10100")
            .with("battle_result", result)
            .with("score", format!("{{\"total\":3000,\"minute\":{minute}}}"))
            .with("players", "[{\"player_id\":7,\"score_rank\":1,\"is_retire\":false}]")
    }

    fn field(r: &Json, key: &str) -> u64 {
        number(r.get("player").unwrap(), key)
    }

    #[test]
    fn rank_up_and_down() {
        tables();
        assert_eq!(rank_of(3, 800, false), (3, 42000));
        assert_eq!(rank_of(3, 60000, false), (4, 60000));
        assert_eq!(rank_of(4, 80000, false), (5, 90000));
        // under the rank's start: kept until the previous one's end
        assert_eq!(rank_of(5, 85000, false), (5, 85000));
        assert_eq!(rank_of(5, 79000, false), (4, 79000));
        assert_eq!(rank_of(4, 59000, false), (3, 59000));
        assert_eq!(rank_of(3, 0, false), (3, 42000));
        // the last one's points stop
        assert_eq!(rank_of(5, 500_000, false), (5, 110_000));
        assert_eq!(rank_of(3, 30000, true), (4, 33000));
    }

    #[test]
    fn battle_points() {
        tables();
        let mut r = player(4, 60000);
        let mut update = Json::obj();
        let g = battle(&mut r, &fight("win", 1600), false, false, 1, &mut update);
        assert_eq!((g.base, g.changed), (800, true));
        // 800 + 19200: the next rank, its start; the rewards of the ranks and points reached
        assert_eq!((field(&r, "rank_id"), field(&r, "rank_point"), field(&r, "max_rank_id")), (5, 90000, 5));
        assert_eq!(g.rank_rewards.len(), 1);
        assert_eq!(g.point_rewards.len(), 1);
        // a loss; no reward twice
        let g = battle(&mut r, &fight("lose", 100), false, false, 1, &mut update);
        assert_eq!(field(&r, "rank_point"), 87000);
        assert!(g.rank_rewards.is_empty() && g.point_rewards.is_empty());
        // an intrusion, a tenth; training and a battle left: nothing
        assert_eq!(rank_points(&fight("win", 1600).with("battle_type", "intrude"), false, false, 4).0, 2000);
        assert!(!counts(&fight("win", 1).with("mode_id", "2"), false));
        assert!(!counts(&fight("win", 1).with("players", "[{\"player_id\":7,\"is_retire\":true}]"), false));
        let boss = fight("win", 1).with("boss_difficulty_id", "10").with("boss_score_rank_id", "10");
        assert_eq!(rank_points(&boss, false, true, 2).0, 20000);
        let duo = fight("win", 1).with("players_2on2", "[{\"player_id\":7,\"score_rank\":1}]");
        assert_eq!(rank_points(&duo, true, false, 1).0, 10000);
        // a good score at G1
        assert_eq!(rank_points(&fight("lose", 1), false, false, 3), (10000, 0));
    }

    #[test]
    fn skip() {
        tables();
        let mut r = player(3, 42000);
        let f = Json::obj().with("rank_id", "4").with("rank_point", "60000").with("is_2on2", "0");
        let reply = skip_rank(&mut r, &f);
        assert_eq!(reply.u("result"), 1);
        assert_eq!(reply.a("rank_up_reward_ids").len(), 1);
        assert_eq!((field(&r, "rank_id"), field(&r, "rank_point")), (4, 60000));
        assert!(skip_rank(&mut r, &f).a("rank_up_reward_ids").is_empty());
        assert_eq!(skip_rank(&mut r, &Json::obj().with("rank_id", "5").with("rank_point", "1")).u("result"), 0);
    }

    #[test]
    fn affinity_levels() {
        tables();
        let mut r = player(4, 60000);
        list_mut(&mut r, "buddies").push(new_buddy(1).with("intimacy", Json::num(490)));
        let mut update = Json::obj();
        // (20 + 4: a win, the first place) x 5: level 2, its title
        let ids = affinity(&mut r, &fight("win", 1), false, 1, &mut update);
        assert_eq!(ids.len(), 1);
        let b = list(&r, "buddies").items()[0].clone();
        assert_eq!((number(&b, "intimacy"), number(&b, "intimacy_level_id"), number(&b, "winning_streaks")), (610, 2, 1));
        assert_eq!(number(&b, "win_pose_2on2_id"), 101);
        assert_eq!(update.a("titles").len(), 1);
        assert_eq!(selected_affinity(&r), 610);
        // level 3's skill; the affinity stops at the last level
        list_mut(&mut r, "buddies")[0].set("intimacy", Json::num(995));
        affinity(&mut r, &fight("lose", 1), false, 1, &mut update);
        let b = list(&r, "buddies").items()[0].clone();
        assert_eq!((number(&b, "intimacy"), number(&b, "intimacy_level_id"), number(&b, "winning_streaks")), (1000, 3, 0));
        assert!(list(&r, "buddy_skills").items().iter().any(|s| number(s, "skill_id") == 16));
        default_skills(&mut r);
        default_skills(&mut r);
        assert_eq!(list(&r, "buddy_skills").items().len(), 2);
        // a save made before the battle lowers nothing
        let mut old = Json::obj().with("intimacy", Json::num(490)).with("intimacy_level_id", Json::num(1));
        keep_earned("buddies", &b, &mut old);
        assert_eq!((number(&old, "intimacy"), number(&old, "intimacy_level_id")), (1000, 3));
    }

    #[test]
    fn quest_rewards() {
        tables();
        let mut r = player(5, 90000);
        let ask = Json::obj().with("quest_id", "1001").with("quest_reward_ids", "[1000100]");
        assert_eq!(quest_reward(&mut r, &ask).u("result"), 0);
        list_mut(&mut r, "quests").push(Json::obj().with("quest_id", Json::num(1001)).with("clear_count", Json::num(0)).with("quest_status", Json::num(CLEARED)));
        let reply = quest_reward(&mut r, &ask);
        assert_eq!((number(&reply.a("update_quests")[0], "quest_status"), number(&reply.a("update_quests")[0], "clear_count")), (DONE, 1));
        let money = |r: &Json| number(&list(r, "game_moneys").items()[0], "count");
        assert_eq!(money(&r), 100);
        // asked again: nothing more; ordered and cleared again: the repeat reward
        assert_eq!(quest_reward(&mut r, &ask).u("result"), 1);
        assert_eq!(money(&r), 100);
        list_mut(&mut r, "quests")[0].set("quest_status", Json::num(CLEARED));
        quest_reward(&mut r, &ask);
        assert_eq!(money(&r), 120);
        // a save made before the reward; a new order's clear
        let done = list(&r, "quests").items()[0].clone();
        let saved = |clears: u64| Json::obj().with("quest_status", Json::num(CLEARED)).with("clear_count", Json::num(clears));
        assert!(stale("quests", &done, &saved(1)));
        assert!(!stale("quests", &done, &saved(2)));
    }

    #[test]
    fn quests_open() {
        tables();
        let mut r = player(4, 60000);
        list_mut(&mut r, "buddies").push(new_buddy(1));
        let status = |r: &Json, id: u64| shown_quests(r).items().iter().find(|q| number(q, "quest_id") == id).map(|q| number(q, "quest_status"));
        // the rank 5 one hidden, the one after 1058 shown locked, no quest of a partner missing
        assert_eq!((status(&r, 1001), status(&r, 1058), status(&r, 1059), status(&r, 2001)), (None, Some(200), Some(100), None));
        // the list saved back by the game, then 1058 cleared: 1059 opens, 1058 stays done
        let shown = shown_quests(&r);
        r.get_mut("lists").unwrap().set("quests", shown);
        for q in list_mut(&mut r, "quests").iter_mut().filter(|q| number(q, "quest_id") == 1058) {
            q.set("clear_count", Json::num(1));
            q.set("quest_status", Json::num(DONE));
        }
        assert_eq!((status(&r, 1058), status(&r, 1059)), (Some(DONE), Some(200)));
        assert_eq!(shown_quests(&r).items().len(), 2);
        // ordered: kept as it is
        for q in list_mut(&mut r, "quests").iter_mut().filter(|q| number(q, "quest_id") == 1059) {
            q.set("quest_status", Json::num(ORDERED));
        }
        assert_eq!(status(&r, 1059), Some(ORDERED));
    }

    #[test]
    fn average_of_a_stage_without() {
        tables();
        assert_eq!(average_score(10100, 5), 1000);
        assert_eq!(average_score(10000, 5), 1000);
        assert_eq!(average_score(10000, 99), 0);
    }

    #[test]
    fn home_tables() {
        let t = |name: &str, text: &str| String::from_utf8(home_table(name, text.as_bytes().to_vec())).unwrap();
        assert_eq!(t("BattleIntimacyBattleCountMag.csv", "---,BattleCount,Mag\r\n9,9,0.4\r\n"), "---,BattleCount,Mag\r\n9,9,5\r\n");
        assert_eq!(
            t("QuestRelease.csv", "h\n1,1001,1,3,5,0001-01-01 00:00:00\n2,1001,1,12,0,2019-01-01 00:00:00"),
            "h\n1,1001,1,3,5,0001-01-01 00:00:00\n2,1001,1,12,0,2037-12-31 23:59:59"
        );
        assert_eq!(t("Rank.csv", "a\n1,2,3\n"), "a\n1,2,3\n");
    }

    #[test]
    fn missions_claimed_before() {
        let mut r = Json::obj();
        list_mut(&mut r, "missions").push(Json::obj().with("mission_id", Json::num(12)).with("mission_status", Json::num(CLEARED)));
        list_mut(&mut r, "missions").push(Json::obj().with("mission_id", Json::num(13)).with("mission_status", Json::num(CLEARED)));
        push(&mut r, "claims", "12".into());
        claimed_missions(&mut r);
        let status: Vec<u64> = list(&r, "missions").items().iter().map(|m| number(m, "mission_status")).collect();
        assert_eq!(status, [DONE, CLEARED]);
    }
}
