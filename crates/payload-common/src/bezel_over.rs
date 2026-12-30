//! A bezel over the game's picture: `WAL_BEZEL_OVER=<image.png>`, set by the launcher for the
//! user's own bezel (`--bezel`, `bezels_dir`) when its middle is transparent. Its translucent
//! parts (a glass, a frame's curved corners) are blended over the picture; the parts beside it
//! stay what draws them already (`bezel.rs`'s strips, the letterbox's `WAL_D3D9_BEZEL`, the
//! Sinden frame's backdrop): the same image at the same place, so only the part over the
//! picture is drawn here, wherever the game's window is. Not at all when its opaque parts would
//! hide the picture (its opening made for another shape: a picture stretched to the screen, a
//! two-screen layout's art): the bezel then shows beside the picture only.
//!
//! Direct3D 9: in the letterbox ([`crate::screenshot`]), at the window's resolution, after the
//! shader chain, never in the game's own back buffer. Direct3D 11 (and 10 on DXVK):
//! in the back buffer at its `Present`, or in the shader chain's swap chain (`shader_d3d11`).
//! Direct3D 8: in that swap chain, which runs for it without a shader too.
//! OpenGL: in the window's back buffer, just before the real swap (`bezel_over_gl`).

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::d3d9_quads::{self, Image, release};
use crate::log;

type P = *mut c_void;

/// The image and its opening (left, top, right, bottom; fractions of it).
fn image() -> Option<&'static (Image, [f32; 4])> {
    static IMAGE: OnceLock<Option<(Image, [f32; 4])>> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            // (`WAL_ROTATE` blends its bezel over the turned picture itself)
            if crate::rotate::angle().is_some() || crate::rotate_d3d9::screens().is_some() || crate::split_capture::active() {
                return None;
            }
            let path = std::env::var("WAL_BEZEL_OVER").ok()?;
            let path = path.trim();
            if path.is_empty() || path == "0" {
                return None;
            }
            match crate::images_d3d11::read_png(std::path::Path::new(path)) {
                Ok(i) if i.w > 0 && i.h > 0 => {
                    log!("bezel: {path} ({}x{}) over the picture", i.w, i.h);
                    let opening = opening(i.w, i.h, |x, y| i.bgra[((y * i.w + x) * 4 + 3) as usize]);
                    Some((Image { w: i.w, h: i.h, bgra: i.bgra }, opening))
                }
                Ok(_) => None,
                Err(e) => {
                    log!("bezel: {path}: {e}, not drawn over the picture");
                    None
                }
            }
        })
        .as_ref()
}

pub fn active() -> bool {
    image().is_some()
}

/// The opening of a `w`x`h` image from its `alpha`: from its center, across and down, to the
/// first opaque pixels (a glass, a translucent rim are part of it); fractions of the image.
fn opening(w: u32, h: u32, alpha: impl Fn(u32, u32) -> u8) -> [f32; 4] {
    const OPAQUE: u8 = 230;
    let (cx, cy) = (w / 2, h / 2);
    let left = (0..cx).rev().find(|&x| alpha(x, cy) >= OPAQUE).map_or(0, |x| x + 1);
    let right = (cx..w).find(|&x| alpha(x, cy) >= OPAQUE).unwrap_or(w);
    let top = (0..cy).rev().find(|&y| alpha(cx, y) >= OPAQUE).map_or(0, |y| y + 1);
    let bottom = (cy..h).find(|&y| alpha(cx, y) >= OPAQUE).unwrap_or(h);
    [left as f32 / w as f32, top as f32 / h as f32, right as f32 / w as f32, bottom as f32 / h as f32]
}

/// Whether the image at `at` leaves `picture` seen through its `opening`: at most 12% of it
/// hidden on each side (a 4:3 bezel over Battle Fantasia's and BlazBlue's 5:3 picture hides 10.2%,
/// issue #75; over a 16:9 one 12.5%: refused).
fn fits(at: [f32; 4], opening: [f32; 4], picture: [i32; 4]) -> bool {
    let [x, y, w, h] = at;
    let [l, t, r, b] = picture.map(|v| v as f32);
    let (mx, my) = ((r - l) * 0.12, (b - t) * 0.12);
    x + opening[0] * w <= l + mx && y + opening[1] * h <= t + my && x + opening[2] * w >= r - mx && y + opening[3] * h >= b - my
}

/// The `iw`x`ih` image fitted in `area` (left, top, right, bottom), its aspect kept: x, y,
/// width, height (as `bezel.rs`'s strips).
fn placed((iw, ih): (u32, u32), area: [f32; 4]) -> [f32; 4] {
    let (aw, ah) = (area[2] - area[0], area[3] - area[1]);
    let scale = (aw / iw as f32).min(ah / ih as f32);
    let (w, h) = ((iw as f32 * scale).round(), (ih as f32 * scale).round());
    [area[0] + ((aw - w) / 2.0).floor(), area[1] + ((ah - h) / 2.0).floor(), w, h]
}

/// The part of the image at `at` (x, y, width, height) over `picture` (left, top, right,
/// bottom): its rectangle (x, y, width, height) and texture coordinates (left, top, right,
/// bottom). `None`: beside it.
fn over(at: [f32; 4], picture: [i32; 4]) -> Option<([f32; 4], [f32; 4])> {
    let [x, y, w, h] = at;
    let [l, t, r, b] = picture.map(|v| v as f32);
    let (l, t, r, b) = (l.max(x), t.max(y), r.min(x + w), b.min(y + h));
    (r > l && b > t).then(|| ([l, t, r - l, b - t], [(l - x) / w, (t - y) / h, (r - x) / w, (b - y) / h]))
}

/// The device's texture of the image and its state block (device, texture, states).
static STATE9: Mutex<Option<(usize, usize, usize)>> = Mutex::new(None);

/// Where the image is drawn in a window: its rectangle (x, y, width, height), its part there
/// (left, top, right, bottom; fractions), whether the picture shows through its opening (else
/// it may only be drawn under the picture).
pub struct Place {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub fits: bool,
}

/// The image's place in `window`'s client area, its part over `clip`; `picture`: the game's
/// picture there. `frame`: the Sinden frame's opening, the image fitted in it; else on the
/// screen.
pub fn place(window: P, picture: [i32; 4], frame: Option<[i32; 4]>, clip: [i32; 4]) -> Option<Place> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    let (image, opening) = image()?;
    let area = match frame {
        Some(f) => f.map(|v| v as f32),
        None => {
            let mut origin = POINT { x: 0, y: 0 };
            unsafe { ClientToScreen(window as _, &mut origin) };
            let (sw, sh) = crate::desktop::screen_size();
            [-origin.x as f32, -origin.y as f32, (sw - origin.x) as f32, (sh - origin.y) as f32]
        }
    };
    let at = placed((image.w, image.h), area);
    let fits = fits(at, *opening, picture);
    if !fits {
        static LOGGED: std::sync::Once = std::sync::Once::new();
        LOGGED.call_once(|| log!("bezel: its opening {opening:?} is not the picture's place {picture:?}: not drawn over it"));
    }
    let (rect, uv) = over(at, clip)?;
    if fits {
        static DRAWN: std::sync::Once = std::sync::Once::new();
        DRAWN.call_once(|| log!("bezel: over the picture at {rect:?}, its part {uv:?}"));
    }
    Some(Place { rect, uv, fits })
}

/// The image (BGRA, straight alpha).
pub fn pixels() -> Option<&'static Image> {
    image().map(|(i, _)| i)
}

/// Drawn by a Direct3D present hook: a wrapper presenting with OpenGL (a dump's wined3d.dll)
/// does not draw it again at its swap (`bezel_over_gl`).
pub static DIRECT3D: AtomicBool = AtomicBool::new(false);

/// Blends the image over `picture`, a rectangle of `target` (the size of `window`'s client
/// area). `frame`: as [`place`]'s.
pub unsafe fn draw9(dev: P, target: P, window: P, picture: [i32; 4], frame: Option<[i32; 4]>) {
    let Some(image) = pixels() else { return };
    if unsafe { d3d9_quads::lost(dev) } {
        return;
    }
    let Some(Place { rect, uv, .. }) = place(window, picture, frame, picture).filter(|p| p.fits) else { return };
    let mut state = STATE9.lock().unwrap();
    if state.is_some_and(|s| s.0 != dev as usize) {
        let (_, tex, states) = state.take().unwrap();
        unsafe {
            release(tex as P);
            release(states as P);
        }
    }
    if state.is_none() {
        static FAILED: std::sync::Once = std::sync::Once::new();
        let (tex, states) = unsafe { (d3d9_quads::texture(dev, image), d3d9_quads::state_block(dev)) };
        if tex.is_null() || states.is_null() {
            FAILED.call_once(|| log!("bezel: no Direct3D 9 texture, not drawn over the picture"));
            unsafe {
                release(tex);
                release(states);
            }
            return;
        }
        DIRECT3D.store(true, Ordering::Relaxed);
        *state = Some((dev as usize, tex as usize, states as usize));
    }
    let (_, tex, states) = state.unwrap();
    unsafe {
        d3d9_quads::draw_on(dev, states as P, target, |_, _| d3d9_quads::quad_part(dev, tex as P, rect, uv));
    }
}

/// Before the device's `Reset`: the state block holds the game's resources.
pub unsafe fn reset9() {
    if let Some((_, tex, states)) = STATE9.lock().unwrap().take() {
        unsafe {
            release(tex as P);
            release(states as P);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_place_from_any_window() {
        // a 16:9 image on a 1920x1080 screen, the 4:3 picture's window at 240,0
        let window = over(placed((3840, 2160), [-240.0, 0.0, 1680.0, 1080.0]), [0, 0, 1440, 1080]).unwrap();
        assert_eq!(window, ([0.0, 0.0, 1440.0, 1080.0], [0.125, 0.0, 0.875, 1.0]));
        // the window over the whole screen, the picture letterboxed in it
        let screen = over(placed((3840, 2160), [0.0, 0.0, 1920.0, 1080.0]), [240, 0, 1680, 1080]).unwrap();
        assert_eq!(screen, ([240.0, 0.0, 1440.0, 1080.0], window.1));
    }

    #[test]
    fn opening_of_the_picture_only() {
        // a 4:3 opening (240..1680), a translucent pixel in it
        let sides = opening(1920, 1080, |x, _| if !(240..1680).contains(&x) { 255 } else if x == 400 { 128 } else { 0 });
        assert_eq!(sides, [0.125, 0.0, 0.875, 1.0]);
        let at = [0.0, 0.0, 1920.0, 1080.0];
        assert!(fits(at, sides, [240, 0, 1680, 1080]));
        // a frame a little over the picture's edges; a picture stretched to the screen
        assert!(fits(at, [0.15, 0.05, 0.85, 0.95], [240, 0, 1680, 1080]));
        assert!(!fits(at, sides, [0, 0, 1920, 1080]));
        // issue #75: a 4:3 bezel over a 1280x768 picture on a 2560x1440 screen
        let user = [0.1265625, 0.0018518518, 0.87395835, 0.99722224];
        assert!(fits([0.0, 0.0, 2560.0, 1440.0], user, [80, 0, 2480, 1440]));
        // art above and below (two screens side by side) over a 4:3 picture
        assert!(!fits(at, [0.0, 0.17, 1.0, 0.83], [240, 0, 1680, 1080]));
        assert!(fits(at, [0.0, 0.17, 1.0, 0.83], [0, 180, 1920, 900]));
    }

    #[test]
    fn image_narrower_than_the_picture() {
        // a 16:9 image on a 1920x1200 screen: bars above and below it, over a picture of the
        // whole screen
        let at = placed((1920, 1080), [0.0, 0.0, 1920.0, 1200.0]);
        assert_eq!(at, [0.0, 60.0, 1920.0, 1080.0]);
        assert_eq!(over(at, [0, 0, 1920, 1200]).unwrap(), ([0.0, 60.0, 1920.0, 1080.0], [0.0, 0.0, 1.0, 1.0]));
        assert!(over(at, [0, 0, 1920, 60]).is_none());
    }
}
