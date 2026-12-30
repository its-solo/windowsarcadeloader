//! The Windows launcher's version information (file properties).

#[path = "../loader/version_info.rs"]
mod version_info;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../loader/version_info.rs");
    version_info::add("arcade-loader", "Open Arcade Loader", false);
}
