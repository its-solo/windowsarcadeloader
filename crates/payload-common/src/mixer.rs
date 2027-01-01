//! The winmm mixer calls of a game taking the sound output's speakers line (`MIXERLINE`'s
//! `DST_SPEAKERS`) and its volume control at its start, any failure ending it (Plants vs. Zombies'
//! Shell, a C++ exception before its window; Wartran Troopers' `sound.dll`, its "failed
//! mixerGetLineInfo." box). On Windows a sound output is a mixer whose line is its kind's: an
//! HDMI screen or S/PDIF output (digital) has no speakers line. The mixer's first output line is
//! taken instead; without a volume to set, the game goes on.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{iat, log};

const HANDLE: u32 = 0x8000_0000;
const QUERY_MASK: u32 = 0xf;
const BY_COMPONENT_TYPE: u32 = 3;
const FULL_VOLUME: u32 = 0xffff;

static NUM_DEVS: AtomicUsize = AtomicUsize::new(0);
static OPEN: AtomicUsize = AtomicUsize::new(0);
static CLOSE: AtomicUsize = AtomicUsize::new(0);
static CAPS: AtomicUsize = AtomicUsize::new(0);
static LINE_INFO: AtomicUsize = AtomicUsize::new(0);
static LINE_CONTROLS: AtomicUsize = AtomicUsize::new(0);
static GET_DETAILS: AtomicUsize = AtomicUsize::new(0);
static SET_DETAILS: AtomicUsize = AtomicUsize::new(0);

type Call3 = unsafe extern "system" fn(usize, usize, u32) -> u32;

fn call3(orig: &AtomicUsize, a: usize, b: usize, c: u32) -> u32 {
    let orig: Call3 = unsafe { std::mem::transmute(orig.load(Ordering::Relaxed)) };
    unsafe { orig(a, b, c) }
}

/// The calls of the program (`None`) or of the module loaded at this base.
pub fn init(module: Option<usize>) {
    for (name, hook, orig) in [
        ("mixerGetNumDevs", num_devs as *const () as usize, &NUM_DEVS),
        ("mixerOpen", open as *const () as usize, &OPEN),
        ("mixerClose", close as *const () as usize, &CLOSE),
        ("mixerGetDevCapsA", caps as *const () as usize, &CAPS),
        ("mixerGetLineInfoA", line_info as *const () as usize, &LINE_INFO),
        ("mixerGetLineControlsA", line_controls as *const () as usize, &LINE_CONTROLS),
        ("mixerGetControlDetailsA", get_details as *const () as usize, &GET_DETAILS),
        ("mixerSetControlDetails", set_details as *const () as usize, &SET_DETAILS),
    ] {
        let hooked = match module {
            Some(base) => unsafe { iat::hook_module(base, "winmm.dll", name, hook) },
            None => unsafe { iat::hook("winmm.dll", name, hook) },
        };
        match hooked {
            Some(o) => orig.store(o, Ordering::Relaxed),
            None => log!("mixer: {name} not imported"),
        }
    }
}

unsafe extern "system" fn num_devs() -> u32 {
    let orig: unsafe extern "system" fn() -> u32 = unsafe { std::mem::transmute(NUM_DEVS.load(Ordering::Relaxed)) };
    unsafe { orig() }.max(1)
}

unsafe extern "system" fn open(mixer: *mut usize, id: u32, callback: usize, instance: usize, flags: u32) -> u32 {
    type Open = unsafe extern "system" fn(*mut usize, u32, usize, usize, u32) -> u32;
    let orig: Open = unsafe { std::mem::transmute(OPEN.load(Ordering::Relaxed)) };
    ignored("mixerOpen", unsafe { orig(mixer, id, callback, instance, flags) })
}

unsafe extern "system" fn close(mixer: usize) -> u32 {
    let orig: unsafe extern "system" fn(usize) -> u32 = unsafe { std::mem::transmute(CLOSE.load(Ordering::Relaxed)) };
    ignored("mixerClose", unsafe { orig(mixer) })
}

unsafe extern "system" fn caps(id: usize, caps: usize, size: u32) -> u32 {
    ignored("mixerGetDevCaps", call3(&CAPS, id, caps, size))
}

unsafe extern "system" fn line_info(mixer: usize, line: usize, flags: u32) -> u32 {
    let r = with_first_line(flags, |first, flags| {
        if first {
            // MIXERLINE's dwDestination
            unsafe { *((line + 4) as *mut u32) = 0 };
        }
        call3(&LINE_INFO, mixer, line, flags)
    });
    ignored("mixerGetLineInfo", r)
}

/// `ask` with the game's flags; a line asked by its kind that the mixer lacks: its first
/// output line (`ask(true, ..)`, `MIXER_GETLINEINFOF_DESTINATION`).
fn with_first_line(flags: u32, mut ask: impl FnMut(bool, u32) -> u32) -> u32 {
    let r = ask(false, flags);
    if r == 0 || flags & QUERY_MASK != BY_COMPONENT_TYPE {
        return r;
    }
    let first = ask(true, flags & HANDLE);
    log!("mixer: no speakers line on the sound output ({r}), its first line taken ({first})");
    first
}

unsafe extern "system" fn line_controls(mixer: usize, controls: usize, flags: u32) -> u32 {
    ignored("mixerGetLineControls", call3(&LINE_CONTROLS, mixer, controls, flags))
}

unsafe extern "system" fn get_details(mixer: usize, details: usize, flags: u32) -> u32 {
    let r = call3(&GET_DETAILS, mixer, details, flags);
    if r != 0 {
        // MIXERCONTROLDETAILS' paDetails: the one volume asked
        unsafe { **((details + 20) as *const *mut u32) = FULL_VOLUME };
    }
    ignored("mixerGetControlDetails", r)
}

unsafe extern "system" fn set_details(mixer: usize, details: usize, flags: u32) -> u32 {
    ignored("mixerSetControlDetails", call3(&SET_DETAILS, mixer, details, flags))
}

/// Success, whatever the mixer's answer.
fn ignored(name: &str, r: u32) -> u32 {
    if r != 0 {
        log!("mixer: {name} failed ({r}), ignored");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_line_only_without_the_kind_asked() {
        let mut asked = Vec::new();
        assert_eq!(with_first_line(HANDLE | BY_COMPONENT_TYPE, |first, flags| { asked.push((first, flags)); if first { 0 } else { 1024 } }), 0);
        assert_eq!(asked, [(false, HANDLE | BY_COMPONENT_TYPE), (true, HANDLE)]);
        asked.clear();
        assert_eq!(with_first_line(HANDLE | BY_COMPONENT_TYPE, |first, flags| { asked.push((first, flags)); 0 }), 0);
        assert_eq!(with_first_line(HANDLE | 1, |first, flags| { asked.push((first, flags)); 5 }), 5);
        assert_eq!(asked.len(), 2);
    }
}
