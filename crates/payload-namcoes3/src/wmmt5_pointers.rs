//! The Maximum Tune games' stage effect library (the objects animated beside the road) computes
//! the addresses in its files and objects on 32 bits (`add ecx, eax` on a pointer): right while
//! they are below 4 GB, where the cabinet's Windows put them. On a PC whose low addresses are
//! taken (drivers, overlays, Windows 10's own layout), the files are loaded above and the game
//! crashed while it loaded a race (issue #227). The same computations on 64 bits, in place: the
//! code is the same in every version (5 to 6RR), only its address changes.

use wal_payload_common::log;

/// What it computes, the original bytes, the new ones (the same length).
type Fix = (&'static str, &'static [u8], &'static [u8]);

/// The object's constructor, its first table: found in the whole image, the library is around.
/// `lea ecx, [rbx+0x40]` -> `lea rcx, ...`; the byte it takes comes from the size's `lea rbp,
/// [rax*4+0xf]`, as `lea ebp` (a few KB).
const ANCHOR: Fix = (
    "object table 1",
    b"\x8d\x4b\x40\x48\x89\x4b\x10\x8b\x4a\x20\x48\x8d\x04\xc9\x48\x8d\x2c\x85\x0f\x00\x00\x00",
    b"\x48\x8d\x4b\x40\x48\x89\x4b\x10\x8b\x4a\x20\x48\x8d\x04\xc9\x8d\x2c\x85\x0f\x00\x00\x00",
);

/// The library's code around [`ANCHOR`].
const BEFORE: usize = 0x200;
const AFTER: usize = 0x1400;

const FIXES: &[Fix] = &[
    // lea ecx, [rbx+rbp] -> lea rcx; shl rax, 5 (a size) -> shl eax, 5
    (
        "object table 2",
        b"\x8d\x0c\x2b\x48\x89\x4b\x18\x8b\x4a\x24\x48\x8d\x04\x49\x48\xc1\xe0\x05",
        b"\x48\x8d\x0c\x2b\x48\x89\x4b\x18\x8b\x4a\x24\x48\x8d\x04\x49\xc1\xe0\x05",
    ),
    (
        "object table 3",
        b"\x8d\x0c\x2b\x48\x89\x4b\x20\x8b\x4a\x28\x8b\xc1\x48\xc1\xe0\x04",
        b"\x48\x8d\x0c\x2b\x48\x89\x4b\x20\x8b\x4a\x28\x8b\xc1\xc1\xe0\x04",
    ),
    // lea eax, [rbx+rbp]; mov ecx, eax -> lea rcx, [rbx+rbp]; the test of the address (never
    // null) on eax left out
    (
        "object animation 1",
        b"\x8d\x04\x2b\x8b\xc8\x48\x89\x4b\x28\x83\xc5\x20\x48\x89\x4c\x24\x58\x85\xc0\x74\x06",
        b"\x48\x8d\x0c\x2b\x48\x89\x4b\x28\x90\x83\xc5\x20\x48\x89\x4c\x24\x58\x0f\x1f\x40\x00",
    ),
    (
        "object animation 2",
        b"\x8d\x04\x2b\x8b\xc8\x48\x89\x4b\x30\x83\xc5\x20\x48\x89\x4c\x24\x58\x85\xc0\x74\x06",
        b"\x48\x8d\x0c\x2b\x48\x89\x4b\x30\x90\x83\xc5\x20\x48\x89\x4c\x24\x58\x0f\x1f\x40\x00",
    ),
    (
        "object animation 3",
        b"\x8d\x04\x2b\x8b\xc8\x48\x89\x4b\x38\x48\x89\x4c\x24\x58\x85\xc0\x74\x06",
        b"\x48\x8d\x0c\x2b\x48\x89\x4b\x38\x90\x48\x89\x4c\x24\x58\x0f\x1f\x40\x00",
    ),
    // the file's tables: add ecx, eax -> add rcx, rax (the crash), into the padding after the
    // function
    (
        "file table 1",
        b"\x8b\x41\x30\x85\xc0\x74\x0c\x03\xc8\x8b\xc2\x48\x6b\xc0\x34\x48\x03\xc1\xc3\x33\xc0\xc3\xcc",
        b"\x8b\x41\x30\x85\xc0\x74\x0d\x48\x03\xc8\x8b\xc2\x48\x6b\xc0\x34\x48\x03\xc1\xc3\x33\xc0\xc3",
    ),
    // lea r8d, [rcx+rax] -> lea r8
    ("file table 2", b"\x8b\x41\x34\x85\xc0\x74\x12\x44\x8d\x04\x01", b"\x8b\x41\x34\x85\xc0\x74\x12\x4c\x8d\x04\x01"),
    ("file table 3", b"\x8b\x41\x38\x85\xc0\x74\x0f\x44\x8d\x04\x01", b"\x8b\x41\x38\x85\xc0\x74\x0f\x4c\x8d\x04\x01"),
    // add eax, ecx -> add rax, rcx
    ("file table 4", b"\x8b\x41\x3c\x85\xc0\x74\x03\x03\xc1\xc3\x33\xc0\xc3\xcc", b"\x8b\x41\x3c\x85\xc0\x74\x04\x48\x03\xc1\xc3\x33\xc0\xc3"),
    ("file animation 1", b"\x8b\x41\x40\x85\xc0\x74\x03\x03\xc1\xc3\x33\xc0\xc3\xcc", b"\x8b\x41\x40\x85\xc0\x74\x04\x48\x03\xc1\xc3\x33\xc0\xc3"),
    ("file animation 2", b"\x8b\x41\x44\x85\xc0\x74\x03\x03\xc1\xc3\x33\xc0\xc3\xcc", b"\x8b\x41\x44\x85\xc0\x74\x04\x48\x03\xc1\xc3\x33\xc0\xc3"),
    ("file animation 3", b"\x8b\x41\x48\x85\xc0\x74\x03\x03\xc1\xc3\x33\xc0\xc3\xcc", b"\x8b\x41\x48\x85\xc0\x74\x04\x48\x03\xc1\xc3\x33\xc0\xc3"),
    // mov eax, ecx; mov eax, [rax+rdx*4+n]; add eax, ecx -> mov eax, [rcx+rdx*4+n]; add rax, rcx
    ("animation's node", b"\x8b\xd2\x8b\xc1\x8b\x44\x90\x14\x03\xc1\xc3", b"\x8b\xd2\x8b\x44\x91\x14\x48\x03\xc1\xc3\xcc"),
    ("node's curve", b"\x8b\xd2\x8b\xc1\x8b\x44\x90\x08\x03\xc1\xc3", b"\x8b\xd2\x8b\x44\x91\x08\x48\x03\xc1\xc3\xcc"),
    // mov r8d, ecx -> mov r8, rcx
    ("curve", b"\x8b\x41\x04\x0f\x57\xe4\x0f\x28\xd9\x44\x8b\xc1\x83\xf8\x07", b"\x8b\x41\x04\x0f\x57\xe4\x0f\x28\xd9\x4c\x8b\xc1\x83\xf8\x07"),
];

/// A reader of records, elsewhere in the game, keeps a loaded file's address on 32 bits (alone
/// among the 178 callers of that function): `mov ecx, eax; add rcx, <offset>; movups xmm0, [rcx];
/// movaps [rbp+n], xmm0` (5 to 6R, the offset in another register in each version), `mov edx, eax;
/// add rdx, rdi; lea rcx, [rbp+0x30]; mov r8d, 0x88` (6RR: memcpy). Its place and `lea rcx,
/// [rax+<offset>]; nop` (or rdx).
fn records(image: &[u8]) -> Option<(usize, [u8; 5])> {
    let mut found = image.windows(15).enumerate().filter_map(|(at, w)| {
        let (rex, reg, lea) = match *w {
            [0x8b, 0xc8, rex, 0x03, reg @ 0xc8..=0xcf, 0x0f, 0x10, 0x01, 0x0f, 0x29, 0x45, ..] => (rex, reg, 0x0c),
            [0x8b, 0xd0, rex, 0x03, reg @ 0xd0..=0xd7, 0x48, 0x8d, 0x4d, 0x30, 0x41, 0xb8, 0x88, 0, 0, 0] => (rex, reg, 0x14),
            _ => return None,
        };
        // the offset: the add's r/m (REX.B), the lea's index (REX.X; rsp cannot be one)
        let rex = match (rex, reg & 7) {
            (0x48, 4) => return None,
            (0x48, _) => 0x48,
            (0x49, _) => 0x4a,
            _ => return None,
        };
        Some((at, [rex, 0x8d, lea, (reg & 7) << 3, 0x90]))
    });
    found.next().filter(|_| found.next().is_none())
}

/// The only offset of `needle` in `hay`.
fn only(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let mut found = hay.windows(needle.len()).enumerate().filter(|(_, w)| *w == needle).map(|(i, _)| i);
    found.next().filter(|_| found.next().is_none())
}

/// The fixes' places in the image, all of them or the name of the one that is not there (once).
fn locate(image: &[u8]) -> Result<Vec<(usize, &'static [u8])>, &'static str> {
    let anchor = only(image, ANCHOR.1).ok_or(ANCHOR.0)?;
    let start = anchor.saturating_sub(BEFORE);
    let library = &image[start..(anchor + AFTER).min(image.len())];
    let mut out = vec![(anchor, ANCHOR.2)];
    for &(name, old, new) in FIXES {
        out.push((start + only(library, old).ok_or(name)?, new));
    }
    Ok(out)
}

/// Applies the fixes to the game's image (before it runs: the payload is its import).
pub(crate) fn init(base: usize, image: &[u8]) {
    // (before the writes: both looked for in the game's own code)
    let records = records(image);
    match locate(image) {
        Ok(fixes) => {
            for &(at, new) in &fixes {
                crate::patches::write(base + at, new);
            }
            log!("wmmt5: stage effects' addresses on 64 bits ({} places from {:#x})", fixes.len(), fixes[0].0);
        }
        Err(name) => log!("wmmt5: stage effects' addresses left on 32 bits ({name} not found)"),
    }
    if let Some((at, new)) = records {
        crate::patches::write(base + at, &new);
        log!("wmmt5: file records' address on 64 bits ({at:#x})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_lengths() {
        for (name, old, new) in FIXES.iter().chain([&ANCHOR]) {
            assert_eq!(old.len(), new.len(), "{name}");
            assert_ne!(old, new, "{name}");
        }
    }

    #[test]
    fn records_offset_register() {
        let code = |rex, reg| [&[0xCC; 9][..], &[0x8b, 0xc8, rex, 0x03, reg, 0x0f, 0x10, 0x01, 0x0f, 0x29, 0x45, 0x50, 0xCC, 0xCC, 0xCC]].concat();
        // add rcx, rdi (6), rbx (5DX), r15 (5DX+)
        assert_eq!(records(&code(0x48, 0xcf)), Some((9, [0x48, 0x8d, 0x0c, 0x38, 0x90])));
        assert_eq!(records(&code(0x48, 0xcb)), Some((9, [0x48, 0x8d, 0x0c, 0x18, 0x90])));
        assert_eq!(records(&code(0x49, 0xcf)), Some((9, [0x4a, 0x8d, 0x0c, 0x38, 0x90])));
        // 6RR: add rdx, rdi
        let copy = [0x8b, 0xd0, 0x48, 0x03, 0xd7, 0x48, 0x8d, 0x4d, 0x30, 0x41, 0xb8, 0x88, 0, 0, 0];
        assert_eq!(records(&copy), Some((0, [0x48, 0x8d, 0x14, 0x38, 0x90])));
        assert_eq!(records(&[0xCC; 32]), None);
        assert_eq!(records(&[code(0x48, 0xcf), code(0x48, 0xcf)].concat()), None);
    }

    #[test]
    fn all_or_nothing() {
        let mut image = vec![0xCC; 0x300];
        image.extend_from_slice(ANCHOR.1);
        for (_, old, _) in FIXES {
            image.push(0xCC);
            image.extend_from_slice(old);
        }
        assert_eq!(locate(&image).unwrap().len(), FIXES.len() + 1);
        assert_eq!(locate(&image).unwrap()[0].0, 0x300);
        // another build: one place missing, nothing touched
        let n = image.len();
        image[n - 1] ^= 1;
        assert_eq!(locate(&image), Err("curve"));
        assert!(locate(&[0; 64]).is_err());
    }
}
