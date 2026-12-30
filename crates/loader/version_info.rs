//! Build script part (`wal-loader`'s and the launcher's `build.rs`): the version information of a
//! Windows program (file properties: product, description, version). Antivirus heuristics rate an
//! anonymous executable worse (issue #149: Defender's `Bearfoos.A!ml` on wal-loader.exe).

use std::path::PathBuf;
use std::process::Command;

/// The release's version (CI: the tag, `v0.52`), 0.0 for any other build.
fn version() -> (u16, u16) {
    println!("cargo:rerun-if-env-changed=GITHUB_REF_NAME");
    let tag = std::env::var("GITHUB_REF_NAME").unwrap_or_default();
    let parse = |tag: &str| {
        let (major, minor) = tag.strip_prefix('v')?.split_once('.')?;
        Some((major.parse().ok()?, minor.parse().ok()?))
    };
    parse(&tag).unwrap_or((0, 0))
}

/// Links `bin` (its name without `.exe`) with its version information; `as_invoker`: and a
/// manifest saying it needs no administrator rights. No manifest for a program that runs the
/// game's code in its own process: the game would get it as its own.
pub fn add(bin: &str, description: &str, as_invoker: bool) {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "windows" || var("CARGO_CFG_TARGET_ENV") != "gnu" {
        return;
    }
    let (major, minor) = version();
    let mut rc = format!(
        r#"1 VERSIONINFO
FILEVERSION {major},{minor},0,0
PRODUCTVERSION {major},{minor},0,0
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "openarcadeloader"
      VALUE "FileDescription", "{description}"
      VALUE "FileVersion", "{major}.{minor}"
      VALUE "InternalName", "{bin}"
      VALUE "LegalCopyright", "GPL-3.0-or-later, https://github.com/openarcadeloader/openarcadeloader"
      VALUE "OriginalFilename", "{bin}.exe"
      VALUE "ProductName", "Open Arcade Loader"
      VALUE "ProductVersion", "{major}.{minor}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let out = PathBuf::from(var("OUT_DIR"));
    if as_invoker {
        let manifest = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
</assembly>
"#;
        std::fs::write(out.join(format!("{bin}.manifest")), manifest).expect("writing the manifest");
        // 24: RT_MANIFEST
        rc += &format!("1 24 \"{bin}.manifest\"\n");
    }
    let (rc_file, object) = (out.join(format!("{bin}.rc")), out.join(format!("{bin}-rc.o")));
    std::fs::write(&rc_file, rc).expect("writing the resource script");
    // mingw's own (binutils, already needed to link)
    let windres = if var("CARGO_CFG_TARGET_ARCH") == "x86" { "i686-w64-mingw32-windres" } else { "x86_64-w64-mingw32-windres" };
    let done = Command::new(windres).current_dir(&out).arg(&rc_file).arg("-o").arg(&object).status();
    assert!(done.as_ref().is_ok_and(|s| s.success()), "{windres} {}: {done:?}", rc_file.display());
    println!("cargo:rustc-link-arg-bin={bin}={}", object.display());
}
