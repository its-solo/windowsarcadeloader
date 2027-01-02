//! The cabinet's Banapassport vending machine (Wangan Midnight Maximum Tune 5..6RR): a card
//! dispenser ("STR400" in the game's messages) on the serial port of the JVS board, its own
//! Banapass reader beside it.
//!
//! The board's serial port (Namco JVS commands, [`Port`]):
//! * `70 16 format speed`: set up; its reply is the report alone;
//! * `70 05 n data...`: sends; `01`;
//! * `70 15 offset max`: receives: a count and the bytes from `offset`, the host's position (the
//!   bytes it received, modulo 256: a lost reply is asked again); `max` FF empties the port.
//!
//! The dispenser's frames: `02 command length(2, big endian) data sum 03`, the sum from the
//! command to the data; each command gets one reply of the same form:
//! * `32` status: `'1' sensors state '0'`. Sensors: 20 at rest (40: not), 08 cards in the
//!   stacker, 04 a card on the reader (04 or 10 at boot: jammed). State: '1' ready, '2' moving,
//!   '3' a card held in the slot;
//! * `30` reset: '1' done;
//! * `41` carry: a card from the stacker to the reader, where it is held, '1' (moving);
//! * `34` eject, '0' a card of the stacker out, '1' to the slot and held, '2' the held card let
//!   go: '1' (moving). A card sold: `41`, read, then `34 '2'` at the end of the game.
//!
//! Each card carried is a new one ([`Card::generate`]), on the vendor's reader until it is
//! ejected, at the end of the game ([`carried`]). Once a car is made on it, or ejected, it is the
//! player's card ([`player`], the card button's), kept in `F:\banapass.txt`. Every card is listed
//! in `F:\banapass_cards.txt`, oldest first.

use std::collections::VecDeque;
use std::sync::Mutex;

use wal_payload_common::log;

use crate::banapass::Card;

const CARD_FILE: &str = "F:\\banapass.txt";
const CARD_LIST: &str = "F:\\banapass_cards.txt";

/// The card on the vendor's reader.
static CARRIED: Mutex<Option<&'static Card>> = Mutex::new(None);
/// The player's card.
static PLAYER: Mutex<Option<&'static Card>> = Mutex::new(None);

/// The card on the vendor's reader.
pub(crate) fn carried() -> Option<&'static Card> {
    *CARRIED.lock().unwrap()
}

/// The player's card: the last one bought, else [`crate::bpreader::player_card`]'s.
pub(crate) fn player() -> &'static Card {
    PLAYER.lock().unwrap().get_or_insert_with(crate::bpreader::player_card)
}

/// The list `text` with the cards `codes` added, those it does not have yet.
fn listed(text: &str, codes: &[&str]) -> String {
    let mut lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    for code in codes {
        if !lines.contains(code) {
            lines.push(code);
        }
    }
    lines.join("\n") + "\n"
}

/// `card` bought: the player's card from now on.
fn bought(card: &'static Card) {
    let old = player();
    if old.access_code == card.access_code {
        return;
    }
    *PLAYER.lock().unwrap() = Some(card);
    let list = listed(&std::fs::read_to_string(CARD_LIST).unwrap_or_default(), &[&old.access_code, &card.access_code]);
    for (path, text) in [(CARD_LIST, list.as_str()), (CARD_FILE, card.access_code.as_str())] {
        if let Err(e) = std::fs::write(path, text) {
            log!("vendor: {path}: {e}");
        }
    }
    log!("vendor: card {} bought, the card button's from now on (before: {}, {CARD_LIST})", card.access_code, old.access_code);
    if std::env::var("WAL_NAMCOES3_ACCESS_CODE").is_ok_and(|c| !c.trim().is_empty()) {
        log!("vendor: the access code set in the options is used again at the next start");
    }
}

/// What a command did with the card.
#[derive(Debug, PartialEq)]
enum Event {
    None,
    Carry,
    Eject,
}

/// The dispenser.
#[derive(Default)]
struct Dispenser {
    /// The bytes received, up to a complete frame.
    frame: Vec<u8>,
    on_reader: bool,
    /// A card held, on the reader or in the slot.
    held: bool,
}

/// One frame.
fn frame(command: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x02, command, (data.len() >> 8) as u8, data.len() as u8];
    out.extend_from_slice(data);
    out.push(out[1..].iter().fold(0u8, |a, b| a.wrapping_add(*b)));
    out.push(0x03);
    out
}

impl Dispenser {
    /// Takes one byte; the reply of a complete frame.
    fn byte(&mut self, b: u8) -> Option<(Vec<u8>, Event)> {
        if self.frame.is_empty() && b != 0x02 {
            return None;
        }
        self.frame.push(b);
        let f = &self.frame;
        if f.len() < 4 || f.len() < 6 + u16::from_be_bytes([f[2], f[3]]) as usize {
            return None;
        }
        let f = std::mem::take(&mut self.frame);
        let (body, end) = f.split_at(f.len() - 2);
        if end != [body[1..].iter().fold(0u8, |a, b| a.wrapping_add(*b)), 0x03] {
            log!("vendor: bad frame {f:02X?}");
            return None;
        }
        Some(self.command(body[1], &body[4..]))
    }

    fn command(&mut self, command: u8, data: &[u8]) -> (Vec<u8>, Event) {
        let mut event = Event::None;
        let reply: Vec<u8> = match command {
            0x32 => vec![b'1', if self.on_reader { 0x2C } else { 0x28 }, if self.held { b'3' } else { b'1' }, b'0'],
            0x30 => {
                *self = Dispenser::default();
                vec![b'1']
            }
            0x41 => {
                if !self.on_reader {
                    event = Event::Carry;
                }
                self.on_reader = true;
                self.held = true;
                vec![b'1']
            }
            0x34 => {
                let action = data.first().copied().unwrap_or(b'0');
                // the card read, or one of the stacker; not the one in the slot, already counted
                if self.on_reader || action != b'2' {
                    event = Event::Eject;
                }
                self.on_reader = false;
                self.held = action == b'1';
                vec![b'1']
            }
            _ => {
                log!("vendor: unknown command {command:02X} {data:02X?}");
                vec![b'1']
            }
        };
        (frame(command, &reply), event)
    }
}

/// The JVS board's serial port, the dispenser on it.
#[derive(Default)]
pub(crate) struct Port {
    dispenser: Dispenser,
    /// The bytes for the host from its position `offset`.
    to_host: VecDeque<u8>,
    offset: u8,
}

impl Port {
    /// `70 05`: bytes from the host.
    pub(crate) fn send(&mut self, data: &[u8]) {
        for &b in data {
            let Some((reply, event)) = self.dispenser.byte(b) else { continue };
            if trace() {
                log!("vendor: command {:02X} -> {reply:02X?}", reply[1]);
            }
            self.to_host.extend(reply);
            match event {
                Event::None => {}
                Event::Carry => {
                    let card = new_card();
                    log!("vendor: card {} on the vendor's reader", card.access_code);
                    *CARRIED.lock().unwrap() = Some(card);
                    // kept before the eject too (at the end of the game): the player may quit
                    wal_namcoes3srv::wmmt5::selling(Some((card.access_code.clone(), || {
                        if let Some(card) = carried() {
                            bought(card);
                        }
                    })));
                }
                Event::Eject => {
                    let card = CARRIED.lock().unwrap().take();
                    wal_namcoes3srv::wmmt5::selling(None);
                    bought(card.unwrap_or_else(new_card));
                }
            }
        }
    }

    /// `70 15`: the bytes from the host's position `offset`, `max` at most (FF: the port
    /// emptied).
    pub(crate) fn receive(&mut self, offset: u8, max: u8) -> Vec<u8> {
        if max == 0xFF {
            self.to_host.clear();
            self.offset = 0;
            return Vec::new();
        }
        let taken = offset.wrapping_sub(self.offset) as usize;
        if taken <= self.to_host.len() {
            self.to_host.drain(..taken);
            self.offset = offset;
        }
        self.to_host.iter().take(max as usize).copied().collect()
    }
}

/// `WAL_NAMCOES3_CARD_TRACE=1`: the dispenser's replies logged.
fn trace() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var("WAL_NAMCOES3_CARD_TRACE").is_ok_and(|v| v == "1"))
}

fn new_card() -> &'static Card {
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    Box::leak(Box::new(Card::generate(seed / 100)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exchange(d: &mut Dispenser, command: &[u8]) -> (Vec<u8>, Event) {
        command.iter().filter_map(|&b| d.byte(b)).next().unwrap()
    }

    #[test]
    fn a_card_sold() {
        let mut d = Dispenser::default();
        // the game's own frames
        let status = [0x02, 0x32, 0, 0, 0x32, 0x03];
        let (r, e) = exchange(&mut d, &status);
        assert_eq!(r, [0x02, 0x32, 0, 4, 0x31, 0x28, 0x31, 0x30, 0xF0, 0x03]);
        assert_eq!(e, Event::None);
        assert_eq!(exchange(&mut d, &[0x02, 0x41, 0, 0, 0x41, 0x03]), (frame(0x41, b"1"), Event::Carry));
        assert_eq!(exchange(&mut d, &status).0[5..7], [0x2C, b'3']);
        assert_eq!(exchange(&mut d, &[0x02, 0x34, 0, 1, 0x32, 0x67, 0x03]).1, Event::Eject);
        assert_eq!(exchange(&mut d, &status).0[5..7], [0x28, b'1']);
        // from the stacker to the slot, then let go
        assert_eq!(exchange(&mut d, &[0x02, 0x34, 0, 1, 0x31, 0x66, 0x03]).1, Event::Eject);
        assert_eq!(exchange(&mut d, &status).0[5..7], [0x28, b'3']);
        assert_eq!(exchange(&mut d, &[0x02, 0x34, 0, 1, 0x32, 0x67, 0x03]).1, Event::None);
        assert_eq!(exchange(&mut d, &status).0[5..7], [0x28, b'1']);
    }

    #[test]
    fn a_lost_reply_is_sent_again() {
        let mut p = Port::default();
        assert!(p.receive(0, 0xFF).is_empty());
        p.send(&[0x02, 0x32, 0, 0]);
        assert!(p.receive(0, 0x20).is_empty());
        p.send(&[0x32, 0x03]);
        let r = p.receive(0, 0x20);
        assert_eq!(r.len(), 10);
        assert_eq!(p.receive(0, 0x20), r);
        assert!(p.receive(10, 0x20).is_empty());
    }

    #[test]
    fn cards_listed_once() {
        assert_eq!(listed("", &["1", "2"]), "1\n2\n");
        assert_eq!(listed("1\n2\n", &["2", "3"]), "1\n2\n3\n");
    }
}
