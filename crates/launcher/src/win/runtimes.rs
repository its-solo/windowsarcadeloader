//! The profiles' winetricks verbs on Windows: the runtime DLLs Windows 10/11 lacks, taken out of
//! the same Microsoft downloads as on Linux (`wine/downloads.rs`) into the loader's own folder,
//! `runtimes/{x86,x64}`, which the launcher puts first in the game's `PATH`. Nothing is installed
//! in Windows nor written in the dumps. Windows searches `PATH` after its own folders, so only
//! DLLs it does not have are found there: the D3DX / D3DCompiler 42-43 family, `dmusic32`,
//! XACT's plain DLLs (X3DAudio, XAPOFX) and the Visual C++ 2010-2013 runtimes.
//!
//! XACT engines and XAudio2 2.0-2.7 are COM objects: the payload serves their classes from the
//! folder (`com_local.rs`), nothing registered. Verbs Windows itself covers (DirectSound,
//! DirectMusic, `gm.dls`, D3DCompiler 47, MFC 4.2, Windows Script, .NET 4.x) need nothing. Verbs
//! that only an installer sets up (side-by-side Visual C++ 2005/2008, PhysX, OpenAL) are reported
//! for the user to install.
//!
//! Each architecture's folder records the verbs done in `verbs.txt`.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Context, Result, bail};

use super::cabinet;
use super::downloads::{self, DIRECTX_APR2006, DIRECTX_FEB2010, DIRECTX_JUN2010, Download, VCRUN2003, VCRUN2005, VCRUN2008, VCRUN2010, VCRUN2012, VCRUN2013};

pub const ARCHES: [&str; 2] = ["x86", "x64"];
const RECORD: &str = "verbs.txt";

/// LAV Filters (GPL DirectShow splitter and decoders on FFmpeg): the games' videos, created by
/// the payload from `runtimes/<arch>/lavfilters` (`WAL_LAVFILTERS`), never registered in Windows.
pub const LAVFILTERS: &str = "lavfilters";
/// DirectPlay (DirectX February 2010's `dxnt.cab`, 32-bit): Windows 10/11 registers its classes to
/// stubs asking to install the DirectPlay feature; the payload serves them from
/// `runtimes/x86/directplay` instead (`com_local.rs`).
pub const DIRECTPLAY: &str = "directplay";
const DIRECTPLAY_FILES: [&str; 8] = ["dplaysvr.exe", "dplayx.dll", "dpmodemx.dll", "dpnet.dll", "dpnhpast.dll", "dpnhupnp.dll", "dpnsvr.exe", "dpwsockx.dll"];
const LAVFILTERS_ZIP: [Download; 2] = [
    downloads::dl(
        "lavfilters",
        "https://github.com/Nevcairiel/LAVFilters/releases/download/0.83/LAVFilters-0.83-x86.zip",
        "8189505b593f25ff939f4a070135ec09f417d1d505012f79f43cbb247c7f21b2",
    ),
    downloads::dl(
        "lavfilters",
        "https://github.com/Nevcairiel/LAVFilters/releases/download/0.83/LAVFilters-0.83-x64.zip",
        "0126982f47157bb86a6dbb43c4f332f7f98beba9ad552c19b65f9db2e7d4f186",
    ),
];

/// DXVK (zlib license): Direct3D 8-11 on Vulkan, for profiles with `windows_dxvk` (games
/// Windows' own Direct3D draws wrong), from `runtimes/<arch>/dxvk`: the launcher copies its DLLs
/// next to the game's executable, nothing installed in Windows.
pub const DXVK: &str = "dxvk";
const DXVK_TAR: Download = downloads::dl(
    "dxvk",
    "https://github.com/doitsujin/dxvk/releases/download/v3.2.1/dxvk-3.2.1.tar.gz",
    "18798917339c189a6b310f7f72a52fb85bbffc3b2c947b7934b5d271e522405c",
);
const DXVK_FILES: [&str; 5] = ["d3d8.dll", "d3d9.dll", "d3d10core.dll", "d3d11.dll", "dxgi.dll"];

/// OpenAL Soft (LGPL), its DLL as `OpenAL32.dll` in the runtimes folder: no oalinst.exe
/// installed in Windows (Mad Bullets: 0xc0000135 without it).
const OPENAL_SOFT_ZIP: Download = downloads::dl(
    "openal",
    "https://github.com/kcat/openal-soft/releases/download/1.24.3/openal-soft-1.24.3-bin.zip",
    "03c8c0c0bcdba9d3fb54b0d3c2f9a565f81b3e2a19a538dd394f9b8cb6caaa22",
);

/// OpenAL Soft's zip entry for `arch`.
fn openal_entry(x64: bool) -> &'static str {
    if x64 { "openal-soft-1.24.3-bin/bin/Win64/soft_oal.dll" } else { "openal-soft-1.24.3-bin/bin/Win32/soft_oal.dll" }
}

/// What Windows needs for a verb.
#[derive(Debug, PartialEq, Eq)]
enum Kind {
    /// DLLs in the runtimes folder.
    Local,
    /// Part of Windows 10/11.
    Windows,
    /// An installer the user runs (what to install).
    Installer(&'static str),
}

/// The verbs whose DLLs a game imports (DLL names, lowercase): what Wine has built in and Windows
/// lacks, needed whatever the profile's verbs (Cars imports `xinput1_3.dll`).
pub fn verbs_for_imports(dlls: &[String]) -> Vec<String> {
    let mut verbs: Vec<String> = dlls
        .iter()
        .filter_map(|dll| {
            let stem = dll.strip_suffix(".dll")?;
            let verb = if downloads::jun2010_dll(stem) {
                stem
            } else if stem.starts_with("xinput1_") && stem != "xinput1_4" {
                "xinput"
            } else if stem.starts_with("x3daudio1_") || stem.starts_with("xapofx1_") || stem.starts_with("xaudio2_") && stem < "xaudio2_8" {
                "xact"
            } else {
                match stem {
                    "msvcr100" | "msvcp100" | "vcomp100" | "mfc100" | "mfc100u" => "vcrun2010",
                    "msvcr110" | "msvcp110" | "vcomp110" | "mfc110" | "mfc110u" => "vcrun2012",
                    "msvcr120" | "msvcp120" | "vcomp120" | "mfc120" | "mfc120u" => "vcrun2013",
                    "msvcr90" | "msvcp90" => "vcrun2008",
                    "msvcr80" | "msvcp80" => "vcrun2005",
                    "msvcr71" | "msvcp71" | "mfc71" => "vcrun2003",
                    "physxloader" => "physx",
                    "openal32" => "openal",
                    _ => return None,
                }
            };
            Some(verb.to_string())
        })
        .collect();
    verbs.sort();
    verbs.dedup();
    verbs
}

/// Whether the launcher provides `verb`'s DLLs in the runtimes folder.
pub fn local(verb: &str) -> bool {
    kind(verb) == Kind::Local
}

fn kind(verb: &str) -> Kind {
    if downloads::jun2010_dll(verb) || matches!(verb, "dmusic32" | "xact" | "xinput" | "lavfilters" | "openal" | "directplay" | "dxvk" | "vcrun2003" | "vcrun2010" | "vcrun2012" | "vcrun2013" | "dotnet11") {
        return Kind::Local;
    }
    match verb {
        "dsound" | "dmband" | "dmcompos" | "dmime" | "dmloader" | "dmscript" | "dmstyle" | "dmsynth" | "dmusic" | "dswave"
        | "dsdmo" | "gmdls" | "d3dcompiler_47" | "mfc42" | "wsh57" | "dotnet40" | "dotnet48" | "sourcehansans"
        | "fakejapanese" => Kind::Windows,
        "vcrun2005" => Kind::Installer("the Visual C++ 2005 redistributable"),
        "vcrun2008" => Kind::Installer("the Visual C++ 2008 redistributable"),
        "vcrun6" => Kind::Installer("the Visual C++ 6 runtime"),
        "vcrun2015" | "vcrun2017" | "vcrun2019" | "vcrun2022" => Kind::Installer("the Visual C++ 2015-2022 redistributable"),
        "physx" => Kind::Installer("NVIDIA PhysX System Software"),
        "dotnet20" | "dotnet20sp2" | "dotnet35" => Kind::Installer(".NET Framework 3.5 (Windows feature, includes 2.0)"),
        _ => Kind::Installer("its runtime (no Windows rule for this verb)"),
    }
}

/// The runtimes folder of the loader and the downloads read.
pub struct Runtimes {
    dir: PathBuf,
    /// Downloaded file last read (the DirectX redistributables are 50-100 MB: one at a time).
    last: RefCell<Option<(PathBuf, Rc<Vec<u8>>)>>,
}

impl Runtimes {
    pub fn new(dir: PathBuf) -> Runtimes {
        Runtimes { dir, last: RefCell::new(None) }
    }

    fn read(&self, download: &Download) -> Result<Rc<Vec<u8>>> {
        let path = downloads::fetch_to(download, &self.dir.join("downloads"))?;
        if let Some((p, data)) = &*self.last.borrow()
            && *p == path
        {
            return Ok(data.clone());
        }
        let data = Rc::new(fs::read(&path).with_context(|| format!("reading {}", path.display()))?);
        *self.last.borrow_mut() = Some((path, data.clone()));
        Ok(data)
    }

    /// Whether `verb`'s DLLs for `arch` ("x86" / "x64") are in the folder.
    pub fn done(&self, verb: &str, arch: &str) -> bool {
        fs::read_to_string(self.dir.join(arch).join(RECORD)).unwrap_or_default().lines().any(|l| l.trim() == verb)
    }

    /// LAV Filters' folder for `arch`, when there.
    pub fn lavfilters(&self, arch: &str) -> Option<PathBuf> {
        let dir = self.dir.join(arch).join(LAVFILTERS);
        (self.done(LAVFILTERS, arch) && dir.join("LAVSplitter.ax").is_file()).then_some(dir)
    }

    /// DXVK's folder for `arch`, when there.
    pub fn dxvk(&self, arch: &str) -> Option<PathBuf> {
        let dir = self.dir.join(arch).join(DXVK);
        (self.done(DXVK, arch) && dir.join("d3d9.dll").is_file()).then_some(dir)
    }

    /// The .NET Framework 1.1's folder (`dotnet11.rs`, 32-bit only), when there, with the
    /// system's `mscoreei.dll` beside it (copied here when missing: a folder filled on another
    /// machine, `prefill`).
    pub fn dotnet11(&self) -> Option<PathBuf> {
        let dir = self.dir.join("x86").join(super::dotnet11::DIR);
        if !(self.done("dotnet11", "x86") && dir.join(super::dotnet11::VERSION).join("mscorwks.dll").is_file()) {
            return None;
        }
        if let Err(e) = copy_mscoreei(&dir) {
            eprintln!("runtimes: dotnet11: {e:#}");
            return None;
        }
        Some(dir)
    }

    /// The .NET Framework 1.1 into `runtimes/x86/dotnet11` (`dotnet11.rs`): its files, the
    /// system's `mscoreei.dll` beside them (the .NET shim looks for it under the install root).
    fn install_dotnet11(&self) -> Result<()> {
        let dir = self.dir.join("x86").join(super::dotnet11::DIR);
        for (path, data) in super::dotnet11::files(&self.read(&downloads::DOTNET11)?)? {
            let path = dir.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
            }
            fs::write(&path, data).with_context(|| format!("writing {}", path.display()))?;
        }
        // (filled on Linux, `prefill`: copied at the first game instead)
        if cfg!(windows) { copy_mscoreei(&dir) } else { Ok(()) }
    }

    /// Every verb the folder can hold, for both architectures, and the Visual C++ 2005 / 2008
    /// redistributables the private assemblies are taken from at a game's start (kept in
    /// `downloads`): the full Windows package's folder, ready without the Internet. The other
    /// downloads are deleted once extracted.
    pub fn prefill(&self) -> Result<()> {
        for verb in local_verbs() {
            for arch in ARCHES {
                if !self.done(&verb, arch) {
                    eprintln!("runtimes: {verb} ({arch})");
                    self.install(&verb, arch)?;
                }
            }
        }
        *self.last.borrow_mut() = None;
        let keep: Vec<PathBuf> = VCRUN2005.iter().chain(&VCRUN2008).map(|d| downloads::fetch_to(d, &self.dir.join("downloads"))).collect::<Result<_>>()?;
        for entry in fs::read_dir(self.dir.join("downloads"))?.flatten() {
            let package = entry.path();
            for file in fs::read_dir(&package).into_iter().flatten().flatten() {
                if !keep.contains(&file.path()) {
                    fs::remove_file(file.path()).with_context(|| format!("removing {}", file.path().display()))?;
                }
            }
            let _ = fs::remove_dir(&package);
        }
        Ok(())
    }

    /// `verb`'s DLLs for `arch` downloaded and taken out into the folder, recorded.
    pub fn install(&self, verb: &str, arch: &str) -> Result<()> {
        if verb == "dotnet11" {
            // 32-bit only (the framework's 1.1 runtime)
            if arch == "x86" {
                self.install_dotnet11().context("runtime dotnet11 (x86)")?;
            }
            return self.record(verb, arch);
        }
        // folders of their own: LAV Filters, DirectPlay (Windows' own stub DLLs of the same names
        // stay first in the DLL search; the payload loads these itself)
        let dir = match verb {
            LAVFILTERS | DIRECTPLAY | DXVK => self.dir.join(arch).join(verb),
            _ => self.dir.join(arch),
        };
        let files = self.files(verb, arch).with_context(|| format!("runtime {verb} ({arch})"))?;
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        for (name, data) in &files {
            let path = dir.join(name);
            fs::write(&path, data).with_context(|| format!("writing {}", path.display()))?;
        }
        self.record(verb, arch)
    }

    /// `verb` recorded done for `arch`.
    fn record(&self, verb: &str, arch: &str) -> Result<()> {
        let record = self.dir.join(arch).join(RECORD);
        fs::create_dir_all(self.dir.join(arch))?;
        let mut list = fs::read_to_string(&record).unwrap_or_default();
        list.push_str(verb);
        list.push('\n');
        fs::write(&record, list)?;
        Ok(())
    }

    /// The verbs' DLLs for a 64-bit (`pe64`) or 32-bit game (the missing ones fetched, when the
    /// GUI did not at its start): the folder for its `PATH` when any. Verbs Windows cannot get
    /// that way are reported.
    pub fn prepare(&self, verbs: &[String], pe64: bool) -> Result<Option<PathBuf>> {
        let arch = if pe64 { "x64" } else { "x86" };
        let mut has_local = false;
        let mut missing = Vec::new();
        for verb in verbs {
            match kind(verb) {
                Kind::Windows => {}
                Kind::Installer(what) => {
                    if !installed(verb, pe64) {
                        missing.push(format!("{verb}: {what}"));
                    }
                }
                Kind::Local => {
                    has_local = true;
                    if !self.done(verb, arch) {
                        eprintln!("runtimes: {verb} ({arch}) into {}", self.dir.join(arch).display());
                        self.install(verb, arch)?;
                    }
                }
            }
        }
        if !missing.is_empty() {
            eprintln!("runtimes: install on this PC if the game needs them: {}", missing.join("; "));
        }
        Ok(has_local.then(|| self.dir.join(arch)))
    }

    /// A verb's DLLs for `arch` ("x86" / "x64"): (file name, contents).
    fn files(&self, verb: &str, arch: &str) -> Result<Vec<(String, Vec<u8>)>> {
        let x64 = arch == "x64";
        let files = match verb {
            v if downloads::jun2010_dll(v) => {
                let redist = self.read(&DIRECTX_JUN2010)?;
                let mut out = Vec::new();
                for (_, cab) in downloads::all(&redist, &format!("*{v}*{arch}*"), "directx_Jun2010_redist.exe")? {
                    out.extend(cabinet::extract(&cab, &format!("{v}.dll"))?);
                }
                out
            }
            "dmusic32" => {
                if x64 {
                    return Ok(Vec::new());
                }
                let cab = downloads::one(&self.read(&DIRECTX_APR2006)?, "directx.cab", "directx_apr2006_redist.exe")?;
                vec![("dmusic32.dll".into(), downloads::one(&cab, "dmusic32.dll", "DirectX.cab")?)]
            }
            "lavfilters" => {
                let zip = self.read(&LAVFILTERS_ZIP[x64 as usize])?;
                let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&zip[..])).context("reading the LAV Filters zip")?;
                let mut out = Vec::new();
                for i in 0..archive.len() {
                    let mut entry = archive.by_index(i)?;
                    let name = entry.name()?.rsplit('/').next().unwrap_or_default().to_string();
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with(".dll") || lower.ends_with(".ax") || lower.ends_with(".manifest") {
                        let mut data = Vec::new();
                        std::io::Read::read_to_end(&mut entry, &mut data)?;
                        out.push((name, data));
                    }
                }
                out
            }
            "dxvk" => {
                let folder = if x64 { "x64" } else { "x32" };
                tar_gz_files(&self.read(&DXVK_TAR)?)?
                    .into_iter()
                    .filter(|(path, _)| {
                        let mut parts = path.rsplit('/');
                        let (name, dir) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
                        dir == folder && DXVK_FILES.contains(&name)
                    })
                    .collect()
            }
            "openal" => {
                let zip = self.read(&OPENAL_SOFT_ZIP)?;
                let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&zip[..])).context("reading the OpenAL Soft zip")?;
                let mut entry = archive.by_name(openal_entry(x64)).context("OpenAL Soft's soft_oal.dll")?;
                let mut data = Vec::new();
                std::io::Read::read_to_end(&mut entry, &mut data)?;
                vec![("OpenAL32.dll".into(), data)]
            }
            "vcrun2003" => {
                // 32-bit only; BZEdit's NSIS installer read, never run (super::nsis)
                if x64 {
                    return Ok(Vec::new());
                }
                const DLLS: [&str; 3] = ["msvcr71.dll", "msvcp71.dll", "mfc71.dll"];
                super::nsis::solid_blocks(&self.read(&VCRUN2003)?)?
                    .into_iter()
                    .filter_map(|block| {
                        let name = super::nsis::pe_export_name(&block)?.to_ascii_lowercase();
                        DLLS.contains(&name.as_str()).then_some((name, block))
                    })
                    .collect()
            }
            "directplay" => {
                if x64 {
                    return Ok(Vec::new());
                }
                let cab = downloads::one(&self.read(&DIRECTX_FEB2010)?, "dxnt.cab", "directx_feb2010_redist.exe")?;
                DIRECTPLAY_FILES.iter().map(|f| Ok((f.to_string(), downloads::one(&cab, f, "dxnt.cab")?))).collect::<Result<Vec<_>>>()?
            }
            "xinput" => {
                let redist = self.read(&DIRECTX_JUN2010)?;
                let mut out = Vec::new();
                for (_, cab) in downloads::all(&redist, &format!("*_xinput_{arch}*"), "directx_Jun2010_redist.exe")? {
                    out.extend(cabinet::extract(&cab, "xinput*.dll")?);
                }
                out
            }
            "xact" => {
                let redist = self.read(&DIRECTX_JUN2010)?;
                let mut out = Vec::new();
                for cabs in ["*_xact_*", "*_x3daudio_*", "*_xaudio_*"] {
                    for (_, cab) in downloads::all(&redist, &format!("{cabs}{arch}*"), "directx_Jun2010_redist.exe")? {
                        for dlls in ["xactengine*.dll", "xaudio*.dll", "x3daudio*.dll", "xapofx*.dll"] {
                            out.extend(cabinet::extract(&cab, dlls)?);
                        }
                    }
                }
                out
            }
            "vcrun2010" | "vcrun2012" | "vcrun2013" => {
                let downloads = match verb {
                    "vcrun2010" => &VCRUN2010,
                    "vcrun2012" => &VCRUN2012,
                    _ => &VCRUN2013,
                };
                vcredist_dlls(&self.read(&downloads[x64 as usize])?, arch)
            }
            _ => bail!("no DLLs for {verb}"),
        };
        if files.is_empty() && !(matches!(verb, "dmusic32" | "directplay" | "vcrun2003") && x64) {
            bail!("no DLLs found for {verb} ({arch})");
        }
        // file names only (the cabinets' paths dropped)
        Ok(files.into_iter().map(|(path, data)| (path.rsplit('/').next().unwrap_or(&path).to_string(), data)).collect())
    }
}

/// Every verb whose DLLs the folder holds ([`local`]).
pub fn local_verbs() -> Vec<String> {
    let mut verbs: Vec<String> = (24..=43).map(|n| format!("d3dx9_{n}")).chain((33..=43).map(|n| format!("d3dx10_{n}"))).collect();
    verbs.extend(["d3dx11_42", "d3dx11_43", "d3dcompiler_42", "d3dcompiler_43"].map(String::from));
    verbs.extend(["dmusic32", "xact", "xinput", LAVFILTERS, "openal", DIRECTPLAY, DXVK, "vcrun2003", "vcrun2010", "vcrun2012", "vcrun2013", "dotnet11"].map(String::from));
    verbs
}

/// A `.tar.gz`'s regular files: (path, contents). Plain ustar / GNU headers (DXVK's releases):
/// GNU long names (`L` entries) read, other entry types skipped.
fn tar_gz_files(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut tar = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(data), &mut tar).context("reading the .tar.gz")?;
    let field = |h: &[u8]| String::from_utf8_lossy(&h[..h.iter().position(|&b| b == 0).unwrap_or(h.len())]).into_owned();
    let mut out = Vec::new();
    let mut long_name: Option<String> = None;
    let mut pos = 0;
    while pos + 512 <= tar.len() {
        let header = &tar[pos..pos + 512];
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let size = usize::from_str_radix(field(&header[124..136]).trim(), 8).context("tar entry size")?;
        let start = pos + 512;
        let Some(body) = tar.get(start..start + size) else { bail!("tar entry past the end") };
        let mut name = field(&header[0..100]);
        if &header[257..262] == b"ustar" {
            let prefix = field(&header[345..500]);
            if !prefix.is_empty() {
                name = format!("{prefix}/{name}");
            }
        }
        match header[156] {
            b'L' => long_name = Some(field(body)),
            b'0' | 0 => out.push((long_name.take().unwrap_or(name), body.to_vec())),
            _ => long_name = None,
        }
        pos = start + size.div_ceil(512) * 512;
    }
    Ok(out)
}

/// The system's `mscoreei.dll` in the .NET 1.1 folder's `v4.0.30319` (`dotnet11.rs`), when missing.
fn copy_mscoreei(dir: &std::path::Path) -> Result<()> {
    let v4 = dir.join("v4.0.30319");
    if v4.join("mscoreei.dll").is_file() {
        return Ok(());
    }
    let windir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()));
    let shim = windir.join("Microsoft.NET").join("Framework").join("v4.0.30319").join("mscoreei.dll");
    fs::create_dir_all(&v4)?;
    fs::copy(&shim, v4.join("mscoreei.dll")).with_context(|| format!("copying {}", shim.display()))?;
    Ok(())
}

/// The Visual C++ 2005 and 2008 side-by-side assemblies the loader can supply privately, and
/// their files.
const SXS_ASSEMBLIES: [(&str, &str, &[&str]); 4] = [
    ("Microsoft.VC80.CRT", "CRT", &["msvcr80.dll", "msvcp80.dll", "msvcm80.dll"]),
    ("Microsoft.VC80.MFC", "MFC", &["mfc80.dll", "mfc80u.dll", "mfcm80.dll", "mfcm80u.dll"]),
    ("Microsoft.VC90.CRT", "CRT", &["msvcr90.dll", "msvcp90.dll", "msvcm90.dll"]),
    ("Microsoft.VC90.MFC", "MFC", &["mfc90.dll", "mfc90u.dll", "mfcm90.dll", "mfcm90u.dll"]),
];

/// An assembly of Visual C++ 2005 (`Microsoft.VC80.*`): from its redistributable's MSI, 32-bit
/// only (the x64 one's file names unchecked).
fn is_vc80(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("microsoft.vc80.")
}

impl Runtimes {
    /// The Visual C++ 2008 assemblies the game's manifest (`manifest`) depends on and Windows
    /// lacks (After Dark's `GamePlayer.exe`: Microsoft.VC90.MFC, error 14001 at its start; the
    /// redistributable installs it, the loader never does): private assemblies next to the
    /// executable (`<name>/<file>` from its folder, `main.rs`' `exe_relative`), their files from
    /// the redistributable's cabinet in `runtimes/<arch>/sxs/<name>-<version>`, the manifest at
    /// the version asked. Not those the dump has beside the executable (`exe_dir`) at that
    /// version (`rundir::assembly_manifests`).
    pub fn private_assemblies(&self, manifest: &str, exe_dir: &std::path::Path, pe64: bool) -> Vec<(PathBuf, &'static str)> {
        let arch = if pe64 { "x64" } else { "x86" };
        let mut out = Vec::new();
        let store = sxs_store();
        // the dump's: never replaced by the version one of its DLLs asks
        let mut own: Vec<&str> = Vec::new();
        for (name, version, _) in manifest_dependencies(manifest) {
            let Some((name, tag, files)) = SXS_ASSEMBLIES.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(&name)) else { continue };
            if (is_vc80(name) && pe64) || out.iter().any(|(_, at): &(PathBuf, &str)| at.starts_with(&format!("{name}/"))) {
                continue;
            }
            if own.contains(name) || sxs_installed(&store, &name.to_ascii_lowercase(), &version, pe64) {
                continue;
            }
            if dump_assembly(exe_dir, name, &version) {
                own.push(name);
                continue;
            }
            let dir = self.dir.join(arch).join("sxs").join(format!("{name}-{version}"));
            let manifest_file = format!("{name}.manifest");
            if !dir.join(&manifest_file).is_file() {
                eprintln!("runtimes: {name} {version} ({arch}) into {}", dir.display());
                let extracted = if is_vc80(name) { self.extract_vc80(&dir, files) } else { self.extract_vc90(&dir, tag, files, arch) };
                if let Err(e) = extracted {
                    eprintln!("runtimes: no {name}: {e:#}");
                    continue;
                }
                if let Err(e) = fs::write(dir.join(&manifest_file), assembly_manifest(name, &version, pe64, files)) {
                    eprintln!("runtimes: no {name} manifest: {e}");
                    continue;
                }
            }
            eprintln!("runtimes: {name} {version} next to the game (private assembly)");
            for file in files.iter().copied().chain([manifest_file.as_str()]) {
                let at: &'static str = Box::leak(format!("{name}/{file}").into_boxed_str());
                out.push((dir.join(file), at));
            }
        }
        out
    }

    /// Visual C++ 2005's files (x86): `vcredist.msi` of the redistributable, the cabinet in it.
    fn extract_vc80(&self, dir: &std::path::Path, files: &[&str]) -> Result<()> {
        let redist = self.read(&VCRUN2005[0])?;
        let msi = downloads::one(&redist, "vcredist.msi", "vcredist (2005)")?;
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        for file in files {
            let data = downloads::one(&msi, &vc80_cabinet_name(file), "vcredist.msi")?;
            fs::write(dir.join(file), data).with_context(|| format!("writing {file}"))?;
        }
        Ok(())
    }

    fn extract_vc90(&self, dir: &std::path::Path, tag: &str, files: &[&str], arch: &str) -> Result<()> {
        let redist = self.read(&VCRUN2008[(arch == "x64") as usize])?;
        let cab = downloads::one(&redist, "vc_red.cab", "vcredist (2008)")?;
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        for file in files {
            let data = downloads::one(&cab, &format!("{file}.30729.6161.Microsoft_VC90_{tag}_{arch}.QFE"), "vc_red.cab")?;
            fs::write(dir.join(file), data).with_context(|| format!("writing {file}"))?;
        }
        Ok(())
    }
}

/// The manifests' file names (lowercase) of Windows' side-by-side store.
fn sxs_store() -> Vec<String> {
    let windir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()));
    fs::read_dir(windir.join("WinSxS").join("Manifests"))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_ascii_lowercase()).collect())
        .unwrap_or_default()
}

/// Windows' store (`store`: [`sxs_store`]) serves the assembly `name` (lowercase) at the version
/// asked: that very version, or a publisher policy as new (it maps the versions up to its own).
/// An older one does not: The Swarm asks 9.0.30729.9635, a PC with the public redistributable
/// has 9.0.30729.6161 (error 14001).
fn sxs_installed(store: &[String], name: &str, version: &str, pe64: bool) -> bool {
    let arch = if pe64 { "amd64" } else { "x86" };
    let numbers = |v: &str| v.split('.').map(|n| n.parse().unwrap_or(0)).collect::<Vec<u32>>();
    let asked = numbers(version);
    let own = format!("{arch}_{name}_");
    let policy = sxs_policy(name, arch);
    // `<prefix><public key token>_<version>_<language>_<hash>.manifest`
    let of = |file: &str, prefix: &str| file.strip_prefix(prefix).and_then(|rest| rest.split('_').nth(1)).map(&numbers);
    store.iter().any(|f| of(f, &own).is_some_and(|v| v == asked) || policy.as_ref().is_some_and(|p| of(f, p).is_some_and(|v| v >= asked)))
}

/// The dump's own private assembly `name` beside the executable (`<name>/<name>.manifest` or
/// `<name>.manifest`) is the version asked: Windows takes no other.
fn dump_assembly(exe_dir: &std::path::Path, name: &str, version: &str) -> bool {
    let file = format!("{name}.manifest");
    [exe_dir.join(&file), exe_dir.join(name).join(&file)].iter().any(|path| {
        let Ok(data) = fs::read(path) else { return false };
        let text = String::from_utf8_lossy(&data).replace('\'', "\"");
        let tag = text.split("<assemblyIdentity").nth(1).and_then(|t| t.split('>').next());
        tag.is_some_and(|t| t.contains(&format!("version=\"{version}\"")))
    })
}

/// A Visual C++ assembly's file in the 2005 redistributable's cabinet (`mfc80.dll` ->
/// `mfc80.dll.8.0.50727.6195.*`: the component id after it).
fn vc80_cabinet_name(file: &str) -> String {
    format!("{file}.8.0.50727.6195.*")
}

/// The publisher policy's manifest prefix in WinSxS of a Visual C++ 2005 / 2008 assembly
/// (lowercase name; it maps any version the game asks to the installed one).
fn sxs_policy(name: &str, arch: &str) -> Option<String> {
    if let Some(n) = name.strip_prefix("microsoft.vc90.") {
        return Some(format!("{arch}_policy.9.0.microsoft.vc90.{n}_"));
    }
    name.strip_prefix("microsoft.vc80.").map(|n| format!("{arch}_policy.8.0.microsoft.vc80.{n}_"))
}

/// A manifest's dependencies: (name, version, processor architecture).
pub fn manifest_dependencies(manifest: &str) -> Vec<(String, String, String)> {
    let attr = |tag: &str, key: &str| -> Option<String> {
        let start = tag.find(&format!("{key}=\""))? + key.len() + 2;
        Some(tag[start..].split('"').next()?.to_string())
    };
    manifest
        .split("<dependentAssembly")
        .skip(1)
        .filter_map(|part| {
            let tag = part.split("<assemblyIdentity").nth(1)?.split('>').next()?;
            Some((attr(tag, "name")?, attr(tag, "version")?, attr(tag, "processorArchitecture").unwrap_or_default()))
        })
        .collect()
}

/// A private assembly's manifest (no file hashes: the redistributable's newer files serve the
/// version the game asks).
fn assembly_manifest(name: &str, version: &str, pe64: bool, files: &[&str]) -> String {
    let arch = if pe64 { "amd64" } else { "x86" };
    let files: String = files.iter().map(|f| format!("  <file name=\"{f}\"/>\r\n")).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<assembly xmlns=\"urn:schemas-microsoft-com:asm.v1\" manifestVersion=\"1.0\">\r\n  <assemblyIdentity type=\"win32\" name=\"{name}\" version=\"{version}\" processorArchitecture=\"{arch}\" publicKeyToken=\"1fc8b3b9a1e18e3b\"/>\r\n{files}</assembly>\r\n"
    )
}

/// The manifest embedded in an executable: its `RT_MANIFEST` resource, else (no readable
/// resources) the first manifest text in the file. The Swarm's repacked executable holds an
/// older manifest too, which Windows does not read.
pub fn embedded_manifest(exe: &std::path::Path) -> String {
    let Ok(data) = fs::read(exe) else { return String::new() };
    if let Some(m) = resource_manifest(&data) {
        return String::from_utf8_lossy(m).into_owned();
    }
    let find = |hay: &[u8], needle: &[u8], from: usize| hay.get(from..).and_then(|h| h.windows(needle.len()).position(|w| w == needle)).map(|p| p + from);
    let mut from = 0;
    while let Some(start) = find(&data, b"<assembly", from) {
        if let Some(end) = find(&data, b"</assembly>", start) {
            let text = String::from_utf8_lossy(&data[start..end + 11]).into_owned();
            if text.contains("assemblyIdentity") {
                return text;
            }
        }
        from = start + 9;
    }
    String::new()
}

/// The first `RT_MANIFEST` (24) resource of a PE file.
fn resource_manifest(data: &[u8]) -> Option<&[u8]> {
    let u16_at = |o: usize| Some(u16::from_le_bytes(data.get(o..o.checked_add(2)?)?.try_into().ok()?) as usize);
    let u32_at = |o: usize| Some(u32::from_le_bytes(data.get(o..o.checked_add(4)?)?.try_into().ok()?) as usize);
    let pe = u32_at(0x3c)?;
    if data.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let optional = pe + 24;
    // the data directories, entry 2: resources (32-bit, 64-bit optional header)
    let directories = optional + if u16_at(optional)? == 0x20b { 112 } else { 96 };
    let sections = optional + u16_at(pe + 20)?;
    let count = u16_at(pe + 6)?;
    let offset = |rva: usize| {
        (0..count).find_map(|i| {
            let s = sections + 40 * i;
            let (address, raw_size, raw) = (u32_at(s + 12)?, u32_at(s + 16)?, u32_at(s + 20)?);
            (rva >= address && rva - address < raw_size).then(|| rva - address + raw)
        })
    };
    let root = offset(u32_at(directories + 16)?)?;
    // a directory's entries: (id, offset from the root, high bit: a folder)
    let entries = |dir: usize| -> Option<Vec<(usize, usize)>> {
        let n = u16_at(dir + 12)? + u16_at(dir + 14)?;
        (0..n).map(|i| Some((u32_at(dir + 16 + 8 * i)?, u32_at(dir + 20 + 8 * i)?))).collect()
    };
    let mut at = entries(root)?.into_iter().find(|(id, _)| *id == 24)?.1;
    // its name, its language: the first of each
    for _ in 0..2 {
        if at & 0x8000_0000 != 0 {
            at = entries(root + (at & 0x7fff_ffff))?.first()?.1;
        }
    }
    let (start, size) = (offset(u32_at(root + at)?)?, u32_at(root + at + 4)?);
    data.get(start..start.checked_add(size)?)
}

#[cfg(test)]
mod assembly_tests {
    use super::*;

    const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0"><assemblyIdentity version="1.0.0.0" processorArchitecture="X86" name="Microsoft.Windows.VTPlayer" type="win32"></assemblyIdentity><dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="X86" publicKeyToken="6595b64144ccf1df" language="*"></assemblyIdentity></dependentAssembly></dependency><dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.VC90.MFC" version="9.0.21022.8" processorArchitecture="x86" publicKeyToken="1fc8b3b9a1e18e3b"></assemblyIdentity></dependentAssembly></dependency></assembly>"#;

    #[test]
    fn dependencies_read() {
        let deps = manifest_dependencies(MANIFEST);
        assert_eq!(deps.len(), 2);
        assert_eq!(deps[1], ("Microsoft.VC90.MFC".into(), "9.0.21022.8".into(), "x86".into()));
    }

    #[test]
    fn vc80_assemblies_known() {
        // Crazy Speed Arcade's AGFTP.dll: Microsoft.VC80.MFC, which Windows' VC80 CRT alone lacks
        let mfc = SXS_ASSEMBLIES.iter().find(|(n, _, _)| *n == "Microsoft.VC80.MFC").unwrap();
        assert!(mfc.2.contains(&"mfc80.dll"));
        assert!(is_vc80("microsoft.vc80.mfc") && !is_vc80("Microsoft.VC90.MFC"));
        assert!(super::super::cabinet::glob(&vc80_cabinet_name("mfc80.dll"), "mfc80.dll.8.0.50727.6195.9bae13a2_e7af_d6c3_ff1f_c8b3b9a1e18e"));
        assert!(!super::super::cabinet::glob(&vc80_cabinet_name("mfc80.dll"), "mfc80u.dll.8.0.50727.6195.9bae13a2_e7af_d6c3_ff1f_c8b3b9a1e18e"));
        assert_eq!(sxs_policy("microsoft.vc80.mfc", "x86").as_deref(), Some("x86_policy.8.0.microsoft.vc80.mfc_"));
        assert_eq!(sxs_policy("microsoft.vc90.crt", "amd64").as_deref(), Some("amd64_policy.9.0.microsoft.vc90.crt_"));
        assert_eq!(sxs_policy("microsoft.windows.common-controls", "x86"), None);
    }

    #[test]
    fn dll_manifests_joined() {
        // the executable's manifest and a DLL's beside it: both dependencies read
        let dll = r#"<assembly><dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.VC80.MFC" version="8.0.50727.762" processorArchitecture="x86" publicKeyToken="1fc8b3b9a1e18e3b"></assemblyIdentity></dependentAssembly></dependency></assembly>"#;
        let deps = manifest_dependencies(&format!("{MANIFEST}\n{dll}"));
        assert_eq!(deps.len(), 3);
        assert_eq!(deps[2].0, "Microsoft.VC80.MFC");
    }

    #[test]
    fn store_version_as_new_as_asked() {
        let store = |v: &str| vec![format!("x86_policy.9.0.microsoft.vc90.crt_1fc8b3b9a1e18e3b_{v}_none_f47d68aef657a52e.manifest")];
        let served = |v: &str, asked: &str| sxs_installed(&store(v), "microsoft.vc90.crt", asked, false);
        assert!(served("9.0.30729.6161", "9.0.21022.8"));
        assert!(served("9.0.30729.9635", "9.0.30729.9635"));
        // The Swarm on a PC with the public redistributable (issue #223)
        assert!(!served("9.0.30729.6161", "9.0.30729.9635"));
        assert!(!sxs_installed(&store("9.0.30729.9635"), "microsoft.vc90.crt", "9.0.21022.8", true));
        let own = vec!["x86_microsoft.vc90.crt_1fc8b3b9a1e18e3b_9.0.30729.6161_none_50934f2ebcb7eb57.manifest".to_string()];
        assert!(sxs_installed(&own, "microsoft.vc90.crt", "9.0.30729.6161", false));
        assert!(!sxs_installed(&own, "microsoft.vc90.crt", "9.0.21022.8", false));
    }

    #[test]
    fn dump_assembly_at_the_asked_version() {
        let dir = std::env::temp_dir().join(format!("wal-sxs-{}", std::process::id()));
        let folder = dir.join("Microsoft.VC90.CRT");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Microsoft.VC90.CRT.manifest"), assembly_manifest("Microsoft.VC90.CRT", "9.0.30729.9635", false, &[])).unwrap();
        assert!(dump_assembly(&dir, "Microsoft.VC90.CRT", "9.0.30729.9635"));
        assert!(!dump_assembly(&dir, "Microsoft.VC90.CRT", "9.0.21022.8"));
        assert!(!dump_assembly(&dir, "Microsoft.VC80.CRT", "9.0.30729.9635"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn resource_manifest_before_an_older_text() {
        // an old manifest's text in the first section, the resource in the second
        let mut d = vec![0u8; 0x600];
        let put = |d: &mut Vec<u8>, o: usize, v: u32| d[o..o + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut d, 0x3c, 0x40);
        d[0x40..0x44].copy_from_slice(b"PE\0\0");
        d[0x46] = 2;
        d[0x54] = 0xe0;
        d[0x58..0x5a].copy_from_slice(&0x10bu16.to_le_bytes());
        put(&mut d, 0x58 + 96 + 16, 0x2000);
        for (i, (rva, raw)) in [(0x1000, 0x200), (0x2000, 0x400)].into_iter().enumerate() {
            let s = 0x58 + 0xe0 + 40 * i;
            put(&mut d, s + 12, rva);
            put(&mut d, s + 16, 0x200);
            put(&mut d, s + 20, raw);
        }
        let (old, new) = (b"<assembly><assemblyIdentity old/></assembly>", b"<assembly><assemblyIdentity new/></assembly>");
        d[0x200..0x200 + old.len()].copy_from_slice(old);
        for (dir, id, to) in [(0, 24, 0x8000_0018u32), (0x18, 1, 0x8000_0030), (0x30, 1033, 0x48)] {
            d[0x400 + dir + 14] = 1;
            put(&mut d, 0x400 + dir + 16, id);
            put(&mut d, 0x400 + dir + 20, to);
        }
        put(&mut d, 0x448, 0x2100);
        put(&mut d, 0x44c, new.len() as u32);
        d[0x500..0x500 + new.len()].copy_from_slice(new);
        assert_eq!(resource_manifest(&d), Some(&new[..]));
        assert_eq!(resource_manifest(&d[..0x420]), None);
    }

    #[test]
    fn private_manifest_at_the_asked_version() {
        let m = assembly_manifest("Microsoft.VC90.MFC", "9.0.21022.8", false, &["mfc90.dll"]);
        assert!(m.contains(r#"name="Microsoft.VC90.MFC" version="9.0.21022.8" processorArchitecture="x86""#));
        assert!(m.contains(r#"<file name="mfc90.dll"/>"#));
    }
}

/// Whether Windows already has an installer verb's runtime (only the missing ones reported).
fn installed(verb: &str, pe64: bool) -> bool {
    let windir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()));
    // the game's DLL folder (a 32-bit game: SysWOW64)
    let system = windir.join(if pe64 { "System32" } else { "SysWOW64" });
    let has = |dll: &str| system.join(dll).is_file();
    // a side-by-side runtime: its publisher policy (any version maps the game's to the newest)
    let sxs = |policy: &str| {
        let prefix = format!("{}_{policy}", if pe64 { "amd64" } else { "x86" });
        fs::read_dir(windir.join("WinSxS").join("Manifests"))
            .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().to_ascii_lowercase().starts_with(&prefix)))
            .unwrap_or(false)
    };
    match verb {
        "vcrun2005" => sxs("policy.8.0.microsoft.vc80.crt"),
        "vcrun2008" => sxs("policy.9.0.microsoft.vc90.crt"),
        "vcrun2015" | "vcrun2017" | "vcrun2019" | "vcrun2022" => has("vcruntime140.dll") && has("msvcp140.dll"),
        // the current installers keep it in PhysX's own folder, on the PATH (not in System32)
        "physx" => {
            let common = std::env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join("NVIDIA Corporation\\PhysX\\Common"));
            let dll = if pe64 { "PhysXLoader64.dll" } else { "PhysXLoader.dll" };
            has("PhysXLoader.dll") || common.is_some_and(|c| c.join(dll).is_file())
        }
        "openal" => has("OpenAL32.dll"),
        "vcrun6" => has("mfc42.dll"),
        _ => false,
    }
}

/// The DLLs of a Visual C++ 2010-2013 redistributable: its MSI cabinet (inside the installer's
/// own cabinet, or a Burn bundle's) names them `F_CENTRAL_<dll>_<arch>`.
fn vcredist_dlls(installer: &[u8], arch: &str) -> Vec<(String, Vec<u8>)> {
    let pattern = format!("f_central_*_{arch}");
    let suffix = format!("_{arch}");
    let dlls = |files: Vec<(String, Vec<u8>)>| -> Vec<(String, Vec<u8>)> {
        files
            .into_iter()
            .filter_map(|(path, data)| {
                let base = path.rsplit('/').next().unwrap_or(&path).to_string();
                let stem = base.strip_prefix("f_central_")?.strip_suffix(&suffix)?.to_string();
                Some((format!("{stem}.dll"), data))
            })
            .collect()
    };
    // the MSI cabinet directly found in the installer, else inside its cabinets
    let mut found = dlls(cabinet::extract(installer, &pattern).unwrap_or_default());
    if found.is_empty() {
        for (_, inner) in cabinet::extract(installer, "*").unwrap_or_default() {
            if inner.starts_with(b"MSCF") {
                found.extend(dlls(cabinet::extract(&inner, &pattern).unwrap_or_default()));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tar header for `name` (`kind`, `size` bytes).
    fn tar_header(name: &str, kind: u8, size: usize) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
        h[156] = kind;
        h[257..263].copy_from_slice(b"ustar\0");
        h
    }

    #[test]
    fn tar_gz_regular_files() {
        let mut tar = tar_header("dxvk-3.2.1/x32/", b'5', 0);
        tar.extend(tar_header("dxvk-3.2.1/x32/d3d9.dll", b'0', 3));
        tar.extend(b"MZ!");
        tar.extend([0u8; 509]);
        tar.extend([0u8; 1024]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &tar).unwrap();
        let files = tar_gz_files(&gz.finish().unwrap()).unwrap();
        assert_eq!(files, vec![("dxvk-3.2.1/x32/d3d9.dll".to_string(), b"MZ!".to_vec())]);
    }

    #[test]
    fn kinds() {
        assert_eq!(kind("d3dcompiler_43"), Kind::Local);
        assert_eq!(kind("d3dx9_36"), Kind::Local);
        assert_eq!(kind("dmusic"), Kind::Windows);
        assert!(matches!(kind("physx"), Kind::Installer(_)));
        assert_eq!(kind("xinput"), Kind::Local);
        assert_eq!(kind("openal"), Kind::Local);
        assert_eq!(kind("dxvk"), Kind::Local);
        assert!(openal_entry(false).ends_with("/Win32/soft_oal.dll") && openal_entry(true).ends_with("/Win64/soft_oal.dll"));
        let dlls: Vec<String> = ["xinput1_3.dll", "d3dx9_43.dll", "msvcr90.dll", "kernel32.dll", "xinput1_4.dll", "xaudio2_9.dll"].map(String::from).to_vec();
        assert_eq!(verbs_for_imports(&dlls), ["d3dx9_43", "vcrun2008", "xinput"]);
        assert!(local_verbs().iter().all(|v| local(v)));
        assert_eq!(local_verbs().len(), 20 + 11 + 4 + 12);
    }

    #[test]
    fn a_pre_launch_helpers_runtimes() {
        // Mario Kart Arcade GP DX's PreprocessAmAuth.exe (its imports, lowercased)
        let dlls: Vec<String> = ["kernel32.dll", "ole32.dll", "msvcp100.dll", "msvcr100.dll"].map(String::from).to_vec();
        assert_eq!(verbs_for_imports(&dlls), ["vcrun2010"]);
    }
}
