//! `WAL_HIGH_MEMORY=1` (debugging, 64-bit): the free addresses below 4 GB reserved when the
//! payload starts, so that the game's memory is above. A game that keeps an address on 32 bits
//! works or not depending on the PC's memory layout: with this it fails on every PC
//! (Wangan Midnight Maximum Tune, issue #227).

#[cfg(target_pointer_width = "64")]
pub fn init() {
    use windows_sys::Win32::System::Memory::{MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, VirtualAlloc, VirtualQuery};

    if !std::env::var("WAL_HIGH_MEMORY").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    const LIMIT: usize = 1 << 32;
    const GRANULARITY: usize = 0x10000;
    let (mut at, mut reserved) = (GRANULARITY, 0usize);
    while at < LIMIT {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        let end = (info.BaseAddress as usize + info.RegionSize).min(LIMIT);
        if info.State == MEM_FREE {
            let start = at.next_multiple_of(GRANULARITY);
            if start < end && !unsafe { VirtualAlloc(start as *const _, end - start, MEM_RESERVE, PAGE_NOACCESS) }.is_null() {
                reserved += end - start;
            }
        }
        at = end.max(at + 0x1000);
    }
    crate::log!("high memory: {} MB below 4 GB reserved, the game's memory above", reserved >> 20);
}

#[cfg(not(target_pointer_width = "64"))]
pub fn init() {}
