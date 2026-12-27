//! A dedicated account or a private save tree and a profile in the game's menu.
//! Resume Game chooses the last save for the current language.
mod sandbox;
use super::{StartOptions, invalid};
use crate::{Error, Result, save};
pub use sandbox::Sandbox;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub prefix: Option<PathBuf>,
    pub documents: PathBuf,
    pub resume: Option<Player>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<Sandbox>,
    /// Opt in per local profile. Neither portable mods nor ordinary Play
    /// settings can authorize a module in an isolated copy.
    #[serde(default, skip_serializing_if = "crate::live::LiveOptions::is_default")]
    pub live: crate::live::LiveOptions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Player {
    pub title: String,
    pub name: String,
    pub id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub player: Player,
    pub languages: BTreeSet<String>,
}

/// Only rows fully visible without scrolling can be safely verified.
pub const MAX_ROWS: usize = 5;

pub fn supported_resolution((width, height): (u32, u32)) -> bool {
    (800..=3840).contains(&width)
        && (600..=2160).contains(&height)
        && width * 4 >= height * 5
        && width <= height * 2
}

impl Binding {
    pub fn folder(&self) -> PathBuf {
        self.documents
            .join(self.sandbox.as_ref().map_or("EA Games", Sandbox::name))
    }

    pub fn entries(&self) -> Result<Vec<Entry>> {
        if let Some(sandbox) = &self.sandbox {
            sandbox.check(&self.documents)?;
        }
        inspect_folder(&self.documents, &self.folder())
    }

    pub(super) fn validate(&self, start: &StartOptions) -> Result<()> {
        if let Some(sandbox) = &self.sandbox {
            sandbox.validate()?;
        }
        if self.live.writes && !self.live.enabled {
            return Err(invalid(
                "turn on Live before allowing changes in a test copy",
            ));
        }
        if !self.documents.is_absolute() || self.prefix.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err(invalid("choose an absolute test save folder"));
        }
        if self.resume.is_some()
            && (!start.streams.is_empty()
                || start.spawn.is_some()
                || start.windowed != Some(true)
                || !start.resolution.is_some_and(supported_resolution))
        {
            return Err(invalid(
                "Resume Game requires the menu in an 800×600 to 3840×2160 window (5:4 to 2:1)",
            ));
        }
        Ok(())
    }
}

// PC v4. Do not guess the index of a damaged or unknown entry by skipping it.
fn players(data: &[u8], title: &str) -> Option<Vec<Player>> {
    let count = u32::from_le_bytes(data.get(8..12)?.try_into().ok()?) as usize;
    if data[4..8] != 4u32.to_le_bytes() || count > 64 || data.len() != 12 + count * 1284 {
        return None;
    }
    let mut ids = BTreeSet::new();
    data[12..]
        .chunks_exact(1284)
        .map(|row| {
            let units: Vec<_> = row[..64]
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|u| *u != 0)
                .collect();
            let name = String::from_utf16(&units).ok()?;
            let id = u32::from_le_bytes(row[64..68].try_into().ok()?);
            if name.trim().is_empty() || name.chars().any(char::is_control) || !ids.insert(id) {
                return None;
            }
            Some(Player {
                title: title.to_owned(),
                name,
                id,
            })
        })
        .collect()
}

fn directory(path: &Path) -> Result<Vec<PathBuf>> {
    match fs::read_dir(path) {
        Ok(items) => items
            .map(|item| item.map(|e| e.path()).map_err(|e| Error::io(path, e)))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(Error::io(path, e)),
    }
}

// Reject redirects even for a profile without a valid save: the game can
// create or overwrite a save there on the next launch.
fn check(path: &Path, depth: usize) -> Result<()> {
    let meta = super::restore::files::physical(path)?
        .ok_or_else(|| invalid(format!("missing test path: {}", path.display())))?;
    if fs::canonicalize(path).ok().as_deref() != Some(path) {
        return Err(invalid(format!("redirected test path: {}", path.display())));
    }
    if depth > 0 && meta.is_dir() {
        for child in directory(path)? {
            check(&child, depth - 1)?;
        }
    }
    Ok(())
}

/// Verify the resolved paths again before each launch. A profile still
/// appears when there is no usable save; it cannot be selected for Resume.
pub fn inspect(documents: &Path) -> Result<Vec<Entry>> {
    inspect_folder(documents, &documents.join("EA Games"))
}

fn inspect_folder(documents: &Path, ea: &Path) -> Result<Vec<Entry>> {
    check(documents, 0)?;
    if !ea.try_exists().map_err(|e| Error::io(ea, e))? && !ea.is_symlink() {
        return Ok(vec![]);
    }
    check(ea, 3)?;
    let mut entries = Vec::new();
    for dir in directory(ea)? {
        let path = dir.join("profiles.dat");
        if !path.is_file() {
            continue;
        }
        let title = dir
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("invalid title directory"))?;
        if path.metadata().map_err(|e| Error::io(&path, e))?.len() > 12 + 1284 * 64 {
            return Err(invalid("oversized profiles.dat"));
        }
        let data = fs::read(&path).map_err(|e| Error::io(&path, e))?;
        let players = players(&data, title)
            .ok_or_else(|| invalid(format!("unknown profile list: {}", path.display())))?;
        for player in players {
            let mut languages = BTreeSet::new();
            for save in directory(&dir.join(player.id.to_string()))? {
                if let Some(name) = save.file_name().and_then(|s| s.to_str())
                    && name.to_ascii_lowercase().starts_with("gf2-")
                    && save::snapshot::is_save_name(name)
                    && save
                        .metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == save::FILE_SIZE as u64)
                    && save::SaveFile::open(&save).is_ok_and(|s| s.checksums.ok())
                {
                    languages.insert(name[4..6].to_ascii_uppercase());
                }
            }
            entries.push(Entry { player, languages });
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_for_resume_frames() {
        for size in [
            (800, 600),
            (1280, 720),
            (1366, 768),
            (1920, 1080),
            (1280, 1024),
            (3840, 2160),
        ] {
            assert!(supported_resolution(size));
        }
        for size in [
            (0, 0),
            (640, 480),
            (5120, 1440),
            (u32::MAX, u32::MAX),
            (1024, 2048),
        ] {
            assert!(!supported_resolution(size));
        }
    }

    #[test]
    fn exact_menu_order_and_layout() {
        let mut data = vec![0; 12 + 2 * 1284];
        data[4] = 4;
        data[8] = 2;
        data[12] = 65;
        data[76] = 9;
        data[1296] = 66;
        data[1360] = 7;
        let list = players(&data, "title").unwrap();
        assert_eq!((list[0].name.as_str(), list[1].id), ("A", 7));
        data[1360] = 9;
        assert!(players(&data, "title").is_none());
        assert!(players(&data[..200], "title").is_none());
    }
    #[cfg(unix)]
    #[test]
    fn no_redirected_save_folders_or_files() {
        let root = tempfile::tempdir().unwrap();
        let ea = root.path().join("EA Games");
        let p = ea.join("Title/1");
        fs::create_dir_all(&p).unwrap();
        let file = p.join("GF2-EN-autosave");
        fs::write(&file, b"test").unwrap();
        assert!(inspect(root.path()).unwrap().is_empty());
        fs::hard_link(&file, root.path().join("shared")).unwrap();
        assert!(inspect(root.path()).is_err());
        fs::remove_file(file).unwrap();
        std::os::unix::fs::symlink(root.path(), ea.join("Title/2")).unwrap();
        assert!(inspect(root.path()).is_err());
    }
}
