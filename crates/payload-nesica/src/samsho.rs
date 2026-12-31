//! Samurai Shodown (SNK, NESiCAxLive 2, 64-bit Unreal Engine 4.21, `Onion-Win64-Shipping.exe`):
//! its I/O is `NxL2Core.dll` (`nxl2.rs`). Here its graphics options (`WAL_SAMSHO_RENDER_SCALE`,
//! `WAL_SAMSHO_SHADOWS`...): Unreal's console variables in the saved `Engine.ini`, written before
//! the engine reads it (profile `payload_loader`: the game itself loads the DLL later).

use wal_payload_common::unreal_ini;

pub(crate) fn detected() -> bool {
    std::env::current_exe().ok().and_then(|exe| exe.file_name().map(|n| n.eq_ignore_ascii_case("Onion-Win64-Shipping.exe"))).unwrap_or(false)
}

pub(crate) fn init() {
    if let Some(ini) = unreal_ini::local_engine_ini("Onion") {
        unreal_ini::system_settings(&ini, &unreal_ini::graphics("WAL_SAMSHO"));
    }
}
