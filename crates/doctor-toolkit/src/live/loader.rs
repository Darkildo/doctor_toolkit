//! The ASI loader of a game folder: the module of the live link needs one.
//!
//! Ultimate ASI Loader (ThirteenAG) — what the players of this game use, as
//! `dinput8.dll` — loads `*.asi` from the game folder, `scripts\` and
//! `plugins\`. The toolkit never downloads it. In a game without a loader it
//! puts its own (`doctor_loader.dll`) there for the launch that needs one and
//! takes it away after the game ([`install_for_launch`]).

use std::path::{Path, PathBuf};

use crate::mods::native::{LOADER_BINARY, LOADER_FILE, toolkit_file};
use crate::{Error, Result};

/// The loader put into the game for a launch, as it was written.
const WRITTEN: &str = "_doctor_toolkit/live/dinput8.dll.written";

/// Names the loader goes by (it works as any of these system DLLs).
const PROXY_NAMES: &[&str] = &[
    "dinput8.dll",
    "d3d9.dll",
    "winmm.dll",
    "dsound.dll",
    "version.dll",
    "wininet.dll",
    "winhttp.dll",
    "xlive.dll",
];

/// Strings that mark Ultimate ASI Loader.
const MARKS: &[&[u8]] = &[
    b"Ultimate ASI Loader",
    b"IsUltimateASILoader",
    b"Ultimate-ASI-Loader",
];

/// The folders of the game the loader takes `*.asi` from, relative to the
/// game folder: its own, `scripts` and `plugins`. The toolkit's loader
/// (`doctor-toolkit-loader`, a crate of its own for Windows) names the same.
pub const MODULE_DIRS: &[&str] = &["", super::SCRIPTS_DIR, "plugins"];

/// What was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loader {
    /// The DLL, e.g. `dinput8.dll`.
    pub file: PathBuf,
    /// Recognised as Ultimate ASI Loader by its strings.
    pub ultimate: bool,
    /// `.asi` files already in [`MODULE_DIRS`] (other mods).
    pub modules: Vec<String>,
}

impl Loader {
    /// The Wine DLL override that makes Wine load it instead of its own
    /// DLL of that name (`dinput8=n,b`).
    pub fn wine_override(&self) -> String {
        let stem = self
            .file
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        format!("{stem}=n,b")
    }
}

fn contains(data: &[u8], needle: &[u8]) -> bool {
    data.windows(needle.len()).any(|w| w == needle)
}

/// Finds the ASI loader in a game folder.
pub fn find(root: &Path) -> Option<Loader> {
    let entries: Vec<_> = std::fs::read_dir(root)
        .ok()?
        .filter_map(|e| e.ok())
        .collect();
    let mut found = None;
    for name in PROXY_NAMES {
        let Some(entry) = entries
            .iter()
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        else {
            continue;
        };
        let data = std::fs::read(entry.path()).unwrap_or_default();
        let ultimate = MARKS.iter().any(|m| contains(&data, m));
        // A `dinput8.dll` that is not the loader is still most likely one
        // (the game itself has none); other names count only when marked.
        if ultimate || name.eq_ignore_ascii_case("dinput8.dll") {
            found = Some((entry.path(), ultimate));
            if ultimate {
                break;
            }
        }
    }
    let (file, ultimate) = found?;
    let mut modules = Vec::new();
    for dir in MODULE_DIRS {
        let Ok(list) = std::fs::read_dir(root.join(dir)) else {
            continue;
        };
        for e in list.filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.to_ascii_lowercase().ends_with(".asi") {
                modules.push(if dir.is_empty() {
                    name
                } else {
                    format!("{dir}/{name}")
                });
            }
        }
    }
    modules.sort();
    Some(Loader {
        file,
        ultimate,
        modules,
    })
}

/// The toolkit's own loader, when the game has none and it can be put there.
pub fn offered(root: &Path) -> Option<PathBuf> {
    if find(root).is_some() || std::fs::symlink_metadata(root.join(LOADER_FILE)).is_ok() {
        return None;
    }
    toolkit_file("DOCTOR_LOADER_MODULE", LOADER_BINARY)
}

/// Whether a launch will have a loader: the game's or the toolkit's.
pub fn available(root: &Path) -> bool {
    find(root).is_some() || offered(root).is_some()
}

/// Puts the toolkit's loader into a game without one, for one launch.
/// Returns whether it did. [`restore_stale`] takes it away.
pub(crate) fn install_for_launch(root: &Path) -> Result<bool> {
    restore_stale(root)?;
    match offered(root) {
        Some(binary) => put(root, &binary).map(|()| true),
        None => Ok(false),
    }
}

pub(super) fn put(root: &Path, binary: &Path) -> Result<()> {
    let bytes = std::fs::read(binary).map_err(|e| Error::io(binary, e))?;
    let written = root.join(WRITTEN);
    if let Some(dir) = written.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    }
    // The record first: a file of the toolkit is never left without one.
    crate::atomic::write(&written, &bytes)?;
    if let Err(error) = crate::atomic::write(&root.join(LOADER_FILE), &bytes) {
        let _ = std::fs::remove_file(&written);
        return Err(error);
    }
    Ok(())
}

/// Takes away the loader of an earlier launch. Another file under its name
/// (someone installed a loader since) stays. Returns whether the game folder
/// changed; a loader the game still holds keeps its record for the next try.
pub(crate) fn restore_stale(root: &Path) -> Result<bool> {
    let written = root.join(WRITTEN);
    let ours = match std::fs::read(&written) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(Error::io(&written, e)),
    };
    let target = root.join(LOADER_FILE);
    let changed = match std::fs::read(&target) {
        Ok(now) if now == ours => {
            std::fs::remove_file(&target).map_err(|e| Error::io(&target, e))?;
            true
        }
        Ok(_) => false,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(Error::io(&target, e)),
    };
    std::fs::remove_file(&written).map_err(|e| Error::io(&written, e))?;
    Ok(changed)
}
