//! The Wine runner, installed when missing: GE-Proton's own release, from its GitHub page. Not on
//! Batocera, whose runner comes with the system (`runner_install: false`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use super::Progress;
use super::downloads::{http_get, sha256_file};
use crate::config::Profile;

struct Release {
    name: &'static str,
    url: &'static str,
    sha256: &'static str,
}

/// The runners the launcher can install. A new default runner (`defaults.yaml`) needs its entry.
const RELEASES: &[Release] = &[Release {
    name: "GE-Proton11-20-x86_64",
    url: "https://github.com/GloriousEggroll/proton-ge-custom/releases/download/GE-Proton11-20/GE-Proton11-20-x86_64.tar.gz",
    sha256: "7a5212a5ef8329daebd726afa45db6281f8e9d7d7b1f9da17db3020f8c22bff1",
}];

/// Fixed DLLs over a runner's own, until its next release has the fix: a zip of the `lib/wine`
/// folders' files (`i386-windows/winedmo.dll`), a release's asset.
struct Fix {
    runner: &'static str,
    url: &'static str,
    sha256: &'static str,
    /// The DLLs replaced, each with the SHA-256 of the runner's own: any other file there (fixed
    /// already, the user's build) is kept.
    dlls: &'static [(&'static str, &'static str)],
}

/// winedmo: GE-Proton's patch 0165 (a DirectShow sound stopped just as it ends hung the game:
/// After Dark, issue #152).
const FIXES: &[Fix] = &[Fix {
    runner: "GE-Proton11-20-x86_64",
    url: "https://github.com/openarcadeloader/openarcadeloader/releases/download/v0.57/ge-proton11-20-winedmo-fix.zip",
    sha256: "ae61ab0eab5b3e59451b5b826d876b3932cf750ed81a7e5b08ef478dc1a40a9a",
    dlls: &[
        ("i386-windows/winedmo.dll", "0c763fa9fc47d62767ca80f0ad9e85bb2a4ea808e598976b2aae8531f0fcd83e"),
        ("x86_64-windows/winedmo.dll", "dbc49ca4ec35977b9000cb70898e04333b31c050d64232e2be81cca3426ebb3e"),
    ],
}];
/// In the runner: the fixes it has, or needs not (their archives' SHA-256, a line each).
const FIXES_DONE: &str = ".wal-fixes";

/// gxvk (Glide on Vulkan, Xtom 3D), which GE-Proton does not ship: its release's `x32/*.dll`,
/// installed in the runner's [`GXVK_DIR`] when a game needs it.
const GXVK_URL: &str = "https://github.com/CkNoSFeRaTU/gxvk/releases/download/v0.1/gxvk-v0.1.zip";
const GXVK_SHA256: &str = "00c0a6aed9ad175ed5b1159b3efb792768d2c0c1ba5c759cb570ff2d56c5d7a0";
const GXVK_DIR: &str = "lib/wine/gxvk/i386-windows";

/// The Wine tree in `dir`: itself, or its `files` (a GE-Proton release as it is unpacked).
pub fn tree(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join("files")].into_iter().find(|d| d.join("bin/wine").exists())
}

/// The profile's runner, downloaded and installed first when missing.
pub fn ensure(config: &Profile, dry_run: bool, report: &dyn Fn(Progress)) -> Result<PathBuf> {
    let dir = config.path(&config.runners_dir).join(&config.runner);
    if let Some(tree) = tree(&dir) {
        if config.runner_install && !dry_run {
            // (no network: the game starts without it, tried again at the next start)
            if let Err(e) = apply_fixes(&config.runner, &tree, report) {
                eprintln!("wine: the runner's fixes not installed: {e:#}");
            }
        }
        return Ok(tree);
    }
    let release = RELEASES.iter().find(|r| r.name == config.runner);
    match release {
        Some(release) if config.runner_install && !dry_run && cfg!(target_arch = "x86_64") => {
            install(release, &dir, report).with_context(|| format!("installing the wine runner {}", release.name))?;
            if let Err(e) = apply_fixes(&config.runner, &dir, report) {
                eprintln!("wine: the runner's fixes not installed: {e:#}");
            }
            Ok(dir)
        }
        _ => bail!("wine runner not found: {}", dir.display()),
    }
}

/// The runner's file `rel` (a profile's `{runner}` file), its component downloaded first when
/// it is gxvk's and the runner has none.
pub fn component_file(config: &Profile, runner: &Path, rel: &Path, dry_run: bool) -> Result<PathBuf> {
    let file = runner.join(rel);
    if !file.is_file() && rel.starts_with(GXVK_DIR) && config.runner_install && !dry_run {
        install_gxvk(runner).context("installing gxvk")?;
    }
    Ok(file)
}

/// The profile's runner, its fixes and its components, installed when missing (the full Linux
/// package: an error when one cannot be).
pub fn install_all(config: &Profile) -> Result<PathBuf> {
    let runner = ensure(config, false, &|_| ())?;
    apply_fixes(&config.runner, &runner, &|_| ()).context("installing the runner's fixes")?;
    if !runner.join(GXVK_DIR).is_dir() {
        install_gxvk(&runner).context("installing gxvk")?;
    }
    Ok(runner)
}

/// The runner's [`FIXES`] installed, each once.
fn apply_fixes(name: &str, runner: &Path, report: &dyn Fn(Progress)) -> Result<()> {
    let marker = runner.join(FIXES_DONE);
    let done = || fs::read_to_string(&marker).unwrap_or_default();
    let missing = |fix: &&Fix| fix.runner == name && !done().lines().any(|l| l == fix.sha256);
    if !FIXES.iter().any(|f| missing(&f)) {
        return Ok(());
    }
    // one at a time (the frontend's, a game's start)
    let lock = fs::File::create(runner.join(".wal-fixes.lock"))?;
    lock.lock().context("waiting for another install")?;
    for fix in FIXES.iter().filter(missing) {
        let dlls = own_dlls(runner, fix.dlls)?;
        if !dlls.is_empty() {
            eprintln!("wine: installing the runner's fixed DLLs ({})", dlls.join(", "));
            let archive = download(fix.url, fix.sha256, runner, "Downloading the runner's fixes", report)?;
            unzip_files(&archive, &dlls, &runner.join("lib/wine"))?;
            let _ = fs::remove_file(archive);
        }
        fs::write(&marker, format!("{}{}\n", done(), fix.sha256))?;
    }
    Ok(())
}

/// The DLLs of `dlls` (path in `lib/wine`, SHA-256) that are still the runner's own.
fn own_dlls(runner: &Path, dlls: &[(&'static str, &str)]) -> Result<Vec<&'static str>> {
    let mut own = Vec::new();
    for &(rel, sha256) in dlls {
        let file = runner.join("lib/wine").join(rel);
        if file.is_file() && sha256_file(&file)? == sha256 {
            own.push(rel);
        }
    }
    Ok(own)
}

/// The zip's files `names`, in `dir`: all written aside, then renamed (a file the runner shares
/// by a hard link is replaced, not written).
fn unzip_files(archive: &Path, names: &[&str], dir: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive)?).with_context(|| format!("reading {}", archive.display()))?;
    let part = |name: &str| dir.join(format!("{name}.part"));
    for name in names {
        let mut entry = zip.by_name(name).with_context(|| format!("{name} in {}", archive.display()))?;
        std::io::copy(&mut entry, &mut fs::File::create(part(name))?)?;
    }
    for name in names {
        fs::rename(part(name), dir.join(name))?;
    }
    Ok(())
}

fn install_gxvk(runner: &Path) -> Result<()> {
    eprintln!("wine: the runner has no gxvk: installing it (8 MB to download)");
    let archive = download(GXVK_URL, GXVK_SHA256, runner, "Downloading gxvk", &|_| ())?;
    unzip_dlls(&archive, "x32", &runner.join(GXVK_DIR))?;
    let _ = fs::remove_file(archive);
    Ok(())
}

/// The DLLs of the zip's folder `from`, in `dir`: each written aside then renamed.
fn unzip_dlls(archive: &Path, from: &str, dir: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive)?).with_context(|| format!("reading {}", archive.display()))?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(path) = entry.enclosed_name() else { continue };
        let (Some(name), true) = (path.file_name(), path.parent() == Some(Path::new(from))) else { continue };
        if !entry.is_file() || path.extension().is_none_or(|e| e != "dll") {
            continue;
        }
        let part = dir.join(format!("{}.part", name.to_string_lossy()));
        std::io::copy(&mut entry, &mut fs::File::create(&part)?)?;
        fs::rename(&part, dir.join(name))?;
    }
    Ok(())
}

fn install(release: &Release, dir: &Path, report: &dyn Fn(Progress)) -> Result<()> {
    let runners = dir.parent().context("runner without directory")?;
    fs::create_dir_all(runners).with_context(|| format!("creating {}", runners.display()))?;
    // one install at a time (the frontend's, a game's start): the second one finds it done
    let lock = fs::File::create(runners.join(format!(".{}.lock", release.name)))?;
    lock.lock().context("waiting for another install")?;
    if tree(dir).is_some() {
        return Ok(());
    }
    // what is there is no runner: a link or an empty folder makes room, files are not ours
    if fs::symlink_metadata(dir).is_ok_and(|m| !m.is_symlink())
        && fs::read_dir(dir).map_or(true, |mut entries| entries.next().is_some())
    {
        bail!("{} exists without bin/wine: move it away", dir.display());
    }

    eprintln!("wine: runner {} missing: installing it (about 600 MB to download)", release.name);
    let archive = download(release.url, release.sha256, runners, "Downloading GE-Proton", report)?;

    // unpacked aside then renamed: an interrupted install leaves no partial runner
    let tmp = runners.join(format!("{}.install", release.name));
    if tmp.exists() {
        fs::remove_dir_all(&tmp)?;
    }
    fs::create_dir_all(&tmp)?;
    let files = format!("{}/files", release.name);
    let unpacked = step("Unpacking GE-Proton", report, |progress| untar(&archive, &tmp, &["--strip-components=2", &files], progress))
        .and_then(|()| if tree(&tmp).is_some() { Ok(()) } else { bail!("no bin/wine in {}", archive.display()) });
    if let Err(e) = unpacked {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    if fs::symlink_metadata(dir).is_ok_and(|m| m.is_symlink()) {
        fs::remove_file(dir)?;
    }
    fs::rename(&tmp, dir).with_context(|| format!("moving {} to {}", tmp.display(), dir.display()))?;
    let _ = fs::remove_file(archive);
    eprintln!("wine: runner installed: {}", dir.display());
    Ok(())
}

/// `url`'s file in `dir`, checked. An interrupted download goes on from its `.part`.
fn download(url: &str, sha256: &str, dir: &Path, what: &'static str, report: &dyn Fn(Progress)) -> Result<PathBuf> {
    let file = dir.join(url.rsplit('/').next().unwrap_or_default());
    if file.is_file() && sha256_file(&file)? == sha256 {
        return Ok(file);
    }
    let part = file.with_file_name(format!("{}.part", file.file_name().unwrap_or_default().to_string_lossy()));
    step(what, report, |progress| http_get(url, &part, progress)).with_context(|| format!("downloading {}", url))?;
    let sum = sha256_file(&part)?;
    if sum != sha256 {
        let _ = fs::remove_file(&part);
        bail!("{}: checksum {sum}, expected {}", url, sha256);
    }
    fs::rename(&part, &file)?;
    Ok(file)
}

/// Runs `work`, its progress (0 to 1) reported at each percent and logged at each tenth.
fn step(what: &'static str, report: &dyn Fn(Progress), work: impl FnOnce(&mut dyn FnMut(f32)) -> Result<()>) -> Result<()> {
    let mut shown = -1i32;
    work(&mut |fraction| {
        let percent = (fraction * 100.0) as i32;
        if percent != shown {
            if shown < 0 || percent / 10 != shown / 10 {
                eprintln!("wine: {what}: {percent}%");
            }
            shown = percent;
            report(Progress::Runner { what, fraction });
        }
    })
}

/// Unpacks a `.tar.gz` into `dir` (`args`: more of tar's), its bytes read reported. The files
/// are owned by whoever runs the launcher (root on Batocera), not the archive's user.
pub fn untar(archive: &Path, dir: &Path, args: &[&str], progress: &mut dyn FnMut(f32)) -> Result<()> {
    use std::io::{Read, Write};
    let mut input = fs::File::open(archive).with_context(|| format!("reading {}", archive.display()))?;
    let total = input.metadata()?.len().max(1) as f32;
    let mut tar = Command::new("tar")
        .args(["--no-same-owner", "-xzf", "-", "-C"])
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
        .context("running tar")?;
    let mut stdin = tar.stdin.take().expect("tar stdin");
    let fed = (|| -> std::io::Result<()> {
        let (mut buf, mut read) = (vec![0u8; 1 << 20], 0u64);
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            stdin.write_all(&buf[..n])?;
            read += n as u64;
            progress(read as f32 / total);
        }
    })();
    drop(stdin);
    let status = tar.wait().context("running tar")?;
    if fed.is_err() || !status.success() {
        bail!("unpacking {} failed: {status} (disk full?)", archive.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_runner_has_a_release() {
        let config = Profile::without_game(Path::new(".")).unwrap();
        assert!(RELEASES.iter().any(|r| r.name == config.runner), "{}: no entry in RELEASES", config.runner);
        assert!(config.runner_install);
    }

    #[test]
    fn dlls_of_a_zip() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("wal-runner-zip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(dir.join("a.zip")).unwrap());
        for name in ["x32/glide2x.dll", "x32/README.md", "x64/glide3x.dll"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"MZ").unwrap();
        }
        zip.finish().unwrap();
        unzip_dlls(&dir.join("a.zip"), "x32", &dir.join("out")).unwrap();
        let names: Vec<_> = fs::read_dir(dir.join("out")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["glide2x.dll"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fixed_dlls_over_the_runners_own() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("wal-runner-fix-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let wine = dir.join("lib/wine");
        for arch in ["i386-windows", "x86_64-windows"] {
            fs::create_dir_all(wine.join(arch)).unwrap();
        }
        fs::write(wine.join("i386-windows/a.dll"), "own").unwrap();
        fs::write(wine.join("x86_64-windows/a.dll"), "the user's").unwrap();
        let sum = sha256_file(&wine.join("i386-windows/a.dll")).unwrap();
        let dlls = [("i386-windows/a.dll", sum.as_str()), ("x86_64-windows/a.dll", sum.as_str()), ("i386-windows/none.dll", sum.as_str())];
        let own = own_dlls(&dir, &dlls).unwrap();
        assert_eq!(own, ["i386-windows/a.dll"]);

        let mut zip = zip::ZipWriter::new(fs::File::create(dir.join("a.zip")).unwrap());
        for name in ["i386-windows/a.dll", "x86_64-windows/a.dll"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"fixed").unwrap();
        }
        zip.finish().unwrap();
        unzip_files(&dir.join("a.zip"), &own, &wine).unwrap();
        assert_eq!(fs::read_to_string(wine.join("i386-windows/a.dll")).unwrap(), "fixed");
        assert_eq!(fs::read_to_string(wine.join("x86_64-windows/a.dll")).unwrap(), "the user's");
        assert!(own_dlls(&dir, &dlls).unwrap().is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tree_of_an_unpacked_release() {
        let dir = std::env::temp_dir().join(format!("wal-runner-tree-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("files/bin")).unwrap();
        assert_eq!(tree(&dir), None);
        fs::write(dir.join("files/bin/wine"), "").unwrap();
        assert_eq!(tree(&dir), Some(dir.join("files")));
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin/wine"), "").unwrap();
        assert_eq!(tree(&dir), Some(dir.clone()));
        fs::remove_dir_all(&dir).unwrap();
    }
}
