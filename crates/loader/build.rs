//! `wal-avs-boot64.exe` without high-entropy ASLR: Silent Scope: Bone Eater keeps heap pointers
//! in 32 bits (gamendd.dll rva 0x8c21a: `mov ecx, [rbx+38h]`), Windows' heaps then start under
//! 4 GB as on its cabinet (at 0x1fc'xxxxxxxx otherwise: an access violation at its start).
//!
//! The programs' version information too (`version_info.rs`).

mod version_info;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=version_info.rs");
    version_info::add("wal-loader", "Open Arcade Loader: starts a game with its payload", true);
    version_info::add("wal-avs-boot", "Open Arcade Loader: starts a Konami AVS game", false);
    version_info::add("wal-gasguzzlers", "Open Arcade Loader: starts Gas Guzzlers", false);
    version_info::add("wal-virtools", "Open Arcade Loader: Virtools player", false);
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_ARCH") == "x86_64" && var("CARGO_CFG_TARGET_ENV") == "gnu" {
        println!("cargo:rustc-link-arg-bin=wal-avs-boot=-Wl,--disable-high-entropy-va");
    }
}
