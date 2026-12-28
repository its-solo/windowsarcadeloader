//! Hoshi to Tsubasa no Paradox's battles between linked cabinets (`WAL_LINK`, payload-common
//! `link.rs`): the arcade's own way, a battle host (Unreal's dedicated server) the cabinets of a
//! match travel to, its empty seats played by the computer.
//!
//! * Cabinet 1 runs the battle host beside its game: a second copy of the game started through
//!   `wal-loader` ([`start_host`]), a server without a picture ([`crate::galaxy`]'s `dedicated`),
//!   battles on UDP [`BATTLE_PORT`] of its address. It registers with cabinet 1's matching
//!   server (`galaxy_match.rs`) and tells it its state (1: idle).
//! * The other cabinets keep their own game server (their cards stay with them); an entry
//!   (`RequestEntryMatching`) is passed to cabinet 1's matching server (TCP [`GUEST_PORT`]) with
//!   the player's name, partner and ranks ([`HELLO`]), and its messages come back to their game
//!   ([`relay`]).
//! * The room ([`Room`]) gathers the entries of one mode: every cabinet of the link there, or
//!   [`GATHER`] after the first one. Alone, the player gets the usual battle against the computer
//!   ([`ALONE`]). Else the battle host gets the match (`RequestAssignMatch`), the players are told
//!   of it (`NotifyMatchMade`, the host's address), `NotifyMatchBegin` follows its
//!   `NotifyMatchOpen`, and each one's `RequestJoinMatching` is asked of it (`RequestEnterMatch`).
//!
//! The teams: opposite ones in turn, `WAL_GALAXY_LINK_TEAM=together` the same one; the boss
//! battle is always fought together.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wal_payload_common::{link, log};

use crate::galaxy_match::{self as matching, Fields, Out, Pilot, pb};

/// The battle host's UDP port, the game's own default.
const BATTLE_PORT: u16 = 17777;
/// Cabinet 1's matching server for the other cabinets.
const GUEST_PORT: u16 = 37707;
/// How long the first player waits for the others.
const GATHER: Duration = Duration::from_secs(30);
/// How long the battle host and the players have for each step of a match's start.
const STEP: Duration = Duration::from_secs(240);
/// The battle host says and reads nothing while it loads a stage (45 to 120 s for a boss's) and drops
/// its connection after 60 s without a message: one this often.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// Between cabinets only: the entering player (`Pilot::write`); no match with others, the player
/// gets a battle against the computer.
pub(crate) const HELLO: u64 = 50002;
const ALONE: u64 = 50003;

/// Added to a cabinet's player ids: two cards may give the same one, and a match has them all.
/// Under 2^31 with 8 cabinets.
const IDS: u64 = 200_000_000;

/// A player id as the game knows it, unique in the link.
pub(crate) fn linked_id(id: u64) -> u64 {
    id % IDS + (link::cabinet() as u64 - 1) * IDS
}

/// The cabinet's own one: its card's.
pub(crate) fn own_id(id: u64) -> u64 {
    id % IDS
}

/// The address the servers of this cabinet listen on for its game.
pub(crate) fn local() -> Ipv4Addr {
    link::own().filter(|a| a[0] == 127).map_or(Ipv4Addr::LOCALHOST, Ipv4Addr::from)
}

/// `WAL_GALAXY_HOST_PLAYERS` (a test, no option): the battle host without a link, its matches
/// begun with that many players.
fn test_players() -> Option<usize> {
    std::env::var("WAL_GALAXY_HOST_PLAYERS").ok()?.trim().parse().ok().filter(|n| *n > 0)
}

/// Players a match waits for: the linked cabinets known by now. None alone in the link.
fn wanted() -> Option<usize> {
    test_players().or_else(|| Some(link::cabinets()?.min(link::count())).filter(|n| *n > 1))
}

// ---- connections ----

/// One connection of the matching server: a game's, the battle host's or a cabinet's.
pub(crate) struct Conn {
    id: u64,
    out: Mutex<TcpStream>,
    /// Another cabinet's.
    guest: bool,
    pilot: Mutex<Option<Pilot>>,
    /// The link to cabinet 1 of an entry passed to it.
    host: Mutex<Option<Arc<Conn>>>,
    /// The match against the computer made for it: its id, the player.
    pub(crate) joined: Mutex<Option<(u64, u64)>>,
}

fn next_id() -> u64 {
    static ID: AtomicU64 = AtomicU64::new(1000);
    ID.fetch_add(1, Ordering::Relaxed)
}

/// One message (4 bytes of length, then the `PbMessage`).
pub(crate) fn read_frame(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    stream.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n == 0 || n > 4 << 20 {
        return Err(std::io::Error::other(format!("message length {n}")));
    }
    let mut message = vec![0u8; n];
    stream.read_exact(&mut message)?;
    Ok(message)
}

impl Conn {
    pub(crate) fn new(stream: &TcpStream, guest: bool) -> std::io::Result<Arc<Conn>> {
        Ok(Arc::new(Conn { id: next_id(), out: Mutex::new(stream.try_clone()?), guest, pilot: Mutex::new(None), host: Mutex::new(None), joined: Mutex::new(None) }))
    }

    fn raw(&self, message: &[u8]) -> std::io::Result<()> {
        let mut frame = (message.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(message);
        self.out.lock().unwrap().write_all(&frame)
    }

    /// A message of `typ`, answering the packet `packet` (`session`: its session, when kept).
    pub(crate) fn send(&self, packet: u64, typ: u64, body: Out, session: Option<u64>) -> std::io::Result<()> {
        self.raw(&Out::default().u(1, packet).u(2, typ).some(3, session).msg(typ, body).0)
    }

    /// A message of its own; its packet id. A connection gone is seen by its reader.
    fn tell(&self, typ: u64, body: Out) -> u64 {
        let id = next_id();
        let _ = self.send(id, typ, body, None);
        id
    }

    fn close(&self) {
        let _ = self.out.lock().unwrap().shutdown(std::net::Shutdown::Both);
    }
}

// ---- the room ----

struct Seat {
    conn: Arc<Conn>,
    player: u64,
    entry: Vec<u8>,
    pilot: Option<Pilot>,
    packet: u64,
    /// Its `RequestJoinMatching` (packet, session) being asked of the host, then joined.
    join: Option<(u64, Option<u64>)>,
    joined: bool,
}

struct Room {
    id: u64,
    mode: (u64, u64),
    seats: Vec<Seat>,
    deadline: Instant,
    /// The match given to the host: `RequestAssignMatch`'s packet, the match, its stage.
    assigned: Option<(u64, Vec<u8>, u64)>,
    announced: bool,
    open: bool,
    begun: bool,
}

impl Room {
    fn started(&self) -> bool {
        self.seats.iter().all(|s| s.joined)
    }
    /// The seat of a connection.
    fn seat(&self, conn: &Conn) -> Option<usize> {
        self.seats.iter().position(|s| s.conn.id == conn.id)
    }
}

struct Host {
    conn: Arc<Conn>,
    /// `DedicatedServer`'s address and version.
    address: Vec<u8>,
    version: Vec<u8>,
    state: u64,
    /// The players waiting for the next match, also while the host ends the last one (40 s).
    next: Option<Room>,
    /// The match given to it.
    room: Option<Room>,
}

impl Host {
    fn idle(&self) -> bool {
        self.state == 1 && self.room.is_none()
    }
}

static HOST: Mutex<Option<Host>> = Mutex::new(None);

/// The battle host's or its players' message, when it is one ([`matching`]'s others are answered
/// there). `raw`: its body, `message` the whole one.
pub(crate) fn handle(conn: &Arc<Conn>, typ: u64, packet: u64, session: Option<u64>, raw: &[u8], message: &[u8]) -> bool {
    let body = &Fields::parse(raw);
    match typ {
        HELLO if conn.guest => *conn.pilot.lock().unwrap() = Some(Pilot::read(body)),
        pb::REQUEST_REGISTER_DEDICATED_SERVER if !conn.guest => register(conn, packet, body),
        pb::NOTIFY_UPDATE_DEDICATED_SERVER_STATE => {
            let mut host = HOST.lock().unwrap();
            if let Some(h) = host.as_mut().filter(|h| h.conn.id == conn.id) {
                h.state = body.n(1);
                log!("galaxy: battle host state {} players {}", h.state, body.n(2));
            }
        }
        pb::RESPONSE_ASSIGN_MATCH | pb::NOTIFY_MATCH_OPEN | pb::RESPONSE_ENTER_MATCH | pb::NOTIFY_MATCH_CLOSED => host_message(conn, typ, body),
        pb::REQUEST_ENTRY_MATCHING => return entry(conn, packet, raw, message),
        pb::REQUEST_JOIN_MATCHING | pb::REQUEST_CANCEL_MATCHING | pb::NOTIFY_MATCH_FAILURE => {
            // (an entry passed to cabinet 1: its messages too)
            let host = conn.host.lock().unwrap().clone();
            if let Some(host) = host {
                return host.raw(message).is_ok();
            }
            return player_message(conn, typ, packet, session, body);
        }
        // nothing else from another cabinet
        _ => return conn.guest,
    }
    true
}

fn register(conn: &Arc<Conn>, packet: u64, body: &Fields) {
    let server = Fields::parse(body.b(1));
    let (address, version, state) = (server.b(3).to_vec(), server.b(4).to_vec(), server.n(2));
    log!("galaxy: battle host {} version {} state {state}", String::from_utf8_lossy(&address), String::from_utf8_lossy(&version));
    let _ = conn.send(packet, pb::REQUEST_REGISTER_DEDICATED_SERVER + 1, Out::default().u(1, packet).msg(2, server_info(&address, &version, state)), None);
    let mut host = HOST.lock().unwrap();
    match host.as_mut().filter(|h| h.conn.id == conn.id) {
        Some(h) => h.state = state,
        None => *host = Some(Host { conn: conn.clone(), address, version, state, next: None, room: None }),
    }
}

fn server_info(address: &[u8], version: &[u8], state: u64) -> Out {
    Out::default().opt(1, 1).opt(2, state).bytes(3, address).bytes(4, version)
}

/// An entry taken for a match on the battle host: here (cabinet 1) or by cabinet 1. False: the
/// usual match against the computer.
fn entry(conn: &Arc<Conn>, packet: u64, raw: &[u8], message: &[u8]) -> bool {
    if !conn.guest && link::linked() && link::cabinet() > 1 {
        return relay(conn, packet, raw, message);
    }
    let taken = matching::hostable(&Fields::parse(raw)) && seat(conn, packet, raw);
    if !taken && conn.guest {
        conn.tell(ALONE, Out::default());
        return true;
    }
    taken
}

fn seat(conn: &Arc<Conn>, packet: u64, raw: &[u8]) -> bool {
    let body = &Fields::parse(raw);
    let mut guard = HOST.lock().unwrap();
    let Some(h) = guard.as_mut() else { return false };
    let mode = matching::mode(body);
    let Some(wanted) = wanted() else { return false };
    if h.next.as_ref().is_some_and(|r| r.mode != mode) {
        return false;
    }
    let new = h.next.is_none();
    let room = h.next.get_or_insert_with(|| Room {
        id: matching::new_match_id(),
        mode,
        seats: Vec::new(),
        deadline: Instant::now() + GATHER,
        assigned: None,
        announced: false,
        open: false,
        begun: false,
    });
    let player = body.n(1);
    room.seats.retain(|s| s.conn.id != conn.id);
    if room.seats.iter().any(|s| s.player == player) || room.seats.len() >= matching::seats(mode) {
        return false;
    }
    let _ = conn.send(packet, pb::RESPONSE_ENTRY_MATCHING, Out::default().u(1, packet).u(2, (GATHER + STEP).as_secs()), None);
    room.seats.push(Seat { conn: conn.clone(), player, entry: raw.to_vec(), pilot: conn.pilot.lock().unwrap().clone(), packet, join: None, joined: false });
    log!("galaxy: match {}: player {player} waits, {} of {wanted}", room.id, room.seats.len());
    let id = room.id;
    if room.seats.len() >= wanted && h.idle() {
        assign(h);
    }
    if new {
        std::thread::spawn(move || watch(id));
    }
    true
}

/// A room's time: its match given to the host once it is idle, begun with those there, or given
/// up when it does not start.
fn watch(id: u64) {
    let mut told = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let mut guard = HOST.lock().unwrap();
        let Some(h) = guard.as_mut() else { return };
        let now = Instant::now();
        if let Some(room) = h.room.as_ref().filter(|r| r.id == id) {
            if room.begun && room.started() {
                return;
            }
            if !room.open && told.elapsed() >= KEEP_ALIVE {
                told = now;
                h.conn.tell(pb::PONG, matching::pong(0));
            }
            if now >= room.deadline {
                log!("galaxy: match {id}: not started in time");
                release(h, 1);
                return;
            }
            continue;
        }
        let Some(room) = h.next.as_ref().filter(|r| r.id == id) else { return };
        let (players, late) = (room.seats.len(), now >= room.deadline);
        if (late && players > 1 || wanted().is_some_and(|n| players >= n)) && h.idle() {
            assign(h);
            continue;
        }
        // (several players: the host may still be ending the last match)
        if !late || (players > 1 && now < room.deadline + GATHER) {
            continue;
        }
        let room = h.next.take();
        drop(guard);
        for s in room.into_iter().flat_map(|r| r.seats) {
            log!("galaxy: match {id}: no match with others, player {} against the computer", s.player);
            alone(&s);
        }
        return;
    }
}

/// The usual match against the computer, for a player nobody joined.
fn alone(s: &Seat) {
    if s.conn.guest {
        s.conn.tell(ALONE, Out::default());
    } else {
        matching::against_computer(&s.conn, s.packet, &Fields::parse(&s.entry));
    }
}

/// The room's match given to the battle host.
fn assign(h: &mut Host) {
    let Some(mut room) = h.next.take() else { return };
    let boss = room.mode == (0, matching::PLAY_MODE_BOSS);
    let together = boss || std::env::var("WAL_GALAXY_LINK_TEAM").is_ok_and(|v| v.trim() == "together");
    // a team's places: all of a boss battle's
    let side_size = if boss { matching::seats(room.mode) } else { matching::seats(room.mode) / 2 };
    let mut teams: [Vec<Out>; 2] = [Vec::new(), Vec::new()];
    for (i, s) in room.seats.iter().enumerate() {
        let side = if together { i / side_size } else { i % 2 };
        teams[side].push(matching::member(&Fields::parse(&s.entry), s.pilot.as_ref()));
    }
    let teams: Vec<Vec<Out>> = teams.into_iter().filter(|t| !t.is_empty()).collect();
    let first = &room.seats[0];
    let (stage, made) = matching::hosted_match(&Fields::parse(&first.entry), room.id, teams);
    for s in room.seats.iter().filter(|s| !s.conn.guest) {
        matching::pending(s.player, room.mode, stage, room.id);
    }
    let packet = h.conn.tell(pb::REQUEST_ASSIGN_MATCH, Out::default().bytes(1, &made).opt(2, room.mode.0));
    log!("galaxy: match {}: {} players, stage {stage}, given to the battle host", room.id, room.seats.len());
    room.assigned = Some((packet, made, stage));
    room.deadline = Instant::now() + STEP;
    h.state = 2;
    h.room = Some(room);
}

/// The battle host's messages about its match.
fn host_message(conn: &Arc<Conn>, typ: u64, body: &Fields) {
    let mut guard = HOST.lock().unwrap();
    let Some(h) = guard.as_mut().filter(|h| h.conn.id == conn.id) else { return };
    let Some(room) = h.room.as_mut() else { return };
    let id = room.id;
    match typ {
        pb::RESPONSE_ASSIGN_MATCH => {
            let Some((packet, made, stage)) = room.assigned.as_ref().filter(|_| !room.announced && body.n(2) == id) else { return };
            if body.n(1) != *packet || body.n(3) != 0 {
                log!("galaxy: match {id}: refused by the battle host ({})", body.n(3));
                return release(h, 2);
            }
            let (mode, stage) = (room.mode.0, *stage);
            for s in &room.seats {
                let ds = server_info(&h.address, &h.version, h.state);
                s.conn.tell(pb::NOTIFY_MATCH_MADE, Out::default().bytes(1, made).msg(2, ds).opt(3, 0).opt(4, mode).opt(5, stage));
            }
            room.announced = true;
            room.deadline = Instant::now() + STEP;
            begin(room);
        }
        pb::NOTIFY_MATCH_OPEN if body.n(1) == id => {
            log!("galaxy: match {id}: open");
            room.open = true;
            begin(room);
        }
        pb::RESPONSE_ENTER_MATCH if body.n(2) == id => {
            let (player, result) = (body.n(3), body.n(4));
            let Some(s) = room.seats.iter_mut().find(|s| s.player == player) else { return };
            let Some((packet, session)) = s.join.take() else { return };
            log!("galaxy: match {id}: player {player} enters: {result}");
            let _ = s.conn.send(packet, pb::RESPONSE_JOIN_MATCHING, Out::default().u(1, packet).opt(2, result), session);
            s.joined = result == 0;
            if result != 0 {
                release(h, 2);
            }
        }
        pb::NOTIFY_MATCH_CLOSED if body.n(1) == id => {
            log!("galaxy: match {id}: closed ({})", body.n(2));
            if room.started() {
                h.room = None;
            } else {
                release(h, 2);
            }
        }
        _ => {}
    }
}

/// `NotifyMatchBegin`, once the players know of the match and the battle host opened it: the
/// game waits for it before it asks to join.
fn begin(room: &mut Room) {
    if room.announced && room.open && !room.begun {
        room.begun = true;
        room.deadline = Instant::now() + STEP;
        for s in &room.seats {
            s.conn.tell(pb::NOTIFY_MATCH_BEGIN, Out::default().u(1, room.id));
        }
    }
}

/// The match given up: its players told (`NotifyMatchDiscontinue` of one they know, else
/// `NotifyMatchBreak`).
fn release(h: &mut Host, reason: u64) {
    let Some(room) = h.room.take() else { return };
    for s in &room.seats {
        let typ = if room.announced { pb::NOTIFY_MATCH_DISCONTINUE } else { pb::NOTIFY_MATCH_BREAK };
        s.conn.tell(typ, Out::default().u(1, room.id).opt(2, reason));
    }
}

/// A player's message about the match it waits for here. False: not one of them.
fn player_message(conn: &Arc<Conn>, typ: u64, packet: u64, session: Option<u64>, body: &Fields) -> bool {
    let mut guard = HOST.lock().unwrap();
    let Some(h) = guard.as_mut() else { return conn.guest };
    if let Some(i) = h.next.as_ref().and_then(|r| r.seat(conn)) {
        if typ == pb::REQUEST_JOIN_MATCHING {
            return false;
        }
        if typ == pb::REQUEST_CANCEL_MATCHING {
            let _ = conn.send(packet, pb::RESPONSE_CANCEL_MATCHING, Out::default().u(1, packet).opt(2, 0), None);
        }
        unseat(h, i);
        return true;
    }
    let Some(room) = h.room.as_mut() else { return conn.guest };
    let Some(i) = room.seat(conn) else { return conn.guest };
    match typ {
        pb::REQUEST_JOIN_MATCHING => {
            let s = &mut room.seats[i];
            let answer = if !room.announced || body.n(1) != s.player || body.n(2) != room.id {
                Some(2)
            } else {
                s.joined.then_some(0)
            };
            if let Some(result) = answer {
                let _ = conn.send(packet, pb::RESPONSE_JOIN_MATCHING, Out::default().u(1, packet).opt(2, result), session);
            } else {
                let asked = s.join.replace((packet, session)).is_some();
                if !asked {
                    h.conn.tell(pb::REQUEST_ENTER_MATCH, Out::default().u(1, packet).u(2, room.id).u(3, s.player));
                }
            }
        }
        pb::REQUEST_CANCEL_MATCHING => {
            // (too late: given to the host)
            let _ = conn.send(packet, pb::RESPONSE_CANCEL_MATCHING, Out::default().u(1, packet).opt(2, 1), None);
        }
        _ => {
            log!("galaxy: match {}: player {} failed", room.id, room.seats[i].player);
            if !room.started() {
                release(h, 0);
            }
        }
    }
    true
}

/// A waiting player gone: the others go on waiting.
fn unseat(h: &mut Host, i: usize) {
    let Some(room) = h.next.as_mut() else { return };
    room.seats.remove(i);
    if room.seats.is_empty() {
        h.next = None;
    }
}

/// A connection ended.
pub(crate) fn closed(conn: &Arc<Conn>) {
    if let Some(host) = conn.host.lock().unwrap().take() {
        host.close();
    }
    let mut guard = HOST.lock().unwrap();
    let Some(h) = guard.as_mut() else { return };
    if h.conn.id == conn.id {
        log!("galaxy: battle host gone");
        release(h, 0);
        let waiting = h.next.take();
        *guard = None;
        drop(guard);
        for s in waiting.into_iter().flat_map(|r| r.seats) {
            alone(&s);
        }
        return;
    }
    if let Some(i) = h.next.as_ref().and_then(|r| r.seat(conn)) {
        unseat(h, i);
    }
    // (a match not begun without one of its players is given up)
    if h.room.as_ref().is_some_and(|r| r.seat(conn).is_some() && !r.started()) {
        release(h, 0);
    }
}

// ---- the other cabinets ----

/// This cabinet's entry passed to cabinet 1, whose messages come back to the game. False when it
/// cannot be reached: the usual match.
fn relay(conn: &Arc<Conn>, packet: u64, raw: &[u8], message: &[u8]) -> bool {
    if let Some(old) = conn.host.lock().unwrap().take() {
        old.close();
    }
    if !matching::hostable(&Fields::parse(raw)) {
        return false;
    }
    let Some(address) = link::address(1) else { return false };
    relay_to((Ipv4Addr::from(address), GUEST_PORT).into(), conn, packet, raw, message)
}

fn relay_to(to: SocketAddr, conn: &Arc<Conn>, packet: u64, raw: &[u8], message: &[u8]) -> bool {
    let body = &Fields::parse(raw);
    let stream = match TcpStream::connect_timeout(&to, Duration::from_secs(3)) {
        Ok(s) => s,
        Err(e) => {
            log!("galaxy: cabinet 1 ({to}): {e}");
            return false;
        }
    };
    let Ok(host) = Conn::new(&stream, false) else { return false };
    let pilot = Pilot::of(body.n(1));
    if host.send(next_id(), HELLO, pilot.write(), None).is_err() || host.raw(message).is_err() {
        return false;
    }
    log!("galaxy: player {} passed to cabinet 1", body.n(1));
    *conn.host.lock().unwrap() = Some(host.clone());
    let (conn, entry, mut stream) = (conn.clone(), raw.to_vec(), stream);
    std::thread::spawn(move || {
        let current = |c: &Conn| c.host.lock().unwrap().as_ref().is_some_and(|h| h.id == host.id);
        let mut settled = false;
        while let Ok(message) = read_frame(&mut stream) {
            if !current(&conn) {
                return;
            }
            let typ = Fields::parse(&message).n(2);
            if typ == ALONE {
                *conn.host.lock().unwrap() = None;
                matching::against_computer(&conn, packet, &Fields::parse(&entry));
                return;
            }
            settled |= typ == pb::RESPONSE_JOIN_MATCHING;
            if conn.raw(&message).is_err() {
                return;
            }
        }
        if current(&conn) {
            *conn.host.lock().unwrap() = None;
            if !settled {
                log!("galaxy: cabinet 1 gone");
                conn.tell(pb::NOTIFY_MATCH_BREAK, Out::default().opt(2, 2));
            }
        }
    });
    true
}

// ---- the battle host's process ----

/// Linked, cabinet 1: the battle host started, and the server for the other cabinets.
pub(crate) fn start() {
    if !(link::linked() && link::cabinet() == 1) && test_players().is_none() {
        return;
    }
    let address = link::own().map_or(Ipv4Addr::LOCALHOST, Ipv4Addr::from);
    if link::linked() {
        start_guests(address);
    }
    // (out of DllMain, and after the game's own start)
    std::thread::spawn(move || {
        let (Ok(exe), Some(payload)) = (std::env::current_exe(), wal_payload_common::helper::payload_path()) else { return };
        for _ in 0..5 {
            let start = Instant::now();
            match host_process(address, &exe, &payload) {
                Ok(mut child) => {
                    let status = child.wait();
                    log!("galaxy: battle host ended ({status:?}) after {} s", start.elapsed().as_secs());
                }
                Err(e) => return log!("galaxy: battle host not started: {e}"),
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

/// The matching server of the other cabinets.
fn start_guests(address: Ipv4Addr) {
    match TcpListener::bind((address, GUEST_PORT)) {
        Ok(listener) => {
            log!("galaxy: matching server for the linked cabinets on {address}:{GUEST_PORT}");
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let known = stream.peer_addr().ok().and_then(|a| match a.ip() {
                        std::net::IpAddr::V4(ip) => link::pc_of(ip.octets()),
                        _ => None,
                    });
                    // (a cabinet on this PC, a test, connects from any loopback address)
                    if known.is_some() || address.is_loopback() {
                        matching::connection(stream, true);
                    }
                }
            });
        }
        Err(e) => log!("galaxy: {address}:{GUEST_PORT}: {e}"),
    }
}

/// The battle host of the game `exe`, with the payload DLL.
fn host_process(address: Ipv4Addr, exe: &Path, payload: &Path) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const STAGE: &str = "/Game/Stage/Briefing/Level/TransitionStage.TransitionStage";
    let loader = exe.with_file_name("wal-loader.exe");
    // its settings (the engine writes the file back whole at each start) and saves, apart from the
    // game's
    let dir = std::path::absolute(format!("{}\\galaxy_host", crate::drive::data_dir()))?;
    std::fs::create_dir_all(&dir)?;
    let ini = dir.join("HostEngine.ini");
    std::fs::write(
        &ini,
        format!("[/Script/EngineSettings.GameMapsSettings]\r\nGameDefaultMap={STAGE}\r\nServerDefaultMap={STAGE}\r\nLocalMapOptions=?listen\r\n"),
    )?;
    let mut cmd = std::process::Command::new(loader);
    cmd.arg(payload).arg(exe);
    cmd.args(["-server", "-nullrhi", "-nosound", "-unattended", "-NoSplash"]);
    cmd.arg(format!("-ENGINEINI={}", ini.display())).arg(format!("-UserDir={}", dir.display()));
    cmd.arg(format!("-MULTIHOME={address}")).arg(format!("-MyAddress={address}")).arg(format!("-port={BATTLE_PORT}"));
    cmd.args(["-ServerId=1", "-UseConfigHttpServer=1"]).arg(format!("-HttpServerAddress={}:{}", local(), crate::galaxy_server::PORT));
    if crate::galaxy_server::verbose() {
        cmd.arg(format!("-ABSLOG={}", dir.join("host.log").display()));
    } else {
        cmd.args(["-nolog", "-LogCmds=Global Off"]);
    }
    // a server only: no link, NESYS service or launcher input of its own, the game's log
    cmd.env("WAL_GALAXY_DEDICATED", local().to_string());
    cmd.env("WAL_GALAXY_SERVER", "0").env("WAL_LINK", "0").env("WAL_NESICA_NESYS", "0").env("WAL_GALAXY_HOST_PLAYERS", "0");
    cmd.env(wal_protocol::env::PORT, "9").env("WAL_LOG_APPEND", "1");
    if let Some(d) = exe.parent() {
        cmd.current_dir(d);
    }
    cmd.creation_flags(CREATE_NO_WINDOW);
    let child = cmd.spawn()?;
    wal_payload_common::helper::end_with_us(&child);
    log!("galaxy: battle host started on {address}:{BATTLE_PORT}");
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_unique_in_the_link() {
        // the highest id a card gives, and the highest cabinet's
        assert_eq!(own_id(100_009_999 + 7 * IDS), 100_009_999);
        assert!(100_009_999 + 7 * IDS < 1 << 31);
        assert_eq!(linked_id(10_291_502), 10_291_502);
    }

    /// The other end of a matching connection: the game, the battle host.
    struct End(TcpStream, u64);

    impl End {
        fn new(guest: bool) -> End {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let at = listener.local_addr().unwrap();
            let end = TcpStream::connect(at).unwrap();
            matching::connection(listener.accept().unwrap().0, guest);
            end.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            End(end, 0)
        }
        fn send(&mut self, typ: u64, body: Out) -> u64 {
            self.1 += 1;
            let m = Out::default().u(1, self.1).u(2, typ).msg(typ, body).0;
            self.0.write_all(&(m.len() as u32).to_le_bytes()).unwrap();
            self.0.write_all(&m).unwrap();
            self.1
        }
        /// The next message, of type `typ`: its packet, its body.
        fn wait(&mut self, typ: u64) -> (u64, Vec<u8>) {
            let m = read_frame(&mut self.0).unwrap();
            let f = Fields::parse(&m);
            assert_eq!(f.n(2), typ, "message type");
            (f.n(1), f.b(typ).to_vec())
        }
    }

    fn entry(player: u64) -> Out {
        Out::default().u(1, player).bytes(4, b"70571").u(7, matching::PLAY_MODE_BOSS)
    }

    /// Cabinet 1's player and another cabinet's (its game's server passing its messages on) in
    /// one match of a battle host, from the entries to the match closed; then a second room left
    /// by a player.
    #[test]
    fn two_cabinets_in_a_match() {
        // SAFETY: the other tests do not read it
        unsafe { std::env::set_var("WAL_GALAXY_HOST_PLAYERS", "2") };
        let mut host = End::new(false);
        let server = Out::default().u(1, 1).u(2, 1).bytes(3, b"10.0.0.1:17777").bytes(4, b"70571");
        host.send(pb::REQUEST_REGISTER_DEDICATED_SERVER, Out::default().msg(1, server));
        host.wait(pb::REQUEST_REGISTER_DEDICATED_SERVER + 1);

        // the other cabinet: a game connected to its own server, that to cabinet 1's
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let at = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                matching::connection(s, true);
            }
        });
        let own = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let game = TcpStream::connect(own.local_addr().unwrap()).unwrap();
        game.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut second = End(game, 0);
        let mut served = own.accept().unwrap().0;
        std::thread::spawn(move || {
            let conn = Conn::new(&served, false).unwrap();
            while let Ok(m) = read_frame(&mut served) {
                let f = Fields::parse(&m);
                let typ = f.n(2);
                if typ == pb::REQUEST_ENTRY_MATCHING {
                    assert!(relay_to(at, &conn, f.n(1), f.b(typ), &m));
                } else {
                    assert!(handle(&conn, typ, f.n(1), None, f.b(typ), &m));
                }
            }
            closed(&conn);
        });

        let (a, b) = (10_291_502, 10_291_502 + IDS);
        let mut first = End::new(false);
        let packet = first.send(pb::REQUEST_ENTRY_MATCHING, entry(a));
        assert_eq!(first.wait(pb::RESPONSE_ENTRY_MATCHING).0, packet);
        second.send(pb::REQUEST_ENTRY_MATCHING, entry(b));
        second.wait(pb::RESPONSE_ENTRY_MATCHING);

        let (packet, assign) = host.wait(pb::REQUEST_ASSIGN_MATCH);
        let assign = Fields::parse(&assign);
        let made = Fields::parse(assign.b(1));
        let id = made.n(1);
        // the boss battle: one team, both on it, against the computer
        assert_eq!((made.n(3), made.n(4), made.n(17), made.n(13)), (matching::PLAY_MODE_BOSS, 10, 24, 1));
        assert_eq!(Fields::parse(made.b(7)).n(1), 2);

        host.send(pb::RESPONSE_ASSIGN_MATCH, Out::default().u(1, packet).u(2, id).u(3, 0));
        for player in [&mut first, &mut second] {
            let (_, m) = player.wait(pb::NOTIFY_MATCH_MADE);
            let m = Fields::parse(&m);
            assert_eq!(Fields::parse(m.b(1)).n(1), id);
            assert_eq!(Fields::parse(m.b(2)).b(3), b"10.0.0.1:17777");
        }
        host.send(pb::NOTIFY_MATCH_OPEN, Out::default().u(1, id));
        for (player, number) in [(&mut first, a), (&mut second, b)] {
            player.wait(pb::NOTIFY_MATCH_BEGIN);
            let asked = player.send(pb::REQUEST_JOIN_MATCHING, Out::default().u(1, number).u(2, id));
            let (packet, enter) = host.wait(pb::REQUEST_ENTER_MATCH);
            let enter = Fields::parse(&enter);
            assert_eq!((enter.n(2), enter.n(3)), (id, number));
            host.send(pb::RESPONSE_ENTER_MATCH, Out::default().u(1, packet).u(2, id).u(3, number).u(4, 0));
            let (answered, joined) = player.wait(pb::RESPONSE_JOIN_MATCHING);
            assert_eq!((answered, Fields::parse(&joined).n(2)), (asked, 0));
        }
        host.send(pb::NOTIFY_MATCH_CLOSED, Out::default().u(1, id).u(2, 2));

        // the next one: a player cancels, the other one's game closes
        first.send(pb::REQUEST_ENTRY_MATCHING, entry(a));
        first.wait(pb::RESPONSE_ENTRY_MATCHING);
        first.send(pb::REQUEST_CANCEL_MATCHING, Out::default().u(1, a));
        assert_eq!(Fields::parse(&first.wait(pb::RESPONSE_CANCEL_MATCHING).1).n(2), 0);
        assert!(HOST.lock().unwrap().as_ref().unwrap().next.is_none());
        second.send(pb::REQUEST_ENTRY_MATCHING, entry(b));
        second.wait(pb::RESPONSE_ENTRY_MATCHING);
        drop(second);
        let start = Instant::now();
        while HOST.lock().unwrap().as_ref().unwrap().next.is_some() {
            assert!(start.elapsed() < Duration::from_secs(5), "the room of a player gone");
            std::thread::sleep(Duration::from_millis(20));
        }

        // both wait until the host is idle again; it is gone once it has the match: both told
        first.send(pb::REQUEST_ENTRY_MATCHING, entry(a));
        first.wait(pb::RESPONSE_ENTRY_MATCHING);
        let mut third = End::new(true);
        third.send(pb::REQUEST_ENTRY_MATCHING, entry(b));
        third.wait(pb::RESPONSE_ENTRY_MATCHING);
        host.send(pb::NOTIFY_UPDATE_DEDICATED_SERVER_STATE, Out::default().u(1, 1));
        host.wait(pb::REQUEST_ASSIGN_MATCH);
        drop(host);
        first.wait(pb::NOTIFY_MATCH_BREAK);
        third.wait(pb::NOTIFY_MATCH_BREAK);
    }

    /// Cabinet 1 without its game, for the real game as cabinet 2 on the same PC (run by hand in
    /// the game's environment; `WAL_TEST_HOST`: its `exe|payload`, `WAL_TEST_SECS`).
    #[test]
    #[ignore]
    fn cabinet_one() {
        let host = std::env::var("WAL_TEST_HOST").unwrap();
        let (exe, payload) = host.split_once('|').unwrap();
        wal_payload_common::start_helper("cabinet one");
        assert_eq!(link::serve(), 1, "cabinet 1");
        crate::galaxy_server::start();
        start_guests(link::own().unwrap().into());
        let mut child = host_process(link::own().unwrap().into(), Path::new(exe), Path::new(payload)).unwrap();
        std::thread::sleep(Duration::from_secs(std::env::var("WAL_TEST_SECS").unwrap().parse().unwrap()));
        let _ = child.kill();
    }
}
