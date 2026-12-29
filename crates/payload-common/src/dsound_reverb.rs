//! DirectSound's I3DL2 environmental reverb effect, on the Windows versions without it.
//!
//! Windows 11's `dsdmo.dll` no longer has the class (`GUID_DSFX_STANDARD_I3DL2REVERB`; seen on
//! build 26200): a sound buffer's `SetFX` asking for it fails, "class not registered". Thrill
//! Drive 4 sets it on all its sound buffers at its start, showed two error boxes and crashed on the
//! missing interface (issue #116). The Waves reverb, which Windows still has, takes its place: a
//! failed `SetFX` naming the I3DL2 reverb is done again with it, and `GetObjectInPath` answers the
//! I3DL2 interface asked with one of ours, its settings turned into the Waves reverb's (level,
//! decay time, high frequencies' decay). The early reflections, delays, diffusion and density
//! have no equivalent: kept and read back only.
//!
//! The buffers with effects are found through the `DirectSoundCreate(8)` imports of the game and
//! of its folder's DLLs loaded with it. Where Windows makes the effect itself (and under Wine)
//! nothing changes.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::core::GUID;

use crate::log;

type P = *mut c_void;

const CLSID_I3DL2_REVERB: GUID = GUID::from_u128(0xef985e71_d5c7_42d4_ba4d_2d073e2e96f4);
const CLSID_WAVES_REVERB: GUID = GUID::from_u128(0x87fc0268_9a55_4360_95aa_004a1d9de26c);
const IID_I3DL2_REVERB: GUID = GUID::from_u128(0x4b166a6a_0d66_43f3_80e3_ee6280dee1a4);
const IID_WAVES_REVERB: GUID = GUID::from_u128(0x46858c3a_0dc6_45e3_b760_d4eef16cb325);
const IID_BUFFER8: GUID = GUID::from_u128(0x6825a449_7524_4d82_920f_50e36ab3ab1e);
const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);

const DSBCAPS_CTRLFX: u32 = 0x200;
const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;

/// `IDirectSound::CreateSoundBuffer`; `IDirectSoundBuffer8::SetFX`, `GetObjectInPath`.
const CREATE_SOUND_BUFFER: usize = 3;
const SET_FX: usize = 21;
const GET_OBJECT_IN_PATH: usize = 23;

fn same_guid(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

// ------------------------------------------------------------------------------------------
// The settings
// ------------------------------------------------------------------------------------------

/// `DSFXI3DL2Reverb`: levels in hundredths of a decibel, times in seconds.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct I3dl2 {
    room: i32,
    room_hf: i32,
    room_rolloff: f32,
    decay_time: f32,
    decay_hf_ratio: f32,
    reflections: i32,
    reflections_delay: f32,
    reverb: i32,
    reverb_delay: f32,
    diffusion: f32,
    density: f32,
    hf_reference: f32,
}

/// `DSFXWavesReverb`: levels in decibels, time in milliseconds.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Waves {
    in_gain: f32,
    reverb_mix: f32,
    reverb_time: f32,
    high_freq_ratio: f32,
}

/// The reverb's level is the room's and the late reverb's together, beside the untouched sound;
/// the Waves reverb's mix is a crossfade (measured: the sound's energy is 1 less the mix's, none
/// left at 0 dB): the mix with the same share of reverb.
fn to_waves(p: &I3dl2) -> Waves {
    let reverb = 10f32.powf(p.room.saturating_add(p.reverb) as f32 / 1000.0);
    Waves {
        in_gain: 0.0,
        reverb_mix: (10.0 * (reverb / (1.0 + reverb)).log10()).clamp(-96.0, 0.0),
        reverb_time: (p.decay_time * 1000.0).clamp(0.001, 3000.0),
        high_freq_ratio: p.decay_hf_ratio.clamp(0.001, 0.999),
    }
}

#[allow(clippy::too_many_arguments)]
const fn env(room_hf: i32, decay_time: f32, decay_hf_ratio: f32, reflections: i32, reflections_delay: f32, reverb: i32, reverb_delay: f32, diffusion: f32, density: f32) -> I3dl2 {
    I3dl2 { room: -1000, room_hf, room_rolloff: 0.0, decay_time, decay_hf_ratio, reflections, reflections_delay, reverb, reverb_delay, diffusion, density, hf_reference: 5000.0 }
}

/// The DirectX SDK's environments, in `DSFX_I3DL2_ENVIRONMENT_PRESET_*`'s order.
const PRESETS: [I3dl2; 30] = [
    env(-100, 1.49, 0.83, -2602, 0.007, 200, 0.011, 100.0, 100.0),   // default
    env(-100, 1.49, 0.83, -2602, 0.007, 200, 0.011, 100.0, 100.0),   // generic
    env(-6000, 0.17, 0.10, -1204, 0.001, 207, 0.002, 100.0, 100.0),  // padded cell
    env(-454, 0.40, 0.83, -1646, 0.002, 53, 0.003, 100.0, 100.0),    // room
    env(-1200, 1.49, 0.54, -370, 0.007, 1030, 0.011, 100.0, 60.0),   // bathroom
    env(-6000, 0.50, 0.10, -1376, 0.003, -1104, 0.004, 100.0, 100.0), // living room
    env(-300, 2.31, 0.64, -711, 0.012, 83, 0.017, 100.0, 100.0),     // stone room
    env(-476, 4.32, 0.59, -789, 0.020, -289, 0.030, 100.0, 100.0),   // auditorium
    env(-500, 3.92, 0.70, -1230, 0.020, -2, 0.029, 100.0, 100.0),    // concert hall
    env(0, 2.91, 1.30, -602, 0.015, -302, 0.022, 100.0, 100.0),      // cave
    env(-698, 7.24, 0.33, -1166, 0.020, 16, 0.030, 100.0, 100.0),    // arena
    env(-1000, 10.05, 0.23, -602, 0.020, 198, 0.030, 100.0, 100.0),  // hangar
    env(-4000, 0.30, 0.10, -1831, 0.002, -1630, 0.030, 100.0, 100.0), // carpeted hallway
    env(-300, 1.49, 0.59, -1219, 0.007, 441, 0.011, 100.0, 100.0),   // hallway
    env(-237, 2.70, 0.79, -1214, 0.013, 395, 0.020, 100.0, 100.0),   // stone corridor
    env(-270, 1.49, 0.86, -1204, 0.007, -4, 0.011, 100.0, 100.0),    // alley
    env(-3300, 1.49, 0.54, -2560, 0.162, -613, 0.088, 79.0, 100.0),  // forest
    env(-800, 1.49, 0.67, -2273, 0.007, -2217, 0.011, 50.0, 100.0),  // city
    env(-2500, 1.49, 0.21, -2780, 0.300, -2014, 0.100, 27.0, 100.0), // mountains
    env(-1000, 1.49, 0.83, -10000, 0.061, 500, 0.025, 100.0, 100.0), // quarry
    env(-2000, 1.49, 0.50, -2466, 0.179, -2514, 0.100, 21.0, 100.0), // plain
    env(0, 1.65, 1.50, -1363, 0.008, -1153, 0.012, 100.0, 100.0),    // parking lot
    env(-1000, 2.81, 0.14, 429, 0.014, 648, 0.021, 80.0, 60.0),      // sewer pipe
    env(-4000, 1.49, 0.10, -449, 0.007, 1700, 0.011, 100.0, 100.0),  // underwater
    env(-600, 1.10, 0.83, -400, 0.005, 500, 0.010, 100.0, 100.0),    // small room
    env(-600, 1.30, 0.83, -1000, 0.010, -200, 0.020, 100.0, 100.0),  // medium room
    env(-600, 1.50, 0.83, -1600, 0.020, -1000, 0.040, 100.0, 100.0), // large room
    env(-600, 1.80, 0.70, -1300, 0.015, -800, 0.030, 100.0, 100.0),  // medium hall
    env(-600, 1.80, 0.70, -2000, 0.030, -1400, 0.060, 100.0, 100.0), // large hall
    env(-200, 1.30, 0.90, 0, 0.002, 0, 0.010, 100.0, 75.0),          // plate
];

// ------------------------------------------------------------------------------------------
// The I3DL2 interface over a Waves reverb
// ------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Settings {
    params: I3dl2,
    preset: u32,
    quality: i32,
}

const DEFAULTS: Settings = Settings { params: PRESETS[0], preset: 0, quality: 2 };

/// The settings of each Waves reverb standing in, by its interface: a game may ask the interface
/// again and read them back. Put back to the defaults when an effect is made at that address.
static SETTINGS: Mutex<Vec<(usize, Settings)>> = Mutex::new(Vec::new());

fn settings(waves: P) -> Settings {
    let all = SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    all.iter().find(|(w, _)| *w == waves as usize).map_or(DEFAULTS, |(_, s)| *s)
}

fn keep(waves: P, new: Settings) {
    let mut all = SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    match all.iter_mut().find(|(w, _)| *w == waves as usize) {
        Some((_, s)) => *s = new,
        None => all.push((waves as usize, new)),
    }
}

/// `IDirectSoundFXI3DL2Reverb8`, holding a reference on the Waves reverb it sets.
#[repr(C)]
struct Reverb {
    vtable: *const [usize; 9],
    references: AtomicU32,
    waves: P,
}

unsafe fn method(this: P, index: usize) -> usize {
    unsafe { *(*(this as *const *const usize)).add(index) }
}

unsafe fn release(this: P) {
    let f: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(method(this, 2)) };
    unsafe { f(this) };
}

/// The settings applied to the Waves reverb, then kept.
unsafe fn apply(waves: P, new: Settings) -> i32 {
    // IDirectSoundFXWavesReverb8::SetAllParameters
    let set: unsafe extern "system" fn(P, *const Waves) -> i32 = unsafe { std::mem::transmute(method(waves, 3)) };
    let hr = unsafe { set(waves, &to_waves(&new.params)) };
    if hr >= 0 {
        keep(waves, new);
    }
    hr
}

unsafe fn waves_of(this: P) -> P {
    unsafe { (*(this as *const Reverb)).waves }
}

unsafe extern "system" fn query_interface(this: P, iid: *const GUID, out: *mut P) -> i32 {
    if iid.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    if unsafe { same_guid(&*iid, &IID_I3DL2_REVERB) || same_guid(&*iid, &IID_IUNKNOWN) } {
        unsafe {
            add_ref(this);
            *out = this;
        }
        return 0;
    }
    let waves = unsafe { waves_of(this) };
    let f: unsafe extern "system" fn(P, *const GUID, *mut P) -> i32 = unsafe { std::mem::transmute(method(waves, 0)) };
    unsafe { f(waves, iid, out) }
}

unsafe extern "system" fn add_ref(this: P) -> u32 {
    unsafe { (*(this as *const Reverb)).references.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn release_reverb(this: P) -> u32 {
    let left = unsafe { (*(this as *const Reverb)).references.fetch_sub(1, Ordering::AcqRel) - 1 };
    if left == 0 {
        let reverb = unsafe { Box::from_raw(this as *mut Reverb) };
        unsafe { release(reverb.waves) };
    }
    left
}

unsafe extern "system" fn set_all_parameters(this: P, params: *const I3dl2) -> i32 {
    if params.is_null() {
        return E_INVALIDARG;
    }
    let waves = unsafe { waves_of(this) };
    unsafe { apply(waves, Settings { params: *params, ..settings(waves) }) }
}

unsafe extern "system" fn get_all_parameters(this: P, params: *mut I3dl2) -> i32 {
    if params.is_null() {
        return E_INVALIDARG;
    }
    unsafe { *params = settings(waves_of(this)).params };
    0
}

unsafe extern "system" fn set_preset(this: P, preset: u32) -> i32 {
    let Some(params) = PRESETS.get(preset as usize) else { return E_INVALIDARG };
    let waves = unsafe { waves_of(this) };
    unsafe { apply(waves, Settings { params: *params, preset, ..settings(waves) }) }
}

unsafe extern "system" fn get_preset(this: P, preset: *mut u32) -> i32 {
    if preset.is_null() {
        return E_INVALIDARG;
    }
    unsafe { *preset = settings(waves_of(this)).preset };
    0
}

/// 0 to 3: the Waves reverb has one quality.
unsafe extern "system" fn set_quality(this: P, quality: i32) -> i32 {
    if !(0..=3).contains(&quality) {
        return E_INVALIDARG;
    }
    let waves = unsafe { waves_of(this) };
    keep(waves, Settings { quality, ..settings(waves) });
    0
}

unsafe extern "system" fn get_quality(this: P, quality: *mut i32) -> i32 {
    if quality.is_null() {
        return E_INVALIDARG;
    }
    unsafe { *quality = settings(waves_of(this)).quality };
    0
}

/// The interface over `waves`, whose reference it takes.
fn reverb_over(waves: P) -> P {
    static VTABLE: std::sync::OnceLock<[usize; 9]> = std::sync::OnceLock::new();
    let vtable = VTABLE.get_or_init(|| {
        [
            query_interface as *const () as usize,
            add_ref as *const () as usize,
            release_reverb as *const () as usize,
            set_all_parameters as *const () as usize,
            get_all_parameters as *const () as usize,
            set_preset as *const () as usize,
            get_preset as *const () as usize,
            set_quality as *const () as usize,
            get_quality as *const () as usize,
        ]
    });
    Box::into_raw(Box::new(Reverb { vtable, references: AtomicU32::new(1), waves })).cast()
}

// ------------------------------------------------------------------------------------------
// The buffers
// ------------------------------------------------------------------------------------------

/// `DSEFFECTDESC`.
#[repr(C)]
#[derive(Clone, Copy)]
struct EffectDesc {
    size: u32,
    flags: u32,
    class: GUID,
    reserved: [usize; 2],
}

type CreateFn = unsafe extern "system" fn(*const GUID, *mut P, P) -> i32;
type CreateBufferFn = unsafe extern "system" fn(P, *const u32, *mut P, P) -> i32;
type SetFxFn = unsafe extern "system" fn(P, u32, *const EffectDesc, *mut u32) -> i32;
type GetObjectFn = unsafe extern "system" fn(P, *const GUID, u32, *const GUID, *mut P) -> i32;

static ORIG_CREATE8: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_BUFFER: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_FX: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_OBJECT: AtomicUsize = AtomicUsize::new(0);

/// The `DirectSoundCreate(8)` imports (by name or by number) of the game and its DLLs wrapped.
pub fn init() {
    if crate::registry::under_wine() {
        return;
    }
    for module in crate::workarea::game_modules(crate::iat::game_module()) {
        for (name, ordinal, f, orig) in [
            ("DirectSoundCreate8", 11u16, create8 as *const () as usize, &ORIG_CREATE8),
            ("DirectSoundCreate", 1u16, create as *const () as usize, &ORIG_CREATE),
        ] {
            let o = unsafe { crate::iat::hook_module(module, "dsound.dll", name, f) }.or_else(|| unsafe { crate::iat::hook_ordinal(module, "dsound.dll", ordinal, f) });
            // the game's own import first: other hooks of ours are perhaps on it
            if let Some(o) = o.filter(|&o| o != f) {
                let _ = orig.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
            }
        }
    }
}

unsafe extern "system" fn create8(device: *const GUID, out: *mut P, outer: P) -> i32 {
    unsafe { created(&ORIG_CREATE8, device, out, outer) }
}

unsafe extern "system" fn create(device: *const GUID, out: *mut P, outer: P) -> i32 {
    unsafe { created(&ORIG_CREATE, device, out, outer) }
}

unsafe fn created(orig: &AtomicUsize, device: *const GUID, out: *mut P, outer: P) -> i32 {
    let orig: CreateFn = unsafe { std::mem::transmute(orig.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(device, out, outer) };
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe { swap(*out, CREATE_SOUND_BUFFER, create_buffer as *const () as usize, &ORIG_CREATE_BUFFER) };
    }
    hr
}

unsafe fn swap(object: P, index: usize, f: usize, orig: &AtomicUsize) {
    unsafe {
        let slot = (*(object as *const *mut usize)).add(index);
        if *slot == f {
            return;
        }
        let mut old = 0;
        if VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old) != 0 {
            let _ = orig.compare_exchange(0, *slot, Ordering::Relaxed, Ordering::Relaxed);
            *slot = f;
            VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut old);
        }
    }
}

unsafe extern "system" fn create_buffer(this: P, desc: *const u32, out: *mut P, outer: P) -> i32 {
    let orig: CreateBufferFn = unsafe { std::mem::transmute(ORIG_CREATE_BUFFER.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(this, desc, out, outer) };
    // DSBUFFERDESC { dwSize, dwFlags, ... }
    if hr >= 0 && !desc.is_null() && unsafe { *desc.add(1) } & DSBCAPS_CTRLFX != 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe {
            let buffer = *out;
            let query: unsafe extern "system" fn(P, *const GUID, *mut P) -> i32 = std::mem::transmute(method(buffer, 0));
            let mut buffer8: P = std::ptr::null_mut();
            if query(buffer, &IID_BUFFER8, &mut buffer8) >= 0 && !buffer8.is_null() {
                swap(buffer8, SET_FX, set_fx as *const () as usize, &ORIG_SET_FX);
                swap(buffer8, GET_OBJECT_IN_PATH, get_object_in_path as *const () as usize, &ORIG_GET_OBJECT);
                release(buffer8);
            }
        }
    }
    hr
}

unsafe extern "system" fn set_fx(this: P, count: u32, effects: *const EffectDesc, results: *mut u32) -> i32 {
    let orig: SetFxFn = unsafe { std::mem::transmute(ORIG_SET_FX.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(this, count, effects, results) };
    if hr >= 0 || count == 0 || effects.is_null() {
        return hr;
    }
    let mut chain = unsafe { std::slice::from_raw_parts(effects, count as usize) }.to_vec();
    let replaced: Vec<usize> = (0..chain.len()).filter(|&i| same_guid(&chain[i].class, &CLSID_I3DL2_REVERB)).collect();
    if replaced.is_empty() {
        return hr;
    }
    for &i in &replaced {
        chain[i].class = CLSID_WAVES_REVERB;
    }
    let again = unsafe { orig(this, count, chain.as_ptr(), results) };
    static TOLD: AtomicBool = AtomicBool::new(false);
    let first = !TOLD.swap(true, Ordering::Relaxed);
    if again < 0 {
        if first {
            log!("dsound: I3DL2 reverb not made ({hr:#x}), nor the Waves reverb ({again:#x})");
        }
        return hr;
    }
    if first {
        log!("dsound: Windows has no I3DL2 reverb ({hr:#x}): the Waves reverb in its place");
    }
    // the replaced effects' settings: the I3DL2 reverb's defaults
    let waves_before = |i: usize| chain[..i].iter().filter(|e| same_guid(&e.class, &CLSID_WAVES_REVERB)).count();
    for &i in &replaced {
        if let Some(waves) = unsafe { object(this, &CLSID_WAVES_REVERB, waves_before(i) as u32, &IID_WAVES_REVERB) } {
            unsafe {
                apply(waves, DEFAULTS);
                release(waves);
            }
        }
    }
    again
}

unsafe fn object(buffer: P, class: &GUID, index: u32, iid: &GUID) -> Option<P> {
    let orig: GetObjectFn = unsafe { std::mem::transmute(ORIG_GET_OBJECT.load(Ordering::Relaxed)) };
    let mut out: P = std::ptr::null_mut();
    (unsafe { orig(buffer, class, index, iid, &mut out) } >= 0 && !out.is_null()).then_some(out)
}

unsafe extern "system" fn get_object_in_path(this: P, class: *const GUID, index: u32, iid: *const GUID, out: *mut P) -> i32 {
    let orig: GetObjectFn = unsafe { std::mem::transmute(ORIG_GET_OBJECT.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(this, class, index, iid, out) };
    if hr >= 0 || class.is_null() || iid.is_null() || out.is_null() || !same_guid(unsafe { &*iid }, &IID_I3DL2_REVERB) {
        return hr;
    }
    // asked by its class, or any (GUID_All_Objects)
    let class = if same_guid(unsafe { &*class }, &CLSID_I3DL2_REVERB) { &CLSID_WAVES_REVERB } else { unsafe { &*class } };
    match unsafe { object(this, class, index, &IID_WAVES_REVERB) } {
        Some(waves) => {
            unsafe { *out = reverb_over(waves) };
            0
        }
        None => hr,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow;

    #[test]
    fn settings_in_the_waves_reverb_ranges() {
        assert_eq!(size_of::<I3dl2>(), 48);
        for p in &PRESETS {
            let w = to_waves(p);
            assert!((-96.0..=0.0).contains(&w.reverb_mix) && (0.001..=3000.0).contains(&w.reverb_time) && (0.001..=0.999).contains(&w.high_freq_ratio), "{w:?}");
        }
        let w = to_waves(&DEFAULTS.params);
        assert_eq!((w.reverb_time.round(), w.high_freq_ratio), (1490.0, 0.83));
        // -8 dB beside the sound: a mix of -8.64 dB
        assert!((w.reverb_mix + 8.64).abs() < 0.01, "{w:?}");
        // as loud as the sound: half of the energy each, the sound still there
        assert!((to_waves(&I3dl2 { room: 0, reverb: 0, ..PRESETS[0] }).reverb_mix + 3.01).abs() < 0.01);
        assert_eq!(to_waves(&I3dl2 { room: -10000, reverb: -10000, ..PRESETS[0] }).reverb_mix, -96.0);
    }

    /// Thrill Drive 4's calls on a stereo and a mono buffer (silent; passed over without a sound
    /// card). Wine makes the I3DL2 reverb itself, but has no presets.
    #[test]
    fn i3dl2_reverb_on_a_buffer() {
        unsafe {
            let dsound = LoadLibraryW(windows_sys::w!("dsound.dll"));
            let real = GetProcAddress(dsound, c"DirectSoundCreate8".as_ptr().cast()).unwrap() as usize;
            ORIG_CREATE8.store(real, Ordering::Relaxed);
            let mut ds: P = std::ptr::null_mut();
            if create8(std::ptr::null(), &mut ds, std::ptr::null_mut()) < 0 {
                eprintln!("no sound card: passed over");
                return;
            }
            let level: unsafe extern "system" fn(P, P, u32) -> i32 = std::mem::transmute(method(ds, 6));
            assert!(level(ds, GetDesktopWindow(), 2) >= 0);
            for channels in [2u16, 1] {
                // WAVEFORMATEX, packed: 44100 Hz, 16 bits
                let mut format = [0u8; 18];
                format[0] = 1;
                format[2..4].copy_from_slice(&channels.to_le_bytes());
                format[4..8].copy_from_slice(&44100u32.to_le_bytes());
                format[8..12].copy_from_slice(&(88200 * channels as u32).to_le_bytes());
                format[12..14].copy_from_slice(&(2 * channels).to_le_bytes());
                format[14] = 16;
                #[repr(C)]
                struct BufferDesc {
                    size: u32,
                    flags: u32,
                    bytes: u32,
                    reserved: u32,
                    format: *const u8,
                    algorithm: GUID,
                }
                let desc = BufferDesc { size: size_of::<BufferDesc>() as u32, flags: 0x582c0, bytes: 0x8000, reserved: 0, format: format.as_ptr(), algorithm: GUID::from_u128(0) };
                let make: CreateBufferFn = std::mem::transmute(method(ds, CREATE_SOUND_BUFFER));
                let mut buffer: P = std::ptr::null_mut();
                assert!(make(ds, (&raw const desc).cast(), &mut buffer, std::ptr::null_mut()) >= 0);
                let query: unsafe extern "system" fn(P, *const GUID, *mut P) -> i32 = std::mem::transmute(method(buffer, 0));
                let mut buffer8: P = std::ptr::null_mut();
                assert!(query(buffer, &IID_BUFFER8, &mut buffer8) >= 0);

                let effect = EffectDesc { size: size_of::<EffectDesc>() as u32, flags: 0, class: CLSID_I3DL2_REVERB, reserved: [0; 2] };
                let mut result = 0;
                let fx: SetFxFn = std::mem::transmute(method(buffer8, SET_FX));
                let hr = fx(buffer8, 1, &effect, &mut result);
                assert!(hr >= 0, "SetFX {hr:#x} ({channels} channels)");

                let all = GUID::from_u128(0xaa114de5_c262_4169_a1c8_23d698cc73b5);
                let get: GetObjectFn = std::mem::transmute(method(buffer8, GET_OBJECT_IN_PATH));
                let mut reverb: P = std::ptr::null_mut();
                let hr = get(buffer8, &all, 0, &IID_I3DL2_REVERB, &mut reverb);
                assert!(hr >= 0, "GetObjectInPath {hr:#x}");
                let set_quality: unsafe extern "system" fn(P, i32) -> i32 = std::mem::transmute(method(reverb, 7));
                let set_preset: unsafe extern "system" fn(P, u32) -> i32 = std::mem::transmute(method(reverb, 5));
                let read: unsafe extern "system" fn(P, *mut I3dl2) -> i32 = std::mem::transmute(method(reverb, 4));
                let write: unsafe extern "system" fn(P, *const I3dl2) -> i32 = std::mem::transmute(method(reverb, 3));
                set_quality(reverb, 3);
                set_preset(reverb, 10);
                let mut p = PRESETS[0];
                assert!(read(reverb, &mut p) >= 0);
                if !crate::registry::under_wine() {
                    assert_eq!(p, PRESETS[10]);
                }
                p.room = 0;
                p.reflections = 1000;
                assert!(write(reverb, &p) >= 0);
                release(reverb);
                // asked again, by its class: the settings are kept
                assert!(get(buffer8, &CLSID_I3DL2_REVERB, 0, &IID_I3DL2_REVERB, &mut reverb) >= 0);
                let mut back = PRESETS[0];
                assert!(read(reverb, &mut back) >= 0);
                assert_eq!((back.room, back.reflections), (0, 1000));
                if !crate::registry::under_wine() {
                    let mut waves: P = std::ptr::null_mut();
                    assert!(get(buffer8, &all, 0, &IID_WAVES_REVERB, &mut waves) >= 0);
                    let read: unsafe extern "system" fn(P, *mut Waves) -> i32 = std::mem::transmute(method(waves, 4));
                    let mut w = to_waves(&PRESETS[1]);
                    assert!(read(waves, &mut w) >= 0);
                    assert!((w.reverb_mix + 2.93).abs() < 0.01, "{w:?}");
                    assert_eq!(w.reverb_time, 3000.0);
                    release(waves);
                }
                release(reverb);
                // no effects left: the interface is gone
                assert!(fx(buffer8, 0, std::ptr::null(), std::ptr::null_mut()) >= 0);
                assert!(get(buffer8, &all, 0, &IID_I3DL2_REVERB, &mut reverb) < 0);
                release(buffer8);
                release(buffer);
            }
            release(ds);
        }
    }
}
