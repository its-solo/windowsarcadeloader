//! Unreal Engine 4 console variables set through the game's user `Engine.ini`
//! (`Saved\Config\WindowsNoEditor\Engine.ini`): its `[SystemSettings]` section, read at the
//! engine's start, outranks the scalability levels and the project's defaults. Written by the
//! payload before the engine reads it (graphics options: resolution, effects).

use std::path::Path;

use crate::log;

/// The console variables of a game's graphics options, `<prefix>_<option>` in the environment
/// (`WAL_HOTD_SHADOWS`...); an option unset or at the cabinet's value sets nothing:
/// - `RENDER_SCALE`: the 3D picture's resolution in percent of the window's (25-99; a HUD drawn
///   in the 3D scene is softer too), `SHARPEN` its sharpening (0 to 1, not in Unreal 4.7)
/// - `SHADOWS`: `on` (the game's), `low`, `off`
/// - `AA`: `taa` or `game` (the game's), `fxaa`, `off`
/// - `AO`, `SSR`, `MOTION_BLUR`, `DOF`, `BLOOM`: `0` off
pub fn graphics(prefix: &str) -> Vec<(&'static str, String)> {
    graphics_of(|option| std::env::var(format!("{prefix}_{option}")).ok())
}

fn graphics_of(env: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String)> {
    let var = |option: &str| env(option).map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty());
    let mut s: Vec<(&'static str, String)> = Vec::new();
    if let Some(scale) = var("RENDER_SCALE").and_then(|v| v.parse::<u32>().ok()).filter(|v| (25..100).contains(v)) {
        s.push(("r.ScreenPercentage", scale.to_string()));
    }
    if let Some(sharpen) = var("SHARPEN").and_then(|v| v.parse::<f32>().ok()).filter(|v| (0.0..=1.0).contains(v)) {
        s.push(("r.Tonemapper.Sharpen", sharpen.to_string()));
    }
    match var("SHADOWS").as_deref() {
        Some("off") => s.push(("r.ShadowQuality", "0".into())),
        Some("low") => s.extend([("r.ShadowQuality", "2".into()), ("r.Shadow.MaxResolution", "1024".into()), ("r.Shadow.CSM.MaxCascades", "1".into())]),
        _ => {}
    }
    match var("AA").as_deref() {
        Some("off") => s.push(("r.PostProcessAAQuality", "0".into())),
        Some("fxaa") => s.extend([("r.DefaultFeature.AntiAliasing", "1".into()), ("r.PostProcessAAQuality", "2".into())]),
        _ => {}
    }
    let off = |option: &str| var(option).as_deref() == Some("0");
    if off("AO") {
        s.push(("r.AmbientOcclusionLevels", "0".into()));
    }
    if off("SSR") {
        s.push(("r.SSR.Quality", "0".into()));
    }
    if off("MOTION_BLUR") {
        s.push(("r.MotionBlurQuality", "0".into()));
    }
    if off("DOF") {
        s.push(("r.DepthOfFieldQuality", "0".into()));
    }
    if off("BLOOM") {
        s.extend([("r.BloomQuality", "0".into()), ("r.LensFlareQuality", "0".into())]);
    }
    s
}

/// The user `Engine.ini` of the packaged game `project` (its settings in `%LOCALAPPDATA%`).
pub fn local_engine_ini(project: &str) -> Option<std::path::PathBuf> {
    let local = std::env::var("LOCALAPPDATA").ok()?;
    Some(std::path::PathBuf::from(format!("{local}\\{project}\\Saved\\Config\\WindowsNoEditor\\Engine.ini")))
}

const SECTION: &str = "[SystemSettings]";

/// Replaces the `[SystemSettings]` section of `ini` with `settings` (`cvar`, value), the rest of
/// the file kept (the engine writes its own sections there). No settings: the section removed.
pub fn system_settings(ini: &Path, settings: &[(&str, String)]) {
    let old = std::fs::read_to_string(ini).unwrap_or_default();
    let mut out = String::new();
    let mut skipping = false;
    for line in old.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            skipping = trimmed.eq_ignore_ascii_case(SECTION);
        }
        if !skipping {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    if !settings.is_empty() {
        if !out.is_empty() && !out.ends_with("\r\n\r\n") {
            out.push_str("\r\n");
        }
        out.push_str(SECTION);
        out.push_str("\r\n");
        for (cvar, value) in settings {
            out.push_str(&format!("{cvar}={value}\r\n"));
        }
    }
    if out == old {
        return;
    }
    if let Some(dir) = ini.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match std::fs::write(ini, out) {
        Ok(()) => log!("unreal: {}: {}", ini.display(), settings.iter().map(|(c, v)| format!("{c}={v}")).collect::<Vec<_>>().join(" ")),
        Err(e) => log!("unreal: {}: {e}", ini.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cabinets_values_set_nothing() {
        assert!(graphics_of(|_| None).is_empty());
        let cabinet = |o: &str| match o {
            "RENDER_SCALE" => Some("100".to_string()),
            "SHADOWS" => Some("on".to_string()),
            "AA" => Some("taa".to_string()),
            "SHARPEN" => None,
            _ => Some("1".to_string()),
        };
        assert!(graphics_of(cabinet).is_empty());
    }

    #[test]
    fn options_set_their_console_variables() {
        let s = graphics_of(|o| match o {
            "RENDER_SCALE" => Some("70".into()),
            "SHADOWS" => Some("Off".into()),
            "BLOOM" => Some("0".into()),
            _ => None,
        });
        let s: Vec<_> = s.iter().map(|(c, v)| format!("{c}={v}")).collect();
        assert_eq!(s, ["r.ScreenPercentage=70", "r.ShadowQuality=0", "r.BloomQuality=0", "r.LensFlareQuality=0"]);
    }
}
