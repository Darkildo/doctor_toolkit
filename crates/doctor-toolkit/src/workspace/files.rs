//! Changes of game files outside the streams: entries of the `.viv`
//! archives (streamed audio) and loose files (movies).
//!
//! The archives are 4.7 GB and are never rewritten. The game mounts
//! `GODFATH0.VIV` .. `GODFATH12.VIV` in this order (`0x0068bd30`) and opens a
//! name from the **first** archive that has it (`BigHandler` open,
//! `0x00b90fb0`). Changed archive entries therefore go into one small
//! **overlay archive** that takes number 0, and the game's archives are
//! renamed one number up (`GODFATH0.viv` → `GODFATH1.viv`, …): renames only,
//! no data is copied, and undoing them restores the original names. The
//! overlay's first entry, [`OVERLAY_MARKER`], names the owner; archives with
//! the marker are never taken for originals. Loose files are backed up to
//! `_doctor_toolkit/backups/` and replaced atomically, like streams.
//!
//! What was written is kept in `applied.json` ([`AppliedFile`]): the
//! original file (none for the overlay), the written file and which payload of
//! which change it holds. Applying writes every file that differs from the
//! wanted state and puts back every file that no change wants any more. It
//! is one operation with the streams ([`Deployment::sync_all`]): every
//! check is made and every file built before the first one changes.
//!
//! No original is lost, with `force` neither: a loose file is replaced only
//! when it is the original itself, which is then backed up, or when there is a
//! backup; an archive without the marker is never written over
//! ([`super::archives`]); and what another program made of a file goes to
//! `_doctor_toolkit/set-aside/` when `force` replaces it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::archives::{self, Moves, Shift};
use super::deploy::Deployment;
use super::{ApplyReport, Blob, ChangeState, FileStamp, StreamAction};
use crate::container::big::{self, BigArchive, archive_number, find_archives, normalize_name};
use crate::game::{BACKUP_DIR, GameInstance, GameWrite};
use crate::{Error, Result};

/// Owner name the mod manager gives to [`sync`].
pub const MODS_OWNER: &str = "mods";

/// First entry of an overlay archive written by the toolkit.
pub const OVERLAY_MARKER: &str = "_doctor_toolkit\\overlay.txt";

/// A game file outside the streams.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum FileKey {
    /// An entry of the `.viv` archives: lower case, `\` separators
    /// (`audiostreams\e_screen\title_screen_01.exa.snu`).
    Archive(String),
    /// A loose file: path relative to the game directory, `/` separators, as
    /// on disk (`movies/common/mainmenu.vp6`).
    Loose(String),
}

impl FileKey {
    /// An archive entry; `/` and `\` are accepted, case is ignored.
    pub fn archive_entry(name: &str) -> Self {
        Self::Archive(normalize_name(name).trim_start_matches('\\').to_owned())
    }

    /// A loose file, relative to the game directory.
    pub fn loose(rel_path: &str) -> Self {
        Self::Loose(
            rel_path
                .replace('\\', "/")
                .trim_start_matches('/')
                .to_owned(),
        )
    }

    /// The entry name or relative path.
    pub fn name(&self) -> &str {
        match self {
            Self::Archive(name) | Self::Loose(name) => name,
        }
    }
}

impl fmt::Display for FileKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Archive(name) => write!(f, "viv:{name}"),
            Self::Loose(path) => write!(f, "file:{path}"),
        }
    }
}

impl FromStr for FileKey {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        let key = if let Some(name) = s.strip_prefix("viv:") {
            Self::archive_entry(name)
        } else if let Some(path) = s.strip_prefix("file:") {
            Self::loose(path)
        } else {
            return Err(Error::InvalidArgument(format!(
                "{s:?} is not a file key (viv:<archive entry> or file:<path>)"
            )));
        };
        if key.name().is_empty() || key.name().split(['/', '\\']).any(|p| p == "..") {
            return Err(Error::InvalidArgument(format!("bad file key {s:?}")));
        }
        Ok(key)
    }
}

impl TryFrom<String> for FileKey {
    type Error = Error;
    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}

impl From<FileKey> for String {
    fn from(key: FileKey) -> String {
        key.to_string()
    }
}

/// A replaced game file outside the streams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub key: FileKey,
    /// The new contents (in `payloads/`).
    pub payload: Blob,
    /// The contents in the unmodified game. Not stored: the original archives
    /// are never written, and loose originals stay in the game or its backups.
    pub original: Blob,
    pub label: String,
}

/// The change of one file made by an operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEdit {
    pub key: FileKey,
    pub before: Option<FileChange>,
    pub after: Option<FileChange>,
}

impl FileEdit {
    /// Whether the file has the same contents before and after.
    pub(super) fn is_same_data(&self) -> bool {
        let payload = |change: &Option<FileChange>| change.as_ref().map(|c| c.payload.clone());
        payload(&self.before) == payload(&self.after)
    }
}

/// A file outside the streams written by an owner, in `applied.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedFile {
    /// The unmodified file; `None` when the owner created it (the overlay archive).
    pub original: Option<FileStamp>,
    pub written: FileStamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_flight: Option<FileStamp>,
    /// Payload hash of every change in the written file.
    pub changes: BTreeMap<FileKey, String>,
    /// For the overlay: the game's archives renamed to make room for it, as
    /// (original name, current name), in the order the renames were done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shifted: Vec<(String, String)>,
}

/// Where a file change is written.
fn target_path(key: &FileKey, overlay: &str) -> String {
    match key {
        FileKey::Archive(_) => overlay.to_owned(),
        FileKey::Loose(path) => path.clone(),
    }
}

/// Whether the archive at `path` is an overlay written by the toolkit.
pub fn is_overlay(path: &Path) -> bool {
    path.is_file() && BigArchive::open(path).is_ok_and(|a| archives::has_marker(&a))
}

/// The game's own archives, in the order the game mounts them.
pub fn original_archives(game_root: &Path) -> Result<Vec<PathBuf>> {
    let mut archives: Vec<(usize, PathBuf)> = find_archives(game_root)?
        .into_iter()
        .filter(|p| !is_overlay(p))
        .map(|p| (archive_number(&p).unwrap_or(usize::MAX), p))
        .collect();
    archives.sort();
    Ok(archives.into_iter().map(|(_, p)| p).collect())
}

/// Extension of the game's archive names as written on disk (`viv`).
pub(super) fn archive_extension(game_root: &Path) -> Result<String> {
    let first = original_archives(game_root)?
        .into_iter()
        .find(|p| archive_number(p).is_some())
        .ok_or_else(|| Error::InvalidArgument("the game has no GODFATHn.VIV archives".into()))?;
    Ok(first
        .extension()
        .map_or("VIV".into(), |e| e.to_string_lossy().into_owned()))
}

/// File name of the overlay archive: number 0, which the game opens first.
pub fn overlay_name(game_root: &Path) -> Result<String> {
    Ok(format!("GODFATH0.{}", archive_extension(game_root)?))
}

/// The file `key` of the archive an applied mod or workspace wrote, which
/// the game opens before its own; `None` when there is none in it.
pub fn written_data(game_root: &Path, key: &FileKey) -> Result<Option<Vec<u8>>> {
    let FileKey::Archive(name) = key else {
        return Ok(None);
    };
    for path in find_archives(game_root)? {
        if !is_overlay(&path) {
            continue;
        }
        let archive = BigArchive::open(&path)?;
        let entry = archive
            .entries
            .iter()
            .find(|e| normalize_name(&e.name) == *name);
        if let Some(entry) = entry {
            return archive.read(entry).map(Some);
        }
    }
    Ok(None)
}

/// The unmodified contents of a file: the archive entry from the game's own
/// archives, or the loose file (its backup when there is one).
pub fn original_data(game_root: &Path, key: &FileKey) -> Result<Vec<u8>> {
    match key {
        FileKey::Archive(name) => {
            for path in original_archives(game_root)? {
                let archive = BigArchive::open(&path)?;
                if let Some(entry) = archive
                    .entries
                    .iter()
                    .find(|e| normalize_name(&e.name) == *name)
                {
                    return archive.read(entry);
                }
            }
            Err(Error::InvalidArgument(format!(
                "no archive of the game has {name}"
            )))
        }
        FileKey::Loose(rel) => {
            let backup = game_root.join(BACKUP_DIR).join(rel);
            let path = if backup.is_file() {
                backup
            } else {
                game_root.join(rel)
            };
            std::fs::read(&path).map_err(|e| Error::io(&path, e))
        }
    }
}

/// The overlay archive with the given changes, the marker entry first.
fn build_overlay(changes: &[(&FileKey, Vec<u8>)], owner: &str) -> Result<Vec<u8>> {
    let mut listing = format!("doctor_toolkit overlay archive\nowner: {owner}\n");
    for (key, _) in changes {
        listing.push_str(key.name());
        listing.push('\n');
    }
    let mut entries = vec![(OVERLAY_MARKER.to_owned(), listing.into_bytes())];
    entries.extend(
        changes
            .iter()
            .map(|(k, d)| (k.name().to_owned(), d.clone())),
    );
    big::build_archive(&entries)
}

/// State of a loose file relative to its record and its backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LooseState {
    /// Holds what the record says was written.
    Written,
    /// The unmodified file.
    Original,
    /// Changed, or deleted, by someone else.
    Changed,
    /// Not in the game, and not recorded.
    Missing,
}

fn loose_state(root: &Path, rel: &str, record: Option<&AppliedFile>) -> Result<LooseState> {
    let path = root.join(rel);
    let exists = path.is_file();
    let Some(record) = record else {
        if !exists {
            return Ok(LooseState::Missing);
        }
        // Written and put back earlier: whoever changed it since is not us.
        let backup = root.join(BACKUP_DIR).join(rel);
        let changed = backup.is_file() && !FileStamp::same_files(&backup, &path)?;
        return Ok(match changed {
            true => LooseState::Changed,
            false => LooseState::Original,
        });
    };
    if !exists {
        return Ok(LooseState::Changed);
    }
    // The original first: a write stopped before the rename leaves it in place.
    if let Some(original) = &record.original
        && original.matches_file(&path)?
    {
        return Ok(LooseState::Original);
    }
    Ok(match holds_written(&path, record)? {
        true => LooseState::Written,
        false => LooseState::Changed,
    })
}

/// Whether the file at `path` is one the record says was written, or was
/// about to be.
fn holds_written(path: &Path, record: &AppliedFile) -> Result<bool> {
    if record.written.matches_file(path)? {
        return Ok(true);
    }
    match &record.in_flight {
        Some(stamp) => stamp.matches_file(path),
        None => Ok(false),
    }
}

/// Whether the game still holds something of `record`: the overlay or
/// archives that are not back under their own names, or a loose file that is
/// not the original.
pub(super) fn is_held(root: &Path, rel: &str, record: &AppliedFile) -> Result<bool> {
    if record.original.is_none() {
        return Ok(archives::shift_state(root, rel, &record.shifted)? != Shift::Home);
    }
    Ok(loose_state(root, rel, Some(record))? != LooseState::Original)
}

/// Whether the last write of the file of `record` stopped half-way.
pub(super) fn is_interrupted(root: &Path, rel: &str, record: &AppliedFile) -> Result<bool> {
    if record.original.is_none() {
        match archives::shift_state(root, rel, &record.shifted)? {
            Shift::Partly => return Ok(true),
            Shift::Done => {}
            _ => return Ok(false),
        }
    }
    let Some(in_flight) = &record.in_flight else {
        return Ok(false);
    };
    let path = root.join(rel);
    let original = match &record.original {
        Some(original) => original.matches_file(&path)?,
        None => false,
    };
    Ok(!original && !record.written.matches_file(&path)? && in_flight.matches_file(&path)?)
}

/// The overlay path in a record, if one was written; else where it would go
/// when `needed`.
fn overlay_path(game_root: &Path, applied: &Deployment, needed: bool) -> Result<String> {
    match applied
        .files
        .iter()
        .find(|(_, r)| r.original.is_none())
        .map(|(p, _)| p.clone())
    {
        Some(path) => Ok(path),
        None if needed => overlay_name(game_root),
        None => Ok(String::new()),
    }
}

/// Status of every file change: pending, applied or in conflict.
pub fn status(
    game: &GameInstance,
    applied: &Deployment,
    changes: &BTreeMap<FileKey, FileChange>,
) -> Result<Vec<(FileKey, ChangeState)>> {
    let root = game.root();
    let needed = changes.keys().any(|k| matches!(k, FileKey::Archive(_)));
    let overlay = overlay_path(root, applied, needed)?;
    // What a change is when the file does not hold it: whether it can be
    // written, and whether the file is as it was written.
    let archive = match applied.files.get(&overlay) {
        Some(record) if needed => {
            let written = holds_written(&root.join(&overlay), record)?;
            match archives::shift_state(root, &overlay, &record.shifted)? {
                Shift::Done if written => (ChangeState::Pending, true),
                Shift::Home | Shift::Partly => (ChangeState::Pending, false),
                Shift::Full if archives::may_have_duplicate(root, &overlay, &record.shifted) => {
                    (ChangeState::Pending, false)
                }
                _ => (ChangeState::Conflict, false),
            }
        }
        _ => (ChangeState::Pending, false),
    };
    let mut out = Vec::new();
    for (key, change) in changes {
        let rel = target_path(key, &overlay);
        let record = applied.files.get(&rel);
        let (otherwise, written) = match key {
            FileKey::Archive(_) => archive,
            FileKey::Loose(_) => match loose_state(root, &rel, record)? {
                LooseState::Written => (ChangeState::Pending, true),
                LooseState::Changed => (ChangeState::Conflict, false),
                LooseState::Original | LooseState::Missing => (ChangeState::Pending, false),
            },
        };
        let recorded = record.and_then(|r| r.changes.get(key));
        let state = match written && recorded == Some(&change.payload.sha256) {
            true => ChangeState::Applied,
            false => otherwise,
        };
        out.push((key.clone(), state));
    }
    Ok(out)
}

/// The files outside the streams an owner wants in the game, for
/// [`Deployment::sync_all`]; with no changes, every file it wrote goes back.
pub struct FileSet<'a> {
    pub changes: &'a BTreeMap<FileKey, FileChange>,
    /// Reads the new contents of a change.
    pub read: &'a dyn Fn(&FileChange) -> Result<Vec<u8>>,
    /// Written into the overlay's marker.
    pub owner: &'a str,
}

/// What is to be done to one file.
struct FileStep<'a> {
    rel: String,
    want: Vec<&'a FileChange>,
    kind: StepKind,
}

enum StepKind {
    /// The overlay archive, with the moves of the game's archives.
    Overlay(Moves),
    Loose(LooseState),
}

/// The checked changes of the files outside the streams, before anything is
/// written.
pub(super) struct FilePlan<'a> {
    steps: Vec<FileStep<'a>>,
    /// Files that need `force`.
    pub conflicts: Vec<String>,
}

/// One file staged by [`FilePlan::stage`].
pub(super) struct PreparedFile {
    pub rel: String,
    /// The record while the write is under way; `None` keeps the current one.
    pub in_flight: Option<AppliedFile>,
    /// The record afterwards; `None` forgets the file.
    pub after: Option<AppliedFile>,
    pub action: StreamAction,
}

fn no_backup(rel: &str) -> Error {
    Error::InvalidArgument(format!(
        "no backup of {rel} to restore: the file in the game is not the original, and the \
         original is not kept in {BACKUP_DIR}. Nothing is written over it. Verify the game files \
         with the store (Steam: Verify integrity of game files) or put the original there \
         yourself, then try again"
    ))
}

impl<'a> FilePlan<'a> {
    /// Compares `set` with the game. Changes nothing.
    pub fn new(root: &Path, applied: &Deployment, set: &FileSet<'a>, force: bool) -> Result<Self> {
        let needed = set.changes.keys().any(|k| matches!(k, FileKey::Archive(_)));
        let overlay = overlay_path(root, applied, needed)?;
        // Wanted contents per target path.
        let mut wanted: BTreeMap<String, Vec<&'a FileChange>> = BTreeMap::new();
        for change in set.changes.values() {
            wanted
                .entry(target_path(&change.key, &overlay))
                .or_default()
                .push(change);
        }
        let paths: BTreeSet<String> = wanted.keys().chain(applied.files.keys()).cloned().collect();
        let mut plan = Self {
            steps: Vec::new(),
            conflicts: Vec::new(),
        };
        for rel in paths {
            let record = applied.files.get(&rel);
            let want = wanted.remove(&rel).unwrap_or_default();
            let settled = |written: bool| {
                written
                    && !want.is_empty()
                    && record.is_some_and(|r| r.in_flight.is_none() && r.changes == hashes(&want))
            };
            let kind = if rel == overlay {
                let ours = match record {
                    Some(record) => holds_written(&root.join(&rel), record)?,
                    None => false,
                };
                let shifted = record.map_or(&[][..], |r| &r.shifted);
                if ours && settled(archives::shift_state(root, &rel, shifted)? == Shift::Done) {
                    continue;
                }
                let moves = match want.is_empty() {
                    true => archives::take_away(root, &rel, shifted, ours, force)?,
                    false => archives::make_room(root, &rel, record, ours, force)?,
                };
                match moves {
                    Some(moves) => StepKind::Overlay(moves),
                    None => {
                        plan.conflicts.push(rel);
                        continue;
                    }
                }
            } else {
                let state = loose_state(root, &rel, record)?;
                if settled(state == LooseState::Written) {
                    continue;
                }
                match state {
                    LooseState::Changed if !force => {
                        plan.conflicts.push(rel);
                        continue;
                    }
                    LooseState::Missing => {
                        return Err(Error::InvalidArgument(format!(
                            "{rel} is not a file of the game"
                        )));
                    }
                    LooseState::Changed | LooseState::Written
                        if !root.join(BACKUP_DIR).join(&rel).is_file() =>
                    {
                        return Err(no_backup(&rel));
                    }
                    _ => {}
                }
                StepKind::Loose(state)
            };
            plan.steps.push(FileStep { rel, want, kind });
        }
        Ok(plan)
    }

    /// Whether a change is to be written (not only files put back).
    pub fn writes_changes(&self) -> bool {
        self.steps.iter().any(|s| !s.want.is_empty())
    }

    /// Builds the new files and adds them to `write`.
    pub fn stage(
        self,
        root: &Path,
        applied: &Deployment,
        set: &FileSet<'_>,
        write: &mut GameWrite,
        report: &mut ApplyReport,
    ) -> Result<Vec<PreparedFile>> {
        let mut out = Vec::with_capacity(self.steps.len());
        for FileStep { rel, want, kind } in self.steps {
            let previous = applied.files.get(&rel);
            let data = match &kind {
                _ if want.is_empty() => None,
                StepKind::Overlay(_) => {
                    let mut entries = Vec::with_capacity(want.len());
                    for change in &want {
                        entries.push((&change.key, (set.read)(change)?));
                    }
                    Some(build_overlay(&entries, set.owner)?)
                }
                StepKind::Loose(_) => Some((set.read)(want[0])?),
            };
            let (original, shifted) = match kind {
                StepKind::Overlay(mut moves) => {
                    moves.stage(write, &rel, data.as_deref())?;
                    if want.is_empty() {
                        report
                            .written
                            .extend(moves.back().filter(|name| **name != rel).cloned());
                    }
                    report.warnings.append(&mut moves.warnings);
                    (None, moves.shifted)
                }
                StepKind::Loose(state) => {
                    match &data {
                        Some(data) => write.replace_path(&rel, data)?,
                        // Already back: only the record goes.
                        None if state == LooseState::Original => {}
                        None => write.put_back(&rel)?,
                    }
                    if state == LooseState::Changed && root.join(&rel).is_file() {
                        let place = write.keep_aside(&rel);
                        report
                            .warnings
                            .push(format!("the {rel} found in the game is kept as {place}"));
                    }
                    let backup = root.join(BACKUP_DIR).join(&rel);
                    let original = match backup.is_file() {
                        true => backup,
                        false => root.join(&rel),
                    };
                    (Some(FileStamp::of_file(&original)?), Vec::new())
                }
            };
            let Some(data) = data else {
                out.push(PreparedFile {
                    rel,
                    in_flight: None,
                    after: None,
                    action: StreamAction::Restored,
                });
                continue;
            };
            let target = FileStamp::of_data(&data);
            // Until the write is over the file is what it was: written
            // before, the original, or (the overlay) not there.
            let before = previous.map_or_else(
                || original.clone().unwrap_or_else(|| FileStamp::of_data(&[])),
                |r| r.written.clone(),
            );
            out.push(PreparedFile {
                in_flight: Some(AppliedFile {
                    original: original.clone(),
                    written: before,
                    in_flight: Some(target.clone()),
                    changes: previous.map(|r| r.changes.clone()).unwrap_or_default(),
                    shifted: shifted.clone(),
                }),
                after: Some(AppliedFile {
                    original,
                    written: target,
                    in_flight: None,
                    changes: hashes(&want),
                    shifted,
                }),
                action: StreamAction::Rebuilt(want.len()),
                rel,
            });
        }
        Ok(out)
    }
}

/// The payload hash of every change, as a record has them.
fn hashes(changes: &[&FileChange]) -> BTreeMap<FileKey, String> {
    changes
        .iter()
        .map(|c| (c.key.clone(), c.payload.sha256.clone()))
        .collect()
}

/// Writes `changes` into the game (or, with no changes, puts every file back)
/// without the streams; [`Deployment::sync_all`] does both as one operation.
/// `owner` is written into the overlay's marker.
pub fn sync(
    game: &GameInstance,
    applied: &mut Deployment,
    record_path: &Path,
    changes: &BTreeMap<FileKey, FileChange>,
    read: &dyn Fn(&FileChange) -> Result<Vec<u8>>,
    owner: &str,
    force: bool,
) -> Result<ApplyReport> {
    applied.sync_all(
        record_path,
        game,
        &BTreeSet::new(),
        force,
        &BTreeMap::new(),
        |_| Vec::new(),
        |change| {
            Err(Error::InvalidArgument(format!(
                "{} is not planned",
                change.key
            )))
        },
        Some(FileSet {
            changes,
            read,
            owner,
        }),
        &mut |_| {},
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        let key: FileKey = "viv:AudioStreams/e_screen/Title_Screen_01.exa.snu"
            .parse()
            .unwrap();
        assert_eq!(
            key,
            FileKey::Archive("audiostreams\\e_screen\\title_screen_01.exa.snu".into())
        );
        assert_eq!(key.to_string().parse::<FileKey>().unwrap(), key);
        let loose: FileKey = "file:movies\\common\\mainmenu.vp6".parse().unwrap();
        assert_eq!(loose, FileKey::Loose("movies/common/mainmenu.vp6".into()));
        assert!("movies/x".parse::<FileKey>().is_err());
        assert!("file:../x".parse::<FileKey>().is_err());
        let json = serde_json::to_string(&loose).unwrap();
        assert_eq!(json, "\"file:movies/common/mainmenu.vp6\"");
        assert_eq!(serde_json::from_str::<FileKey>(&json).unwrap(), loose);
    }

    #[test]
    fn archive_numbers() {
        assert_eq!(archive_number(Path::new("/g/GODFATH12.viv")), Some(12));
        assert_eq!(archive_number(Path::new("/g/other.viv")), None);
    }
}
