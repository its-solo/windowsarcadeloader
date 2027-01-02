//! Sega RingWide's card dispenser used by Pleasant Goat and Big Big Wolf.
//!
//! The game speaks a small framed protocol directly to COM2. A successful response is
//! `55 status reserved length payload... xor`, where the xor of the complete frame is zero.
//! Its startup probe accepts status zero and up to eight payload bytes.
//!
//! Each of the two card reels carries an RFID tag (1024 bytes) with its stock. To give a card the
//! game reads the tag's record, then writes it back with one card less (`60`: a checksum at 0x80,
//! the record at 0x40; `63`: the tag's new two byte key), before it runs the motor: a write left
//! without an answer is its RFID error. It keeps the stock it knows of each reel (backup and
//! `CounterInfo.Dat`) and refuses a reel whose stock went up: the tags are kept in the save
//! folder, and a reel that runs low is replaced by a full one with another identity.

use wal_payload_common::{log, serial};
use std::hash::{BuildHasher, Hasher};
use std::sync::Mutex;

static REQUEST: Mutex<Vec<u8>> = Mutex::new(Vec::new());
/// The two reels' tags, one after the other (empty: not read yet).
static TAGS: Mutex<Vec<u8>> = Mutex::new(Vec::new());

const TAG_SIZE: usize = 1024;
/// The tag's header (game, region, the reel's number) and its packed record.
const HEADER: usize = 0x20;
const RECORD: usize = 0x40;
const PACKED_SIZE: usize = 64;
const RECORD_SIZE: usize = 51;
/// The stock's place in the record, the most the game accepts, and when a reel is replaced.
const STOCK: usize = 0x13;
const FULL_STOCK: u16 = 780;
const LOW_STOCK: u16 = 100;

pub(crate) fn init() {
    if !std::env::var("WAL_RINGWIDE_HAPPY_PLAYGROUND_CARD")
        .is_ok_and(|v| v.trim() == "1")
    {
        return;
    }
    // The service menu is a separate executable with different code addresses.
    if !std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("XYY_RingWide.exe"))).unwrap_or(false) {
        return;
    }
    serial::install("COM2", card_dispenser);
    log!("happy-playground: card dispenser emulated on COM2");
    if std::env::var_os("WAL_RINGWIDE_HAPPY_PLAYGROUND_TRACE").is_some() {
        unsafe {
            trace_call(0x12b31, counter_init as *const () as usize);
            trace_call(0x1aa51b, read_frame as *const () as usize);
            for at in [0x1a967c, 0x1a9b62, 0x1a9c7f, 0x1aa218] {
                trace_call(at, probe as *const () as usize);
            }
        }
    }
}

unsafe fn trace_call(rva: usize, target: usize) {
    use windows_sys::Win32::System::{LibraryLoader::GetModuleHandleW, Memory::{VirtualProtect, PAGE_EXECUTE_READWRITE}};
    let at = unsafe { GetModuleHandleW(std::ptr::null()) } as usize + rva;
    let mut old = 0;
    unsafe {
        VirtualProtect(at as *const _, 5, PAGE_EXECUTE_READWRITE, &mut old);
        std::ptr::write_unaligned((at + 1) as *mut i32, target.wrapping_sub(at + 5) as i32);
        VirtualProtect(at as *const _, 5, old, &mut old);
    }
}

unsafe extern "system" fn read_frame(handle: u32, out: *mut u8) -> i16 {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let original: unsafe extern "system" fn(u32, *mut u8) -> i16 = unsafe { std::mem::transmute(base + 0x1ab910) };
    let result = unsafe { original(handle, out) };
    log!("happy-playground: read frame h={handle:#x} result={result} header={:02X?}", unsafe { std::slice::from_raw_parts(out, 5) });
    result
}

unsafe extern "system" fn probe(handle: u32, length: u32, out: *mut u8) -> i16 {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let original: unsafe extern "system" fn(u32, u32, *mut u8) -> i16 = unsafe { std::mem::transmute(base + 0x1aa490) };
    let result = unsafe { original(handle, length, out) };
    log!("happy-playground: probe h={handle:#x} length={length} result={result} data={:02X?}", unsafe { std::slice::from_raw_parts(out, length.min(8) as usize) });
    result
}

fn card_dispenser(request: &[u8]) -> Vec<u8> {
    // The game writes its startup query one byte at a time. The length byte is at offset 3;
    // it counts the seven bytes following it, making a 12 byte frame in total.
    let mut frame = REQUEST.lock().unwrap();
    let mut replies = Vec::new();
    for &byte in request {
        if frame.is_empty() && byte != 0xaa {
            continue;
        }
        frame.push(byte);
        if frame.len() >= 4 && frame.len() == usize::from(frame[3]) + 5 {
            replies.extend(answer_frame(&frame));
            frame.clear();
        }
    }
    replies
}

fn answer_frame(frame: &[u8]) -> Vec<u8> {
    if frame.len() < 5 || frame.iter().fold(0u8, |sum, byte| sum ^ byte) != 0 {
        log!("happy-playground: rejecting invalid COM2 frame {:02X?}", frame);
        return Vec::new();
    }
    let command = frame[1];
    let supported = frame[0] == 0xaa && matches!(command, 0xb0 | 0xb2 | 0xb3 | 0xb4 | 0xb9 | 0xc0 | 0x60 | 0x61 | 0x63 | 0x64 | 0x67);
    log!("happy-playground: COM2 frame {:02X?}, supported={supported}", frame);
    let mut data = match command {
        0xb0 => b"WAL_1_1\0".to_vec(),
        0x67 if frame.len() == 12 => crypt(&[1], &frame[9..11]),
        0x61 if frame.len() == 14 => {
            let address = u16::from_be_bytes([frame[7], frame[8]]) as usize;
            let length = frame[12] as usize;
            let channel = frame[4];
            let tags = tags();
            let Some(data) = tag_range(channel, address, length).map(|range| &tags[range]) else {
                return Vec::new();
            };
            log!("happy-playground: memory read channel={channel} address={address:#x} length={length}");
            crypt(data, &frame[9..11])
        },
        0x60 if frame.len() > 12 => {
            let address = u16::from_be_bytes([frame[7], frame[8]]) as usize;
            let data = crypt(&frame[11..frame.len() - 1], &frame[9..11]);
            let channel = frame[4];
            let mut tags = tags();
            let Some(range) = tag_range(channel, address, data.len()) else {
                return Vec::new();
            };
            tags[range].copy_from_slice(&data);
            log!("happy-playground: memory write channel={channel} address={address:#x} length={}", data.len());
            if address == RECORD {
                log!("happy-playground: reel {channel}: {} card(s) left", stock(&data));
                save_tags(&tags);
            }
            Vec::new()
        }
        0x60 | 0x61 | 0x67 => return Vec::new(),
        _ => Vec::new(),
    };
    if supported {
        let mut reply = vec![0x55, if command == 0xb9 { 3 } else { 0 }, 0, data.len() as u8];
        reply.append(&mut data);
        reply.push(reply.iter().fold(0, |sum, b| sum ^ b));
        return reply;
    }
    Vec::new()
}

fn crypt(data: &[u8], key: &[u8]) -> Vec<u8> {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let original: unsafe extern "C" fn(u32, *const u8, *mut u8, *const u8) = unsafe { std::mem::transmute(base + 0x1af180) };
    let mut out = vec![0; data.len()];
    unsafe { original(data.len() as u32, data.as_ptr(), out.as_mut_ptr(), key.as_ptr()) };
    out
}

fn tag_range(channel: u8, address: usize, length: usize) -> Option<std::ops::Range<usize>> {
    let tag = usize::from(channel).checked_sub(1).filter(|&tag| tag < 2)? * TAG_SIZE;
    (address + length <= TAG_SIZE).then(|| tag + address..tag + address + length)
}

fn tags_file() -> std::path::PathBuf {
    std::path::Path::new(&crate::devices::save_dir()).join("CardReels.bin")
}

/// The reels' tags, from the save folder the first time (the game's settings are loaded then).
fn tags() -> std::sync::MutexGuard<'static, Vec<u8>> {
    let mut tags = TAGS.lock().unwrap();
    if tags.is_empty() {
        *tags = std::fs::read(tags_file()).ok().filter(|t| t.len() == 2 * TAG_SIZE).unwrap_or_else(|| vec![0; 2 * TAG_SIZE]);
        for (tag, channel) in tags.chunks_mut(TAG_SIZE).zip(1u8..) {
            let left = if tag[HEADER..].starts_with(b"BVG") { stock(&tag[RECORD..RECORD + PACKED_SIZE]) } else { 0 };
            if !(LOW_STOCK..=FULL_STOCK).contains(&left) {
                new_reel(tag, channel);
            }
            write_region(tag);
            log!("happy-playground: reel {channel}: {} card(s)", stock(&tag[RECORD..RECORD + PACKED_SIZE]));
        }
        save_tags(&tags);
    }
    tags
}

fn save_tags(tags: &[u8]) {
    let file = tags_file();
    let new = file.with_extension("new");
    if let Err(e) = std::fs::write(&new, tags).and_then(|()| std::fs::rename(&new, &file)) {
        log!("happy-playground: {} not written: {e}", file.display());
    }
}

/// The stock of a packed record, decoded by the game's own code.
fn stock(packed: &[u8]) -> u16 {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let unpack: unsafe extern "C" fn(*const u8, u32, *mut u8, *mut u8, u32) -> i32 =
        unsafe { std::mem::transmute(base + 0x1ad2e5) };
    // the game's buffers: each one byte longer than its data
    let mut record = [0u8; RECORD_SIZE + 1];
    let mut key = [0u8; 3];
    unsafe { unpack(packed.as_ptr(), PACKED_SIZE as u32, record.as_mut_ptr(), key.as_mut_ptr(), 2) };
    u16::from_le_bytes([record[STOCK], record[STOCK + 1]])
}

/// A full reel with an identity of its own: the game looks its stock up by the record's bytes
/// 8 to 0x12 and the header's number (backup), and by the record's last 30 bytes
/// (`CounterInfo.Dat`). Packed by the game's own record encoder.
fn new_reel(tag: &mut [u8], channel: u8) {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let id = std::collections::hash_map::RandomState::new().build_hasher().finish().to_le_bytes();
    let mut record = [0u8; RECORD_SIZE];
    record[8] = channel;
    record[9..0x11].copy_from_slice(&id);
    record[STOCK..STOCK + 2].copy_from_slice(&FULL_STOCK.to_le_bytes());
    record[0x15] = channel;
    record[0x16..0x1e].copy_from_slice(&id);
    let mut key = [0u8; 3];
    let pack: unsafe extern "C" fn(*const u8, u32, *mut u8, *mut u8, u32) -> i32 =
        unsafe { std::mem::transmute(base + 0x1ad1b9) };
    tag.fill(0);
    // the packed record and the encoder's closing zero
    let result = unsafe { pack(record.as_ptr(), RECORD_SIZE as u32, tag[RECORD..].as_mut_ptr(), key.as_mut_ptr(), 2) };
    tag[HEADER..HEADER + 3].copy_from_slice(b"BVG");
    tag[HEADER + 9] = channel;
    tag[HEADER + 10..HEADER + 13].copy_from_slice(&id[..3]);
    log!("happy-playground: reel {channel}: a new one (result {result})");
}

/// The header's region, the one the game selected in its settings.
fn write_region(tag: &mut [u8]) {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    unsafe {
        let settings = std::ptr::read_unaligned((base + 0x253b81c) as *const usize);
        if settings != 0 {
            let region = std::ptr::read((settings + 0xa8) as *const u8) as usize;
            if region < 4 {
                tag[HEADER + 3..HEADER + 6].copy_from_slice(std::slice::from_raw_parts((base + 0x2a3e44 + region * 3) as *const u8, 3));
            }
        }
    }
}

unsafe extern "C" fn counter_init() -> i32 {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let original: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(base + 0x125b0) };
    let result = unsafe { original() };
    unsafe {
        let object = std::ptr::read_unaligned((base + 0x253b83c) as *const usize);
        log!("happy-playground: counter init result={result} error={} object={:02X?}",
            std::ptr::read_unaligned((base + 0x2a3e50) as *const u32),
            std::slice::from_raw_parts(object as *const u8, 64));
    }
    std::thread::spawn(move || {
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            log!("happy-playground: startup error={:#x} switches={:02X?}",
                unsafe { std::ptr::read_volatile((base + 0x2a3e50) as *const u32) },
                unsafe { std::slice::from_raw_parts((base + 0x2b023c + 0x140) as *const u8, 16) });
        }
    });
    result
}
