//! Figureheads Ace's servers, the payload's own on the loopback (the game's addresses are the
//! profile's `-APIAC=` and `-MatchingServerAddress=` arguments):
//!
//! * The API server ([`API_PORT`]): `POST /v1/...`, a form (`key=value&...`, JSON lists between
//!   brackets), answered with JSON whose `res` 0 is a success: `figureheads_player.rs`.
//! * The matching server ([`MATCHING_PORT`]): one text message each way, `mode=<name>?key=value...`
//!   answered `<length> <words>`. It answers the alive check, the card's login (the player's id
//!   for the API) and logout. No battle is ever found: after 30 seconds the game plays it alone
//!   against its computer players (the battles between cabinets need Square Enix's game servers).
//!   It sends nothing by itself: the game closes the connection after 120 seconds without a
//!   message (error -20002), in the menus and the battles, but does not read it in the tutorial,
//!   where pings would pile up: the profile's `WAL_PATCHES` takes that limit off.
//!
//! Both encrypt every body: AES-128-CBC, zero padding, as `base64(IV):base64(text)`.
//!
//! `WAL_FIGUREHEADS_SERVER_LOG=1`: every request and answer in the log.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::OnceLock;

use aes::Aes128;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};
use wal_payload_common::allnet::{base64_decode, base64_encode};
use wal_payload_common::log;

use crate::figureheads_player as player;

const API_PORT: u16 = 37714;
const MATCHING_PORT: u16 = 37715;
const KEY: &[u8; 16] = b"1234512345123451";
/// The IV's base64 text and its separator, the start of every message.
const IV_TEXT: usize = 24;

fn verbose() -> bool {
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| std::env::var("WAL_FIGUREHEADS_SERVER_LOG").is_ok_and(|v| v.trim() == "1"))
}

/// Starts both servers.
pub(crate) fn start() {
    listen("API", API_PORT, api);
    listen("matching", MATCHING_PORT, matching);
}

fn listen(name: &'static str, port: u16, serve: fn(TcpStream) -> std::io::Result<()>) {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            log!("figureheads: {name} server: 127.0.0.1:{port}: {e}");
            return;
        }
    };
    log!("figureheads: {name} server on 127.0.0.1:{port}");
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                if let Err(e) = serve(stream)
                    && verbose()
                {
                    log!("figureheads: {name} server: {e}");
                }
            });
        }
    });
}

// ── the cipher ───────────────────────────────────────────────────────────────────────────

fn encrypt_with(iv: [u8; 16], text: &str) -> String {
    let aes = Aes128::new(GenericArray::from_slice(KEY));
    let mut data = text.as_bytes().to_vec();
    data.resize(data.len().next_multiple_of(16), 0);
    let mut last = iv;
    for block in data.chunks_mut(16) {
        for (b, l) in block.iter_mut().zip(last) {
            *b ^= l;
        }
        aes.encrypt_block(GenericArray::from_mut_slice(block));
        last.copy_from_slice(block);
    }
    format!("{}:{}", base64_encode(&iv), base64_encode(&data))
}

fn encrypt(text: &str) -> String {
    let mut iv = [0; 16];
    iv[..8].copy_from_slice(&player::random().to_le_bytes());
    iv[8..].copy_from_slice(&player::random().to_le_bytes());
    encrypt_with(iv, text)
}

fn decrypt(message: &str) -> Option<String> {
    let (iv, text) = message.trim().split_once(':')?;
    let mut last: [u8; 16] = base64_decode(iv.as_bytes()).try_into().ok()?;
    let mut data = base64_decode(text.as_bytes());
    if data.len() % 16 != 0 {
        return None;
    }
    let aes = Aes128::new(GenericArray::from_slice(KEY));
    for block in data.chunks_mut(16) {
        let cipher: [u8; 16] = block.try_into().unwrap();
        aes.decrypt_block(GenericArray::from_mut_slice(block));
        for (b, l) in block.iter_mut().zip(last) {
            *b ^= l;
        }
        last = cipher;
    }
    let end = data.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    Some(String::from_utf8_lossy(&data[..end]).into_owned())
}

// ── the API server ───────────────────────────────────────────────────────────────────────

/// `%XX` decoded.
fn unescape(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form(text: &str) -> Vec<(String, String)> {
    text.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), unescape(v))).collect()
}

/// One request, answered; the connection closed.
fn api(stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let path = line.split_whitespace().nth(1).unwrap_or("").trim_matches('/').to_string();
    let mut length = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = Vec::new();
    reader.take(length).read_to_end(&mut body)?;
    let body = String::from_utf8_lossy(&body);
    let request = decrypt(&body).unwrap_or_default();
    let answer = player::handle(&path, &form(&request)).to_string();
    if verbose() {
        log!("figureheads: {path} {request} -> {answer}");
    }
    let answer = encrypt(&answer);
    let mut out = stream;
    write!(
        out,
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    )?;
    out.flush()
}

// ── the matching server ──────────────────────────────────────────────────────────────────

/// Takes the first whole message off `pending`: a message has no length nor end, the next one
/// starts with its own IV. The last one is whole when its text is a number of base64 groups and
/// AES blocks.
fn next_message(pending: &mut String) -> Option<String> {
    let text = pending.get(IV_TEXT + 1..)?;
    let end = match text.find(':') {
        Some(at) => IV_TEXT + 1 + at.checked_sub(IV_TEXT)?,
        None => pending.len(),
    };
    let body = &pending[IV_TEXT + 1..end];
    if body.is_empty() || body.len() % 4 != 0 || base64_decode(body.as_bytes()).len() % 16 != 0 {
        return None;
    }
    let message = pending[..end].to_string();
    pending.drain(..end);
    Some(message)
}

/// The answer to one message (none: the game waits for nothing).
fn matching_answer(message: &str) -> Option<String> {
    let mut parts = message.split('?');
    let mode = parts.next()?.strip_prefix("mode=")?;
    let value = |key: &str| message.split('?').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == key).map_or("", |(_, v)| v);
    match mode {
        "alive" => Some("alive ok 1".into()),
        // the player's name (`\s`: a space), id and token for the API
        "loginac" => match player::login(value("sid")) {
            Some((name, token)) => Some(format!("loginac {} {} {token}", name.replace(' ', "\\s"), value("sid"))),
            None => Some("loginacfailed".into()),
        },
        // the end of the credit
        "logoutac" => {
            crate::rfid::take_off();
            Some("logoutac".into())
        }
        "BattleEntryAc" => Some("entry ok 0".into()),
        _ => None,
    }
}

/// Sends one message of the matching server.
fn send(stream: &mut TcpStream, text: &str) -> std::io::Result<()> {
    let text = encrypt(text);
    write!(stream, "{} {text}", text.len())?;
    stream.flush()
}

fn matching(mut stream: TcpStream) -> std::io::Result<()> {
    let mut pending = String::new();
    let mut buf = [0; 4096];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        // base64 text only
        pending.extend(buf[..n].iter().filter(|b| b.is_ascii_graphic()).map(|&b| b as char));
        while let Some(message) = next_message(&mut pending) {
            let Some(message) = decrypt(&message) else { continue };
            let answer = matching_answer(&message);
            if verbose() {
                log!("figureheads: matching: {message} -> {}", answer.as_deref().unwrap_or("-"));
            }
            if let Some(answer) = answer {
                send(&mut stream, &answer)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cipher_round_trip() {
        for text in ["mode=alive", "0123456789abcdef", "名前=1&x=2"] {
            assert_eq!(decrypt(&encrypt_with([7; 16], text)).as_deref(), Some(text));
        }
        // aligned: no more block
        assert_eq!(encrypt_with([0; 16], "0123456789abcdef").len(), IV_TEXT + 1 + 24);
    }

    #[test]
    fn messages_split() {
        let (a, b) = (encrypt_with([1; 16], "mode=alive"), encrypt_with([2; 16], "mode=begin?x=1"));
        let mut pending = format!("{a}{b}");
        assert_eq!(next_message(&mut pending), Some(a.clone()));
        assert_eq!(next_message(&mut pending), Some(b));
        assert_eq!(next_message(&mut pending), None);
        let mut half = a[..30].to_string();
        assert_eq!(next_message(&mut half), None);
        half.push_str(&a[30..]);
        assert_eq!(next_message(&mut half), Some(a));
    }

    #[test]
    fn forms() {
        assert_eq!(form("&a=1&b=%5B%7B%22id%22%3A1%7D%5D"), [("a".into(), "1".into()), ("b".into(), "[{\"id\":1}]".into())]);
    }
}
