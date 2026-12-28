//! The user's bezel over an OpenGL game's picture (`bezel_over`): a quad blended into the
//! window's back buffer before each swap, after the payload's own scaling (`glscale`, `glview`)
//! and Sinden frame. This module's swap hooks are the first made, so the last called; the
//! RingEdge games' scaling, in the hot patched `wglSwapBuffers`, calls [`after_scaling`].
//!
//! A compatibility context draws it with the fixed functions, all of its state pushed; a core
//! one with a shader, what it changes put back by hand.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::log;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

type P = *mut c_void;

static ORIG_GDI_SWAP: AtomicUsize = AtomicUsize::new(0);
static ORIG_WGL_SWAP: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_PROC: AtomicUsize = AtomicUsize::new(0);
/// The real `wglSwapBuffers` handed out by `GetProcAddress`.
static ORIG_PROC_SWAP: AtomicUsize = AtomicUsize::new(0);
/// [`after_scaling`] draws it: the imports' hooks do not.
static SCALED_LATER: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
/// The picture's place in the window of the swap under way ([`picture`]).
static PICTURE: Mutex<Option<[i32; 4]>> = Mutex::new(None);

pub fn init() {
    if !crate::bezel_over::active() {
        return;
    }
    crate::late_hooks::hook("gdi32.dll", "SwapBuffers", gdi_swap as *const () as usize, &ORIG_GDI_SWAP);
    crate::late_hooks::hook("opengl32.dll", "wglSwapBuffers", wgl_swap as *const () as usize, &ORIG_WGL_SWAP);
    crate::late_hooks::hook("kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize, &ORIG_GET_PROC);
}

/// The payload's scaling put the picture at `rect` (left, top, right, bottom from the window's
/// top left corner) for the swap under way; the whole window without.
pub fn picture(rect: [i32; 4]) {
    *PICTURE.lock().unwrap() = Some(rect);
}

unsafe extern "system" fn get_proc_address(module: P, name: *const u8) -> usize {
    let orig: unsafe extern "system" fn(P, *const u8) -> usize = unsafe { std::mem::transmute(ORIG_GET_PROC.load(Ordering::Relaxed)) };
    let f = unsafe { orig(module, name) };
    // by name (not an ordinal); a hook of the payload never kept as the original
    if f != 0 && name as usize > 0xffff && unsafe { CStr::from_ptr(name.cast()) }.to_bytes() == b"wglSwapBuffers" {
        if f != proc_swap as *const () as usize {
            ORIG_PROC_SWAP.store(f, Ordering::Relaxed);
        }
        return proc_swap as *const () as usize;
    }
    f
}

unsafe extern "system" fn gdi_swap(dc: P) -> i32 {
    unsafe { swap(dc, &ORIG_GDI_SWAP) }
}

unsafe extern "system" fn wgl_swap(dc: P) -> i32 {
    unsafe { swap(dc, &ORIG_WGL_SWAP) }
}

unsafe extern "system" fn proc_swap(dc: P) -> i32 {
    unsafe { swap(dc, &ORIG_PROC_SWAP) }
}

unsafe fn swap(dc: P, orig: &AtomicUsize) -> i32 {
    // a swap calling another hooked one (a wrapper in the game's directory): drawn once
    thread_local! { static SWAPPING: Cell<bool> = const { Cell::new(false) }; }
    let orig: unsafe extern "system" fn(P) -> i32 = unsafe { std::mem::transmute(orig.load(Ordering::Relaxed)) };
    if SWAPPING.replace(true) {
        return unsafe { orig(dc) };
    }
    if !SCALED_LATER.load(Ordering::Relaxed) {
        unsafe { draw(dc) };
    }
    let result = unsafe { orig(dc) };
    SWAPPING.set(false);
    result
}

/// In the hot patched `wglSwapBuffers`, its scaling done.
pub unsafe fn after_scaling(dc: P) {
    if crate::bezel_over::active() {
        SCALED_LATER.store(true, Ordering::Relaxed);
        unsafe { draw(dc) };
    }
}

macro_rules! gl_functions {
    ($($field:ident $name:literal fn($($t:ty),*) $(-> $r:ty)?;)* ; $($ofield:ident $oname:literal fn($($ot:ty),*) $(-> $or:ty)?;)*) => {
        /// The OpenGL functions: 1.1's, then the later ones the context may lack.
        struct Gl {
            $($field: unsafe extern "system" fn($($t),*) $(-> $r)?,)*
            $($ofield: Option<unsafe extern "system" fn($($ot),*) $(-> $or)?>,)*
        }

        /// Looked up with the first swap's context current.
        fn gl() -> Option<&'static Gl> {
            static GL: OnceLock<Option<Gl>> = OnceLock::new();
            GL.get_or_init(|| unsafe {
                let module = GetModuleHandleW(windows_sys::w!("opengl32.dll"));
                let core = |name: &CStr| GetProcAddress(module, name.as_ptr().cast());
                let wgl: unsafe extern "system" fn(*const c_char) -> usize = std::mem::transmute(core(c"wglGetProcAddress")?);
                Some(Gl {
                    $($field: std::mem::transmute(core($name)?),)*
                    $($ofield: match wgl($oname.as_ptr()) {
                        // failures: 0 to 3, -1
                        0..=3 | usize::MAX => None,
                        f => Some(std::mem::transmute(f)),
                    },)*
                })
            })
            .as_ref()
        }
    };
}

gl_functions! {
    get_integer c"glGetIntegerv" fn(u32, *mut i32);
    get_boolean c"glGetBooleanv" fn(u32, *mut u8);
    get_string c"glGetString" fn(u32) -> *const c_char;
    get_error c"glGetError" fn() -> u32;
    enable c"glEnable" fn(u32);
    disable c"glDisable" fn(u32);
    is_enabled c"glIsEnabled" fn(u32) -> u8;
    viewport c"glViewport" fn(i32, i32, i32, i32);
    draw_buffer c"glDrawBuffer" fn(u32);
    color_mask c"glColorMask" fn(u8, u8, u8, u8);
    polygon_mode c"glPolygonMode" fn(u32, u32);
    blend_func c"glBlendFunc" fn(u32, u32);
    gen_textures c"glGenTextures" fn(i32, *mut u32);
    bind_texture c"glBindTexture" fn(u32, u32);
    tex_parameter c"glTexParameteri" fn(u32, u32, i32);
    tex_image c"glTexImage2D" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const u8);
    tex_env c"glTexEnvi" fn(u32, u32, i32);
    pixel_store c"glPixelStorei" fn(u32, i32);
    draw_arrays c"glDrawArrays" fn(u32, i32, i32);
    push_attrib c"glPushAttrib" fn(u32);
    pop_attrib c"glPopAttrib" fn();
    matrix_mode c"glMatrixMode" fn(u32);
    push_matrix c"glPushMatrix" fn();
    pop_matrix c"glPopMatrix" fn();
    load_identity c"glLoadIdentity" fn();
    begin c"glBegin" fn(u32);
    end c"glEnd" fn();
    color c"glColor4f" fn(f32, f32, f32, f32);
    tex_coord c"glTexCoord2f" fn(f32, f32);
    vertex c"glVertex2f" fn(f32, f32);
    ;
    active_texture c"glActiveTexture" fn(u32);
    bind_buffer c"glBindBuffer" fn(u32, u32);
    bind_framebuffer c"glBindFramebuffer" fn(u32, u32);
    bind_sampler c"glBindSampler" fn(u32, u32);
    blend_equation c"glBlendEquation" fn(u32);
    blend_equation_separate c"glBlendEquationSeparate" fn(u32, u32);
    blend_func_separate c"glBlendFuncSeparate" fn(u32, u32, u32, u32);
    use_program c"glUseProgram" fn(u32);
    create_shader c"glCreateShader" fn(u32) -> u32;
    shader_source c"glShaderSource" fn(u32, i32, *const *const c_char, *const i32);
    compile_shader c"glCompileShader" fn(u32);
    create_program c"glCreateProgram" fn() -> u32;
    attach_shader c"glAttachShader" fn(u32, u32);
    link_program c"glLinkProgram" fn(u32);
    get_program c"glGetProgramiv" fn(u32, u32, *mut i32);
    get_uniform c"glGetUniformLocation" fn(u32, *const c_char) -> i32;
    uniform1 c"glUniform1i" fn(i32, i32);
    uniform4 c"glUniform4f" fn(i32, f32, f32, f32, f32);
    gen_arrays c"glGenVertexArrays" fn(i32, *mut u32);
    bind_array c"glBindVertexArray" fn(u32);
}

const TEXTURE_2D: u32 = 0x0DE1;
const BLEND: u32 = 0x0BE2;
const DEPTH_TEST: u32 = 0x0B71;
const STENCIL_TEST: u32 = 0x0B90;
const SCISSOR_TEST: u32 = 0x0C11;
const CULL_FACE: u32 = 0x0B44;
const RASTERIZER_DISCARD: u32 = 0x8C89;
const FRAMEBUFFER_SRGB: u32 = 0x8DB9;
const FRONT_AND_BACK: u32 = 0x0408;
const FILL: u32 = 0x1B02;
const FUNC_ADD: u32 = 0x8006;
const DRAW_FRAMEBUFFER: u32 = 0x8CA9;

/// What one context holds: the image's texture; a core one's program, its uniform (the image's
/// part) and its empty vertex array.
#[derive(Clone, Copy)]
struct Names {
    texture: u32,
    core: Option<(u32, i32, u32)>,
}

impl Gl {
    unsafe fn get(&self, name: u32) -> i32 {
        let mut v = [0i32; 4];
        unsafe { (self.get_integer)(name, v.as_mut_ptr()) };
        v[0]
    }

    /// A core profile context (3.2 and later): no fixed functions.
    unsafe fn core_profile(&self) -> bool {
        let version = unsafe { (self.get_string)(0x1F02) };
        if version.is_null() {
            return false;
        }
        core_version(&unsafe { CStr::from_ptr(version) }.to_string_lossy()) && unsafe { self.get(0x9126) } & 1 != 0 // GL_CONTEXT_PROFILE_MASK
    }

    unsafe fn upload(&self) -> Option<u32> {
        let image = crate::bezel_over::pixels()?;
        unsafe {
            if self.get(0x0D33) < image.w.max(image.h) as i32 {
                return None; // GL_MAX_TEXTURE_SIZE
            }
            let bound = self.get(0x8069);
            let unpack = self.bind_buffer.map(|bind| {
                let buffer = self.get(0x88EF);
                bind(0x88EC, 0);
                (bind, buffer)
            });
            // GL_UNPACK_ROW_LENGTH, SKIP_ROWS, SKIP_PIXELS, ALIGNMENT, SWAP_BYTES
            let store = [(0x0CF2, 0), (0x0CF3, 0), (0x0CF4, 0), (0x0CF5, 4), (0x0CF0, 0)].map(|(name, value)| {
                let old = self.get(name);
                (self.pixel_store)(name, value);
                (name, old)
            });
            let mut texture = 0;
            (self.gen_textures)(1, &mut texture);
            (self.bind_texture)(TEXTURE_2D, texture);
            // linear, clamped to the edge, one level
            for (name, value) in [(0x2801, 0x2601), (0x2800, 0x2601), (0x2802, 0x812F), (0x2803, 0x812F)] {
                (self.tex_parameter)(TEXTURE_2D, name, value);
            }
            // GL_RGBA8 from GL_BGRA bytes
            (self.tex_image)(TEXTURE_2D, 0, 0x8058, image.w as i32, image.h as i32, 0, 0x80E1, 0x1401, image.bgra.as_ptr());
            for (name, old) in store {
                (self.pixel_store)(name, old);
            }
            (self.bind_texture)(TEXTURE_2D, bound as u32);
            if let Some((bind, buffer)) = unpack {
                bind(0x88EC, buffer as u32);
            }
            (texture != 0).then_some(texture)
        }
    }

    /// The core context's program: a quad over the viewport from `gl_VertexID`, the image's part.
    unsafe fn program(&self) -> Option<(u32, i32, u32)> {
        const VERTEX: &CStr = c"#version 150
uniform vec4 part;
out vec2 uv;
void main() {
    vec2 p = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    uv = vec2(mix(part.x, part.z, p.x), mix(part.w, part.y, p.y));
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
";
        const FRAGMENT: &CStr = c"#version 150
uniform sampler2D image;
in vec2 uv;
out vec4 color;
void main() { color = texture(image, uv); }
";
        unsafe {
            let program = (self.create_program?)();
            for (kind, source) in [(0x8B31, VERTEX), (0x8B30, FRAGMENT)] {
                let shader = (self.create_shader?)(kind);
                (self.shader_source?)(shader, 1, &source.as_ptr(), std::ptr::null());
                (self.compile_shader?)(shader);
                (self.attach_shader?)(program, shader);
            }
            (self.link_program?)(program);
            let mut linked = 0;
            (self.get_program?)(program, 0x8B82, &mut linked);
            if linked == 0 {
                return None;
            }
            (self.use_program?)(program);
            (self.uniform1?)((self.get_uniform?)(program, c"image".as_ptr()), 0);
            let mut array = 0;
            (self.gen_arrays?)(1, &mut array);
            Some((program, (self.get_uniform?)(program, c"part".as_ptr()), array))
        }
    }

    unsafe fn draw_fixed(&self, texture: u32, [l, t, r, b]: [f32; 4]) {
        unsafe {
            (self.push_attrib)(0xF_FFFF); // GL_ALL_ATTRIB_BITS
            for mode in [0x1702, 0x1701, 0x1700] {
                (self.matrix_mode)(mode); // texture, projection, model view
                (self.push_matrix)();
                (self.load_identity)();
            }
            // the other texture units
            if let Some(active) = self.active_texture {
                for unit in 1..self.get(0x84E2).clamp(1, 8) as u32 {
                    active(0x84C0 + unit);
                    for target in [0x0DE0, TEXTURE_2D, 0x806F, 0x8513] {
                        (self.disable)(target);
                    }
                }
                active(0x84C0);
            }
            // lighting, alpha test, fog, color material, color sum, logic op, 1D / 3D / cube
            // textures, generated coordinates, ARB vertex and fragment programs
            for cap in [0x0B50, 0x0BC0, 0x0B60, 0x0B57, 0x8458, 0x0BF2, 0x0DE0, 0x806F, 0x8513, 0x0C60, 0x0C61, 0x8620, 0x8804] {
                (self.disable)(cap);
            }
            for cap in [DEPTH_TEST, STENCIL_TEST, SCISSOR_TEST, CULL_FACE, FRAMEBUFFER_SRGB] {
                (self.disable)(cap);
            }
            (self.enable)(TEXTURE_2D);
            (self.tex_env)(0x2300, 0x2200, 0x1E01); // GL_REPLACE
            (self.color)(1.0, 1.0, 1.0, 1.0);
            self.blending();
            (self.bind_texture)(TEXTURE_2D, texture);
            (self.begin)(7); // GL_QUADS
            for (u, v, x, y) in [(l, b, -1.0, -1.0), (r, b, 1.0, -1.0), (r, t, 1.0, 1.0), (l, t, -1.0, 1.0)] {
                (self.tex_coord)(u, v);
                (self.vertex)(x, y);
            }
            (self.end)();
            for mode in [0x1700, 0x1701, 0x1702] {
                (self.matrix_mode)(mode);
                (self.pop_matrix)();
            }
            (self.pop_attrib)();
        }
    }

    unsafe fn blending(&self) {
        unsafe {
            (self.color_mask)(1, 1, 1, 1);
            (self.polygon_mode)(FRONT_AND_BACK, FILL);
            (self.enable)(BLEND);
            (self.blend_func)(0x0302, 0x0303); // SRC_ALPHA, ONE_MINUS_SRC_ALPHA
            if let Some(equation) = self.blend_equation {
                equation(FUNC_ADD);
            }
        }
    }

    unsafe fn draw_core(&self, texture: u32, (program, part, array): (u32, i32, u32), uv: [f32; 4]) {
        let (Some(use_program), Some(uniform), Some(bind_array), Some(func), Some(equation)) =
            (self.use_program, self.uniform4, self.bind_array, self.blend_func_separate, self.blend_equation_separate)
        else {
            return;
        };
        unsafe {
            let caps = [BLEND, DEPTH_TEST, STENCIL_TEST, SCISSOR_TEST, CULL_FACE, RASTERIZER_DISCARD, FRAMEBUFFER_SRGB].map(|c| (c, (self.is_enabled)(c)));
            let mut mask = [0u8; 4];
            (self.get_boolean)(0x0C23, mask.as_mut_ptr());
            let (bound_array, bound) = (self.get(0x85B5), self.get(0x8069));
            // blend sources and destinations (color, alpha), equations
            let blend = [0x80C9, 0x80C8, 0x80CB, 0x80CA, 0x8009, 0x883D].map(|n| self.get(n) as u32);
            let polygon = self.get(0x0B40) as u32;
            for (cap, _) in caps {
                (self.disable)(cap);
            }
            self.blending();
            use_program(program);
            uniform(part, uv[0], uv[1], uv[2], uv[3]);
            bind_array(array);
            (self.bind_texture)(TEXTURE_2D, texture);
            (self.draw_arrays)(5, 0, 4); // GL_TRIANGLE_STRIP
            (self.bind_texture)(TEXTURE_2D, bound as u32);
            bind_array(bound_array as u32);
            (self.polygon_mode)(FRONT_AND_BACK, polygon);
            (self.color_mask)(mask[0], mask[1], mask[2], mask[3]);
            func(blend[0], blend[1], blend[2], blend[3]);
            equation(blend[4], blend[5]);
            for (cap, on) in caps {
                if on != 0 { (self.enable)(cap) } else { (self.disable)(cap) }
            }
        }
    }
}

/// Whether a `GL_VERSION` has profiles (3.2 and later).
fn core_version(version: &str) -> bool {
    let mut parts = version.split(|c: char| !c.is_ascii_digit()).map(|p| p.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (3, 2)
}

fn failed(why: &str) {
    if !FAILED.swap(true, Ordering::Relaxed) {
        log!("bezel: OpenGL: {why}, not drawn over the picture");
    }
}

/// Blends the image into the current context's back buffer, the window of `dc`.
unsafe fn draw(dc: P) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, IsWindowVisible};
    let scaled = PICTURE.lock().unwrap().take();
    // a Direct3D wrapper's swap: drawn at the game's Direct3D present already
    if FAILED.load(Ordering::Relaxed) || crate::bezel_over::DIRECT3D.load(Ordering::Relaxed) {
        return;
    }
    let context = crate::glscale::current_context();
    let window = unsafe { windows_sys::Win32::Graphics::Gdi::WindowFromDC(dc as _) };
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if context == 0 || window.is_null() || unsafe { IsWindowVisible(window) } == 0 || unsafe { GetClientRect(window, &mut r) } == 0 {
        return;
    }
    let (w, h) = (r.right, r.bottom);
    if w < 128 || h < 128 {
        return;
    }
    // in the Sinden frame, the bezel beside the picture is drawn by it (`glview`)
    let (picture, frame, clip) = match (crate::border::geometry(w as u32, h as u32), crate::border::outer_geometry(w as u32, h as u32)) {
        (Some((rect, ..)), Some((outer, ..))) => (rect, Some(outer), rect),
        _ => (scaled.unwrap_or([0, 0, w, h]), None, [0, 0, w, h]),
    };
    let Some(place) = crate::bezel_over::place(window as P, picture, frame, clip).filter(|p| p.fits) else { return };
    let Some(gl) = gl() else { return failed("functions missing") };
    unsafe {
        let program = gl.use_program.map(|bind| {
            let program = gl.get(0x8B8D);
            bind(0);
            (bind, program)
        });
        let unit = gl.active_texture.map(|active| {
            let unit = gl.get(0x84E0);
            active(0x84C0);
            (active, unit)
        });
        let sampler = gl.bind_sampler.map(|bind| {
            let sampler = gl.get(0x8919);
            bind(0, 0);
            (bind, sampler)
        });
        let framebuffer = gl.bind_framebuffer.map(|bind| {
            let framebuffer = gl.get(0x8CA6);
            bind(DRAW_FRAMEBUFFER, 0);
            (bind, framebuffer)
        });
        let buffer = gl.get(0x0C01);
        let mut viewport = [0i32; 4];
        (gl.get_integer)(0x0BA2, viewport.as_mut_ptr());

        // each context's own names
        thread_local! { static NAMES: RefCell<HashMap<usize, Names>> = RefCell::new(HashMap::new()); }
        let names = NAMES.with(|n| n.borrow().get(&context).copied()).or_else(|| {
            let core = gl.core_profile();
            let names = Names { texture: gl.upload()?, core: if core { Some(gl.program()?) } else { None } };
            log!("bezel: OpenGL {} context", if core { "core" } else { "compatibility" });
            NAMES.with(|n| n.borrow_mut().insert(context, names));
            Some(names)
        });
        match names {
            Some(names) => {
                let [x, y, pw, ph] = place.rect.map(|v| v.round() as i32);
                (gl.draw_buffer)(0x0405); // GL_BACK
                (gl.viewport)(x, h - y - ph, pw, ph);
                match names.core {
                    Some(core) => gl.draw_core(names.texture, core, place.uv),
                    None => gl.draw_fixed(names.texture, place.uv),
                }
                (gl.viewport)(viewport[0], viewport[1], viewport[2], viewport[3]);
                (gl.draw_buffer)(buffer as u32);
            }
            None => failed("no texture or shader"),
        }

        if let Some((bind, framebuffer)) = framebuffer {
            bind(DRAW_FRAMEBUFFER, framebuffer as u32);
        }
        if let Some((bind, sampler)) = sampler {
            bind(0, sampler as u32);
        }
        if let Some((active, unit)) = unit {
            active(unit as u32);
        }
        if let Some((bind, program)) = program {
            bind(program as u32);
        }
        // capabilities this context lacks: their errors are not the game's
        for _ in 0..16 {
            if (gl.get_error)() == 0 {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::core_version;

    #[test]
    fn versions_with_profiles() {
        assert!(core_version("4.6 (Compatibility Profile) Mesa 26.1"));
        assert!(core_version("3.2.0 NVIDIA 571.96"));
        assert!(core_version("10.0"));
        assert!(!core_version("3.1 Mesa"));
        assert!(!core_version("2.1.2"));
        assert!(!core_version("1.4 (fake)"));
    }
}
