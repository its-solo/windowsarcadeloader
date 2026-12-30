//! The gamepad buttons held together to quit a game, machine-wide (`userprofiles/exit-combo.yaml`,
//! set in the GUI): over the defaults' and the machine's `input.exit_combo`. It quits
//! every game, whatever the game does with these buttons: no system profile sets its own.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::USER_PROFILES;
use crate::mapping;

const FILE: &str = "exit-combo.yaml";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    exit_combo: Vec<String>,
}

fn path(root: &Path) -> PathBuf {
    root.join(USER_PROFILES).join(FILE)
}

/// The combo set in the GUI (None: never set).
pub fn load(root: &Path) -> Result<Option<Vec<String>>> {
    let path = path(root);
    if !path.exists() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let settings: Settings = serde_yaml_ng::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    if let Some(n) = settings.exit_combo.iter().find(|n| mapping::parse_pad_source(n).is_none()) {
        bail!("{}: unknown button '{n}'", path.display());
    }
    Ok(Some(settings.exit_combo))
}

/// Saves the combo; None: back to the default one.
pub fn save(root: &Path, combo: Option<&[String]>) -> Result<()> {
    let path = path(root);
    let Some(combo) = combo else {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).with_context(|| format!("removing {}", path.display())),
            _ => Ok(()),
        };
    };
    std::fs::create_dir_all(root.join(USER_PROFILES))?;
    let text = serde_yaml_ng::to_string(&Settings { exit_combo: combo.to_vec() })?;
    std::fs::write(&path, format!("# Gamepad buttons held together to quit a game (launcher GUI)\n{text}"))
        .with_context(|| format!("writing {}", path.display()))
}
