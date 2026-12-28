//! Densha de GO!! (Type X4, 5.80.02): the English fan translation's folder.
//!
//! ```text
//! wal-game-translation densha build <game dir> <patches dir> <out dir>
//! ```
//!
//! `<patches dir>` is the `patches` folder of the translation's `src/patches.7z`
//! (github.com/mikaeltarquin/Densha-de-Go-AC-2017-English-Translation, GPL-3.0): one `.xdelta` per
//! game file. `build` applies them to the files of `<game dir>` (`TG4AC` in it, not written to)
//! into `<out dir>`, the dump's `english` folder: `TG4AC\...` the translated files with the
//! default station melodies, `melodies\<classic | modern>\...` the other melodies' tables. The
//! payload opens them in the place of the game's (`payload-nesica`, `densha.rs`). The reprint's
//! patches (`DGOREPR`) are left out: the loader does not run it. Needs the `xdelta3` command,
//! which checks that the game's files are the patched version's.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

const USAGE: &str = "usage: wal-game-translation densha build <game dir> <patches dir> <out dir>";
const TABLES: &str = "Content/DataTables/LaunchProduction";
const ANNOUNCE: &str = "LaunchProductionAnnounce.uasset";
const UTILITY: &str = "LaunchProductionUtilityData.uasset";

/// Every file under `dir`.
fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() { found.extend(files(&path)?) } else { found.push(path) }
    }
    found.sort();
    Ok(found)
}

fn apply(original: &Path, patch: &Path, out: &Path) -> Result<()> {
    fs::create_dir_all(out.parent().unwrap())?;
    let status = Command::new("xdelta3")
        .args(["-d", "-f", "-s"])
        .args([original, patch, out])
        .status()
        .context("running xdelta3 (is it installed?)")?;
    ensure!(status.success(), "{}: not applied to {} (another version of the game?)", patch.display(), original.display());
    Ok(())
}

fn build(game: &Path, patches: &Path, out: &Path) -> Result<()> {
    let game = game.join("TG4AC");
    let translated = patches.join("TG4AC");
    let mut count = 0;
    for patch in files(&translated)? {
        // the announcement table is the melodies' (below)
        if patch.extension().is_none_or(|e| e != "xdelta") || patch.file_stem().is_some_and(|n| n == ANNOUNCE) {
            continue;
        }
        let file = patch.strip_prefix(&translated)?.with_extension("");
        apply(&game.join(&file), &patch, &out.join("TG4AC").join(&file))?;
        count += 1;
    }
    let music = patches.join("music");
    let tables = game.join(TABLES);
    // the stereo ones: the 5.1 ones are silent on most outputs
    for (melodies, folder) in [("default", "TG4AC"), ("classic", "melodies/classic"), ("modern", "melodies/modern")] {
        let patch = music.join(format!("{ANNOUNCE}.{melodies}_2ch.xdelta"));
        apply(&tables.join(ANNOUNCE), &patch, &out.join(folder).join(TABLES).join(ANNOUNCE))?;
    }
    apply(&tables.join(UTILITY), &music.join(format!("{UTILITY}.xdelta")), &out.join("TG4AC").join(TABLES).join(UTILITY))?;
    println!("{count} translated files and the station melodies in {}", out.display());
    Ok(())
}

pub fn run(args: &[&str]) -> Result<()> {
    match args {
        ["build", game, patches, out] => build(Path::new(game), Path::new(patches), Path::new(out)),
        _ => bail!(USAGE),
    }
}
