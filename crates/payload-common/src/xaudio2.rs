//! XAudio2 2.0-2.7 on native Windows: the engine's start and its output (mastering) voice.
//! Failures are logged: a game without a sound output often ends on a check of its own, with
//! nothing in the log (Transformers: Shadows Rising: `DebugBreak`, exit code 0x80000003). An
//! output voice refused in the format asked (0, 0: the sound device's own) is asked again in
//! 48 kHz stereo.

use std::ffi::c_void;
use std::sync::Mutex;

use windows_sys::core::GUID;

use crate::log;

type P = *mut c_void;
type InitializeFn = unsafe extern "system" fn(P, u32, u32) -> i32;
type MasteringFn = unsafe extern "system" fn(P, *mut P, u32, u32, u32, u32, P) -> i32;

/// `IXAudio2`, the same in 2.0 to 2.7 (2.8 and later: another interface, not a COM class).
pub const IID_IXAUDIO2: u128 = 0x8bcf1f58_9fe7_4583_8ac6_e2adc465c8bb;
const INITIALIZE: usize = 5;
const CREATE_MASTERING_VOICE: usize = 10;

/// The vtables hooked, with their two original functions (each XAudio2 DLL has its own).
static VTABLES: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());

fn originals(this: P) -> Option<(usize, usize)> {
    let vtable = unsafe { *(this as *const usize) };
    let list = VTABLES.lock().unwrap_or_else(|e| e.into_inner());
    list.iter().find(|v| v.0 == vtable).map(|v| (v.1, v.2))
}

/// An object the game created through COM: hooked when it is an XAudio2 engine.
///
/// # Safety
/// `iid` null or valid; `object` null or an object of that interface.
pub unsafe fn created(iid: *const GUID, object: P) {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    if iid.is_null() || object.is_null() {
        return;
    }
    let (a, b) = (unsafe { &*iid }, GUID::from_u128(IID_IXAUDIO2));
    if (a.data1, a.data2, a.data3, a.data4) != (b.data1, b.data2, b.data3, b.data4) {
        return;
    }
    let vtable = unsafe { *(object as *const *mut usize) };
    let mut list = VTABLES.lock().unwrap_or_else(|e| e.into_inner());
    if list.iter().any(|v| v.0 == vtable as usize) {
        return;
    }
    let len = (CREATE_MASTERING_VOICE + 1) * size_of::<usize>();
    let mut old = 0;
    if unsafe { VirtualProtect(vtable.cast(), len, PAGE_READWRITE, &mut old) } == 0 {
        return;
    }
    unsafe {
        list.push((vtable as usize, vtable.add(INITIALIZE).read(), vtable.add(CREATE_MASTERING_VOICE).read()));
        vtable.add(INITIALIZE).write(initialize as *const () as usize);
        vtable.add(CREATE_MASTERING_VOICE).write(create_mastering_voice as *const () as usize);
        VirtualProtect(vtable.cast(), len, old, &mut old);
    }
}

unsafe extern "system" fn initialize(this: P, flags: u32, processor: u32) -> i32 {
    let Some((orig, _)) = originals(this) else { return 0x8000_4005_u32 as i32 };
    let orig: InitializeFn = unsafe { std::mem::transmute(orig) };
    let hr = unsafe { orig(this, flags, processor) };
    if hr < 0 {
        log!("xaudio2: the sound engine's start failed: {hr:#x} (flags {flags:#x}, processors {processor:#x})");
    }
    hr
}

unsafe extern "system" fn create_mastering_voice(this: P, voice: *mut P, channels: u32, rate: u32, flags: u32, device: u32, effects: P) -> i32 {
    let Some((_, orig)) = originals(this) else { return 0x8000_4005_u32 as i32 };
    let orig: MasteringFn = unsafe { std::mem::transmute(orig) };
    let hr = unsafe { orig(this, voice, channels, rate, flags, device, effects) };
    if hr >= 0 {
        log!("xaudio2: output voice made ({channels} channels, {rate} Hz asked, 0: the device's)");
        return hr;
    }
    log!("xaudio2: no output voice: {hr:#x} ({channels} channels, {rate} Hz asked, 0: the device's; device {device}): is a sound output connected and enabled in Windows?");
    if (channels, rate) == (2, 48000) {
        return hr;
    }
    let again = unsafe { orig(this, voice, 2, 48000, flags, device, effects) };
    log!("xaudio2: output voice asked again in 48000 Hz stereo: {again:#x}");
    if again >= 0 { again } else { hr }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Refuses every format but 48 kHz stereo, and any device but the first.
    unsafe extern "system" fn picky(_: P, voice: *mut P, channels: u32, rate: u32, _: u32, device: u32, _: P) -> i32 {
        if (channels, rate, device) != (2, 48000, 0) {
            return 0x8896_0001_u32 as i32;
        }
        unsafe { *voice = 0x1234 as P };
        0
    }

    #[test]
    fn refused_format_asked_again_in_stereo() {
        let mut vtable = [0usize; CREATE_MASTERING_VOICE + 1];
        vtable[CREATE_MASTERING_VOICE] = picky as *const () as usize;
        let mut object = vtable.as_mut_ptr();
        let this: P = (&raw mut object).cast();
        // another interface: left alone
        unsafe { created(&GUID::from_u128(1), this) };
        assert!(originals(this).is_none());
        unsafe { created(&GUID::from_u128(IID_IXAUDIO2), this) };
        let make = unsafe { std::mem::transmute::<usize, MasteringFn>((&raw const vtable[CREATE_MASTERING_VOICE]).read_volatile()) };
        let mut voice: P = std::ptr::null_mut();
        assert_eq!(unsafe { make(this, &mut voice, 0, 0, 0, 0, std::ptr::null_mut()) }, 0);
        assert_eq!(voice as usize, 0x1234);
        // no device: the first error kept
        assert_eq!(unsafe { make(this, &mut voice, 0, 0, 0, 5, std::ptr::null_mut()) }, 0x8896_0001_u32 as i32);
    }
}
