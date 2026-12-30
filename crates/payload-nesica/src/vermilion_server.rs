//! Lord of Vermilion III's card server (HellNesysClient.uc): the player is one JSON the game
//! writes whole (HellPlayerInfoJSON.uc), kept in the WindowsLoader folder.
//!
//! * select of type 0: the player, "unregistered" without one; type 1 releases the card's lock
//!   (no data).
//! * insert (after the registration question): a new player with `PlayerID` -1; the server gives
//!   the player its number and answers the player (without data: "failed to get the data").
//! * update: the player saved, answered back.

use wal_payload_common::log;

/// The card's status in the replies: done, unregistered (a new registration is offered).
const OK: u32 = 1;
const UNREGISTERED: u32 = 23;
/// `NesysCardDataType_PlayerInfo`.
const PLAYER_INFO: u32 = 0;
/// `NesysCardDataType_Unlock`: the player leaves (cancel, time out, end of the credit).
pub(crate) const UNLOCK: u32 = 1;

fn file(card: &str) -> String {
    let id: String = card.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("{}\\player_{id}.json", crate::drive::data_dir())
}

/// A saved player: the whole JSON object, else none (a cut file).
fn load(card: &str) -> Option<Vec<u8>> {
    let json = std::fs::read(file(card)).ok()?;
    whole(&json).then_some(json)
}

fn whole(json: &[u8]) -> bool {
    json.first() == Some(&b'{') && json.last() == Some(&b'}')
}

/// Saved through a second file: a game closed while it writes leaves the last save.
fn save(card: &str, json: &[u8]) {
    let (file, new) = (file(card), format!("{}.new", file(card)));
    if let Err(e) = std::fs::write(&new, json).and_then(|_| std::fs::rename(&new, &file)) {
        log!("vermilion: cannot save {file}: {e}");
    }
}

/// The JSON of a request (NUL ended or not).
fn json(data: &[u8]) -> &[u8] {
    let end = data.iter().rposition(|&c| c == b'}').map_or(0, |i| i + 1);
    let start = data.iter().position(|&c| c == b'{').unwrap_or(end).min(end);
    &data[start..end]
}

/// The player's number, for a new player.
fn with_player_id(json: &[u8]) -> Vec<u8> {
    const NEW: &[u8] = b"\"PlayerID\":-1";
    match json.windows(NEW.len()).position(|w| w == NEW) {
        Some(at) => [&json[..at], b"\"PlayerID\":1", &json[at + NEW.len()..]].concat(),
        None => json.to_vec(),
    }
}

/// A card select: its status and data.
pub(crate) fn select(card: &str, data_type: u32) -> (u32, Vec<u8>) {
    if data_type != PLAYER_INFO {
        return (OK, Vec::new());
    }
    match load(card) {
        Some(json) => (OK, json),
        None => (UNREGISTERED, Vec::new()),
    }
}

/// A new player, or a save.
pub(crate) fn store(card: &str, data: &[u8]) -> (u32, Vec<u8>) {
    let json = with_player_id(json(data));
    if !whole(&json) {
        log!("vermilion: {} bytes without a player for card {card}", data.len());
        return (OK, load(card).unwrap_or_default());
    }
    save(card, &json);
    log!("vermilion: card {card} saved ({} bytes)", json.len());
    (OK, json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_player_gets_a_number() {
        let sent = b"{\"BasicInfo\":{\"PlayerID\":-1,\"PlayerName\":\"\"}}\0\0";
        let got = with_player_id(json(sent));
        assert_eq!(got, b"{\"BasicInfo\":{\"PlayerID\":1,\"PlayerName\":\"\"}}");
        assert_eq!(with_player_id(&got), got);
        assert!(whole(&got));
        assert!(json(b"").is_empty() && json(b"}{").is_empty());
    }
}
