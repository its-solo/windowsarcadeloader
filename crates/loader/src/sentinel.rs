//! `WAL_LOADER_SENTINEL=1`: Quake: Arcade Tournament Edition's own `glquake.exe`, wrapped by
//! Rainbow's Sentinel SuperPro shell, run without its dongle. The file stays as it is.
//!
//! **The shell.** Its entry point interprets a script (`{u16 operation, u16 type, u32 operand}`):
//! it decrypts its settings (their seed is before them), finds the key (developer id 0x8c53),
//! asks its algorithm at cell 8 two of 32 queries whose answers are in the settings, then one
//! query per encrypted section (the code, the data): the answer is the section's seed, a checksum
//! tells whether it was the right one. It fills the game's import table, reads the key's cell 0
//! every two minutes (a timer) and calls the game's entry point.
//!
//! **The key.** The shell's five SuperPro routines are replaced in the process's memory: the
//! packet and the unit found, cell 0 read as 0, the 32 queries answered from the executable's
//! settings, the sections' with [`SEEDS`]. The shell does the rest itself, its checksums
//! included: a wrong answer stops it.
//!
//! **The payload** is loaded at the shell's call of the game's entry point: the game is then
//! decrypted and its imports resolved. The image's import directory (the shell's until there) is
//! set to the game's, for the payload's hooks.

use std::ffi::c_void;

use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAllocEx, VirtualProtectEx};
use windows_sys::Win32::System::Threading::PROCESS_INFORMATION;

use super::{NtQueryInformationProcess, ProcessBasicInformation, read, wide, write};

const HASH: &str = "e3b99fd7ec2ab58ec55acc3bdf4036a42d9a7ef82830bd0de3b1c631638f30f9";

/// The image's base (no relocations).
const BASE: usize = 0x400000;
/// The settings in the file: the seed, the encrypted settings, their checksum.
const SETTINGS: usize = 0x7e200;
const SETTINGS_LEN: usize = 0x270;
/// In the settings (from the seed): the 32 queries, their answers, each masked.
const QUERIES: usize = 0x10;
const ANSWERS: usize = 0x90;
const QUERY_MASK: u32 = 0xfd06_99d6;
const ANSWER_MASK: u32 = 0x7b23_09a7;
/// The sections' queries and seeds (found from the sections' checksums: no key was read).
const SEEDS: [(u32, u32); 2] = [(0x77b0_a5df, 0x87ff_c68a), (0x77b0_0607, 0x13e2_a5b5)];

/// The SuperPro routines (stdcall, their status in ax, 0: success), their first bytes.
const FORMAT_PACKET: (usize, &[u8]) = (0xd8af50, &[0x83, 0xEC, 0x04, 0x56, 0x57]);
const FIND_FIRST_UNIT: (usize, &[u8]) = (0xd8b1a0, &[0x53, 0x56, 0x8B, 0x44, 0x24, 0x0C]);
const FIND_NEXT_UNIT: (usize, &[u8]) = (0xd8b2b0, &[0x83, 0xEC, 0x04, 0x53, 0x56, 0x57]);
const READ_CELL: (usize, &[u8]) = (0xd8b3c0, &[0x56, 0x57, 0x8B, 0x44, 0x24, 0x0C]);
const QUERY: (usize, &[u8]) = (0xd8b870, &[0x53, 0x56, 0x57, 0x8B, 0x44, 0x24, 0x10]);
/// The shell's end: `WinMain`'s arguments pushed again, the game's entry point called.
const START: (usize, &[u8]) = (0xd84aee, &[0x8B, 0x44, 0x24, 0x1C, 0x8B, 0x4C, 0x24, 0x18]);
/// The game's import table (an RVA, the settings' 0x12c).
const GAME_IMPORTS: u32 = 0x61240;

/// The shell's cipher: `data` decrypted in place, the plain words' sum returned.
fn decrypt(data: &mut [u32], mut seed: u32) -> u32 {
    let mut sum = 0u32;
    for word in data {
        seed = seed.wrapping_add((seed.wrapping_mul(17) >> 9) ^ (seed << 5));
        *word ^= seed;
        sum = sum.wrapping_add(*word);
        seed ^= sum;
    }
    sum
}

/// The key's queries and answers, from the executable's settings and [`SEEDS`].
fn answers(exe: &[u8]) -> Option<Vec<(u32, u32)>> {
    let mut words: Vec<u32> =
        exe.get(SETTINGS..SETTINGS + 4 + SETTINGS_LEN + 4)?.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    let (seed, sum) = (words[0], *words.last()?);
    let end = words.len() - 1;
    if decrypt(&mut words[1..end], seed) != sum {
        return None;
    }
    let pairs = (0..32).map(|i| (words[QUERIES / 4 + i] ^ QUERY_MASK, words[ANSWERS / 4 + i] ^ ANSWER_MASK));
    Some(pairs.chain(SEEDS).collect())
}

/// `sproQuery(packet, cell, query, response, response32, length)`: the answer looked up in
/// `table` (ended by a null query), 4 (an access refused) without one.
fn query_code(table: u32) -> Vec<u8> {
    let mut c = vec![0x56, 0x8B, 0x54, 0x24, 0x10, 0x8B, 0x12, 0xBE]; // push esi; mov edx,[esp+10h]; mov edx,[edx]; mov esi,table
    c.extend_from_slice(&table.to_le_bytes());
    c.extend_from_slice(&[
        0x8B, 0x06, // next: mov eax,[esi]
        0x85, 0xC0, 0x74, 0x1E, // test eax,eax; jz fail
        0x83, 0xC6, 0x08, // add esi,8
        0x3B, 0xC2, 0x75, 0xF3, // cmp eax,edx; jne next
        0x8B, 0x46, 0xFC, // mov eax,[esi-4]
        0x8B, 0x54, 0x24, 0x14, 0x89, 0x02, // mov edx,[esp+14h]; mov [edx],eax
        0x8B, 0x54, 0x24, 0x18, // mov edx,[esp+18h]
        0x85, 0xD2, 0x74, 0x02, 0x89, 0x02, // test edx,edx; jz ok; mov [edx],eax
        0x33, 0xC0, 0xEB, 0x05, // ok: xor eax,eax; jmp out
        0xB8, 0x04, 0x00, 0x00, 0x00, // fail: mov eax,4
        0x5E, 0xC2, 0x18, 0x00, // out: pop esi; ret 18h
    ]);
    c
}

/// Run at the shell's call of the game's entry point (`START`): the image's import directory
/// (`directory`) set to the game's, `LoadLibraryW(path)`, the replaced instructions, the jump
/// back after them.
fn start_code(at: usize, directory: usize, path: usize, load_library: usize) -> Vec<u8> {
    let mut c = vec![0x60, 0x9C, 0xC7, 0x05]; // pushad; pushfd; mov dword [directory],imports
    c.extend_from_slice(&(directory as u32).to_le_bytes());
    c.extend_from_slice(&GAME_IMPORTS.to_le_bytes());
    c.push(0x68); // push path
    c.extend_from_slice(&(path as u32).to_le_bytes());
    c.push(0xB8); // mov eax,LoadLibraryW
    c.extend_from_slice(&(load_library as u32).to_le_bytes());
    c.extend_from_slice(&[0xFF, 0xD0, 0x9D, 0x61]); // call eax; popfd; popad
    c.extend_from_slice(START.1);
    c.extend_from_slice(&jump(at + c.len(), START.0 + START.1.len()));
    c
}

fn jump(from: usize, to: usize) -> [u8; 5] {
    let mut j = [0xE9; 5];
    j[1..].copy_from_slice(&(to.wrapping_sub(from + 5) as u32).to_le_bytes());
    j
}

/// Whether `executable` is the wrapped program (else, the dump's decrypted one: an ordinary
/// start).
pub fn wanted(executable: &str) -> bool {
    std::env::var("WAL_LOADER_SENTINEL").is_ok_and(|v| v.trim() == "1")
        && std::fs::read(executable).is_ok_and(|exe| format!("{:x}", Sha256::digest(&exe)) == HASH)
}

/// `at` made writable (and left so).
unsafe fn writable(process: HANDLE, at: usize, len: usize) -> Result<(), String> {
    let mut old = 0;
    if unsafe { VirtualProtectEx(process, at as *const c_void, len, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return Err(format!("Sentinel: cannot write-enable {at:#x}"));
    }
    Ok(())
}

/// `code` over the routine at `at`, once its first bytes are `expected`.
unsafe fn replace(process: HANDLE, (at, expected): (usize, &[u8]), code: &[u8]) -> Result<(), String> {
    unsafe {
        for (i, b) in expected.iter().enumerate() {
            if read::<u8>(process, at + i)? != *b {
                return Err(format!("Sentinel: unexpected code at {at:#x}"));
            }
        }
        writable(process, at, code.len())?;
        write(process, at, code)?;
        FlushInstructionCache(process, at as *const c_void, code.len());
    }
    Ok(())
}

/// The key and the payload's start put in the suspended process.
pub unsafe fn prepare(pi: &PROCESS_INFORMATION, executable: &str, payload: &str) -> Result<String, String> {
    let exe = std::fs::read(executable).map_err(|e| format!("Sentinel: cannot read {executable}: {e}"))?;
    let answers = answers(&exe).ok_or("Sentinel: settings not decrypted")?;
    let process = pi.hProcess;
    unsafe {
        let mut info: ProcessBasicInformation = std::mem::zeroed();
        let size = size_of::<ProcessBasicInformation>() as u32;
        let status = NtQueryInformationProcess(process, 0, (&mut info as *mut ProcessBasicInformation).cast(), size, std::ptr::null_mut());
        if status != 0 {
            return Err(format!("Sentinel: cannot locate the image: {status:#x}"));
        }
        let base: u32 = read(process, info.peb + 8)?;
        if base as usize != BASE {
            return Err(format!("Sentinel: image at {base:#x}"));
        }
        let load_library = GetProcAddress(GetModuleHandleA(c"kernel32.dll".as_ptr().cast()), c"LoadLibraryW".as_ptr().cast())
            .ok_or("Sentinel: LoadLibraryW not found")? as usize;

        // memory: [the answers, a null pair][the payload's path][the start's code]
        let mut block: Vec<u8> = answers.iter().chain(&[(0, 0)]).flat_map(|(q, a)| [q.to_le_bytes(), a.to_le_bytes()].concat()).collect();
        let path_at = block.len();
        block.extend(wide(payload).iter().flat_map(|c| c.to_le_bytes()));
        let code_at = block.len();
        let mem = VirtualAllocEx(process, std::ptr::null(), code_at + 256, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as usize;
        if mem == 0 {
            return Err("Sentinel: no memory in the process".into());
        }
        // the import directory: the data directory's second entry, in a header page made writable
        let e_lfanew: u32 = read(process, BASE + 0x3C)?;
        let directory = BASE + e_lfanew as usize + 0x80;
        writable(process, directory, 4)?;
        block.extend(start_code(mem + code_at, directory, mem + path_at, load_library));
        write(process, mem, &block)?;
        FlushInstructionCache(process, mem as *const c_void, block.len());

        replace(process, FORMAT_PACKET, &[0x33, 0xC0, 0xC2, 0x04, 0x00])?; // xor eax,eax; ret 4
        replace(process, FIND_FIRST_UNIT, &[0x33, 0xC0, 0xC2, 0x08, 0x00])?;
        replace(process, FIND_NEXT_UNIT, &[0x33, 0xC0, 0xC2, 0x04, 0x00])?;
        // sproRead(packet, cell, value): mov ecx,[esp+0Ch]; mov word [ecx],0; xor eax,eax; ret 0Ch
        replace(process, READ_CELL, &[0x8B, 0x4C, 0x24, 0x0C, 0x66, 0xC7, 0x01, 0, 0, 0x33, 0xC0, 0xC2, 0x0C, 0x00])?;
        replace(process, QUERY, &query_code(mem as u32))?;
        replace(process, START, &jump(START.0, mem + code_at))?;
    }
    Ok(format!("Sentinel key emulated ({} queries), payload {payload} queued at the game's start", answers.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cipher_sums_the_plain_words() {
        // encrypted by hand: the same key stream, fed with the plain words' sum
        let plain = [0x1234_5678u32, 0xdead_beef, 0, 42];
        let (mut seed, mut sum, mut data) = (0x87ff_c68au32, 0u32, Vec::new());
        for p in plain {
            seed = seed.wrapping_add((seed.wrapping_mul(17) >> 9) ^ (seed << 5));
            data.push(p ^ seed);
            sum = sum.wrapping_add(p);
            seed ^= sum;
        }
        assert_eq!(decrypt(&mut data, 0x87ff_c68a), sum);
        assert_eq!(data, plain);
    }

    #[test]
    fn query_jumps_land_on_instructions() {
        let c = query_code(0);
        let to = |at: usize| (at as i64 + 2 + c[at + 1] as i8 as i64) as usize;
        assert_eq!(c[to(16)..][..2], [0xB8, 0x04]); // jz fail
        assert_eq!(c[to(23)..][..2], [0x8B, 0x06]); // jne next
        assert_eq!(c[to(40)..][..2], [0x33, 0xC0]); // jz ok
        assert_eq!(c[to(46)..][..2], [0x5E, 0xC2]); // jmp out
    }

    #[test]
    fn jump_is_relative() {
        assert_eq!(jump(0x1000, 0x1005), [0xE9, 0, 0, 0, 0]);
        assert_eq!(jump(0x2000, 0x1000), [0xE9, 0xFB, 0xEF, 0xFF, 0xFF]);
    }
}
