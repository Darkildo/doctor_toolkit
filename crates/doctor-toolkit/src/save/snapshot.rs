//! Copies of the player's saves: taken before a launch with mods, and put
//! back when the player asks.
//!
//! A mod can leave a save the game without it does not like, and the game
//! overwrites its autosave without asking. So before a launch that changes
//! the game ([`before_launch`]) the save files are copied:
//!
//! ```text
//! <game>/_doctor_toolkit/saves/
//! └── 20261224-211530/
//!     ├── snapshot.json     where each file was, its size, time and SHA-256
//!     └── 0/GF2-EN-autosave
//! ```
//!
//! **Where the saves are.** The game keeps them in
//! `Documents/EA Games/<title of the game>/<profile number>/`
//! (`docs/formats/save.md`); a start with `-stream` writes into the folder of
//! the title. Under Wine `Documents` is in the prefix, and the profile folder
//! may be a link to the documents of the user, with files that are not of the
//! game among the saves. So nothing is searched below a profile folder, and
//! only files the game names ([`is_save_name`]) are ever read or written.
//!
//! **Putting back** ([`restore`]) first copies what is there now, then makes
//! the folders hold the saves of the snapshot: later saves leave the folder,
//! and are in that copy. Nothing is written before every file of the
//! snapshot is read and matches its hash.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::play::LaunchMethod;
use crate::workspace::store::sha256_hex;
use crate::{Error, Result};

/// The snapshots, relative to the game folder.
pub const DIR: &str = "_doctor_toolkit/saves";
/// Names the folder with the saves, or `Documents`, for a game the toolkit
/// cannot find the saves of.
pub const FOLDER_VARIABLE: &str = "DOCTOR_TOOLKIT_SAVES_DIR";
/// How many snapshots are kept when nothing else is asked for.
pub const DEFAULT_KEEP: usize = 10;

const MANIFEST: &str = "snapshot.json";
const FORMAT: &str = "doctor-toolkit-saves";
const VERSION: u32 = 1;
/// A snapshot being made; one left by a stopped program is removed.
const UNFINISHED: &str = ".new-";
/// No file of the game's profile is near this size (a save has 272 740 bytes).
const LARGEST: u64 = 16 << 20;

/// Whether and how the saves are copied before a launch with mods.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapshotOptions {
    /// Copy the saves before a launch with mods.
    pub enabled: bool,
    /// How many snapshots are kept (at least one).
    pub keep: usize,
    /// The folder with the saves, or the `Documents` folder they are under;
    /// found from the launch method when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            keep: DEFAULT_KEEP,
            folder: None,
        }
    }
}

impl SnapshotOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Why a snapshot was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Before a launch with mods.
    Launch,
    /// The player asked for it.
    Manual,
    /// What was there before another snapshot was put back.
    Restore,
}

/// One save file of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// When the file was changed last, seconds since the Unix epoch.
    #[serde(default)]
    pub modified: u64,
}

/// A folder of saves in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFolder {
    /// Where the files were, and go back to.
    pub path: PathBuf,
    pub files: Vec<SavedFile>,
}

/// `snapshot.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub format: String,
    pub version: u32,
    /// The name of its folder: the time it was made, UTC.
    pub id: String,
    /// Seconds since the Unix epoch.
    pub created: u64,
    pub reason: Reason,
    /// What the game was started with, for people.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub folders: Vec<SavedFolder>,
}

impl Snapshot {
    pub fn file_count(&self) -> usize {
        self.folders.iter().map(|f| f.files.len()).sum()
    }

    /// `2026-11-12T10:15:00Z`.
    pub fn time(&self) -> String {
        crate::report::timestamp(UNIX_EPOCH + Duration::from_secs(self.created))
    }

    /// The same files with the same contents, wherever else they differ.
    fn same_saves(&self, folders: &[SavedFolder]) -> bool {
        let all = |folders: &[SavedFolder]| -> BTreeSet<(PathBuf, String, String)> {
            folders
                .iter()
                .flat_map(|d| {
                    d.files
                        .iter()
                        .map(|f| (d.path.clone(), f.name.clone(), f.sha256.clone()))
                })
                .collect()
        };
        all(&self.folders) == all(folders)
    }
}

/// What [`restore`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoredSaves {
    /// Files written or already as in the snapshot.
    pub files: Vec<PathBuf>,
    /// Saves newer than the snapshot that left their folder.
    pub removed: Vec<PathBuf>,
    /// The snapshot of what was there before; `None` when there was nothing.
    pub before: Option<String>,
}

/// Whether the game names a file of a profile folder like this:
/// `GF2-EN-autosave`, `GF2-EN-<digits>` and `profiles.dat`.
pub fn is_save_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "profiles.dat" {
        return true;
    }
    let mut parts = lower.splitn(3, '-');
    parts.next() == Some("gf2")
        && parts
            .next()
            .is_some_and(|l| l.len() == 2 && l.bytes().all(|b| b.is_ascii_lowercase()))
        && parts.next().is_some_and(|rest| {
            rest == "autosave" || !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
        })
}

fn seconds(time: std::io::Result<SystemTime>) -> u64 {
    time.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// The save files of `folder` itself: names, sorted.
fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| is_save_name(name))
        .filter(|name| {
            std::fs::metadata(folder.join(name)).is_ok_and(|m| m.is_file() && m.len() <= LARGEST)
        })
        .collect();
    names.sort();
    names
}

fn folders_of(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

/// The folders with saves of a `Documents` folder, or `place` itself when it
/// holds saves: `EA Games/<title>` and the profiles in it, each real folder
/// once.
pub fn folders_in(place: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![place.to_path_buf()];
    for title in folders_of(&place.join("EA Games")) {
        candidates.push(title.clone());
        candidates.extend(folders_of(&title));
    }
    let mut seen = BTreeSet::new();
    candidates
        .into_iter()
        .filter(|dir| !names_in(dir).is_empty())
        .filter(|dir| seen.insert(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone())))
        .collect()
}

/// The Wine prefix the game of `root` runs in with `method`, as far as the
/// method tells.
fn prefix_of(root: &Path, method: &LaunchMethod) -> Option<PathBuf> {
    let variable = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let around = || {
        root.ancestors()
            .find(|a| a.join("drive_c").is_dir())
            .map(Path::to_path_buf)
    };
    // `<library>/steamapps/common/<game>`: Proton keeps the prefix beside.
    let of_steam = |app_id: u32| {
        root.ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "steamapps"))
            .map(|apps| apps.join(format!("compatdata/{app_id}/pfx")))
    };
    match method {
        LaunchMethod::Wine {
            prefix: Some(prefix),
            ..
        } => Some(prefix.clone()),
        LaunchMethod::Wine { prefix: None, .. } => {
            variable("WINEPREFIX").or_else(|| variable("HOME").map(|h| h.join(".wine")))
        }
        LaunchMethod::Proton { compat_data, .. } => Some(compat_data.join("pfx")),
        LaunchMethod::Steam { app_id } | LaunchMethod::SteamShortcut { app_id } => {
            of_steam(*app_id).filter(|p| p.is_dir()).or_else(around)
        }
        _ => around(),
    }
}

/// The `Documents` folders the game may see with `method`.
fn documents(root: &Path, method: &LaunchMethod) -> Vec<PathBuf> {
    if cfg!(windows) {
        return crate::install::windows_documents();
    }
    let Some(prefix) = prefix_of(root, method) else {
        return Vec::new();
    };
    folders_of(&prefix.join("drive_c/users"))
        .into_iter()
        .flat_map(|user| [user.join("Documents"), user.join("My Documents")])
        .filter(|d| d.is_dir())
        .collect()
}

/// The folders with the saves of the game in `root` started with `method`:
/// under the folder of `options`, else of [`FOLDER_VARIABLE`], else where
/// the launch method says. Empty when there are no saves, or they cannot be
/// found.
pub fn save_folders(root: &Path, method: &LaunchMethod, options: &SnapshotOptions) -> Vec<PathBuf> {
    let named = options.folder.clone().or_else(|| {
        std::env::var_os(FOLDER_VARIABLE)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    });
    let places = match named {
        Some(folder) => vec![folder],
        None => documents(root, method),
    };
    let mut seen = BTreeSet::new();
    places
        .iter()
        .flat_map(|place| folders_in(place))
        .filter(|dir| seen.insert(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone())))
        .collect()
}

fn store(root: &Path) -> PathBuf {
    root.join(DIR)
}

/// The snapshots of the game in `root`, the newest first. A folder without a
/// readable `snapshot.json` is not one.
pub fn list(root: &Path) -> Vec<Snapshot> {
    let mut out: Vec<Snapshot> = folders_of(&store(root))
        .iter()
        .filter_map(|dir| read(dir).ok())
        .collect();
    // `…-10` is after `…-2`.
    let order = |s: &Snapshot| (s.created, s.id.len(), s.id.clone());
    out.sort_by_key(|s| std::cmp::Reverse(order(s)));
    out
}

fn read(dir: &Path) -> Result<Snapshot> {
    let path = dir.join(MANIFEST);
    let text = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let bad = |why: String| Error::InvalidArgument(format!("{}: {why}", path.display()));
    let snapshot: Snapshot = serde_json::from_slice(&text).map_err(|e| bad(e.to_string()))?;
    if snapshot.format != FORMAT || snapshot.version > VERSION {
        return Err(bad("made by a newer version of the toolkit".into()));
    }
    let known_name = |f: &SavedFile| is_save_name(&f.name);
    if dir.file_name().and_then(|n| n.to_str()) != Some(&snapshot.id)
        || !snapshot
            .folders
            .iter()
            .flat_map(|d| &d.files)
            .all(known_name)
    {
        return Err(bad("not a snapshot as it was made".into()));
    }
    Ok(snapshot)
}

/// The snapshot `id` of the game in `root`.
pub fn get(root: &Path, id: &str) -> Result<Snapshot> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return Err(Error::InvalidArgument(format!("no snapshot `{id}`")));
    }
    let dir = store(root).join(id);
    if !dir.is_dir() {
        return Err(Error::InvalidArgument(format!("no snapshot `{id}`")));
    }
    read(&dir)
}

/// The number of snapshot `id` among those of the second `base`: 1 for
/// `base` itself, 2 for `<base>-2`.
fn number_in(id: &str, base: &str) -> Option<u32> {
    match id.strip_prefix(base)? {
        "" => Some(1),
        rest => rest.strip_prefix('-')?.parse().ok(),
    }
}

/// Copies the saves of `folders`. `None` when there are none, or the newest
/// snapshot has the same.
fn take(
    root: &Path,
    folders: &[PathBuf],
    reason: Reason,
    note: &str,
    keep: usize,
    protected: &[&str],
) -> Result<Option<Snapshot>> {
    let store = store(root);
    std::fs::create_dir_all(&store).map_err(|e| Error::io(&store, e))?;
    for dir in folders_of(&store) {
        if dir
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(UNFINISHED))
        {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    let staging = store.join(format!("{UNFINISHED}{}", std::process::id()));
    let made: Result<Option<Snapshot>> = (|| {
        let mut saved = Vec::new();
        for (number, folder) in folders.iter().enumerate() {
            let to = staging.join(number.to_string());
            std::fs::create_dir_all(&to).map_err(|e| Error::io(&to, e))?;
            let mut files = Vec::new();
            for name in names_in(folder) {
                let from = folder.join(&name);
                let data = std::fs::read(&from).map_err(|e| Error::io(&from, e))?;
                let copy = to.join(&name);
                crate::atomic::write(&copy, &data)?;
                files.push(SavedFile {
                    size: data.len() as u64,
                    sha256: sha256_hex(&data),
                    modified: seconds(std::fs::metadata(&from).and_then(|m| m.modified())),
                    name,
                });
            }
            saved.push(SavedFolder {
                path: std::path::absolute(folder).map_err(|e| Error::io(folder, e))?,
                files,
            });
        }
        if saved.iter().all(|f| f.files.is_empty()) {
            return Ok(None);
        }
        let known = list(root);
        if known.first().is_some_and(|last| last.same_saves(&saved)) {
            return Ok(None);
        }
        let created = seconds(Ok(SystemTime::now()));
        let time = crate::report::timestamp(UNIX_EPOCH + Duration::from_secs(created));
        let base: String = time
            .chars()
            .filter(char::is_ascii_digit)
            .enumerate()
            .flat_map(|(i, c)| (i == 8).then_some('-').into_iter().chain([c]))
            .collect();
        // After every snapshot of this second, also when the first of them
        // is gone: its name would make the new one the oldest.
        let last = known.iter().filter_map(|s| number_in(&s.id, &base)).max();
        let id = (last.unwrap_or(0) + 1..)
            .map(|n| match n {
                1 => base.clone(),
                n => format!("{base}-{n}"),
            })
            .find(|id| !store.join(id).exists())
            .expect("a free name");
        let snapshot = Snapshot {
            format: FORMAT.to_owned(),
            version: VERSION,
            id: id.clone(),
            created,
            reason,
            note: note.to_owned(),
            folders: saved,
        };
        let mut text = serde_json::to_vec_pretty(&snapshot)
            .map_err(|e| Error::InvalidArgument(format!("{MANIFEST}: {e}")))?;
        text.push(b'\n');
        crate::atomic::write(&staging.join(MANIFEST), &text)?;
        let place = store.join(&id);
        std::fs::rename(&staging, &place).map_err(|e| Error::io(&place, e))?;
        Ok(Some(snapshot))
    })();
    let _ = std::fs::remove_dir_all(&staging);
    let made = made?;
    if let Some(made) = &made {
        let mut keep_ids = vec![made.id.as_str()];
        keep_ids.extend(protected);
        for old in list(root).iter().skip(keep.max(1)) {
            if !keep_ids.contains(&old.id.as_str()) {
                let _ = std::fs::remove_dir_all(store.join(&old.id));
            }
        }
    }
    Ok(made)
}

/// Copies the saves of the game in `root` now. `None` when there are no
/// saves, or the newest snapshot has the same.
pub fn snapshot(
    root: &Path,
    method: &LaunchMethod,
    options: &SnapshotOptions,
    reason: Reason,
    note: &str,
) -> Result<Option<Snapshot>> {
    let folders = save_folders(root, method, options);
    if folders.is_empty() {
        return Ok(None);
    }
    take(root, &folders, reason, note, options.keep, &[])
}

/// The snapshot before a launch, for every program that starts the game:
/// taken when the game gets something of the toolkit, from staged files
/// (`staged`) or written into its folder. `None` when there is nothing to
/// say. A failure does not stop the launch; the caller tells the player.
pub fn before_launch(
    game: &crate::game::GameInstance,
    method: &LaunchMethod,
    options: &SnapshotOptions,
    staged: bool,
    note: &str,
) -> Option<Result<Snapshot>> {
    if !options.enabled || !(staged || has_mods(game)) {
        return None;
    }
    snapshot(game.root(), method, options, Reason::Launch, note).transpose()
}

/// [`before_launch`] in words, for a log or a terminal.
pub fn launch_line(taken: &Result<Snapshot>) -> String {
    match taken {
        Ok(s) => format!(
            "saves: {} file(s) copied before the launch with mods (snapshot {})",
            s.file_count(),
            s.id
        ),
        Err(error) => format!("saves: not copied before the launch with mods: {error}"),
    }
}

/// Whether the game folder holds something the toolkit wrote: mods of the
/// mod manager or the game's own workspace.
pub fn has_mods(game: &crate::game::GameInstance) -> bool {
    let applied = |path: &Path| {
        crate::workspace::Deployment::load(path)
            .is_ok_and(|d| !d.streams.is_empty() || !d.files.is_empty())
    };
    let root = game.root();
    applied(&crate::mods::manager::applied_path(root))
        || applied(&crate::workspace::Workspace::default_dir(root).join("applied.json"))
}

/// Puts the saves of snapshot `id` back where they were. What is there now
/// is copied first, whatever [`SnapshotOptions::keep`] says; when a file
/// cannot be written, that copy is put back.
pub fn restore(root: &Path, id: &str, options: &SnapshotOptions) -> Result<RestoredSaves> {
    if !crate::play::game_processes().is_empty() {
        return Err(Error::InvalidArgument(
            "the game is running and writes its saves: close it first".into(),
        ));
    }
    restore_into(root, id, options)
}

fn restore_into(root: &Path, id: &str, options: &SnapshotOptions) -> Result<RestoredSaves> {
    let wanted = get(root, id)?;
    let contents = contents_of(root, &wanted)?;
    let folders: Vec<PathBuf> = wanted.folders.iter().map(|f| f.path.clone()).collect();
    for folder in &folders {
        std::fs::create_dir_all(folder).map_err(|e| Error::io(folder, e))?;
    }
    // The newest snapshot may be what is there now: then that is the copy.
    let current: Vec<SavedFolder> = folders
        .iter()
        .map(|folder| {
            let files = names_in(folder)
                .into_iter()
                .map(|name| {
                    let path = folder.join(&name);
                    let data = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
                    Ok(SavedFile {
                        size: data.len() as u64,
                        sha256: sha256_hex(&data),
                        modified: 0,
                        name,
                    })
                })
                .collect::<Result<_>>()?;
            Ok(SavedFolder {
                path: folder.clone(),
                files,
            })
        })
        .collect::<Result<_>>()?;
    let before = if current.iter().all(|f| f.files.is_empty()) {
        None
    } else {
        let note = format!("before snapshot {id} was put back");
        match take(root, &folders, Reason::Restore, &note, options.keep, &[id])? {
            Some(s) => Some(s.id),
            None => list(root).first().map(|s| s.id.clone()),
        }
    };
    match put(&wanted, &contents) {
        Ok((files, removed)) => Ok(RestoredSaves {
            files,
            removed,
            before,
        }),
        Err(error) => {
            let undone = match &before {
                None => Ok(()),
                Some(before) => get(root, before)
                    .and_then(|s| {
                        let contents = contents_of(root, &s)?;
                        put(&s, &contents)
                    })
                    .map(drop),
            };
            let what = match (undone, before) {
                (Ok(()), _) => "the saves are as they were".to_owned(),
                (Err(_), Some(before)) => format!(
                    "the saves are partly changed; what was there is in {}",
                    store(root).join(before).display()
                ),
                (Err(_), None) => "the saves are partly changed".to_owned(),
            };
            Err(Error::InvalidArgument(format!(
                "the saves were not put back: {error}; {what}"
            )))
        }
    }
}

/// The files of a snapshot, each checked against its hash.
fn contents_of(root: &Path, snapshot: &Snapshot) -> Result<Vec<Vec<Vec<u8>>>> {
    let dir = store(root).join(&snapshot.id);
    snapshot
        .folders
        .iter()
        .enumerate()
        .map(|(number, folder)| {
            folder
                .files
                .iter()
                .map(|file| {
                    let path = dir.join(number.to_string()).join(&file.name);
                    let data = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
                    if sha256_hex(&data) != file.sha256 {
                        return Err(Error::InvalidArgument(format!(
                            "{} is not the file that was copied: the snapshot is damaged, \
                             nothing was changed",
                            path.display()
                        )));
                    }
                    Ok(data)
                })
                .collect()
        })
        .collect()
}

/// Makes the folders of `snapshot` hold its saves and no others.
fn put(snapshot: &Snapshot, contents: &[Vec<Vec<u8>>]) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let (mut files, mut removed) = (Vec::new(), Vec::new());
    for (folder, contents) in snapshot.folders.iter().zip(contents) {
        for (file, data) in folder.files.iter().zip(contents) {
            let path = folder.path.join(&file.name);
            if std::fs::read(&path).ok().as_ref() != Some(data) {
                crate::atomic::write(&path, data)?;
                // The game lists the saves by time.
                if let Ok(f) = std::fs::File::options().write(true).open(&path) {
                    let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(file.modified));
                }
            }
            files.push(path);
        }
        for name in names_in(&folder.path) {
            if !folder.files.iter().any(|f| f.name == name) {
                let path = folder.path.join(&name);
                std::fs::remove_file(&path).map_err(|e| Error::io(&path, e))?;
                removed.push(path);
            }
        }
    }
    Ok((files, removed))
}

/// Deletes the snapshot `id`.
pub fn delete(root: &Path, id: &str) -> Result<()> {
    let dir = store(root).join(get(root, id)?.id);
    std::fs::remove_dir_all(&dir).map_err(|e| Error::io(&dir, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(folder: &Path) -> SnapshotOptions {
        SnapshotOptions {
            folder: Some(folder.to_path_buf()),
            ..Default::default()
        }
    }

    /// `Documents` with a profile that has two saves, a file of the player
    /// and a folder beside them.
    fn documents() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir
            .path()
            .join("Documents/EA Games/The Godfather\u{2122} II/2453306352");
        std::fs::create_dir_all(profile.join("GF2-EN-7")).unwrap();
        std::fs::write(profile.join("GF2-EN-autosave"), b"auto 1").unwrap();
        std::fs::write(profile.join("GF2-EN-101"), b"first").unwrap();
        std::fs::write(profile.join("letter.txt"), b"mine").unwrap();
        let root = dir.path().join("game");
        std::fs::create_dir_all(&root).unwrap();
        (dir, root, profile)
    }

    #[test]
    fn names_of_saves() {
        for good in ["GF2-EN-autosave", "GF2-EN-1234", "gf2-ru-5", "profiles.dat"] {
            assert!(is_save_name(good), "{good}");
        }
        for bad in [
            "GF2-EN-",
            "GF2-notes.txt",
            "GF2-EN-12.bak",
            "GF2-EN-../x",
            "a",
        ] {
            assert!(!is_save_name(bad), "{bad}");
        }
    }

    #[test]
    fn saves_are_copied_and_come_back() {
        let (dir, root, profile) = documents();
        let options = options(&dir.path().join("Documents"));
        let method = LaunchMethod::Direct;
        assert_eq!(
            save_folders(&root, &method, &options),
            std::slice::from_ref(&profile)
        );
        let first = snapshot(&root, &method, &options, Reason::Launch, "two mods")
            .unwrap()
            .unwrap();
        assert_eq!((first.file_count(), first.note.as_str()), (2, "two mods"));
        // Nothing new: no second copy.
        assert_eq!(
            snapshot(&root, &method, &options, Reason::Launch, "").unwrap(),
            None
        );

        // The game overwrote the autosave, made a save and lost another.
        std::fs::write(profile.join("GF2-EN-autosave"), b"auto 2").unwrap();
        std::fs::write(profile.join("GF2-EN-102"), b"with the mod").unwrap();
        std::fs::remove_file(profile.join("GF2-EN-101")).unwrap();
        let done = restore_into(&root, &first.id, &options).unwrap();
        assert_eq!(done.files.len(), 2);
        assert_eq!(done.removed, [profile.join("GF2-EN-102")]);
        assert_eq!(
            std::fs::read(profile.join("GF2-EN-autosave")).unwrap(),
            b"auto 1"
        );
        assert_eq!(std::fs::read(profile.join("GF2-EN-101")).unwrap(), b"first");
        assert!(!profile.join("GF2-EN-102").exists());
        // The player's own file is nobody's business.
        assert_eq!(std::fs::read(profile.join("letter.txt")).unwrap(), b"mine");

        // What was there is a snapshot too, and comes back the same way.
        let before = done.before.unwrap();
        assert_eq!(get(&root, &before).unwrap().reason, Reason::Restore);
        restore_into(&root, &before, &options).unwrap();
        assert_eq!(
            std::fs::read(profile.join("GF2-EN-102")).unwrap(),
            b"with the mod"
        );
        assert!(!profile.join("GF2-EN-101").exists());
    }

    #[test]
    fn a_damaged_snapshot_changes_nothing() {
        let (dir, root, profile) = documents();
        let options = options(&dir.path().join("Documents"));
        let s = snapshot(&root, &LaunchMethod::Direct, &options, Reason::Manual, "")
            .unwrap()
            .unwrap();
        std::fs::write(store(&root).join(&s.id).join("0/GF2-EN-101"), b"x").unwrap();
        std::fs::write(profile.join("GF2-EN-autosave"), b"auto 2").unwrap();
        let error = restore_into(&root, &s.id, &options)
            .unwrap_err()
            .to_string();
        assert!(error.contains("damaged"), "{error}");
        assert_eq!(
            std::fs::read(profile.join("GF2-EN-autosave")).unwrap(),
            b"auto 2"
        );
        assert_eq!(list(&root).len(), 1);
        for bad in ["", "..", "../saves", "1"] {
            assert!(get(&root, bad).is_err(), "{bad}");
        }
    }

    /// The number of snapshots is bounded, and neither the one put back nor
    /// the copy of what was there falls to the bound.
    #[test]
    fn old_snapshots_go() {
        let (dir, root, profile) = documents();
        let mut options = options(&dir.path().join("Documents"));
        options.keep = 2;
        let mut ids = Vec::new();
        for n in 0..14 {
            std::fs::write(profile.join("GF2-EN-autosave"), format!("auto {n}")).unwrap();
            let s = snapshot(&root, &LaunchMethod::Direct, &options, Reason::Launch, "")
                .unwrap()
                .unwrap();
            ids.push(s.id);
        }
        let kept: BTreeSet<String> = list(&root).into_iter().map(|s| s.id).collect();
        assert_eq!(kept.len(), 2);
        assert!(kept.contains(&ids[13]));
        assert_eq!(
            list(&root)[0].id,
            ids[13],
            "the last one made is the newest"
        );
        std::fs::write(profile.join("GF2-EN-autosave"), b"now").unwrap();
        let oldest = list(&root).last().unwrap().id.clone();
        let done = restore_into(&root, &oldest, &options).unwrap();
        assert!(get(&root, &oldest).is_ok());
        assert!(get(&root, &done.before.unwrap()).is_ok());
    }

    /// A launch without mods, and one with the copying switched off, copy
    /// nothing; one with mods says what it did.
    #[test]
    fn a_launch_with_mods_copies_the_saves() {
        let (dir, _, _) = documents();
        let mini = tempfile::tempdir().unwrap();
        crate::testing::write_game(mini.path()).unwrap();
        let game = crate::game::GameInstance::open(mini.path()).unwrap();
        let mut options = options(&dir.path().join("Documents"));
        let method = LaunchMethod::Direct;
        assert!(before_launch(&game, &method, &options, false, "").is_none());
        options.enabled = false;
        assert!(before_launch(&game, &method, &options, true, "").is_none());
        assert!(!mini.path().join(DIR).exists());
        options.enabled = true;
        let taken = before_launch(&game, &method, &options, true, "").unwrap();
        assert!(launch_line(&taken).contains("2 file(s)"));
    }

    /// Wine: the profile folder may be a link to the documents of the user;
    /// the saves are found once, in the prefix of the launch.
    #[cfg(unix)]
    #[test]
    fn a_linked_profile_is_found_once() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let title = prefix.join("drive_c/users/me/Documents/EA Games/The Godfather II");
        let home = dir.path().join("home-documents");
        std::fs::create_dir_all(&title).unwrap();
        std::fs::create_dir_all(home.join("GF2-EN-1-folder")).unwrap();
        std::fs::write(home.join("GF2-EN-1"), b"save").unwrap();
        std::os::unix::fs::symlink(&home, title.join("123")).unwrap();
        std::os::unix::fs::symlink(&home, title.join("124")).unwrap();
        let method = LaunchMethod::Wine {
            prefix: Some(prefix),
            wine: None,
            dll_overrides: None,
        };
        let folders = documents_folders(dir.path(), &method);
        assert_eq!(folders, [title.join("123")]);
    }

    #[cfg(unix)]
    fn documents_folders(root: &Path, method: &LaunchMethod) -> Vec<PathBuf> {
        let mut seen = BTreeSet::new();
        super::documents(root, method)
            .iter()
            .flat_map(|d| folders_in(d))
            .filter(|d| seen.insert(std::fs::canonicalize(d).unwrap()))
            .collect()
    }
}
